#include "dex_bridge.h"

#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

DexBridge::DexBridge() = default;

DexBridge::~DexBridge() {
    stop();
}

bool DexBridge::start(const uint8_t* dexData, size_t dexSize, std::string& outError,
                      const uint8_t* uiHostApkData, size_t uiHostApkSize) {
    if (childPid_ > 0) {
        return true;
    }
    if (!dexData || dexSize == 0) {
        outError = "内嵌 DEX 数据为空";
        return false;
    }

    // 防止写入已断开的管道触发 SIGPIPE 杀死外壳进程
    signal(SIGPIPE, SIG_IGN);

    // 1. 释放 DEX 到 /data/local/tmp/autoplay_<pid>.dex
    pid_t selfPid = getpid();
    dexPath_ = "/data/local/tmp/autoplay_" + std::to_string(selfPid) + ".dex";

    // 先清理可能存在的同名旧文件
    unlink(dexPath_.c_str());

    int fd = open(dexPath_.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) {
        outError = "创建临时 DEX 文件失败 (" + dexPath_ + "): " + strerror(errno);
        return false;
    }

    bool writeOk = writeAll(fd, reinterpret_cast<const char*>(dexData), dexSize);
    close(fd);
    if (!writeOk) {
        unlink(dexPath_.c_str());
        outError = "写入临时 DEX 失败: " + std::string(strerror(errno));
        return false;
    }

    // Android 14+ 要求动态加载的 DEX 为只读权限
    chmod(dexPath_.c_str(), 0444);

    // 1.5 可选释放内嵌 Android 15+ 轻量化悬浮窗宿主 APK 到 /data/local/tmp
    uiHostApkPath_.clear();
    if (uiHostApkData && uiHostApkSize > 0) {
        std::string apkTmp = "/data/local/tmp/autoplay_uihost_" + std::to_string(selfPid) + ".apk";
        unlink(apkTmp.c_str());
        int afd = open(apkTmp.c_str(), O_WRONLY | O_CREAT | O_TRUNC, 0644);
        if (afd >= 0) {
            if (writeAll(afd, reinterpret_cast<const char*>(uiHostApkData), uiHostApkSize)) {
                chmod(apkTmp.c_str(), 0644);
                uiHostApkPath_ = apkTmp;
            } else {
                unlink(apkTmp.c_str());
            }
            close(afd);
        }
    }

    return launchProcessWithPaths(dexPath_, uiHostApkPath_, true, true, outError);
}

bool DexBridge::startFromFiles(const std::string& dexFilePath, const std::string& uiHostApkFilePath, std::string& outError) {
    if (childPid_ > 0) {
        return true;
    }
    if (dexFilePath.empty()) {
        outError = "DEX 文件路径为空";
        return false;
    }
    signal(SIGPIPE, SIG_IGN);
    chmod(dexFilePath.c_str(), 0444);
    if (!uiHostApkFilePath.empty()) {
        chmod(uiHostApkFilePath.c_str(), 0644);
    }
    dexPath_ = dexFilePath;
    uiHostApkPath_ = uiHostApkFilePath;
    return launchProcessWithPaths(dexPath_, uiHostApkPath_, false, false, outError);
}

bool DexBridge::launchProcessWithPaths(const std::string& dexPath, const std::string& uiHostApkPath,
                                       bool unlinkDexAfterReady, bool unlinkFilesOnStop, std::string& outError) {
    ownsTempFiles_ = unlinkFilesOnStop;
    pid_t selfPid = getpid();

    // 2. 创建双向匿名管道（同时充当 RPC 通道与父进程存活监测 EOF 守卫）
    int toDex[2] = {-1, -1};
    int fromDex[2] = {-1, -1};
    if (pipe(toDex) != 0 || pipe(fromDex) != 0) {
        if (toDex[0] >= 0) { close(toDex[0]); close(toDex[1]); }
        if (fromDex[0] >= 0) { close(fromDex[0]); close(fromDex[1]); }
        if (unlinkFilesOnStop && !dexPath.empty()) unlink(dexPath.c_str());
        outError = "创建通信管道失败: " + std::string(strerror(errno));
        return false;
    }

    // 3. fork 并拉起 app_process
    pid_t pid = fork();
    if (pid < 0) {
        close(toDex[0]); close(toDex[1]);
        close(fromDex[0]); close(fromDex[1]);
        if (unlinkFilesOnStop && !dexPath.empty()) unlink(dexPath.c_str());
        outError = "fork 失败: " + std::string(strerror(errno));
        return false;
    }

    if (pid == 0) {
        // ---- 子进程（即将变为 app_process）----
        // 内核级同生共死保险：父进程任何形式死亡（含 kill -9）都会立刻发 SIGTERM 给子进程
        prctl(PR_SET_PDEATHSIG, SIGTERM);
        if (getppid() != selfPid) {
            _exit(1);
        }

        dup2(toDex[0], STDIN_FILENO);
        dup2(fromDex[1], STDOUT_FILENO);
        close(toDex[0]);
        close(toDex[1]);
        close(fromDex[0]);
        close(fromDex[1]);

        setenv("CLASSPATH", dexPath.c_str(), 1);
        if (!uiHostApkPath.empty()) {
            setenv("AUTOPLAY_UIHOST_APK", uiHostApkPath.c_str(), 1);
        }
        execl("/system/bin/app_process", "app_process", "/", "com.autoplay.engine.Main", "--stdio", nullptr);
        _exit(127);
    }

    // ---- 父进程 ----
    close(toDex[0]);
    close(fromDex[1]);
    childPid_ = pid;
    writeFd_ = toDex[1];
    readFd_ = fromDex[0];
    readBuf_.clear();

    // 4. 等待 DEX 引擎输出 READY 握手行（超时 10 秒）
    std::string readyLine;
    if (!readLineWithTimeout(readFd_, 10000, readyLine)) {
        outError = "等待 DEX 引擎启动超时或进程异常退出";
        stop();
        return false;
    }

    // 解析: READY <backend> <pid> <sdkInt>
    char tag[32] = {0};
    char backend[128] = {0};
    long long dpid = -1;
    int sdk = 0;
    int parsed = std::sscanf(readyLine.c_str(), "%31s %127s %lld %d", tag, backend, &dpid, &sdk);
    if (parsed < 1 || std::strcmp(tag, "READY") != 0) {
        outError = "DEX 握手响应异常: " + readyLine;
        stop();
        return false;
    }
    if (parsed >= 2) backendName_ = backend;
    if (parsed >= 3) dexPid_ = static_cast<pid_t>(dpid);
    if (parsed >= 4) sdkInt_ = sdk;

    if (unlinkDexAfterReady && !dexPath_.empty()) {
        unlink(dexPath_.c_str());
        dexPath_.clear();
    }
    return true;
}

bool DexBridge::sendCommand(const std::string& cmd, std::string& outPayload, std::string& outError) {
    std::lock_guard<std::mutex> lock(ioMutex_);
    outPayload.clear();
    outError.clear();

    if (childPid_ <= 0 || writeFd_ < 0 || readFd_ < 0) {
        outError = "DEX 引擎未启动";
        return false;
    }

    std::string line = cmd + "\n";
    if (!writeAll(writeFd_, line.data(), line.size())) {
        outError = "写入指令到 DEX 管道失败: " + std::string(strerror(errno));
        return false;
    }

    std::string resp;
    // 某些长按或慢速滑动可能持续数秒，给予充足读超时（60 秒）
    if (!readLineWithTimeout(readFd_, 60000, resp)) {
        outError = "等待 DEX 响应超时或管道已断开";
        return false;
    }

    if (resp == "OK") {
        return true;
    }
    if (resp.rfind("OK ", 0) == 0) {
        outPayload = resp.substr(3);
        return true;
    }
    if (resp.rfind("ERR ", 0) == 0) {
        outError = resp.substr(4);
        return false;
    }

    outError = "未知 DEX 响应: " + resp;
    return false;
}

void DexBridge::stop() {
    std::lock_guard<std::mutex> lock(ioMutex_);

    if (writeFd_ >= 0) {
        const char* quitCmd = "QUIT\n";
        (void)write(writeFd_, quitCmd, 5);
        // 关闭写端会立刻触发 DEX stdin EOF，即使没读到 QUIT 也会自动退出
        close(writeFd_);
        writeFd_ = -1;
    }
    if (readFd_ >= 0) {
        close(readFd_);
        readFd_ = -1;
    }

    if (childPid_ > 0) {
        int status = 0;
        bool exited = false;
        for (int i = 0; i < 40; ++i) {
            pid_t r = waitpid(childPid_, &status, WNOHANG);
            if (r == childPid_ || (r < 0 && errno == ECHILD)) {
                exited = true;
                break;
            }
            usleep(20000); // 20ms * 40 = 800ms
        }
        if (!exited) {
            kill(childPid_, SIGTERM);
            usleep(100000);
            if (waitpid(childPid_, &status, WNOHANG) == 0) {
                kill(childPid_, SIGKILL);
                waitpid(childPid_, &status, 0);
            }
        }
        childPid_ = -1;
        dexPid_ = -1;
    }

    if (ownsTempFiles_) {
        if (!dexPath_.empty()) {
            unlink(dexPath_.c_str());
        }
        if (!uiHostApkPath_.empty()) {
            unlink(uiHostApkPath_.c_str());
        }
    }
    dexPath_.clear();
    uiHostApkPath_.clear();
}

bool DexBridge::readLineWithTimeout(int fd, int timeoutMs, std::string& outLine) {
    outLine.clear();
    while (true) {
        size_t nl = readBuf_.find('\n');
        if (nl != std::string::npos) {
            outLine = readBuf_.substr(0, nl);
            readBuf_.erase(0, nl + 1);
            if (!outLine.empty() && outLine.back() == '\r') {
                outLine.pop_back();
            }
            return true;
        }

        struct pollfd pfd;
        pfd.fd = fd;
        pfd.events = POLLIN;
        pfd.revents = 0;

        int ret = poll(&pfd, 1, timeoutMs);
        if (ret <= 0) {
            if (ret < 0 && errno == EINTR) {
                continue;
            }
            return false;
        }

        char chunk[8192];
        ssize_t n = read(fd, chunk, sizeof(chunk));
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        if (n == 0) {
            // EOF
            if (!readBuf_.empty()) {
                outLine.swap(readBuf_);
                return true;
            }
            return false;
        }
        readBuf_.append(chunk, static_cast<size_t>(n));
    }
}

bool DexBridge::writeAll(int fd, const char* data, size_t len) {
    size_t written = 0;
    while (written < len) {
        ssize_t n = write(fd, data + written, len - written);
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        written += static_cast<size_t>(n);
    }
    return true;
}
