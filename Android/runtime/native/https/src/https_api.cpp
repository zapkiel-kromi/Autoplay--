#include "https_api.h"

#include <algorithm>
#include <arpa/inet.h>
#include <cctype>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <map>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <string>
#include <sys/socket.h>
#include <sys/types.h>
#include <type_traits>
#include <unistd.h>
#include <utility>
#include <vector>
#include <zlib.h>

#define AP_EXPORT __attribute__((visibility("default")))

namespace {

// ==================== 1. 动态加载 Android 系统 BoringSSL (libssl.so) ====================

struct SSL;
struct SSL_CTX;
struct SSL_METHOD;

static constexpr int kSslErrorWantRead = 2;
static constexpr int kSslErrorWantWrite = 3;
static constexpr int kSslVerifyNone = 0;
static constexpr int kSslVerifyPeer = 1;
static constexpr int kSslCtrlSetTlsextHostname = 55;
static constexpr long kTlsextNameTypeHostName = 0;

struct TlsApi {
    void* handle = nullptr;
    bool loaded = false;

    const SSL_METHOD* (*tls_client_method)(void) = nullptr;
    SSL_CTX* (*ctx_new)(const SSL_METHOD*) = nullptr;
    void (*ctx_free)(SSL_CTX*) = nullptr;
    int (*ctx_set_default_verify_paths)(SSL_CTX*) = nullptr;
    int (*ctx_load_verify_locations)(SSL_CTX*, const char*, const char*) = nullptr;
    void (*ctx_set_verify)(SSL_CTX*, int, void*) = nullptr;
    SSL* (*ssl_new)(SSL_CTX*) = nullptr;
    void (*ssl_free)(SSL*) = nullptr;
    int (*ssl_set_fd)(SSL*, int) = nullptr;
    int (*ssl_set_tlsext_host_name)(SSL*, const char*) = nullptr;
    long (*ssl_ctrl)(SSL*, int, long, void*) = nullptr;
    int (*ssl_connect)(SSL*) = nullptr;
    int (*ssl_read)(SSL*, void*, int) = nullptr;
    int (*ssl_write)(SSL*, const void*, int) = nullptr;
    int (*ssl_get_error)(const SSL*, int) = nullptr;
    int (*ssl_shutdown)(SSL*) = nullptr;

    SSL_CTX* sharedCtx = nullptr;

    bool ensureLoaded(std::string& outErr) {
        if (loaded && sharedCtx) return true;
        if (!handle) {
            static const char* kPaths[] = {
                "libssl.so",
                "/system/lib64/libssl.so",
                "/system/lib/libssl.so",
            };
            for (const char* p : kPaths) {
                handle = ::dlopen(p, RTLD_NOW | RTLD_LOCAL);
                if (handle) break;
            }
            if (!handle) {
                const char* e = ::dlerror();
                outErr = std::string("加载系统 libssl.so 失败: ") + (e ? e : "unknown");
                return false;
            }
        }

        auto load = [&](auto& fn, const char* name) -> bool {
            fn = reinterpret_cast<typename std::remove_reference<decltype(fn)>::type>(::dlsym(handle, name));
            return fn != nullptr;
        };

        if (!load(tls_client_method, "TLS_client_method")) {
            load(tls_client_method, "SSLv23_client_method");
        }
        if (!tls_client_method ||
            !load(ctx_new, "SSL_CTX_new") ||
            !load(ctx_free, "SSL_CTX_free") ||
            !load(ssl_new, "SSL_new") ||
            !load(ssl_free, "SSL_free") ||
            !load(ssl_set_fd, "SSL_set_fd") ||
            !load(ssl_connect, "SSL_connect") ||
            !load(ssl_read, "SSL_read") ||
            !load(ssl_write, "SSL_write") ||
            !load(ssl_get_error, "SSL_get_error") ||
            !load(ssl_shutdown, "SSL_shutdown")) {
            outErr = "系统 libssl.so 缺少必要 TLS 符号";
            return false;
        }
        load(ctx_set_default_verify_paths, "SSL_CTX_set_default_verify_paths");
        load(ctx_load_verify_locations, "SSL_CTX_load_verify_locations");
        load(ctx_set_verify, "SSL_CTX_set_verify");
        load(ssl_set_tlsext_host_name, "SSL_set_tlsext_host_name");
        load(ssl_ctrl, "SSL_ctrl");

        if (!sharedCtx) {
            sharedCtx = ctx_new(tls_client_method());
            if (!sharedCtx) {
                outErr = "SSL_CTX_new 失败";
                return false;
            }
            bool caLoaded = false;
            if (ctx_load_verify_locations) {
                if (::access("/apex/com.android.conscrypt/cacerts", R_OK) == 0 &&
                    ctx_load_verify_locations(sharedCtx, nullptr, "/apex/com.android.conscrypt/cacerts") == 1) {
                    caLoaded = true;
                }
                if (::access("/system/etc/security/cacerts", R_OK) == 0 &&
                    ctx_load_verify_locations(sharedCtx, nullptr, "/system/etc/security/cacerts") == 1) {
                    caLoaded = true;
                }
            }
            if (!caLoaded && ctx_set_default_verify_paths) {
                caLoaded = (ctx_set_default_verify_paths(sharedCtx) == 1);
            }
            if (ctx_set_verify) {
                ctx_set_verify(sharedCtx, caLoaded ? kSslVerifyPeer : kSslVerifyNone, nullptr);
            }
        }

        loaded = true;
        return true;
    }

    ~TlsApi() {
        if (sharedCtx && ctx_free) {
            ctx_free(sharedCtx);
            sharedCtx = nullptr;
        }
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

TlsApi& tlsApi() {
    static TlsApi api;
    return api;
}

// ==================== 2. 轻量工具函数（无 iostream/sstream 依赖） ====================

inline int64_t steadyNowMs() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now().time_since_epoch()
    ).count();
}

uint64_t readUrandom64() {
    uint64_t v = static_cast<uint64_t>(steadyNowMs()) ^ (static_cast<uint64_t>(::getpid()) << 32);
    int fd = ::open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        (void)::read(fd, &v, sizeof(v));
        ::close(fd);
    }
    return v;
}

std::string toLower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

std::string trim(const std::string& s) {
    size_t a = 0, b = s.size();
    while (a < b && std::isspace(static_cast<unsigned char>(s[a]))) a++;
    while (b > a && std::isspace(static_cast<unsigned char>(s[b - 1]))) b--;
    return s.substr(a, b - a);
}

struct ParsedUrl {
    bool isHttps = false;
    std::string scheme;
    std::string host;
    int port = 80;
    std::string target;
    bool isIpv6 = false;
};

bool parseUrl(const std::string& rawUrl, ParsedUrl& out, std::string& err) {
    std::string u = trim(rawUrl);
    size_t hashPos = u.find('#');
    if (hashPos != std::string::npos) u.erase(hashPos);

    size_t schemeEnd = u.find("://");
    if (schemeEnd == std::string::npos) {
        err = "URL 缺少协议头 (http:// 或 https://)";
        return false;
    }
    out.scheme = toLower(u.substr(0, schemeEnd));
    if (out.scheme == "https") {
        out.isHttps = true;
        out.port = 443;
    } else if (out.scheme == "http") {
        out.isHttps = false;
        out.port = 80;
    } else {
        err = "不支持的 URL 协议: " + out.scheme;
        return false;
    }

    size_t authStart = schemeEnd + 3;
    size_t pathStart = u.find_first_of("/?", authStart);
    std::string authority;
    if (pathStart == std::string::npos) {
        authority = u.substr(authStart);
        out.target = "/";
    } else {
        authority = u.substr(authStart, pathStart - authStart);
        out.target = u.substr(pathStart);
        if (out.target[0] == '?') out.target = "/" + out.target;
    }

    size_t atPos = authority.rfind('@');
    if (atPos != std::string::npos) authority = authority.substr(atPos + 1);
    if (authority.empty()) {
        err = "URL 主机名为空";
        return false;
    }

    if (authority[0] == '[') {
        size_t closeBracket = authority.find(']');
        if (closeBracket == std::string::npos) {
            err = "无效的 IPv6 URL 格式";
            return false;
        }
        out.host = authority.substr(1, closeBracket - 1);
        out.isIpv6 = true;
        if (closeBracket + 1 < authority.size() && authority[closeBracket + 1] == ':') {
            out.port = std::atoi(authority.substr(closeBracket + 2).c_str());
        }
    } else {
        size_t colon = authority.rfind(':');
        if (colon != std::string::npos) {
            out.host = authority.substr(0, colon);
            out.port = std::atoi(authority.substr(colon + 1).c_str());
        } else {
            out.host = authority;
        }
    }

    if (out.host.empty() || out.port <= 0 || out.port > 65535) {
        err = "无效的主机名或端口";
        return false;
    }
    return true;
}

std::string resolveRedirectUrl(const ParsedUrl& base, const std::string& location) {
    std::string loc = trim(location);
    if (loc.empty()) return "";
    if (loc.find("://") != std::string::npos) return loc;
    std::string hostPort = base.isIpv6 ? ("[" + base.host + "]") : base.host;
    bool defaultPort = (base.isHttps && base.port == 443) || (!base.isHttps && base.port == 80);
    if (!defaultPort) hostPort += ":" + std::to_string(base.port);
    if (loc.size() >= 2 && loc[0] == '/' && loc[1] == '/') return base.scheme + ":" + loc;
    if (loc[0] == '/') return base.scheme + "://" + hostPort + loc;
    std::string basePath = base.target;
    size_t q = basePath.find('?');
    if (q != std::string::npos) basePath.erase(q);
    size_t slash = basePath.rfind('/');
    std::string dir = (slash == std::string::npos) ? "/" : basePath.substr(0, slash + 1);
    return base.scheme + "://" + hostPort + dir + loc;
}

bool decompressZlib(const std::string& input, int windowBits, std::string& output) {
    if (input.empty()) {
        output.clear();
        return true;
    }
    z_stream zs{};
    if (inflateInit2(&zs, windowBits) != Z_OK) return false;
    zs.next_in = reinterpret_cast<Bytef*>(const_cast<char*>(input.data()));
    zs.avail_in = static_cast<uInt>(input.size());

    output.clear();
    char buf[16384];
    int ret = Z_OK;
    while (ret == Z_OK) {
        zs.next_out = reinterpret_cast<Bytef*>(buf);
        zs.avail_out = sizeof(buf);
        ret = inflate(&zs, Z_NO_FLUSH);
        size_t produced = sizeof(buf) - zs.avail_out;
        if (produced > 0) output.append(buf, produced);
    }
    inflateEnd(&zs);
    return (ret == Z_STREAM_END || !output.empty());
}

bool decodeChunkedBody(const std::string& raw, std::string& out) {
    out.clear();
    size_t pos = 0;
    while (pos < raw.size()) {
        size_t lineEnd = raw.find("\r\n", pos);
        if (lineEnd == std::string::npos) break;
        std::string sizeLine = raw.substr(pos, lineEnd - pos);
        size_t semi = sizeLine.find(';');
        if (semi != std::string::npos) sizeLine.erase(semi);
        sizeLine = trim(sizeLine);
        if (sizeLine.empty()) { pos = lineEnd + 2; continue; }
        char* endPtr = nullptr;
        unsigned long chunkLen = std::strtoul(sizeLine.c_str(), &endPtr, 16);
        if (!endPtr || endPtr == sizeLine.c_str()) return false;
        pos = lineEnd + 2;
        if (chunkLen == 0) return true;
        if (pos + chunkLen > raw.size()) {
            out.append(raw, pos, raw.size() - pos);
            return true;
        }
        out.append(raw, pos, chunkLen);
        pos += chunkLen;
        if (pos + 2 <= raw.size() && raw[pos] == '\r' && raw[pos + 1] == '\n') pos += 2;
    }
    return true;
}

std::string guessMimeType(const std::string& fileName) {
    size_t dot = fileName.rfind('.');
    if (dot == std::string::npos) return "application/octet-stream";
    std::string ext = toLower(fileName.substr(dot + 1));
    if (ext == "jpg" || ext == "jpeg") return "image/jpeg";
    if (ext == "png") return "image/png";
    if (ext == "gif") return "image/gif";
    if (ext == "webp") return "image/webp";
    if (ext == "bmp") return "image/bmp";
    if (ext == "txt" || ext == "log") return "text/plain";
    if (ext == "json") return "application/json";
    if (ext == "xml") return "application/xml";
    if (ext == "html" || ext == "htm") return "text/html";
    if (ext == "pdf") return "application/pdf";
    if (ext == "zip") return "application/zip";
    return "application/octet-stream";
}

std::string sanitizeFilenameHeader(const std::string& name) {
    std::string out;
    out.reserve(name.size());
    for (char c : name) {
        if (c == '"' || c == '\\' || c == '\r' || c == '\n') out.push_back('_');
        else out.push_back(c);
    }
    return out.empty() ? "file.bin" : out;
}

// ==================== 3. 非阻塞 Socket + TLS 统一读写 ====================

class Transport {
public:
    int fd = -1;
    SSL* ssl = nullptr;
    bool isHttps = false;
    int64_t deadlineMs = 0;

    ~Transport() { closeAll(); }

    void closeAll() {
        if (ssl) {
            auto& tls = tlsApi();
            if (tls.loaded) {
                tls.ssl_shutdown(ssl);
                tls.ssl_free(ssl);
            }
            ssl = nullptr;
        }
        if (fd >= 0) {
            ::close(fd);
            fd = -1;
        }
    }

    int remainingTimeoutMs() const {
        if (deadlineMs <= 0) return -1;
        int64_t rem = deadlineMs - steadyNowMs();
        return rem <= 0 ? 0 : static_cast<int>(rem);
    }

    bool waitFd(short events, std::string& err) {
        while (true) {
            int rem = remainingTimeoutMs();
            if (rem == 0) { err = "请求超时"; return false; }
            struct pollfd pfd{};
            pfd.fd = fd;
            pfd.events = events;
            int r = ::poll(&pfd, 1, rem);
            if (r > 0) return true;
            if (r == 0) { err = "请求超时"; return false; }
            if (errno == EINTR) continue;
            err = std::string("poll 失败: ") + std::strerror(errno);
            return false;
        }
    }

    bool connectTo(const ParsedUrl& u, int timeoutMs, std::string& err) {
        isHttps = u.isHttps;
        deadlineMs = (timeoutMs > 0) ? (steadyNowMs() + timeoutMs) : 0;

        struct addrinfo hints{};
        hints.ai_family = AF_UNSPEC;
        hints.ai_socktype = SOCK_STREAM;
        struct addrinfo* res = nullptr;
        std::string portStr = std::to_string(u.port);
        int gai = ::getaddrinfo(u.host.c_str(), portStr.c_str(), &hints, &res);
        if (gai != 0 || !res) {
            err = std::string("DNS 解析失败 (") + u.host + "): " + ::gai_strerror(gai);
            return false;
        }

        std::string lastErr = "无法连接到目标主机";
        for (struct addrinfo* rp = res; rp != nullptr; rp = rp->ai_next) {
            if (deadlineMs > 0 && remainingTimeoutMs() == 0) { lastErr = "连接超时"; break; }
            int sock = ::socket(rp->ai_family, rp->ai_socktype, rp->ai_protocol);
            if (sock < 0) continue;

            int one = 1;
            ::setsockopt(sock, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
            int flags = ::fcntl(sock, F_GETFL, 0);
            if (flags >= 0) ::fcntl(sock, F_SETFL, flags | O_NONBLOCK);

            int rc = ::connect(sock, rp->ai_addr, rp->ai_addrlen);
            if (rc == 0) { fd = sock; break; }
            if (errno == EINPROGRESS) {
                fd = sock;
                if (waitFd(POLLOUT, lastErr)) {
                    int soErr = 0;
                    socklen_t len = sizeof(soErr);
                    if (::getsockopt(sock, SOL_SOCKET, SO_ERROR, &soErr, &len) == 0 && soErr == 0) break;
                    lastErr = std::string("TCP 连接失败: ") + std::strerror(soErr);
                }
                ::close(sock);
                fd = -1;
            } else {
                lastErr = std::string("TCP connect 错误: ") + std::strerror(errno);
                ::close(sock);
            }
        }
        ::freeaddrinfo(res);

        if (fd < 0) { err = lastErr; return false; }

        if (isHttps) {
            auto& tls = tlsApi();
            if (!tls.ensureLoaded(err)) { closeAll(); return false; }
            ssl = tls.ssl_new(tls.sharedCtx);
            if (!ssl) { err = "SSL_new 失败"; closeAll(); return false; }
            tls.ssl_set_fd(ssl, fd);
            if (!u.isIpv6) {
                if (tls.ssl_set_tlsext_host_name) {
                    tls.ssl_set_tlsext_host_name(ssl, u.host.c_str());
                } else if (tls.ssl_ctrl) {
                    tls.ssl_ctrl(ssl, kSslCtrlSetTlsextHostname, kTlsextNameTypeHostName,
                                 const_cast<char*>(u.host.c_str()));
                }
            }
            while (true) {
                int r = tls.ssl_connect(ssl);
                if (r == 1) break;
                int sslErr = tls.ssl_get_error(ssl, r);
                if (sslErr == kSslErrorWantRead) {
                    if (!waitFd(POLLIN, err)) { closeAll(); return false; }
                } else if (sslErr == kSslErrorWantWrite) {
                    if (!waitFd(POLLOUT, err)) { closeAll(); return false; }
                } else {
                    err = "TLS 握手失败 (SSL_get_error=" + std::to_string(sslErr) + ")";
                    closeAll();
                    return false;
                }
            }
        }
        return true;
    }

    bool writeAll(const void* data, size_t len, std::string& err) {
        const uint8_t* p = static_cast<const uint8_t*>(data);
        size_t sent = 0;
        while (sent < len) {
            int chunk = static_cast<int>(std::min<size_t>(len - sent, 65536));
            if (isHttps) {
                auto& tls = tlsApi();
                int n = tls.ssl_write(ssl, p + sent, chunk);
                if (n > 0) sent += static_cast<size_t>(n);
                else {
                    int sslErr = tls.ssl_get_error(ssl, n);
                    if (sslErr == kSslErrorWantWrite) { if (!waitFd(POLLOUT, err)) return false; }
                    else if (sslErr == kSslErrorWantRead) { if (!waitFd(POLLIN, err)) return false; }
                    else { err = "TLS 写入失败 (code=" + std::to_string(sslErr) + ")"; return false; }
                }
            } else {
                ssize_t n = ::send(fd, p + sent, static_cast<size_t>(chunk), MSG_NOSIGNAL);
                if (n > 0) sent += static_cast<size_t>(n);
                else if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) { if (!waitFd(POLLOUT, err)) return false; }
                else if (n < 0 && errno == EINTR) continue;
                else { err = std::string("Socket 发送失败: ") + std::strerror(errno); return false; }
            }
        }
        return true;
    }

    int readSome(void* dst, size_t cap, std::string& err) {
        int chunk = static_cast<int>(std::min<size_t>(cap, 65536));
        while (true) {
            if (isHttps) {
                auto& tls = tlsApi();
                int n = tls.ssl_read(ssl, dst, chunk);
                if (n > 0) return n;
                if (n == 0) return 0;
                int sslErr = tls.ssl_get_error(ssl, n);
                if (sslErr == kSslErrorWantRead) { if (!waitFd(POLLIN, err)) return -1; }
                else if (sslErr == kSslErrorWantWrite) { if (!waitFd(POLLOUT, err)) return -1; }
                else {
                    if (errno == 0 || errno == ECONNRESET || errno == EPIPE) return 0;
                    err = "TLS 读取失败 (code=" + std::to_string(sslErr) + ")";
                    return -1;
                }
            } else {
                ssize_t n = ::recv(fd, dst, static_cast<size_t>(chunk), 0);
                if (n > 0) return static_cast<int>(n);
                if (n == 0) return 0;
                if (errno == EAGAIN || errno == EWOULDBLOCK) { if (!waitFd(POLLIN, err)) return -1; }
                else if (errno == EINTR) continue;
                else { err = std::string("Socket 读取失败: ") + std::strerror(errno); return -1; }
            }
        }
    }
};

// ==================== 4. HTTP/1.1 完整请求与自动重定向引擎 ====================

struct HttpResponse {
    int statusCode = 0;
    std::string body;
    std::map<std::string, std::string> headersLower;
    std::string error;
};

HttpResponse executeHttpOnce(
    const std::string& method,
    const ParsedUrl& u,
    const std::vector<std::pair<std::string, std::string>>& headers,
    const std::string& reqBody,
    int timeoutMs)
{
    HttpResponse resp;
    Transport tr;
    if (!tr.connectTo(u, timeoutMs, resp.error)) return resp;

    bool hasHost = false, hasUserAgent = false, hasAcceptEncoding = false;
    bool hasConnection = false, hasContentLength = false;
    for (const auto& kv : headers) {
        std::string lk = toLower(kv.first);
        if (lk == "host") hasHost = true;
        else if (lk == "user-agent") hasUserAgent = true;
        else if (lk == "accept-encoding") hasAcceptEncoding = true;
        else if (lk == "connection") hasConnection = true;
        else if (lk == "content-length") hasContentLength = true;
    }

    std::string hostHeader = u.isIpv6 ? ("[" + u.host + "]") : u.host;
    bool isDefaultPort = (u.isHttps && u.port == 443) || (!u.isHttps && u.port == 80);
    if (!isDefaultPort) hostHeader += ":" + std::to_string(u.port);

    std::string reqHead;
    reqHead.reserve(512);
    reqHead += method + " " + u.target + " HTTP/1.1\r\n";
    if (!hasHost) reqHead += "Host: " + hostHeader + "\r\n";
    if (!hasUserAgent) reqHead += "User-Agent: AutoPlay-Native/1.0\r\n";
    if (!hasAcceptEncoding) reqHead += "Accept-Encoding: gzip, deflate\r\n";
    if (!hasConnection) reqHead += "Connection: close\r\n";
    for (const auto& kv : headers) {
        reqHead += kv.first + ": " + kv.second + "\r\n";
    }
    if (!hasContentLength && (!reqBody.empty() || method == "POST" || method == "PUT")) {
        reqHead += "Content-Length: " + std::to_string(reqBody.size()) + "\r\n";
    }
    reqHead += "\r\n";

    if (!tr.writeAll(reqHead.data(), reqHead.size(), resp.error)) return resp;
    if (!reqBody.empty() && !tr.writeAll(reqBody.data(), reqBody.size(), resp.error)) return resp;

    std::string raw;
    raw.reserve(8192);
    size_t headerEnd = std::string::npos;
    char buf[16384];
    while (headerEnd == std::string::npos) {
        int n = tr.readSome(buf, sizeof(buf), resp.error);
        if (n < 0) return resp;
        if (n == 0) break;
        raw.append(buf, static_cast<size_t>(n));
        headerEnd = raw.find("\r\n\r\n");
        if (raw.size() > 512 * 1024 && headerEnd == std::string::npos) {
            resp.error = "HTTP 响应头过大";
            return resp;
        }
    }

    if (headerEnd == std::string::npos) {
        resp.error = "无效的 HTTP 响应（缺少响应头结束标记）";
        return resp;
    }

    std::string headBlock = raw.substr(0, headerEnd);
    std::string bodyRaw = raw.substr(headerEnd + 4);

    // 逐行解析状态行与响应头（零 sstream 开销）
    size_t lineStart = 0;
    bool firstLine = true;
    while (lineStart <= headBlock.size()) {
        size_t nl = headBlock.find('\n', lineStart);
        std::string line = (nl == std::string::npos)
            ? headBlock.substr(lineStart)
            : headBlock.substr(lineStart, nl - lineStart);
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (firstLine) {
            firstLine = false;
            char ver[32] = {0};
            if (std::sscanf(line.c_str(), "%31s %d", ver, &resp.statusCode) < 2 || resp.statusCode <= 0) {
                resp.error = "无法解析 HTTP 状态行: " + line;
                return resp;
            }
        } else {
            size_t colon = line.find(':');
            if (colon != std::string::npos) {
                resp.headersLower[toLower(trim(line.substr(0, colon)))] = trim(line.substr(colon + 1));
            }
        }
        if (nl == std::string::npos) break;
        lineStart = nl + 1;
    }

    bool isChunked = false;
    auto teIt = resp.headersLower.find("transfer-encoding");
    if (teIt != resp.headersLower.end() && toLower(teIt->second).find("chunked") != std::string::npos) {
        isChunked = true;
    }

    int64_t contentLen = -1;
    auto clIt = resp.headersLower.find("content-length");
    if (!isChunked && clIt != resp.headersLower.end()) {
        contentLen = std::strtoll(clIt->second.c_str(), nullptr, 10);
    }

    static constexpr size_t kMaxBodyBytes = 64u * 1024u * 1024u;
    if (contentLen >= 0) {
        while (static_cast<int64_t>(bodyRaw.size()) < contentLen && bodyRaw.size() < kMaxBodyBytes) {
            int n = tr.readSome(buf, sizeof(buf), resp.error);
            if (n < 0) { resp.statusCode = 0; return resp; }
            if (n == 0) break;
            bodyRaw.append(buf, static_cast<size_t>(n));
        }
        if (static_cast<int64_t>(bodyRaw.size()) > contentLen) {
            bodyRaw.resize(static_cast<size_t>(contentLen));
        }
    } else {
        while (bodyRaw.size() < kMaxBodyBytes) {
            int n = tr.readSome(buf, sizeof(buf), resp.error);
            if (n < 0) { resp.statusCode = 0; return resp; }
            if (n == 0) break;
            bodyRaw.append(buf, static_cast<size_t>(n));
        }
    }

    if (isChunked) {
        std::string unchunked;
        if (decodeChunkedBody(bodyRaw, unchunked)) bodyRaw.swap(unchunked);
    }

    auto ceIt = resp.headersLower.find("content-encoding");
    if (ceIt != resp.headersLower.end()) {
        std::string enc = toLower(ceIt->second);
        std::string decompressed;
        if (enc.find("gzip") != std::string::npos) {
            if (decompressZlib(bodyRaw, 16 + MAX_WBITS, decompressed)) bodyRaw.swap(decompressed);
        } else if (enc.find("deflate") != std::string::npos) {
            if (decompressZlib(bodyRaw, MAX_WBITS, decompressed) ||
                decompressZlib(bodyRaw, -MAX_WBITS, decompressed)) bodyRaw.swap(decompressed);
        }
    }

    resp.body.swap(bodyRaw);
    return resp;
}

HttpResponse executeHttpWithRedirects(
    std::string method,
    std::string url,
    std::vector<std::pair<std::string, std::string>> headers,
    std::string body,
    int timeoutMs)
{
    const int64_t overallDeadline = (timeoutMs > 0) ? (steadyNowMs() + timeoutMs) : 0;
    HttpResponse resp;

    for (int hop = 0; hop < 10; ++hop) {
        ParsedUrl parsed;
        if (!parseUrl(url, parsed, resp.error)) { resp.statusCode = 0; return resp; }
        int stepTimeout = timeoutMs;
        if (overallDeadline > 0) {
            int64_t rem = overallDeadline - steadyNowMs();
            if (rem <= 0) { resp.statusCode = 0; resp.error = "请求超时"; return resp; }
            stepTimeout = static_cast<int>(rem);
        }

        resp = executeHttpOnce(method, parsed, headers, body, stepTimeout);
        if (resp.statusCode == 301 || resp.statusCode == 302 ||
            resp.statusCode == 303 || resp.statusCode == 307 || resp.statusCode == 308) {
            auto locIt = resp.headersLower.find("location");
            if (locIt == resp.headersLower.end() || locIt->second.empty()) return resp;
            std::string nextUrl = resolveRedirectUrl(parsed, locIt->second);
            if (nextUrl.empty()) return resp;

            if (resp.statusCode == 303 ||
                ((resp.statusCode == 301 || resp.statusCode == 302) && method == "POST")) {
                method = "GET";
                body.clear();
                headers.erase(
                    std::remove_if(headers.begin(), headers.end(), [](const auto& kv) {
                        std::string lk = toLower(kv.first);
                        return lk == "content-type" || lk == "content-length";
                    }),
                    headers.end()
                );
            }
            url = nextUrl;
            continue;
        }
        return resp;
    }
    resp.statusCode = 0;
    resp.error = "HTTP 重定向次数过多 (>10)";
    return resp;
}

int exportResp(const HttpResponse& resp, uint8_t** outBody, size_t* outLen) {
    const std::string& payload = (resp.statusCode > 0) ? resp.body : resp.error;
    if (outLen) *outLen = payload.size();
    if (outBody) {
        uint8_t* buf = static_cast<uint8_t*>(std::malloc(payload.size() + 1));
        if (buf) {
            if (!payload.empty()) std::memcpy(buf, payload.data(), payload.size());
            buf[payload.size()] = 0;
        } else if (outLen) {
            *outLen = 0;
        }
        *outBody = buf;
    }
    return resp.statusCode;
}

} // namespace

extern "C" {

AP_EXPORT void ap_https_free(void* ptr) {
    std::free(ptr);
}

AP_EXPORT int ap_https_get(const char* url, int timeout_ms, uint8_t** out_body, size_t* out_len) {
    HttpResponse resp = executeHttpWithRedirects("GET", url ? url : "", {}, "", timeout_ms);
    return exportResp(resp, out_body, out_len);
}

AP_EXPORT int ap_https_post(
    const char* url,
    const uint8_t* body,
    size_t body_len,
    const char* const* header_keys,
    const char* const* header_vals,
    size_t header_count,
    int timeout_ms,
    uint8_t** out_body,
    size_t* out_len)
{
    std::vector<std::pair<std::string, std::string>> headers;
    bool hasContentType = false;
    for (size_t i = 0; i < header_count; ++i) {
        if (header_keys && header_vals && header_keys[i] && header_vals[i]) {
            std::string k(header_keys[i]);
            if (toLower(k) == "content-type") hasContentType = true;
            headers.emplace_back(std::move(k), std::string(header_vals[i]));
        }
    }
    if (!hasContentType) {
        headers.emplace_back("Content-Type", "application/json");
    }
    std::string reqBody;
    if (body && body_len > 0) {
        reqBody.assign(reinterpret_cast<const char*>(body), body_len);
    }
    HttpResponse resp = executeHttpWithRedirects("POST", url ? url : "", std::move(headers), std::move(reqBody), timeout_ms);
    return exportResp(resp, out_body, out_len);
}

AP_EXPORT int ap_https_post_multipart(
    const char* url,
    const char* file_name,
    const uint8_t* file_data,
    size_t file_len,
    int timeout_ms,
    uint8_t** out_body,
    size_t* out_len)
{
    uint64_t r1 = readUrandom64();
    uint64_t r2 = static_cast<uint64_t>(steadyNowMs());
    char bBuf[64];
    std::snprintf(bBuf, sizeof(bBuf), "----AutoPlayBoundary%016llx%08llx",
                  static_cast<unsigned long long>(r1),
                  static_cast<unsigned long long>(r2 & 0xFFFFFFFFULL));
    std::string boundary(bBuf);

    std::string safeName = sanitizeFilenameHeader(file_name ? file_name : "file.bin");
    std::string mime = guessMimeType(safeName);

    std::string body;
    body.reserve(file_len + 512);
    body += "--" + boundary + "\r\n";
    body += "Content-Disposition: form-data; name=\"file\"; filename=\"" + safeName + "\"\r\n";
    body += "Content-Type: " + mime + "\r\n\r\n";
    if (file_data && file_len > 0) {
        body.append(reinterpret_cast<const char*>(file_data), file_len);
    }
    body += "\r\n--" + boundary + "--\r\n";

    std::vector<std::pair<std::string, std::string>> headers;
    headers.emplace_back("Content-Type", "multipart/form-data; boundary=" + boundary);

    HttpResponse resp = executeHttpWithRedirects("POST", url ? url : "", std::move(headers), std::move(body), timeout_ms);
    return exportResp(resp, out_body, out_len);
}

} // extern "C"
