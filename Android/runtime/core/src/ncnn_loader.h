#pragma once

#include "runtime_paths.h"

#include <dlfcn.h>
#include <mutex>
#include <string>
#include <vector>

struct SharedNcnnRuntime {
    std::mutex mu;
    void* handle = nullptr;

    bool ensureLoaded(std::string& outErr) {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) return true;
        std::vector<std::string> candidates;
        const std::string& rtDir = autoplayRuntimeDir();
        if (!rtDir.empty()) {
            candidates.push_back(rtDir + "/libncnn.so");
            candidates.push_back(rtDir + "/libs/libncnn.so");
        }
        candidates.push_back("/data/local/tmp/libncnn.so");
        candidates.push_back("./libncnn.so");
        candidates.push_back("libncnn.so");

        const char* lastErr = nullptr;
        for (const auto& path : candidates) {
            void* h = ::dlopen(path.c_str(), RTLD_NOW | RTLD_GLOBAL);
            if (h) {
                handle = h;
                return true;
            }
            lastErr = ::dlerror();
        }
        outErr = std::string("加载共享推理底座 libncnn.so 失败: ") +
                 (lastErr ? lastErr : "unknown");
        return false;
    }

    void unload() {
        std::lock_guard<std::mutex> lock(mu);
        if (handle) {
            ::dlclose(handle);
            handle = nullptr;
        }
    }
};

inline SharedNcnnRuntime& sharedNcnnRuntime() {
    static auto* rt = new SharedNcnnRuntime();
    return *rt;
}

inline bool ensureSharedNcnnLoaded(std::string& outErr) {
    return sharedNcnnRuntime().ensureLoaded(outErr);
}

inline void shutdownSharedNcnn() {
    sharedNcnnRuntime().unload();
}
