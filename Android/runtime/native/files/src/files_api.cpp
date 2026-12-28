#include "autoplay_files.h"
#include "md5.h"

#include <algorithm>
#include <cerrno>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dirent.h>
#include <fcntl.h>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace {

thread_local std::string gLastError;

void setErr(const std::string& msg) {
    gLastError = msg;
}

void setErrnoErr(const char* op, const char* path) {
    gLastError = std::string(op) + " (" + (path ? path : "") + "): " + std::strerror(errno);
}

char* dupString(const std::string& s) {
    char* out = static_cast<char*>(std::malloc(s.size() + 1));
    if (!out) return nullptr;
    std::memcpy(out, s.data(), s.size());
    out[s.size()] = '\0';
    return out;
}

std::string stripTrailingSlashes(const std::string& p) {
    if (p.empty()) return p;
    size_t end = p.size();
    while (end > 1 && p[end - 1] == '/') {
        --end;
    }
    return p.substr(0, end);
}

std::string parentDir(const std::string& rawPath) {
    std::string p = stripTrailingSlashes(rawPath);
    size_t pos = p.find_last_of('/');
    if (pos == std::string::npos) return "";
    if (pos == 0) return "/";
    return p.substr(0, pos);
}

bool ensureDirImpl(const std::string& rawPath) {
    if (rawPath.empty()) return false;
    std::string p = stripTrailingSlashes(rawPath);
    if (p.empty()) return false;

    struct stat st = {};
    if (stat(p.c_str(), &st) == 0) {
        if (S_ISDIR(st.st_mode)) return true;
        setErr("目标路径已存在且不是目录: " + p);
        return false;
    }

    // 逐级递归创建目录
    std::string cur;
    size_t i = 0;
    if (p[0] == '/') {
        cur = "/";
        i = 1;
    }
    while (i <= p.size()) {
        size_t next = p.find('/', i);
        if (next == std::string::npos) next = p.size();
        if (next > i) {
            if (!cur.empty() && cur.back() != '/') cur.push_back('/');
            cur.append(p, i, next - i);
            if (stat(cur.c_str(), &st) == 0) {
                if (!S_ISDIR(st.st_mode)) {
                    setErr("路径中间节点不是目录: " + cur);
                    return false;
                }
            } else if (mkdir(cur.c_str(), 0755) != 0 && errno != EEXIST) {
                setErrnoErr("mkdir 失败", cur.c_str());
                return false;
            }
        }
        i = next + 1;
    }
    return true;
}

bool ensureParentDir(const std::string& filePath) {
    std::string dir = parentDir(filePath);
    if (dir.empty()) return true;
    return ensureDirImpl(dir);
}

bool writeOrAppendImpl(const char* path, const uint8_t* data, size_t len, bool append) {
    if (!path || path[0] == '\0') {
        setErr("文件路径为空");
        return false;
    }
    if (!ensureParentDir(path)) {
        return false;
    }
    int flags = O_WRONLY | O_CREAT | (append ? O_APPEND : O_TRUNC);
    int fd = ::open(path, flags, 0644);
    if (fd < 0) {
        setErrnoErr(append ? "追加打开文件失败" : "写入打开文件失败", path);
        return false;
    }

    size_t written = 0;
    bool ok = true;
    while (written < len) {
        ssize_t n = ::write(fd, data + written, len - written);
        if (n < 0) {
            if (errno == EINTR) continue;
            setErrnoErr("写入文件失败", path);
            ok = false;
            break;
        }
        written += static_cast<size_t>(n);
    }
    ::close(fd);
    return ok;
}

bool copySingleFile(const std::string& from, const std::string& to) {
    struct stat stFrom = {}, stTo = {};
    if (stat(from.c_str(), &stFrom) != 0) {
        setErrnoErr("源文件不存在", from.c_str());
        return false;
    }
    if (stat(to.c_str(), &stTo) == 0 && stFrom.st_dev == stTo.st_dev && stFrom.st_ino == stTo.st_ino) {
        // 源和目标是同一个文件，直接成功避免清空自身
        return true;
    }
    if (!ensureParentDir(to)) {
        return false;
    }

    int inFd = ::open(from.c_str(), O_RDONLY);
    if (inFd < 0) {
        setErrnoErr("打开源文件失败", from.c_str());
        return false;
    }
    int outFd = ::open(to.c_str(), O_WRONLY | O_CREAT | O_TRUNC, stFrom.st_mode & 0777);
    if (outFd < 0) {
        setErrnoErr("创建目标文件失败", to.c_str());
        ::close(inFd);
        return false;
    }

    std::vector<uint8_t> buf(65536);
    bool ok = true;
    while (true) {
        ssize_t n = ::read(inFd, buf.data(), buf.size());
        if (n < 0) {
            if (errno == EINTR) continue;
            setErrnoErr("读取源文件失败", from.c_str());
            ok = false;
            break;
        }
        if (n == 0) break;

        size_t written = 0;
        while (written < static_cast<size_t>(n)) {
            ssize_t w = ::write(outFd, buf.data() + written, static_cast<size_t>(n) - written);
            if (w < 0) {
                if (errno == EINTR) continue;
                setErrnoErr("写入目标文件失败", to.c_str());
                ok = false;
                break;
            }
            written += static_cast<size_t>(w);
        }
        if (!ok) break;
    }

    ::close(inFd);
    ::close(outFd);
    return ok;
}

bool copyRecursive(const std::string& from, const std::string& to) {
    struct stat st = {};
    if (lstat(from.c_str(), &st) != 0) {
        setErrnoErr("源路径不存在", from.c_str());
        return false;
    }
    if (S_ISDIR(st.st_mode)) {
        if (!ensureDirImpl(to)) return false;
        DIR* dir = opendir(from.c_str());
        if (!dir) {
            setErrnoErr("打开源目录失败", from.c_str());
            return false;
        }
        struct dirent* ent = nullptr;
        bool ok = true;
        while ((ent = readdir(dir)) != nullptr) {
            if (std::strcmp(ent->d_name, ".") == 0 || std::strcmp(ent->d_name, "..") == 0) {
                continue;
            }
            std::string subFrom = stripTrailingSlashes(from) + "/" + ent->d_name;
            std::string subTo = stripTrailingSlashes(to) + "/" + ent->d_name;
            if (!copyRecursive(subFrom, subTo)) {
                ok = false;
                break;
            }
        }
        closedir(dir);
        return ok;
    }
    return copySingleFile(from, to);
}

bool removeRecursive(const std::string& path) {
    struct stat st = {};
    // 使用 lstat 防止误跟随符号链接删除外部目录
    if (lstat(path.c_str(), &st) != 0) {
        if (errno == ENOENT) return true; // 幂等：不存在视作已删除或失败？返回 false 更贴合删除失败语义
        setErrnoErr("路径不存在", path.c_str());
        return false;
    }
    if (S_ISDIR(st.st_mode)) {
        DIR* dir = opendir(path.c_str());
        if (!dir) {
            setErrnoErr("打开目录失败", path.c_str());
            return false;
        }
        struct dirent* ent = nullptr;
        bool ok = true;
        while ((ent = readdir(dir)) != nullptr) {
            if (std::strcmp(ent->d_name, ".") == 0 || std::strcmp(ent->d_name, "..") == 0) {
                continue;
            }
            std::string child = stripTrailingSlashes(path) + "/" + ent->d_name;
            if (!removeRecursive(child)) {
                ok = false;
                break;
            }
        }
        closedir(dir);
        if (!ok) return false;
        if (rmdir(path.c_str()) != 0) {
            setErrnoErr("删除目录失败", path.c_str());
            return false;
        }
        return true;
    }
    if (unlink(path.c_str()) != 0) {
        setErrnoErr("删除文件失败", path.c_str());
        return false;
    }
    return true;
}

std::string normalizeLexicalPath(const std::string& raw) {
    std::string combined = raw;
    if (combined.empty() || combined[0] != '/') {
        char cwd[PATH_MAX];
        if (getcwd(cwd, sizeof(cwd))) {
            combined = std::string(cwd) + "/" + combined;
        } else {
            combined = "/" + combined;
        }
    }

    std::vector<std::string> parts;
    size_t i = 0;
    while (i < combined.size()) {
        while (i < combined.size() && combined[i] == '/') ++i;
        size_t j = combined.find('/', i);
        if (j == std::string::npos) j = combined.size();
        if (j > i) {
            std::string seg = combined.substr(i, j - i);
            if (seg == ".") {
                // ignore
            } else if (seg == "..") {
                if (!parts.empty()) parts.pop_back();
            } else {
                parts.push_back(seg);
            }
        }
        i = j;
    }

    if (parts.empty()) return "/";
    std::string res;
    for (const auto& seg : parts) {
        res.push_back('/');
        res.append(seg);
    }
    return res;
}

} // namespace

extern "C" {

AP_FILES_API void ap_files_free(void* ptr) {
    std::free(ptr);
}

AP_FILES_API const char* ap_files_last_error(void) {
    return gLastError.c_str();
}

AP_FILES_API int ap_files_is_file(const char* path) {
    if (!path || path[0] == '\0') return 0;
    struct stat st = {};
    return (stat(path, &st) == 0 && S_ISREG(st.st_mode)) ? 1 : 0;
}

AP_FILES_API int ap_files_is_dir(const char* path) {
    if (!path || path[0] == '\0') return 0;
    struct stat st = {};
    return (stat(path, &st) == 0 && S_ISDIR(st.st_mode)) ? 1 : 0;
}

AP_FILES_API int ap_files_is_empty_dir(const char* path) {
    if (!ap_files_is_dir(path)) return 0;
    DIR* dir = opendir(path);
    if (!dir) return 0;
    struct dirent* ent = nullptr;
    bool empty = true;
    while ((ent = readdir(dir)) != nullptr) {
        if (std::strcmp(ent->d_name, ".") != 0 && std::strcmp(ent->d_name, "..") != 0) {
            empty = false;
            break;
        }
    }
    closedir(dir);
    return empty ? 1 : 0;
}

AP_FILES_API int ap_files_exists(const char* path) {
    if (!path || path[0] == '\0') return 0;
    struct stat st = {};
    return (lstat(path, &st) == 0) ? 1 : 0;
}

AP_FILES_API int ap_files_ensure_dir(const char* path) {
    if (!path || path[0] == '\0') return 0;
    return ensureDirImpl(path) ? 1 : 0;
}

AP_FILES_API int ap_files_create(const char* path) {
    if (!path || path[0] == '\0') return 0;
    std::string p(path);
    struct stat st = {};
    if (stat(p.c_str(), &st) == 0) {
        return 1; // 已存在返回 true
    }
    // 以 '/' 结尾视为创建目录，否则创建空文件
    if (p.back() == '/') {
        return ensureDirImpl(p) ? 1 : 0;
    }
    if (!ensureParentDir(p)) {
        return 0;
    }
    int fd = ::open(p.c_str(), O_WRONLY | O_CREAT | O_EXCL, 0644);
    if (fd < 0) {
        if (errno == EEXIST) return 1;
        setErrnoErr("创建文件失败", path);
        return 0;
    }
    ::close(fd);
    return 1;
}

AP_FILES_API uint8_t* ap_files_read_bytes(const char* path, size_t* out_len) {
    if (out_len) *out_len = 0;
    if (!path || path[0] == '\0') return nullptr;

    int fd = ::open(path, O_RDONLY);
    if (fd < 0) {
        setErrnoErr("打开读取文件失败", path);
        return nullptr;
    }

    std::vector<uint8_t> data;
    struct stat st = {};
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0) {
        data.reserve(static_cast<size_t>(st.st_size));
    }

    uint8_t buf[65536];
    while (true) {
        ssize_t n = ::read(fd, buf, sizeof(buf));
        if (n < 0) {
            if (errno == EINTR) continue;
            setErrnoErr("读取文件失败", path);
            ::close(fd);
            return nullptr;
        }
        if (n == 0) break;
        data.insert(data.end(), buf, buf + n);
    }
    ::close(fd);

    uint8_t* out = static_cast<uint8_t*>(std::malloc(data.size() + 1));
    if (!out) {
        setErr("分配读取内存失败");
        return nullptr;
    }
    if (!data.empty()) {
        std::memcpy(out, data.data(), data.size());
    }
    out[data.size()] = '\0';
    if (out_len) *out_len = data.size();
    return out;
}

AP_FILES_API int ap_files_write_bytes(const char* path, const uint8_t* data, size_t len) {
    return writeOrAppendImpl(path, data, len, false) ? 1 : 0;
}

AP_FILES_API int ap_files_append_bytes(const char* path, const uint8_t* data, size_t len) {
    return writeOrAppendImpl(path, data, len, true) ? 1 : 0;
}

AP_FILES_API int ap_files_copy(const char* from_path, const char* to_path) {
    if (!from_path || !to_path || from_path[0] == '\0' || to_path[0] == '\0') {
        setErr("复制路径为空");
        return 0;
    }
    return copyRecursive(from_path, to_path) ? 1 : 0;
}

AP_FILES_API int ap_files_move(const char* from_path, const char* to_path) {
    if (!from_path || !to_path || from_path[0] == '\0' || to_path[0] == '\0') {
        setErr("移动路径为空");
        return 0;
    }
    if (!ensureParentDir(to_path)) {
        return 0;
    }
    if (std::rename(from_path, to_path) == 0) {
        return 1;
    }
    // 跨文件系统 (如 /data/local/tmp <-> /sdcard) 自动降级为 Copy + Remove
    if (errno == EXDEV) {
        if (!copyRecursive(from_path, to_path)) {
            return 0;
        }
        return removeRecursive(from_path) ? 1 : 0;
    }
    setErrnoErr("移动文件失败", from_path);
    return 0;
}

AP_FILES_API int ap_files_rename(const char* path, const char* new_name) {
    if (!path || !new_name || path[0] == '\0' || new_name[0] == '\0') {
        setErr("重命名参数为空");
        return 0;
    }
    std::string nn(new_name);
    if (nn.find('/') != std::string::npos) {
        setErr("新文件名不能包含路径分隔符 /");
        return 0;
    }
    std::string p = stripTrailingSlashes(path);
    std::string dir = parentDir(p);
    std::string target = dir.empty() ? nn : (dir == "/" ? ("/" + nn) : (dir + "/" + nn));
    if (std::rename(p.c_str(), target.c_str()) != 0) {
        setErrnoErr("重命名失败", path);
        return 0;
    }
    return 1;
}

AP_FILES_API int ap_files_remove(const char* path) {
    if (!path || path[0] == '\0') return 0;
    struct stat st = {};
    if (lstat(path, &st) != 0) {
        setErrnoErr("删除失败，路径不存在", path);
        return 0;
    }
    return removeRecursive(path) ? 1 : 0;
}

AP_FILES_API char* ap_files_get_name(const char* path) {
    if (!path || path[0] == '\0') return dupString("");
    std::string p = stripTrailingSlashes(path);
    if (p == "/") return dupString("/");
    size_t pos = p.find_last_of('/');
    return dupString(pos == std::string::npos ? p : p.substr(pos + 1));
}

AP_FILES_API char* ap_files_get_name_without_ext(const char* path) {
    char* full = ap_files_get_name(path);
    if (!full) return nullptr;
    std::string name(full);
    std::free(full);

    size_t dot = name.find_last_of('.');
    // 隐藏文件 (如 ".gitignore") 的首字符点不视为扩展名分隔符
    if (dot == std::string::npos || dot == 0) {
        return dupString(name);
    }
    return dupString(name.substr(0, dot));
}

AP_FILES_API char* ap_files_get_extension(const char* path) {
    char* full = ap_files_get_name(path);
    if (!full) return nullptr;
    std::string name(full);
    std::free(full);

    size_t dot = name.find_last_of('.');
    if (dot == std::string::npos || dot == 0 || dot + 1 >= name.size()) {
        return dupString("");
    }
    return dupString(name.substr(dot + 1));
}

AP_FILES_API char* ap_files_get_md5(const char* path) {
    if (!path || path[0] == '\0') return dupString("");
    int fd = ::open(path, O_RDONLY);
    if (fd < 0) {
        setErrnoErr("打开文件计算 MD5 失败", path);
        return dupString("");
    }

    autoplay::Md5Hasher hasher;
    uint8_t buf[65536];
    while (true) {
        ssize_t n = ::read(fd, buf, sizeof(buf));
        if (n < 0) {
            if (errno == EINTR) continue;
            setErrnoErr("读取文件计算 MD5 失败", path);
            ::close(fd);
            return dupString("");
        }
        if (n == 0) break;
        hasher.update(buf, static_cast<size_t>(n));
    }
    ::close(fd);
    return dupString(hasher.finalHex());
}

AP_FILES_API char* ap_files_abs_path(const char* relative_path) {
    if (!relative_path || relative_path[0] == '\0') return dupString("");
    char resolved[PATH_MAX];
    if (realpath(relative_path, resolved) != nullptr) {
        return dupString(resolved);
    }
    return dupString(normalizeLexicalPath(relative_path));
}

AP_FILES_API char* ap_files_list_dir(const char* path, size_t* out_count) {
    if (out_count) *out_count = 0;
    if (!path || path[0] == '\0') return nullptr;

    DIR* dir = opendir(path);
    if (!dir) {
        setErrnoErr("打开目录失败", path);
        return nullptr;
    }

    std::vector<std::string> names;
    struct dirent* ent = nullptr;
    while ((ent = readdir(dir)) != nullptr) {
        if (std::strcmp(ent->d_name, ".") == 0 || std::strcmp(ent->d_name, "..") == 0) {
            continue;
        }
        names.emplace_back(ent->d_name);
    }
    closedir(dir);

    std::sort(names.begin(), names.end());

    size_t totalBytes = 0;
    for (const auto& s : names) {
        totalBytes += s.size() + 1;
    }

    char* buf = static_cast<char*>(std::malloc(totalBytes > 0 ? totalBytes : 1));
    if (!buf) {
        setErr("分配目录列表内存失败");
        return nullptr;
    }
    if (totalBytes == 0) {
        buf[0] = '\0';
    } else {
        size_t off = 0;
        for (const auto& s : names) {
            std::memcpy(buf + off, s.data(), s.size());
            off += s.size();
            buf[off++] = '\0';
        }
    }
    if (out_count) *out_count = names.size();
    return buf;
}

} // extern "C"
