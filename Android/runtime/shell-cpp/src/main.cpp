#include "bundle_extractor.h"
#include "embedded_sdk.h"
#include "lua_thread.h"
#include "runtime_paths.h"

#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <lua.hpp>
#include <signal.h>
#include <string>
#include <type_traits>
#include <unistd.h>
#include <vector>

namespace {

struct CoreSoApi {
    void* handle = nullptr;
    std::string loadedPath;

    void (*set_runtime_dir)(const char*) = nullptr;
    void (*set_args)(int, const char* const*) = nullptr;
    int (*init)(const char*, const char*) = nullptr;
    void (*shutdown)(void) = nullptr;
    int (*dex_pid)(void) = nullptr;
    int (*sdk_int)(void) = nullptr;
    const char* (*backend_name)(void) = nullptr;
    const char* (*last_error)(void) = nullptr;

    bool load(const std::string& path, std::string& outErr) {
        void* h = ::dlopen(path.c_str(), RTLD_NOW | RTLD_GLOBAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("dlopen(") + path + ") 失败: " + (e ? e : "unknown");
            return false;
        }
        auto sym = [&](auto& fn, const char* name) -> bool {
            fn = reinterpret_cast<typename std::remove_reference<decltype(fn)>::type>(::dlsym(h, name));
            if (!fn) {
                outErr = std::string("libautoplay.so 缺少核心符号: ") + name;
                return false;
            }
            return true;
        };
        if (!sym(set_runtime_dir, "ap_core_set_runtime_dir") ||
            !sym(set_args, "ap_core_set_args") ||
            !sym(init, "ap_core_init") ||
            !sym(shutdown, "ap_core_shutdown") ||
            !sym(dex_pid, "ap_core_dex_pid") ||
            !sym(sdk_int, "ap_core_sdk_int") ||
            !sym(backend_name, "ap_core_backend_name") ||
            !sym(last_error, "ap_core_last_error")) {
            ::dlclose(h);
            return false;
        }
        handle = h;
        loadedPath = path;
        return true;
    }
};

CoreSoApi gCore;
std::atomic<bool> gStopping(false);
int gMainArgc = 0;
char** gMainArgv = nullptr;
std::string gBundleExtractDir;
std::vector<uint8_t> gSdkBcBytes;

std::vector<uint8_t> decodeAsset(const uint8_t* data, size_t size, uint8_t xorKey) {
    std::vector<uint8_t> out(size);
    for (size_t i = 0; i < size; ++i) {
        out[i] = static_cast<uint8_t>(data[i] ^ xorKey);
    }
    return out;
}

// 中断感知的睡眠（供单文件代理 autoplay.lua 调用）
int l_threadSleep(lua_State* L) {
    long ms = static_cast<long>(luaL_checkinteger(L, 1));
    if (!autoplayThreadSleepMs(ms)) {
        return luaL_error(L, "__AUTOPLAY_THREAD_INTERRUPTED__");
    }
    return 0;
}

void initAutoPlayLuaState(lua_State* L) {
    // 1. 传递 libautoplay.so 路径与中断感知 sleep 给极简 Lua 代理
    lua_pushlstring(L, gCore.loadedPath.data(), gCore.loadedPath.size());
    lua_setglobal(L, "__AUTOPLAY_SO_PATH");

    lua_pushcfunction(L, l_threadSleep);
    lua_setglobal(L, "__autoplay_thread_sleep");

    // 2. 加载内嵌的极简 Lua 代理字节码（autoplay.lua -> ap_invoke / ap_invoke_obj）
    if (!gSdkBcBytes.empty()) {
        if (luaL_loadbuffer(L, reinterpret_cast<const char*>(gSdkBcBytes.data()),
                            gSdkBcBytes.size(), "@autoplay.lua") != LUA_OK ||
            lua_pcall(L, 0, 0, 0) != LUA_OK) {
            std::fprintf(stderr, "[Shell] 初始化 Lua 代理失败: %s\n", lua_tostring(L, -1));
            lua_pop(L, 1);
        }
    }

    // 3. 多线程管理器（子线程复用同一 initAutoPlayLuaState，共享 libautoplay.so 单例）
    registerLuaThreadApi(L);

    // 4. 传递命令行参数到 Lua 全局 arg 表
    lua_newtable(L);
    for (int i = 0; i < gMainArgc; ++i) {
        lua_pushstring(L, gMainArgv[i]);
        lua_rawseti(L, -2, i);
    }
    lua_setglobal(L, "arg");

    // 5. 自解压模式下自动补充 package.path / package.cpath
    if (!gBundleExtractDir.empty()) {
        lua_getglobal(L, "package");
        if (lua_istable(L, -1)) {
            lua_getfield(L, -1, "path");
            const char* curPath = lua_tostring(L, -1);
            std::string newPath = gBundleExtractDir + "/scripts/?.lua;" +
                                  gBundleExtractDir + "/scripts/?/init.lua;" +
                                  gBundleExtractDir + "/ui/?.lua;" +
                                  gBundleExtractDir + "/ui/?/init.lua;";
            if (curPath && *curPath) newPath += curPath;
            lua_pop(L, 1);
            lua_pushlstring(L, newPath.data(), newPath.size());
            lua_setfield(L, -2, "path");

            lua_getfield(L, -1, "cpath");
            const char* curCpath = lua_tostring(L, -1);
            std::string newCpath = gBundleExtractDir + "/libs/?.so;" + gBundleExtractDir + "/?.so;";
            if (curCpath && *curCpath) newCpath += curCpath;
            lua_pop(L, 1);
            lua_pushlstring(L, newCpath.data(), newCpath.size());
            lua_setfield(L, -2, "cpath");
        }
        lua_pop(L, 1);
    }
}

void handleSignal(int sig) {
    if (gStopping.exchange(true)) {
        _exit(128 + sig);
    }
    if (gCore.shutdown) {
        gCore.shutdown();
    }
    _exit(128 + sig);
}

} // namespace

int main(int argc, char** argv) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    setvbuf(stderr, nullptr, _IONBF, 0);

    std::printf("[Shell] AutoPlay 轻量外壳启动 | PID=%d | ABI=%s\n",
                static_cast<int>(::getpid()), AUTOPLAY_TARGET_ABI);

    signal(SIGINT, handleSignal);
    signal(SIGTERM, handleSignal);
    signal(SIGHUP, handleSignal);

    // 0. 释放尾部 APBK0001 资源包（离线打包的单文件模式）
    SelfBundleInfo bundle;
    std::string bundleErr;
    if (!extractSelfBundle(bundle, bundleErr)) {
        std::fprintf(stderr, "[Shell] 释放内嵌资源包失败: %s\n", bundleErr.c_str());
        return 1;
    }
    if (bundle.hasBundle) {
        setAutoplayRuntimeDir(bundle.extractDir);
        ::chdir(bundle.extractDir.c_str());
        const char* oldLd = std::getenv("LD_LIBRARY_PATH");
        std::string newLd = bundle.extractDir + "/libs:" + bundle.extractDir + ":/data/local/tmp";
        if (oldLd && *oldLd) {
            newLd += ":";
            newLd += oldLd;
        }
        ::setenv("LD_LIBRARY_PATH", newLd.c_str(), 1);
        std::printf("[Shell] 已自动释放运行环境到 %s/ | 共 %zu 项 (新释放 %zu / 命中缓存 %zu)\n",
                    bundle.extractDir.c_str(),
                    bundle.totalFiles,
                    bundle.extractedFiles,
                    bundle.cachedFiles);
    }

    // 1. 定位并加载统一后端核心库 libautoplay.so
    std::string coreSoPath = resolveAutoplaySoPath("libautoplay.so", "/data/local/tmp/libautoplay.so");
    if (!autoplayPathIsRegularFile(coreSoPath)) {
        if (autoplayPathIsRegularFile("./libautoplay.so")) {
            coreSoPath = "./libautoplay.so";
        } else {
            std::fprintf(stderr,
                         "[Shell] 未找到 %s/libautoplay.so，请先在 IDE 点击「同步资源」或部署完整运行环境\n",
                         autoplayRuntimeDir().c_str());
            return 1;
        }
    }

    std::string loadErr;
    if (!gCore.load(coreSoPath, loadErr)) {
        std::fprintf(stderr, "[Shell] 加载统一后端 libautoplay.so 失败: %s\n", loadErr.c_str());
        return 1;
    }
    gCore.set_runtime_dir(autoplayRuntimeDir().c_str());
    gCore.set_args(argc, const_cast<const char* const*>(argv));

    // 2. 通过 libautoplay.so 初始化 DEX 系统引擎
    std::string resolvedDex = bundle.dexPath;
    std::string resolvedApk = bundle.uiHostApkPath;
    if (resolvedDex.empty()) {
        std::string rtDex = autoplayRuntimeDir() + "/autoplay.dex";
        if (autoplayPathIsRegularFile(rtDex)) resolvedDex = rtDex;
        else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay.dex")) resolvedDex = "/data/local/tmp/autoplay.dex";
    }
    if (resolvedApk.empty()) {
        std::string rtApk = autoplayRuntimeDir() + "/autoplay-uihost.apk";
        if (autoplayPathIsRegularFile(rtApk)) resolvedApk = rtApk;
        else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay-uihost.apk")) resolvedApk = "/data/local/tmp/autoplay-uihost.apk";
    }

    if (resolvedDex.empty()) {
        std::fprintf(stderr,
                     "[Shell] 未找到 %s/autoplay.dex，请先在 IDE 点击「同步资源」或部署完整运行环境\n",
                     autoplayRuntimeDir().c_str());
        return 1;
    }

    if (!gCore.init(resolvedDex.c_str(), resolvedApk.empty() ? nullptr : resolvedApk.c_str())) {
        std::fprintf(stderr, "[Shell] 启动 DEX 引擎失败: %s\n", gCore.last_error ? gCore.last_error() : "unknown");
        return 1;
    }

    std::printf("[Shell] 后端就绪 | CoreSO=%s | Backend=%s | DexPID=%d | Android API=%d\n",
                gCore.loadedPath.c_str(),
                gCore.backend_name(),
                gCore.dex_pid(),
                gCore.sdk_int());

    // 3. 解密极简 Lua 代理字节码并初始化 LuaJIT VM
    gSdkBcBytes = decodeAsset(kEmbeddedSdkBc, kEmbeddedSdkBcSize, kSdkXorKey);
    gMainArgc = argc;
    gMainArgv = argv;
    gBundleExtractDir = bundle.hasBundle ? bundle.extractDir : "";
    setLuaThreadStateInitializer(initAutoPlayLuaState);

    lua_State* L = luaL_newstate();
    if (!L) {
        std::fprintf(stderr, "[Shell] 创建 LuaJIT 状态机失败\n");
        gCore.shutdown();
        return 1;
    }
    luaL_openlibs(L);
    initAutoPlayLuaState(L);

    // 4. 加载并执行入口脚本（--script > 自解压包入口）
    int loadStatus = LUA_OK;
    if (argc >= 3 && std::strcmp(argv[1], "--script") == 0) {
        std::printf("[Shell] 加载脚本: %s\n", argv[2]);
        loadStatus = luaL_loadfile(L, argv[2]);
    } else if (bundle.hasBundle && !bundle.entryPath.empty()) {
        loadStatus = luaL_loadfile(L, bundle.entryPath.c_str());
    } else {
        std::fprintf(stderr, "[Shell] 用法: autoplay --script <入口脚本.lua>（或运行已打包的单文件二进制）\n");
        shutdownLuaThreads();
        lua_close(L);
        gCore.shutdown();
        return 1;
    }

    int exitCode = 0;
    if (loadStatus != LUA_OK) {
        std::fprintf(stderr, "[Shell] 加载脚本失败: %s\n", lua_tostring(L, -1));
        exitCode = 1;
    } else if (lua_pcall(L, 0, LUA_MULTRET, 0) != LUA_OK) {
        std::fprintf(stderr, "[Shell] 脚本运行异常: %s\n", lua_tostring(L, -1));
        exitCode = 1;
    }

    shutdownLuaThreads();
    lua_close(L);
    gCore.shutdown();
    return exitCode;
}
