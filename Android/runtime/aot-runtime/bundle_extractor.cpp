#include "bundle_extractor.h"
#include "runtime_paths.h"

#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <map>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>
#include <zlib.h>

namespace {

constexpr size_t kApbkFooterSize = 32;

inline uint64_t splitMix64(uint64_t x) {
    x ^= x >> 30;
    x *= 0xbf58476d1ce4e5b9ULL;
    x ^= x >> 27;
    x *= 0x94d049bb133111ebULL;
    return x ^ (x >> 31);
}

inline void streamXor(uint8_t* buf, size_t len, uint64_t seed) {
    uint64_t ks = splitMix64(seed);
    for (size_t i = 0; i < len; ++i) {
        if ((i & 7u) == 0 && i > 0) {
            ks = splitMix64(ks ^ static_cast<uint64_t>(i));
        }
        buf[i] ^= static_cast<uint8_t>((ks >> ((i & 7u) * 8u)) & 0xFFu);
    }
}

uint16_t readU16LE(const uint8_t* p) {
    return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8);
}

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

bool decodeZlibStream(std::vector<uint8_t> compEnc, uint64_t streamSeed, size_t rawSize, std::vector<uint8_t>& outRaw) {
    streamXor(compEnc.data(), compEnc.size(), streamSeed);
    outRaw.resize(rawSize);
    if (rawSize == 0) {
        return true;
    }
    uLongf destLen = static_cast<uLongf>(rawSize);
    int rc = ::uncompress(outRaw.data(), &destLen, compEnc.data(), static_cast<uLong>(compEnc.size()));
    return (rc == Z_OK && destLen == rawSize);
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

bool parseBinaryManifest(const std::vector<uint8_t>& raw, std::vector<BundleEntry>& outEntries) {
    if (raw.size() < 4) return false;
    size_t pos = 0;
    uint32_t count = readU32LE(raw.data());
    pos += 4;
    if (count > 8192) return false;
    outEntries.reserve(count);
    for (uint32_t i = 0; i < count; ++i) {
        if (pos + 26 > raw.size()) return false;
        BundleEntry e;
        e.offset = readU64LE(raw.data() + pos); pos += 8;
        e.compSize = readU32LE(raw.data() + pos); pos += 4;
        e.rawSize = readU32LE(raw.data() + pos); pos += 4;
        e.mode = readU32LE(raw.data() + pos); pos += 4;
        e.crc32 = readU32LE(raw.data() + pos); pos += 4;
        uint16_t plen = readU16LE(raw.data() + pos); pos += 2;
        if (pos + plen > raw.size()) return false;
        e.relPath.assign(reinterpret_cast<const char*>(raw.data() + pos), plen);
        pos += plen;
        if (isSafeRelPath(e.relPath)) {
            outEntries.push_back(std::move(e));
        }
    }
    return true;
}

#ifndef AP_BN_M0
#define AP_BN_M0 0x313030304B425041ULL
#define AP_BN_M1 0x0ULL
#define AP_BN_K0 0x5A5A5A5A5A5A5A5AULL
#define AP_BN_K1 0x0ULL
#endif

} // namespace

bool extractSelfBundle(SelfBundleInfo& outInfo, std::string& outError) {
    outInfo = SelfBundleInfo{};
    int fd = ::open("/proc/self/exe", O_RDONLY);
    if (fd < 0) {
        return true;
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

    // 运行期经 volatile 屏障重组每次构建随机的 8 字节魔数与 64 位流种子
    volatile uint64_t m0 = AP_BN_M0;
    volatile uint64_t m1 = AP_BN_M1;
    volatile uint64_t k0 = AP_BN_K0;
    volatile uint64_t k1 = AP_BN_K1;
    const uint64_t expectedMagic = m0 ^ m1;
    const uint64_t streamSeed = k0 ^ k1;

    streamXor(footer, kApbkFooterSize, streamSeed ^ 0xd1b54a32d192ed03ULL);
    if (readU64LE(footer) != expectedMagic) {
        ::close(fd);
        return true; // 无尾部资源包，直接以精简薄包模式运行
    }

    const uint64_t bundleStartOff = readU64LE(footer + 8);
    const uint64_t manifestOff = readU64LE(footer + 16);
    const uint32_t manifestCompSz = readU32LE(footer + 24);
    const uint32_t manifestRawSz = readU32LE(footer + 28);

    if (manifestOff < bundleStartOff ||
        manifestOff + manifestCompSz > fileSize - kApbkFooterSize ||
        manifestRawSz == 0 || manifestRawSz > 16u * 1024u * 1024u) {
        ::close(fd);
        outError = "B1";
        return false;
    }

    std::vector<uint8_t> compManifest(manifestCompSz);
    if (!preadAll(fd, compManifest.data(), manifestCompSz, static_cast<off64_t>(manifestOff))) {
        ::close(fd);
        outError = "B2";
        return false;
    }

    std::vector<uint8_t> rawManifest;
    const uint64_t manSeed = streamSeed ^ (manifestOff * 0x94d049bb133111ebULL) ^ static_cast<uint64_t>(manifestRawSz);
    if (!decodeZlibStream(std::move(compManifest), manSeed, manifestRawSz, rawManifest)) {
        ::close(fd);
        outError = "B3";
        return false;
    }

    std::vector<BundleEntry> entries;
    if (!parseBinaryManifest(rawManifest, entries)) {
        ::close(fd);
        outError = "B4";
        return false;
    }

    std::string extractDir = "/data/local/tmp/autoplay";
    if (autoplayPathIsRegularFile(extractDir)) {
        extractDir = "/data/local/tmp/autoplay_rt";
    }

    if (!mkdirs(extractDir, 0755)) {
        ::close(fd);
        outError = "B5";
        return false;
    }

    const std::string cachePath = extractDir + "/.rt_cache";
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
                outError = "B6";
                return false;
            }
        }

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
                outError = "B7";
                return false;
            }
            std::vector<uint8_t> compBuf(e.compSize);
            if (e.compSize > 0 &&
                !preadAll(fd, compBuf.data(), e.compSize, static_cast<off64_t>(bundleStartOff + e.offset))) {
                ::close(fd);
                outError = "B8";
                return false;
            }
            std::vector<uint8_t> rawBuf;
            const uint64_t entSeed = streamSeed ^ (e.offset * 0x9e3779b97f4a7c15ULL) ^
                                     (static_cast<uint64_t>(e.rawSize) * 0xbf58476d1ce4e5b9ULL);
            if (!decodeZlibStream(std::move(compBuf), entSeed, e.rawSize, rawBuf)) {
                ::close(fd);
                outError = "B9";
                return false;
            }
            uint32_t actualCrc = static_cast<uint32_t>(
                ::crc32(0L, rawBuf.empty() ? Z_NULL : rawBuf.data(), static_cast<uInt>(rawBuf.size())));
            if (e.crc32 != 0 && actualCrc != e.crc32) {
                ::close(fd);
                outError = "B10";
                return false;
            }

            std::string tmpPath = dstPath + ".tmp." + std::to_string(selfPid);
            ::unlink(tmpPath.c_str());
            int outFd = ::open(tmpPath.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0644);
            if (outFd < 0) {
                ::close(fd);
                outError = "B11";
                return false;
            }
            bool ok = rawBuf.empty() || writeAllFd(outFd, rawBuf.data(), rawBuf.size());
            ::close(outFd);
            if (!ok) {
                ::unlink(tmpPath.c_str());
                ::close(fd);
                outError = "B12";
                return false;
            }
            mode_t fmode = static_cast<mode_t>(e.mode ? e.mode : 0644);
            if (e.relPath == "autoplay.dex") {
                fmode = 0444;
            }
            ::chmod(tmpPath.c_str(), fmode);
            ::unlink(dstPath.c_str());
            if (::rename(tmpPath.c_str(), dstPath.c_str()) != 0) {
                ::unlink(tmpPath.c_str());
                ::close(fd);
                outError = "B13";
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
    return true;
}
