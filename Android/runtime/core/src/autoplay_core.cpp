#include "autoplay.h"
#include "dex_bridge.h"
#include "ncnn_loader.h"
#include "runtime_paths.h"

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <limits.h>
#include <mutex>
#include <set>
#include <string>
#include <thread>
#include <type_traits>
#include <unistd.h>
#include <vector>

namespace {

thread_local std::string tlsLastError;

void setLastError(const std::string& msg) {
    tlsLastError = msg;
}

void clearLastError() {
    tlsLastError.clear();
}

template <typename FnPtr>
bool loadSym(void* handle, FnPtr& fn, const char* soName, const char* symName, std::string& outErr) {
    fn = reinterpret_cast<FnPtr>(::dlsym(handle, symName));
    if (!fn) {
        outErr = std::string(soName) + " 缺少符号: " + symName;
        return false;
    }
    return true;
}

char* dupMallocStr(const std::string& s) {
    char* p = static_cast<char*>(std::malloc(s.size() + 1));
    if (!p) return nullptr;
    if (!s.empty()) std::memcpy(p, s.data(), s.size());
    p[s.size()] = '\0';
    return p;
}

// ==================== 全局核心状态（Immortal 单例，防止进程退出静态析构竞争） ====================

struct CoreState {
    std::mutex mu;
    DexBridge bridge;
    std::atomic<bool> initialized{false};
    std::string exePath;
    std::string savedCwd;
    std::vector<std::string> savedArgv;
};

CoreState& core() {
    static auto* s = new CoreState();
    return *s;
}

std::string stripDeletedSuffix(std::string p) {
    const std::string suffix = " (deleted)";
    if (p.size() > suffix.size() &&
        p.compare(p.size() - suffix.size(), suffix.size(), suffix) == 0) {
        p.erase(p.size() - suffix.size());
    }
    return p;
}

std::string resolveSelfExePath(const char* argv0) {
    char buf[PATH_MAX];
    ssize_t n = ::readlink("/proc/self/exe", buf, sizeof(buf) - 1);
    if (n > 0) {
        buf[n] = '\0';
        return stripDeletedSuffix(std::string(buf));
    }
    if (argv0 && *argv0) {
        char realBuf[PATH_MAX];
        if (::realpath(argv0, realBuf)) return std::string(realBuf);
        return std::string(argv0);
    }
    return "/data/local/tmp/autoplay";
}

// ==================== 1. Touch 子库懒加载 (libautoplay_touch.so) ====================

struct TouchLib {
    std::mutex mu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_touch.so";
    int displayW = 0;
    int displayH = 0;
    int displayRot = 0;

    void (*destroy_backend)(int) = nullptr;
    void (*set_display)(int, int, int) = nullptr;
    const char* (*last_error)(void) = nullptr;
    int (*down_ex)(int, int, int, int) = nullptr;
    int (*move_ex)(int, int, int, int) = nullptr;
    int (*up_ex)(int, int, int, int) = nullptr;
    int (*release_all_ex)(int) = nullptr;
    int (*click_ex)(int, int, int, int) = nullptr;
    int (*long_click_ex)(int, int, int, int, int) = nullptr;
    int (*swipe_ex)(int, int, int, int, int, int, int) = nullptr;
    int (*swipe_bezier_ex)(int, int, int, int, int, int, int) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        std::string resolved = resolveAutoplaySoPath("libautoplay_touch.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载底层触控库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, destroy_backend, "libautoplay_touch.so", "ap_touch_destroy_backend", outErr) ||
            !loadSym(h, set_display, "libautoplay_touch.so", "ap_touch_set_display", outErr) ||
            !loadSym(h, last_error, "libautoplay_touch.so", "ap_touch_last_error", outErr) ||
            !loadSym(h, down_ex, "libautoplay_touch.so", "ap_touch_down_ex", outErr) ||
            !loadSym(h, move_ex, "libautoplay_touch.so", "ap_touch_move_ex", outErr) ||
            !loadSym(h, up_ex, "libautoplay_touch.so", "ap_touch_up_ex", outErr) ||
            !loadSym(h, release_all_ex, "libautoplay_touch.so", "ap_touch_release_all_ex", outErr) ||
            !loadSym(h, click_ex, "libautoplay_touch.so", "ap_touch_click_ex", outErr) ||
            !loadSym(h, long_click_ex, "libautoplay_touch.so", "ap_touch_long_click_ex", outErr) ||
            !loadSym(h, swipe_ex, "libautoplay_touch.so", "ap_touch_swipe_ex", outErr) ||
            !loadSym(h, swipe_bezier_ex, "libautoplay_touch.so", "ap_touch_swipe_bezier_ex", outErr)) {
            ::dlclose(h);
            return false;
        }
        if (displayW > 0 && displayH > 0) {
            set_display(displayW, displayH, displayRot);
        }
        handle = h;
        return true;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            if (destroy_backend) destroy_backend(0);
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

TouchLib& touchLib() {
    static auto* s = new TouchLib();
    return *s;
}

// ==================== 2. Files 子库懒加载 (libautoplay_files.so) ====================

struct FilesLib {
    std::mutex mu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_files.so";

    void (*free_fn)(void*) = nullptr;
    const char* (*last_error)(void) = nullptr;
    int (*is_file)(const char*) = nullptr;
    int (*is_dir)(const char*) = nullptr;
    int (*is_empty_dir)(const char*) = nullptr;
    int (*exists)(const char*) = nullptr;
    int (*ensure_dir)(const char*) = nullptr;
    int (*create)(const char*) = nullptr;
    uint8_t* (*read_bytes)(const char*, size_t*) = nullptr;
    int (*write_bytes)(const char*, const uint8_t*, size_t) = nullptr;
    int (*append_bytes)(const char*, const uint8_t*, size_t) = nullptr;
    int (*copy)(const char*, const char*) = nullptr;
    int (*move)(const char*, const char*) = nullptr;
    int (*rename)(const char*, const char*) = nullptr;
    int (*remove)(const char*) = nullptr;
    char* (*get_name)(const char*) = nullptr;
    char* (*get_name_no_ext)(const char*) = nullptr;
    char* (*get_ext)(const char*) = nullptr;
    char* (*get_md5)(const char*) = nullptr;
    char* (*abs_path)(const char*) = nullptr;
    char* (*list_dir)(const char*, size_t*) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        std::string resolved = resolveAutoplaySoPath("libautoplay_files.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载文件操作库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, free_fn, "libautoplay_files.so", "ap_files_free", outErr) ||
            !loadSym(h, last_error, "libautoplay_files.so", "ap_files_last_error", outErr) ||
            !loadSym(h, is_file, "libautoplay_files.so", "ap_files_is_file", outErr) ||
            !loadSym(h, is_dir, "libautoplay_files.so", "ap_files_is_dir", outErr) ||
            !loadSym(h, is_empty_dir, "libautoplay_files.so", "ap_files_is_empty_dir", outErr) ||
            !loadSym(h, exists, "libautoplay_files.so", "ap_files_exists", outErr) ||
            !loadSym(h, ensure_dir, "libautoplay_files.so", "ap_files_ensure_dir", outErr) ||
            !loadSym(h, create, "libautoplay_files.so", "ap_files_create", outErr) ||
            !loadSym(h, read_bytes, "libautoplay_files.so", "ap_files_read_bytes", outErr) ||
            !loadSym(h, write_bytes, "libautoplay_files.so", "ap_files_write_bytes", outErr) ||
            !loadSym(h, append_bytes, "libautoplay_files.so", "ap_files_append_bytes", outErr) ||
            !loadSym(h, copy, "libautoplay_files.so", "ap_files_copy", outErr) ||
            !loadSym(h, move, "libautoplay_files.so", "ap_files_move", outErr) ||
            !loadSym(h, rename, "libautoplay_files.so", "ap_files_rename", outErr) ||
            !loadSym(h, remove, "libautoplay_files.so", "ap_files_remove", outErr) ||
            !loadSym(h, get_name, "libautoplay_files.so", "ap_files_get_name", outErr) ||
            !loadSym(h, get_name_no_ext, "libautoplay_files.so", "ap_files_get_name_without_ext", outErr) ||
            !loadSym(h, get_ext, "libautoplay_files.so", "ap_files_get_extension", outErr) ||
            !loadSym(h, get_md5, "libautoplay_files.so", "ap_files_get_md5", outErr) ||
            !loadSym(h, abs_path, "libautoplay_files.so", "ap_files_abs_path", outErr) ||
            !loadSym(h, list_dir, "libautoplay_files.so", "ap_files_list_dir", outErr)) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        return true;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

FilesLib& filesLib() {
    static auto* s = new FilesLib();
    return *s;
}

// ==================== 3. Images 子库懒加载 (libautoplay_images.so + H.264 Hub) ====================

struct ImagesLib {
    std::mutex mu;
    std::mutex hubMu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_images.so";
    int connectedHubPort = 0;
    std::set<int> startedDisplays;

    void (*free_fn)(void*) = nullptr;
    const char* (*last_error)(void) = nullptr;
    void (*release_img)(ApImageHandle*) = nullptr;
    ApImageHandle* (*retain_img)(ApImageHandle*) = nullptr;
    int (*get_info)(const ApImageHandle*, ApImageInfo*) = nullptr;

    int (*connect_hub)(int) = nullptr;
    void (*disconnect_hub)(void) = nullptr;
    int (*wait_frame)(int, int) = nullptr;
    int (*get_decoder_stats)(int, ApDecoderStats*) = nullptr;
    void (*set_callback_enabled)(int) = nullptr;
    ApImageHandle* (*poll_callback_frame)(int*) = nullptr;

    ApImageHandle* (*capture_screen)(int, int, int, int, int) = nullptr;
    int (*pixel)(int, int, int, char*) = nullptr;
    int (*cmp_color)(int, int, const char*, float, int) = nullptr;
    int (*find_color)(int, int, int, int, const char*, float, int, int, int*, int*) = nullptr;
    int (*get_color_count)(int, int, int, int, const char*, float, int) = nullptr;
    int (*detects_multi_colors)(const char*, float, int) = nullptr;
    int (*find_multi_colors)(int, int, int, int, const char*, float, int, int, int*, int*) = nullptr;
    ApPoint* (*find_multi_colors_all)(int, int, int, int, const char*, float, int, int, size_t*) = nullptr;

    ApImageHandle* (*read_from_path)(const char*) = nullptr;
    ApImageHandle* (*read_from_bytes)(const uint8_t*, size_t) = nullptr;
    ApImageHandle* (*read_from_base64)(const char*, size_t) = nullptr;
    int (*save_img)(const ApImageHandle*, const char*, int) = nullptr;
    uint8_t* (*encode_to_bytes)(const ApImageHandle*, const char*, int, size_t*) = nullptr;
    char* (*encode_to_base64)(const ApImageHandle*, const char*, int, size_t*) = nullptr;

    ApImageHandle* (*to_nrgba)(ApImageHandle*) = nullptr;
    ApImageHandle* (*clip_img)(ApImageHandle*, int, int, int, int) = nullptr;
    ApImageHandle* (*resize_img)(const ApImageHandle*, int, int) = nullptr;
    ApImageHandle* (*rotate_img)(const ApImageHandle*, int) = nullptr;
    ApImageHandle* (*grayscale_img)(const ApImageHandle*) = nullptr;
    ApImageHandle* (*apply_threshold)(const ApImageHandle*, int, int, const char*) = nullptr;
    ApImageHandle* (*apply_adaptive_threshold)(const ApImageHandle*, double, const char*, const char*, int, double) = nullptr;
    ApImageHandle* (*apply_binarization)(const ApImageHandle*, int) = nullptr;

    int (*find_image)(int, int, int, int, const uint8_t*, size_t, const ApImageHandle*, int, int, float, int, int*, int*) = nullptr;
    int (*find_image_from_image)(const ApImageHandle*, const uint8_t*, size_t, const ApImageHandle*, int, int, float, int*, int*) = nullptr;
    ApPoint* (*find_image_all)(int, int, int, int, const uint8_t*, size_t, const ApImageHandle*, int, int, float, int, size_t*) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        std::string resolved = resolveAutoplaySoPath("libautoplay_images.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载图像处理库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, free_fn, "libautoplay_images.so", "ap_img_free", outErr) ||
            !loadSym(h, last_error, "libautoplay_images.so", "ap_img_last_error", outErr) ||
            !loadSym(h, release_img, "libautoplay_images.so", "ap_img_release", outErr) ||
            !loadSym(h, retain_img, "libautoplay_images.so", "ap_img_retain", outErr) ||
            !loadSym(h, get_info, "libautoplay_images.so", "ap_img_get_info", outErr) ||
            !loadSym(h, connect_hub, "libautoplay_images.so", "ap_img_connect_hub", outErr) ||
            !loadSym(h, disconnect_hub, "libautoplay_images.so", "ap_img_disconnect_hub", outErr) ||
            !loadSym(h, wait_frame, "libautoplay_images.so", "ap_img_wait_frame", outErr) ||
            !loadSym(h, get_decoder_stats, "libautoplay_images.so", "ap_img_get_decoder_stats", outErr) ||
            !loadSym(h, set_callback_enabled, "libautoplay_images.so", "ap_img_set_callback_enabled", outErr) ||
            !loadSym(h, poll_callback_frame, "libautoplay_images.so", "ap_img_poll_callback_frame", outErr) ||
            !loadSym(h, capture_screen, "libautoplay_images.so", "ap_img_capture_screen", outErr) ||
            !loadSym(h, pixel, "libautoplay_images.so", "ap_img_pixel", outErr) ||
            !loadSym(h, cmp_color, "libautoplay_images.so", "ap_img_cmp_color", outErr) ||
            !loadSym(h, find_color, "libautoplay_images.so", "ap_img_find_color", outErr) ||
            !loadSym(h, get_color_count, "libautoplay_images.so", "ap_img_get_color_count", outErr) ||
            !loadSym(h, detects_multi_colors, "libautoplay_images.so", "ap_img_detects_multi_colors", outErr) ||
            !loadSym(h, find_multi_colors, "libautoplay_images.so", "ap_img_find_multi_colors", outErr) ||
            !loadSym(h, find_multi_colors_all, "libautoplay_images.so", "ap_img_find_multi_colors_all", outErr) ||
            !loadSym(h, read_from_path, "libautoplay_images.so", "ap_img_read_from_path", outErr) ||
            !loadSym(h, read_from_bytes, "libautoplay_images.so", "ap_img_read_from_bytes", outErr) ||
            !loadSym(h, read_from_base64, "libautoplay_images.so", "ap_img_read_from_base64", outErr) ||
            !loadSym(h, save_img, "libautoplay_images.so", "ap_img_save", outErr) ||
            !loadSym(h, encode_to_bytes, "libautoplay_images.so", "ap_img_encode_to_bytes", outErr) ||
            !loadSym(h, encode_to_base64, "libautoplay_images.so", "ap_img_encode_to_base64", outErr) ||
            !loadSym(h, to_nrgba, "libautoplay_images.so", "ap_img_to_nrgba", outErr) ||
            !loadSym(h, clip_img, "libautoplay_images.so", "ap_img_clip", outErr) ||
            !loadSym(h, resize_img, "libautoplay_images.so", "ap_img_resize", outErr) ||
            !loadSym(h, rotate_img, "libautoplay_images.so", "ap_img_rotate", outErr) ||
            !loadSym(h, grayscale_img, "libautoplay_images.so", "ap_img_grayscale", outErr) ||
            !loadSym(h, apply_threshold, "libautoplay_images.so", "ap_img_apply_threshold", outErr) ||
            !loadSym(h, apply_adaptive_threshold, "libautoplay_images.so", "ap_img_apply_adaptive_threshold", outErr) ||
            !loadSym(h, apply_binarization, "libautoplay_images.so", "ap_img_apply_binarization", outErr) ||
            !loadSym(h, find_image, "libautoplay_images.so", "ap_img_find_image", outErr) ||
            !loadSym(h, find_image_from_image, "libautoplay_images.so", "ap_img_find_image_from_image", outErr) ||
            !loadSym(h, find_image_all, "libautoplay_images.so", "ap_img_find_image_all", outErr)) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        return true;
    }

    bool ensureHubConnected(std::string& outErr) {
        if (!ensureLoaded(outErr)) return false;
        std::lock_guard<std::mutex> lock(hubMu);
        if (connectedHubPort > 0) return true;
        std::string resp, rpcErr;
        if (!core().bridge.sendCommand("IMG_STREAM_HUB_PORT", resp, rpcErr)) {
            outErr = "获取本地 H.264 Hub 端口失败: " + rpcErr;
            return false;
        }
        int port = std::atoi(resp.c_str());
        if (port <= 0) {
            outErr = "无效 Hub 端口: " + resp;
            return false;
        }
        if (connect_hub(port) != 0) {
            outErr = last_error ? last_error() : "连接 H.264 Hub 失败";
            return false;
        }
        connectedHubPort = port;
        return true;
    }

    bool ensureDisplayReady(int displayId, std::string& outErr, int waitMs = 2500) {
        if (!ensureLoaded(outErr)) return false;
        ApDecoderStats stats{};
        if (connectedHubPort > 0 && get_decoder_stats(displayId, &stats) && stats.frames_decoded > 0 && stats.active) {
            return true;
        }
        if (!ensureHubConnected(outErr)) return false;
        {
            std::lock_guard<std::mutex> lock(hubMu);
            if (startedDisplays.find(displayId) == startedDisplays.end() || !stats.active) {
                char cmd[128];
                std::snprintf(cmd, sizeof(cmd), "IMG_STREAM_START {\"displayId\":%d,\"fps\":30,\"bitrate\":4000000}", displayId);
                std::string resp, rpcErr;
                if (!core().bridge.sendCommand(cmd, resp, rpcErr)) {
                    outErr = "启动屏幕 #" + std::to_string(displayId) + " H.264 流失败: " + rpcErr;
                    return false;
                }
                startedDisplays.insert(displayId);
            }
        }
        if (wait_frame(displayId, waitMs) == 1) {
            return true;
        }
        outErr = "等待屏幕 #" + std::to_string(displayId) + " H.264 首帧解码超时";
        return false;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            if (disconnect_hub) disconnect_hub();
            ::dlclose(handle);
            handle = nullptr;
        }
        connectedHubPort = 0;
        startedDisplays.clear();
    }
};

ImagesLib& imagesLib() {
    static auto* s = new ImagesLib();
    return *s;
}

// ==================== 4. HTTPS 子库懒加载 (libautoplay_https.so) ====================

struct HttpsLib {
    std::mutex mu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_https.so";

    void (*free_fn)(void*) = nullptr;
    int (*get_fn)(const char*, int, uint8_t**, size_t*) = nullptr;
    int (*post_fn)(const char*, const uint8_t*, size_t, const char* const*, const char* const*, size_t, int, uint8_t**, size_t*) = nullptr;
    int (*post_mp_fn)(const char*, const char*, const uint8_t*, size_t, int, uint8_t**, size_t*) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        std::string resolved = resolveAutoplaySoPath("libautoplay_https.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载网络库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, free_fn, "libautoplay_https.so", "ap_https_free", outErr) ||
            !loadSym(h, get_fn, "libautoplay_https.so", "ap_https_get", outErr) ||
            !loadSym(h, post_fn, "libautoplay_https.so", "ap_https_post", outErr) ||
            !loadSym(h, post_mp_fn, "libautoplay_https.so", "ap_https_post_multipart", outErr)) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        return true;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

HttpsLib& httpsLib() {
    static auto* s = new HttpsLib();
    return *s;
}

// ==================== 5. Sys/Utils 子库懒加载 (libautoplay_sys.so) ====================

struct SysLib {
    std::mutex mu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_sys.so";

    void (*free_fn)(void*) = nullptr;
    int (*get_pid)(const char*) = nullptr;
    double (*get_mem_kb)(int) = nullptr;
    double (*get_cpu_pct)(int) = nullptr;
    int (*set_boot_start)(int, const char*, const char*, const char* const*, int, char**) = nullptr;
    char* (*shell_fn)(const char*, size_t*) = nullptr;
    int64_t (*random_fn)(int64_t, int64_t) = nullptr;
    void (*log_fn)(int, const char*, const char*) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        std::string resolved = resolveAutoplaySoPath("libautoplay_sys.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载系统工具库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, free_fn, "libautoplay_sys.so", "ap_sys_free", outErr) ||
            !loadSym(h, get_pid, "libautoplay_sys.so", "ap_sys_get_pid", outErr) ||
            !loadSym(h, get_mem_kb, "libautoplay_sys.so", "ap_sys_get_mem_kb", outErr) ||
            !loadSym(h, get_cpu_pct, "libautoplay_sys.so", "ap_sys_get_cpu_pct", outErr) ||
            !loadSym(h, set_boot_start, "libautoplay_sys.so", "ap_sys_set_boot_start", outErr) ||
            !loadSym(h, shell_fn, "libautoplay_sys.so", "ap_sys_shell", outErr) ||
            !loadSym(h, random_fn, "libautoplay_sys.so", "ap_sys_random", outErr) ||
            !loadSym(h, log_fn, "libautoplay_sys.so", "ap_sys_log", outErr)) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        return true;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

SysLib& sysLib() {
    static auto* s = new SysLib();
    return *s;
}

// ==================== 6. PP-OCR 子库懒加载 (libautoplay_ppocr.so + libncnn.so) ====================

struct PpocrLib {
    std::mutex mu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_ppocr.so";

    ApPpocrHandle* (*create_fn)(const char*, const char*, int) = nullptr;
    void (*destroy_fn)(ApPpocrHandle*) = nullptr;
    int (*detect_fn)(ApPpocrHandle*, const uint8_t*, int, int, int, int, int, const char*, ApPpocrResult**, size_t*) = nullptr;
    void (*free_results_fn)(ApPpocrResult*, size_t) = nullptr;
    const char* (*last_error_fn)(void) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        if (!ensureSharedNcnnLoaded(outErr)) return false;
        std::string resolved = resolveAutoplaySoPath("libautoplay_ppocr.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载 OCR 引擎库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, create_fn, "libautoplay_ppocr.so", "ap_ppocr_create", outErr) ||
            !loadSym(h, destroy_fn, "libautoplay_ppocr.so", "ap_ppocr_destroy", outErr) ||
            !loadSym(h, detect_fn, "libautoplay_ppocr.so", "ap_ppocr_detect_nrgba", outErr) ||
            !loadSym(h, free_results_fn, "libautoplay_ppocr.so", "ap_ppocr_free_results", outErr) ||
            !loadSym(h, last_error_fn, "libautoplay_ppocr.so", "ap_ppocr_last_error", outErr)) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        return true;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

PpocrLib& ppocrLib() {
    static auto* s = new PpocrLib();
    return *s;
}

// ==================== 7. YOLO 子库懒加载 (libautoplay_yolo.so + libncnn.so) ====================

struct YoloLib {
    std::mutex mu;
    void* handle = nullptr;
    std::string soPath = "/data/local/tmp/libautoplay_yolo.so";

    ApYoloHandle* (*create_fn)(const char*, int, const char*, const char*, const char*, float, float, int) = nullptr;
    void (*destroy_fn)(ApYoloHandle*) = nullptr;
    int (*detect_fn)(ApYoloHandle*, const uint8_t*, int, int, int, int, int, ApYoloResult**, size_t*) = nullptr;
    void (*free_results_fn)(ApYoloResult*, size_t) = nullptr;
    const char* (*last_error_fn)(void) = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        if (!ensureSharedNcnnLoaded(outErr)) return false;
        std::string resolved = resolveAutoplaySoPath("libautoplay_yolo.so", soPath);
        void* h = ::dlopen(resolved.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("加载 YOLO 引擎库失败 (") + resolved + "): " + (e ? e : "unknown");
            return false;
        }
        if (!loadSym(h, create_fn, "libautoplay_yolo.so", "ap_yolo_create", outErr) ||
            !loadSym(h, destroy_fn, "libautoplay_yolo.so", "ap_yolo_destroy", outErr) ||
            !loadSym(h, detect_fn, "libautoplay_yolo.so", "ap_yolo_detect_nrgba", outErr) ||
            !loadSym(h, free_results_fn, "libautoplay_yolo.so", "ap_yolo_free_results", outErr) ||
            !loadSym(h, last_error_fn, "libautoplay_yolo.so", "ap_yolo_last_error", outErr)) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        return true;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

YoloLib& yoloLib() {
    static auto* s = new YoloLib();
    return *s;
}

int b64CharVal(unsigned char c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}

} // namespace

namespace ap { void shutdownInvokeHandles(); }

// ==================== 1. 核心生命周期 & DEX RPC ====================

extern "C" {

void ap_core_set_runtime_dir(const char* dir) {
    if (dir && *dir) {
        setAutoplayRuntimeDir(dir);
    }
}

const char* ap_core_get_runtime_dir(void) {
    return autoplayRuntimeDir().c_str();
}

void ap_core_set_args(int argc, const char* const* argv) {
    auto& c = core();
    std::lock_guard<std::mutex> lock(c.mu);
    c.savedArgv.clear();
    for (int i = 0; i < argc; ++i) {
        c.savedArgv.emplace_back((argv && argv[i]) ? argv[i] : "");
    }
    c.exePath = resolveSelfExePath((argc > 0 && argv) ? argv[0] : nullptr);
    char cwdBuf[PATH_MAX];
    c.savedCwd = ::getcwd(cwdBuf, sizeof(cwdBuf)) ? std::string(cwdBuf) : "/data/local/tmp";
}

int ap_core_init(const char* dex_path, const char* uihost_apk_path) {
    auto& c = core();
    std::lock_guard<std::mutex> lock(c.mu);
    if (c.initialized.load(std::memory_order_acquire) && c.bridge.isRunning()) {
        clearLastError();
        return 1;
    }

    std::string resolvedDex = (dex_path && *dex_path) ? std::string(dex_path) : std::string();
    std::string resolvedApk = (uihost_apk_path && *uihost_apk_path) ? std::string(uihost_apk_path) : std::string();

    if (resolvedDex.empty()) {
        std::string rtDex = autoplayRuntimeDir() + "/autoplay.dex";
        if (autoplayPathIsRegularFile(rtDex)) {
            resolvedDex = rtDex;
        } else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay.dex")) {
            resolvedDex = "/data/local/tmp/autoplay.dex";
        }
    }
    if (resolvedApk.empty()) {
        std::string rtApk = autoplayRuntimeDir() + "/autoplay-uihost.apk";
        if (autoplayPathIsRegularFile(rtApk)) {
            resolvedApk = rtApk;
        } else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay-uihost.apk")) {
            resolvedApk = "/data/local/tmp/autoplay-uihost.apk";
        }
    }

    std::string err;
    if (!c.bridge.startFromFiles(resolvedDex, resolvedApk, err)) {
        setLastError(err);
        return 0;
    }
    c.initialized.store(true, std::memory_order_release);
    clearLastError();
    return 1;
}

int ap_core_init_from_memory(const uint8_t* dex_data, size_t dex_size,
                             const uint8_t* uihost_apk_data, size_t uihost_apk_size) {
    auto& c = core();
    std::lock_guard<std::mutex> lock(c.mu);
    if (c.initialized.load(std::memory_order_acquire) && c.bridge.isRunning()) {
        clearLastError();
        return 1;
    }
    std::string err;
    if (!c.bridge.start(dex_data, dex_size, err, uihost_apk_data, uihost_apk_size)) {
        setLastError(err);
        return 0;
    }
    c.initialized.store(true, std::memory_order_release);
    clearLastError();
    return 1;
}

int ap_core_is_initialized(void) {
    auto& c = core();
    return (c.initialized.load(std::memory_order_acquire) && c.bridge.isRunning()) ? 1 : 0;
}

void ap_core_shutdown(void) {
    auto& c = core();
    std::lock_guard<std::mutex> lock(c.mu);
    // 先释放统一句柄池中的活跃对象，再严格逆序卸载子库
    ap::shutdownInvokeHandles();
    yoloLib().unload();
    ppocrLib().unload();
    shutdownSharedNcnn();
    httpsLib().unload();
    imagesLib().unload();
    filesLib().unload();
    touchLib().unload();
    c.bridge.stop();
    sysLib().unload();
    c.initialized.store(false, std::memory_order_release);
}

int ap_core_dex_pid(void) {
    return static_cast<int>(core().bridge.dexPid());
}

int ap_core_sdk_int(void) {
    return core().bridge.sdkInt();
}

const char* ap_core_backend_name(void) {
    return core().bridge.backendName().c_str();
}

const char* ap_core_target_abi(void) {
#ifdef AUTOPLAY_TARGET_ABI
    return AUTOPLAY_TARGET_ABI;
#else
    return "unknown";
#endif
}

int64_t ap_core_now_ms(void) {
    auto now = std::chrono::steady_clock::now().time_since_epoch();
    return static_cast<int64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(now).count());
}

void ap_core_sleep(int64_t ms) {
    if (ms > 0) {
        std::this_thread::sleep_for(std::chrono::milliseconds(ms));
    }
}

void ap_core_free(void* ptr) {
    std::free(ptr);
}

const char* ap_core_last_error(void) {
    return tlsLastError.c_str();
}

int ap_dex_rpc(const char* cmd, char** out_payload, size_t* out_len) {
    if (out_payload) *out_payload = nullptr;
    if (out_len) *out_len = 0;
    if (!cmd) {
        setLastError("DEX 指令为空");
        return 0;
    }
    auto& c = core();
    if (!c.initialized.load(std::memory_order_acquire)) {
        if (!ap_core_init(nullptr, nullptr)) {
            return 0;
        }
    }
    std::string payload;
    std::string err;
    if (!c.bridge.sendCommand(cmd, payload, err)) {
        setLastError(err);
        return 0;
    }
    clearLastError();
    if (out_payload) {
        *out_payload = dupMallocStr(payload);
    }
    if (out_len) {
        *out_len = payload.size();
    }
    return 1;
}

int autoplay_native_add(int a, int b) {
    return a + b;
}

// ==================== 2. Touch (libautoplay_touch.so) ====================

void ap_touch_set_so_path(const char* path) {
    auto& t = touchLib();
    std::lock_guard<std::mutex> lock(t.mu);
    t.soPath = (path && *path) ? path : "/data/local/tmp/libautoplay_touch.so";
}

void ap_touch_set_display(int width, int height, int rotation) {
    auto& t = touchLib();
    std::lock_guard<std::mutex> lock(t.mu);
    t.displayW = width;
    t.displayH = height;
    t.displayRot = rotation;
    if (t.handle && t.set_display) {
        t.set_display(width, height, rotation);
    }
}

int ap_touch_down_ex(int backend, int x, int y, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.down_ex(backend, x, y, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_down failed");
    return 0;
}

int ap_touch_move_ex(int backend, int x, int y, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.move_ex(backend, x, y, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_move failed");
    return 0;
}

int ap_touch_up_ex(int backend, int x, int y, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.up_ex(backend, x, y, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_up failed");
    return 0;
}

int ap_touch_release_all_ex(int backend) {
    auto& t = touchLib();
    if (!t.handle) return 1;
    int rc = t.release_all_ex ? t.release_all_ex(backend) : 0;
    return rc == 0 ? 1 : 0;
}

int ap_touch_click_ex(int backend, int x, int y, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.click_ex(backend, x, y, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_click failed");
    return 0;
}

int ap_touch_long_click_ex(int backend, int x, int y, int duration_ms, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.long_click_ex(backend, x, y, duration_ms, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_long_click failed");
    return 0;
}

int ap_touch_swipe_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.swipe_ex(backend, x1, y1, x2, y2, duration_ms, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_swipe failed");
    return 0;
}

int ap_touch_swipe_bezier_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id) {
    std::string err;
    auto& t = touchLib();
    if (!t.ensureLoaded(err)) { setLastError(err); return 0; }
    int rc = t.swipe_bezier_ex(backend, x1, y1, x2, y2, duration_ms, finger_id);
    if (rc == 0) { clearLastError(); return 1; }
    setLastError(t.last_error ? t.last_error() : "touch_swipe2 failed");
    return 0;
}

// ==================== 3. Files (libautoplay_files.so) ====================

void ap_files_set_so_path(const char* path) {
    auto& f = filesLib();
    std::lock_guard<std::mutex> lock(f.mu);
    f.soPath = (path && *path) ? path : "/data/local/tmp/libautoplay_files.so";
}

void ap_files_free_buf(void* ptr) {
    if (!ptr) return;
    auto& f = filesLib();
    if (f.free_fn) f.free_fn(ptr);
    else std::free(ptr);
}

#define AP_FILES_ENSURE(retFail) \
    std::string _ferr; \
    if (!filesLib().ensureLoaded(_ferr)) { setLastError(_ferr); return (retFail); }

int ap_files_is_file(const char* path) { AP_FILES_ENSURE(0); return filesLib().is_file(path); }
int ap_files_is_dir(const char* path) { AP_FILES_ENSURE(0); return filesLib().is_dir(path); }
int ap_files_is_empty_dir(const char* path) { AP_FILES_ENSURE(0); return filesLib().is_empty_dir(path); }
int ap_files_exists(const char* path) { AP_FILES_ENSURE(0); return filesLib().exists(path); }
int ap_files_ensure_dir(const char* path) { AP_FILES_ENSURE(0); return filesLib().ensure_dir(path); }
int ap_files_create(const char* path) { AP_FILES_ENSURE(0); return filesLib().create(path); }
uint8_t* ap_files_read_bytes(const char* path, size_t* out_len) { AP_FILES_ENSURE(nullptr); return filesLib().read_bytes(path, out_len); }
int ap_files_write_bytes(const char* path, const uint8_t* data, size_t len) { AP_FILES_ENSURE(0); return filesLib().write_bytes(path, data, len); }
int ap_files_append_bytes(const char* path, const uint8_t* data, size_t len) { AP_FILES_ENSURE(0); return filesLib().append_bytes(path, data, len); }
int ap_files_copy(const char* from_path, const char* to_path) { AP_FILES_ENSURE(0); return filesLib().copy(from_path, to_path); }
int ap_files_move(const char* from_path, const char* to_path) { AP_FILES_ENSURE(0); return filesLib().move(from_path, to_path); }
int ap_files_rename(const char* path, const char* new_name) { AP_FILES_ENSURE(0); return filesLib().rename(path, new_name); }
int ap_files_remove(const char* path) { AP_FILES_ENSURE(0); return filesLib().remove(path); }
char* ap_files_get_name(const char* path) { AP_FILES_ENSURE(nullptr); return filesLib().get_name(path); }
char* ap_files_get_name_without_ext(const char* path) { AP_FILES_ENSURE(nullptr); return filesLib().get_name_no_ext(path); }
char* ap_files_get_extension(const char* path) { AP_FILES_ENSURE(nullptr); return filesLib().get_ext(path); }
char* ap_files_get_md5(const char* path) { AP_FILES_ENSURE(nullptr); return filesLib().get_md5(path); }
char* ap_files_abs_path(const char* path) { AP_FILES_ENSURE(nullptr); return filesLib().abs_path(path); }
char* ap_files_list_dir(const char* path, size_t* out_count) { AP_FILES_ENSURE(nullptr); return filesLib().list_dir(path, out_count); }

#undef AP_FILES_ENSURE

// ==================== 4. Images + H.264 Stream ====================

void ap_img_set_so_path(const char* path) {
    auto& im = imagesLib();
    std::lock_guard<std::mutex> lock(im.mu);
    im.soPath = (path && *path) ? path : "/data/local/tmp/libautoplay_images.so";
}

void ap_img_free_buf(void* ptr) {
    if (!ptr) return;
    auto& im = imagesLib();
    if (im.free_fn) im.free_fn(ptr);
    else std::free(ptr);
}

#define AP_IMG_ENSURE(retFail) \
    std::string _ierr; \
    if (!imagesLib().ensureLoaded(_ierr)) { setLastError(_ierr); return (retFail); }

#define AP_IMG_STREAM_READY(did, retFail) \
    std::string _serr; \
    if (!imagesLib().ensureDisplayReady((did), _serr)) { setLastError(_serr); return (retFail); }

int ap_img_start_stream(int display_id, int fps, int bitrate) {
    std::string err;
    auto& im = imagesLib();
    if (!im.ensureHubConnected(err)) { setLastError(err); return 0; }
    char cmd[160];
    std::snprintf(cmd, sizeof(cmd), "IMG_STREAM_START {\"displayId\":%d,\"fps\":%d,\"bitrate\":%d}",
                  display_id, fps > 0 ? fps : 30, bitrate > 0 ? bitrate : 4000000);
    std::string resp, rpcErr;
    if (!core().bridge.sendCommand(cmd, resp, rpcErr)) {
        setLastError(rpcErr);
        return 0;
    }
    {
        std::lock_guard<std::mutex> lock(im.hubMu);
        im.startedDisplays.insert(display_id);
    }
    clearLastError();
    return 1;
}

int ap_img_stop_stream(int display_id) {
    char cmd[96];
    std::snprintf(cmd, sizeof(cmd), "IMG_STREAM_STOP {\"displayId\":%d}", display_id);
    std::string resp, rpcErr;
    if (!core().bridge.sendCommand(cmd, resp, rpcErr)) {
        setLastError(rpcErr);
        return 0;
    }
    auto& im = imagesLib();
    std::lock_guard<std::mutex> lock(im.hubMu);
    if (display_id < 0) im.startedDisplays.clear();
    else im.startedDisplays.erase(display_id);
    clearLastError();
    return 1;
}

int ap_img_ensure_stream(int display_id, int wait_ms) {
    std::string err;
    if (!imagesLib().ensureDisplayReady(display_id, err, wait_ms > 0 ? wait_ms : 2500)) {
        setLastError(err);
        return 0;
    }
    clearLastError();
    return 1;
}

int ap_img_get_decoder_stats(int display_id, ApDecoderStats* out_stats) {
    AP_IMG_ENSURE(0);
    return imagesLib().get_decoder_stats(display_id, out_stats);
}

int ap_img_set_callback_enabled(int enabled) {
    AP_IMG_ENSURE(0);
    imagesLib().set_callback_enabled(enabled);
    return 1;
}

ApImageHandle* ap_img_poll_callback_frame(int* out_display_id) {
    AP_IMG_ENSURE(nullptr);
    return imagesLib().poll_callback_frame(out_display_id);
}

void ap_img_release(ApImageHandle* img) {
    if (!img) return;
    auto& im = imagesLib();
    if (im.release_img) im.release_img(img);
}

ApImageHandle* ap_img_retain(ApImageHandle* img) {
    if (!img) return nullptr;
    AP_IMG_ENSURE(nullptr);
    return imagesLib().retain_img(img);
}

int ap_img_get_info(const ApImageHandle* img, ApImageInfo* out_info) {
    if (!img || !out_info) return 0;
    AP_IMG_ENSURE(0);
    return imagesLib().get_info(img, out_info);
}

ApImageHandle* ap_img_capture_screen(int x1, int y1, int x2, int y2, int display_id) {
    AP_IMG_STREAM_READY(display_id, nullptr);
    return imagesLib().capture_screen(x1, y1, x2, y2, display_id);
}

int ap_img_pixel(int x, int y, int display_id, char* out_hex7) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().pixel(x, y, display_id, out_hex7);
}

int ap_img_cmp_color(int x, int y, const char* color_str, float sim, int display_id) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().cmp_color(x, y, color_str, sim, display_id);
}

int ap_img_find_color(int x1, int y1, int x2, int y2, const char* color_str, float sim, int dir, int display_id, int* out_x, int* out_y) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().find_color(x1, y1, x2, y2, color_str, sim, dir, display_id, out_x, out_y);
}

int ap_img_get_color_count(int x1, int y1, int x2, int y2, const char* color_str, float sim, int display_id) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().get_color_count(x1, y1, x2, y2, color_str, sim, display_id);
}

int ap_img_detects_multi_colors(const char* colors, float sim, int display_id) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().detects_multi_colors(colors, sim, display_id);
}

int ap_img_find_multi_colors(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, int* out_x, int* out_y) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().find_multi_colors(x1, y1, x2, y2, colors, sim, dir, display_id, out_x, out_y);
}

ApPoint* ap_img_find_multi_colors_all(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, size_t* out_count) {
    if (out_count) *out_count = 0;
    AP_IMG_STREAM_READY(display_id, nullptr);
    return imagesLib().find_multi_colors_all(x1, y1, x2, y2, colors, sim, dir, display_id, out_count);
}

ApImageHandle* ap_img_read_from_path(const char* path) { AP_IMG_ENSURE(nullptr); return imagesLib().read_from_path(path); }
ApImageHandle* ap_img_read_from_bytes(const uint8_t* data, size_t len) { AP_IMG_ENSURE(nullptr); return imagesLib().read_from_bytes(data, len); }
ApImageHandle* ap_img_read_from_base64(const char* b64_str, size_t len) { AP_IMG_ENSURE(nullptr); return imagesLib().read_from_base64(b64_str, len); }
int ap_img_save(const ApImageHandle* img, const char* path, int quality) { AP_IMG_ENSURE(0); return imagesLib().save_img(img, path, quality); }
uint8_t* ap_img_encode_to_bytes(const ApImageHandle* img, const char* format, int quality, size_t* out_len) { AP_IMG_ENSURE(nullptr); return imagesLib().encode_to_bytes(img, format, quality, out_len); }
char* ap_img_encode_to_base64(const ApImageHandle* img, const char* format, int quality, size_t* out_len) { AP_IMG_ENSURE(nullptr); return imagesLib().encode_to_base64(img, format, quality, out_len); }

ApImageHandle* ap_img_to_nrgba(ApImageHandle* img) { AP_IMG_ENSURE(nullptr); return imagesLib().to_nrgba(img); }
ApImageHandle* ap_img_clip(ApImageHandle* img, int x1, int y1, int x2, int y2) { AP_IMG_ENSURE(nullptr); return imagesLib().clip_img(img, x1, y1, x2, y2); }
ApImageHandle* ap_img_resize(const ApImageHandle* img, int width, int height) { AP_IMG_ENSURE(nullptr); return imagesLib().resize_img(img, width, height); }
ApImageHandle* ap_img_rotate(const ApImageHandle* img, int degree) { AP_IMG_ENSURE(nullptr); return imagesLib().rotate_img(img, degree); }
ApImageHandle* ap_img_grayscale(const ApImageHandle* img) { AP_IMG_ENSURE(nullptr); return imagesLib().grayscale_img(img); }
ApImageHandle* ap_img_apply_threshold(const ApImageHandle* img, int threshold, int max_val, const char* typ) { AP_IMG_ENSURE(nullptr); return imagesLib().apply_threshold(img, threshold, max_val, typ); }
ApImageHandle* ap_img_apply_adaptive_threshold(const ApImageHandle* img, double max_value, const char* adaptive_method, const char* threshold_type, int block_size, double c_val) { AP_IMG_ENSURE(nullptr); return imagesLib().apply_adaptive_threshold(img, max_value, adaptive_method, threshold_type, block_size, c_val); }
ApImageHandle* ap_img_apply_binarization(const ApImageHandle* img, int threshold) { AP_IMG_ENSURE(nullptr); return imagesLib().apply_binarization(img, threshold); }

int ap_img_find_image(int x1, int y1, int x2, int y2, const uint8_t* tpl_bytes, size_t tpl_len, const ApImageHandle* tpl_img_opt, int is_gray, int is_transparent, float sim, int display_id, int* out_x, int* out_y) {
    AP_IMG_STREAM_READY(display_id, 0);
    return imagesLib().find_image(x1, y1, x2, y2, tpl_bytes, tpl_len, tpl_img_opt, is_gray, is_transparent, sim, display_id, out_x, out_y);
}

int ap_img_find_image_from_image(const ApImageHandle* src, const uint8_t* tpl_bytes, size_t tpl_len, const ApImageHandle* tpl_img_opt, int is_gray, int is_transparent, float sim, int* out_x, int* out_y) {
    AP_IMG_ENSURE(0);
    return imagesLib().find_image_from_image(src, tpl_bytes, tpl_len, tpl_img_opt, is_gray, is_transparent, sim, out_x, out_y);
}

ApPoint* ap_img_find_image_all(int x1, int y1, int x2, int y2, const uint8_t* tpl_bytes, size_t tpl_len, const ApImageHandle* tpl_img_opt, int is_gray, int is_transparent, float sim, int display_id, size_t* out_count) {
    if (out_count) *out_count = 0;
    AP_IMG_STREAM_READY(display_id, nullptr);
    return imagesLib().find_image_all(x1, y1, x2, y2, tpl_bytes, tpl_len, tpl_img_opt, is_gray, is_transparent, sim, display_id, out_count);
}

#undef AP_IMG_ENSURE
#undef AP_IMG_STREAM_READY

// ==================== 5. HTTPS (libautoplay_https.so) ====================

void ap_https_free_buf(void* ptr) {
    if (!ptr) return;
    auto& h = httpsLib();
    if (h.free_fn) h.free_fn(ptr);
    else std::free(ptr);
}

int ap_https_get(const char* url, int timeout_ms, uint8_t** out_body, size_t* out_len) {
    if (out_body) *out_body = nullptr;
    if (out_len) *out_len = 0;
    std::string err;
    if (!httpsLib().ensureLoaded(err)) {
        setLastError(err);
        return 0;
    }
    return httpsLib().get_fn(url, timeout_ms, out_body, out_len);
}

int ap_https_post(const char* url, const uint8_t* body, size_t body_len,
                  const char* const* header_keys, const char* const* header_vals, size_t header_count,
                  int timeout_ms, uint8_t** out_body, size_t* out_len) {
    if (out_body) *out_body = nullptr;
    if (out_len) *out_len = 0;
    std::string err;
    if (!httpsLib().ensureLoaded(err)) {
        setLastError(err);
        return 0;
    }
    return httpsLib().post_fn(url, body, body_len, header_keys, header_vals, header_count, timeout_ms, out_body, out_len);
}

int ap_https_post_multipart(const char* url, const char* file_name,
                            const uint8_t* file_data, size_t file_len,
                            int timeout_ms, uint8_t** out_body, size_t* out_len) {
    if (out_body) *out_body = nullptr;
    if (out_len) *out_len = 0;
    std::string err;
    if (!httpsLib().ensureLoaded(err)) {
        setLastError(err);
        return 0;
    }
    return httpsLib().post_mp_fn(url, file_name, file_data, file_len, timeout_ms, out_body, out_len);
}

// ==================== 6. System & Utils ====================

void ap_sys_free_buf(void* ptr) {
    if (!ptr) return;
    auto& s = sysLib();
    if (s.free_fn) s.free_fn(ptr);
    else std::free(ptr);
}

int ap_sys_get_pid(const char* name) {
    std::string err;
    if (!sysLib().ensureLoaded(err)) { setLastError(err); return -1; }
    return sysLib().get_pid(name ? name : "");
}

double ap_sys_get_mem_kb(int pid) {
    std::string err;
    if (!sysLib().ensureLoaded(err)) { setLastError(err); return 0.0; }
    return sysLib().get_mem_kb(pid);
}

double ap_sys_get_cpu_pct(int pid) {
    std::string err;
    if (!sysLib().ensureLoaded(err)) { setLastError(err); return 0.0; }
    return sysLib().get_cpu_pct(pid);
}

int ap_sys_restart_self(void) {
    auto& c = core();
    std::string exe = c.exePath;
    if (exe.empty()) {
        exe = resolveSelfExePath(nullptr);
    }
    if (exe.empty()) {
        setLastError("无法解析当前可执行文件路径");
        return 0;
    }
    std::vector<std::string> argvCopy = c.savedArgv;
    std::printf("[Core] system.RestartSelf() 正在安全清理并重启进程: %s\n", exe.c_str());
    std::fflush(nullptr);

    ap_core_shutdown();

    std::vector<char*> cargv;
    if (argvCopy.empty()) {
        cargv.push_back(const_cast<char*>(exe.c_str()));
    } else {
        cargv.reserve(argvCopy.size() + 1);
        for (auto& a : argvCopy) cargv.push_back(const_cast<char*>(a.c_str()));
    }
    cargv.push_back(nullptr);
    ::execv(exe.c_str(), cargv.data());
    setLastError(std::strerror(errno));
    return 0;
}

int ap_sys_set_boot_start(int enable, char** out_err) {
    if (out_err) *out_err = nullptr;
    std::string err;
    if (!sysLib().ensureLoaded(err)) {
        setLastError(err);
        if (out_err) *out_err = dupMallocStr(err);
        return 0;
    }
    auto& c = core();
    std::string exe = c.exePath.empty() ? resolveSelfExePath(nullptr) : c.exePath;
    std::string cwd = c.savedCwd.empty() ? "/data/local/tmp" : c.savedCwd;
    std::vector<const char*> cargv;
    cargv.reserve(c.savedArgv.size());
    for (const auto& a : c.savedArgv) cargv.push_back(a.c_str());

    char* nativeErr = nullptr;
    int ok = sysLib().set_boot_start(enable ? 1 : 0, exe.c_str(), cwd.c_str(),
                                     cargv.empty() ? nullptr : cargv.data(),
                                     static_cast<int>(cargv.size()), &nativeErr);
    if (ok) {
        if (nativeErr) sysLib().free_fn(nativeErr);
        clearLastError();
        return 1;
    }
    std::string msg = nativeErr ? std::string(nativeErr) : "SetBootStart 失败";
    if (nativeErr) sysLib().free_fn(nativeErr);
    setLastError(msg);
    if (out_err) *out_err = dupMallocStr(msg);
    return 0;
}

char* ap_utils_shell(const char* cmd, size_t* out_len) {
    if (out_len) *out_len = 0;
    std::string err;
    if (!sysLib().ensureLoaded(err)) { setLastError(err); return nullptr; }
    return sysLib().shell_fn(cmd ? cmd : "", out_len);
}

int64_t ap_utils_random(int64_t min_val, int64_t max_val) {
    std::string err;
    if (!sysLib().ensureLoaded(err)) { setLastError(err); return min_val; }
    return sysLib().random_fn(min_val, max_val);
}

void ap_utils_log(int level, const char* tag, const char* msg) {
    std::string err;
    if (!sysLib().ensureLoaded(err)) return;
    sysLib().log_fn(level, tag ? tag : "AutoPlay", msg ? msg : "");
}

uint8_t* ap_utils_base64_decode(const char* src, size_t src_len, size_t* out_len) {
    if (out_len) *out_len = 0;
    if (!src || src_len == 0) {
        auto* p = static_cast<uint8_t*>(std::malloc(1));
        if (p) p[0] = 0;
        return p;
    }
    std::vector<uint8_t> out;
    out.reserve((src_len * 3) / 4);
    int val = 0, valb = -8;
    for (size_t i = 0; i < src_len; ++i) {
        unsigned char ch = static_cast<unsigned char>(src[i]);
        if (ch == '=') break;
        int d = b64CharVal(ch);
        if (d < 0) continue;
        val = (val << 6) + d;
        valb += 6;
        if (valb >= 0) {
            out.push_back(static_cast<uint8_t>((val >> valb) & 0xFF));
            valb -= 8;
        }
    }
    auto* buf = static_cast<uint8_t*>(std::malloc(out.size() + 1));
    if (!buf) return nullptr;
    if (!out.empty()) std::memcpy(buf, out.data(), out.size());
    buf[out.size()] = 0;
    if (out_len) *out_len = out.size();
    return buf;
}

char* ap_utils_base64_encode(const uint8_t* src, size_t src_len, size_t* out_len) {
    if (out_len) *out_len = 0;
    static const char kTbl[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if (!src || src_len == 0) {
        char* empty = static_cast<char*>(std::malloc(1));
        if (empty) empty[0] = '\0';
        return empty;
    }
    size_t encLen = ((src_len + 2) / 3) * 4;
    char* out = static_cast<char*>(std::malloc(encLen + 1));
    if (!out) return nullptr;
    size_t j = 0;
    for (size_t i = 0; i < src_len; i += 3) {
        uint32_t a = src[i];
        uint32_t b = (i + 1 < src_len) ? src[i + 1] : 0;
        uint32_t c = (i + 2 < src_len) ? src[i + 2] : 0;
        uint32_t n = (a << 16) | (b << 8) | c;
        out[j++] = kTbl[(n >> 18) & 63];
        out[j++] = kTbl[(n >> 12) & 63];
        out[j++] = (i + 1 < src_len) ? kTbl[(n >> 6) & 63] : '=';
        out[j++] = (i + 2 < src_len) ? kTbl[n & 63] : '=';
    }
    out[j] = '\0';
    if (out_len) *out_len = j;
    return out;
}

// ==================== 7. PP-OCR ====================

ApPpocrHandle* ap_ppocr_create(const char* version, const char* model_dir, int num_threads) {
    std::string err;
    if (!ppocrLib().ensureLoaded(err)) { setLastError(err); return nullptr; }
    std::string resolvedDir = (model_dir && *model_dir) ? std::string(model_dir) : std::string();
    if (resolvedDir.empty()) {
        std::string ver = (version && *version) ? std::string(version) : "v6";
        std::string cand = autoplayRuntimeDir() + "/ppocr/" + ver;
        if (autoplayPathIsDir(cand)) resolvedDir = cand;
    }
    ApPpocrHandle* h = ppocrLib().create_fn(version ? version : "v6", resolvedDir.c_str(), num_threads);
    if (!h) {
        setLastError(ppocrLib().last_error_fn ? ppocrLib().last_error_fn() : "初始化 PPOCR 失败");
    } else {
        clearLastError();
    }
    return h;
}

void ap_ppocr_destroy(ApPpocrHandle* handle) {
    if (!handle) return;
    if (ppocrLib().destroy_fn) ppocrLib().destroy_fn(handle);
}

static int runPpocrOnImageHandle(ApPpocrHandle* handle, const ApImageHandle* img,
                                 int offX, int offY, const char* color_str,
                                 ApPpocrResult** out_results, size_t* out_count) {
    if (out_results) *out_results = nullptr;
    if (out_count) *out_count = 0;
    if (!handle || !img || !ppocrLib().detect_fn) return -1;
    ApImageInfo info{};
    if (!ap_img_get_info(img, &info) || info.data_ptr == 0 || info.width <= 0 || info.height <= 0) {
        setLastError("获取图像像素信息失败");
        return -1;
    }
    return ppocrLib().detect_fn(handle, reinterpret_cast<const uint8_t*>(info.data_ptr),
                                info.width, info.height, info.stride, offX, offY,
                                color_str ? color_str : "", out_results, out_count);
}

int ap_ppocr_ocr_screen(ApPpocrHandle* handle, int x1, int y1, int x2, int y2,
                        const char* color_str, int display_id,
                        ApPpocrResult** out_results, size_t* out_count) {
    ApImageHandle* img = ap_img_capture_screen(x1, y1, x2, y2, display_id);
    if (!img) return -1;
    int rc = runPpocrOnImageHandle(handle, img, std::max(0, x1), std::max(0, y1), color_str, out_results, out_count);
    ap_img_release(img);
    return rc;
}

int ap_ppocr_ocr_image(ApPpocrHandle* handle, const ApImageHandle* img,
                       const char* color_str, ApPpocrResult** out_results, size_t* out_count) {
    return runPpocrOnImageHandle(handle, img, 0, 0, color_str, out_results, out_count);
}

int ap_ppocr_ocr_base64(ApPpocrHandle* handle, const char* b64, size_t b64_len,
                        const char* color_str, ApPpocrResult** out_results, size_t* out_count) {
    ApImageHandle* img = ap_img_read_from_base64(b64, b64_len);
    if (!img) return -1;
    int rc = runPpocrOnImageHandle(handle, img, 0, 0, color_str, out_results, out_count);
    ap_img_release(img);
    return rc;
}

int ap_ppocr_ocr_path(ApPpocrHandle* handle, const char* path,
                      const char* color_str, ApPpocrResult** out_results, size_t* out_count) {
    ApImageHandle* img = ap_img_read_from_path(path);
    if (!img) return -1;
    int rc = runPpocrOnImageHandle(handle, img, 0, 0, color_str, out_results, out_count);
    ap_img_release(img);
    return rc;
}

void ap_ppocr_free_results(ApPpocrResult* results, size_t count) {
    if (!results) return;
    if (ppocrLib().free_results_fn) ppocrLib().free_results_fn(results, count);
}

// ==================== 8. YOLO ====================

ApYoloHandle* ap_yolo_create(const char* version, int num_threads,
                             const char* param_path, const char* bin_path,
                             const char* labels_csv, float conf_thresh,
                             float nms_thresh, int target_size) {
    std::string err;
    if (!yoloLib().ensureLoaded(err)) { setLastError(err); return nullptr; }
    ApYoloHandle* h = yoloLib().create_fn(
        version ? version : "v8", num_threads,
        param_path ? param_path : "", bin_path ? bin_path : "",
        labels_csv ? labels_csv : "", conf_thresh, nms_thresh, target_size
    );
    if (!h) {
        setLastError(yoloLib().last_error_fn ? yoloLib().last_error_fn() : "初始化 YOLO 模型失败");
    } else {
        clearLastError();
    }
    return h;
}

void ap_yolo_destroy(ApYoloHandle* handle) {
    if (!handle) return;
    if (yoloLib().destroy_fn) yoloLib().destroy_fn(handle);
}

static int runYoloOnImageHandle(ApYoloHandle* handle, const ApImageHandle* img,
                                int offX, int offY,
                                ApYoloResult** out_results, size_t* out_count) {
    if (out_results) *out_results = nullptr;
    if (out_count) *out_count = 0;
    if (!handle || !img || !yoloLib().detect_fn) return -1;
    ApImageInfo info{};
    if (!ap_img_get_info(img, &info) || info.data_ptr == 0 || info.width <= 0 || info.height <= 0) {
        setLastError("获取图像像素信息失败");
        return -1;
    }
    return yoloLib().detect_fn(handle, reinterpret_cast<const uint8_t*>(info.data_ptr),
                               info.width, info.height, info.stride, offX, offY,
                               out_results, out_count);
}

int ap_yolo_detect_screen(ApYoloHandle* handle, int x1, int y1, int x2, int y2,
                          int display_id, ApYoloResult** out_results, size_t* out_count) {
    ApImageHandle* img = ap_img_capture_screen(x1, y1, x2, y2, display_id);
    if (!img) return -1;
    int rc = runYoloOnImageHandle(handle, img, std::max(0, x1), std::max(0, y1), out_results, out_count);
    ap_img_release(img);
    return rc;
}

int ap_yolo_detect_image(ApYoloHandle* handle, const ApImageHandle* img,
                         ApYoloResult** out_results, size_t* out_count) {
    return runYoloOnImageHandle(handle, img, 0, 0, out_results, out_count);
}

int ap_yolo_detect_base64(ApYoloHandle* handle, const char* b64, size_t b64_len,
                          ApYoloResult** out_results, size_t* out_count) {
    ApImageHandle* img = ap_img_read_from_base64(b64, b64_len);
    if (!img) return -1;
    int rc = runYoloOnImageHandle(handle, img, 0, 0, out_results, out_count);
    ap_img_release(img);
    return rc;
}

int ap_yolo_detect_path(ApYoloHandle* handle, const char* path,
                        ApYoloResult** out_results, size_t* out_count) {
    ApImageHandle* img = ap_img_read_from_path(path);
    if (!img) return -1;
    int rc = runYoloOnImageHandle(handle, img, 0, 0, out_results, out_count);
    ap_img_release(img);
    return rc;
}

void ap_yolo_free_results(ApYoloResult* results, size_t count) {
    if (!results) return;
    if (yoloLib().free_results_fn) yoloLib().free_results_fn(results, count);
}

} // extern "C"
