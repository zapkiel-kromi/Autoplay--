#pragma once
// ============================================================================
// AutoPlay Zero-Lua-VM C++20 AOT Micro-Runtime (Scheme 3)
// - 100% 脱离 LuaJIT / 任何脚本虚拟机，纯原生 ARM64/x86_64 机器码运行
// - 支持加密签名调用 libautoplay.so (ap_invoke_enc / ap_invoke_obj_enc)
// - 支持栈上加密字符串按需解密与即时擦除 (ap_dec_str)
// - 原生支持动态值 ApVal、多返回值 ApMulti、Lua 常用标准库、UI 事件泵与 std::thread 多线程
// ============================================================================

#include "bundle_extractor.h"
#include "runtime_paths.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <deque>
#include <dlfcn.h>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <regex>
#include <signal.h>
#include <sstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <type_traits>
#include <unordered_map>
#include <utility>
#include <vector>
#include <unistd.h>

namespace ap_aot {

// ==================== 1. 栈上字符串解密与即时擦除 ====================

inline std::string decStr(const uint8_t* enc, size_t len, uint32_t key) {
    if (!enc || len == 0) return std::string();
    std::string out(len, '\0');
    uint32_t st = key ^ 0xA5C39147u;
    for (size_t i = 0; i < len; ++i) {
        st = st * 1664525u + 1013904223u;
        uint8_t k = static_cast<uint8_t>((st >> 16) ^ (i * 31u + 0x5Au));
        out[i] = static_cast<char>(enc[i] ^ k);
    }
    return out;
}

inline std::vector<uint8_t> encStr(const std::string& plain, uint32_t key) {
    std::vector<uint8_t> out(plain.size());
    uint32_t st = key ^ 0xA5C39147u;
    for (size_t i = 0; i < plain.size(); ++i) {
        st = st * 1664525u + 1013904223u;
        uint8_t k = static_cast<uint8_t>((st >> 16) ^ (i * 31u + 0x5Au));
        out[i] = static_cast<uint8_t>(static_cast<uint8_t>(plain[i]) ^ k);
    }
    return out;
}

__attribute__((noinline)) inline uint32_t opaqueNext(uint32_t a, uint32_t b, uint32_t seed) {
    volatile uint32_t v = seed;
    uint32_t p = v * (v + 1u);
    return ((p & 1u) == 0u) ? a : b;
}

__attribute__((noinline)) inline int64_t obfI64(uint64_t enc, uint64_t mask) {
    volatile uint64_t m = mask;
    return static_cast<int64_t>(enc ^ m);
}

// ==================== 2. 动态加载 libautoplay.so ====================

struct CoreApi {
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
    void (*core_free)(void*) = nullptr;
    int (*invoke)(const char*, const char*, const char*, char**, size_t*) = nullptr;
    int (*invoke_obj)(const char*, int64_t, const char*, const char*, char**, size_t*) = nullptr;
    int (*invoke_enc)(const uint8_t*, size_t, uint32_t, const char*, char**, size_t*) = nullptr;
    int (*invoke_obj_enc)(const char*, int64_t, const uint8_t*, size_t, uint32_t, const char*, char**, size_t*) = nullptr;
    void (*release_handle)(const char*, int64_t) = nullptr;

    bool load(const std::string& path, std::string& outErr) {
        void* h = ::dlopen(path.c_str(), RTLD_NOW | RTLD_GLOBAL);
        if (!h) {
            const char* e = ::dlerror();
            outErr = std::string("dlopen(") + path + ") failed: " + (e ? e : "unknown");
            return false;
        }
        auto sym = [&](auto& fn, const char* name, bool required = true) -> bool {
            fn = reinterpret_cast<typename std::remove_reference<decltype(fn)>::type>(::dlsym(h, name));
            if (!fn && required) {
                outErr = std::string("missing symbol: ") + name;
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
            !sym(last_error, "ap_core_last_error") ||
            !sym(core_free, "ap_core_free") ||
            !sym(invoke, "ap_invoke") ||
            !sym(invoke_obj, "ap_invoke_obj") ||
            !sym(release_handle, "ap_release_handle")) {
            ::dlclose(h);
            return false;
        }
        sym(invoke_enc, "ap_invoke_enc", false);
        sym(invoke_obj_enc, "ap_invoke_obj_enc", false);
        handle = h;
        loadedPath = path;
        return true;
    }
};

inline CoreApi& coreApi() {
    static CoreApi inst;
    return inst;
}

inline std::atomic<bool>& gStoppingFlag() {
    static std::atomic<bool> f(false);
    return f;
}

// ==================== 3. ApVal / ApTable / ApHandle / ApMulti ====================

enum class Tag : uint8_t { Nil = 0, Bool, Num, Str, Table, Func, Handle };

struct ApVal;
struct ApMulti;
struct ApTable;
struct ApChanState;

using ApFn = std::function<ApMulti(const std::vector<ApVal>&)>;

struct ApHandleObj {
    std::string kind;
    int64_t id = 0;
    std::string layoutName; // uilayout 专用
    bool ownsRemote = true;
    // 本地并发原语（lock / channel / thread）
    std::shared_ptr<std::mutex> lockPtr;
    std::shared_ptr<ApChanState> chanPtr;
    struct ThreadState {
        std::thread th;
        std::atomic<bool> alive{true};
        std::atomic<bool> stopReq{false};
        int64_t tid = 0;
        ~ThreadState() {
            if (th.joinable()) th.detach();
        }
    };
    std::shared_ptr<ThreadState> threadPtr;
    FILE* filePtr = nullptr;

    ~ApHandleObj() {
        if (ownsRemote && id > 0 && !kind.empty() && coreApi().release_handle) {
            if (kind != "lock" && kind != "channel" && kind != "thread" && kind != "file" && kind != "module") {
                coreApi().release_handle(kind.c_str(), id);
            }
        }
        if (filePtr) {
            std::fclose(filePtr);
            filePtr = nullptr;
        }
    }
};

struct ApVal {
    Tag tag = Tag::Nil;
    bool b = false;
    double n = 0.0;
    std::string s;
    std::shared_ptr<ApTable> t;
    std::shared_ptr<ApFn> f;
    std::shared_ptr<ApHandleObj> h;

    ApVal() = default;
    static ApVal nil() { return ApVal(); }
    static ApVal boolean(bool v) { ApVal r; r.tag = Tag::Bool; r.b = v; return r; }
    static ApVal num(double v) { ApVal r; r.tag = Tag::Num; r.n = v; return r; }
    static ApVal num(int64_t v) { ApVal r; r.tag = Tag::Num; r.n = static_cast<double>(v); return r; }
    static ApVal num(int v) { ApVal r; r.tag = Tag::Num; r.n = static_cast<double>(v); return r; }
    static ApVal str(std::string v) { ApVal r; r.tag = Tag::Str; r.s = std::move(v); return r; }
    static ApVal str(const char* v) { return str(v ? std::string(v) : std::string()); }
    static ApVal table(std::shared_ptr<ApTable> tb) { ApVal r; r.tag = Tag::Table; r.t = std::move(tb); return r; }
    static ApVal func(ApFn fn) { ApVal r; r.tag = Tag::Func; r.f = std::make_shared<ApFn>(std::move(fn)); return r; }
    static ApVal handle(std::shared_ptr<ApHandleObj> ho) { ApVal r; r.tag = Tag::Handle; r.h = std::move(ho); return r; }

    bool isNil() const { return tag == Tag::Nil; }
    bool truthy() const { return !(tag == Tag::Nil || (tag == Tag::Bool && !b)); }

    double toNum(bool* ok = nullptr) const {
        if (tag == Tag::Num) { if (ok) *ok = true; return n; }
        if (tag == Tag::Str) {
            char* end = nullptr;
            double v = std::strtod(s.c_str(), &end);
            if (end && end != s.c_str()) {
                while (*end == ' ' || *end == '\t' || *end == '\r' || *end == '\n') ++end;
                if (*end == '\0') { if (ok) *ok = true; return v; }
            }
        }
        if (ok) *ok = false;
        return 0.0;
    }

    int64_t toInt() const { return static_cast<int64_t>(toNum()); }

    std::string toStr() const {
        switch (tag) {
            case Tag::Nil: return "nil";
            case Tag::Bool: return b ? "true" : "false";
            case Tag::Num: {
                if (std::isfinite(n) && std::floor(n) == n && std::fabs(n) < 9e15) {
                    return std::to_string(static_cast<long long>(n));
                }
                char buf[64];
                std::snprintf(buf, sizeof(buf), "%.14g", n);
                return std::string(buf);
            }
            case Tag::Str: return s;
            case Tag::Table: return "table";
            case Tag::Func: return "function";
            case Tag::Handle: return h ? ("userdata:" + h->kind) : "userdata";
        }
        return "nil";
    }

    const char* typeName() const {
        switch (tag) {
            case Tag::Nil: return "nil";
            case Tag::Bool: return "boolean";
            case Tag::Num: return "number";
            case Tag::Str: return "string";
            case Tag::Table: return "table";
            case Tag::Func: return "function";
            case Tag::Handle: return "userdata";
        }
        return "nil";
    }

    bool equals(const ApVal& o) const {
        if (tag != o.tag) return false;
        switch (tag) {
            case Tag::Nil: return true;
            case Tag::Bool: return b == o.b;
            case Tag::Num: return n == o.n;
            case Tag::Str: return s == o.s;
            case Tag::Table: return t.get() == o.t.get();
            case Tag::Func: return f.get() == o.f.get();
            case Tag::Handle: return h.get() == o.h.get();
        }
        return false;
    }

    ApVal get(const ApVal& key) const;
    void set(const ApVal& key, const ApVal& val);
    size_t len() const;
    ApMulti call(const std::vector<ApVal>& args) const;
};

struct ApChanState {
    std::mutex mu;
    std::condition_variable cvNotEmpty;
    std::condition_variable cvNotFull;
    std::deque<ApVal> q;
    size_t cap = 16;
    bool closed = false;
};

struct ApMulti {
    std::vector<ApVal> vals;

    ApMulti() = default;
    ApMulti(const ApVal& v) { vals.push_back(v); }
    ApMulti(ApVal&& v) { vals.push_back(std::move(v)); }
    ApMulti(std::initializer_list<ApVal> il) : vals(il) {}
    explicit ApMulti(std::vector<ApVal> v) : vals(std::move(v)) {}

    ApVal first() const { return vals.empty() ? ApVal::nil() : vals[0]; }
    ApVal at(size_t i) const { return i < vals.size() ? vals[i] : ApVal::nil(); }
    operator ApVal() const { return first(); }
};

struct ApTable {
    std::vector<std::pair<ApVal, ApVal>> entries;
    std::shared_ptr<ApTable> metatable;

    ApVal getRaw(const ApVal& k) const {
        if (k.isNil()) return ApVal::nil();
        for (const auto& kv : entries) {
            if (kv.first.equals(k)) return kv.second;
        }
        return ApVal::nil();
    }

    void setRaw(const ApVal& k, const ApVal& v) {
        if (k.isNil()) return;
        for (size_t i = 0; i < entries.size(); ++i) {
            if (entries[i].first.equals(k)) {
                if (v.isNil()) {
                    entries.erase(entries.begin() + static_cast<ptrdiff_t>(i));
                } else {
                    entries[i].second = v;
                }
                return;
            }
        }
        if (!v.isNil()) {
            entries.emplace_back(k, v);
        }
    }

    size_t arrayLen() const {
        size_t n = 0;
        while (!getRaw(ApVal::num(static_cast<int64_t>(n + 1))).isNil()) {
            ++n;
        }
        return n;
    }

    bool isPureArray() const {
        if (entries.empty()) return false;
        size_t n = arrayLen();
        return n > 0 && n == entries.size();
    }
};

inline ApVal makeTable() {
    return ApVal::table(std::make_shared<ApTable>());
}

inline ApVal makeTableFromList(std::initializer_list<ApVal> list) {
    auto tb = std::make_shared<ApTable>();
    int64_t idx = 1;
    for (const auto& v : list) {
        if (!v.isNil()) tb->entries.emplace_back(ApVal::num(idx), v);
        ++idx;
    }
    return ApVal::table(std::move(tb));
}

// 前置声明
inline ApMulti invokeApiPlain(const std::string& mod, const std::string& met, const std::vector<ApVal>& args);
inline ApMulti invokeApiEnc(const uint8_t* enc, size_t len, uint32_t key, const std::vector<ApVal>& args);
inline ApMulti invokeObjPlain(const std::shared_ptr<ApHandleObj>& h, const std::string& met, const std::vector<ApVal>& args);
inline ApMulti invokeObjEnc(const std::shared_ptr<ApHandleObj>& h, const uint8_t* enc, size_t len, uint32_t key, const std::vector<ApVal>& args);
inline ApMulti callStringMethod(const std::string& s, const std::string& met, const std::vector<ApVal>& args);

// ==================== 4. 轻量 JSON 编解码（与 libautoplay.so 对接） ====================

inline void jsonEscapeInto(const std::string& s, std::string& out) {
    out.push_back('"');
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b"; break;
            case '\f': out += "\\f"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof(buf), "\\u%04x", c);
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
        }
    }
    out.push_back('"');
}

inline void valToJson(const ApVal& v, std::string& out, int depth = 0) {
    if (depth > 24) { out += "null"; return; }
    switch (v.tag) {
        case Tag::Nil: out += "null"; break;
        case Tag::Bool: out += (v.b ? "true" : "false"); break;
        case Tag::Num:
            if (!std::isfinite(v.n)) out += "0";
            else out += v.toStr();
            break;
        case Tag::Str: jsonEscapeInto(v.s, out); break;
        case Tag::Handle:
            if (v.h && v.h->id > 0 && !v.h->kind.empty()) {
                out += "{\"$h\":";
                jsonEscapeInto(v.h->kind, out);
                out += ",\"id\":" + std::to_string(v.h->id) + "}";
            } else {
                out += "null";
            }
            break;
        case Tag::Table:
            if (!v.t || v.t->entries.empty()) {
                out += "[]";
            } else if (v.t->isPureArray()) {
                out.push_back('[');
                size_t n = v.t->arrayLen();
                for (size_t i = 1; i <= n; ++i) {
                    if (i > 1) out.push_back(',');
                    valToJson(v.t->getRaw(ApVal::num(static_cast<int64_t>(i))), out, depth + 1);
                }
                out.push_back(']');
            } else {
                out.push_back('{');
                bool first = true;
                for (const auto& kv : v.t->entries) {
                    if (!first) out.push_back(',');
                    first = false;
                    jsonEscapeInto(kv.first.toStr(), out);
                    out.push_back(':');
                    valToJson(kv.second, out, depth + 1);
                }
                out.push_back('}');
            }
            break;
        case Tag::Func:
            out += "null";
            break;
    }
}

inline std::string argsToJson(const std::vector<ApVal>& args) {
    std::string out;
    out.reserve(64);
    out.push_back('[');
    for (size_t i = 0; i < args.size(); ++i) {
        if (i > 0) out.push_back(',');
        valToJson(args[i], out, 0);
    }
    out.push_back(']');
    return out;
}

inline std::string b64DecodeStr(const std::string& in) {
    static const int8_t T[256] = {
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,62,-1,-1,-1,63,
        52,53,54,55,56,57,58,59,60,61,-1,-1,-1,-1,-1,-1,
        -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,
        15,16,17,18,19,20,21,22,23,24,25,-1,-1,-1,-1,-1,
        -1,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,
        41,42,43,44,45,46,47,48,49,50,51,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1
    };
    std::string out;
    out.reserve((in.size() * 3) / 4);
    int val = 0, valb = -8;
    for (unsigned char c : in) {
        int d = T[c];
        if (d == -1) continue;
        val = (val << 6) + d;
        valb += 6;
        if (valb >= 0) {
            out.push_back(static_cast<char>((val >> valb) & 0xFF));
            valb -= 8;
        }
    }
    return out;
}

struct JsonParser {
    const char* s;
    size_t len;
    size_t pos = 0;

    void skipWs() {
        while (pos < len && (s[pos] == ' ' || s[pos] == '\t' || s[pos] == '\r' || s[pos] == '\n')) ++pos;
    }

    bool parseStr(std::string& out) {
        if (pos >= len || s[pos] != '"') return false;
        ++pos;
        out.clear();
        while (pos < len) {
            char c = s[pos++];
            if (c == '"') return true;
            if (c == '\\' && pos < len) {
                char e = s[pos++];
                switch (e) {
                    case '"': out.push_back('"'); break;
                    case '\\': out.push_back('\\'); break;
                    case '/': out.push_back('/'); break;
                    case 'b': out.push_back('\b'); break;
                    case 'f': out.push_back('\f'); break;
                    case 'n': out.push_back('\n'); break;
                    case 'r': out.push_back('\r'); break;
                    case 't': out.push_back('\t'); break;
                    case 'u':
                        if (pos + 4 <= len) {
                            unsigned int cp = 0;
                            for (int i = 0; i < 4; ++i) {
                                char h = s[pos++];
                                cp <<= 4;
                                if (h >= '0' && h <= '9') cp |= (h - '0');
                                else if (h >= 'a' && h <= 'f') cp |= (h - 'a' + 10);
                                else if (h >= 'A' && h <= 'F') cp |= (h - 'A' + 10);
                            }
                            if (cp < 0x80) out.push_back(static_cast<char>(cp));
                            else if (cp < 0x800) {
                                out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
                                out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
                            } else {
                                out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
                                out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
                                out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
                            }
                        }
                        break;
                    default: out.push_back(e); break;
                }
            } else {
                out.push_back(c);
            }
        }
        return false;
    }

    bool parseVal(ApVal& out) {
        skipWs();
        if (pos >= len) return false;
        char c = s[pos];
        if (c == 'n' && pos + 4 <= len && std::memcmp(s + pos, "null", 4) == 0) {
            pos += 4; out = ApVal::nil(); return true;
        }
        if (c == 't' && pos + 4 <= len && std::memcmp(s + pos, "true", 4) == 0) {
            pos += 4; out = ApVal::boolean(true); return true;
        }
        if (c == 'f' && pos + 5 <= len && std::memcmp(s + pos, "false", 5) == 0) {
            pos += 5; out = ApVal::boolean(false); return true;
        }
        if (c == '"') {
            std::string str;
            if (!parseStr(str)) return false;
            out = ApVal::str(std::move(str));
            return true;
        }
        if (c == '[') {
            ++pos;
            auto tb = std::make_shared<ApTable>();
            int64_t idx = 1;
            skipWs();
            if (pos < len && s[pos] == ']') { ++pos; out = ApVal::table(tb); return true; }
            while (pos < len) {
                ApVal elem;
                if (!parseVal(elem)) return false;
                if (!elem.isNil()) tb->entries.emplace_back(ApVal::num(idx), std::move(elem));
                ++idx;
                skipWs();
                if (pos < len && s[pos] == ',') { ++pos; continue; }
                if (pos < len && s[pos] == ']') { ++pos; out = ApVal::table(tb); return true; }
                return false;
            }
            return false;
        }
        if (c == '{') {
            ++pos;
            auto tb = std::make_shared<ApTable>();
            skipWs();
            if (pos < len && s[pos] == '}') { ++pos; out = ApVal::table(tb); return true; }
            while (pos < len) {
                skipWs();
                std::string key;
                if (!parseStr(key)) return false;
                skipWs();
                if (pos >= len || s[pos] != ':') return false;
                ++pos;
                ApVal val;
                if (!parseVal(val)) return false;
                tb->setRaw(ApVal::str(key), val);
                skipWs();
                if (pos < len && s[pos] == ',') { ++pos; continue; }
                if (pos < len && s[pos] == '}') {
                    ++pos;
                    // 自动识别 libautoplay.so 返回的句柄 {"$h":kind,"id":id} 与二进制 {"$b64":...}
                    ApVal b64v = tb->getRaw(ApVal::str("$b64"));
                    ApVal hkind = tb->getRaw(ApVal::str("$h"));
                    ApVal hid = tb->getRaw(ApVal::str("id"));
                    if (b64v.tag == Tag::Str) {
                        out = ApVal::str(b64DecodeStr(b64v.s));
                    } else if (hkind.tag == Tag::Str && hid.tag == Tag::Num) {
                        auto ho = std::make_shared<ApHandleObj>();
                        ho->kind = hkind.s;
                        ho->id = hid.toInt();
                        ApVal ln = tb->getRaw(ApVal::str("name"));
                        if (ln.tag == Tag::Str) ho->layoutName = ln.s;
                        out = ApVal::handle(std::move(ho));
                    } else {
                        out = ApVal::table(std::move(tb));
                    }
                    return true;
                }
                return false;
            }
            return false;
        }
        if (c == '-' || (c >= '0' && c <= '9')) {
            char* end = nullptr;
            double v = std::strtod(s + pos, &end);
            if (!end || end == s + pos) return false;
            pos = static_cast<size_t>(end - s);
            out = ApVal::num(v);
            return true;
        }
        return false;
    }
};

inline ApVal jsonDecode(const std::string& text) {
    JsonParser p{text.data(), text.size(), 0};
    ApVal v;
    if (p.parseVal(v)) return v;
    return ApVal::nil();
}

// ==================== 5. 原生 UI 事件管理器（支持 page:onClick / bind / sleep 泵） ====================

struct UiCallbackRegistry {
    std::mutex mu;
    std::unordered_map<std::string, ApVal> clicks;
    std::unordered_map<std::string, ApVal> changes;
    std::unordered_map<std::string, ApVal> closes;
    std::unordered_map<std::string, ApVal> backs;
    std::unordered_map<std::string, ApVal> webCalls;
    std::unordered_map<std::string, ApVal> layoutPages; // layoutName -> page handle
    std::unordered_map<std::string, bool> activeLayouts;

    bool hasActiveLayouts() {
        std::lock_guard<std::mutex> lk(mu);
        return !activeLayouts.empty();
    }
};

inline UiCallbackRegistry& uiCallbacks() {
    static UiCallbackRegistry reg;
    return reg;
}

inline void pumpUiEventsOnce(int64_t timeoutMs = 0) {
    if (!uiCallbacks().hasActiveLayouts()) return;
    if (!coreApi().invoke) return;
    char* out = nullptr;
    size_t len = 0;
    std::string aj = "[" + std::to_string(timeoutMs) + "]";
    coreApi().invoke("ui", "pollEventsRaw", aj.c_str(), &out, &len);
    if (!out) return;
    std::string raw(out, len);
    coreApi().core_free(out);
    ApVal parsed = jsonDecode(raw);
    ApVal rArr = parsed.get(ApVal::str("r"));
    ApVal events = rArr.get(ApVal::num(1));
    if (events.tag != Tag::Table || !events.t) return;

    size_t n = events.t->arrayLen();
    for (size_t i = 1; i <= n; ++i) {
        ApVal ev = events.t->getRaw(ApVal::num(static_cast<int64_t>(i)));
        if (ev.tag != Tag::Table) continue;
        std::string etype = ev.get(ApVal::str("type")).toStr();
        std::string id = ev.get(ApVal::str("id")).toStr();
        std::string winId = ev.get(ApVal::str("winId")).toStr();
        ApVal val = ev.get(ApVal::str("value"));
        if (val.isNil()) val = ev.get(ApVal::str("text"));

        ApVal cb;
        ApVal page;
        {
            auto& reg = uiCallbacks();
            std::lock_guard<std::mutex> lk(reg.mu);
            auto pit = reg.layoutPages.find(winId);
            if (pit == reg.layoutPages.end()) pit = reg.layoutPages.find(id);
            if (pit != reg.layoutPages.end()) page = pit->second;

            if (etype == "click") {
                auto it = reg.clicks.find(id);
                if (it != reg.clicks.end()) cb = it->second;
            } else if (etype == "change") {
                auto it = reg.changes.find(id);
                if (it != reg.changes.end()) cb = it->second;
            } else if (etype == "close") {
                reg.activeLayouts.erase(winId);
                reg.activeLayouts.erase(id);
                auto it = reg.closes.find(id);
                if (it == reg.closes.end()) it = reg.closes.find(winId);
                if (it != reg.closes.end()) cb = it->second;
            } else if (etype == "back") {
                auto it = reg.backs.find(id);
                if (it == reg.backs.end()) it = reg.backs.find(winId);
                if (it != reg.backs.end()) cb = it->second;
            } else if (etype == "callLua") {
                auto it = reg.webCalls.find(id);
                if (it != reg.webCalls.end()) cb = it->second;
            }
        }
        if (etype == "close") {
            if (!winId.empty()) invokeApiPlain("ui", "markClosed", {ApVal::str(winId)});
            if (!id.empty() && id != winId) invokeApiPlain("ui", "markClosed", {ApVal::str(id)});
        }
        if (cb.tag == Tag::Func) {
            try {
                cb.call({val, ev, page});
            } catch (const std::exception& e) {
                std::fprintf(stderr, "[AOT] UI callback error: %s\n", e.what());
            }
        }
    }
}

inline void apSleepMs(int64_t ms) {
    if (ms <= 0) {
        pumpUiEventsOnce(0);
        return;
    }
    auto endTime = std::chrono::steady_clock::now() + std::chrono::milliseconds(ms);
    bool polledOnce = false;
    while (!gStoppingFlag().load()) {
        auto now = std::chrono::steady_clock::now();
        if (polledOnce && now >= endTime) break;
        auto rem = std::chrono::duration_cast<std::chrono::milliseconds>(endTime - now).count();
        if (uiCallbacks().hasActiveLayouts()) {
            int64_t waitMs = rem > 0 ? std::min<int64_t>(rem, 40) : 0;
            pumpUiEventsOnce(waitMs);
            polledOnce = true;
            if (rem <= 0) break;
        } else {
            if (rem <= 0) break;
            int64_t slice = std::min<int64_t>(rem, 50);
            if (slice > 0) std::this_thread::sleep_for(std::chrono::milliseconds(slice));
            polledOnce = true;
        }
    }
}

// ==================== 6. 调用 libautoplay.so (明文 / 加密签名) ====================

inline ApMulti parseInvokeReply(const char* raw, size_t len) {
    if (!raw || len == 0) return ApMulti(ApVal::nil());
    ApVal parsed = jsonDecode(std::string(raw, len));
    if (parsed.tag != Tag::Table) return ApMulti(ApVal::nil());
    ApVal ok = parsed.get(ApVal::str("ok"));
    if (ok.tag == Tag::Bool && !ok.b) {
        ApVal err = parsed.get(ApVal::str("err"));
        return ApMulti({ApVal::nil(), err});
    }
    ApVal r = parsed.get(ApVal::str("r"));
    if (r.tag == Tag::Table && r.t) {
        size_t n = r.t->arrayLen();
        if (n == 0) return ApMulti(ApVal::nil());
        std::vector<ApVal> out;
        out.reserve(n);
        for (size_t i = 1; i <= n; ++i) {
            out.push_back(r.t->getRaw(ApVal::num(static_cast<int64_t>(i))));
        }
        return ApMulti(std::move(out));
    }
    return ApMulti(ApVal::nil());
}

inline ApMulti invokeApiPlain(const std::string& mod, const std::string& met, const std::vector<ApVal>& args) {
    // 拦截需要注册本地 C++ 闭包的 UI 回调接口
    if (mod == "ui") {
        if (met == "setOnClick" && args.size() >= 2) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().clicks[args[0].toStr()] = args[1];
            return ApVal::boolean(true);
        }
        if (met == "setOnChange" && args.size() >= 2) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().changes[args[0].toStr()] = args[1];
            return ApVal::boolean(true);
        }
        if (met == "setOnClose" && args.size() >= 2) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().closes[args[0].toStr()] = args[1];
            return ApVal::boolean(true);
        }
        if (met == "setOnBackEvent" && args.size() >= 2) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().backs[args[0].toStr()] = args[1];
            // 通知后端开启返回键监听
            if (coreApi().invoke) {
                char* out = nullptr; size_t len = 0;
                std::string aj = argsToJson({args[0], ApVal::boolean(true)});
                coreApi().invoke("ui", "setBackEnabled", aj.c_str(), &out, &len);
                if (out) coreApi().core_free(out);
            }
            return ApVal::boolean(true);
        }
        if (met == "pollEvents" || met == "PollEvents") {
            int64_t waitMs = args.empty() ? 0 : std::max<int64_t>(0, args[0].toInt());
            pumpUiEventsOnce(waitMs);
            return ApVal::num(0);
        }
        if (met == "show" && !args.empty()) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().activeLayouts[args[0].toStr()] = true;
        } else if ((met == "dismiss" || met == "destroy") && !args.empty()) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().activeLayouts.erase(args[0].toStr());
        }
    }

    if (!coreApi().invoke) return ApMulti(ApVal::nil());
    std::string aj = argsToJson(args);
    char* out = nullptr;
    size_t len = 0;
    coreApi().invoke(mod.c_str(), met.c_str(), aj.c_str(), &out, &len);
    ApMulti res = parseInvokeReply(out, len);
    if (out) coreApi().core_free(out);

    // 记录 ui.load / ui.loadXml / ui.showLayout 返回的 UiLayout 页面句柄
    if (mod == "ui" && (met == "load" || met == "loadXml" || met == "showLayout")) {
        ApVal pg = res.first();
        if (pg.tag == Tag::Handle && pg.h && pg.h->kind == "uilayout") {
            // 获取布局名称
            ApMulti nm = invokeObjPlain(pg.h, "getName", {});
            pg.h->layoutName = nm.first().toStr();
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().layoutPages[pg.h->layoutName] = pg;
            if (met == "showLayout") {
                uiCallbacks().activeLayouts[pg.h->layoutName] = true;
            }
        }
    }
    return res;
}

inline ApMulti invokeApiEnc(const uint8_t* enc, size_t len, uint32_t key, const std::vector<ApVal>& args) {
    // 若是 ui.* 回调注册类接口，先栈上解密检查（绝大多数非 UI 接口直接走 libautoplay.so 的 ap_invoke_enc）
    std::string sig = decStr(enc, len, key);
    auto dot = sig.find('.');
    if (dot != std::string::npos) {
        std::string mod = sig.substr(0, dot);
        std::string met = sig.substr(dot + 1);
        if (mod == "ui") {
            return invokeApiPlain(mod, met, args);
        }
    }
    if (coreApi().invoke_enc) {
        std::string aj = argsToJson(args);
        char* out = nullptr;
        size_t olen = 0;
        coreApi().invoke_enc(enc, len, key, aj.c_str(), &out, &olen);
        ApMulti res = parseInvokeReply(out, olen);
        if (out) coreApi().core_free(out);
        return res;
    }
    if (dot != std::string::npos) {
        return invokeApiPlain(sig.substr(0, dot), sig.substr(dot + 1), args);
    }
    return ApMulti(ApVal::nil());
}

inline ApMulti invokeObjPlain(const std::shared_ptr<ApHandleObj>& h, const std::string& met, const std::vector<ApVal>& args) {
    if (!h) return ApMulti(ApVal::nil());

    // 本地并发原语：lock / channel / thread / file
    if (h->kind == "lock" && h->lockPtr) {
        if (met == "lock") { h->lockPtr->lock(); return ApVal::boolean(true); }
        if (met == "unlock") { h->lockPtr->unlock(); return ApVal::boolean(true); }
        if (met == "tryLock") { return ApVal::boolean(h->lockPtr->try_lock()); }
        if (met == "with" && !args.empty() && args[0].tag == Tag::Func) {
            std::lock_guard<std::mutex> lk(*h->lockPtr);
            return args[0].call({});
        }
        return ApVal::nil();
    }
    if (h->kind == "channel" && h->chanPtr) {
        auto& cs = *h->chanPtr;
        if (met == "send" || met == "push") {
            ApVal v = args.empty() ? ApVal::nil() : args[0];
            std::unique_lock<std::mutex> lk(cs.mu);
            cs.cvNotFull.wait(lk, [&] { return cs.closed || cs.q.size() < cs.cap || gStoppingFlag().load(); });
            if (cs.closed || gStoppingFlag().load()) return ApVal::boolean(false);
            cs.q.push_back(std::move(v));
            cs.cvNotEmpty.notify_one();
            return ApVal::boolean(true);
        }
        if (met == "recv" || met == "pop") {
            int64_t timeoutMs = args.empty() ? -1 : args[0].toInt();
            std::unique_lock<std::mutex> lk(cs.mu);
            if (timeoutMs < 0) {
                cs.cvNotEmpty.wait(lk, [&] { return !cs.q.empty() || cs.closed || gStoppingFlag().load(); });
            } else {
                cs.cvNotEmpty.wait_for(lk, std::chrono::milliseconds(timeoutMs),
                                       [&] { return !cs.q.empty() || cs.closed || gStoppingFlag().load(); });
            }
            if (cs.q.empty()) return ApMulti({ApVal::nil(), ApVal::boolean(false)});
            ApVal v = std::move(cs.q.front());
            cs.q.pop_front();
            cs.cvNotFull.notify_one();
            return ApMulti({v, ApVal::boolean(true)});
        }
        if (met == "tryRecv" || met == "tryPop") {
            std::lock_guard<std::mutex> lk(cs.mu);
            if (cs.q.empty()) return ApMulti({ApVal::nil(), ApVal::boolean(false)});
            ApVal v = std::move(cs.q.front());
            cs.q.pop_front();
            cs.cvNotFull.notify_one();
            return ApMulti({v, ApVal::boolean(true)});
        }
        if (met == "clear") {
            std::lock_guard<std::mutex> lk(cs.mu);
            cs.q.clear();
            cs.cvNotFull.notify_all();
            return ApVal::boolean(true);
        }
        if (met == "close") {
            std::lock_guard<std::mutex> lk(cs.mu);
            cs.closed = true;
            cs.cvNotEmpty.notify_all();
            cs.cvNotFull.notify_all();
            return ApVal::boolean(true);
        }
        if (met == "isClosed") {
            std::lock_guard<std::mutex> lk(cs.mu);
            return ApVal::boolean(cs.closed);
        }
        if (met == "len" || met == "size") {
            std::lock_guard<std::mutex> lk(cs.mu);
            return ApVal::num(static_cast<int64_t>(cs.q.size()));
        }
        return ApVal::nil();
    }
    if (h->kind == "thread" && h->threadPtr) {
        if (met == "join") {
            if (h->threadPtr->th.joinable()) h->threadPtr->th.join();
            return ApVal::boolean(true);
        }
        if (met == "isAlive") return ApVal::boolean(h->threadPtr->alive.load());
        if (met == "stop") { h->threadPtr->stopReq.store(true); return ApVal::boolean(true); }
        if (met == "id") return ApVal::num(h->threadPtr->tid);
        return ApVal::nil();
    }
    if (h->kind == "file") {
        if (met == "close") {
            if (h->filePtr) { std::fclose(h->filePtr); h->filePtr = nullptr; }
            return ApVal::boolean(true);
        }
        if (!h->filePtr) return ApVal::nil();
        if (met == "write") {
            for (const auto& a : args) {
                std::string s = a.toStr();
                std::fwrite(s.data(), 1, s.size(), h->filePtr);
            }
            return ApVal::handle(h);
        }
        if (met == "read") {
            std::string mode = args.empty() ? "*l" : args[0].toStr();
            if (mode == "*a" || mode == "a") {
                std::string out;
                char buf[4096];
                size_t n;
                while ((n = std::fread(buf, 1, sizeof(buf), h->filePtr)) > 0) out.append(buf, n);
                return ApVal::str(std::move(out));
            }
            char line[4096];
            if (!std::fgets(line, sizeof(line), h->filePtr)) return ApVal::nil();
            std::string s(line);
            while (!s.empty() && (s.back() == '\n' || s.back() == '\r')) s.pop_back();
            return ApVal::str(std::move(s));
        }
        return ApVal::nil();
    }

    // UiLayout 本地事件绑定与生命周期跟踪
    if (h->kind == "uilayout") {
        ApVal selfVal = ApVal::handle(h);
        if (met == "onClick" && args.size() >= 2) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().clicks[args[0].toStr()] = args[1];
            return selfVal;
        }
        if (met == "onChange" && args.size() >= 2) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().changes[args[0].toStr()] = args[1];
            return selfVal;
        }
        if (met == "onClose" && !args.empty()) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().closes[h->layoutName] = args[0];
            return selfVal;
        }
        if (met == "onBack" && !args.empty()) {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().backs[h->layoutName] = args[0];
            invokeApiPlain("ui", "setBackEnabled", {ApVal::str(h->layoutName), ApVal::boolean(true)});
            return selfVal;
        }
        if (met == "bind" && !args.empty() && args[0].tag == Tag::Table && args[0].t) {
            for (const auto& kv : args[0].t->entries) {
                std::string k = kv.first.toStr();
                if (k == "onClose") invokeObjPlain(h, "onClose", {kv.second});
                else if (k == "onBack") invokeObjPlain(h, "onBack", {kv.second});
                else {
                    std::lock_guard<std::mutex> lk(uiCallbacks().mu);
                    uiCallbacks().clicks[k] = kv.second;
                    uiCallbacks().changes[k] = kv.second;
                }
            }
            return selfVal;
        }
        if (met == "isShown") {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            return ApVal::boolean(uiCallbacks().activeLayouts.count(h->layoutName) > 0);
        }
        if (met == "show") {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().activeLayouts[h->layoutName] = true;
        } else if (met == "destroy" || met == "dismiss" || met == "close") {
            std::lock_guard<std::mutex> lk(uiCallbacks().mu);
            uiCallbacks().activeLayouts.erase(h->layoutName);
        }
    }

    if (!coreApi().invoke_obj) return ApMulti(ApVal::nil());
    std::string aj = argsToJson(args);
    char* out = nullptr;
    size_t len = 0;
    coreApi().invoke_obj(h->kind.c_str(), h->id, met.c_str(), aj.c_str(), &out, &len);
    ApMulti res = parseInvokeReply(out, len);
    if (out) coreApi().core_free(out);
    return res;
}

inline ApMulti invokeObjEnc(const std::shared_ptr<ApHandleObj>& h, const uint8_t* enc, size_t len, uint32_t key, const std::vector<ApVal>& args) {
    if (!h) return ApMulti(ApVal::nil());
    if (h->kind == "uilayout" || h->kind == "lock" || h->kind == "channel" || h->kind == "thread" || h->kind == "file") {
        return invokeObjPlain(h, decStr(enc, len, key), args);
    }
    if (coreApi().invoke_obj_enc) {
        std::string aj = argsToJson(args);
        char* out = nullptr;
        size_t olen = 0;
        coreApi().invoke_obj_enc(h->kind.c_str(), h->id, enc, len, key, aj.c_str(), &out, &olen);
        ApMulti res = parseInvokeReply(out, olen);
        if (out) coreApi().core_free(out);
        return res;
    }
    return invokeObjPlain(h, decStr(enc, len, key), args);
}

// ==================== 7. ApVal 成员访问与方法调用实现 ====================

inline ApVal ApVal::get(const ApVal& key) const {
    if (tag == Tag::Table && t) {
        ApVal v = t->getRaw(key);
        if (!v.isNil()) return v;
        if (t->metatable) {
            ApVal idx = t->metatable->getRaw(ApVal::str("__index"));
            if (idx.tag == Tag::Table || idx.tag == Tag::Handle) return idx.get(key);
            if (idx.tag == Tag::Func) return idx.call({*this, key}).first();
        }
        return ApVal::nil();
    }
    if (tag == Tag::Handle && h) {
        std::string k = key.toStr();
        auto ho = h;
        // 平台模块对象（如 motion / images / ui / utils）：返回模块函数代理
        if (ho->kind == "module") {
            std::string modName = ho->layoutName;
            return ApVal::func([modName, k](const std::vector<ApVal>& args) -> ApMulti {
                return invokeApiPlain(modName, k, args);
            });
        }
        if (ho->kind == "image") {
            if (k == "width" || k == "Width" || k == "height" || k == "Height" ||
                k == "stride" || k == "Stride" || k == "displayId" || k == "frameSeq") {
                return invokeObjPlain(ho, "$prop", {ApVal::str(k)}).first();
            }
        }
        return ApVal::func([ho, k](const std::vector<ApVal>& args) -> ApMulti {
            std::vector<ApVal> stripped;
            if (!args.empty() && args[0].tag == Tag::Handle && args[0].h.get() == ho.get()) {
                stripped.assign(args.begin() + 1, args.end());
            } else {
                stripped = args;
            }
            return invokeObjPlain(ho, k, stripped);
        });
    }
    if (tag == Tag::Str) {
        std::string sv = s;
        std::string k = key.toStr();
        return ApVal::func([sv, k](const std::vector<ApVal>& args) -> ApMulti {
            std::vector<ApVal> stripped;
            if (!args.empty() && args[0].tag == Tag::Str && args[0].s == sv) {
                stripped.assign(args.begin() + 1, args.end());
            } else {
                stripped = args;
            }
            return callStringMethod(sv, k, stripped);
        });
    }
    return ApVal::nil();
}

inline void ApVal::set(const ApVal& key, const ApVal& val) {
    if (tag == Tag::Table && t) {
        if (t->metatable) {
            ApVal ni = t->metatable->getRaw(ApVal::str("__newindex"));
            if (ni.tag == Tag::Func && t->getRaw(key).isNil()) {
                ni.call({*this, key, val});
                return;
            }
        }
        t->setRaw(key, val);
    }
}

inline size_t ApVal::len() const {
    if (tag == Tag::Str) return s.size();
    if (tag == Tag::Table && t) return t->arrayLen();
    return 0;
}

inline ApMulti ApVal::call(const std::vector<ApVal>& args) const {
    if (tag == Tag::Func && f) return (*f)(args);
    if (tag == Tag::Table && t && t->metatable) {
        ApVal cf = t->metatable->getRaw(ApVal::str("__call"));
        if (cf.tag == Tag::Func) {
            std::vector<ApVal> a;
            a.reserve(args.size() + 1);
            a.push_back(*this);
            a.insert(a.end(), args.begin(), args.end());
            return cf.call(a);
        }
    }
    return ApMulti(ApVal::nil());
}

inline ApMulti mcall(const ApVal& obj, const std::string& met, const std::vector<ApVal>& args) {
    if (obj.tag == Tag::Handle && obj.h) {
        return invokeObjPlain(obj.h, met, args);
    }
    if (obj.tag == Tag::Str) {
        return callStringMethod(obj.s, met, args);
    }
    ApVal fn = obj.get(ApVal::str(met));
    if (fn.tag == Tag::Func) {
        std::vector<ApVal> a;
        a.reserve(args.size() + 1);
        a.push_back(obj);
        a.insert(a.end(), args.begin(), args.end());
        return fn.call(a);
    }
    return ApMulti(ApVal::nil());
}

inline ApMulti mcallEnc(const ApVal& obj, const uint8_t* enc, size_t len, uint32_t key, const std::vector<ApVal>& args) {
    if (obj.tag == Tag::Handle && obj.h) {
        return invokeObjEnc(obj.h, enc, len, key, args);
    }
    return mcall(obj, decStr(enc, len, key), args);
}

// ==================== 8. Lua 运算符辅助 ====================

inline ApVal opAdd(const ApVal& a, const ApVal& b) { return ApVal::num(a.toNum() + b.toNum()); }
inline ApVal opSub(const ApVal& a, const ApVal& b) { return ApVal::num(a.toNum() - b.toNum()); }
inline ApVal opMul(const ApVal& a, const ApVal& b) { return ApVal::num(a.toNum() * b.toNum()); }
inline ApVal opDiv(const ApVal& a, const ApVal& b) { return ApVal::num(a.toNum() / b.toNum()); }
inline ApVal opMod(const ApVal& a, const ApVal& b) {
    double da = a.toNum(), db = b.toNum();
    return ApVal::num(da - std::floor(da / db) * db);
}
inline ApVal opPow(const ApVal& a, const ApVal& b) { return ApVal::num(std::pow(a.toNum(), b.toNum())); }
inline ApVal opNeg(const ApVal& a) { return ApVal::num(-a.toNum()); }
inline ApVal opLen(const ApVal& a) { return ApVal::num(static_cast<int64_t>(a.len())); }
inline ApVal opNot(const ApVal& a) { return ApVal::boolean(!a.truthy()); }
inline ApVal opCat(const ApVal& a, const ApVal& b) { return ApVal::str(a.toStr() + b.toStr()); }
inline ApVal opEq(const ApVal& a, const ApVal& b) { return ApVal::boolean(a.equals(b)); }
inline ApVal opNe(const ApVal& a, const ApVal& b) { return ApVal::boolean(!a.equals(b)); }
inline ApVal opLt(const ApVal& a, const ApVal& b) {
    if (a.tag == Tag::Str && b.tag == Tag::Str) return ApVal::boolean(a.s < b.s);
    return ApVal::boolean(a.toNum() < b.toNum());
}
inline ApVal opLe(const ApVal& a, const ApVal& b) {
    if (a.tag == Tag::Str && b.tag == Tag::Str) return ApVal::boolean(a.s <= b.s);
    return ApVal::boolean(a.toNum() <= b.toNum());
}
inline ApVal opGt(const ApVal& a, const ApVal& b) { return opLt(b, a); }
inline ApVal opGe(const ApVal& a, const ApVal& b) { return opLe(b, a); }

// ==================== 9. 常用 Lua 标准库（string / table / math / os / io / bit / thread / jsonLib） ====================

inline ApMulti callStringMethod(const std::string& s, const std::string& met, const std::vector<ApVal>& a) {
    auto fixIdx = [&](int64_t i, int64_t defVal) -> int64_t {
        if (i == 0) return defVal;
        if (i < 0) i = static_cast<int64_t>(s.size()) + i + 1;
        return i;
    };
    if (met == "len") return ApVal::num(static_cast<int64_t>(s.size()));
    if (met == "lower") {
        std::string r = s;
        for (char& c : r) if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
        return ApVal::str(std::move(r));
    }
    if (met == "upper") {
        std::string r = s;
        for (char& c : r) if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
        return ApVal::str(std::move(r));
    }
    if (met == "reverse") {
        std::string r = s;
        std::reverse(r.begin(), r.end());
        return ApVal::str(std::move(r));
    }
    if (met == "rep") {
        int64_t n = a.empty() ? 0 : a[0].toInt();
        std::string sep = a.size() >= 2 ? a[1].toStr() : "";
        std::string r;
        for (int64_t i = 0; i < n; ++i) {
            if (i > 0 && !sep.empty()) r += sep;
            r += s;
        }
        return ApVal::str(std::move(r));
    }
    if (met == "sub") {
        int64_t i = a.empty() ? 1 : fixIdx(a[0].toInt(), 1);
        int64_t j = a.size() < 2 ? static_cast<int64_t>(s.size()) : fixIdx(a[1].toInt(), static_cast<int64_t>(s.size()));
        if (i < 1) i = 1;
        if (j > static_cast<int64_t>(s.size())) j = static_cast<int64_t>(s.size());
        if (i > j) return ApVal::str("");
        return ApVal::str(s.substr(static_cast<size_t>(i - 1), static_cast<size_t>(j - i + 1)));
    }
    if (met == "byte") {
        int64_t i = a.empty() ? 1 : fixIdx(a[0].toInt(), 1);
        int64_t j = a.size() < 2 ? i : fixIdx(a[1].toInt(), i);
        std::vector<ApVal> out;
        for (int64_t k = i; k <= j; ++k) {
            if (k >= 1 && k <= static_cast<int64_t>(s.size())) {
                out.push_back(ApVal::num(static_cast<unsigned char>(s[static_cast<size_t>(k - 1)])));
            }
        }
        return ApMulti(std::move(out));
    }
    if (met == "find") {
        std::string pat = a.empty() ? "" : a[0].toStr();
        int64_t init = a.size() >= 2 ? fixIdx(a[1].toInt(), 1) : 1;
        if (init < 1) init = 1;
        size_t pos = s.find(pat, static_cast<size_t>(init - 1));
        if (pos == std::string::npos) return ApVal::nil();
        return ApMulti({ApVal::num(static_cast<int64_t>(pos + 1)), ApVal::num(static_cast<int64_t>(pos + pat.size()))});
    }
    if (met == "gsub") {
        std::string pat = a.empty() ? "" : a[0].toStr();
        std::string rep = a.size() >= 2 ? a[1].toStr() : "";
        int64_t maxN = a.size() >= 3 ? a[2].toInt() : -1;
        if (pat.empty()) return ApMulti({ApVal::str(s), ApVal::num(0)});
        std::string r;
        size_t pos = 0;
        int64_t cnt = 0;
        while (pos < s.size()) {
            size_t f = s.find(pat, pos);
            if (f == std::string::npos || (maxN >= 0 && cnt >= maxN)) {
                r.append(s, pos, std::string::npos);
                break;
            }
            r.append(s, pos, f - pos);
            r += rep;
            pos = f + pat.size();
            ++cnt;
        }
        return ApMulti({ApVal::str(std::move(r)), ApVal::num(cnt)});
    }
    if (met == "format") {
        std::string out;
        size_t argi = 0;
        for (size_t i = 0; i < s.size(); ++i) {
            if (s[i] != '%') { out.push_back(s[i]); continue; }
            if (i + 1 < s.size() && s[i + 1] == '%') { out.push_back('%'); ++i; continue; }
            size_t j = i + 1;
            while (j < s.size() && (s[j] == '-' || s[j] == '+' || s[j] == ' ' || s[j] == '#' || s[j] == '0' ||
                                    (s[j] >= '0' && s[j] <= '9') || s[j] == '.')) ++j;
            if (j >= s.size()) break;
            char spec = s[j];
            std::string fmt = s.substr(i, j - i + 1);
            ApVal v = argi < a.size() ? a[argi++] : ApVal::nil();
            char buf[256];
            if (spec == 's' || spec == 'q') {
                std::string vs = v.toStr();
                if (spec == 'q') out += "\"" + vs + "\"";
                else out += vs;
            } else if (spec == 'd' || spec == 'i') {
                std::string lf = fmt.substr(0, fmt.size() - 1) + "lld";
                std::snprintf(buf, sizeof(buf), lf.c_str(), static_cast<long long>(v.toInt()));
                out += buf;
            } else if (spec == 'u' || spec == 'x' || spec == 'X' || spec == 'o') {
                std::string lf = fmt.substr(0, fmt.size() - 1) + "ll" + spec;
                std::snprintf(buf, sizeof(buf), lf.c_str(), static_cast<unsigned long long>(v.toInt()));
                out += buf;
            } else if (spec == 'f' || spec == 'e' || spec == 'E' || spec == 'g' || spec == 'G') {
                std::snprintf(buf, sizeof(buf), fmt.c_str(), v.toNum());
                out += buf;
            } else if (spec == 'c') {
                out.push_back(static_cast<char>(v.toInt()));
            }
            i = j;
        }
        return ApVal::str(std::move(out));
    }
    return ApVal::nil();
}

// ==================== 10. 全局环境表（模块代理 + 标准库） ====================

struct GlobalEnv {
    std::shared_ptr<ApTable> g;
    std::unordered_map<std::string, ApVal> requireCache;
    std::unordered_map<std::string, std::function<ApMulti()>> embeddedModules;

    GlobalEnv() {
        g = std::make_shared<ApTable>();
        initBuiltins();
    }

    ApVal makeModuleProxy(const std::string& mod) {
        auto ho = std::make_shared<ApHandleObj>();
        ho->kind = "module";
        ho->layoutName = mod;
        ho->ownsRemote = false;
        return ApVal::handle(std::move(ho));
    }

    void initBuiltins() {
        // 1. 平台原生模块代理
        for (const char* m : {"motion", "device", "app", "files", "https", "system", "utils",
                              "media", "images", "ppocr", "yolo", "uiacc", "hud", "vdisplay", "ui"}) {
            g->setRaw(ApVal::str(m), makeModuleProxy(m));
        }

        // 2. 全局基础函数
        g->setRaw(ApVal::str("sleep"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            apSleepMs(a.empty() ? 0 : a[0].toInt());
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("print"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            for (size_t i = 0; i < a.size(); ++i) {
                if (i > 0) std::fputc('\t', stdout);
                std::string s = a[i].toStr();
                std::fwrite(s.data(), 1, s.size(), stdout);
            }
            std::fputc('\n', stdout);
            std::fflush(stdout);
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("tostring"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            return ApVal::str(a.empty() ? "nil" : a[0].toStr());
        }));
        g->setRaw(ApVal::str("tonumber"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty()) return ApVal::nil();
            if (a.size() >= 2) {
                int base = static_cast<int>(a[1].toInt());
                char* end = nullptr;
                long long v = std::strtoll(a[0].toStr().c_str(), &end, base);
                if (end && *end == '\0') return ApVal::num(static_cast<int64_t>(v));
                return ApVal::nil();
            }
            bool ok = false;
            double v = a[0].toNum(&ok);
            return ok ? ApVal::num(v) : ApVal::nil();
        }));
        g->setRaw(ApVal::str("type"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            return ApVal::str(a.empty() ? "nil" : a[0].typeName());
        }));
        g->setRaw(ApVal::str("assert"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || !a[0].truthy()) {
                std::string msg = a.size() >= 2 ? a[1].toStr() : "assertion failed!";
                throw std::runtime_error(msg);
            }
            return ApMulti(a);
        }));
        g->setRaw(ApVal::str("error"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            throw std::runtime_error(a.empty() ? "error" : a[0].toStr());
        }));
        g->setRaw(ApVal::str("pcall"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty()) return ApMulti({ApVal::boolean(false), ApVal::str("pcall: nil fn")});
            std::vector<ApVal> sub(a.begin() + 1, a.end());
            try {
                ApMulti r = a[0].call(sub);
                std::vector<ApVal> out;
                out.push_back(ApVal::boolean(true));
                out.insert(out.end(), r.vals.begin(), r.vals.end());
                return ApMulti(std::move(out));
            } catch (const std::exception& e) {
                return ApMulti({ApVal::boolean(false), ApVal::str(e.what())});
            }
        }));
        g->setRaw(ApVal::str("select"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty()) return ApVal::nil();
            if (a[0].tag == Tag::Str && a[0].s == "#") {
                return ApVal::num(static_cast<int64_t>(a.size() > 0 ? a.size() - 1 : 0));
            }
            int64_t idx = a[0].toInt();
            if (idx < 0) idx = static_cast<int64_t>(a.size()) + idx;
            if (idx < 1 || static_cast<size_t>(idx) >= a.size()) return ApVal::nil();
            return ApMulti(std::vector<ApVal>(a.begin() + idx, a.end()));
        }));
        g->setRaw(ApVal::str("unpack"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || a[0].tag != Tag::Table || !a[0].t) return ApVal::nil();
            int64_t i = a.size() >= 2 ? a[1].toInt() : 1;
            int64_t j = a.size() >= 3 ? a[2].toInt() : static_cast<int64_t>(a[0].t->arrayLen());
            std::vector<ApVal> out;
            for (int64_t k = i; k <= j; ++k) out.push_back(a[0].t->getRaw(ApVal::num(k)));
            return ApMulti(std::move(out));
        }));
        g->setRaw(ApVal::str("rawget"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.size() >= 2 && a[0].tag == Tag::Table && a[0].t) return a[0].t->getRaw(a[1]);
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("rawset"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.size() >= 3 && a[0].tag == Tag::Table && a[0].t) a[0].t->setRaw(a[1], a[2]);
            return a.empty() ? ApVal::nil() : a[0];
        }));
        g->setRaw(ApVal::str("setmetatable"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.size() >= 2 && a[0].tag == Tag::Table && a[0].t) {
                a[0].t->metatable = (a[1].tag == Tag::Table) ? a[1].t : nullptr;
            }
            return a.empty() ? ApVal::nil() : a[0];
        }));
        g->setRaw(ApVal::str("getmetatable"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (!a.empty() && a[0].tag == Tag::Table && a[0].t && a[0].t->metatable) {
                return ApVal::table(a[0].t->metatable);
            }
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("pairs"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            ApVal tb = a.empty() ? ApVal::nil() : a[0];
            auto idx = std::make_shared<size_t>(0);
            ApVal iter = ApVal::func([idx](const std::vector<ApVal>& ia) -> ApMulti {
                if (ia.empty() || ia[0].tag != Tag::Table || !ia[0].t) return ApVal::nil();
                auto& ents = ia[0].t->entries;
                if (*idx >= ents.size()) return ApVal::nil();
                auto kv = ents[(*idx)++];
                return ApMulti({kv.first, kv.second});
            });
            return ApMulti({iter, tb, ApVal::nil()});
        }));
        g->setRaw(ApVal::str("ipairs"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            ApVal tb = a.empty() ? ApVal::nil() : a[0];
            ApVal iter = ApVal::func([](const std::vector<ApVal>& ia) -> ApMulti {
                if (ia.size() < 2 || ia[0].tag != Tag::Table || !ia[0].t) return ApVal::nil();
                int64_t next = ia[1].toInt() + 1;
                ApVal v = ia[0].t->getRaw(ApVal::num(next));
                if (v.isNil()) return ApVal::nil();
                return ApMulti({ApVal::num(next), v});
            });
            return ApMulti({iter, tb, ApVal::num(0)});
        }));
        g->setRaw(ApVal::str("next"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || a[0].tag != Tag::Table || !a[0].t) return ApVal::nil();
            auto& ents = a[0].t->entries;
            if (ents.empty()) return ApVal::nil();
            if (a.size() < 2 || a[1].isNil()) return ApMulti({ents[0].first, ents[0].second});
            for (size_t i = 0; i + 1 < ents.size(); ++i) {
                if (ents[i].first.equals(a[1])) return ApMulti({ents[i + 1].first, ents[i + 1].second});
            }
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("require"), ApVal::func([this](const std::vector<ApVal>& a) -> ApMulti {
            std::string name = a.empty() ? "" : a[0].toStr();
            auto cit = requireCache.find(name);
            if (cit != requireCache.end()) return cit->second;
            auto mit = embeddedModules.find(name);
            if (mit != embeddedModules.end()) {
                ApVal r = mit->second().first();
                if (r.isNil()) r = ApVal::boolean(true);
                requireCache[name] = r;
                return r;
            }
            return ApVal::nil();
        }));

        // 3. string 库
        auto strTb = std::make_shared<ApTable>();
        for (const char* m : {"len", "lower", "upper", "reverse", "rep", "sub", "byte", "find", "gsub", "format"}) {
            std::string mn(m);
            strTb->setRaw(ApVal::str(mn), ApVal::func([mn](const std::vector<ApVal>& a) -> ApMulti {
                if (a.empty()) return ApVal::nil();
                std::vector<ApVal> rest(a.begin() + 1, a.end());
                return callStringMethod(a[0].toStr(), mn, rest);
            }));
        }
        strTb->setRaw(ApVal::str("char"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            std::string out;
            for (const auto& v : a) out.push_back(static_cast<char>(v.toInt()));
            return ApVal::str(std::move(out));
        }));
        g->setRaw(ApVal::str("string"), ApVal::table(strTb));

        // 4. table 库
        auto tabTb = std::make_shared<ApTable>();
        tabTb->setRaw(ApVal::str("insert"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.size() < 2 || a[0].tag != Tag::Table || !a[0].t) return ApVal::nil();
            auto& tb = *a[0].t;
            int64_t n = static_cast<int64_t>(tb.arrayLen());
            if (a.size() == 2) {
                tb.setRaw(ApVal::num(n + 1), a[1]);
            } else {
                int64_t pos = a[1].toInt();
                for (int64_t i = n; i >= pos; --i) tb.setRaw(ApVal::num(i + 1), tb.getRaw(ApVal::num(i)));
                tb.setRaw(ApVal::num(pos), a[2]);
            }
            return ApVal::nil();
        }));
        tabTb->setRaw(ApVal::str("remove"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || a[0].tag != Tag::Table || !a[0].t) return ApVal::nil();
            auto& tb = *a[0].t;
            int64_t n = static_cast<int64_t>(tb.arrayLen());
            if (n == 0) return ApVal::nil();
            int64_t pos = a.size() >= 2 ? a[1].toInt() : n;
            ApVal old = tb.getRaw(ApVal::num(pos));
            for (int64_t i = pos; i < n; ++i) tb.setRaw(ApVal::num(i), tb.getRaw(ApVal::num(i + 1)));
            tb.setRaw(ApVal::num(n), ApVal::nil());
            return old;
        }));
        tabTb->setRaw(ApVal::str("concat"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || a[0].tag != Tag::Table || !a[0].t) return ApVal::str("");
            std::string sep = a.size() >= 2 ? a[1].toStr() : "";
            int64_t i = a.size() >= 3 ? a[2].toInt() : 1;
            int64_t j = a.size() >= 4 ? a[3].toInt() : static_cast<int64_t>(a[0].t->arrayLen());
            std::string out;
            for (int64_t k = i; k <= j; ++k) {
                if (k > i) out += sep;
                out += a[0].t->getRaw(ApVal::num(k)).toStr();
            }
            return ApVal::str(std::move(out));
        }));
        tabTb->setRaw(ApVal::str("sort"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || a[0].tag != Tag::Table || !a[0].t) return ApVal::nil();
            auto& tb = *a[0].t;
            size_t n = tb.arrayLen();
            std::vector<ApVal> arr;
            arr.reserve(n);
            for (size_t i = 1; i <= n; ++i) arr.push_back(tb.getRaw(ApVal::num(static_cast<int64_t>(i))));
            ApVal cmp = a.size() >= 2 ? a[1] : ApVal::nil();
            std::sort(arr.begin(), arr.end(), [&](const ApVal& x, const ApVal& y) {
                if (cmp.tag == Tag::Func) return cmp.call({x, y}).first().truthy();
                return opLt(x, y).truthy();
            });
            for (size_t i = 1; i <= n; ++i) tb.setRaw(ApVal::num(static_cast<int64_t>(i)), arr[i - 1]);
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("table"), ApVal::table(tabTb));

        // 5. math 库
        auto mTb = std::make_shared<ApTable>();
        mTb->setRaw(ApVal::str("pi"), ApVal::num(3.14159265358979323846));
        mTb->setRaw(ApVal::str("huge"), ApVal::num(HUGE_VAL));
        mTb->setRaw(ApVal::str("abs"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::fabs(a.empty() ? 0.0 : a[0].toNum())); }));
        mTb->setRaw(ApVal::str("floor"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::floor(a.empty() ? 0.0 : a[0].toNum())); }));
        mTb->setRaw(ApVal::str("ceil"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::ceil(a.empty() ? 0.0 : a[0].toNum())); }));
        mTb->setRaw(ApVal::str("sqrt"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::sqrt(a.empty() ? 0.0 : a[0].toNum())); }));
        mTb->setRaw(ApVal::str("sin"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::sin(a.empty() ? 0.0 : a[0].toNum())); }));
        mTb->setRaw(ApVal::str("cos"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::cos(a.empty() ? 0.0 : a[0].toNum())); }));
        mTb->setRaw(ApVal::str("pow"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti { return ApVal::num(std::pow(a.size() > 0 ? a[0].toNum() : 0.0, a.size() > 1 ? a[1].toNum() : 1.0)); }));
        mTb->setRaw(ApVal::str("min"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty()) return ApVal::nil();
            double m = a[0].toNum();
            for (size_t i = 1; i < a.size(); ++i) m = std::min(m, a[i].toNum());
            return ApVal::num(m);
        }));
        mTb->setRaw(ApVal::str("max"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty()) return ApVal::nil();
            double m = a[0].toNum();
            for (size_t i = 1; i < a.size(); ++i) m = std::max(m, a[i].toNum());
            return ApVal::num(m);
        }));
        mTb->setRaw(ApVal::str("randomseed"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            std::srand(static_cast<unsigned int>(a.empty() ? std::time(nullptr) : a[0].toInt()));
            return ApVal::nil();
        }));
        mTb->setRaw(ApVal::str("random"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            double u = static_cast<double>(std::rand()) / (static_cast<double>(RAND_MAX) + 1.0);
            if (a.empty()) return ApVal::num(u);
            if (a.size() == 1) return ApVal::num(std::floor(u * a[0].toNum()) + 1.0);
            double lo = a[0].toNum(), hi = a[1].toNum();
            return ApVal::num(std::floor(u * (hi - lo + 1.0)) + lo);
        }));
        g->setRaw(ApVal::str("math"), ApVal::table(mTb));

        // 6. os / io / bit / jsonLib
        auto osTb = std::make_shared<ApTable>();
        osTb->setRaw(ApVal::str("time"), ApVal::func([](const std::vector<ApVal>&) -> ApMulti { return ApVal::num(static_cast<int64_t>(std::time(nullptr))); }));
        osTb->setRaw(ApVal::str("clock"), ApVal::func([](const std::vector<ApVal>&) -> ApMulti { return ApVal::num(static_cast<double>(std::clock()) / CLOCKS_PER_SEC); }));
        osTb->setRaw(ApVal::str("execute"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            int rc = std::system(a.empty() ? "" : a[0].toStr().c_str());
            return ApVal::num(rc);
        }));
        osTb->setRaw(ApVal::str("getenv"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            const char* v = a.empty() ? nullptr : std::getenv(a[0].toStr().c_str());
            return v ? ApVal::str(v) : ApVal::nil();
        }));
        osTb->setRaw(ApVal::str("remove"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            return ApVal::boolean(!a.empty() && std::remove(a[0].toStr().c_str()) == 0);
        }));
        osTb->setRaw(ApVal::str("date"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            std::string fmt = a.empty() ? "%Y-%m-%d %H:%M:%S" : a[0].toStr();
            std::time_t tt = a.size() >= 2 ? static_cast<std::time_t>(a[1].toInt()) : std::time(nullptr);
            std::tm tmBuf{};
            localtime_r(&tt, &tmBuf);
            char buf[128];
            std::strftime(buf, sizeof(buf), fmt.c_str(), &tmBuf);
            return ApVal::str(buf);
        }));
        g->setRaw(ApVal::str("os"), ApVal::table(osTb));

        auto ioTb = std::make_shared<ApTable>();
        ioTb->setRaw(ApVal::str("open"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty()) return ApVal::nil();
            std::string path = a[0].toStr();
            std::string mode = a.size() >= 2 ? a[1].toStr() : "r";
            FILE* fp = std::fopen(path.c_str(), mode.c_str());
            if (!fp) return ApMulti({ApVal::nil(), ApVal::str("open failed")});
            auto ho = std::make_shared<ApHandleObj>();
            ho->kind = "file";
            ho->ownsRemote = false;
            ho->filePtr = fp;
            return ApVal::handle(std::move(ho));
        }));
        g->setRaw(ApVal::str("io"), ApVal::table(ioTb));

        auto bitTb = std::make_shared<ApTable>();
        bitTb->setRaw(ApVal::str("band"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            uint32_t r = a.empty() ? 0u : static_cast<uint32_t>(a[0].toInt());
            for (size_t i = 1; i < a.size(); ++i) r &= static_cast<uint32_t>(a[i].toInt());
            return ApVal::num(static_cast<int64_t>(static_cast<int32_t>(r)));
        }));
        bitTb->setRaw(ApVal::str("bor"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            uint32_t r = 0;
            for (const auto& v : a) r |= static_cast<uint32_t>(v.toInt());
            return ApVal::num(static_cast<int64_t>(static_cast<int32_t>(r)));
        }));
        bitTb->setRaw(ApVal::str("bxor"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            uint32_t r = 0;
            for (const auto& v : a) r ^= static_cast<uint32_t>(v.toInt());
            return ApVal::num(static_cast<int64_t>(static_cast<int32_t>(r)));
        }));
        bitTb->setRaw(ApVal::str("bnot"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            return ApVal::num(static_cast<int64_t>(static_cast<int32_t>(~static_cast<uint32_t>(a.empty() ? 0 : a[0].toInt()))));
        }));
        bitTb->setRaw(ApVal::str("lshift"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            uint32_t x = a.size() > 0 ? static_cast<uint32_t>(a[0].toInt()) : 0u;
            uint32_t n = a.size() > 1 ? (static_cast<uint32_t>(a[1].toInt()) & 31u) : 0u;
            return ApVal::num(static_cast<int64_t>(static_cast<int32_t>(x << n)));
        }));
        bitTb->setRaw(ApVal::str("rshift"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            uint32_t x = a.size() > 0 ? static_cast<uint32_t>(a[0].toInt()) : 0u;
            uint32_t n = a.size() > 1 ? (static_cast<uint32_t>(a[1].toInt()) & 31u) : 0u;
            return ApVal::num(static_cast<int64_t>(static_cast<int32_t>(x >> n)));
        }));
        g->setRaw(ApVal::str("bit"), ApVal::table(bitTb));

        auto jsonTb = std::make_shared<ApTable>();
        jsonTb->setRaw(ApVal::str("encode"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            std::string out;
            valToJson(a.empty() ? ApVal::nil() : a[0], out, 0);
            return ApVal::str(std::move(out));
        }));
        jsonTb->setRaw(ApVal::str("decode"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            return a.empty() ? ApVal::nil() : jsonDecode(a[0].toStr());
        }));
        g->setRaw(ApVal::str("jsonLib"), ApVal::table(jsonTb));

        // 7. 原生 C++ std::thread 多线程库（零 Lua VM！）
        auto thTb = std::make_shared<ApTable>();
        static std::atomic<int64_t> nextTid{1};
        thTb->setRaw(ApVal::str("start"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            if (a.empty() || a[0].tag != Tag::Func) return ApVal::nil();
            ApVal fn = a[0];
            std::vector<ApVal> callArgs(a.begin() + 1, a.end());
            auto ho = std::make_shared<ApHandleObj>();
            ho->kind = "thread";
            ho->ownsRemote = false;
            ho->threadPtr = std::make_shared<ApHandleObj::ThreadState>();
            ho->threadPtr->tid = nextTid.fetch_add(1);
            auto ts = ho->threadPtr;
            ts->th = std::thread([fn, callArgs, ts]() {
                try {
                    fn.call(callArgs);
                } catch (const std::exception& e) {
                    std::fprintf(stderr, "[AOT-Thread %lld] error: %s\n", static_cast<long long>(ts->tid), e.what());
                }
                ts->alive.store(false);
            });
            return ApVal::handle(std::move(ho));
        }));
        thTb->setRaw(ApVal::str("lock"), ApVal::func([](const std::vector<ApVal>&) -> ApMulti {
            auto ho = std::make_shared<ApHandleObj>();
            ho->kind = "lock";
            ho->ownsRemote = false;
            ho->lockPtr = std::make_shared<std::mutex>();
            return ApVal::handle(std::move(ho));
        }));
        thTb->setRaw(ApVal::str("channel"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            auto ho = std::make_shared<ApHandleObj>();
            ho->kind = "channel";
            ho->ownsRemote = false;
            ho->chanPtr = std::make_shared<ApChanState>();
            ho->chanPtr->cap = static_cast<size_t>(std::max<int64_t>(1, a.empty() ? 16 : a[0].toInt()));
            return ApVal::handle(std::move(ho));
        }));
        thTb->setRaw(ApVal::str("sleep"), ApVal::func([](const std::vector<ApVal>& a) -> ApMulti {
            apSleepMs(a.empty() ? 0 : a[0].toInt());
            return ApVal::nil();
        }));
        g->setRaw(ApVal::str("thread"), ApVal::table(thTb));
    }
};

inline GlobalEnv& env() {
    static GlobalEnv inst;
    return inst;
}

inline ApVal getG(const std::string& name) {
    return env().g->getRaw(ApVal::str(name));
}

inline void setG(const std::string& name, const ApVal& v) {
    env().g->setRaw(ApVal::str(name), v);
}

// ==================== 11. 零 Lua 虚拟机主入口（自解压 + 初始化 libautoplay.so + 运行用户原生代码） ====================

inline void handleSignal(int sig) {
    if (gStoppingFlag().exchange(true)) _exit(128 + sig);
    if (coreApi().shutdown) coreApi().shutdown();
    _exit(128 + sig);
}

#ifndef AUTOPLAY_TARGET_ABI
#define AUTOPLAY_TARGET_ABI "android"
#endif

inline int runAotMain(int argc, char** argv, std::function<void()> userEntry) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    setvbuf(stderr, nullptr, _IONBF, 0);

#ifndef AUTOPLAY_STEALTH_BUILD
    std::printf("[AutoPlay-AOT] Native Binary Started | PID=%d | ABI=%s | Zero-VM\n",
                static_cast<int>(::getpid()), AUTOPLAY_TARGET_ABI);
#endif

    signal(SIGINT, handleSignal);
    signal(SIGTERM, handleSignal);
    signal(SIGHUP, handleSignal);

    // 1. 自解压尾部加密依赖包（含 DEX / UIHost APK / libautoplay.so / res / ui / libs）
    SelfBundleInfo bundle;
    std::string bundleErr;
    if (!extractSelfBundle(bundle, bundleErr)) {
#ifndef AUTOPLAY_STEALTH_BUILD
        std::fprintf(stderr, "[AutoPlay-AOT] extract bundle failed: %s\n", bundleErr.c_str());
#else
        std::fprintf(stderr, "E1\n");
#endif
        return 1;
    }
    if (bundle.hasBundle) {
        setAutoplayRuntimeDir(bundle.extractDir);
        ::chdir(bundle.extractDir.c_str());
        const char* oldLd = std::getenv("LD_LIBRARY_PATH");
        std::string newLd = bundle.extractDir + "/libs:" + bundle.extractDir + ":/data/local/tmp/autoplay:/data/local/tmp";
        if (oldLd && *oldLd) { newLd += ":"; newLd += oldLd; }
        ::setenv("LD_LIBRARY_PATH", newLd.c_str(), 1);
#ifndef AUTOPLAY_STEALTH_BUILD
        std::printf("[AutoPlay-AOT] Bundle extracted -> %s/ (%zu files)\n",
                    bundle.extractDir.c_str(), bundle.totalFiles);
#endif
    }

    // 2. 加载统一后端 libautoplay.so
    std::string coreSoPath = resolveAutoplaySoPath("libautoplay.so", "/data/local/tmp/autoplay/libautoplay.so");
    if (!autoplayPathIsRegularFile(coreSoPath)) {
        if (autoplayPathIsRegularFile("./libautoplay.so")) coreSoPath = "./libautoplay.so";
        else if (autoplayPathIsRegularFile("/data/local/tmp/libautoplay.so")) coreSoPath = "/data/local/tmp/libautoplay.so";
        else {
#ifndef AUTOPLAY_STEALTH_BUILD
            std::fprintf(stderr, "[AutoPlay-AOT] missing libautoplay.so in %s\n", autoplayRuntimeDir().c_str());
#else
            std::fprintf(stderr, "E2\n");
#endif
            return 1;
        }
    }
    std::string loadErr;
    if (!coreApi().load(coreSoPath, loadErr)) {
#ifndef AUTOPLAY_STEALTH_BUILD
        std::fprintf(stderr, "[AutoPlay-AOT] load libautoplay.so failed: %s\n", loadErr.c_str());
#else
        std::fprintf(stderr, "E3\n");
#endif
        return 1;
    }
    coreApi().set_runtime_dir(autoplayRuntimeDir().c_str());
    coreApi().set_args(argc, const_cast<const char* const*>(argv));

    std::string resolvedDex = bundle.dexPath;
    std::string resolvedApk = bundle.uiHostApkPath;
    if (resolvedDex.empty()) {
        std::string rtDex = autoplayRuntimeDir() + "/autoplay.dex";
        if (autoplayPathIsRegularFile(rtDex)) resolvedDex = rtDex;
        else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay/autoplay.dex")) resolvedDex = "/data/local/tmp/autoplay/autoplay.dex";
        else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay.dex")) resolvedDex = "/data/local/tmp/autoplay.dex";
    }
    if (resolvedApk.empty()) {
        std::string rtApk = autoplayRuntimeDir() + "/autoplay-uihost.apk";
        if (autoplayPathIsRegularFile(rtApk)) resolvedApk = rtApk;
        else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay/autoplay-uihost.apk")) resolvedApk = "/data/local/tmp/autoplay/autoplay-uihost.apk";
        else if (autoplayPathIsRegularFile("/data/local/tmp/autoplay-uihost.apk")) resolvedApk = "/data/local/tmp/autoplay-uihost.apk";
    }
    if (resolvedDex.empty()) {
#ifndef AUTOPLAY_STEALTH_BUILD
        std::fprintf(stderr, "[AutoPlay-AOT] missing autoplay.dex\n");
#else
        std::fprintf(stderr, "E4\n");
#endif
        return 1;
    }
    if (!coreApi().init(resolvedDex.c_str(), resolvedApk.empty() ? nullptr : resolvedApk.c_str())) {
#ifndef AUTOPLAY_STEALTH_BUILD
        std::fprintf(stderr, "[AutoPlay-AOT] DEX init failed: %s\n",
                     coreApi().last_error ? coreApi().last_error() : "unknown");
#else
        std::fprintf(stderr, "E5\n");
#endif
        return 1;
    }

    // 3. 填充全局 arg 表与 device 只读信息
    auto argTb = std::make_shared<ApTable>();
    for (int i = 0; i < argc; ++i) {
        argTb->setRaw(ApVal::num(i), ApVal::str(argv[i]));
    }
    setG("arg", ApVal::table(argTb));

    // 预热 motion.KEYCODE_* 与 device.* 静态常量（1:1 匹配 autoplay.lua）
    for (const char* cname : {"motion", "device"}) {
        ApVal consts = invokeApiPlain(cname, "$constants", {}).first();
        if (consts.tag == Tag::Table && consts.t) {
            auto tb = consts.t;
            auto proxy = env().makeModuleProxy(cname);
            auto meta = std::make_shared<ApTable>();
            meta->setRaw(ApVal::str("__index"), proxy);
            tb->metatable = meta;
            setG(cname, ApVal::table(tb));
        }
    }

    int exitCode = 0;
    try {
        userEntry();
    } catch (const std::exception& e) {
#ifndef AUTOPLAY_STEALTH_BUILD
        std::fprintf(stderr, "[AutoPlay-AOT] Runtime error: %s\n", e.what());
#else
        std::fprintf(stderr, "E6: %s\n", e.what());
#endif
        exitCode = 1;
    }

    gStoppingFlag().store(true);
    if (coreApi().shutdown) coreApi().shutdown();
    return exitCode;
}

} // namespace ap_aot
