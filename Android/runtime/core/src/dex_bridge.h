#pragma once

#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <sys/types.h>

class DexBridge {
public:
    DexBridge();
    ~DexBridge();

    DexBridge(const DexBridge&) = delete;
    DexBridge& operator=(const DexBridge&) = delete;

    /**
     * 释放内嵌 DEX（及可选 Android 15+ UIHost APK）到 /data/local/tmp 并通过 app_process --stdio 拉起子进程。
     * 握手成功后立即删除临时 DEX 文件，退出时自动清理临时 APK，磁盘零残留。
     */
    bool start(const uint8_t* dexData, size_t dexSize, std::string& outError,
               const uint8_t* uiHostApkData = nullptr, size_t uiHostApkSize = 0);

    /**
     * 直接使用已释放到磁盘（如 /data/local/tmp/autoplay/autoplay.dex）的 DEX 与 UIHost APK 拉起子进程。
     * 不会在退出时删除这些持久化释放文件，便于二次启动秒级复用缓存。
     */
    bool startFromFiles(const std::string& dexFilePath, const std::string& uiHostApkFilePath, std::string& outError);

    /**
     * 发送单行指令并等待 DEX 返回结果（线程安全）。
     */
    bool sendCommand(const std::string& cmd, std::string& outPayload, std::string& outError);

    /**
     * 优雅停止 DEX 子进程（发 QUIT + 关管道触发 EOF + waitpid / 超时 SIGKILL）。
     */
    void stop();

    bool isRunning() const { return childPid_ > 0; }
    pid_t dexPid() const { return dexPid_ > 0 ? dexPid_ : childPid_; }
    const std::string& backendName() const { return backendName_; }
    int sdkInt() const { return sdkInt_; }

private:
    bool launchProcessWithPaths(const std::string& dexPath, const std::string& uiHostApkPath,
                                bool unlinkDexAfterReady, bool unlinkFilesOnStop, std::string& outError);
    bool readLineWithTimeout(int fd, int timeoutMs, std::string& outLine);
    bool writeAll(int fd, const char* data, size_t len);

    pid_t childPid_ = -1;
    pid_t dexPid_ = -1;
    int writeFd_ = -1; // 写向 DEX stdin
    int readFd_ = -1;  // 从 DEX stdout 读取
    std::string dexPath_;
    std::string uiHostApkPath_;
    bool ownsTempFiles_ = true;
    std::string backendName_;
    int sdkInt_ = 0;
    std::string readBuf_;
    std::mutex ioMutex_;
};
