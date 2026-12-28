#include "autoplay.h"
#include "mini_json.h"
#include "xml_ui.h"

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <map>
#include <mutex>
#include <set>
#include <sstream>
#include <string>
#include <unordered_map>
#include <vector>

namespace ap {
namespace {

// ==================== 统一句柄池（线程安全、Immortal 单例） ====================

struct UiaccSelector {
    int displayId = 0;
    JsonVal cond = JsonVal::makeObj();
};

struct HudObj {
    std::string id;
    int displayId = 0;
    bool destroyed = false;
};

struct VdispObj {
    int displayId = 0;
    int width = 0;
    int height = 0;
    int dpi = 0;
    bool destroyed = false;
};

struct UiLayoutObj {
    std::string name;
    bool defaultShowBottom = true;
    bool defaultShowTitle = true;
    bool hasDefaultX = false;
    bool hasDefaultY = false;
    int defaultX = 0;
    int defaultY = 0;
    std::map<std::string, std::string> widgets;
};

struct HandlePool {
    std::mutex mu;
    std::atomic<int64_t> nextId{1};

    std::unordered_map<int64_t, ApImageHandle*> images;
    std::unordered_map<int64_t, ApPpocrHandle*> ppocrs;
    std::unordered_map<int64_t, ApYoloHandle*>  yolos;
    std::unordered_map<int64_t, UiaccSelector>  uiaccs;
    std::unordered_map<int64_t, JsonVal>        uiobjs;
    std::unordered_map<int64_t, HudObj>         huds;
    std::unordered_map<int64_t, VdispObj>       vdisps;
    std::unordered_map<int64_t, UiLayoutObj>    uilayouts;

    // UI 队列与展示状态统一收敛到 C++
    bool uiQueueActive = false;
    JsonVal uiQueueCmds = JsonVal::makeArr();
    std::set<std::string> shownLayouts;

    int64_t allocId() { return nextId.fetch_add(1, std::memory_order_relaxed); }

    void clearAll() {
        std::lock_guard<std::mutex> lk(mu);
        for (auto& kv : yolos) if (kv.second) ap_yolo_destroy(kv.second);
        yolos.clear();
        for (auto& kv : ppocrs) if (kv.second) ap_ppocr_destroy(kv.second);
        ppocrs.clear();
        for (auto& kv : images) if (kv.second) ap_img_release(kv.second);
        images.clear();
        uiaccs.clear();
        uiobjs.clear();
        huds.clear();
        vdisps.clear();
        uilayouts.clear();
        uiQueueActive = false;
        uiQueueCmds = JsonVal::makeArr();
        shownLayouts.clear();
    }
};

HandlePool& pool() {
    static auto* p = new HandlePool();
    return *p;
}

// ==================== 辅助工具 ====================

bool isValidUtf8NoNull(const uint8_t* data, size_t len) {
    size_t i = 0;
    while (i < len) {
        uint8_t c = data[i];
        if (c == 0) return false;
        if (c < 0x80) { ++i; continue; }
        if ((c & 0xE0) == 0xC0) {
            if (i + 1 >= len || (data[i + 1] & 0xC0) != 0x80 || c < 0xC2) return false;
            i += 2;
        } else if ((c & 0xF0) == 0xE0) {
            if (i + 2 >= len || (data[i + 1] & 0xC0) != 0x80 || (data[i + 2] & 0xC0) != 0x80) return false;
            i += 3;
        } else if ((c & 0xF8) == 0xF0) {
            if (i + 3 >= len || c > 0xF4 || (data[i + 1] & 0xC0) != 0x80 ||
                (data[i + 2] & 0xC0) != 0x80 || (data[i + 3] & 0xC0) != 0x80) return false;
            i += 4;
        } else {
            return false;
        }
    }
    return true;
}

JsonVal makeBytesVal(const uint8_t* data, size_t len) {
    if (!data || len == 0) return JsonVal::makeStr("");
    if (isValidUtf8NoNull(data, len)) {
        return JsonVal::makeStr(std::string(reinterpret_cast<const char*>(data), len));
    }
    size_t b64Len = 0;
    char* b64 = ap_utils_base64_encode(data, len, &b64Len);
    JsonVal o = JsonVal::makeObj();
    o.set("$b64", JsonVal::makeStr(b64 ? std::string(b64, b64Len) : ""));
    if (b64) ap_core_free(b64);
    return o;
}

bool extractBytesVal(const JsonVal& v, std::vector<uint8_t>& out) {
    out.clear();
    if (v.isNull()) return true;
    if (v.isStr()) {
        out.assign(reinterpret_cast<const uint8_t*>(v.sVal.data()),
                   reinterpret_cast<const uint8_t*>(v.sVal.data()) + v.sVal.size());
        return true;
    }
    if (v.isObj()) {
        if (const JsonVal* b64 = v.get("$b64")) {
            size_t len = 0;
            uint8_t* dec = ap_utils_base64_decode(b64->sVal.data(), b64->sVal.size(), &len);
            if (dec) {
                out.assign(dec, dec + len);
                ap_core_free(dec);
            }
            return true;
        }
        return false;
    }
    if (v.isArr()) {
        out.reserve(v.aVal.size());
        for (const auto& item : v.aVal) {
            out.push_back(static_cast<uint8_t>(item.asInt(0) & 0xFF));
        }
        return true;
    }
    return false;
}

JsonVal makeHandleVal(const char* kind, int64_t id) {
    JsonVal o = JsonVal::makeObj();
    o.set("$h", JsonVal::makeStr(kind));
    o.set("id", JsonVal::makeInt(id));
    return o;
}

bool extractHandleId(const JsonVal& v, const char* expectedKind, int64_t& outId) {
    if (!v.isObj()) return false;
    const JsonVal* k = v.get("$h");
    const JsonVal* id = v.get("id");
    if (!k || !id || !k->isStr()) return false;
    if (expectedKind && k->sVal != expectedKind) return false;
    outId = id->asInt(0);
    return outId > 0;
}

ApImageHandle* resolveImageHandle(const JsonVal& v) {
    int64_t id = 0;
    if (!extractHandleId(v, "image", id)) return nullptr;
    std::lock_guard<std::mutex> lk(pool().mu);
    auto it = pool().images.find(id);
    return (it != pool().images.end()) ? it->second : nullptr;
}

JsonVal registerImageHandle(ApImageHandle* h) {
    if (!h) return JsonVal::makeNull();
    auto& p = pool();
    int64_t id = p.allocId();
    std::lock_guard<std::mutex> lk(p.mu);
    p.images[id] = h;
    return makeHandleVal("image", id);
}

JsonVal registerUiObjHandle(JsonVal data) {
    if (!data.isObj() || !data.get("nodeId")) return JsonVal::makeNull();
    auto& p = pool();
    int64_t id = p.allocId();
    std::lock_guard<std::mutex> lk(p.mu);
    p.uiobjs[id] = std::move(data);
    return makeHandleVal("uiobj", id);
}

bool dexRpc(const std::string& cmd, std::string& outPayload, std::string& outErr) {
    char* raw = nullptr;
    size_t len = 0;
    if (ap_dex_rpc(cmd.c_str(), &raw, &len)) {
        if (raw) {
            outPayload.assign(raw, len);
            ap_core_free(raw);
        } else {
            outPayload.clear();
        }
        return true;
    }
    if (raw) ap_core_free(raw);
    outErr = ap_core_last_error();
    return false;
}

JsonVal okRet() {
    JsonVal o = JsonVal::makeObj();
    o.set("ok", JsonVal::makeBool(true));
    o.set("r", JsonVal::makeArr());
    return o;
}

JsonVal okRet(JsonVal v1) {
    JsonVal o = okRet();
    o.oVal.back().second.push(std::move(v1));
    return o;
}

JsonVal okRet(JsonVal v1, JsonVal v2) {
    JsonVal o = okRet();
    auto& arr = o.oVal.back().second;
    arr.push(std::move(v1));
    arr.push(std::move(v2));
    return o;
}

JsonVal okRet(std::vector<JsonVal> vals) {
    JsonVal o = okRet();
    auto& arr = o.oVal.back().second;
    for (auto& v : vals) arr.push(std::move(v));
    return o;
}

JsonVal errRet(const std::string& msg) {
    JsonVal o = JsonVal::makeObj();
    o.set("ok", JsonVal::makeBool(false));
    o.set("err", JsonVal::makeStr(msg));
    return o;
}

JsonVal dexBoolRes(const std::string& cmd) {
    std::string p, e;
    if (dexRpc(cmd, p, e)) {
        if (!p.empty()) return okRet(JsonVal::makeBool(true), JsonVal::makeStr(p));
        return okRet(JsonVal::makeBool(true));
    }
    return okRet(JsonVal::makeBool(false), JsonVal::makeStr(e));
}

JsonVal dexStrRes(const std::string& cmd) {
    std::string p, e;
    if (!dexRpc(cmd, p, e) || p.empty()) return okRet(JsonVal::makeStr(""));
    JsonVal d;
    if (jsonParse(p, d) && d.isStr()) return okRet(std::move(d));
    return okRet(JsonVal::makeStr(""));
}

JsonVal dexNumRes(const std::string& cmd) {
    std::string p, e;
    if (!dexRpc(cmd, p, e) || p.empty()) return okRet(JsonVal::makeNum(0));
    return okRet(JsonVal::makeNum(std::strtod(p.c_str(), nullptr)));
}

JsonVal dexBoolValRes(const std::string& cmd) {
    std::string p, e;
    bool ok = dexRpc(cmd, p, e) && p == "true";
    return okRet(JsonVal::makeBool(ok));
}

JsonVal cloneRectJson(const JsonVal* r) {
    JsonVal o = JsonVal::makeObj();
    auto gi = [&](const char* k) -> int64_t {
        const JsonVal* f = r ? r->get(k) : nullptr;
        return f ? f->asInt(0) : 0;
    };
    o.set("Left", JsonVal::makeInt(gi("Left")));
    o.set("Top", JsonVal::makeInt(gi("Top")));
    o.set("Right", JsonVal::makeInt(gi("Right")));
    o.set("Bottom", JsonVal::makeInt(gi("Bottom")));
    o.set("CenterX", JsonVal::makeInt(gi("CenterX")));
    o.set("CenterY", JsonVal::makeInt(gi("CenterY")));
    o.set("Width", JsonVal::makeInt(gi("Width")));
    o.set("Height", JsonVal::makeInt(gi("Height")));
    return o;
}

std::string readFileAsBase64(const std::string& path) {
    if (path.empty()) return "";
    std::ifstream ifs(path, std::ios::binary);
    if (!ifs.is_open()) return "";
    std::ostringstream oss;
    oss << ifs.rdbuf();
    std::string raw = oss.str();
    if (raw.empty() || raw.size() > 8u * 1024u * 1024u) return "";
    size_t len = 0;
    char* b64 = ap_utils_base64_encode(reinterpret_cast<const uint8_t*>(raw.data()), raw.size(), &len);
    if (!b64) return "";
    std::string res(b64, len);
    ap_core_free(b64);
    return res;
}

// ==================== 模块 1: motion ====================

JsonVal invokeMotion(const std::string& m, const JsonVal& a) {
    if (m == "$constants") {
        JsonVal c = JsonVal::makeObj();
        c.set("KEYCODE_HOME", JsonVal::makeInt(3));
        c.set("KEYCODE_BACK", JsonVal::makeInt(4));
        c.set("KEYCODE_CALL", JsonVal::makeInt(5));
        c.set("KEYCODE_ENDCALL", JsonVal::makeInt(6));
        c.set("KEYCODE_DPAD_UP", JsonVal::makeInt(19));
        c.set("KEYCODE_DPAD_DOWN", JsonVal::makeInt(20));
        c.set("KEYCODE_DPAD_LEFT", JsonVal::makeInt(21));
        c.set("KEYCODE_DPAD_RIGHT", JsonVal::makeInt(22));
        c.set("KEYCODE_DPAD_CENTER", JsonVal::makeInt(23));
        c.set("KEYCODE_VOLUME_UP", JsonVal::makeInt(24));
        c.set("KEYCODE_VOLUME_DOWN", JsonVal::makeInt(25));
        c.set("KEYCODE_POWER", JsonVal::makeInt(26));
        c.set("KEYCODE_CAMERA", JsonVal::makeInt(27));
        c.set("KEYCODE_TAB", JsonVal::makeInt(61));
        c.set("KEYCODE_SPACE", JsonVal::makeInt(62));
        c.set("KEYCODE_ENTER", JsonVal::makeInt(66));
        c.set("KEYCODE_DEL", JsonVal::makeInt(67));
        c.set("KEYCODE_MENU", JsonVal::makeInt(82));
        c.set("KEYCODE_SEARCH", JsonVal::makeInt(84));
        c.set("KEYCODE_ESCAPE", JsonVal::makeInt(111));
        c.set("KEYCODE_APP_SWITCH", JsonVal::makeInt(187));
        return okRet(std::move(c));
    }

    char buf[192];
    if (m == "TouchDown") {
        std::snprintf(buf, sizeof(buf), "TOUCH_DOWN %lld %lld %lld %lld",
                      (long long)a.at(0).asInt(), (long long)a.at(1).asInt(),
                      (long long)a.at(2).asInt(0), (long long)a.at(3).asInt(0));
        return dexBoolRes(buf);
    }
    if (m == "TouchMove") {
        std::snprintf(buf, sizeof(buf), "TOUCH_MOVE %lld %lld %lld %lld",
                      (long long)a.at(0).asInt(), (long long)a.at(1).asInt(),
                      (long long)a.at(2).asInt(0), (long long)a.at(3).asInt(0));
        return dexBoolRes(buf);
    }
    if (m == "TouchUp") {
        std::snprintf(buf, sizeof(buf), "TOUCH_UP %lld %lld %lld %lld",
                      (long long)a.at(0).asInt(), (long long)a.at(1).asInt(),
                      (long long)a.at(2).asInt(0), (long long)a.at(3).asInt(0));
        return dexBoolRes(buf);
    }
    if (m == "Click") {
        std::snprintf(buf, sizeof(buf), "CLICK %lld %lld %lld %lld",
                      (long long)a.at(0).asInt(), (long long)a.at(1).asInt(),
                      (long long)a.at(2).asInt(0), (long long)a.at(3).asInt(0));
        return dexBoolRes(buf);
    }
    if (m == "LongClick") {
        std::snprintf(buf, sizeof(buf), "LONG_CLICK %lld %lld %lld %lld %lld",
                      (long long)a.at(0).asInt(), (long long)a.at(1).asInt(),
                      (long long)a.at(2).asInt(600), (long long)a.at(3).asInt(0), (long long)a.at(4).asInt(0));
        return dexBoolRes(buf);
    }
    if (m == "Swipe" || m == "Swipe2") {
        std::snprintf(buf, sizeof(buf), "%s %lld %lld %lld %lld %lld %lld %lld",
                      m == "Swipe" ? "SWIPE" : "SWIPE2",
                      (long long)a.at(0).asInt(), (long long)a.at(1).asInt(),
                      (long long)a.at(2).asInt(), (long long)a.at(3).asInt(),
                      (long long)a.at(4).asInt(m == "Swipe" ? 300 : 360),
                      (long long)a.at(5).asInt(0), (long long)a.at(6).asInt(0));
        return dexBoolRes(buf);
    }

    // 硬件触控 _uinput / _uhid（同时兼容大小驼峰）
    int backend = 0;
    std::string base = m;
    if (m.size() > 7 && m.compare(m.size() - 7, 7, "_uinput") == 0) { backend = 1; base = m.substr(0, m.size() - 7); }
    else if (m.size() > 5 && m.compare(m.size() - 5, 5, "_uhid") == 0) { backend = 2; base = m.substr(0, m.size() - 5); }
    if (backend > 0) {
        int rc = 0;
        if (base == "TouchDown" || base == "touchDown") rc = ap_touch_down_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(0));
        else if (base == "TouchMove" || base == "touchMove") rc = ap_touch_move_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(0));
        else if (base == "TouchUp" || base == "touchUp") rc = ap_touch_up_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(0));
        else if (base == "Click" || base == "click") rc = ap_touch_click_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(0));
        else if (base == "LongClick" || base == "longClick") rc = ap_touch_long_click_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(600), (int)a.at(3).asInt(0));
        else if (base == "Swipe" || base == "swipe") rc = ap_touch_swipe_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(), (int)a.at(3).asInt(), (int)a.at(4).asInt(300), (int)a.at(5).asInt(0));
        else if (base == "Swipe2" || base == "swipe2") rc = ap_touch_swipe_bezier_ex(backend, (int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(), (int)a.at(3).asInt(), (int)a.at(4).asInt(360), (int)a.at(5).asInt(0));
        else if (base == "Release" || base == "release") rc = ap_touch_release_all_ex(backend);
        else return errRet("未知触控方法: motion." + m);
        return rc ? okRet(JsonVal::makeBool(true)) : okRet(JsonVal::makeBool(false), JsonVal::makeStr(ap_core_last_error()));
    }

    if (m == "SetTouchSoPath") { ap_touch_set_so_path(a.at(0).asStr().c_str()); return okRet(JsonVal::makeBool(true)); }
    if (m == "SetTouchDisplay") { ap_touch_set_display((int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(0)); return okRet(JsonVal::makeBool(true)); }
    if (m == "Home")           return dexBoolRes("HOME " + std::to_string(a.at(0).asInt(0)));
    if (m == "Back")           return dexBoolRes("BACK " + std::to_string(a.at(0).asInt(0)));
    if (m == "Recents")        return dexBoolRes("RECENTS " + std::to_string(a.at(0).asInt(0)));
    if (m == "PowerDialog")    return dexBoolRes("POWER_DIALOG " + std::to_string(a.at(0).asInt(0)));
    if (m == "Notifications")  return dexBoolRes("NOTIFICATIONS " + std::to_string(a.at(0).asInt(0)));
    if (m == "QuickSettings")  return dexBoolRes("QUICK_SETTINGS " + std::to_string(a.at(0).asInt(0)));
    if (m == "CollapsePanels") return dexBoolRes("COLLAPSE_PANELS " + std::to_string(a.at(0).asInt(0)));
    if (m == "VolumeUp")       return dexBoolRes("VOLUME_UP " + std::to_string(a.at(0).asInt(0)));
    if (m == "VolumeDown")     return dexBoolRes("VOLUME_DOWN " + std::to_string(a.at(0).asInt(0)));
    if (m == "Camera")         return dexBoolRes("CAMERA " + std::to_string(a.at(0).asInt(0)));
    if (m == "KeyAction")      return dexBoolRes("KEY_ACTION " + std::to_string(a.at(0).asInt()) + " " + std::to_string(a.at(1).asInt(0)));
    if (m == "KeyActionDown")  return dexBoolRes("KEY_DOWN " + std::to_string(a.at(0).asInt()) + " " + std::to_string(a.at(1).asInt(0)));
    if (m == "KeyActionUp")    return dexBoolRes("KEY_UP " + std::to_string(a.at(0).asInt()) + " " + std::to_string(a.at(1).asInt(0)));
    if (m == "Reset") {
        ap_touch_release_all_ex(0);
        return dexBoolRes(!a.at(0).isNull() ? ("RESET " + std::to_string(a.at(0).asInt())) : "RESET");
    }
    if (m == "DexPid") return okRet(JsonVal::makeInt(ap_core_dex_pid()));
    return errRet("未知方法: motion." + m);
}

// ==================== 模块 2: device ====================

JsonVal invokeDevice(const std::string& m, const JsonVal& a) {
    if (m == "$constants") {
        std::string p, e;
        if (dexRpc("DEV_INFO", p, e) && !p.empty()) {
            JsonVal info;
            if (jsonParse(p, info) && info.isObj()) return okRet(std::move(info));
        }
        return okRet(JsonVal::makeObj());
    }
    if (m == "GetDisplayInfo") {
        std::string p, e;
        if (!dexRpc("DEV_DISPLAY_INFO " + std::to_string(a.at(0).asInt(0)), p, e) || p.empty()) {
            return okRet({JsonVal::makeInt(0), JsonVal::makeInt(0), JsonVal::makeInt(0), JsonVal::makeInt(0)});
        }
        JsonVal d;
        if (!jsonParse(p, d) || !d.isObj()) {
            return okRet({JsonVal::makeInt(0), JsonVal::makeInt(0), JsonVal::makeInt(0), JsonVal::makeInt(0)});
        }
        auto gi = [&](const char* k) { const JsonVal* f = d.get(k); return f ? f->asInt(0) : 0; };
        return okRet({JsonVal::makeInt(gi("width")), JsonVal::makeInt(gi("height")), JsonVal::makeInt(gi("dpi")), JsonVal::makeInt(gi("rotation"))});
    }
    if (m == "GetImei")      return dexStrRes("DEV_IMEI");
    if (m == "GetAndroidId") return dexStrRes("DEV_ANDROID_ID");
    if (m == "GetWifiMac")   return dexStrRes("DEV_WIFI_MAC");
    if (m == "GetWlanMac")   return dexStrRes("DEV_WLAN_MAC");
    if (m == "GetIp")        return dexStrRes("DEV_IP");
    if (m == "GetNotification") {
        std::string p, e;
        JsonVal arr;
        if (dexRpc("DEV_NOTIFICATIONS", p, e) && jsonParse(p, arr) && arr.isArr()) return okRet(std::move(arr));
        return okRet(JsonVal::makeArr());
    }
    if (m == "GetBrightness")            return dexNumRes("DEV_BRIGHTNESS");
    if (m == "GetBrightnessMode")        return dexNumRes("DEV_BRIGHTNESS_MODE");
    if (m == "GetMusicVolume")           return dexNumRes("DEV_MUSIC_VOL");
    if (m == "GetNotificationVolume")    return dexNumRes("DEV_NOTIF_VOL");
    if (m == "GetAlarmVolume")           return dexNumRes("DEV_ALARM_VOL");
    if (m == "GetMusicMaxVolume")        return dexNumRes("DEV_MUSIC_MAX_VOL");
    if (m == "GetNotificationMaxVolume") return dexNumRes("DEV_NOTIF_MAX_VOL");
    if (m == "GetAlarmMaxVolume")        return dexNumRes("DEV_ALARM_MAX_VOL");
    if (m == "SetMusicVolume")           return dexBoolRes("DEV_SET_MUSIC_VOL " + std::to_string(a.at(0).asInt(0)));
    if (m == "SetNotificationVolume")    return dexBoolRes("DEV_SET_NOTIF_VOL " + std::to_string(a.at(0).asInt(0)));
    if (m == "SetAlarmVolume")           return dexBoolRes("DEV_SET_ALARM_VOL " + std::to_string(a.at(0).asInt(0)));
    if (m == "GetBattery")               return dexNumRes("DEV_BATTERY");
    if (m == "GetBatteryStatus")         return dexNumRes("DEV_BATTERY_STATUS");
    if (m == "SetBatteryStatus")         return dexBoolRes("DEV_SET_BATTERY_STATUS " + std::to_string(a.at(0).asInt(1)));
    if (m == "SetBatteryLevel")          return dexBoolRes("DEV_SET_BATTERY_LEVEL " + std::to_string(a.at(0).asInt(100)));
    if (m == "ResetBattery")             return dexBoolRes("DEV_RESET_BATTERY");
    if (m == "GetTotalMem")              return dexNumRes("DEV_TOTAL_MEM");
    if (m == "GetAvailMem")              return dexNumRes("DEV_AVAIL_MEM");
    if (m == "IsScreenOn")               return dexBoolValRes("DEV_IS_SCREEN_ON");
    if (m == "IsScreenUnlock")           return dexBoolValRes("DEV_IS_SCREEN_UNLOCK");
    if (m == "SetDisplayPower")          return dexBoolRes(std::string("DEV_SET_DISPLAY_POWER ") + (a.at(0).asBool() ? "1" : "0"));
    if (m == "WakeUp")                   return dexBoolRes("DEV_WAKE_UP");
    if (m == "Reboot")                   return dexBoolRes("DEV_REBOOT");
    if (m == "KeepScreenOn")             return dexBoolRes("DEV_KEEP_SCREEN_ON");
    if (m == "Vibrate")                  return dexBoolRes("DEV_VIBRATE " + std::to_string(a.at(0).asInt(0)));
    if (m == "CancelVibration")          return dexBoolRes("DEV_CANCEL_VIBRATE");
    return errRet("未知方法: device." + m);
}

// ==================== 模块 3: app ====================

JsonVal invokeApp(const std::string& m, const JsonVal& a) {
    auto pkgObj = [&](const char* key = "pkg") {
        JsonVal o = JsonVal::makeObj();
        o.set(key, JsonVal::makeStr(a.at(0).asStr()));
        return jsonDump(o);
    };
    if (m == "IntentOptions")      return okRet(a.at(0).isObj() ? a.at(0) : JsonVal::makeObj());
    if (m == "CurrentPackage")     return dexStrRes("APP_CURRENT_PACKAGE");
    if (m == "CurrentActivity")    return dexStrRes("APP_CURRENT_ACTIVITY");
    if (m == "SelfPackage")        return dexStrRes("APP_SELF_PACKAGE");
    if (m == "GetName")            return dexStrRes("APP_GET_NAME " + pkgObj());
    if (m == "GetVersion")         return dexStrRes("APP_GET_VERSION " + pkgObj());
    if (m == "OpenSetting")        return dexBoolRes("APP_OPEN_SETTING " + pkgObj());
    if (m == "ViewFile")           return dexBoolRes("APP_VIEW_FILE " + pkgObj("path"));
    if (m == "EditFile")           return dexBoolRes("APP_EDIT_FILE " + pkgObj("path"));
    if (m == "Uninstall")          return dexBoolRes("APP_UNINSTALL " + pkgObj());
    if (m == "Install")            return dexBoolRes("APP_INSTALL " + pkgObj("path"));
    if (m == "Clear")              return dexBoolRes("APP_CLEAR " + pkgObj());
    if (m == "ForceStop")          return dexBoolRes("APP_FORCE_STOP " + pkgObj());
    if (m == "Disable")            return dexBoolRes("APP_DISABLE " + pkgObj());
    if (m == "Enable")             return dexBoolRes("APP_ENABLE " + pkgObj());
    if (m == "EnableAccessibility")  return dexBoolRes("APP_ENABLE_ACC " + pkgObj());
    if (m == "DisableAccessibility") return dexBoolRes("APP_DISABLE_ACC " + pkgObj());
    if (m == "IgnoreBattOpt")      return dexBoolRes("APP_IGNORE_BATT " + pkgObj());
    if (m == "GetBrowserPackage")  return dexStrRes("APP_GET_BROWSER");
    if (m == "OpenUrl")            return dexBoolRes("APP_OPEN_URL " + pkgObj("url"));
    if (m == "IsInstalled")        return dexBoolValRes("APP_IS_INSTALLED " + pkgObj());
    if (m == "GetList") {
        JsonVal o = JsonVal::makeObj();
        o.set("includeSystem", JsonVal::makeBool(a.at(0).isNull() ? true : a.at(0).asBool()));
        std::string p, e;
        JsonVal arr;
        if (dexRpc("APP_GET_LIST " + jsonDump(o), p, e) && jsonParse(p, arr) && arr.isArr()) return okRet(std::move(arr));
        return okRet(JsonVal::makeArr());
    }
    if (m == "GetIcon") {
        std::string p, e;
        if (!dexRpc("APP_GET_ICON " + pkgObj(), p, e) || p.empty()) return okRet(JsonVal::makeStr(""));
        JsonVal o = JsonVal::makeObj();
        o.set("$b64", JsonVal::makeStr(std::move(p)));
        return okRet(std::move(o));
    }
    if (m == "StartActivity" || m == "SendBroadcast" || m == "StartService") {
        std::string cmd = (m == "StartActivity") ? "APP_START_ACTIVITY " :
                          (m == "SendBroadcast") ? "APP_SEND_BROADCAST " : "APP_START_SERVICE ";
        return dexBoolRes(cmd + jsonDump(a.at(0).isObj() ? a.at(0) : JsonVal::makeObj()));
    }
    return errRet("未知方法: app." + m);
}

// ==================== 模块 4: files ====================

JsonVal invokeFiles(const std::string& m, const JsonVal& a) {
    auto ownedStr = [](char* p) {
        if (!p) return okRet(JsonVal::makeStr(""));
        std::string s(p);
        ap_files_free_buf(p);
        return okRet(JsonVal::makeStr(std::move(s)));
    };
    std::string p0 = a.at(0).asStr();
    if (m == "IsFile")       return okRet(JsonVal::makeBool(ap_files_is_file(p0.c_str()) != 0));
    if (m == "IsDir")        return okRet(JsonVal::makeBool(ap_files_is_dir(p0.c_str()) != 0));
    if (m == "IsEmptyDir")   return okRet(JsonVal::makeBool(ap_files_is_empty_dir(p0.c_str()) != 0));
    if (m == "Create")       return okRet(JsonVal::makeBool(ap_files_create(p0.c_str()) != 0));
    if (m == "Exists")       return okRet(JsonVal::makeBool(ap_files_exists(p0.c_str()) != 0));
    if (m == "EnsureDir")    return okRet(JsonVal::makeBool(ap_files_ensure_dir(p0.c_str()) != 0));
    if (m == "Copy")         return okRet(JsonVal::makeBool(ap_files_copy(p0.c_str(), a.at(1).asStr().c_str()) != 0));
    if (m == "Move")         return okRet(JsonVal::makeBool(ap_files_move(p0.c_str(), a.at(1).asStr().c_str()) != 0));
    if (m == "Rename")       return okRet(JsonVal::makeBool(ap_files_rename(p0.c_str(), a.at(1).asStr().c_str()) != 0));
    if (m == "Remove")       return okRet(JsonVal::makeBool(ap_files_remove(p0.c_str()) != 0));
    if (m == "GetName")                 return ownedStr(ap_files_get_name(p0.c_str()));
    if (m == "GetNameWithoutExtension") return ownedStr(ap_files_get_name_without_ext(p0.c_str()));
    if (m == "GetExtension")            return ownedStr(ap_files_get_extension(p0.c_str()));
    if (m == "GetMd5")                  return ownedStr(ap_files_get_md5(p0.c_str()));
    if (m == "Path")                    return ownedStr(ap_files_abs_path(p0.c_str()));
    if (m == "SetFilesSoPath") { ap_files_set_so_path(p0.c_str()); return okRet(JsonVal::makeBool(true)); }
    if (m == "Read" || m == "ReadBytes") {
        size_t len = 0;
        uint8_t* buf = ap_files_read_bytes(p0.c_str(), &len);
        if (!buf) return okRet(JsonVal::makeStr(""));
        JsonVal v = makeBytesVal(buf, len);
        ap_files_free_buf(buf);
        return okRet(std::move(v));
    }
    if (m == "Write" || m == "WriteBytes" || m == "Append" || m == "AppendBytes") {
        std::vector<uint8_t> bytes;
        if (!extractBytesVal(a.at(1), bytes)) return errRet("files 写入数据须为字符串或字节数组");
        int ok = (m[0] == 'W')
            ? ap_files_write_bytes(p0.c_str(), bytes.data(), bytes.size())
            : ap_files_append_bytes(p0.c_str(), bytes.data(), bytes.size());
        return okRet(JsonVal::makeBool(ok != 0));
    }
    if (m == "ListDir") {
        size_t cnt = 0;
        char* buf = ap_files_list_dir(p0.c_str(), &cnt);
        JsonVal arr = JsonVal::makeArr();
        if (buf) {
            const char* cur = buf;
            for (size_t i = 0; i < cnt; ++i) {
                size_t l = std::strlen(cur);
                arr.push(JsonVal::makeStr(std::string(cur, l)));
                cur += l + 1;
            }
            ap_files_free_buf(buf);
        }
        return okRet(std::move(arr));
    }
    return errRet("未知方法: files." + m);
}

// ==================== 模块 5: https ====================

JsonVal invokeHttps(const std::string& m, const JsonVal& a) {
    auto unpack = [](int code, uint8_t* body, size_t len) {
        JsonVal b = body ? makeBytesVal(body, len) : JsonVal::makeStr(code == 0 ? ap_core_last_error() : "");
        if (body) ap_https_free_buf(body);
        return okRet(JsonVal::makeInt(code), std::move(b));
    };
    if (m == "Get") {
        uint8_t* body = nullptr; size_t len = 0;
        int code = ap_https_get(a.at(0).asStr().c_str(), (int)a.at(1).asInt(0), &body, &len);
        return unpack(code, body, len);
    }
    if (m == "Post") {
        std::vector<uint8_t> reqBody;
        if (!extractBytesVal(a.at(1), reqBody)) return errRet("https.Post data 参数无效");
        std::vector<std::string> ks, vs;
        if (a.at(2).isObj()) {
            for (const auto& kv : a.at(2).oVal) {
                ks.push_back(kv.first);
                vs.push_back(kv.second.asStr());
            }
        }
        std::vector<const char*> cks, cvs;
        for (size_t i = 0; i < ks.size(); ++i) { cks.push_back(ks[i].c_str()); cvs.push_back(vs[i].c_str()); }
        uint8_t* body = nullptr; size_t len = 0;
        int code = ap_https_post(a.at(0).asStr().c_str(),
                                 reqBody.empty() ? nullptr : reqBody.data(), reqBody.size(),
                                 cks.empty() ? nullptr : cks.data(), cvs.empty() ? nullptr : cvs.data(), cks.size(),
                                 (int)a.at(3).asInt(0), &body, &len);
        return unpack(code, body, len);
    }
    if (m == "PostMultipart") {
        std::vector<uint8_t> fileData;
        if (!extractBytesVal(a.at(2), fileData)) return errRet("https.PostMultipart fileData 无效");
        uint8_t* body = nullptr; size_t len = 0;
        int code = ap_https_post_multipart(a.at(0).asStr().c_str(), a.at(1).asStr("file.bin").c_str(),
                                           fileData.empty() ? nullptr : fileData.data(), fileData.size(),
                                           (int)a.at(3).asInt(0), &body, &len);
        return unpack(code, body, len);
    }
    return errRet("未知方法: https." + m);
}

// ==================== 模块 6: system & utils & media ====================

JsonVal invokeSystem(const std::string& m, const JsonVal& a) {
    if (m == "GetPid")         return okRet(JsonVal::makeInt(ap_sys_get_pid(a.at(0).asStr().c_str())));
    if (m == "GetMemoryUsage") return okRet(JsonVal::makeNum(ap_sys_get_mem_kb((int)a.at(0).asInt(0))));
    if (m == "GetCpuUsage")    return okRet(JsonVal::makeNum(ap_sys_get_cpu_pct((int)a.at(0).asInt(0))));
    if (m == "RestartSelf")    return ap_sys_restart_self() ? okRet(JsonVal::makeBool(true)) : okRet(JsonVal::makeBool(false), JsonVal::makeStr(ap_core_last_error()));
    if (m == "SetBootStart") {
        char* err = nullptr;
        int ok = ap_sys_set_boot_start(a.at(0).asBool() ? 1 : 0, &err);
        std::string msg = err ? std::string(err) : "";
        if (err) ap_core_free(err);
        return ok ? okRet(JsonVal::makeBool(true)) : okRet(JsonVal::makeBool(false), JsonVal::makeStr(msg));
    }
    return errRet("未知方法: system." + m);
}

JsonVal invokeUtils(const std::string& m, const JsonVal& a) {
    if (m == "Shell") {
        size_t len = 0;
        char* buf = ap_utils_shell(a.at(0).asStr().c_str(), &len);
        if (!buf) return okRet(JsonVal::makeStr(""));
        JsonVal v = makeBytesVal(reinterpret_cast<const uint8_t*>(buf), len);
        ap_sys_free_buf(buf);
        return okRet(std::move(v));
    }
    if (m == "Random") return okRet(JsonVal::makeInt(ap_utils_random(a.at(0).asInt(0), a.at(1).asInt(0))));
    if (m == "LogI" || m == "LogE") {
        int lvl = (m == "LogE") ? 1 : 0;
        if (a.size() <= 1) {
            ap_utils_log(lvl, "AutoPlay", a.size() == 1 ? a.at(0).asStr().c_str() : "");
        } else {
            std::string tag = a.at(0).asStr("AutoPlay");
            std::string msg;
            for (size_t i = 1; i < a.size(); ++i) {
                if (i > 1) msg.push_back(' ');
                msg += a.at(i).asStr();
            }
            ap_utils_log(lvl, tag.c_str(), msg.c_str());
        }
        return okRet();
    }
    if (m == "Toast") {
        int px = a.at(1).isNull() ? -1 : (int)a.at(1).asInt(-1);
        int py = a.at(2).isNull() ? -1 : (int)a.at(2).asInt(-1);
        int dur = a.at(3).isNull() ? 2000 : (int)a.at(3).asInt(2000);
        if (dur <= 0) dur = 2000;
        JsonVal o = JsonVal::makeObj();
        o.set("text", JsonVal::makeStr(a.at(0).asStr()));
        o.set("x", JsonVal::makeInt(px));
        o.set("y", JsonVal::makeInt(py));
        o.set("duration", JsonVal::makeInt(dur));
        o.set("displayId", JsonVal::makeInt(0));
        return dexBoolRes("NUI_TOAST " + jsonDump(o));
    }
    if (m == "HideToast") return dexBoolRes("NUI_TOAST_HIDE");
    if (m == "Sleep") { ap_core_sleep(a.at(0).asInt(0)); return okRet(); }
    return errRet("未知方法: utils." + m);
}

JsonVal invokeMedia(const std::string& m, const JsonVal& a) {
    if (m == "ScanFile") {
        JsonVal o = JsonVal::makeObj(); o.set("path", JsonVal::makeStr(a.at(0).asStr()));
        return dexBoolRes("MEDIA_SCAN_FILE " + jsonDump(o));
    }
    if (m == "PlayMP3") {
        JsonVal o = JsonVal::makeObj(); o.set("path", JsonVal::makeStr(a.at(0).asStr()));
        return dexBoolRes("MEDIA_PLAY_MP3 " + jsonDump(o));
    }
    if (m == "StopAudio") return dexBoolRes("MEDIA_STOP_AUDIO");
    if (m == "SendSMS") {
        JsonVal o = JsonVal::makeObj();
        o.set("number", JsonVal::makeStr(a.at(0).asStr()));
        o.set("message", JsonVal::makeStr(a.at(1).asStr()));
        return dexBoolRes("MEDIA_SEND_SMS " + jsonDump(o));
    }
    return errRet("未知方法: media." + m);
}

// ==================== 模块 7: images + Image 对象 ====================

JsonVal pointsToJson(ApPoint* pts, size_t cnt) {
    JsonVal arr = JsonVal::makeArr();
    if (pts) {
        for (size_t i = 0; i < cnt; ++i) {
            JsonVal pt = JsonVal::makeObj();
            pt.set("x", JsonVal::makeInt(pts[i].x));
            pt.set("y", JsonVal::makeInt(pts[i].y));
            arr.push(std::move(pt));
        }
        ap_img_free_buf(pts);
    }
    return arr;
}

JsonVal invokeImages(const std::string& m, const JsonVal& a) {
    if (m == "StartStream") {
        int ok = ap_img_start_stream((int)a.at(0).asInt(0), (int)a.at(1).asInt(30), (int)a.at(2).asInt(4000000));
        return ok ? okRet(JsonVal::makeBool(true)) : okRet(JsonVal::makeBool(false), JsonVal::makeStr(ap_core_last_error()));
    }
    if (m == "StopStream") {
        int ok = ap_img_stop_stream((int)a.at(0).asInt(-1));
        return ok ? okRet(JsonVal::makeBool(true)) : okRet(JsonVal::makeBool(false), JsonVal::makeStr(ap_core_last_error()));
    }
    if (m == "StartCastServer") {
        JsonVal o = JsonVal::makeObj(); o.set("port", JsonVal::makeInt(a.at(0).asInt(8080))); o.set("displayId", JsonVal::makeInt(a.at(1).asInt(0)));
        std::string p, e;
        if (!dexRpc("IMG_CAST_START " + jsonDump(o), p, e)) return okRet(JsonVal::makeNull(), JsonVal::makeStr(e));
        JsonVal d; return okRet(jsonParse(p, d) ? std::move(d) : JsonVal::makeBool(true));
    }
    if (m == "StopCastServer") {
        JsonVal o = JsonVal::makeObj(); o.set("port", JsonVal::makeInt(a.at(0).asInt(0)));
        return dexBoolRes("IMG_CAST_STOP " + jsonDump(o));
    }
    if (m == "PushStream") {
        JsonVal o = JsonVal::makeObj();
        o.set("host", JsonVal::makeStr(a.at(0).asStr("127.0.0.1")));
        o.set("port", JsonVal::makeInt(a.at(1).asInt(9000)));
        o.set("displayId", JsonVal::makeInt(a.at(2).asInt(0)));
        std::string p, e;
        if (!dexRpc("IMG_PUSH_START " + jsonDump(o), p, e)) return okRet(JsonVal::makeNull(), JsonVal::makeStr(e));
        JsonVal d; return okRet(jsonParse(p, d) ? std::move(d) : JsonVal::makeBool(true));
    }
    if (m == "StopPushStream") {
        JsonVal o = JsonVal::makeObj(); o.set("displayId", JsonVal::makeInt(a.at(0).asInt(-1)));
        return dexBoolRes("IMG_PUSH_STOP " + jsonDump(o));
    }
    if (m == "GetStreamInfo") {
        int did = (int)a.at(0).asInt(0);
        JsonVal req = JsonVal::makeObj(); req.set("displayId", JsonVal::makeInt(did));
        JsonVal res = JsonVal::makeObj();
        std::string p, e;
        if (dexRpc("IMG_STREAM_INFO " + jsonDump(req), p, e) && !p.empty()) {
            JsonVal parsed;
            if (jsonParse(p, parsed) && parsed.isObj()) res = std::move(parsed);
        }
        ApDecoderStats st{};
        if (ap_img_get_decoder_stats(did, &st)) {
            res.set("decoderActive", JsonVal::makeBool(st.active != 0));
            res.set("framesDecoded", JsonVal::makeNum(static_cast<double>(st.frames_decoded)));
            res.set("lastFrameMs", JsonVal::makeNum(static_cast<double>(st.last_frame_ms)));
            res.set("decodedWidth", JsonVal::makeInt(st.width));
            res.set("decodedHeight", JsonVal::makeInt(st.height));
        }
        return okRet(std::move(res));
    }
    if (m == "SetCallbackEnabled") {
        ap_img_set_callback_enabled(a.at(0).asBool() ? 1 : 0);
        return okRet(JsonVal::makeBool(true));
    }
    if (m == "PollCallbackFrame") {
        int did = 0;
        ApImageHandle* h = ap_img_poll_callback_frame(&did);
        if (!h) return okRet(JsonVal::makeNull(), JsonVal::makeInt(0));
        return okRet(registerImageHandle(h), JsonVal::makeInt(did));
    }
    if (m == "CaptureScreen") {
        return okRet(registerImageHandle(ap_img_capture_screen((int)a.at(0).asInt(0), (int)a.at(1).asInt(0),
                                                               (int)a.at(2).asInt(0), (int)a.at(3).asInt(0), (int)a.at(4).asInt(0))));
    }
    if (m == "Pixel") {
        char hex[16] = {0};
        return okRet(JsonVal::makeStr(ap_img_pixel((int)a.at(0).asInt(), (int)a.at(1).asInt(), (int)a.at(2).asInt(0), hex) ? hex : ""));
    }
    if (m == "CmpColor") {
        return okRet(JsonVal::makeBool(ap_img_cmp_color((int)a.at(0).asInt(), (int)a.at(1).asInt(),
                                                        a.at(2).asStr().c_str(), (float)a.at(3).asNum(0.9), (int)a.at(4).asInt(0)) != 0));
    }
    if (m == "FindColor") {
        int ox = -1, oy = -1;
        if (!ap_img_find_color((int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                               a.at(4).asStr().c_str(), (float)a.at(5).asNum(0.9), (int)a.at(6).asInt(0), (int)a.at(7).asInt(0), &ox, &oy)) {
            ox = -1; oy = -1;
        }
        return okRet(JsonVal::makeInt(ox), JsonVal::makeInt(oy));
    }
    if (m == "GetColorCountInRegion") {
        return okRet(JsonVal::makeInt(ap_img_get_color_count((int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                                             a.at(4).asStr().c_str(), (float)a.at(5).asNum(0.9), (int)a.at(6).asInt(0))));
    }
    if (m == "DetectsMultiColors") {
        return okRet(JsonVal::makeBool(ap_img_detects_multi_colors(a.at(0).asStr().c_str(), (float)a.at(1).asNum(0.9), (int)a.at(2).asInt(0)) != 0));
    }
    if (m == "FindMultiColors") {
        int ox = -1, oy = -1;
        if (!ap_img_find_multi_colors((int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                      a.at(4).asStr().c_str(), (float)a.at(5).asNum(0.9), (int)a.at(6).asInt(0), (int)a.at(7).asInt(0), &ox, &oy)) {
            ox = -1; oy = -1;
        }
        return okRet(JsonVal::makeInt(ox), JsonVal::makeInt(oy));
    }
    if (m == "FindMultiColorsAll") {
        size_t cnt = 0;
        ApPoint* pts = ap_img_find_multi_colors_all((int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                                    a.at(4).asStr().c_str(), (float)a.at(5).asNum(0.9), (int)a.at(6).asInt(0), (int)a.at(7).asInt(0), &cnt);
        return okRet(pointsToJson(pts, cnt));
    }
    if (m == "ReadFromPath")   return okRet(registerImageHandle(ap_img_read_from_path(a.at(0).asStr().c_str())));
    if (m == "ReadFromBase64") { std::string s = a.at(0).asStr(); return okRet(registerImageHandle(ap_img_read_from_base64(s.data(), s.size()))); }
    if (m == "ReadFromBytes") {
        std::vector<uint8_t> bytes;
        if (!extractBytesVal(a.at(0), bytes)) return errRet("ReadFromBytes 参数无效");
        return okRet(registerImageHandle(ap_img_read_from_bytes(bytes.data(), bytes.size())));
    }
    if (m == "Save") {
        ApImageHandle* h = resolveImageHandle(a.at(0));
        return okRet(JsonVal::makeBool(h && ap_img_save(h, a.at(1).asStr().c_str(), (int)a.at(2).asInt(90)) != 0));
    }
    if (m == "EncodeToBase64") {
        ApImageHandle* h = resolveImageHandle(a.at(0));
        if (!h) return okRet(JsonVal::makeStr(""));
        size_t len = 0;
        char* s = ap_img_encode_to_base64(h, a.at(1).asStr("png").c_str(), (int)a.at(2).asInt(90), &len);
        if (!s) return okRet(JsonVal::makeStr(""));
        std::string out(s, len);
        ap_img_free_buf(s);
        return okRet(JsonVal::makeStr(std::move(out)));
    }
    if (m == "EncodeToBytes") {
        ApImageHandle* h = resolveImageHandle(a.at(0));
        if (!h) return okRet(JsonVal::makeStr(""));
        size_t len = 0;
        uint8_t* b = ap_img_encode_to_bytes(h, a.at(1).asStr("png").c_str(), (int)a.at(2).asInt(90), &len);
        if (!b) return okRet(JsonVal::makeStr(""));
        JsonVal v = makeBytesVal(b, len);
        ap_img_free_buf(b);
        return okRet(std::move(v));
    }
    if (m == "ToNrgba")   { ApImageHandle* h = resolveImageHandle(a.at(0)); return okRet(h ? registerImageHandle(ap_img_to_nrgba(h)) : JsonVal::makeNull()); }
    if (m == "Clip")      { ApImageHandle* h = resolveImageHandle(a.at(0)); return okRet(h ? registerImageHandle(ap_img_clip(h, (int)a.at(1).asInt(), (int)a.at(2).asInt(), (int)a.at(3).asInt(), (int)a.at(4).asInt())) : JsonVal::makeNull()); }
    if (m == "Resize")    { ApImageHandle* h = resolveImageHandle(a.at(0)); return okRet(h ? registerImageHandle(ap_img_resize(h, (int)a.at(1).asInt(), (int)a.at(2).asInt())) : JsonVal::makeNull()); }
    if (m == "Rotate")    { ApImageHandle* h = resolveImageHandle(a.at(0)); return okRet(h ? registerImageHandle(ap_img_rotate(h, (int)a.at(1).asInt())) : JsonVal::makeNull()); }
    if (m == "Grayscale") { ApImageHandle* h = resolveImageHandle(a.at(0)); return okRet(h ? registerImageHandle(ap_img_grayscale(h)) : JsonVal::makeNull()); }
    if (m == "ApplyThreshold") {
        ApImageHandle* h = resolveImageHandle(a.at(0));
        return okRet(h ? registerImageHandle(ap_img_apply_threshold(h, (int)a.at(1).asInt(128), (int)a.at(2).asInt(255), a.at(3).asStr("BINARY").c_str())) : JsonVal::makeNull());
    }
    if (m == "ApplyAdaptiveThreshold") {
        ApImageHandle* h = resolveImageHandle(a.at(0));
        return okRet(h ? registerImageHandle(ap_img_apply_adaptive_threshold(h, a.at(1).asNum(255.0), a.at(2).asStr("MEAN").c_str(), a.at(3).asStr("BINARY").c_str(), (int)a.at(4).asInt(11), a.at(5).asNum(2.0))) : JsonVal::makeNull());
    }
    if (m == "ApplyBinarization") {
        ApImageHandle* h = resolveImageHandle(a.at(0));
        return okRet(h ? registerImageHandle(ap_img_apply_binarization(h, (int)a.at(1).asInt(128))) : JsonVal::makeNull());
    }
    if (m == "FindImage" || m == "FindImageFromImage" || m == "FindImageAll") {
        int tplIdx = (m == "FindImageFromImage") ? 1 : 4;
        ApImageHandle* tplImg = resolveImageHandle(a.at(tplIdx));
        std::vector<uint8_t> tplBytes;
        if (!tplImg && !extractBytesVal(a.at(tplIdx), tplBytes)) return errRet("template 参数无效");
        int isGray = a.at(tplIdx + 1).asBool() ? 1 : 0;
        int isTrans = a.at(tplIdx + 2).asBool() ? 1 : 0;
        float sim = (float)a.at(tplIdx + 3).asNum(0.8);
        if (m == "FindImage") {
            int ox = -1, oy = -1;
            if (!ap_img_find_image((int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                   tplBytes.empty() ? nullptr : tplBytes.data(), tplBytes.size(), tplImg,
                                   isGray, isTrans, sim, (int)a.at(8).asInt(0), &ox, &oy)) { ox = -1; oy = -1; }
            return okRet(JsonVal::makeInt(ox), JsonVal::makeInt(oy));
        }
        if (m == "FindImageFromImage") {
            ApImageHandle* src = resolveImageHandle(a.at(0));
            if (!src) return okRet(JsonVal::makeInt(-1), JsonVal::makeInt(-1));
            int ox = -1, oy = -1;
            if (!ap_img_find_image_from_image(src, tplBytes.empty() ? nullptr : tplBytes.data(), tplBytes.size(),
                                              tplImg, isGray, isTrans, sim, &ox, &oy)) { ox = -1; oy = -1; }
            return okRet(JsonVal::makeInt(ox), JsonVal::makeInt(oy));
        }
        size_t cnt = 0;
        ApPoint* pts = ap_img_find_image_all((int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                             tplBytes.empty() ? nullptr : tplBytes.data(), tplBytes.size(), tplImg,
                                             isGray, isTrans, sim, (int)a.at(8).asInt(0), &cnt);
        return okRet(pointsToJson(pts, cnt));
    }
    return errRet("未知方法: images." + m);
}

JsonVal invokeImageObj(int64_t id, const std::string& m, const JsonVal& a) {
    if (m == "Release") {
        ap_release_handle("image", id);
        return okRet();
    }
    ApImageHandle* h = nullptr;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().images.find(id);
        if (it != pool().images.end()) h = it->second;
    }
    if (!h) return okRet(JsonVal::makeNull());
    ApImageInfo info{};
    if (!ap_img_get_info(h, &info)) return okRet(JsonVal::makeNull());
    if (m == "GetPointer" || m == "GetLightUserData") {
        return okRet({JsonVal::makeNum(static_cast<double>(info.data_ptr)),
                      JsonVal::makeInt(info.width), JsonVal::makeInt(info.height), JsonVal::makeInt(info.stride)});
    }
    if (m == "$prop") {
        std::string k = a.at(0).asStr();
        if (k == "width" || k == "Width") return okRet(JsonVal::makeInt(info.width));
        if (k == "height" || k == "Height") return okRet(JsonVal::makeInt(info.height));
        if (k == "stride" || k == "Stride") return okRet(JsonVal::makeInt(info.stride));
        if (k == "displayId") return okRet(JsonVal::makeInt(info.display_id));
        if (k == "frameSeq") return okRet(JsonVal::makeNum(static_cast<double>(info.frame_seq)));
        if (k == "ptr") return okRet(JsonVal::makeNum(static_cast<double>(info.data_ptr)));
        return okRet(JsonVal::makeNull());
    }
    return errRet("未知 Image 方法: " + m);
}

// ==================== 模块 8: ppocr & yolo ====================

JsonVal ocrResultsToJson(ApPpocrResult* res, size_t cnt) {
    JsonVal arr = JsonVal::makeArr();
    if (res) {
        for (size_t i = 0; i < cnt; ++i) {
            JsonVal o = JsonVal::makeObj();
            o.set("X", JsonVal::makeInt(res[i].x));
            o.set("Y", JsonVal::makeInt(res[i].y));
            o.set("Width", JsonVal::makeInt(res[i].width));
            o.set("Height", JsonVal::makeInt(res[i].height));
            o.set("Label", JsonVal::makeStr(res[i].label ? res[i].label : ""));
            o.set("Score", JsonVal::makeNum(res[i].score));
            o.set("CenterX", JsonVal::makeInt(res[i].center_x));
            o.set("CenterY", JsonVal::makeInt(res[i].center_y));
            arr.push(std::move(o));
        }
        ap_ppocr_free_results(res, cnt);
    }
    return arr;
}

JsonVal yoloResultsToJson(ApYoloResult* res, size_t cnt) {
    JsonVal arr = JsonVal::makeArr();
    if (res) {
        for (size_t i = 0; i < cnt; ++i) {
            JsonVal o = JsonVal::makeObj();
            o.set("X", JsonVal::makeInt(res[i].x));
            o.set("Y", JsonVal::makeInt(res[i].y));
            o.set("Width", JsonVal::makeInt(res[i].width));
            o.set("Height", JsonVal::makeInt(res[i].height));
            o.set("Label", JsonVal::makeStr(res[i].label ? res[i].label : ""));
            o.set("Score", JsonVal::makeNum(res[i].score));
            o.set("CenterX", JsonVal::makeInt(res[i].center_x));
            o.set("CenterY", JsonVal::makeInt(res[i].center_y));
            arr.push(std::move(o));
        }
        ap_yolo_free_results(res, cnt);
    }
    return arr;
}

JsonVal invokePpocr(const std::string& m, const JsonVal& a) {
    if (m != "New") return errRet("未知方法: ppocr." + m);
    ApPpocrHandle* h = ap_ppocr_create(a.at(0).asStr("v6").c_str(), a.at(1).asStr().c_str(), (int)a.at(2).asInt(0));
    if (!h) return okRet(JsonVal::makeNull(), JsonVal::makeStr(ap_core_last_error()));
    auto& p = pool();
    int64_t id = p.allocId();
    std::lock_guard<std::mutex> lk(p.mu);
    p.ppocrs[id] = h;
    return okRet(makeHandleVal("ppocr", id));
}

JsonVal invokePpocrObj(int64_t id, const std::string& m, const JsonVal& a) {
    if (m == "Close") { ap_release_handle("ppocr", id); return okRet(); }
    ApPpocrHandle* h = nullptr;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().ppocrs.find(id);
        if (it != pool().ppocrs.end()) h = it->second;
    }
    if (!h) return okRet(JsonVal::makeArr());
    ApPpocrResult* res = nullptr; size_t cnt = 0; int rc = -1;
    if (m == "Ocr") {
        rc = ap_ppocr_ocr_screen(h, (int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                 a.at(4).asStr().c_str(), (int)a.at(5).asInt(0), &res, &cnt);
    } else if (m == "OcrFromImage") {
        ApImageHandle* img = resolveImageHandle(a.at(0));
        if (img) rc = ap_ppocr_ocr_image(h, img, a.at(1).asStr().c_str(), &res, &cnt);
    } else if (m == "OcrFromBase64") {
        std::string b64 = a.at(0).asStr();
        rc = ap_ppocr_ocr_base64(h, b64.data(), b64.size(), a.at(1).asStr().c_str(), &res, &cnt);
    } else if (m == "OcrFromPath") {
        rc = ap_ppocr_ocr_path(h, a.at(0).asStr().c_str(), a.at(1).asStr().c_str(), &res, &cnt);
    } else {
        return errRet("未知 Ppocr 方法: " + m);
    }
    if (rc < 0) { if (res) ap_ppocr_free_results(res, cnt); return okRet(JsonVal::makeArr()); }
    return okRet(ocrResultsToJson(res, cnt));
}

JsonVal invokeYolo(const std::string& m, const JsonVal& a) {
    if (m != "New") return errRet("未知方法: yolo." + m);
    std::string labelsCsv;
    if (a.at(4).isArr()) {
        for (size_t i = 0; i < a.at(4).size(); ++i) {
            if (i > 0) labelsCsv.push_back(',');
            labelsCsv += a.at(4).at(i).asStr();
        }
    } else {
        labelsCsv = a.at(4).asStr();
    }
    ApYoloHandle* h = ap_yolo_create(a.at(0).asStr("v8").c_str(), (int)a.at(1).asInt(4),
                                     a.at(2).asStr().c_str(), a.at(3).asStr().c_str(), labelsCsv.c_str(),
                                     (float)a.at(5).asNum(0.25), (float)a.at(6).asNum(0.45), (int)a.at(7).asInt(640));
    if (!h) return okRet(JsonVal::makeNull(), JsonVal::makeStr(ap_core_last_error()));
    auto& p = pool();
    int64_t id = p.allocId();
    std::lock_guard<std::mutex> lk(p.mu);
    p.yolos[id] = h;
    return okRet(makeHandleVal("yolo", id));
}

JsonVal invokeYoloObj(int64_t id, const std::string& m, const JsonVal& a) {
    if (m == "Close") { ap_release_handle("yolo", id); return okRet(); }
    ApYoloHandle* h = nullptr;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().yolos.find(id);
        if (it != pool().yolos.end()) h = it->second;
    }
    if (!h) return okRet(JsonVal::makeArr());
    ApYoloResult* res = nullptr; size_t cnt = 0; int rc = -1;
    if (m == "Detect") {
        rc = ap_yolo_detect_screen(h, (int)a.at(0).asInt(0), (int)a.at(1).asInt(0), (int)a.at(2).asInt(0), (int)a.at(3).asInt(0),
                                   (int)a.at(4).asInt(0), &res, &cnt);
    } else if (m == "DetectFromImage") {
        ApImageHandle* img = resolveImageHandle(a.at(0));
        if (img) rc = ap_yolo_detect_image(h, img, &res, &cnt);
    } else if (m == "DetectFromBase64") {
        std::string b64 = a.at(0).asStr();
        rc = ap_yolo_detect_base64(h, b64.data(), b64.size(), &res, &cnt);
    } else if (m == "DetectFromPath") {
        rc = ap_yolo_detect_path(h, a.at(0).asStr().c_str(), &res, &cnt);
    } else {
        return errRet("未知 Yolo 方法: " + m);
    }
    if (rc < 0) { if (res) ap_yolo_free_results(res, cnt); return okRet(JsonVal::makeArr()); }
    return okRet(yoloResultsToJson(res, cnt));
}

// ==================== 模块 9: uiacc + Uiacc + UiObject ====================

JsonVal invokeUiacc(const std::string& m, const JsonVal& a) {
    if (m == "New") {
        auto& p = pool();
        int64_t id = p.allocId();
        UiaccSelector sel;
        sel.displayId = (int)a.at(0).asInt(0);
        std::lock_guard<std::mutex> lk(p.mu);
        p.uiaccs[id] = std::move(sel);
        return okRet(makeHandleVal("uiacc", id));
    }
    if (m == "Release") return dexBoolRes("UI_RELEASE");
    if (m == "Snapshot") {
        JsonVal req = JsonVal::makeObj();
        req.set("displayId", JsonVal::makeInt(a.at(0).asInt(0)));
        req.set("limit", JsonVal::makeInt(0));
        req.set("snapshot", JsonVal::makeBool(true));
        std::string payload, err;
        if (!dexRpc("UI_FIND " + jsonDump(req), payload, err)) {
            return okRet(JsonVal::makeNull(), JsonVal::makeStr(err.empty() ? "UI_FIND failed" : err));
        }
        JsonVal arr;
        if (!payload.empty() && jsonParse(payload, arr) && arr.isArr()) return okRet(std::move(arr));
        return okRet(JsonVal::makeArr());
    }
    return errRet("未知方法: uiacc." + m);
}

JsonVal execUiaccFind(int64_t id, int limit, bool resetAfter) {
    JsonVal req = JsonVal::makeObj();
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().uiaccs.find(id);
        if (it == pool().uiaccs.end()) return JsonVal::makeArr();
        req = it->second.cond;
        req.set("displayId", JsonVal::makeInt(it->second.displayId));
        req.set("limit", JsonVal::makeInt(limit));
        if (resetAfter) it->second.cond = JsonVal::makeObj();
    }
    std::string payload, err;
    if (!dexRpc("UI_FIND " + jsonDump(req), payload, err) || payload.empty()) return JsonVal::makeArr();
    JsonVal arr;
    if (!jsonParse(payload, arr) || !arr.isArr()) return JsonVal::makeArr();
    JsonVal res = JsonVal::makeArr();
    for (auto& item : arr.aVal) {
        JsonVal h = registerUiObjHandle(std::move(item));
        if (!h.isNull()) res.push(std::move(h));
    }
    return res;
}

JsonVal invokeUiaccObj(int64_t id, const std::string& m, const JsonVal& a) {
    // 45 个链式条件 setter
    static const std::unordered_map<std::string, std::string> kStrFields = {
        {"Text","text"},{"TextContains","textContains"},{"TextStartsWith","textStartsWith"},{"TextEndsWith","textEndsWith"},{"TextMatches","textMatches"},
        {"Desc","desc"},{"DescContains","descContains"},{"DescStartsWith","descStartsWith"},{"DescEndsWith","descEndsWith"},{"DescMatches","descMatches"},
        {"Id","id"},{"IdContains","idContains"},{"IdStartsWith","idStartsWith"},{"IdEndsWith","idEndsWith"},{"IdMatches","idMatches"},
        {"ClassName","className"},{"ClassNameContains","classNameContains"},{"ClassNameStartsWith","classNameStartsWith"},{"ClassNameEndsWith","classNameEndsWith"},{"ClassNameMatches","classNameMatches"},
        {"PackageName","packageName"},{"PackageNameContains","packageNameContains"},{"PackageNameStartsWith","packageNameStartsWith"},{"PackageNameEndsWith","packageNameEndsWith"},{"PackageNameMatches","packageNameMatches"},
    };
    static const std::unordered_map<std::string, std::string> kBoolFields = {
        {"Clickable","clickable"},{"LongClickable","longClickable"},{"Checkable","checkable"},{"Selected","selected"},
        {"Enabled","enabled"},{"Scrollable","scrollable"},{"Editable","editable"},{"MultiLine","multiLine"},
        {"Checked","checked"},{"Focusable","focusable"},{"Dismissable","dismissable"},{"Focused","focused"},
        {"ContextClickable","contextClickable"},{"Visible","visible"},{"Password","password"},
    };
    static const std::unordered_map<std::string, std::string> kRectFields = {
        {"Bounds","bounds"},{"BoundsInside","boundsInside"},{"BoundsContains","boundsContains"},
    };
    static const std::unordered_map<std::string, std::string> kIntFields = {
        {"DrawingOrder","drawingOrder"},{"Index","index"},
    };

    auto setCond = [&](const std::string& field, JsonVal val) {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().uiaccs.find(id);
        if (it != pool().uiaccs.end()) it->second.cond.set(field, std::move(val));
        return okRet(makeHandleVal("uiacc", id));
    };

    if (auto it = kStrFields.find(m); it != kStrFields.end()) return setCond(it->second, JsonVal::makeStr(a.at(0).asStr()));
    if (auto it = kBoolFields.find(m); it != kBoolFields.end()) return setCond(it->second, JsonVal::makeBool(a.at(0).asBool()));
    if (auto it = kIntFields.find(m); it != kIntFields.end()) return setCond(it->second, JsonVal::makeInt(a.at(0).asInt(0)));
    if (auto it = kRectFields.find(m); it != kRectFields.end()) {
        JsonVal r = JsonVal::makeArr();
        r.push(JsonVal::makeInt(a.at(0).asInt(0))); r.push(JsonVal::makeInt(a.at(1).asInt(0)));
        r.push(JsonVal::makeInt(a.at(2).asInt(0))); r.push(JsonVal::makeInt(a.at(3).asInt(0)));
        return setCond(it->second, std::move(r));
    }

    if (m == "Find") return okRet(execUiaccFind(id, 0, true));
    if (m == "FindOnce") {
        JsonVal list = execUiaccFind(id, 1, true);
        return okRet(list.size() > 0 ? list.aVal[0] : JsonVal::makeNull());
    }
    if (m == "WaitFor") {
        int64_t limitMs = a.at(0).asInt(0);
        int64_t startMs = ap_core_now_ms();
        while (true) {
            JsonVal list = execUiaccFind(id, 1, false);
            if (list.size() > 0) {
                std::lock_guard<std::mutex> lk(pool().mu);
                auto it = pool().uiaccs.find(id);
                if (it != pool().uiaccs.end()) it->second.cond = JsonVal::makeObj();
                return okRet(list.aVal[0]);
            }
            if (limitMs > 0 && (ap_core_now_ms() - startMs) >= limitMs) {
                std::lock_guard<std::mutex> lk(pool().mu);
                auto it = pool().uiaccs.find(id);
                if (it != pool().uiaccs.end()) it->second.cond = JsonVal::makeObj();
                return okRet(JsonVal::makeNull());
            }
            ap_core_sleep(100);
        }
    }
    if (m == "Click") {
        int did = 0;
        {
            std::lock_guard<std::mutex> lk(pool().mu);
            auto it = pool().uiaccs.find(id);
            if (it != pool().uiaccs.end()) { did = it->second.displayId; it->second.cond = JsonVal::makeObj(); }
        }
        JsonVal req = JsonVal::makeObj();
        req.set("displayId", JsonVal::makeInt(did));
        req.set("text", JsonVal::makeStr(a.at(0).asStr()));
        return dexBoolRes("UI_CLICK_TEXT " + jsonDump(req));
    }
    if (m == "Release") {
        {
            std::lock_guard<std::mutex> lk(pool().mu);
            auto it = pool().uiaccs.find(id);
            if (it != pool().uiaccs.end()) it->second.cond = JsonVal::makeObj();
        }
        return dexBoolRes("UI_RELEASE");
    }
    return errRet("未知 Uiacc 方法: " + m);
}

JsonVal invokeUiObj(int64_t id, const std::string& m, const JsonVal& a) {
    JsonVal d;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().uiobjs.find(id);
        if (it == pool().uiobjs.end()) return okRet(JsonVal::makeNull());
        d = it->second;
    }
    int64_t nodeId = d.get("nodeId") ? d.get("nodeId")->asInt(0) : 0;

    auto nodeAction = [&](const char* act, JsonVal* args = nullptr) {
        JsonVal req = JsonVal::makeObj();
        req.set("nodeId", JsonVal::makeInt(nodeId));
        req.set("action", JsonVal::makeStr(act));
        if (args) req.set("args", *args);
        std::string p, e;
        return dexRpc("UI_NODE_ACTION " + jsonDump(req), p, e);
    };

    static const std::unordered_map<std::string, const char*> kActions = {
        {"Click","CLICK"},{"ClickCenter","CLICK_CENTER"},{"ClickLongClick","LONG_CLICK"},
        {"Copy","COPY"},{"Cut","CUT"},{"Paste","PASTE"},
        {"ScrollForward","SCROLL_FORWARD"},{"ScrollBackward","SCROLL_BACKWARD"},
        {"Collapse","COLLAPSE"},{"Expand","EXPAND"},{"Show","SHOW"},
        {"Select","SELECT"},{"ClearSelect","CLEAR_SELECT"},
    };
    if (auto it = kActions.find(m); it != kActions.end()) return okRet(JsonVal::makeBool(nodeAction(it->second)));
    if (m == "SetSelection") {
        JsonVal args = JsonVal::makeObj();
        args.set("start", JsonVal::makeInt(a.at(0).asInt(0)));
        args.set("end", JsonVal::makeInt(a.at(1).asInt(0)));
        return okRet(JsonVal::makeBool(nodeAction("SET_SELECTION", &args)));
    }
    if (m == "SetVisibleToUser") {
        JsonVal args = JsonVal::makeObj();
        args.set("visible", JsonVal::makeBool(a.at(0).asBool()));
        bool ok = nodeAction("SET_VISIBLE", &args);
        if (ok) { std::lock_guard<std::mutex> lk(pool().mu); pool().uiobjs[id].set("visible", JsonVal::makeBool(a.at(0).asBool())); }
        return okRet(JsonVal::makeBool(ok));
    }
    if (m == "SetText") {
        JsonVal args = JsonVal::makeObj();
        std::string txt = a.at(0).asStr();
        args.set("text", JsonVal::makeStr(txt));
        bool ok = nodeAction("SET_TEXT", &args);
        if (ok) { std::lock_guard<std::mutex> lk(pool().mu); pool().uiobjs[id].set("text", JsonVal::makeStr(txt)); }
        return okRet(JsonVal::makeBool(ok));
    }

    static const std::unordered_map<std::string, const char*> kBoolGetters = {
        {"GetClickable","clickable"},{"GetLongClickable","longClickable"},{"GetCheckable","checkable"},{"GetSelected","selected"},
        {"GetEnabled","enabled"},{"GetScrollable","scrollable"},{"GetEditable","editable"},{"GetMultiLine","multiLine"},
        {"GetChecked","checked"},{"GetFocused","focused"},{"GetFocusable","focusable"},{"GetDismissable","dismissable"},
        {"GetContextClickable","contextClickable"},{"GetVisible","visible"},{"GetPassword","password"},{"GetAccessibilityFocused","accessibilityFocused"},
    };
    static const std::unordered_map<std::string, const char*> kIntGetters = {
        {"GetChildCount","childCount"},{"GetDrawingOrder","drawingOrder"},{"GetIndex","index"},
    };
    static const std::unordered_map<std::string, const char*> kStrGetters = {
        {"GetId","id"},{"GetText","text"},{"GetDesc","desc"},{"GetHint","hint"},{"GetPackageName","packageName"},{"GetClassName","className"},
    };
    if (auto it = kBoolGetters.find(m); it != kBoolGetters.end()) {
        const JsonVal* f = d.get(it->second);
        return okRet(JsonVal::makeBool(f && f->asBool()));
    }
    if (auto it = kIntGetters.find(m); it != kIntGetters.end()) {
        const JsonVal* f = d.get(it->second);
        return okRet(JsonVal::makeInt(f ? f->asInt(0) : 0));
    }
    if (auto it = kStrGetters.find(m); it != kStrGetters.end()) {
        const JsonVal* f = d.get(it->second);
        return okRet(JsonVal::makeStr(f ? f->asStr() : ""));
    }
    if (m == "GetBounds")         return okRet(cloneRectJson(d.get("bounds")));
    if (m == "GetBoundsInParent") return okRet(cloneRectJson(d.get("boundsInParent")));
    if (m == "GetParent") {
        std::string p, e; JsonVal par;
        if (!dexRpc("UI_NODE_PARENT " + std::to_string(nodeId), p, e) || p == "null" || !jsonParse(p, par)) return okRet(JsonVal::makeNull());
        return okRet(registerUiObjHandle(std::move(par)));
    }
    if (m == "GetChild") {
        std::string p, e; JsonVal ch;
        if (!dexRpc("UI_NODE_CHILD " + std::to_string(nodeId) + " " + std::to_string(a.at(0).asInt(0)), p, e) || p == "null" || !jsonParse(p, ch)) return okRet(JsonVal::makeNull());
        return okRet(registerUiObjHandle(std::move(ch)));
    }
    if (m == "GetChildren") {
        std::string p, e; JsonVal arr;
        if (!dexRpc("UI_NODE_CHILDREN " + std::to_string(nodeId), p, e) || !jsonParse(p, arr) || !arr.isArr()) return okRet(JsonVal::makeArr());
        JsonVal out = JsonVal::makeArr();
        for (auto& item : arr.aVal) { JsonVal h = registerUiObjHandle(std::move(item)); if (!h.isNull()) out.push(std::move(h)); }
        return okRet(std::move(out));
    }
    if (m == "ToString") {
        JsonVal b = cloneRectJson(d.get("bounds"));
        char buf[512];
        std::snprintf(buf, sizeof(buf),
                      "UiObject{nodeId=%lld, id=%s, text=%s, desc=%s, class=%s, pkg=%s, bounds=[%lld,%lld,%lld,%lld]}",
                      (long long)nodeId,
                      d.get("id") ? d.get("id")->asStr().c_str() : "",
                      d.get("text") ? d.get("text")->asStr().c_str() : "",
                      d.get("desc") ? d.get("desc")->asStr().c_str() : "",
                      d.get("className") ? d.get("className")->asStr().c_str() : "",
                      d.get("packageName") ? d.get("packageName")->asStr().c_str() : "",
                      (long long)b.get("Left")->asInt(), (long long)b.get("Top")->asInt(),
                      (long long)b.get("Right")->asInt(), (long long)b.get("Bottom")->asInt());
        return okRet(JsonVal::makeStr(buf));
    }
    return errRet("未知 UiObject 方法: " + m);
}

// ==================== 模块 10: hud & vdisplay ====================

JsonVal invokeHud(const std::string& m, const JsonVal& a) {
    if (m == "TextItem") {
        JsonVal o = JsonVal::makeObj();
        o.set("TextColor", JsonVal::makeStr(a.at(0).asStr("#FFFFFF")));
        o.set("Text", JsonVal::makeStr(a.at(1).asStr()));
        return okRet(std::move(o));
    }
    if (m == "New") {
        int did = (int)a.at(0).asInt(0);
        JsonVal req = JsonVal::makeObj(); req.set("displayId", JsonVal::makeInt(did));
        std::string p, e;
        if (!dexRpc("NUI_HUD_CREATE " + jsonDump(req), p, e) || p.empty()) {
            return okRet(JsonVal::makeNull(), JsonVal::makeStr(e.empty() ? "创建 HUD 实例失败" : e));
        }
        JsonVal res;
        if (!jsonParse(p, res) || !res.get("hudId")) return okRet(JsonVal::makeNull(), JsonVal::makeStr("创建 HUD 返回无效数据"));
        auto& pl = pool();
        int64_t id = pl.allocId();
        HudObj ho; ho.id = res.get("hudId")->asStr(); ho.displayId = did;
        std::lock_guard<std::mutex> lk(pl.mu);
        pl.huds[id] = std::move(ho);
        return okRet(makeHandleVal("hud", id));
    }
    if (m == "DestroyAll") return dexBoolRes("NUI_HUD_DESTROY_ALL");
    if (m == "DrawCanvas") {
        JsonVal req = JsonVal::makeObj();
        req.set("displayId", JsonVal::makeInt(a.at(1).asInt(0)));
        req.set("items", a.at(0).isArr() ? a.at(0) : JsonVal::makeArr());
        return dexBoolRes("NUI_HUD_CANVAS " + jsonDump(req));
    }
    if (m == "ClearCanvas") {
        JsonVal req = JsonVal::makeObj();
        req.set("displayId", JsonVal::makeInt(a.at(0).asInt(0)));
        req.set("destroy", JsonVal::makeBool(a.at(1).asBool()));
        return dexBoolRes("NUI_HUD_CANVAS_CLEAR " + jsonDump(req));
    }
    return errRet("未知方法: hud." + m);
}

JsonVal invokeHudObj(int64_t id, const std::string& m, const JsonVal& a) {
    HudObj ho;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().huds.find(id);
        if (it == pool().huds.end()) return okRet(JsonVal::makeBool(false));
        ho = it->second;
    }
    if (m == "Destroy") {
        if (ho.destroyed) return okRet(JsonVal::makeBool(true));
        { std::lock_guard<std::mutex> lk(pool().mu); pool().huds[id].destroyed = true; }
        JsonVal r = JsonVal::makeObj(); r.set("hudId", JsonVal::makeStr(ho.id));
        return dexBoolRes("NUI_HUD_DESTROY " + jsonDump(r));
    }
    if (ho.destroyed) return okRet(m == "IsVisible" ? JsonVal::makeBool(false) : makeHandleVal("hud", id));
    if (m == "IsVisible") {
        JsonVal r = JsonVal::makeObj(); r.set("hudId", JsonVal::makeStr(ho.id));
        return dexBoolValRes("NUI_HUD_VISIBLE " + jsonDump(r));
    }
    JsonVal r = JsonVal::makeObj(); r.set("hudId", JsonVal::makeStr(ho.id));
    std::string p, e;
    if (m == "SetPosition") {
        r.set("x1", JsonVal::makeInt(a.at(0).asInt(0))); r.set("y1", JsonVal::makeInt(a.at(1).asInt(0)));
        r.set("x2", JsonVal::makeInt(a.at(2).asInt(300))); r.set("y2", JsonVal::makeInt(a.at(3).asInt(50)));
        dexRpc("NUI_HUD_POS " + jsonDump(r), p, e);
    } else if (m == "SetBackgroundColor") {
        r.set("color", JsonVal::makeStr(a.at(0).asStr("#2D2D30CC")));
        dexRpc("NUI_HUD_BG " + jsonDump(r), p, e);
    } else if (m == "SetTextSize") {
        r.set("size", JsonVal::makeNum(a.at(0).asNum(36)));
        dexRpc("NUI_HUD_TEXT_SIZE " + jsonDump(r), p, e);
    } else if (m == "SetText") {
        JsonVal norm = JsonVal::makeArr();
        if (a.at(0).isStr()) {
            JsonVal it = JsonVal::makeObj(); it.set("color", JsonVal::makeStr("#FFFFFF")); it.set("text", a.at(0)); norm.push(std::move(it));
        } else if (a.at(0).isArr()) {
            for (const auto& raw : a.at(0).aVal) {
                JsonVal it = JsonVal::makeObj();
                if (raw.isObj()) {
                    const JsonVal* col = raw.get("TextColor") ? raw.get("TextColor") : (raw.get("textColor") ? raw.get("textColor") : raw.get("color"));
                    const JsonVal* txt = raw.get("Text") ? raw.get("Text") : raw.get("text");
                    it.set("color", JsonVal::makeStr(col ? col->asStr("#FFFFFF") : "#FFFFFF"));
                    it.set("text", JsonVal::makeStr(txt ? txt->asStr() : ""));
                } else {
                    it.set("color", JsonVal::makeStr("#FFFFFF"));
                    it.set("text", JsonVal::makeStr(raw.asStr()));
                }
                norm.push(std::move(it));
            }
        }
        r.set("items", std::move(norm));
        dexRpc("NUI_HUD_TEXT " + jsonDump(r), p, e);
    } else if (m == "Show") {
        dexRpc("NUI_HUD_SHOW " + jsonDump(r), p, e);
    } else if (m == "Hide") {
        dexRpc("NUI_HUD_HIDE " + jsonDump(r), p, e);
    } else {
        return errRet("未知 HUD 方法: " + m);
    }
    return okRet(makeHandleVal("hud", id));
}

JsonVal invokeVdisplay(const std::string& m, const JsonVal& a) {
    if (m == "Create") {
        JsonVal req = JsonVal::makeObj();
        req.set("width", JsonVal::makeInt(a.at(0).asInt(720)));
        req.set("height", JsonVal::makeInt(a.at(1).asInt(1280)));
        req.set("dpi", JsonVal::makeInt(a.at(2).asInt(320)));
        std::string p, e;
        if (!dexRpc("VDISP_CREATE " + jsonDump(req), p, e) || p.empty()) {
            return okRet(JsonVal::makeNull(), JsonVal::makeStr(e.empty() ? "创建虚拟屏幕失败" : e));
        }
        JsonVal res;
        if (!jsonParse(p, res) || !res.get("displayId")) return okRet(JsonVal::makeNull(), JsonVal::makeStr("创建虚拟屏幕失败"));
        auto& pl = pool();
        int64_t id = pl.allocId();
        VdispObj vo;
        vo.displayId = (int)res.get("displayId")->asInt(0);
        vo.width = (int)(res.get("width") ? res.get("width")->asInt(720) : 720);
        vo.height = (int)(res.get("height") ? res.get("height")->asInt(1280) : 1280);
        vo.dpi = (int)(res.get("dpi") ? res.get("dpi")->asInt(320) : 320);
        std::lock_guard<std::mutex> lk(pl.mu);
        pl.vdisps[id] = vo;
        return okRet(makeHandleVal("vdisplay", id));
    }
    if (m == "DestroyAll") return dexBoolRes("VDISP_DESTROY_ALL");
    if (m == "PollTouchRaw") {
        int t = std::max(0, (int)a.at(0).asInt(0));
        std::string p, e;
        JsonVal arr;
        if (dexRpc("VDISP_POLL_TOUCH " + std::to_string(t), p, e) && jsonParse(p, arr) && arr.isArr()) return okRet(std::move(arr));
        return okRet(JsonVal::makeArr());
    }
    return errRet("未知方法: vdisplay." + m);
}

JsonVal invokeVdisplayObj(int64_t id, const std::string& m, const JsonVal& a) {
    VdispObj vo;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().vdisps.find(id);
        if (it == pool().vdisps.end()) return okRet(JsonVal::makeBool(false));
        vo = it->second;
    }
    if (m == "GetDisplayId") return okRet(JsonVal::makeInt(vo.displayId));
    if (vo.destroyed) return okRet(JsonVal::makeBool(m == "Destroy"));
    JsonVal r = JsonVal::makeObj(); r.set("displayId", JsonVal::makeInt(vo.displayId));
    if (m == "LaunchApp") { r.set("pkg", JsonVal::makeStr(a.at(0).asStr())); return dexBoolRes("VDISP_LAUNCH_APP " + jsonDump(r)); }
    if (m == "SetTitle")  { r.set("title", JsonVal::makeStr(a.at(0).asStr())); return dexBoolRes("VDISP_SET_TITLE " + jsonDump(r)); }
    if (m == "SetTouchCallbackEnabled") { r.set("enabled", JsonVal::makeBool(a.at(0).asBool())); return dexBoolRes("VDISP_SET_TOUCH_CB " + jsonDump(r)); }
    if (m == "ShowPreviewWindow") { r.set("rotated", JsonVal::makeBool(a.at(0).asBool())); return dexBoolRes("VDISP_SHOW_PREVIEW " + jsonDump(r)); }
    if (m == "HidePreviewWindow") return dexBoolRes("VDISP_HIDE_PREVIEW " + jsonDump(r));
    if (m == "Destroy") {
        { std::lock_guard<std::mutex> lk(pool().mu); pool().vdisps[id].destroyed = true; }
        return dexBoolRes("VDISP_DESTROY " + jsonDump(r));
    }
    return errRet("未知 Vdisplay 方法: " + m);
}

// ==================== 模块 11: ui (扁平 UI + C++ 原生 XML .ui 解析器 + UiLayout 句柄) ====================

bool flatCall(const JsonVal& payload, JsonVal& outRes, std::string& outErr) {
    std::string raw, err;
    if (!dexRpc("NUI_FLAT " + jsonDump(payload), raw, err)) { outErr = err; return false; }
    if (raw.empty()) { outRes = JsonVal::makeObj(); outRes.set("ok", JsonVal::makeBool(true)); return true; }
    if (!jsonParse(raw, outRes) || !outRes.isObj()) {
        outRes = JsonVal::makeObj(); outRes.set("ok", JsonVal::makeBool(true)); return true;
    }
    const JsonVal* okv = outRes.get("ok");
    if (okv && !okv->asBool(true)) {
        const JsonVal* ev = outRes.get("err");
        outErr = ev ? ev->asStr() : "NUI_FLAT error";
        return false;
    }
    return true;
}

bool flatMutate(JsonVal payload) {
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        if (pool().uiQueueActive) {
            pool().uiQueueCmds.push(std::move(payload));
            return true;
        }
    }
    JsonVal res; std::string err;
    return flatCall(payload, res, err);
}

JsonVal makeUiLayoutHandle(const XmlLayoutBuildResult& built) {
    auto& pl = pool();
    int64_t id = pl.allocId();
    UiLayoutObj obj;
    obj.name = built.layoutName;
    obj.defaultShowBottom = built.defaultShowBottom;
    obj.defaultShowTitle = built.defaultShowTitle;
    obj.hasDefaultX = built.hasDefaultX;
    obj.hasDefaultY = built.hasDefaultY;
    obj.defaultX = built.defaultX;
    obj.defaultY = built.defaultY;
    obj.widgets = built.widgets;
    {
        std::lock_guard<std::mutex> lk(pl.mu);
        pl.uilayouts[id] = obj;
    }
    JsonVal h = makeHandleVal("uilayout", id);
    h.set("$name", JsonVal::makeStr(built.layoutName));
    JsonVal wmap = JsonVal::makeObj();
    for (const auto& kv : built.widgets) wmap.set(kv.first, JsonVal::makeStr(kv.second));
    h.set("$widgets", std::move(wmap));
    JsonVal inl = JsonVal::makeObj();
    JsonVal clks = JsonVal::makeObj();
    for (const auto& kv : built.inlineClicks) clks.set(kv.first, JsonVal::makeStr(kv.second));
    JsonVal chgs = JsonVal::makeObj();
    for (const auto& kv : built.inlineChanges) chgs.set(kv.first, JsonVal::makeStr(kv.second));
    inl.set("clicks", std::move(clks));
    inl.set("changes", std::move(chgs));
    if (!built.inlineOnClose.empty()) inl.set("onClose", JsonVal::makeStr(built.inlineOnClose));
    if (!built.inlineOnBack.empty()) inl.set("onBack", JsonVal::makeStr(built.inlineOnBack));
    h.set("$inline", std::move(inl));
    return h;
}

JsonVal invokeUi(const std::string& m, const JsonVal& a) {
    if (m == "beginUiQueue") {
        std::lock_guard<std::mutex> lk(pool().mu);
        pool().uiQueueActive = true;
        pool().uiQueueCmds = JsonVal::makeArr();
        return okRet(JsonVal::makeBool(true));
    }
    if (m == "endUiQueue") {
        JsonVal cmds;
        {
            std::lock_guard<std::mutex> lk(pool().mu);
            if (!pool().uiQueueActive) return okRet(JsonVal::makeBool(true));
            pool().uiQueueActive = false;
            cmds = std::move(pool().uiQueueCmds);
            pool().uiQueueCmds = JsonVal::makeArr();
        }
        if (cmds.size() == 0) return okRet(JsonVal::makeBool(true));
        std::string raw, err;
        if (!dexRpc("NUI_FLAT_BATCH " + jsonDump(cmds), raw, err)) return okRet(JsonVal::makeBool(false));
        JsonVal res;
        if (!raw.empty() && jsonParse(raw, res) && res.get("ok") && !res.get("ok")->asBool(true)) {
            return okRet(JsonVal::makeBool(false));
        }
        return okRet(JsonVal::makeBool(true));
    }
    if (m == "hasActiveLayouts") {
        std::lock_guard<std::mutex> lk(pool().mu);
        return okRet(JsonVal::makeBool(!pool().shownLayouts.empty()));
    }
    if (m == "markClosed") {
        std::lock_guard<std::mutex> lk(pool().mu);
        pool().shownLayouts.erase(a.at(0).asStr());
        return okRet();
    }
    if (m == "pollEventsRaw") {
        int t = std::max(0, (int)a.at(0).asInt(0));
        std::string raw, err;
        JsonVal arr;
        if (dexRpc("NUI_POLL " + std::to_string(t), raw, err) && jsonParse(raw, arr) && arr.isArr()) {
            return okRet(std::move(arr));
        }
        return okRet(JsonVal::makeArr());
    }
    if (m == "closeAll") {
        {
            std::lock_guard<std::mutex> lk(pool().mu);
            pool().shownLayouts.clear();
            pool().uilayouts.clear();
            pool().uiQueueActive = false;
            pool().uiQueueCmds = JsonVal::makeArr();
        }
        return dexBoolRes("NUI_CLOSE_ALL");
    }

    // XML .ui 加载（核心逻辑全部下沉至 C++ xml_ui.cpp）
    if (m == "load" || m == "loadXml" || m == "showLayout") {
        XmlLayoutBuildResult built;
        std::string err;
        bool ok = (m == "loadXml")
            ? compileUiXmlString(a.at(0).asStr(), a.at(1).asStr(), "", built, err)
            : compileUiXmlFile(a.at(0).asStr(), m == "load" ? a.at(1).asStr() : "", built, err);
        if (!ok) return okRet(JsonVal::makeNull(), JsonVal::makeStr(err));

        std::string raw, rpcErr;
        if (!dexRpc("NUI_FLAT_BATCH " + jsonDump(built.batchCommands), raw, rpcErr)) {
            return okRet(JsonVal::makeNull(), JsonVal::makeStr("构建 XML 布局失败: " + rpcErr));
        }
        JsonVal res;
        if (!raw.empty() && jsonParse(raw, res) && res.get("ok") && !res.get("ok")->asBool(true)) {
            return okRet(JsonVal::makeNull(), JsonVal::makeStr("构建 XML 布局失败: " + (res.get("err") ? res.get("err")->asStr() : "")));
        }
        JsonVal handle = makeUiLayoutHandle(built);
        if (m == "showLayout") {
            JsonVal p = JsonVal::makeObj();
            p.set("op", JsonVal::makeStr("show"));
            p.set("name", JsonVal::makeStr(built.layoutName));
            p.set("isShowBottom", JsonVal::makeBool(a.at(1).isNull() ? built.defaultShowBottom : a.at(1).asBool()));
            p.set("isShowTitle", JsonVal::makeBool(a.at(4).isNull() ? built.defaultShowTitle : a.at(4).asBool()));
            if (!a.at(2).isNull()) p.set("x", JsonVal::makeInt(a.at(2).asInt()));
            else if (built.hasDefaultX) p.set("x", JsonVal::makeInt(built.defaultX));
            if (!a.at(3).isNull()) p.set("y", JsonVal::makeInt(a.at(3).asInt()));
            else if (built.hasDefaultY) p.set("y", JsonVal::makeInt(built.defaultY));
            if (flatMutate(std::move(p))) {
                std::lock_guard<std::mutex> lk(pool().mu);
                pool().shownLayouts.insert(built.layoutName);
            }
        }
        return okRet(std::move(handle), JsonVal::makeNull());
    }

    auto opObj = [&](const char* op) { JsonVal o = JsonVal::makeObj(); o.set("op", JsonVal::makeStr(op)); return o; };

    if (m == "newLayout") {
        std::string nm = a.at(0).asStr();
        if (nm.empty()) return okRet(JsonVal::makeBool(false));
        JsonVal p = opObj("newLayout"); p.set("name", JsonVal::makeStr(nm));
        p.set("w", JsonVal::makeInt(a.at(1).isNull() ? -2 : a.at(1).asInt(-2)));
        p.set("h", JsonVal::makeInt(a.at(2).isNull() ? -2 : a.at(2).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "newRow") {
        JsonVal p = opObj("newRow");
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("rowid", JsonVal::makeStr(a.at(1).asStr()));
        p.set("w", JsonVal::makeInt(a.at(2).isNull() ? -1 : a.at(2).asInt(-1)));
        p.set("h", JsonVal::makeInt(a.at(3).isNull() ? -2 : a.at(3).asInt(-2)));
        if (!a.at(4).isNull() && !a.at(4).asStr().empty()) p.set("gid", JsonVal::makeStr(a.at(4).asStr()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "show") {
        std::string nm = a.at(0).asStr();
        if (nm.empty()) return okRet(JsonVal::makeBool(false));
        JsonVal p = opObj("show"); p.set("name", JsonVal::makeStr(nm));
        p.set("isShowBottom", JsonVal::makeBool(a.at(1).isNull() ? true : a.at(1).asBool()));
        p.set("isShowTitle", JsonVal::makeBool(a.at(4).isNull() ? true : a.at(4).asBool()));
        if (!a.at(2).isNull()) p.set("x", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("y", JsonVal::makeInt(a.at(3).asInt()));
        bool ok = flatMutate(std::move(p));
        if (ok) { std::lock_guard<std::mutex> lk(pool().mu); pool().shownLayouts.insert(nm); }
        return okRet(JsonVal::makeBool(ok));
    }
    if (m == "dismiss" || m == "destroy") {
        std::string nm;
        int64_t lid = 0;
        if (extractHandleId(a.at(0), "uilayout", lid)) {
            std::lock_guard<std::mutex> lk(pool().mu);
            auto it = pool().uilayouts.find(lid);
            if (it != pool().uilayouts.end()) { nm = it->second.name; pool().uilayouts.erase(it); }
        } else {
            nm = a.at(0).asStr();
        }
        if (nm.empty()) return okRet(JsonVal::makeBool(false));
        { std::lock_guard<std::mutex> lk(pool().mu); pool().shownLayouts.erase(nm); }
        JsonVal p = opObj("dismiss"); p.set("name", JsonVal::makeStr(nm));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addButton" || m == "addTextView" || m == "addEditText") {
        JsonVal p = opObj(m.c_str());
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("text", JsonVal::makeStr(a.at(2).asStr()));
        p.set("w", JsonVal::makeInt(a.at(3).isNull() ? -2 : a.at(3).asInt(-2)));
        p.set("h", JsonVal::makeInt(a.at(4).isNull() ? -2 : a.at(4).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addCheckBox" || m == "addSwitch") {
        JsonVal p = opObj(m.c_str());
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("text", JsonVal::makeStr(a.at(2).asStr())); p.set("sel", JsonVal::makeBool(a.at(3).asBool()));
        p.set("w", JsonVal::makeInt(a.at(4).isNull() ? -2 : a.at(4).asInt(-2)));
        p.set("h", JsonVal::makeInt(a.at(5).isNull() ? -2 : a.at(5).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addSeekBar" || m == "addProgressBar") {
        JsonVal p = opObj(m.c_str());
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("max", JsonVal::makeInt(a.at(2).isNull() ? 100 : a.at(2).asInt(100)));
        p.set("progress", JsonVal::makeInt(a.at(3).isNull() ? 50 : a.at(3).asInt(50)));
        p.set("w", JsonVal::makeInt(a.at(4).isNull() ? -1 : a.at(4).asInt(-1)));
        p.set("h", JsonVal::makeInt(a.at(5).isNull() ? -2 : a.at(5).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setPosition") {
        JsonVal p = opObj("setPosition");
        p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        if (!a.at(1).isNull()) p.set("x", JsonVal::makeInt(a.at(1).asInt()));
        if (!a.at(2).isNull()) p.set("y", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("w", JsonVal::makeInt(a.at(3).asInt()));
        if (!a.at(4).isNull()) p.set("h", JsonVal::makeInt(a.at(4).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setProgress") {
        JsonVal p = opObj("setProgress");
        p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        p.set("progress", JsonVal::makeInt(a.at(1).asInt(0)));
        if (!a.at(2).isNull()) p.set("max", JsonVal::makeInt(a.at(2).asInt(100)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addRadioGroup" || m == "addSpinner") {
        JsonVal p = opObj(m.c_str());
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("list", a.at(2).isArr() ? a.at(2) : JsonVal::makeArr());
        p.set("select", JsonVal::makeInt(a.at(3).asInt(0)));
        p.set("w", JsonVal::makeInt(a.at(4).isNull() ? -2 : a.at(4).asInt(-2)));
        p.set("h", JsonVal::makeInt(a.at(5).isNull() ? -2 : a.at(5).asInt(-2)));
        if (m == "addRadioGroup") p.set("horizontal", JsonVal::makeBool(a.at(6).asBool()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addImageView") {
        std::string path = a.at(2).asStr();
        JsonVal p = opObj("addImageView");
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("path", JsonVal::makeStr(path)); p.set("base64", JsonVal::makeStr(readFileAsBase64(path)));
        p.set("w", JsonVal::makeInt(a.at(3).isNull() ? -2 : a.at(3).asInt(-2)));
        p.set("h", JsonVal::makeInt(a.at(4).isNull() ? -2 : a.at(4).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addLine") {
        JsonVal p = opObj("addLine");
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        if (!a.at(2).isNull()) p.set("w", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("h", JsonVal::makeInt(a.at(3).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addTabView") {
        JsonVal p = opObj("addTabView");
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("h", JsonVal::makeInt(a.at(2).isNull() ? -2 : a.at(2).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addTab") {
        JsonVal p = opObj("addTab");
        p.set("tabName", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr())); p.set("text", JsonVal::makeStr(a.at(2).asStr()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addWebView") {
        JsonVal p = opObj("addWebView");
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("url", JsonVal::makeStr(a.at(2).asStr()));
        p.set("w", JsonVal::makeInt(a.at(3).isNull() ? -1 : a.at(3).asInt(-1)));
        p.set("h", JsonVal::makeInt(a.at(4).isNull() ? 500 : a.at(4).asInt(500)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "callJs") {
        JsonVal p = opObj("callJs"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("js", JsonVal::makeStr(a.at(1).asStr()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addTableView") {
        JsonVal p = opObj("addTableView");
        p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("name", JsonVal::makeStr(a.at(1).asStr()));
        p.set("headers", a.at(2).isArr() ? a.at(2) : JsonVal::makeArr());
        p.set("data", a.at(3).isArr() ? a.at(3) : JsonVal::makeArr());
        p.set("w", JsonVal::makeInt(a.at(4).isNull() ? -2 : a.at(4).asInt(-2)));
        p.set("h", JsonVal::makeInt(a.at(5).isNull() ? -2 : a.at(5).asInt(-2)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "addTableViewRow") {
        JsonVal p = opObj("addTableViewRow"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("rowData", a.at(1).isArr() ? a.at(1) : JsonVal::makeArr());
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "removeTableViewRow") {
        JsonVal p = opObj("removeTableViewRow"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("row", JsonVal::makeInt(a.at(1).asInt(-1)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "getTableViewRowCnt" || m == "getTableViewSelectIndex") {
        JsonVal p = opObj(m.c_str()); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        JsonVal r; std::string e;
        int def = (m == "getTableViewRowCnt") ? -1 : -2;
        return okRet(JsonVal::makeInt((flatCall(p, r, e) && r.get("value")) ? r.get("value")->asInt(def) : def));
    }
    if (m == "getTableViewRowData" || m == "getTableViewAllData") {
        JsonVal p = opObj(m.c_str()); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        if (m == "getTableViewRowData") p.set("rowIndex", JsonVal::makeInt(a.at(1).asInt(-1)));
        JsonVal r; std::string e;
        if (!flatCall(p, r, e) || !r.get("found") || !r.get("found")->asBool()) return okRet(JsonVal::makeNull());
        return okRet(JsonVal::makeStr(r.get("value") ? r.get("value")->asStr() : ""));
    }
    if (m == "setTableViewAttrib") {
        if (!a.at(1).isObj()) return okRet(JsonVal::makeBool(false));
        JsonVal p = opObj("setTableViewAttrib"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("attribs", a.at(1));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setButton" || m == "setTextView" || m == "setEditText") {
        JsonVal p = opObj(m.c_str()); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("text", JsonVal::makeStr(a.at(1).asStr()));
        if (!a.at(2).isNull()) p.set("w", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("h", JsonVal::makeInt(a.at(3).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setEditHintText") {
        JsonVal p = opObj("setEditHintText"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("hint", JsonVal::makeStr(a.at(1).asStr()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setCheckBox") {
        JsonVal p = opObj("setCheckBox"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("text", JsonVal::makeStr(a.at(1).asStr())); p.set("sel", JsonVal::makeBool(a.at(2).asBool()));
        if (!a.at(3).isNull()) p.set("w", JsonVal::makeInt(a.at(3).asInt()));
        if (!a.at(4).isNull()) p.set("h", JsonVal::makeInt(a.at(4).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setRadioGroup" || m == "setSpinner") {
        JsonVal p = opObj(m.c_str()); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        p.set("list", a.at(1).isArr() ? a.at(1) : JsonVal::makeArr()); p.set("select", JsonVal::makeInt(a.at(2).asInt(0)));
        if (!a.at(3).isNull()) p.set("w", JsonVal::makeInt(a.at(3).asInt()));
        if (!a.at(4).isNull()) p.set("h", JsonVal::makeInt(a.at(4).asInt()));
        if (m == "setRadioGroup" && !a.at(5).isNull()) p.set("horizontal", JsonVal::makeBool(a.at(5).asBool()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setImageView") {
        std::string path = a.at(1).asStr();
        JsonVal p = opObj("setImageView"); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        p.set("path", JsonVal::makeStr(path)); p.set("base64", JsonVal::makeStr(readFileAsBase64(path)));
        if (!a.at(2).isNull()) p.set("w", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("h", JsonVal::makeInt(a.at(3).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setImageViewEx") {
        std::string b64, path;
        ApImageHandle* ih = resolveImageHandle(a.at(1));
        if (ih) {
            size_t len = 0; char* s = ap_img_encode_to_base64(ih, "png", 90, &len);
            if (s) { b64.assign(s, len); ap_img_free_buf(s); }
        } else if (a.at(1).isStr()) {
            std::string s = a.at(1).sVal;
            if (!s.empty() && (s[0] == '/' || (s.size() >= 2 && s[1] == ':'))) path = s;
            else b64 = s;
        }
        JsonVal p = opObj("setImageViewEx"); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        p.set("path", JsonVal::makeStr(path)); p.set("base64", JsonVal::makeStr(b64));
        if (!a.at(2).isNull()) p.set("w", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("h", JsonVal::makeInt(a.at(3).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setLine") {
        JsonVal p = opObj("setLine"); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        if (!a.at(1).isNull()) p.set("w", JsonVal::makeInt(a.at(1).asInt()));
        if (!a.at(2).isNull()) p.set("h", JsonVal::makeInt(a.at(2).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setWebView") {
        JsonVal p = opObj("setWebView"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("url", JsonVal::makeStr(a.at(1).asStr()));
        if (!a.at(2).isNull()) p.set("w", JsonVal::makeInt(a.at(2).asInt()));
        if (!a.at(3).isNull()) p.set("h", JsonVal::makeInt(a.at(3).asInt()));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setText")            { JsonVal p = opObj("setText"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("text", JsonVal::makeStr(a.at(1).asStr())); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setTextColor")       { JsonVal p = opObj("setTextColor"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("color", a.at(1)); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setTextSize")        { JsonVal p = opObj("setTextSize"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("size", JsonVal::makeNum(a.at(1).asNum(14))); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setAutoFitSize")     { JsonVal p = opObj("setAutoFitSize"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("isFit", JsonVal::makeBool(a.at(1).asBool())); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setBackground")      { JsonVal p = opObj("setBackground"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("color", a.at(1)); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setTitleText")       { JsonVal p = opObj("setTitleText"); p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("text", JsonVal::makeStr(a.at(1).asStr())); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setTitleBackground") { JsonVal p = opObj("setTitleBackground"); p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("color", a.at(1)); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setEnable" || m == "setEnabled") { JsonVal p = opObj("setEnable"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("enable", JsonVal::makeBool(a.at(1).asBool())); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setFullScreen")      { JsonVal p = opObj("setFullScreen"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setGravity")         { JsonVal p = opObj("setGravity"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("alignMode", JsonVal::makeInt(a.at(1).asInt(17))); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setInputType")       { JsonVal p = opObj("setInputType"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("type", JsonVal::makeInt(a.at(1).asInt(1))); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setPadding") {
        JsonVal p = opObj("setPadding"); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        p.set("l", JsonVal::makeInt(a.at(1).asInt(0))); p.set("t", JsonVal::makeInt(a.at(2).asInt(0)));
        p.set("r", JsonVal::makeInt(a.at(3).asInt(0))); p.set("b", JsonVal::makeInt(a.at(4).asInt(0)));
        return okRet(JsonVal::makeBool(flatMutate(std::move(p))));
    }
    if (m == "setVisiblity" || m == "setVisibility") { JsonVal p = opObj("setVisiblity"); p.set("name", JsonVal::makeStr(a.at(0).asStr())); p.set("state", JsonVal::makeInt(a.at(1).asInt(0))); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setRowVisibleByGid") { JsonVal p = opObj("setRowVisibleByGid"); p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("gid", JsonVal::makeStr(a.at(1).asStr())); p.set("state", JsonVal::makeInt(a.at(2).asInt(0))); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }
    if (m == "setBackEnabled")     { JsonVal p = opObj("setBackEnabled"); p.set("layout", JsonVal::makeStr(a.at(0).asStr())); p.set("enabled", JsonVal::makeBool(a.at(1).asBool())); return okRet(JsonVal::makeBool(flatMutate(std::move(p)))); }

    if (m == "getText" || m == "getTextColor" || m == "getValue") {
        JsonVal p = opObj(m.c_str()); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        JsonVal r; std::string e;
        return okRet(JsonVal::makeStr((flatCall(p, r, e) && r.get("value")) ? r.get("value")->asStr() : ""));
    }
    if (m == "getData") {
        JsonVal p = opObj("getData"); JsonVal r; std::string e;
        if (flatCall(p, r, e) && r.get("data") && r.get("data")->isObj()) return okRet(*r.get("data"));
        return okRet(JsonVal::makeObj());
    }
    if (m == "getEnable" || m == "getEnabled" || m == "getVisible") {
        const char* op = (m == "getVisible") ? "getVisible" : "getEnable";
        JsonVal p = opObj(op); p.set("name", JsonVal::makeStr(a.at(0).asStr()));
        JsonVal r; std::string e;
        return okRet(JsonVal::makeBool(flatCall(p, r, e) && r.get("value") && r.get("value")->asBool()));
    }
    if (m == "saveProfile") {
        std::string path = a.at(0).asStr();
        if (path.empty()) return okRet(JsonVal::makeBool(false));
        JsonVal gd = invokeUi("getData", JsonVal::makeArr());
        std::string serialized = jsonDump(gd.get("r")->at(0));
        std::ofstream ofs(path, std::ios::binary);
        if (ofs.is_open()) { ofs.write(serialized.data(), (std::streamsize)serialized.size()); return okRet(JsonVal::makeBool(true)); }
        JsonVal p = opObj("saveProfile"); p.set("path", JsonVal::makeStr(path));
        JsonVal r; std::string e;
        return okRet(JsonVal::makeBool(flatCall(p, r, e)));
    }
    if (m == "loadProfile") {
        std::string path = a.at(0).asStr();
        if (path.empty()) return okRet(JsonVal::makeBool(false));
        std::ifstream ifs(path, std::ios::binary);
        if (ifs.is_open()) {
            std::ostringstream oss; oss << ifs.rdbuf();
            JsonVal tbl;
            if (jsonParse(oss.str(), tbl) && tbl.isObj()) {
                JsonVal p = opObj("applyData"); p.set("data", std::move(tbl));
                JsonVal r; std::string e;
                return okRet(JsonVal::makeBool(flatCall(p, r, e)));
            }
            return okRet(JsonVal::makeBool(false));
        }
        JsonVal p = opObj("loadProfile"); p.set("path", JsonVal::makeStr(path));
        JsonVal r; std::string e;
        return okRet(JsonVal::makeBool(flatCall(p, r, e)));
    }
    return errRet("未知方法: ui." + m);
}

JsonVal invokeUiLayoutObj(int64_t id, const std::string& m, const JsonVal& a) {
    UiLayoutObj obj;
    {
        std::lock_guard<std::mutex> lk(pool().mu);
        auto it = pool().uilayouts.find(id);
        if (it == pool().uilayouts.end()) {
            if (m == "isShown" || m == "destroy" || m == "dismiss" || m == "close") return okRet(JsonVal::makeBool(false));
            return okRet(JsonVal::makeStr(""));
        }
        obj = it->second;
    }
    if (m == "getName") return okRet(JsonVal::makeStr(obj.name));
    if (m == "isShown") {
        std::lock_guard<std::mutex> lk(pool().mu);
        return okRet(JsonVal::makeBool(pool().shownLayouts.count(obj.name) > 0));
    }
    if (m == "show") {
        JsonVal args = JsonVal::makeArr();
        args.push(JsonVal::makeStr(obj.name));
        args.push(JsonVal::makeBool(a.at(0).isNull() ? obj.defaultShowBottom : a.at(0).asBool()));
        if (!a.at(1).isNull()) args.push(a.at(1)); else if (obj.hasDefaultX) args.push(JsonVal::makeInt(obj.defaultX)); else args.push(JsonVal::makeNull());
        if (!a.at(2).isNull()) args.push(a.at(2)); else if (obj.hasDefaultY) args.push(JsonVal::makeInt(obj.defaultY)); else args.push(JsonVal::makeNull());
        args.push(JsonVal::makeBool(a.at(3).isNull() ? obj.defaultShowTitle : a.at(3).asBool()));
        return invokeUi("show", args);
    }
    if (m == "destroy" || m == "dismiss" || m == "close") {
        JsonVal args = JsonVal::makeArr();
        args.push(makeHandleVal("uilayout", id));
        return invokeUi("destroy", args);
    }
    if (m == "setTitle") {
        JsonVal args = JsonVal::makeArr(); args.push(JsonVal::makeStr(obj.name)); args.push(a.at(0));
        return invokeUi("setTitleText", args);
    }
    if (m == "setTitleBackground") {
        JsonVal args = JsonVal::makeArr(); args.push(JsonVal::makeStr(obj.name)); args.push(a.at(0));
        return invokeUi("setTitleBackground", args);
    }
    if (m == "setRowVisibleByGid") {
        JsonVal args = JsonVal::makeArr(); args.push(JsonVal::makeStr(obj.name)); args.push(a.at(0)); args.push(a.at(1));
        return invokeUi("setRowVisibleByGid", args);
    }
    if (m == "setBackground" && a.size() == 1) {
        JsonVal args = JsonVal::makeArr(); args.push(JsonVal::makeStr(obj.name)); args.push(a.at(0));
        return invokeUi("setBackground", args);
    }
    // 其余方法透明代理到 ui.<method>(...)
    return invokeUi(m, a);
}

int writeJsonOut(const JsonVal& res, char** out_json, size_t* out_len) {
    std::string dumped = jsonDump(res);
    if (out_json) {
        char* p = static_cast<char*>(std::malloc(dumped.size() + 1));
        if (p) {
            std::memcpy(p, dumped.data(), dumped.size());
            p[dumped.size()] = '\0';
        }
        *out_json = p;
    }
    if (out_len) *out_len = dumped.size();
    const JsonVal* okv = res.get("ok");
    return (okv && okv->asBool()) ? 1 : 0;
}

} // namespace

void shutdownInvokeHandles() {
    pool().clearAll();
}

} // namespace ap

extern "C" {

int ap_invoke(const char* module, const char* method,
              const char* args_json, char** out_json, size_t* out_len) {
    if (out_json) *out_json = nullptr;
    if (out_len) *out_len = 0;
    if (!module || !method) return ap::writeJsonOut(ap::errRet("module/method 为空"), out_json, out_len);

    ap::JsonVal args = ap::JsonVal::makeArr();
    if (args_json && *args_json) {
        ap::JsonVal parsed;
        if (ap::jsonParse(args_json, parsed) && parsed.isArr()) {
            args = std::move(parsed);
        }
    }

    std::string mod(module);
    std::string met(method);
    ap::JsonVal res;

    if (mod == "motion")        res = ap::invokeMotion(met, args);
    else if (mod == "device")   res = ap::invokeDevice(met, args);
    else if (mod == "app")      res = ap::invokeApp(met, args);
    else if (mod == "files")    res = ap::invokeFiles(met, args);
    else if (mod == "https")    res = ap::invokeHttps(met, args);
    else if (mod == "system")   res = ap::invokeSystem(met, args);
    else if (mod == "utils")    res = ap::invokeUtils(met, args);
    else if (mod == "media")    res = ap::invokeMedia(met, args);
    else if (mod == "images")   res = ap::invokeImages(met, args);
    else if (mod == "ppocr")    res = ap::invokePpocr(met, args);
    else if (mod == "yolo")     res = ap::invokeYolo(met, args);
    else if (mod == "uiacc")    res = ap::invokeUiacc(met, args);
    else if (mod == "hud")      res = ap::invokeHud(met, args);
    else if (mod == "vdisplay") res = ap::invokeVdisplay(met, args);
    else if (mod == "ui")       res = ap::invokeUi(met, args);
    else                        res = ap::errRet("未知模块: " + mod);

    return ap::writeJsonOut(res, out_json, out_len);
}

int ap_invoke_obj(const char* kind, int64_t handle_id, const char* method,
                  const char* args_json, char** out_json, size_t* out_len) {
    if (out_json) *out_json = nullptr;
    if (out_len) *out_len = 0;
    if (!kind || !method) return ap::writeJsonOut(ap::errRet("kind/method 为空"), out_json, out_len);

    ap::JsonVal args = ap::JsonVal::makeArr();
    if (args_json && *args_json) {
        ap::JsonVal parsed;
        if (ap::jsonParse(args_json, parsed) && parsed.isArr()) {
            args = std::move(parsed);
        }
    }

    std::string k(kind);
    std::string met(method);
    ap::JsonVal res;

    if (k == "image")         res = ap::invokeImageObj(handle_id, met, args);
    else if (k == "ppocr")    res = ap::invokePpocrObj(handle_id, met, args);
    else if (k == "yolo")     res = ap::invokeYoloObj(handle_id, met, args);
    else if (k == "uiacc")    res = ap::invokeUiaccObj(handle_id, met, args);
    else if (k == "uiobj")    res = ap::invokeUiObj(handle_id, met, args);
    else if (k == "hud")      res = ap::invokeHudObj(handle_id, met, args);
    else if (k == "vdisplay") res = ap::invokeVdisplayObj(handle_id, met, args);
    else if (k == "uilayout") res = ap::invokeUiLayoutObj(handle_id, met, args);
    else                      res = ap::errRet("未知对象类型: " + k);

    return ap::writeJsonOut(res, out_json, out_len);
}

static void decryptSigBuf(const uint8_t* enc, size_t len, uint32_t key, char* out) {
    uint32_t st = key ^ 0xA5C39147u;
    for (size_t i = 0; i < len; ++i) {
        st = st * 1664525u + 1013904223u;
        uint8_t k = static_cast<uint8_t>((st >> 16) ^ (i * 31u + 0x5Au));
        out[i] = static_cast<char>(enc[i] ^ k);
    }
    out[len] = '\0';
}

static void wipeSigBuf(volatile char* buf, size_t len) {
    for (size_t i = 0; i < len; ++i) buf[i] = 0;
}

int ap_invoke_enc(const uint8_t* enc_mod_method, size_t enc_len, uint32_t key,
                  const char* args_json, char** out_json, size_t* out_len) {
    if (!enc_mod_method || enc_len == 0 || enc_len >= 127) {
        return ap::writeJsonOut(ap::errRet("enc_mod_method 非法"), out_json, out_len);
    }
    char buf[128];
    decryptSigBuf(enc_mod_method, enc_len, key, buf);
    char* dot = std::strchr(buf, '.');
    int rc = 0;
    if (!dot || dot == buf || !dot[1]) {
        rc = ap::writeJsonOut(ap::errRet("加密签名格式非法"), out_json, out_len);
    } else {
        *dot = '\0';
        rc = ap_invoke(buf, dot + 1, args_json, out_json, out_len);
    }
    wipeSigBuf(buf, sizeof(buf));
    return rc;
}

int ap_invoke_obj_enc(const char* kind, int64_t handle_id,
                      const uint8_t* enc_method, size_t enc_len, uint32_t key,
                      const char* args_json, char** out_json, size_t* out_len) {
    if (!kind || !enc_method || enc_len == 0 || enc_len >= 127) {
        return ap::writeJsonOut(ap::errRet("enc_method 非法"), out_json, out_len);
    }
    char buf[128];
    decryptSigBuf(enc_method, enc_len, key, buf);
    int rc = ap_invoke_obj(kind, handle_id, buf, args_json, out_json, out_len);
    wipeSigBuf(buf, sizeof(buf));
    return rc;
}

void ap_release_handle(const char* kind, int64_t handle_id) {
    if (!kind || handle_id <= 0) return;
    std::string k(kind);
    auto& pl = ap::pool();
    std::lock_guard<std::mutex> lk(pl.mu);
    if (k == "image") {
        auto it = pl.images.find(handle_id);
        if (it != pl.images.end()) { if (it->second) ap_img_release(it->second); pl.images.erase(it); }
    } else if (k == "ppocr") {
        auto it = pl.ppocrs.find(handle_id);
        if (it != pl.ppocrs.end()) { if (it->second) ap_ppocr_destroy(it->second); pl.ppocrs.erase(it); }
    } else if (k == "yolo") {
        auto it = pl.yolos.find(handle_id);
        if (it != pl.yolos.end()) { if (it->second) ap_yolo_destroy(it->second); pl.yolos.erase(it); }
    } else if (k == "uiacc")    { pl.uiaccs.erase(handle_id); }
    else if (k == "uiobj")      { pl.uiobjs.erase(handle_id); }
    else if (k == "hud")        { pl.huds.erase(handle_id); }
    else if (k == "vdisplay")   { pl.vdisps.erase(handle_id); }
    else if (k == "uilayout")   { pl.uilayouts.erase(handle_id); }
}

const char* ap_list_api_json(void) {
    return "[\"motion\",\"device\",\"app\",\"files\",\"https\",\"system\",\"utils\",\"media\","
           "\"images\",\"ppocr\",\"yolo\",\"uiacc\",\"hud\",\"vdisplay\",\"ui\"]";
}

} // extern "C"
