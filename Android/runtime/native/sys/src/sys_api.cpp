#include "sys_api.h"

#include <android/log.h>
#include <cctype>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <dirent.h>
#include <fcntl.h>
#include <limits.h>
#include <string>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>
#include <unordered_map>
#include <vector>

#define AP_EXPORT __attribute__((visibility("default")))

namespace {

struct CpuSample {
    uint64_t procTicks = 0;
    uint64_t totalTicks = 0;
    bool hasTotalTicks = false;
    int64_t wallUs = 0;
};

std::unordered_map<int, CpuSample> gCpuSamples;

static constexpr const char* kServiceDBootScript = "/data/adb/service.d/autoplay_boot.sh";
static constexpr const char* kInitDBootScript = "/system/etc/init.d/99autoplay_boot.sh";

int64_t steadyNowUs() {
    return std::chrono::duration_cast<std::chrono::microseconds>(
        std::chrono::steady_clock::now().time_since_epoch()
    ).count();
}

std::string baseNameOf(const std::string& p) {
    size_t pos = p.find_last_of('/');
    return (pos == std::string::npos) ? p : p.substr(pos + 1);
}

std::string trimWs(const std::string& s) {
    size_t a = 0, b = s.size();
    while (a < b && std::isspace(static_cast<unsigned char>(s[a]))) a++;
    while (b > a && std::isspace(static_cast<unsigned char>(s[b - 1]))) b--;
    return s.substr(a, b - a);
}

std::string shellSingleQuote(const std::string& s) {
    std::string out = "'";
    for (char c : s) {
        if (c == '\'') out += "'\\''";
        else out.push_back(c);
    }
    out.push_back('\'');
    return out;
}

bool readSmallFile(const std::string& path, std::string& out) {
    out.clear();
    int fd = ::open(path.c_str(), O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    char buf[4096];
    ssize_t n;
    while ((n = ::read(fd, buf, sizeof(buf))) > 0) {
        out.append(buf, static_cast<size_t>(n));
        if (out.size() > 64 * 1024) break;
    }
    ::close(fd);
    return true;
}

bool isAllDigits(const char* s) {
    if (!s || !*s) return false;
    for (const char* p = s; *p; ++p) {
        if (*p < '0' || *p > '9') return false;
    }
    return true;
}

bool runExecCapture(const std::vector<std::string>& args, std::string& out, int& exitCode, size_t maxBytes = 256 * 1024) {
    out.clear();
    exitCode = -1;
    if (args.empty()) return false;

    int pipefd[2];
    if (::pipe(pipefd) != 0) return false;

    pid_t pid = ::fork();
    if (pid < 0) {
        ::close(pipefd[0]);
        ::close(pipefd[1]);
        return false;
    }
    if (pid == 0) {
        ::close(pipefd[0]);
        ::dup2(pipefd[1], STDOUT_FILENO);
        ::dup2(pipefd[1], STDERR_FILENO);
        ::close(pipefd[1]);

        std::vector<char*> cargv;
        cargv.reserve(args.size() + 1);
        for (const auto& a : args) cargv.push_back(const_cast<char*>(a.c_str()));
        cargv.push_back(nullptr);
        ::execvp(cargv[0], cargv.data());
        _exit(127);
    }

    ::close(pipefd[1]);
    char buf[4096];
    ssize_t n;
    while ((n = ::read(pipefd[0], buf, sizeof(buf))) > 0) {
        if (out.size() < maxBytes) {
            size_t avail = maxBytes - out.size();
            out.append(buf, static_cast<size_t>(n) < avail ? static_cast<size_t>(n) : avail);
        }
    }
    ::close(pipefd[0]);

    int status = 0;
    while (::waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
    if (WIFEXITED(status)) {
        exitCode = WEXITSTATUS(status);
        return true;
    }
    return false;
}

bool readProcCpuTicks(int pid, uint64_t& outTicks) {
    std::string statStr;
    if (!readSmallFile("/proc/" + std::to_string(pid) + "/stat", statStr)) return false;
    size_t rparen = statStr.rfind(')');
    if (rparen == std::string::npos || rparen + 2 >= statStr.size()) return false;

    const char* p = statStr.c_str() + rparen + 2;
    while (*p && std::isspace(static_cast<unsigned char>(*p))) p++;
    // 跳过字段 3 (state)
    while (*p && !std::isspace(static_cast<unsigned char>(*p))) p++;

    uint64_t utime = 0, stime = 0;
    for (int col = 4; col <= 15; ++col) {
        while (*p && std::isspace(static_cast<unsigned char>(*p))) p++;
        if (!*p) return false;
        char* endPtr = nullptr;
        unsigned long long val = std::strtoull(p, &endPtr, 10);
        if (endPtr == p) return false;
        if (col == 14) utime = val;
        else if (col == 15) stime = val;
        p = endPtr;
    }
    outTicks = utime + stime;
    return true;
}

bool readSystemTotalCpuTicks(uint64_t& outTotal) {
    std::string statStr;
    if (!readSmallFile("/proc/stat", statStr)) return false;
    if (statStr.compare(0, 4, "cpu ") != 0) return false;
    size_t nl = statStr.find('\n');
    std::string line = (nl == std::string::npos) ? statStr.substr(4) : statStr.substr(4, nl - 4);
    const char* p = line.c_str();
    uint64_t sum = 0;
    int count = 0;
    while (*p) {
        while (*p && std::isspace(static_cast<unsigned char>(*p))) p++;
        if (!*p) break;
        char* endPtr = nullptr;
        unsigned long long v = std::strtoull(p, &endPtr, 10);
        if (endPtr == p) break;
        sum += v;
        count++;
        p = endPtr;
    }
    if (count < 4) return false;
    outTotal = sum;
    return true;
}

bool runRootShell(const std::string& shellCmd, std::string& out, int& exitCode) {
    if (::geteuid() == 0) {
        return runExecCapture({"/system/bin/sh", "-c", shellCmd}, out, exitCode);
    }
    static const char* kSuBins[] = {
        "su", "/system/bin/su", "/system/xbin/su", "/sbin/su", "/debug_ramdisk/su", "/vendor/bin/su"
    };
    for (const char* su : kSuBins) {
        if (su[0] == '/' && ::access(su, X_OK) != 0) continue;
        std::string idOut;
        int idEc = -1;
        if (runExecCapture({su, "-c", "id"}, idOut, idEc) && idEc == 0 && idOut.find("uid=0") != std::string::npos) {
            return runExecCapture({su, "-c", shellCmd}, out, exitCode);
        }
    }
    out = "需要 root 权限（当前非 root 且未检测到可用 su）";
    exitCode = 1;
    return false;
}

uint64_t readTrueRandomU64() {
    uint64_t val = 0;
    int fd = ::open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        size_t got = 0;
        uint8_t* p = reinterpret_cast<uint8_t*>(&val);
        while (got < sizeof(val)) {
            ssize_t n = ::read(fd, p + got, sizeof(val) - got);
            if (n <= 0) break;
            got += static_cast<size_t>(n);
        }
        ::close(fd);
        if (got == sizeof(val)) return val;
    }
    return static_cast<uint64_t>(steadyNowUs()) ^ (static_cast<uint64_t>(::getpid()) << 32);
}

char* dupCString(const std::string& s) {
    char* p = static_cast<char*>(std::malloc(s.size() + 1));
    if (!p) return nullptr;
    if (!s.empty()) std::memcpy(p, s.data(), s.size());
    p[s.size()] = '\0';
    return p;
}

} // namespace

extern "C" {

AP_EXPORT void ap_sys_free(void* ptr) {
    std::free(ptr);
}

AP_EXPORT int ap_sys_get_pid(const char* process_name) {
    std::string target = process_name ? trimWs(process_name) : "";
    if (target.empty()) {
        return static_cast<int>(::getpid());
    }

    int fallbackMatch = 0;
    DIR* dir = ::opendir("/proc");
    if (dir) {
        struct dirent* ent;
        while ((ent = ::readdir(dir)) != nullptr) {
            if (!isAllDigits(ent->d_name)) continue;
            int pid = std::atoi(ent->d_name);
            if (pid <= 0) continue;

            std::string cmdline;
            if (readSmallFile("/proc/" + std::string(ent->d_name) + "/cmdline", cmdline) && !cmdline.empty()) {
                size_t nul = cmdline.find('\0');
                std::string arg0 = trimWs((nul == std::string::npos) ? cmdline : cmdline.substr(0, nul));
                if (arg0 == target) {
                    ::closedir(dir);
                    return pid;
                }
                if (fallbackMatch == 0 && baseNameOf(arg0) == target) {
                    fallbackMatch = pid;
                }
            }
            if (fallbackMatch == 0) {
                std::string comm;
                if (readSmallFile("/proc/" + std::string(ent->d_name) + "/comm", comm)) {
                    if (trimWs(comm) == target) fallbackMatch = pid;
                }
            }
        }
        ::closedir(dir);
    }
    if (fallbackMatch > 0) return fallbackMatch;

    // 回退 pidof
    {
        std::string out;
        int ec = -1;
        if (runExecCapture({"pidof", target}, out, ec) && ec == 0) {
            int pid = std::atoi(trimWs(out).c_str());
            if (pid > 0) return pid;
        }
    }

    // 回退 ps -A -o PID,NAME
    {
        std::string out;
        int ec = -1;
        if (runExecCapture({"ps", "-A", "-o", "PID,NAME"}, out, ec) && ec == 0) {
            size_t pos = 0;
            while (pos < out.size()) {
                size_t nl = out.find('\n', pos);
                std::string line = (nl == std::string::npos) ? out.substr(pos) : out.substr(pos, nl - pos);
                int pid = 0;
                char nameBuf[256] = {0};
                if (std::sscanf(line.c_str(), "%d %255s", &pid, nameBuf) == 2 && pid > 0) {
                    std::string nm(nameBuf);
                    if (nm == target || baseNameOf(nm) == target) return pid;
                }
                if (nl == std::string::npos) break;
                pos = nl + 1;
            }
        }
    }
    return 0;
}

AP_EXPORT int64_t ap_sys_get_mem_kb(int pid) {
    if (pid <= 0) pid = static_cast<int>(::getpid());

    // 1. /proc/<pid>/status -> VmRSS
    std::string content;
    if (readSmallFile("/proc/" + std::to_string(pid) + "/status", content)) {
        size_t pos = content.find("VmRSS:");
        if (pos != std::string::npos) {
            const char* p = content.c_str() + pos + 6;
            while (*p && std::isspace(static_cast<unsigned char>(*p))) p++;
            long long kb = std::strtoll(p, nullptr, 10);
            if (kb >= 0) return static_cast<int64_t>(kb);
        }
    }

    // 2. /proc/<pid>/statm
    if (readSmallFile("/proc/" + std::to_string(pid) + "/statm", content)) {
        unsigned long long szP = 0, rssP = 0;
        if (std::sscanf(content.c_str(), "%llu %llu", &szP, &rssP) == 2) {
            long pageSize = ::sysconf(_SC_PAGESIZE);
            if (pageSize <= 0) pageSize = 4096;
            return static_cast<int64_t>((rssP * static_cast<uint64_t>(pageSize)) / 1024ULL);
        }
    }

    // 3. ps -p <pid> -o RSS=
    std::string out;
    int ec = -1;
    if (runExecCapture({"ps", "-p", std::to_string(pid), "-o", "RSS="}, out, ec) && ec == 0) {
        long long kb = std::strtoll(trimWs(out).c_str(), nullptr, 10);
        if (kb > 0) return static_cast<int64_t>(kb);
    }

    // 4. dumpsys meminfo <pid>
    if (runExecCapture({"dumpsys", "meminfo", std::to_string(pid)}, out, ec) && ec == 0) {
        size_t pos = out.find("TOTAL RSS:");
        if (pos == std::string::npos) pos = out.find("TOTAL PSS:");
        if (pos != std::string::npos) {
            const char* p = out.c_str() + pos + 10;
            while (*p && std::isspace(static_cast<unsigned char>(*p))) p++;
            long long kb = std::strtoll(p, nullptr, 10);
            if (kb > 0) return static_cast<int64_t>(kb);
        }
    }
    return 0;
}

AP_EXPORT double ap_sys_get_cpu_pct(int pid) {
    if (pid <= 0) pid = static_cast<int>(::getpid());

    long numCpus = ::sysconf(_SC_NPROCESSORS_ONLN);
    if (numCpus <= 0) numCpus = 1;
    long clkTck = ::sysconf(_SC_CLK_TCK);
    if (clkTck <= 0) clkTck = 100;

    uint64_t p1 = 0;
    if (!readProcCpuTicks(pid, p1)) {
        std::string out;
        int ec = -1;
        if (runExecCapture({"ps", "-p", std::to_string(pid), "-o", "%CPU="}, out, ec) && ec == 0) {
            double v = std::strtod(trimWs(out).c_str(), nullptr);
            if (v < 0.0) v = 0.0;
            return std::round(v * 100.0) / 100.0;
        }
        return 0.0;
    }

    uint64_t t1 = 0;
    bool hasT1 = readSystemTotalCpuTicks(t1);
    int64_t nowUs = steadyNowUs();

    CpuSample prev{};
    bool hasValidPrev = false;
    auto it = gCpuSamples.find(pid);
    if (it != gCpuSamples.end()) {
        int64_t ageUs = nowUs - it->second.wallUs;
        if (ageUs >= 30000 && ageUs <= 5000000 && p1 >= it->second.procTicks) {
            prev = it->second;
            hasValidPrev = true;
        }
    }

    uint64_t p2 = p1, t2 = t1;
    bool hasT2 = hasT1;
    int64_t endUs = nowUs;

    if (!hasValidPrev) {
        prev = CpuSample{p1, t1, hasT1, nowUs};
        ::usleep(100000);
        if (!readProcCpuTicks(pid, p2)) return 0.0;
        hasT2 = readSystemTotalCpuTicks(t2);
        endUs = steadyNowUs();
    }

    gCpuSamples[pid] = CpuSample{p2, t2, hasT2, endUs};

    uint64_t deltaProc = (p2 >= prev.procTicks) ? (p2 - prev.procTicks) : 0;
    double pct = 0.0;
    if (prev.hasTotalTicks && hasT2 && t2 > prev.totalTicks) {
        pct = (100.0 * static_cast<double>(deltaProc)) / static_cast<double>(t2 - prev.totalTicks);
    } else {
        double deltaSec = static_cast<double>(endUs - prev.wallUs) / 1000000.0;
        if (deltaSec > 0.001) {
            pct = (100.0 * static_cast<double>(deltaProc)) / (deltaSec * static_cast<double>(clkTck) * static_cast<double>(numCpus));
        }
    }
    if (pct < 0.0) pct = 0.0;
    if (pct > 100.0) pct = 100.0;
    return std::round(pct * 100.0) / 100.0;
}

AP_EXPORT int ap_sys_set_boot_start(
    int enable,
    const char* exe_path,
    const char* cwd,
    const char* const* argv,
    int argc,
    char** out_err)
{
    if (out_err) *out_err = nullptr;
    std::string out;
    int ec = -1;

    if (!enable) {
        std::string cmd = "rm -f " + shellSingleQuote(kServiceDBootScript) + " "
                        + shellSingleQuote(kInitDBootScript) + "; echo OK";
        if (!runRootShell(cmd, out, ec) || ec != 0) {
            if (out_err) *out_err = dupCString(out.empty() ? "取消开机自启失败" : trimWs(out));
            return 0;
        }
        return 1;
    }

    std::string launchCmd = shellSingleQuote(exe_path ? exe_path : "/data/local/tmp/autoplay");
    for (int i = 1; i < argc; ++i) {
        if (argv && argv[i]) {
            launchCmd += " ";
            launchCmd += shellSingleQuote(argv[i]);
        }
    }
    std::string cwdQuoted = shellSingleQuote((cwd && *cwd) ? cwd : "/data/local/tmp");

    std::string script;
    script += "#!/system/bin/sh\n";
    script += "# AutoPlay boot auto-start script\n";
    script += "(\n";
    script += "  i=0\n";
    script += "  while [ \"$(getprop sys.boot_completed)\" != \"1\" ] && [ $i -lt 120 ]; do\n";
    script += "    sleep 1\n";
    script += "    i=$((i + 1))\n";
    script += "  done\n";
    script += "  sleep 5\n";
    script += "  cd " + cwdQuoted + " 2>/dev/null || cd /data/local/tmp\n";
    script += "  nohup " + launchCmd + " >> /data/local/tmp/autoplay_boot.log 2>&1 &\n";
    script += ") &\n";

    std::string installCmd;
    installCmd += "TARGET=" + shellSingleQuote(kServiceDBootScript) + "\n";
    installCmd += "if [ -d /data/adb ]; then\n";
    installCmd += "  mkdir -p /data/adb/service.d\n";
    installCmd += "elif [ -d /system/etc/init.d ]; then\n";
    installCmd += "  TARGET=" + shellSingleQuote(kInitDBootScript) + "\n";
    installCmd += "else\n";
    installCmd += "  mkdir -p /data/adb/service.d\n";
    installCmd += "fi\n";
    installCmd += "cat << 'AUTOPLAY_BOOT_EOF' > \"$TARGET\"\n";
    installCmd += script;
    installCmd += "AUTOPLAY_BOOT_EOF\n";
    installCmd += "chmod 0755 \"$TARGET\"\n";
    installCmd += "test -x \"$TARGET\" && echo \"INSTALLED:$TARGET\"\n";

    if (!runRootShell(installCmd, out, ec) || ec != 0 || out.find("INSTALLED:") == std::string::npos) {
        if (out_err) *out_err = dupCString(out.empty() ? "写入开机自启脚本失败（请确认已授予 Root 权限）" : trimWs(out));
        return 0;
    }
    return 1;
}

AP_EXPORT char* ap_sys_shell(const char* cmd, size_t* out_len) {
    if (out_len) *out_len = 0;
    if (!cmd) return dupCString("");
    const char* sh = (::access("/system/bin/sh", X_OK) == 0) ? "/system/bin/sh" : "/bin/sh";
    std::string out;
    int ec = -1;
    runExecCapture({sh, "-c", cmd}, out, ec, 16u * 1024u * 1024u);
    if (out_len) *out_len = out.size();
    return dupCString(out);
}

AP_EXPORT int64_t ap_sys_random(int64_t min_val, int64_t max_val) {
    if (min_val > max_val) {
        int64_t t = min_val;
        min_val = max_val;
        max_val = t;
    }
    if (min_val == max_val) return min_val;

    uint64_t span = static_cast<uint64_t>(max_val - min_val) + 1ULL;
    uint64_t r = 0;
    if (span == 0ULL) {
        r = readTrueRandomU64();
    } else {
        uint64_t limit = UINT64_MAX - (UINT64_MAX % span);
        do {
            r = readTrueRandomU64();
        } while (r >= limit);
        r %= span;
    }
    return min_val + static_cast<int64_t>(r);
}

AP_EXPORT void ap_sys_log(int is_error, const char* label, const char* msg) {
    const char* tag = (label && *label) ? label : "AutoPlay";
    const char* text = msg ? msg : "";

    __android_log_print(
        is_error ? ANDROID_LOG_ERROR : ANDROID_LOG_INFO,
        tag,
        "%s",
        text
    );

    auto now = std::chrono::system_clock::now();
    auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(now.time_since_epoch()) % 1000;
    std::time_t tt = std::chrono::system_clock::to_time_t(now);
    std::tm tmBuf{};
    ::localtime_r(&tt, &tmBuf);
    char ts[32];
    std::snprintf(ts, sizeof(ts), "%02d:%02d:%02d.%03d",
                  tmBuf.tm_hour, tmBuf.tm_min, tmBuf.tm_sec, static_cast<int>(ms.count()));

    if (is_error) {
        std::fprintf(stderr, "[%s] [E/%s] %s\n", ts, tag, text);
        std::fflush(stderr);
    } else {
        std::fprintf(stdout, "[%s] [I/%s] %s\n", ts, tag, text);
        std::fflush(stdout);
    }
}

} // extern "C"
