#include "image_internal.h"

#include <arpa/inet.h>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <deque>
#include <dlfcn.h>
#include <mutex>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <unordered_map>
#include <vector>

namespace apimg {

namespace {

// ==================== NDK libmediandk.so 动态符号表 ====================

struct AMediaCodec;
struct AMediaFormat;

struct AMediaCodecBufferInfo {
    int32_t offset;
    int32_t size;
    int64_t presentationTimeUs;
    uint32_t flags;
};

static constexpr int32_t kInfoTryAgainLater = -1;
static constexpr int32_t kInfoOutputFormatChanged = -2;
static constexpr int32_t kInfoOutputBuffersChanged = -3;
static constexpr uint32_t kBufferFlagCodecConfig = 2;

struct MediaNdkApi {
    void* handle = nullptr;
    bool loaded = false;

    AMediaCodec* (*createDecoderByType)(const char* mime) = nullptr;
    int32_t (*configure)(AMediaCodec*, const AMediaFormat*, void* surface, void* crypto, uint32_t flags) = nullptr;
    int32_t (*start)(AMediaCodec*) = nullptr;
    int32_t (*stop)(AMediaCodec*) = nullptr;
    int32_t (*deleteCodec)(AMediaCodec*) = nullptr;
    ssize_t (*dequeueInputBuffer)(AMediaCodec*, int64_t timeoutUs) = nullptr;
    uint8_t* (*getInputBuffer)(AMediaCodec*, size_t idx, size_t* outSize) = nullptr;
    int32_t (*queueInputBuffer)(AMediaCodec*, size_t idx, off_t offset, size_t size, uint64_t time, uint32_t flags) = nullptr;
    ssize_t (*dequeueOutputBuffer)(AMediaCodec*, AMediaCodecBufferInfo* info, int64_t timeoutUs) = nullptr;
    uint8_t* (*getOutputBuffer)(AMediaCodec*, size_t idx, size_t* outSize) = nullptr;
    int32_t (*releaseOutputBuffer)(AMediaCodec*, size_t idx, bool render) = nullptr;
    AMediaFormat* (*getOutputFormat)(AMediaCodec*) = nullptr;

    AMediaFormat* (*formatNew)(void) = nullptr;
    int32_t (*formatDelete)(AMediaFormat*) = nullptr;
    void (*formatSetString)(AMediaFormat*, const char* name, const char* value) = nullptr;
    void (*formatSetInt32)(AMediaFormat*, const char* name, int32_t value) = nullptr;
    void (*formatSetBuffer)(AMediaFormat*, const char* name, const void* data, size_t size) = nullptr;
    bool (*formatGetInt32)(AMediaFormat*, const char* name, int32_t* out) = nullptr;

    bool ensureLoaded() {
        if (loaded) return true;
        handle = dlopen("libmediandk.so", RTLD_NOW | RTLD_LOCAL);
        if (!handle) {
            setLastError(std::string("dlopen libmediandk.so 失败: ") + (dlerror() ? dlerror() : "unknown"));
            return false;
        }
        auto load = [&](auto& fn, const char* name) -> bool {
            fn = reinterpret_cast<typename std::remove_reference<decltype(fn)>::type>(dlsym(handle, name));
            if (!fn) {
                setLastError(std::string("libmediandk.so 缺少符号: ") + name);
                return false;
            }
            return true;
        };
        if (!load(createDecoderByType, "AMediaCodec_createDecoderByType") ||
            !load(configure, "AMediaCodec_configure") ||
            !load(start, "AMediaCodec_start") ||
            !load(stop, "AMediaCodec_stop") ||
            !load(deleteCodec, "AMediaCodec_delete") ||
            !load(dequeueInputBuffer, "AMediaCodec_dequeueInputBuffer") ||
            !load(getInputBuffer, "AMediaCodec_getInputBuffer") ||
            !load(queueInputBuffer, "AMediaCodec_queueInputBuffer") ||
            !load(dequeueOutputBuffer, "AMediaCodec_dequeueOutputBuffer") ||
            !load(getOutputBuffer, "AMediaCodec_getOutputBuffer") ||
            !load(releaseOutputBuffer, "AMediaCodec_releaseOutputBuffer") ||
            !load(getOutputFormat, "AMediaCodec_getOutputFormat") ||
            !load(formatNew, "AMediaFormat_new") ||
            !load(formatDelete, "AMediaFormat_delete") ||
            !load(formatSetString, "AMediaFormat_setString") ||
            !load(formatSetInt32, "AMediaFormat_setInt32") ||
            !load(formatSetBuffer, "AMediaFormat_setBuffer") ||
            !load(formatGetInt32, "AMediaFormat_getInt32")) {
            dlclose(handle);
            handle = nullptr;
            return false;
        }
        loaded = true;
        return true;
    }
};

MediaNdkApi& mediaApi() {
    static MediaNdkApi api;
    return api;
}

inline uint64_t nowMs() {
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now().time_since_epoch()
        ).count()
    );
}

inline uint64_t nowUs() {
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::microseconds>(
            std::chrono::steady_clock::now().time_since_epoch()
        ).count()
    );
}

inline uint8_t clampByte(int v) {
    return static_cast<uint8_t>(v < 0 ? 0 : (v > 255 ? 255 : v));
}

// ==================== 高速定点 YUV420 -> NRGBA 转换（零浮点运算） ====================

void convertYuv420ToNrgba(
    const uint8_t* yuv, size_t yuvLen,
    int colorFormat, int stride, int sliceHeight,
    int cropLeft, int cropTop, int outW, int outH,
    uint8_t* dstRgba)
{
    if (stride <= 0) stride = outW;
    if (sliceHeight <= 0) sliceHeight = outH;

    const size_t yPlaneBytes = static_cast<size_t>(stride) * static_cast<size_t>(sliceHeight);
    if (yPlaneBytes >= yuvLen) return;

    const bool isPlanar = (colorFormat == 19 || colorFormat == 20 || colorFormat == 842094169);
    const bool isYv12 = (colorFormat == 842094169);
    const bool isNv21 = (colorFormat == 17);

    const uint8_t* yBase = yuv;
    const uint8_t* uPlane = nullptr;
    const uint8_t* vPlane = nullptr;
    const uint8_t* uvPlane = nullptr;
    int uvStride = stride;

    if (isPlanar) {
        uvStride = (stride + 1) / 2;
        size_t uPlaneBytes = static_cast<size_t>(uvStride) * static_cast<size_t>((sliceHeight + 1) / 2);
        if (yPlaneBytes + uPlaneBytes * 2 > yuvLen) {
            // 兼容某些解码器未按 sliceHeight 补齐色度平面的情况
            uPlaneBytes = (yuvLen - yPlaneBytes) / 2;
        }
        if (isYv12) {
            vPlane = yuv + yPlaneBytes;
            uPlane = vPlane + uPlaneBytes;
        } else {
            uPlane = yuv + yPlaneBytes;
            vPlane = uPlane + uPlaneBytes;
        }
    } else {
        uvPlane = yuv + yPlaneBytes;
    }

    // 精确 BT.601 有限范围定点系数（与 Android MediaCodec H.264 默认矩阵一致）
    // R = (298*(Y-16) + 409*(V-128) + 128) >> 8
    // G = (298*(Y-16) - 100*(U-128) - 208*(V-128) + 128) >> 8
    // B = (298*(Y-16) + 516*(U-128) + 128) >> 8
    const size_t uvMaxOff = yuvLen - yPlaneBytes;
    for (int y = 0; y < outH; ++y) {
        const int sy = cropTop + y;
        const uint8_t* yRow = yBase + static_cast<size_t>(sy) * static_cast<size_t>(stride) + cropLeft;
        uint8_t* dst = dstRgba + static_cast<size_t>(y) * static_cast<size_t>(outW) * 4;
        const int uvY = sy >> 1;

        if (isPlanar) {
            const uint8_t* uRow = uPlane + static_cast<size_t>(uvY) * static_cast<size_t>(uvStride);
            const uint8_t* vRow = vPlane + static_cast<size_t>(uvY) * static_cast<size_t>(uvStride);
            for (int x = 0; x < outW; ++x) {
                const int uvX = (cropLeft + x) >> 1;
                const int c = static_cast<int>(yRow[x]) - 16;
                const int d = static_cast<int>(uRow[uvX]) - 128;
                const int e = static_cast<int>(vRow[uvX]) - 128;
                const int c298 = 298 * c + 128;
                dst[0] = clampByte((c298 + 409 * e) >> 8);
                dst[1] = clampByte((c298 - 100 * d - 208 * e) >> 8);
                dst[2] = clampByte((c298 + 516 * d) >> 8);
                dst[3] = 255;
                dst += 4;
            }
        } else {
            const size_t uvRowOff = static_cast<size_t>(uvY) * static_cast<size_t>(uvStride);
            if (uvRowOff >= uvMaxOff) break;
            const uint8_t* uvRow = uvPlane + uvRowOff;
            for (int x = 0; x < outW; ++x) {
                const size_t uvIdx = static_cast<size_t>(((cropLeft + x) >> 1) * 2);
                int uVal = 128;
                int vVal = 128;
                if (uvRowOff + uvIdx + 1 < uvMaxOff) {
                    if (isNv21) {
                        vVal = uvRow[uvIdx];
                        uVal = uvRow[uvIdx + 1];
                    } else {
                        uVal = uvRow[uvIdx];
                        vVal = uvRow[uvIdx + 1];
                    }
                }
                const int c = static_cast<int>(yRow[x]) - 16;
                const int d = uVal - 128;
                const int e = vVal - 128;
                const int c298 = 298 * c + 128;
                dst[0] = clampByte((c298 + 409 * e) >> 8);
                dst[1] = clampByte((c298 - 100 * d - 208 * e) >> 8);
                dst[2] = clampByte((c298 + 516 * d) >> 8);
                dst[3] = 255;
                dst += 4;
            }
        }
    }
}

// ==================== 每块屏幕独立的 H.264 解码器与三缓冲帧池 ====================

struct DisplayDecoder {
    int displayId = 0;
    int width = 0;
    int height = 0;

    // 解码器当前输出格式信息
    int outWidth = 0;
    int outHeight = 0;
    int outStride = 0;
    int outSliceHeight = 0;
    int outColorFormat = 21;
    int cropLeft = 0;
    int cropTop = 0;

    AMediaCodec* codec = nullptr;
    bool configured = false;
    std::vector<uint8_t> cachedConfig;

    // 三缓冲零分配像素池：若某个 slot 被 Lua 零拷贝引用 (use_count > 1)，解码器自动写向其他空闲 slot
    static constexpr int kPoolSize = 3;
    std::shared_ptr<uint8_t> pool[kPoolSize];
    int poolW = 0;
    int poolH = 0;
    int poolCursor = 0;

    // 受全局 frameMutex 保护的最新解码帧与统计
    ImagePtr latestFrame;
    uint64_t framesDecoded = 0;
    uint64_t lastFrameMs = 0;
    bool active = true;

    ~DisplayDecoder() {
        releaseCodec();
    }

    void releaseCodec() {
        if (codec) {
            auto& api = mediaApi();
            if (api.loaded) {
                api.stop(codec);
                api.deleteCodec(codec);
            }
            codec = nullptr;
        }
        configured = false;
    }

    std::shared_ptr<uint8_t> acquireWritableBuffer(int w, int h) {
        const size_t needBytes = static_cast<size_t>(w) * static_cast<size_t>(h) * 4;
        if (poolW != w || poolH != h) {
            for (int i = 0; i < kPoolSize; ++i) {
                pool[i].reset();
            }
            poolW = w;
            poolH = h;
            poolCursor = 0;
        }
        for (int tries = 0; tries < kPoolSize; ++tries) {
            int idx = (poolCursor + tries) % kPoolSize;
            if (!pool[idx]) {
                uint8_t* raw = new (std::nothrow) uint8_t[needBytes];
                if (!raw) return nullptr;
                pool[idx] = std::shared_ptr<uint8_t>(raw, std::default_delete<uint8_t[]>());
                poolCursor = (idx + 1) % kPoolSize;
                return pool[idx];
            }
            if (pool[idx].use_count() == 1) {
                poolCursor = (idx + 1) % kPoolSize;
                return pool[idx];
            }
        }
        // 极端情况：3 个缓冲同时被用户脚本持久持有，临时分配独立缓冲，绝不覆写用户数据
        uint8_t* raw = new (std::nothrow) uint8_t[needBytes];
        if (!raw) return nullptr;
        return std::shared_ptr<uint8_t>(raw, std::default_delete<uint8_t[]>());
    }

    bool ensureConfigured(int w, int h) {
        auto& api = mediaApi();
        if (!api.ensureLoaded()) return false;

        if (configured && codec && width == w && height == h) {
            return true;
        }
        releaseCodec();

        codec = api.createDecoderByType("video/avc");
        if (!codec) {
            setLastError("AMediaCodec_createDecoderByType(video/avc) 失败");
            return false;
        }

        AMediaFormat* fmt = api.formatNew();
        api.formatSetString(fmt, "mime", "video/avc");
        api.formatSetInt32(fmt, "width", w);
        api.formatSetInt32(fmt, "height", h);
        if (!cachedConfig.empty()) {
            api.formatSetBuffer(fmt, "csd-0", cachedConfig.data(), cachedConfig.size());
        }

        int32_t st = api.configure(codec, fmt, nullptr, nullptr, 0);
        api.formatDelete(fmt);
        if (st != 0) {
            api.deleteCodec(codec);
            codec = nullptr;
            setLastError("AMediaCodec_configure 失败: code=" + std::to_string(st));
            return false;
        }

        st = api.start(codec);
        if (st != 0) {
            api.deleteCodec(codec);
            codec = nullptr;
            setLastError("AMediaCodec_start 失败: code=" + std::to_string(st));
            return false;
        }

        width = w;
        height = h;
        outWidth = w;
        outHeight = h;
        outStride = w;
        outSliceHeight = h;
        cropLeft = 0;
        cropTop = 0;
        configured = true;
        return true;
    }

    void updateOutputFormat() {
        auto& api = mediaApi();
        AMediaFormat* fmt = api.getOutputFormat(codec);
        if (!fmt) return;

        int32_t w = width, h = height, stride = width, sliceH = height, cf = 21;
        api.formatGetInt32(fmt, "width", &w);
        api.formatGetInt32(fmt, "height", &h);
        if (!api.formatGetInt32(fmt, "stride", &stride) || stride <= 0) stride = w;
        if (!api.formatGetInt32(fmt, "slice-height", &sliceH) || sliceH <= 0) sliceH = h;
        api.formatGetInt32(fmt, "color-format", &cf);

        int32_t cLeft = 0, cTop = 0, cRight = w - 1, cBottom = h - 1;
        bool hasCrop = api.formatGetInt32(fmt, "crop-left", &cLeft) &&
                       api.formatGetInt32(fmt, "crop-top", &cTop) &&
                       api.formatGetInt32(fmt, "crop-right", &cRight) &&
                       api.formatGetInt32(fmt, "crop-bottom", &cBottom);
        api.formatDelete(fmt);

        outStride = stride;
        outSliceHeight = sliceH;
        outColorFormat = cf;
        if (hasCrop && cRight >= cLeft && cBottom >= cTop) {
            cropLeft = cLeft;
            cropTop = cTop;
            outWidth = cRight - cLeft + 1;
            outHeight = cBottom - cTop + 1;
        } else {
            cropLeft = 0;
            cropTop = 0;
            outWidth = (width > 0 && width <= w) ? width : w;
            outHeight = (height > 0 && height <= h) ? height : h;
        }
    }

    bool feedPacket(int w, int h, uint32_t pktFlags, const uint8_t* data, size_t len,
                    ImagePtr& outDecoded) {
        outDecoded.reset();
        const bool isConfig = (pktFlags & 1u) != 0;
        if (isConfig) {
            cachedConfig.assign(data, data + len);
            if (!ensureConfigured(w, h)) return false;
        } else if (!configured || width != w || height != h) {
            if (!ensureConfigured(w, h)) return false;
        }

        auto& api = mediaApi();
        ssize_t inIdx = api.dequeueInputBuffer(codec, 30000);
        if (inIdx < 0) {
            // 输入缓冲满时先尝试排空输出缓冲
            drainOutput(outDecoded);
            inIdx = api.dequeueInputBuffer(codec, 15000);
            if (inIdx < 0) return false;
        }

        size_t bufSize = 0;
        uint8_t* inBuf = api.getInputBuffer(codec, static_cast<size_t>(inIdx), &bufSize);
        if (!inBuf || bufSize < len) {
            api.queueInputBuffer(codec, static_cast<size_t>(inIdx), 0, 0, nowUs(), 0);
            return false;
        }
        std::memcpy(inBuf, data, len);
        uint32_t codecFlags = isConfig ? kBufferFlagCodecConfig : 0;
        api.queueInputBuffer(codec, static_cast<size_t>(inIdx), 0, len, nowUs(), codecFlags);

        drainOutput(outDecoded);
        return true;
    }

    void drainOutput(ImagePtr& outDecoded) {
        auto& api = mediaApi();
        AMediaCodecBufferInfo info{};
        for (int iter = 0; iter < 8; ++iter) {
            int64_t waitUs = (iter == 0) ? 8000 : 0;
            ssize_t outIdx = api.dequeueOutputBuffer(codec, &info, waitUs);
            if (outIdx == kInfoOutputFormatChanged) {
                updateOutputFormat();
                continue;
            }
            if (outIdx == kInfoOutputBuffersChanged) {
                continue;
            }
            if (outIdx == kInfoTryAgainLater || outIdx < 0) {
                break;
            }

            size_t outBufSize = 0;
            uint8_t* outBuf = api.getOutputBuffer(codec, static_cast<size_t>(outIdx), &outBufSize);
            if (outBuf && info.size > 0 && outWidth > 0 && outHeight > 0) {
                auto pixelStorage = acquireWritableBuffer(outWidth, outHeight);
                if (pixelStorage) {
                    const uint8_t* yuvPtr = outBuf + info.offset;
                    const size_t yuvAvail = (info.offset >= 0 && static_cast<size_t>(info.offset) < outBufSize)
                        ? std::min(static_cast<size_t>(info.size), outBufSize - static_cast<size_t>(info.offset))
                        : 0;
                    if (yuvAvail > 0) {
                        convertYuv420ToNrgba(
                            yuvPtr, yuvAvail,
                            outColorFormat, outStride, outSliceHeight,
                            cropLeft, cropTop, outWidth, outHeight,
                            pixelStorage.get()
                        );
                        auto img = std::make_shared<ImageData>();
                        img->storage = pixelStorage;
                        img->data = pixelStorage.get();
                        img->mutableData = nullptr;
                        img->width = outWidth;
                        img->height = outHeight;
                        img->stride = outWidth * 4;
                        img->displayId = displayId;
                        img->frameSeq = framesDecoded + 1;
                        outDecoded = img;
                    }
                }
            }
            api.releaseOutputBuffer(codec, static_cast<size_t>(outIdx), false);
        }
    }
};

// ==================== 全局 Hub 接收管理器 ====================

struct StreamManager {
    std::mutex stateMutex;
    std::condition_variable frameCv;

    int hubPort = 0;
    int sockFd = -1;
    std::atomic<bool> running{false};
    std::atomic<bool> callbackEnabled{false};
    std::thread rxThread;

    std::unordered_map<int, std::unique_ptr<DisplayDecoder>> decoders;
    // 每个 displayId 只保留最新一帧待回调图像，防止回调消费慢导致内存堆积
    std::unordered_map<int, ImagePtr> pendingCallbacks;
    std::deque<int> pendingCallbackOrder;

    ~StreamManager() {
        stop();
    }

    int connect(int port) {
        if (port <= 0) {
            setLastError("无效的 Hub 端口");
            return -1;
        }
        if (running.load() && hubPort == port) {
            return 0;
        }
        stop();

        if (!mediaApi().ensureLoaded()) {
            return -1;
        }

        int fd = ::socket(AF_INET, SOCK_STREAM, 0);
        if (fd < 0) {
            setLastError("创建本地 Hub socket 失败");
            return -1;
        }
        int one = 1;
        ::setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof(one));
        int rcvBuf = 512 * 1024;
        ::setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &rcvBuf, sizeof(rcvBuf));

        sockaddr_in addr{};
        addr.sin_family = AF_INET;
        addr.sin_port = htons(static_cast<uint16_t>(port));
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);

        if (::connect(fd, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) != 0) {
            ::close(fd);
            setLastError("连接本地 H.264 Hub (127.0.0.1:" + std::to_string(port) + ") 失败");
            return -1;
        }

        {
            std::lock_guard<std::mutex> lk(stateMutex);
            hubPort = port;
            sockFd = fd;
            running.store(true);
        }
        rxThread = std::thread(&StreamManager::receiverLoop, this, fd);
        return 0;
    }

    void stop() {
        running.store(false);
        int fdToClose = -1;
        {
            std::lock_guard<std::mutex> lk(stateMutex);
            fdToClose = sockFd;
            sockFd = -1;
            hubPort = 0;
        }
        if (fdToClose >= 0) {
            ::shutdown(fdToClose, SHUT_RDWR);
            ::close(fdToClose);
        }
        if (rxThread.joinable()) {
            rxThread.join();
        }
        std::lock_guard<std::mutex> lk(stateMutex);
        decoders.clear();
        pendingCallbacks.clear();
        pendingCallbackOrder.clear();
        frameCv.notify_all();
    }

    static bool readExact(int fd, uint8_t* dst, size_t len) {
        size_t got = 0;
        while (got < len) {
            ssize_t n = ::recv(fd, dst + got, len - got, 0);
            if (n <= 0) return false;
            got += static_cast<size_t>(n);
        }
        return true;
    }

    static uint32_t readBe32(const uint8_t* p) {
        return (static_cast<uint32_t>(p[0]) << 24) |
               (static_cast<uint32_t>(p[1]) << 16) |
               (static_cast<uint32_t>(p[2]) << 8)  |
               static_cast<uint32_t>(p[3]);
    }

    void receiverLoop(int fd) {
        static constexpr uint32_t kHubMagic = 0x41504832u;
        static constexpr uint32_t kFlagStopped = 4u;

        uint8_t hdr[24];
        std::vector<uint8_t> payload;
        payload.reserve(256 * 1024);

        while (running.load()) {
            if (!readExact(fd, hdr, sizeof(hdr))) {
                break;
            }
            uint32_t magic = readBe32(hdr + 0);
            if (magic != kHubMagic) {
                break;
            }
            int32_t displayId = static_cast<int32_t>(readBe32(hdr + 4));
            int32_t width = static_cast<int32_t>(readBe32(hdr + 8));
            int32_t height = static_cast<int32_t>(readBe32(hdr + 12));
            uint32_t flags = readBe32(hdr + 16);
            uint32_t payloadLen = readBe32(hdr + 20);

            if (payloadLen > 16u * 1024u * 1024u) {
                break;
            }
            payload.resize(payloadLen);
            if (payloadLen > 0 && !readExact(fd, payload.data(), payloadLen)) {
                break;
            }

            if ((flags & kFlagStopped) != 0) {
                std::lock_guard<std::mutex> lk(stateMutex);
                decoders.erase(displayId);
                pendingCallbacks.erase(displayId);
                frameCv.notify_all();
                continue;
            }

            DisplayDecoder* dec = nullptr;
            {
                std::lock_guard<std::mutex> lk(stateMutex);
                auto& ptr = decoders[displayId];
                if (!ptr) {
                    ptr = std::make_unique<DisplayDecoder>();
                    ptr->displayId = displayId;
                }
                dec = ptr.get();
            }

            // 解码在接收线程中执行（无锁阻塞读取侧）
            ImagePtr decoded;
            if (dec && payloadLen > 0) {
                dec->feedPacket(width, height, flags, payload.data(), payloadLen, decoded);
            }

            if (decoded) {
                std::lock_guard<std::mutex> lk(stateMutex);
                auto it = decoders.find(displayId);
                if (it != decoders.end() && it->second) {
                    it->second->latestFrame = decoded;
                    it->second->framesDecoded += 1;
                    it->second->lastFrameMs = nowMs();
                    it->second->active = true;
                }
                if (callbackEnabled.load(std::memory_order_relaxed)) {
                    bool existed = (pendingCallbacks.find(displayId) != pendingCallbacks.end());
                    pendingCallbacks[displayId] = decoded;
                    if (!existed) {
                        pendingCallbackOrder.push_back(displayId);
                    }
                }
                frameCv.notify_all();
            }
        }

        running.store(false);
        std::lock_guard<std::mutex> lk(stateMutex);
        if (sockFd == fd) {
            ::close(sockFd);
            sockFd = -1;
        }
        frameCv.notify_all();
    }
};

StreamManager& manager() {
    static StreamManager mgr;
    return mgr;
}

} // namespace

int connectHub(int port) {
    return manager().connect(port);
}

void disconnectHub() {
    manager().stop();
}

int waitForFrame(int displayId, int timeoutMs) {
    auto& mgr = manager();
    std::unique_lock<std::mutex> lk(mgr.stateMutex);
    auto hasFrame = [&]() -> bool {
        auto it = mgr.decoders.find(displayId);
        return it != mgr.decoders.end() && it->second && it->second->latestFrame != nullptr;
    };
    if (hasFrame()) return 1;
    if (timeoutMs <= 0) return 0;

    bool ok = mgr.frameCv.wait_for(
        lk, std::chrono::milliseconds(timeoutMs),
        [&]() { return hasFrame() || !mgr.running.load(); }
    );
    return (ok && hasFrame()) ? 1 : 0;
}

ImagePtr getLatestFrame(int displayId) {
    auto& mgr = manager();
    std::lock_guard<std::mutex> lk(mgr.stateMutex);
    auto it = mgr.decoders.find(displayId);
    if (it == mgr.decoders.end() || !it->second) {
        return nullptr;
    }
    return it->second->latestFrame;
}

int getDecoderStats(int displayId, ApDecoderStats* out) {
    if (!out) return 0;
    std::memset(out, 0, sizeof(*out));
    out->display_id = displayId;

    auto& mgr = manager();
    std::lock_guard<std::mutex> lk(mgr.stateMutex);
    auto it = mgr.decoders.find(displayId);
    if (it == mgr.decoders.end() || !it->second) {
        return 0;
    }
    auto& d = *it->second;
    out->width = d.outWidth > 0 ? d.outWidth : d.width;
    out->height = d.outHeight > 0 ? d.outHeight : d.height;
    out->frames_decoded = d.framesDecoded;
    out->last_frame_ms = d.lastFrameMs;
    out->active = (d.active && mgr.running.load()) ? 1 : 0;
    return 1;
}

void setCallbackEnabled(bool enabled) {
    auto& mgr = manager();
    mgr.callbackEnabled.store(enabled, std::memory_order_release);
    if (!enabled) {
        std::lock_guard<std::mutex> lk(mgr.stateMutex);
        mgr.pendingCallbacks.clear();
        mgr.pendingCallbackOrder.clear();
    }
}

ImagePtr pollCallbackFrame(int* outDisplayId) {
    auto& mgr = manager();
    if (!mgr.callbackEnabled.load(std::memory_order_acquire)) {
        return nullptr;
    }
    std::lock_guard<std::mutex> lk(mgr.stateMutex);
    while (!mgr.pendingCallbackOrder.empty()) {
        int did = mgr.pendingCallbackOrder.front();
        mgr.pendingCallbackOrder.pop_front();
        auto it = mgr.pendingCallbacks.find(did);
        if (it != mgr.pendingCallbacks.end()) {
            ImagePtr img = std::move(it->second);
            mgr.pendingCallbacks.erase(it);
            if (outDisplayId) *outDisplayId = did;
            return img;
        }
    }
    return nullptr;
}

} // namespace apimg
