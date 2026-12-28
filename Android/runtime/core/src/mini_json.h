#pragma once

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <string>
#include <utility>
#include <vector>

namespace ap {

struct JsonVal {
    enum class Type { Null, Bool, Number, String, Array, Object };

    Type type = Type::Null;
    bool bVal = false;
    double nVal = 0.0;
    std::string sVal;
    std::vector<JsonVal> aVal;
    std::vector<std::pair<std::string, JsonVal>> oVal;

    JsonVal() = default;
    static JsonVal makeNull() { return JsonVal(); }
    static JsonVal makeBool(bool b) { JsonVal v; v.type = Type::Bool; v.bVal = b; return v; }
    static JsonVal makeNum(double n) { JsonVal v; v.type = Type::Number; v.nVal = n; return v; }
    static JsonVal makeInt(int64_t n) { JsonVal v; v.type = Type::Number; v.nVal = static_cast<double>(n); return v; }
    static JsonVal makeStr(std::string s) { JsonVal v; v.type = Type::String; v.sVal = std::move(s); return v; }
    static JsonVal makeArr() { JsonVal v; v.type = Type::Array; return v; }
    static JsonVal makeObj() { JsonVal v; v.type = Type::Object; return v; }

    bool isNull() const { return type == Type::Null; }
    bool isBool() const { return type == Type::Bool; }
    bool isNum()  const { return type == Type::Number; }
    bool isStr()  const { return type == Type::String; }
    bool isArr()  const { return type == Type::Array; }
    bool isObj()  const { return type == Type::Object; }

    bool asBool(bool def = false) const {
        if (type == Type::Bool) return bVal;
        if (type == Type::Number) return nVal != 0.0;
        return def;
    }
    double asNum(double def = 0.0) const {
        if (type == Type::Number) return nVal;
        if (type == Type::String && !sVal.empty()) return std::strtod(sVal.c_str(), nullptr);
        return def;
    }
    int64_t asInt(int64_t def = 0) const {
        if (type == Type::Number) return static_cast<int64_t>(nVal);
        if (type == Type::String && !sVal.empty()) return std::strtoll(sVal.c_str(), nullptr, 10);
        return def;
    }
    std::string asStr(const std::string& def = "") const {
        if (type == Type::String) return sVal;
        if (type == Type::Bool) return bVal ? "true" : "false";
        if (type == Type::Number) {
            if (std::floor(nVal) == nVal && std::fabs(nVal) < 9007199254740992.0) {
                return std::to_string(static_cast<int64_t>(nVal));
            }
            char buf[64];
            std::snprintf(buf, sizeof(buf), "%.14g", nVal);
            return std::string(buf);
        }
        return def;
    }

    void push(JsonVal v) {
        if (type != Type::Array) type = Type::Array;
        aVal.push_back(std::move(v));
    }

    void set(const std::string& k, JsonVal v) {
        if (type != Type::Object) type = Type::Object;
        for (auto& kv : oVal) {
            if (kv.first == k) {
                kv.second = std::move(v);
                return;
            }
        }
        oVal.emplace_back(k, std::move(v));
    }

    const JsonVal* get(const std::string& k) const {
        if (type != Type::Object) return nullptr;
        for (const auto& kv : oVal) {
            if (kv.first == k) return &kv.second;
        }
        return nullptr;
    }

    const JsonVal& at(size_t idx) const {
        static const JsonVal kNull;
        if (type == Type::Array && idx < aVal.size()) return aVal[idx];
        return kNull;
    }

    size_t size() const {
        if (type == Type::Array) return aVal.size();
        if (type == Type::Object) return oVal.size();
        return 0;
    }
};

inline void jsonAppendEscaped(std::string& out, const std::string& s) {
    out.push_back('"');
    for (unsigned char c : s) {
        switch (c) {
            case '"':  out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b";  break;
            case '\f': out += "\\f";  break;
            case '\n': out += "\\n";  break;
            case '\r': out += "\\r";  break;
            case '\t': out += "\\t";  break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof(buf), "\\u%04x", c);
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
                break;
        }
    }
    out.push_back('"');
}

inline void jsonDumpTo(const JsonVal& v, std::string& out) {
    switch (v.type) {
        case JsonVal::Type::Null:
            out += "null";
            break;
        case JsonVal::Type::Bool:
            out += v.bVal ? "true" : "false";
            break;
        case JsonVal::Type::Number: {
            if (!std::isfinite(v.nVal)) {
                out += "null";
            } else if (std::floor(v.nVal) == v.nVal && std::fabs(v.nVal) < 9007199254740992.0) {
                char buf[32];
                std::snprintf(buf, sizeof(buf), "%lld", static_cast<long long>(v.nVal));
                out += buf;
            } else {
                char buf[64];
                std::snprintf(buf, sizeof(buf), "%.15g", v.nVal);
                out += buf;
            }
            break;
        }
        case JsonVal::Type::String:
            jsonAppendEscaped(out, v.sVal);
            break;
        case JsonVal::Type::Array:
            out.push_back('[');
            for (size_t i = 0; i < v.aVal.size(); ++i) {
                if (i > 0) out.push_back(',');
                jsonDumpTo(v.aVal[i], out);
            }
            out.push_back(']');
            break;
        case JsonVal::Type::Object:
            out.push_back('{');
            for (size_t i = 0; i < v.oVal.size(); ++i) {
                if (i > 0) out.push_back(',');
                jsonAppendEscaped(out, v.oVal[i].first);
                out.push_back(':');
                jsonDumpTo(v.oVal[i].second, out);
            }
            out.push_back('}');
            break;
    }
}

inline std::string jsonDump(const JsonVal& v) {
    std::string out;
    out.reserve(128);
    jsonDumpTo(v, out);
    return out;
}

class JsonParser {
public:
    JsonParser(const char* src, size_t len) : s_(src), n_(len) {}

    bool parse(JsonVal& out) {
        skipWs();
        if (!parseValue(out)) return false;
        skipWs();
        return true;
    }

private:
    const char* s_;
    size_t n_;
    size_t p_ = 0;

    void skipWs() {
        while (p_ < n_) {
            char c = s_[p_];
            if (c == ' ' || c == '\t' || c == '\n' || c == '\r') ++p_;
            else break;
        }
    }

    static void appendUtf8(std::string& out, uint32_t cp) {
        if (cp <= 0x7F) {
            out.push_back(static_cast<char>(cp));
        } else if (cp <= 0x7FF) {
            out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        } else if (cp <= 0xFFFF) {
            out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        } else if (cp <= 0x10FFFF) {
            out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        }
    }

    bool parseHex4(uint32_t& out) {
        if (p_ + 4 > n_) return false;
        uint32_t v = 0;
        for (int i = 0; i < 4; ++i) {
            char c = s_[p_++];
            v <<= 4;
            if (c >= '0' && c <= '9') v |= static_cast<uint32_t>(c - '0');
            else if (c >= 'a' && c <= 'f') v |= static_cast<uint32_t>(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F') v |= static_cast<uint32_t>(c - 'A' + 10);
            else return false;
        }
        out = v;
        return true;
    }

    bool parseString(std::string& out) {
        if (p_ >= n_ || s_[p_] != '"') return false;
        ++p_;
        out.clear();
        while (p_ < n_) {
            char c = s_[p_++];
            if (c == '"') return true;
            if (c == '\\') {
                if (p_ >= n_) return false;
                char esc = s_[p_++];
                switch (esc) {
                    case '"': case '\\': case '/': out.push_back(esc); break;
                    case 'b': out.push_back('\b'); break;
                    case 'f': out.push_back('\f'); break;
                    case 'n': out.push_back('\n'); break;
                    case 'r': out.push_back('\r'); break;
                    case 't': out.push_back('\t'); break;
                    case 'u': {
                        uint32_t cp = 0;
                        if (!parseHex4(cp)) return false;
                        if (cp >= 0xD800 && cp <= 0xDBFF && p_ + 2 <= n_ && s_[p_] == '\\' && s_[p_ + 1] == 'u') {
                            p_ += 2;
                            uint32_t low = 0;
                            if (!parseHex4(low)) return false;
                            if (low >= 0xDC00 && low <= 0xDFFF) {
                                cp = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                            }
                        }
                        appendUtf8(out, cp);
                        break;
                    }
                    default: out.push_back(esc); break;
                }
            } else {
                out.push_back(c);
            }
        }
        return false;
    }

    bool parseValue(JsonVal& out) {
        skipWs();
        if (p_ >= n_) return false;
        char c = s_[p_];
        if (c == '"') {
            out = JsonVal::makeStr("");
            return parseString(out.sVal);
        }
        if (c == '[') {
            ++p_;
            out = JsonVal::makeArr();
            skipWs();
            if (p_ < n_ && s_[p_] == ']') { ++p_; return true; }
            while (p_ < n_) {
                JsonVal item;
                if (!parseValue(item)) return false;
                out.aVal.push_back(std::move(item));
                skipWs();
                if (p_ < n_ && s_[p_] == ',') { ++p_; continue; }
                if (p_ < n_ && s_[p_] == ']') { ++p_; return true; }
                return false;
            }
            return false;
        }
        if (c == '{') {
            ++p_;
            out = JsonVal::makeObj();
            skipWs();
            if (p_ < n_ && s_[p_] == '}') { ++p_; return true; }
            while (p_ < n_) {
                skipWs();
                std::string k;
                if (!parseString(k)) return false;
                skipWs();
                if (p_ >= n_ || s_[p_] != ':') return false;
                ++p_;
                JsonVal val;
                if (!parseValue(val)) return false;
                out.oVal.emplace_back(std::move(k), std::move(val));
                skipWs();
                if (p_ < n_ && s_[p_] == ',') { ++p_; continue; }
                if (p_ < n_ && s_[p_] == '}') { ++p_; return true; }
                return false;
            }
            return false;
        }
        if (c == 't' && p_ + 4 <= n_ && std::memcmp(s_ + p_, "true", 4) == 0) {
            p_ += 4; out = JsonVal::makeBool(true); return true;
        }
        if (c == 'f' && p_ + 5 <= n_ && std::memcmp(s_ + p_, "false", 5) == 0) {
            p_ += 5; out = JsonVal::makeBool(false); return true;
        }
        if (c == 'n' && p_ + 4 <= n_ && std::memcmp(s_ + p_, "null", 4) == 0) {
            p_ += 4; out = JsonVal::makeNull(); return true;
        }
        char* endPtr = nullptr;
        double num = std::strtod(s_ + p_, &endPtr);
        if (endPtr == s_ + p_) return false;
        p_ = static_cast<size_t>(endPtr - s_);
        out = JsonVal::makeNum(num);
        return true;
    }
};

inline bool jsonParse(const std::string& src, JsonVal& out) {
    JsonParser parser(src.data(), src.size());
    return parser.parse(out);
}

inline bool jsonParse(const char* src, JsonVal& out) {
    if (!src) return false;
    JsonParser parser(src, std::strlen(src));
    return parser.parse(out);
}

} // namespace ap
