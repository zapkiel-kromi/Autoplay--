#include "bundle_extractor.h"
#include "runtime_paths.h"

#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <map>
#include <sstream>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>
#include <zlib.h>

namespace {

constexpr const char kApbkMagic[8] = {'A', 'P', 'B', 'K', '0', '0', '0', '1'};
constexpr uint8_t kApbkXorKey = 0x5A;
constexpr size_t kApbkFooterSize = 32;

uint32_t readU32LE(const uint8_t* p) {
    return static_cast<uint32_t>(p[0]) |
           (static_cast<uint32_t>(p[1]) << 8) |
           (static_cast<uint32_t>(p[2]) << 16) |
           (static_cast<uint32_t>(p[3]) << 24);
}

uint64_t readU64LE(const uint8_t* p) {
    return static_cast<uint64_t>(readU32LE(p)) |
           (static_cast<uint64_t>(readU32LE(p + 4)) << 32);
}

bool preadAll(int fd, void* dst, size_t len, off64_t offset) {
    uint8_t* out = static_cast<uint8_t*>(dst);
    size_t done = 0;
    while (done < len) {
        ssize_t n = ::pread64(fd, out + done, len - done, offset + static_cast<off64_t>(done));
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        if (n == 0) return false;
        done += static_cast<size_t>(n);
    }
    return true;
}

bool writeAllFd(int fd, const uint8_t* data, size_t len) {
    size_t done = 0;
    while (done < len) {
        ssize_t n = ::write(fd, data + done, len - done);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        done += static_cast<size_t>(n);
    }
    return true;
}

bool mkdirs(const std::string& path, mode_t mode) {
    if (path.empty()) return false;
    struct stat st{};
    if (::stat(path.c_str(), &st) == 0) {
        return S_ISDIR(st.st_mode);
    }
    size_t pos = 1;
    while (true) {
        size_t slash = path.find('/', pos);
        std::string sub = (slash == std::string::npos) ? path : path.substr(0, slash);
        if (!sub.empty()) {
            if (::mkdir(sub.c_str(), mode) != 0 && errno != EEXIST) {
                return false;
            }
            ::chmod(sub.c_str(), mode);
        }
        if (slash == std::string::npos) break;
        pos = slash + 1;
    }
    return true;
}

bool decodeZlibXor(const std::vector<uint8_t>& compXor, size_t rawSize, std::vector<uint8_t>& outRaw) {
    std::vector<uint8_t> comp(compXor.size());
    for (size_t i = 0; i < compXor.size(); ++i) {
        comp[i] = static_cast<uint8_t>(compXor[i] ^ kApbkXorKey);
    }
    outRaw.resize(rawSize);
    if (rawSize == 0) {
        return true;
    }
    uLongf destLen = static_cast<uLongf>(rawSize);
    int rc = ::uncompress(outRaw.data(), &destLen, comp.data(), static_cast<uLong>(comp.size()));
    if (rc != Z_OK || destLen != rawSize) {
        return false;
    }
    return true;
}

struct BundleEntry {
    uint64_t offset = 0;
    uint32_t compSize = 0;
    uint32_t rawSize = 0;
    uint32_t mode = 0644;
    uint32_t crc32 = 0;
    std::string relPath;
};

struct CacheStamp {
    uint64_t rawSize = 0;
    uint32_t crc32 = 0;
};

std::map<std::string, CacheStamp> loadCacheFile(const std::string& cachePath) {
    std::map<std::string, CacheStamp> out;
    FILE* fp = std::fopen(cachePath.c_str(), "rb");
    if (!fp) return out;
    char line[2048];
    while (std::fgets(line, sizeof(line), fp)) {
        size_t n = std::strlen(line);
        while (n > 0 && (line[n - 1] == '\n' || line[n - 1] == '\r')) {
            line[--n] = '\0';
        }
        char* tab1 = std::strchr(line, '\t');
        if (!tab1) continue;
        *tab1 = '\0';
        char* tab2 = std::strchr(tab1 + 1, '\t');
        if (!tab2) continue;
        *tab2 = '\0';
        CacheStamp s;
        s.rawSize = std::strtoull(tab1 + 1, nullptr, 10);
        s.crc32 = static_cast<uint32_t>(std::strtoul(tab2 + 1, nullptr, 16));
        out[std::string(line)] = s;
    }
    std::fclose(fp);
    return out;
}

void saveCacheFile(const std::string& cachePath, const std::map<std::string, CacheStamp>& stamps) {
    std::string tmp = cachePath + ".tmp";
    FILE* fp = std::fopen(tmp.c_str(), "wb");
    if (!fp) return;
    for (const auto& kv : stamps) {
        std::fprintf(fp, "%s\t%llu\t%08x\n",
                     kv.first.c_str(),
                     static_cast<unsigned long long>(kv.second.rawSize),
                     kv.second.crc32);
    }
    std::fclose(fp);
    ::chmod(tmp.c_str(), 0644);
    ::rename(tmp.c_str(), cachePath.c_str());
}

bool isSafeRelPath(const std::string& rel) {
    if (rel.empty() || rel[0] == '/' || rel[0] == '\\') return false;
    if (rel.find("..") != std::string::npos) return false;
    return true;
}

} // namespace

bool extractSelfBundle(SelfBundleInfo& outInfo, std::string& outError) {
    outInfo = SelfBundleInfo{};
    int fd = ::open("/proc/self/exe", O_RDONLY);
    if (fd < 0) {
        return true; // 无法读取自身时不阻断基础外壳模式
    }

    struct stat st{};
    if (::fstat(fd, &st) != 0 || st.st_size < static_cast<off_t>(kApbkFooterSize)) {
        ::close(fd);
        return true;
    }

    const uint64_t fileSize = static_cast<uint64_t>(st.st_size);
    uint8_t footer[kApbkFooterSize];
    if (!preadAll(fd, footer, kApbkFooterSize, static_cast<off64_t>(fileSize - kApbkFooterSize))) {
        ::close(fd);
        return true;
    }

    if (std::memcmp(footer, kApbkMagic, 8) != 0) {
        ::close(fd);
        return true; // 无自解压包，走普通基础外壳模式
    }

    const uint64_t bundleStartOff = readU64LE(footer + 8);
    const uint64_t manifestOff = readU64LE(footer + 16);
    const uint32_t manifestCompSz = readU32LE(footer + 24);
    const uint32_t manifestRawSz = readU32LE(footer + 28);

    if (manifestOff < bundleStartOff ||
        manifestOff + manifestCompSz > fileSize - kApbkFooterSize ||
        manifestRawSz == 0 || manifestRawSz > 16u * 1024u * 1024u) {
        ::close(fd);
        outError = "自解压包头信息损坏 (APBK0001)";
        return false;
    }

    std::vector<uint8_t> compManifest(manifestCompSz);
    if (!preadAll(fd, compManifest.data(), manifestCompSz, static_cast<off64_t>(manifestOff))) {
        ::close(fd);
        outError = "读取自解压包清单失败";
        return false;
    }

    std::vector<uint8_t> rawManifest;
    if (!decodeZlibXor(compManifest, manifestRawSz, rawManifest)) {
        ::close(fd);
        outError = "解压自解压包清单失败";
        return false;
    }

    std::string manifestText(reinterpret_cast<const char*>(rawManifest.data()), rawManifest.size());
    std::istringstream iss(manifestText);
    std::string line;
    std::string entryRel;
    std::vector<BundleEntry> entries;

    while (std::getline(iss, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (line.empty()) continue;
        if (line.rfind("ABI ", 0) == 0) {
            outInfo.abi = line.substr(4);
        } else if (line.rfind("ENTRY ", 0) == 0) {
            entryRel = line.substr(6);
        } else if (line.rfind("FILE ", 0) == 0) {
            // FILE <offset> <compSize> <rawSize> <modeOctal> <crc32Hex> <relPath>
            const char* p = line.c_str() + 5;
            char* end = nullptr;
            BundleEntry e;
            e.offset = std::strtoull(p, &end, 10);
            if (!end || *end != ' ') continue;
            e.compSize = static_cast<uint32_t>(std::strtoul(end + 1, &end, 10));
            if (!end || *end != ' ') continue;
            e.rawSize = static_cast<uint32_t>(std::strtoul(end + 1, &end, 10));
            if (!end || *end != ' ') continue;
            e.mode = static_cast<uint32_t>(std::strtoul(end + 1, &end, 8));
            if (!end || *end != ' ') continue;
            e.crc32 = static_cast<uint32_t>(std::strtoul(end + 1, &end, 16));
            if (!end || *end != ' ') continue;
            e.relPath = std::string(end + 1);
            if (isSafeRelPath(e.relPath)) {
                entries.push_back(std::move(e));
            }
        }
    }

    // 目标释放目录固定为 /data/local/tmp/autoplay；若该路径恰好被同名可执行文件占用则安全降级
    std::string extractDir = "/data/local/tmp/autoplay";
    if (autoplayPathIsRegularFile(extractDir)) {
        extractDir = "/data/local/tmp/autoplay_rt";
        std::fprintf(stderr, "[Shell] 提示：/data/local/tmp/autoplay 为当前可执行文件，已改释放至 %s\n",
                     extractDir.c_str());
    }

    if (!mkdirs(extractDir, 0755)) {
        ::close(fd);
        outError = "创建释放目录失败 (" + extractDir + "): " + std::strerror(errno);
        return false;
    }

    const std::string cachePath = extractDir + "/.apbk_cache";
    std::map<std::string, CacheStamp> oldCache = loadCacheFile(cachePath);
    std::map<std::string, CacheStamp> newCache = oldCache;
    const pid_t selfPid = ::getpid();

    outInfo.hasBundle = true;
    outInfo.extractDir = extractDir;
    outInfo.totalFiles = entries.size();

    for (const auto& e : entries) {
        const std::string dstPath = extractDir + "/" + e.relPath;
        size_t lastSlash = dstPath.rfind('/');
        if (lastSlash != std::string::npos) {
            std::string parentDir = dstPath.substr(0, lastSlash);
            if (!mkdirs(parentDir, 0755)) {
                ::close(fd);
                outError = "创建子目录失败: " + parentDir;
                return false;
            }
        }

        // 检查增量缓存：文件已存在且大小 + CRC32 均一致则跳过写入
        bool reuseExisting = false;
        auto it = oldCache.find(e.relPath);
        if (it != oldCache.end() && it->second.rawSize == e.rawSize && it->second.crc32 == e.crc32) {
            struct stat dstSt{};
            if (::stat(dstPath.c_str(), &dstSt) == 0 && S_ISREG(dstSt.st_mode) &&
                static_cast<uint64_t>(dstSt.st_size) == e.rawSize) {
                reuseExisting = true;
            }
        }

        if (reuseExisting) {
            outInfo.cachedFiles++;
        } else {
            if (bundleStartOff + e.offset + e.compSize > manifestOff) {
                ::close(fd);
                outError = "自解压条目越界: " + e.relPath;
                return false;
            }
            std::vector<uint8_t> compBuf(e.compSize);
            if (e.compSize > 0 &&
                !preadAll(fd, compBuf.data(), e.compSize, static_cast<off64_t>(bundleStartOff + e.offset))) {
                ::close(fd);
                outError = "读取自解压条目失败: " + e.relPath;
                return false;
            }
            std::vector<uint8_t> rawBuf;
            if (!decodeZlibXor(compBuf, e.rawSize, rawBuf)) {
                ::close(fd);
                outError = "解压条目失败: " + e.relPath;
                return false;
            }
            uint32_t actualCrc = static_cast<uint32_t>(
                ::crc32(0L, rawBuf.empty() ? Z_NULL : rawBuf.data(), static_cast<uInt>(rawBuf.size())));
            if (e.crc32 != 0 && actualCrc != e.crc32) {
                ::close(fd);
                outError = "自解压条目 CRC32 校验失败: " + e.relPath;
                return false;
            }

            std::string tmpPath = dstPath + ".tmp." + std::to_string(selfPid);
            ::unlink(tmpPath.c_str());
            int outFd = ::open(tmpPath.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0644);
            if (outFd < 0) {
                ::close(fd);
                outError = "写入释放文件失败 (" + dstPath + "): " + std::strerror(errno);
                return false;
            }
            bool ok = rawBuf.empty() || writeAllFd(outFd, rawBuf.data(), rawBuf.size());
            ::close(outFd);
            if (!ok) {
                ::unlink(tmpPath.c_str());
                ::close(fd);
                outError = "写入释放文件数据失败: " + dstPath;
                return false;
            }
            mode_t fmode = static_cast<mode_t>(e.mode ? e.mode : 0644);
            if (e.relPath == "autoplay.dex") {
                fmode = 0444; // Android 14+ 要求动态加载的 DEX 为只读权限
            }
            ::chmod(tmpPath.c_str(), fmode);
            // 若旧文件为只读（如 0444 autoplay.dex），先 unlink 再 rename 确保覆盖成功
            ::unlink(dstPath.c_str());
            if (::rename(tmpPath.c_str(), dstPath.c_str()) != 0) {
                ::unlink(tmpPath.c_str());
                ::close(fd);
                outError = "替换释放文件失败: " + dstPath;
                return false;
            }
            newCache[e.relPath] = CacheStamp{e.rawSize, e.crc32};
            outInfo.extractedFiles++;
        }

        if (e.relPath == "autoplay.dex") {
            outInfo.dexPath = dstPath;
        } else if (e.relPath == "autoplay-uihost.apk") {
            outInfo.uiHostApkPath = dstPath;
        }
    }

    ::close(fd);
    saveCacheFile(cachePath, newCache);

    if (!entryRel.empty() && isSafeRelPath(entryRel)) {
        outInfo.entryPath = extractDir + "/" + entryRel;
    }
    return true;
}
