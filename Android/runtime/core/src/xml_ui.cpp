#include "xml_ui.h"
#include "autoplay.h"

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <sstream>

namespace ap {
namespace {

std::atomic<int> gXmlLayoutSeq{0};

std::string trimStr(const std::string& s) {
    size_t a = 0;
    while (a < s.size() && std::isspace(static_cast<unsigned char>(s[a]))) ++a;
    size_t b = s.size();
    while (b > a && std::isspace(static_cast<unsigned char>(s[b - 1]))) --b;
    return s.substr(a, b - a);
}

std::string toLower(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

void appendUtf8Cp(std::string& out, uint32_t cp) {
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

std::string xmlUnescape(const std::string& s) {
    if (s.find('&') == std::string::npos) return s;
    std::string out;
    out.reserve(s.size());
    for (size_t i = 0; i < s.size();) {
        if (s[i] == '&') {
            size_t semi = s.find(';', i + 1);
            if (semi != std::string::npos && semi - i <= 12) {
                std::string ent = s.substr(i + 1, semi - i - 1);
                if (ent == "amp") { out.push_back('&'); i = semi + 1; continue; }
                if (ent == "lt") { out.push_back('<'); i = semi + 1; continue; }
                if (ent == "gt") { out.push_back('>'); i = semi + 1; continue; }
                if (ent == "quot") { out.push_back('"'); i = semi + 1; continue; }
                if (ent == "apos") { out.push_back('\''); i = semi + 1; continue; }
                if (ent.size() >= 3 && ent[0] == '#' && (ent[1] == 'x' || ent[1] == 'X')) {
                    uint32_t cp = static_cast<uint32_t>(std::strtoul(ent.c_str() + 2, nullptr, 16));
                    appendUtf8Cp(out, cp);
                    i = semi + 1;
                    continue;
                }
                if (ent.size() >= 2 && ent[0] == '#') {
                    uint32_t cp = static_cast<uint32_t>(std::strtoul(ent.c_str() + 1, nullptr, 10));
                    appendUtf8Cp(out, cp);
                    i = semi + 1;
                    continue;
                }
            }
        }
        out.push_back(s[i++]);
    }
    return out;
}

int countLine(const std::string& s, size_t pos) {
    int line = 1;
    size_t lim = std::min(pos, s.size());
    for (size_t i = 0; i < lim; ++i) {
        if (s[i] == '\n') ++line;
    }
    return line;
}

struct XmlNode {
    std::string tag;
    std::string rawTag;
    std::map<std::string, std::string> attrs;
    std::vector<XmlNode> children;
    std::string text;
    int line = 1;

    std::string attr(const char* k1, const char* k2 = nullptr, const char* k3 = nullptr) const {
        auto it = attrs.find(k1);
        if (it != attrs.end()) return it->second;
        if (k2) { it = attrs.find(k2); if (it != attrs.end()) return it->second; }
        if (k3) { it = attrs.find(k3); if (it != attrs.end()) return it->second; }
        return "";
    }
    bool hasAttr(const char* k1, const char* k2 = nullptr) const {
        if (attrs.find(k1) != attrs.end()) return true;
        return k2 && attrs.find(k2) != attrs.end();
    }
};

void parseXmlAttrs(const std::string& raw, std::map<std::string, std::string>& out) {
    size_t i = 0, n = raw.size();
    while (i < n) {
        while (i < n && std::isspace(static_cast<unsigned char>(raw[i]))) ++i;
        if (i >= n) break;
        size_t ks = i;
        while (i < n && (std::isalnum(static_cast<unsigned char>(raw[i])) ||
                         raw[i] == '_' || raw[i] == '-' || raw[i] == ':' || raw[i] == '.')) ++i;
        if (i == ks) { ++i; continue; }
        std::string key = toLower(raw.substr(ks, i - ks));
        while (i < n && std::isspace(static_cast<unsigned char>(raw[i]))) ++i;
        if (i >= n || raw[i] != '=') {
            out[key] = "true";
            continue;
        }
        ++i;
        while (i < n && std::isspace(static_cast<unsigned char>(raw[i]))) ++i;
        if (i >= n) { out[key] = ""; break; }
        char q = raw[i];
        if (q == '"' || q == '\'') {
            ++i;
            size_t close = raw.find(q, i);
            if (close == std::string::npos) {
                out[key] = xmlUnescape(raw.substr(i));
                break;
            }
            out[key] = xmlUnescape(raw.substr(i, close - i));
            i = close + 1;
        } else {
            size_t vs = i;
            while (i < n && !std::isspace(static_cast<unsigned char>(raw[i])) && raw[i] != '/' && raw[i] != '>') ++i;
            out[key] = xmlUnescape(raw.substr(vs, i - vs));
        }
    }
}

bool parseXmlTree(const std::string& rawSrc, XmlNode& outRoot, std::string& outErr) {
    std::string src = rawSrc;
    if (src.size() >= 3 && static_cast<unsigned char>(src[0]) == 0xEF &&
        static_cast<unsigned char>(src[1]) == 0xBB && static_cast<unsigned char>(src[2]) == 0xBF) {
        src.erase(0, 3);
    }

    std::vector<XmlNode> stack;
    std::vector<XmlNode> roots;
    size_t pos = 0, len = src.size();

    auto pushText = [&](const std::string& t) {
        if (!stack.empty() && !t.empty()) stack.back().text += t;
    };

    while (pos < len) {
        size_t lt = src.find('<', pos);
        if (lt == std::string::npos) {
            pushText(xmlUnescape(src.substr(pos)));
            break;
        }
        if (lt > pos) pushText(xmlUnescape(src.substr(pos, lt - pos)));

        if (src.compare(lt, 4, "<!--") == 0) {
            size_t cl = src.find("-->", lt + 4);
            if (cl == std::string::npos) { outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行注释未闭合"; return false; }
            pos = cl + 3;
        } else if (src.compare(lt, 9, "<![CDATA[") == 0) {
            size_t cl = src.find("]]>", lt + 9);
            if (cl == std::string::npos) { outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行 CDATA 未闭合"; return false; }
            pushText(src.substr(lt + 9, cl - (lt + 9)));
            pos = cl + 3;
        } else if (src.compare(lt, 2, "<?") == 0) {
            size_t cl = src.find("?>", lt + 2);
            if (cl == std::string::npos) { outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行声明未闭合"; return false; }
            pos = cl + 2;
        } else if (src.compare(lt, 2, "<!") == 0) {
            size_t cl = src.find('>', lt + 2);
            if (cl == std::string::npos) { outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行 DOCTYPE 未闭合"; return false; }
            pos = cl + 1;
        } else if (src.compare(lt, 2, "</") == 0) {
            size_t cl = src.find('>', lt + 2);
            if (cl == std::string::npos) { outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行结束标签未闭合"; return false; }
            std::string rawName = trimStr(src.substr(lt + 2, cl - (lt + 2)));
            if (stack.empty()) {
                outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行多余结束标签 </" + rawName + ">";
                return false;
            }
            if (stack.back().tag != toLower(rawName)) {
                outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行标签不匹配：期望 </" +
                         stack.back().rawTag + ">，实际为 </" + rawName + ">";
                return false;
            }
            XmlNode done = std::move(stack.back());
            stack.pop_back();
            done.text = trimStr(done.text);
            if (!stack.empty()) stack.back().children.push_back(std::move(done));
            else roots.push_back(std::move(done));
            pos = cl + 1;
        } else {
            size_t gt = std::string::npos;
            char quote = 0;
            for (size_t i = lt + 1; i < len; ++i) {
                char ch = src[i];
                if (quote) {
                    if (ch == quote) quote = 0;
                } else {
                    if (ch == '"' || ch == '\'') quote = ch;
                    else if (ch == '>') { gt = i; break; }
                }
            }
            if (gt == std::string::npos) {
                outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行标签未闭合";
                return false;
            }
            std::string inside = src.substr(lt + 1, gt - (lt + 1));
            bool selfClosing = false;
            if (!inside.empty() && inside.back() == '/') {
                selfClosing = true;
                inside.pop_back();
            }
            size_t ns = 0;
            while (ns < inside.size() && std::isspace(static_cast<unsigned char>(inside[ns]))) ++ns;
            size_t ne = ns;
            while (ne < inside.size() && (std::isalnum(static_cast<unsigned char>(inside[ne])) ||
                                          inside[ne] == '_' || inside[ne] == '-' || inside[ne] == ':' || inside[ne] == '.')) ++ne;
            if (ne == ns) {
                outErr = "XML 第 " + std::to_string(countLine(src, lt)) + " 行标签名非法";
                return false;
            }
            XmlNode node;
            node.rawTag = inside.substr(ns, ne - ns);
            node.tag = toLower(node.rawTag);
            node.line = countLine(src, lt);
            parseXmlAttrs(inside.substr(ne), node.attrs);

            if (selfClosing) {
                if (!stack.empty()) stack.back().children.push_back(std::move(node));
                else roots.push_back(std::move(node));
            } else {
                stack.push_back(std::move(node));
            }
            pos = gt + 1;
        }
    }

    if (!stack.empty()) {
        outErr = "XML 第 " + std::to_string(stack.back().line) + " 行标签 <" + stack.back().rawTag + "> 未闭合";
        return false;
    }
    if (roots.empty()) {
        outErr = "XML 内容为空，未找到根布局标签";
        return false;
    }
    outRoot = std::move(roots[0]);
    return true;
}

int parseDim(const std::string& v, int fallback) {
    if (v.empty()) return fallback;
    std::string l = toLower(trimStr(v));
    if (l == "match_parent" || l == "match" || l == "fill_parent" || l == "fill" || l == "100%") return -1;
    if (l == "wrap_content" || l == "wrap" || l == "auto") return -2;
    if (l.size() > 2 && (l.substr(l.size() - 2) == "px" || l.substr(l.size() - 2) == "dp")) {
        l.erase(l.size() - 2);
    }
    char* end = nullptr;
    double n = std::strtod(l.c_str(), &end);
    return (end != l.c_str()) ? static_cast<int>(n) : fallback;
}

bool parseBool(const std::string& v, bool fallback) {
    if (v.empty()) return fallback;
    std::string l = toLower(trimStr(v));
    if (l == "true" || l == "1" || l == "yes") return true;
    if (l == "false" || l == "0" || l == "no") return false;
    return fallback;
}

int parseGravity(const std::string& v, bool& ok) {
    ok = false;
    if (v.empty()) return 0;
    char* end = nullptr;
    long num = std::strtol(v.c_str(), &end, 10);
    if (end != v.c_str() && *end == '\0') { ok = true; return static_cast<int>(num); }
    int g = 0;
    std::string l = toLower(v);
    size_t i = 0;
    while (i < l.size()) {
        while (i < l.size() && (l[i] == '|' || l[i] == ',' || std::isspace(static_cast<unsigned char>(l[i])))) ++i;
        size_t s = i;
        while (i < l.size() && l[i] != '|' && l[i] != ',' && !std::isspace(static_cast<unsigned char>(l[i]))) ++i;
        std::string tok = l.substr(s, i - s);
        if (tok == "top") g |= 48;
        else if (tok == "bottom") g |= 80;
        else if (tok == "left" || tok == "start") g |= 3;
        else if (tok == "right" || tok == "end") g |= 5;
        else if (tok == "center") g |= 17;
        else if (tok == "center_horizontal" || tok == "center_h") g |= 1;
        else if (tok == "center_vertical" || tok == "center_v") g |= 16;
    }
    ok = (g != 0);
    return g;
}

int parseInputType(const std::string& v, bool& ok) {
    ok = false;
    if (v.empty()) return 1;
    char* end = nullptr;
    long num = std::strtol(v.c_str(), &end, 10);
    if (end != v.c_str() && *end == '\0') { ok = true; return static_cast<int>(num); }
    std::string l = toLower(trimStr(v));
    if (l == "text") { ok = true; return 1; }
    if (l == "number" || l == "int" || l == "integer") { ok = true; return 2; }
    if (l == "phone") { ok = true; return 3; }
    if (l == "datetime" || l == "date" || l == "time") { ok = true; return 4; }
    if (l == "password" || l == "pwd") { ok = true; return 128; }
    return 1;
}

int parseVisibility(const std::string& v, bool& ok) {
    ok = false;
    if (v.empty()) return 0;
    char* end = nullptr;
    long num = std::strtol(v.c_str(), &end, 10);
    if (end != v.c_str() && *end == '\0') { ok = true; return static_cast<int>(num); }
    std::string l = toLower(trimStr(v));
    if (l == "true" || l == "visible" || l == "show") { ok = true; return 0; }
    if (l == "invisible") { ok = true; return 2; }
    if (l == "false" || l == "gone" || l == "hide") { ok = true; return 8; }
    return 0;
}

bool parsePadding(const std::string& v, int& l, int& t, int& r, int& b) {
    if (v.empty()) return false;
    std::vector<int> nums;
    size_t i = 0;
    while (i < v.size()) {
        while (i < v.size() && (v[i] == ',' || std::isspace(static_cast<unsigned char>(v[i])))) ++i;
        size_t s = i;
        while (i < v.size() && v[i] != ',' && !std::isspace(static_cast<unsigned char>(v[i]))) ++i;
        if (i > s) {
            std::string tok = v.substr(s, i - s);
            char* end = nullptr;
            double num = std::strtod(tok.c_str(), &end);
            if (end != tok.c_str()) nums.push_back(static_cast<int>(num));
        }
    }
    if (nums.size() == 1) { l = t = r = b = nums[0]; return true; }
    if (nums.size() == 2) { l = r = nums[0]; t = b = nums[1]; return true; }
    if (nums.size() >= 4) { l = nums[0]; t = nums[1]; r = nums[2]; b = nums[3]; return true; }
    return false;
}

std::vector<std::string> splitItems(const std::string& raw) {
    std::vector<std::string> out;
    if (raw.empty()) return out;
    char sep = (raw.find('|') != std::string::npos) ? '|' : ',';
    size_t pos = 0;
    while (pos <= raw.size()) {
        size_t next = raw.find(sep, pos);
        std::string part = trimStr(next == std::string::npos ? raw.substr(pos) : raw.substr(pos, next - pos));
        if (!part.empty()) out.push_back(std::move(part));
        if (next == std::string::npos) break;
        pos = next + 1;
    }
    return out;
}

std::string readFileText(const std::string& path, bool& ok) {
    ok = false;
    std::ifstream ifs(path, std::ios::binary);
    if (!ifs.is_open()) return "";
    std::ostringstream oss;
    oss << ifs.rdbuf();
    ok = true;
    return oss.str();
}

std::string readFileBase64(const std::string& path) {
    if (path.empty()) return "";
    bool ok = false;
    std::string raw = readFileText(path, ok);
    if (!ok || raw.empty() || raw.size() > 8u * 1024u * 1024u) return "";
    size_t outLen = 0;
    char* b64 = ap_utils_base64_encode(reinterpret_cast<const uint8_t*>(raw.data()), raw.size(), &outLen);
    if (!b64) return "";
    std::string res(b64, outLen);
    ap_core_free(b64);
    return res;
}

std::string resolveImagePath(const std::string& src) {
    if (src.empty()) return "";
    auto exists = [](const std::string& p) {
        std::ifstream f(p, std::ios::binary);
        return f.good();
    };
    if (exists(src)) return src;
    for (const char* pfx : { "./res/", "./ui/", "./资源/", "./界面/" }) {
        std::string cand = std::string(pfx) + src;
        if (exists(cand)) return cand;
    }
    return src;
}

JsonVal makeCmd(const char* op) {
    JsonVal c = JsonVal::makeObj();
    c.set("op", JsonVal::makeStr(op));
    return c;
}

} // namespace

bool compileUiXmlString(const std::string& xmlText,
                        const std::string& overrideLayoutName,
                        const std::string& fallbackName,
                        XmlLayoutBuildResult& out,
                        std::string& outErr) {
    XmlNode root;
    if (!parseXmlTree(xmlText, root, outErr)) return false;
    if (root.tag != "layout" && root.tag != "ui" && root.tag != "window" && root.tag != "page") {
        outErr = "XML 根标签必须为 <Layout>（或 <UI>/<Window>/<Page>），当前为 <" + root.rawTag + ">";
        return false;
    }

    int seq = ++gXmlLayoutSeq;
    std::string layoutName = trimStr(!overrideLayoutName.empty() ? overrideLayoutName :
                                     !root.attr("id", "name").empty() ? root.attr("id", "name") :
                                     !fallbackName.empty() ? fallbackName :
                                     ("xml_layout_" + std::to_string(seq)));
    if (layoutName.empty()) layoutName = "xml_layout_" + std::to_string(seq);

    out = XmlLayoutBuildResult{};
    out.layoutName = layoutName;
    out.defaultShowBottom = parseBool(root.attr("showbottom", "isshowbottom"), true);
    out.defaultShowTitle = parseBool(root.attr("showtitle", "isshowtitle"), true);
    if (root.hasAttr("x")) { out.hasDefaultX = true; out.defaultX = std::atoi(root.attr("x").c_str()); }
    if (root.hasAttr("y")) { out.hasDefaultY = true; out.defaultY = std::atoi(root.attr("y").c_str()); }

    auto pushCmd = [&](JsonVal c) { out.batchCommands.push(std::move(c)); };

    // newLayout（支持 mode="absolute" 自由坐标画布）
    bool isAbsolute = toLower(trimStr(root.attr("mode"))) == "absolute" ||
                      parseBool(root.attr("absolute"), false);
    if (!isAbsolute) {
        for (const auto& ch : root.children) {
            if (ch.hasAttr("x") || ch.hasAttr("y")) { isAbsolute = true; break; }
        }
    }
    {
        JsonVal c = makeCmd("newLayout");
        c.set("name", JsonVal::makeStr(layoutName));
        c.set("w", JsonVal::makeInt(parseDim(root.attr("w", "width"), -2)));
        c.set("h", JsonVal::makeInt(parseDim(root.attr("h", "height"), -2)));
        if (isAbsolute) c.set("mode", JsonVal::makeStr("absolute"));
        pushCmd(std::move(c));
    }
    if (!root.attr("title").empty()) {
        JsonVal c = makeCmd("setTitleText");
        c.set("layout", JsonVal::makeStr(layoutName));
        c.set("text", JsonVal::makeStr(root.attr("title")));
        pushCmd(std::move(c));
    }
    if (!root.attr("titlebg", "titlebackground").empty()) {
        JsonVal c = makeCmd("setTitleBackground");
        c.set("layout", JsonVal::makeStr(layoutName));
        c.set("color", JsonVal::makeStr(root.attr("titlebg", "titlebackground")));
        pushCmd(std::move(c));
    }
    if (!root.attr("bg", "background").empty()) {
        JsonVal c = makeCmd("setBackground");
        c.set("name", JsonVal::makeStr(layoutName));
        c.set("color", JsonVal::makeStr(root.attr("bg", "background")));
        pushCmd(std::move(c));
    }
    if (parseBool(root.attr("fullscreen"), false)) {
        JsonVal c = makeCmd("setFullScreen");
        c.set("name", JsonVal::makeStr(layoutName));
        pushCmd(std::move(c));
    }
    if (!root.attr("onclose").empty()) out.inlineOnClose = root.attr("onclose");
    if (!root.attr("onback", "onbackevent").empty()) {
        out.inlineOnBack = root.attr("onback", "onbackevent");
        JsonVal c = makeCmd("setBackEnabled");
        c.set("layout", JsonVal::makeStr(layoutName));
        c.set("enabled", JsonVal::makeBool(true));
        pushCmd(std::move(c));
    }

    int autoSeq = 0;
    auto nextId = [&](const std::string& pfx) {
        return layoutName + "_" + pfx + "_" + std::to_string(++autoSeq);
    };

    auto applyCommon = [&](const std::string& wid, const XmlNode& node, const std::string& wtype) {
        std::string tc = node.attr("textcolor", "color");
        if (!tc.empty() && wtype != "line") {
            JsonVal c = makeCmd("setTextColor"); c.set("name", JsonVal::makeStr(wid)); c.set("color", JsonVal::makeStr(tc)); pushCmd(std::move(c));
        }
        std::string ts = node.attr("textsize", "size");
        if (!ts.empty()) {
            JsonVal c = makeCmd("setTextSize"); c.set("name", JsonVal::makeStr(wid)); c.set("size", JsonVal::makeNum(std::strtod(ts.c_str(), nullptr))); pushCmd(std::move(c));
        }
        std::string bg = node.attr("bg", "background");
        if (bg.empty() && wtype == "line") bg = node.attr("color");
        if (!bg.empty()) {
            JsonVal c = makeCmd("setBackground"); c.set("name", JsonVal::makeStr(wid)); c.set("color", JsonVal::makeStr(bg)); pushCmd(std::move(c));
        }
        bool gok = false;
        int gr = parseGravity(node.attr("gravity"), gok);
        if (gok) {
            JsonVal c = makeCmd("setGravity"); c.set("name", JsonVal::makeStr(wid)); c.set("alignMode", JsonVal::makeInt(gr)); pushCmd(std::move(c));
        }
        int pl, pt, pr, pb;
        if (parsePadding(node.attr("padding"), pl, pt, pr, pb)) {
            JsonVal c = makeCmd("setPadding"); c.set("name", JsonVal::makeStr(wid));
            c.set("l", JsonVal::makeInt(pl)); c.set("t", JsonVal::makeInt(pt));
            c.set("r", JsonVal::makeInt(pr)); c.set("b", JsonVal::makeInt(pb));
            pushCmd(std::move(c));
        }
        if (node.hasAttr("enabled", "enable")) {
            JsonVal c = makeCmd("setEnable"); c.set("name", JsonVal::makeStr(wid));
            c.set("enable", JsonVal::makeBool(parseBool(node.attr("enabled", "enable"), true)));
            pushCmd(std::move(c));
        }
        bool vok = false;
        int vis = parseVisibility(node.attr("visibility", "visible"), vok);
        if (vok) {
            JsonVal c = makeCmd("setVisiblity"); c.set("name", JsonVal::makeStr(wid)); c.set("state", JsonVal::makeInt(vis)); pushCmd(std::move(c));
        }
        if (parseBool(node.attr("fullscreen"), false)) {
            JsonVal c = makeCmd("setFullScreen"); c.set("name", JsonVal::makeStr(wid)); pushCmd(std::move(c));
        }
        if (node.hasAttr("autofit", "autofitsize")) {
            JsonVal c = makeCmd("setAutoFitSize"); c.set("name", JsonVal::makeStr(wid));
            c.set("isFit", JsonVal::makeBool(parseBool(node.attr("autofit", "autofitsize"), false)));
            pushCmd(std::move(c));
        }
        if (!node.attr("onclick").empty()) out.inlineClicks[wid] = node.attr("onclick");
        if (!node.attr("onchange").empty()) out.inlineChanges[wid] = node.attr("onchange");
    };

    auto attachPos = [](JsonVal& c, const XmlNode& node) {
        if (node.hasAttr("x")) c.set("x", JsonVal::makeInt(parseDim(node.attr("x"), 0)));
        if (node.hasAttr("y")) c.set("y", JsonVal::makeInt(parseDim(node.attr("y"), 0)));
    };

    auto renderChildren = [&](auto& self, const std::string& containerName, const std::vector<XmlNode>& children, bool insideRow, bool inAbs) -> void {
        for (const auto& node : children) {
            const std::string& tag = node.tag;
            if (tag == "row" || tag == "linearlayout" || tag == "hbox") {
                std::string rowId = trimStr(node.attr("id", "name"));
                if (rowId.empty()) rowId = nextId("row");
                std::string gid = trimStr(node.attr("gid"));
                if (!inAbs) {
                    JsonVal c = makeCmd("newRow");
                    c.set("layout", JsonVal::makeStr(containerName));
                    c.set("rowid", JsonVal::makeStr(rowId));
                    c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1)));
                    c.set("h", JsonVal::makeInt(parseDim(node.attr("h", "height"), -2)));
                    if (!gid.empty()) c.set("gid", JsonVal::makeStr(gid));
                    pushCmd(std::move(c));
                    out.widgets[rowId] = "row";
                    applyCommon(rowId, node, "row");
                }
                self(self, containerName, node.children, true, inAbs);
            } else if (tag == "tabview" || tag == "tabs") {
                if (!insideRow && !inAbs) {
                    JsonVal r = makeCmd("newRow");
                    r.set("layout", JsonVal::makeStr(containerName));
                    r.set("rowid", JsonVal::makeStr(nextId("r")));
                    r.set("w", JsonVal::makeInt(-1)); r.set("h", JsonVal::makeInt(-2));
                    pushCmd(std::move(r));
                }
                std::string tvId = trimStr(node.attr("id", "name"));
                if (tvId.empty()) tvId = nextId("tabview");
                JsonVal c = makeCmd("addTabView");
                c.set("layout", JsonVal::makeStr(containerName));
                c.set("name", JsonVal::makeStr(tvId));
                if (node.hasAttr("w", "width")) c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1)));
                c.set("h", JsonVal::makeInt(parseDim(node.attr("h", "height"), -2)));
                attachPos(c, node);
                pushCmd(std::move(c));
                out.widgets[tvId] = "tabview";
                applyCommon(tvId, node, "tabview");
                bool hasChildTabs = false;
                for (const auto& tn : node.children) {
                    if (tn.tag == "tab" || tn.tag == "page") {
                        hasChildTabs = true;
                        std::string tid = trimStr(tn.attr("id", "name"));
                        if (tid.empty()) tid = nextId("tab");
                        std::string ttxt = tn.attr("text", "title", "label");
                        if (ttxt.empty()) ttxt = tid;
                        JsonVal tc = makeCmd("addTab");
                        tc.set("tabName", JsonVal::makeStr(tvId));
                        tc.set("name", JsonVal::makeStr(tid));
                        tc.set("text", JsonVal::makeStr(ttxt));
                        pushCmd(std::move(tc));
                        out.widgets[tid] = "tab";
                        self(self, tid, tn.children, false, false);
                    }
                }
                if (!hasChildTabs) {
                    auto tabNames = splitItems(node.attr("tabs", "options", "items"));
                    for (size_t ti = 0; ti < tabNames.size(); ++ti) {
                        std::string tid = tvId + "_tab_" + std::to_string(ti + 1);
                        JsonVal tc = makeCmd("addTab");
                        tc.set("tabName", JsonVal::makeStr(tvId));
                        tc.set("name", JsonVal::makeStr(tid));
                        tc.set("text", JsonVal::makeStr(tabNames[ti]));
                        pushCmd(std::move(tc));
                        out.widgets[tid] = "tab";
                    }
                }
            } else {
                if (!insideRow && !inAbs) {
                    JsonVal r = makeCmd("newRow");
                    r.set("layout", JsonVal::makeStr(containerName));
                    r.set("rowid", JsonVal::makeStr(nextId("r")));
                    r.set("w", JsonVal::makeInt(-1)); r.set("h", JsonVal::makeInt(-2));
                    pushCmd(std::move(r));
                }
                std::string wid = trimStr(node.attr("id", "name"));
                if (wid.empty()) wid = nextId(tag);
                int ww = parseDim(node.attr("w", "width"), -2);
                int wh = parseDim(node.attr("h", "height"), -2);
                std::string txt = node.hasAttr("text") ? node.attr("text") : node.text;

                if (tag == "textview" || tag == "text" || tag == "label") {
                    JsonVal c = makeCmd("addTextView");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("text", JsonVal::makeStr(txt)); c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "textview"; applyCommon(wid, node, "textview");
                } else if (tag == "button" || tag == "btn") {
                    JsonVal c = makeCmd("addButton");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("text", JsonVal::makeStr(txt)); c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "button"; applyCommon(wid, node, "button");
                } else if (tag == "edittext" || tag == "input" || tag == "edit") {
                    JsonVal c = makeCmd("addEditText");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("text", JsonVal::makeStr(txt)); c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1))); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "edittext";
                    if (!node.attr("hint").empty()) {
                        JsonVal hc = makeCmd("setEditHintText"); hc.set("name", JsonVal::makeStr(wid)); hc.set("hint", JsonVal::makeStr(node.attr("hint"))); pushCmd(std::move(hc));
                    }
                    bool iok = false;
                    int it = parseInputType(node.attr("inputtype", "type"), iok);
                    if (iok) {
                        JsonVal ic = makeCmd("setInputType"); ic.set("name", JsonVal::makeStr(wid)); ic.set("type", JsonVal::makeInt(it)); pushCmd(std::move(ic));
                    }
                    applyCommon(wid, node, "edittext");
                } else if (tag == "checkbox" || tag == "check") {
                    JsonVal c = makeCmd("addCheckBox");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("text", JsonVal::makeStr(txt));
                    c.set("sel", JsonVal::makeBool(parseBool(node.attr("checked", "sel", "selected"), false)));
                    c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "checkbox"; applyCommon(wid, node, "checkbox");
                } else if (tag == "switch" || tag == "toggle") {
                    JsonVal c = makeCmd("addSwitch");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("text", JsonVal::makeStr(txt));
                    c.set("sel", JsonVal::makeBool(parseBool(node.attr("checked", "sel", "selected"), false)));
                    c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "checkbox"; applyCommon(wid, node, "switch");
                } else if (tag == "seekbar" || tag == "slider") {
                    JsonVal c = makeCmd("addSeekBar");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("max", JsonVal::makeInt(std::atoi(node.attr("max").empty() ? "100" : node.attr("max").c_str())));
                    c.set("progress", JsonVal::makeInt(std::atoi(node.attr("progress", "value").empty() ? "50" : node.attr("progress", "value").c_str())));
                    c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1))); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "checkbox"; applyCommon(wid, node, "seekbar");
                } else if (tag == "progressbar" || tag == "progress") {
                    JsonVal c = makeCmd("addProgressBar");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("max", JsonVal::makeInt(std::atoi(node.attr("max").empty() ? "100" : node.attr("max").c_str())));
                    c.set("progress", JsonVal::makeInt(std::atoi(node.attr("progress", "value").empty() ? "50" : node.attr("progress", "value").c_str())));
                    c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1))); c.set("h", JsonVal::makeInt(parseDim(node.attr("h", "height"), 18)));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "progressbar"; applyCommon(wid, node, "progressbar");
                } else if (tag == "radiogroup" || tag == "radio" || tag == "spinner" || tag == "select" || tag == "dropdown") {
                    auto opts = splitItems(node.attr("options", "list", "items"));
                    for (const auto& cn : node.children) {
                        if (cn.tag == "option" || cn.tag == "item") {
                            std::string lbl = cn.attr("text", "label");
                            if (lbl.empty()) lbl = cn.text;
                            if (!lbl.empty()) opts.push_back(lbl);
                        }
                    }
                    JsonVal arr = JsonVal::makeArr();
                    for (const auto& o : opts) arr.push(JsonVal::makeStr(o));
                    bool isRadio = (tag == "radiogroup" || tag == "radio");
                    JsonVal c = makeCmd(isRadio ? "addRadioGroup" : "addSpinner");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("list", std::move(arr));
                    c.set("select", JsonVal::makeInt(std::atoi(node.attr("selected", "select").c_str())));
                    c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    if (isRadio) {
                        bool horiz = parseBool(node.attr("horizontal"), false);
                        if (!node.hasAttr("horizontal") && toLower(trimStr(node.attr("orientation"))) == "horizontal") horiz = true;
                        c.set("horizontal", JsonVal::makeBool(horiz));
                    }
                    attachPos(c, node);
                    pushCmd(std::move(c));
                    std::string wt = isRadio ? "radiogroup" : "spinner";
                    out.widgets[wid] = wt;
                    applyCommon(wid, node, wt);
                } else if (tag == "imageview" || tag == "image" || tag == "img") {
                    std::string p = resolveImagePath(node.attr("src", "path"));
                    JsonVal c = makeCmd("addImageView");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("path", JsonVal::makeStr(p)); c.set("base64", JsonVal::makeStr(readFileBase64(p)));
                    c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "imageview"; applyCommon(wid, node, "imageview");
                } else if (tag == "line" || tag == "divider" || tag == "hr") {
                    JsonVal c = makeCmd("addLine");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1)));
                    c.set("h", JsonVal::makeInt(parseDim(node.attr("h", "height"), 2)));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "line"; applyCommon(wid, node, "line");
                } else if (tag == "webview" || tag == "web") {
                    JsonVal c = makeCmd("addWebView");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("url", JsonVal::makeStr(node.attr("url", "src")));
                    c.set("w", JsonVal::makeInt(parseDim(node.attr("w", "width"), -1)));
                    c.set("h", JsonVal::makeInt(parseDim(node.attr("h", "height"), 500)));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "webview"; applyCommon(wid, node, "webview");
                } else if (tag == "tableview" || tag == "table") {
                    JsonVal hdrs = JsonVal::makeArr();
                    for (const auto& h : splitItems(node.attr("headers", "columns"))) hdrs.push(JsonVal::makeStr(h));
                    JsonVal rows = JsonVal::makeArr();
                    for (const auto& rn : node.children) {
                        if (rn.tag == "tr" || rn.tag == "row" || rn.tag == "item") {
                            JsonVal row = JsonVal::makeArr();
                            for (const auto& cn : rn.children) {
                                if (cn.tag == "td" || cn.tag == "cell" || cn.tag == "col") {
                                    row.push(JsonVal::makeStr(cn.hasAttr("text") ? cn.attr("text") : cn.text));
                                }
                            }
                            if (row.size() == 0) {
                                std::string raw = rn.attr("values", "data", "text");
                                if (raw.empty()) raw = rn.text;
                                for (const auto& cell : splitItems(raw)) row.push(JsonVal::makeStr(cell));
                            }
                            if (row.size() > 0) rows.push(std::move(row));
                        }
                    }
                    if (rows.size() == 0) {
                        std::string rawRows = trimStr(node.attr("rows", "data"));
                        if (!rawRows.empty()) {
                            size_t rpos = 0;
                            while (rpos <= rawRows.size()) {
                                size_t rnext = rawRows.find(';', rpos);
                                std::string rline = trimStr(rnext == std::string::npos
                                        ? rawRows.substr(rpos)
                                        : rawRows.substr(rpos, rnext - rpos));
                                if (!rline.empty()) {
                                    JsonVal row = JsonVal::makeArr();
                                    for (const auto& cell : splitItems(rline)) {
                                        row.push(JsonVal::makeStr(cell));
                                    }
                                    if (row.size() > 0) rows.push(std::move(row));
                                }
                                if (rnext == std::string::npos) break;
                                rpos = rnext + 1;
                            }
                        }
                    }
                    JsonVal c = makeCmd("addTableView");
                    c.set("layout", JsonVal::makeStr(containerName)); c.set("name", JsonVal::makeStr(wid));
                    c.set("headers", std::move(hdrs)); c.set("data", std::move(rows));
                    c.set("w", JsonVal::makeInt(ww)); c.set("h", JsonVal::makeInt(wh));
                    attachPos(c, node);
                    pushCmd(std::move(c)); out.widgets[wid] = "tableview";

                    JsonVal attribs = JsonVal::makeObj();
                    if (node.hasAttr("showheader")) attribs.set("showheader", JsonVal::makeBool(parseBool(node.attr("showheader"), true)));
                    if (!node.attr("headerbgcolor", "headerbg").empty()) attribs.set("headerbgcolor", JsonVal::makeStr(node.attr("headerbgcolor", "headerbg")));
                    if (!node.attr("headertextcolor").empty()) attribs.set("headertextcolor", JsonVal::makeStr(node.attr("headertextcolor")));
                    if (!node.attr("headertextsize").empty()) attribs.set("headertextsize", JsonVal::makeNum(std::strtod(node.attr("headertextsize").c_str(), nullptr)));
                    if (!node.attr("rowbgcolor", "rowbg").empty()) attribs.set("rowbgcolor", JsonVal::makeStr(node.attr("rowbgcolor", "rowbg")));
                    if (!node.attr("rowselcolor").empty()) attribs.set("rowselcolor", JsonVal::makeStr(node.attr("rowselcolor")));
                    if (!node.attr("rowtextcolor").empty()) attribs.set("rowtextcolor", JsonVal::makeStr(node.attr("rowtextcolor")));
                    if (!node.attr("rowtextsize").empty()) attribs.set("rowtextsize", JsonVal::makeNum(std::strtod(node.attr("rowtextsize").c_str(), nullptr)));
                    if (!node.attr("rowheight").empty()) attribs.set("rowheight", JsonVal::makeInt(std::atoi(node.attr("rowheight").c_str())));
                    if (attribs.size() > 0) {
                        JsonVal ac = makeCmd("setTableViewAttrib");
                        ac.set("name", JsonVal::makeStr(wid));
                        ac.set("attribs", std::move(attribs));
                        pushCmd(std::move(ac));
                    }
                    applyCommon(wid, node, "tableview");
                }
            }
        }
    };

    renderChildren(renderChildren, layoutName, root.children, false, isAbsolute);
    return true;
}

bool compileUiXmlFile(const std::string& pathOrName,
                      const std::string& overrideLayoutName,
                      XmlLayoutBuildResult& out,
                      std::string& outErr) {
    std::string raw = trimStr(pathOrName);
    if (raw.empty()) {
        outErr = "UI 文件路径不能为空";
        return false;
    }
    auto endsWith = [](const std::string& s, const char* sfx) {
        size_t sl = std::strlen(sfx);
        return s.size() >= sl && s.compare(s.size() - sl, sl, sfx) == 0;
    };
    bool hasExt = endsWith(raw, ".ui") || endsWith(raw, ".xml");
    std::vector<std::string> cands = { raw };
    if (!hasExt) {
        cands.push_back(raw + ".ui");
        cands.push_back(raw + ".xml");
    }
    if (raw[0] != '/' && !(raw.size() >= 2 && raw[1] == ':') && raw.compare(0, 2, "./") != 0) {
        cands.push_back("./ui/" + raw);
        if (!hasExt) { cands.push_back("./ui/" + raw + ".ui"); cands.push_back("./ui/" + raw + ".xml"); }
        cands.push_back("./界面/" + raw);
        if (!hasExt) { cands.push_back("./界面/" + raw + ".ui"); cands.push_back("./界面/" + raw + ".xml"); }
    }

    for (const auto& p : cands) {
        bool ok = false;
        std::string content = readFileText(p, ok);
        if (ok) {
            size_t slash = p.find_last_of("/\\");
            std::string base = (slash == std::string::npos) ? p : p.substr(slash + 1);
            if (endsWith(base, ".ui")) base.erase(base.size() - 3);
            else if (endsWith(base, ".xml")) base.erase(base.size() - 4);
            return compileUiXmlString(content, overrideLayoutName, base, out, outErr);
        }
    }
    outErr = "未找到界面文件: " + raw + "（已查找当前路径、./ui/ 与 ./界面/ 目录）";
    return false;
}

} // namespace ap
