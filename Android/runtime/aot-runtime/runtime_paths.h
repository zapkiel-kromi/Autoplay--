#pragma once

#include <cstdlib>
#include <string>
#include <sys/stat.h>

inline std::string& mutableAutoplayRuntimeDir() {
    static auto* dir = new std::string([]() -> std::string {
        const char* envDir = std::getenv("AUTOPLAY_RUNTIME_DIR");
        if (envDir && *envDir) return std::string(envDir);
        return "/data/local/tmp/autoplay";
    }());
    return *dir;
}

inline const std::string& autoplayRuntimeDir() {
    return mutableAutoplayRuntimeDir();
}

inline void setAutoplayRuntimeDir(const std::string& dir) {
    if (!dir.empty()) {
        mutableAutoplayRuntimeDir() = dir;
        ::setenv("AUTOPLAY_RUNTIME_DIR", dir.c_str(), 1);
    }
}

inline bool autoplayPathIsRegularFile(const std::string& p) {
    struct stat st{};
    return (::stat(p.c_str(), &st) == 0) && S_ISREG(st.st_mode);
}

inline bool autoplayPathIsDir(const std::string& p) {
    struct stat st{};
    return (::stat(p.c_str(), &st) == 0) && S_ISDIR(st.st_mode);
}

inline std::string resolveAutoplaySoPath(const char* soName, const std::string& fallbackPath) {
    const std::string defaultTmp = std::string("/data/local/tmp/") + soName;
    if (!fallbackPath.empty() && fallbackPath != defaultTmp && autoplayPathIsRegularFile(fallbackPath)) {
        return fallbackPath;
    }
    const std::string& rtDir = autoplayRuntimeDir();
    if (!rtDir.empty()) {
        std::string cand1 = rtDir + "/" + soName;
        if (autoplayPathIsRegularFile(cand1)) return cand1;
        std::string cand2 = rtDir + "/libs/" + soName;
        if (autoplayPathIsRegularFile(cand2)) return cand2;
    }
    if (!fallbackPath.empty() && autoplayPathIsRegularFile(fallbackPath)) {
        return fallbackPath;
    }
    return fallbackPath.empty() ? defaultTmp : fallbackPath;
}
