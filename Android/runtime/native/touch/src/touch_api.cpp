#include "autoplay_touch.h"
#include "device_profile.h"
#include "human_motion.h"
#include "uhid_driver.h"
#include "uinput_driver.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <memory>
#include <mutex>
#include <string>
#include <unistd.h>

namespace {

using namespace autoplay;

struct DriverSlot {
    std::unique_ptr<ITouchDriver> driver;
    TouchDeviceProfile profile;
};

struct TouchEngineState;
std::atomic<bool> gStateAlive{false};

struct TouchEngineState {
    std::mutex apiMutex;
    DriverSlot uinputSlot;
    DriverSlot uhidSlot;
    int defaultBackend = 0; // 最近初始化的后端 (1=UINPUT, 2=UHID)
    int screenW = 0;
    int screenH = 0;
    int rotation = 0;
    std::string lastError;

    TouchEngineState() {
        gStateAlive.store(true);
    }

    ~TouchEngineState() {
        gStateAlive.store(false);
        std::lock_guard<std::mutex> lock(apiMutex);
        if (uinputSlot.driver) {
            uinputSlot.driver->close();
            uinputSlot.driver.reset();
        }
        if (uhidSlot.driver) {
            uhidSlot.driver->close();
            uhidSlot.driver.reset();
        }
        defaultBackend = 0;
    }
};

TouchEngineState& state() {
    static TouchEngineState s;
    return s;
}

HumanMotionModel& motionModel() {
    static HumanMotionModel m;
    return m;
}

void setError(const std::string& msg) {
    state().lastError = msg;
}

void ensureDisplaySizeLocked(TouchEngineState& st) {
    if (st.screenW > 0 && st.screenH > 0) {
        return;
    }
    int pw = 0, ph = 0;
    if (probeScreenSize(pw, ph)) {
        st.screenW = pw;
        st.screenH = ph;
    } else {
        st.screenW = 1080;
        st.screenH = 2400;
    }
}

bool openSlotLocked(
        TouchEngineState& st,
        bool useUhid,
        const char* customName,
        uint16_t vendorId,
        uint16_t productId,
        std::string& outErr
) {
    DriverSlot& slot = useUhid ? st.uhidSlot : st.uinputSlot;
    if (slot.driver) {
        return true;
    }
    ensureDisplaySizeLocked(st);
    TouchDeviceProfile prof = probeDeviceProfile(useUhid, customName, vendorId, productId);
    std::unique_ptr<ITouchDriver> drv = useUhid
            ? std::unique_ptr<ITouchDriver>(new UhidDriver())
            : std::unique_ptr<ITouchDriver>(new UinputDriver());
    if (!drv->open(prof, outErr)) {
        return false;
    }
    slot.profile = prof;
    slot.driver = std::move(drv);
    return true;
}

/**
 * 获取对应后端驱动指针（若未初始化则按需自动懒加载初始化，支持 uinput 与 uhid 同时共存！）
 */
ITouchDriver* resolveDriver(int backend, int32_t& outMaxX, int32_t& outMaxY) {
    auto& st = state();
    std::lock_guard<std::mutex> lock(st.apiMutex);

    int target = backend;
    if (target == AP_TOUCH_BACKEND_AUTO) {
        if (st.defaultBackend == AP_TOUCH_BACKEND_UINPUT && st.uinputSlot.driver) {
            target = AP_TOUCH_BACKEND_UINPUT;
        } else if (st.defaultBackend == AP_TOUCH_BACKEND_UHID && st.uhidSlot.driver) {
            target = AP_TOUCH_BACKEND_UHID;
        }
    }

    std::string err1, err2;
    if (target == AP_TOUCH_BACKEND_UINPUT) {
        if (!openSlotLocked(st, false, nullptr, 0, 0, err1)) {
            st.lastError = err1;
            return nullptr;
        }
        outMaxX = st.uinputSlot.profile.maxX;
        outMaxY = st.uinputSlot.profile.maxY;
        return st.uinputSlot.driver.get();
    }

    if (target == AP_TOUCH_BACKEND_UHID) {
        if (!openSlotLocked(st, true, nullptr, 0, 0, err1)) {
            st.lastError = err1;
            return nullptr;
        }
        outMaxX = st.uhidSlot.profile.maxX;
        outMaxY = st.uhidSlot.profile.maxY;
        return st.uhidSlot.driver.get();
    }

    // AUTO：优先 UHID，不可用则回退 UINPUT
    if (openSlotLocked(st, true, nullptr, 0, 0, err1)) {
        st.defaultBackend = AP_TOUCH_BACKEND_UHID;
        outMaxX = st.uhidSlot.profile.maxX;
        outMaxY = st.uhidSlot.profile.maxY;
        return st.uhidSlot.driver.get();
    }
    if (openSlotLocked(st, false, nullptr, 0, 0, err2)) {
        st.defaultBackend = AP_TOUCH_BACKEND_UINPUT;
        outMaxX = st.uinputSlot.profile.maxX;
        outMaxY = st.uinputSlot.profile.maxY;
        return st.uinputSlot.driver.get();
    }
    st.lastError = "UHID 失败(" + err1 + "); UINPUT 失败(" + err2 + ")";
    return nullptr;
}

void mapToRaw(double lx, double ly, int32_t maxX, int32_t maxY, int32_t& outRawX, int32_t& outRawY) {
    int sw, sh, rot;
    {
        auto& st = state();
        std::lock_guard<std::mutex> lock(st.apiMutex);
        ensureDisplaySizeLocked(st);
        sw = st.screenW;
        sh = st.screenH;
        rot = st.rotation;
    }

    double nx = 0.0, ny = 0.0;
    int natW = 1, natH = 1;
    HumanMotionModel::mapLogicalToNatural(lx, ly, sw, sh, rot, nx, ny, natW, natH);

    double scaleX = (natW > 1) ? (static_cast<double>(maxX) / static_cast<double>(natW - 1)) : 1.0;
    double scaleY = (natH > 1) ? (static_cast<double>(maxY) / static_cast<double>(natH - 1)) : 1.0;

    int32_t rx = static_cast<int32_t>(std::lround(nx * scaleX));
    int32_t ry = static_cast<int32_t>(std::lround(ny * scaleY));
    outRawX = std::max(0, std::min(maxX, rx));
    outRawY = std::max(0, std::min(maxY, ry));
}

int64_t nowUs() {
    auto now = std::chrono::steady_clock::now().time_since_epoch();
    return std::chrono::duration_cast<std::chrono::microseconds>(now).count();
}

void sleepUntilUs(int64_t targetUs) {
    int64_t diff = targetUs - nowUs();
    if (diff > 500) {
        usleep(static_cast<useconds_t>(diff));
    }
}

int playSampleSequence(int backend, const std::vector<TouchPointSample>& seq, int fingerId) {
    if (seq.empty()) return -1;
    if (fingerId < 0 || fingerId > 9) {
        setError("finger_id 必须在 0..9 之间");
        return -2;
    }

    int32_t maxX = 32767, maxY = 32767;
    ITouchDriver* drv = resolveDriver(backend, maxX, maxY);
    if (!drv) {
        return -1;
    }

    int64_t t0 = nowUs();
    int32_t rx = 0, ry = 0;

    mapToRaw(seq.front().x, seq.front().y, maxX, maxY, rx, ry);
    if (!drv->sendDown(fingerId, rx, ry, seq.front().major, seq.front().minor, seq.front().pressure)) {
        setError("发送按下事件失败");
        return -3;
    }

    for (size_t i = 1; i < seq.size(); ++i) {
        sleepUntilUs(t0 + seq[i].offsetUs);
        mapToRaw(seq[i].x, seq[i].y, maxX, maxY, rx, ry);
        drv->sendMove(fingerId, rx, ry, seq[i].major, seq[i].minor, seq[i].pressure);
    }

    mapToRaw(seq.back().x, seq.back().y, maxX, maxY, rx, ry);
    if (!drv->sendUp(fingerId, rx, ry)) {
        setError("发送抬起事件失败");
        return -4;
    }
    return 0;
}

} // namespace

extern "C" {

AP_TOUCH_API int ap_touch_init(int backend, int screen_w, int screen_h, int rotation) {
    return ap_touch_init_ex(backend, screen_w, screen_h, rotation, nullptr, 0, 0);
}

AP_TOUCH_API int ap_touch_init_ex(
        int backend,
        int screen_w,
        int screen_h,
        int rotation,
        const char* custom_name,
        uint16_t vendor_id,
        uint16_t product_id
) {
    auto& st = state();
    std::lock_guard<std::mutex> lock(st.apiMutex);

    if (screen_w > 0) st.screenW = screen_w;
    if (screen_h > 0) st.screenH = screen_h;
    st.rotation = rotation;
    ensureDisplaySizeLocked(st);

    std::string err1, err2;
    if (backend == AP_TOUCH_BACKEND_UHID) {
        if (st.uhidSlot.driver) {
            st.uhidSlot.driver->close();
            st.uhidSlot.driver.reset();
        }
        if (openSlotLocked(st, true, custom_name, vendor_id, product_id, err1)) {
            st.defaultBackend = AP_TOUCH_BACKEND_UHID;
            st.lastError.clear();
            return 0;
        }
        st.lastError = err1;
        return -1;
    }

    if (backend == AP_TOUCH_BACKEND_UINPUT) {
        if (st.uinputSlot.driver) {
            st.uinputSlot.driver->close();
            st.uinputSlot.driver.reset();
        }
        if (openSlotLocked(st, false, custom_name, vendor_id, product_id, err1)) {
            st.defaultBackend = AP_TOUCH_BACKEND_UINPUT;
            st.lastError.clear();
            return 0;
        }
        st.lastError = err1;
        return -1;
    }

    // AUTO：优先 UHID，不可用回退 UINPUT
    if (openSlotLocked(st, true, custom_name, vendor_id, product_id, err1)) {
        st.defaultBackend = AP_TOUCH_BACKEND_UHID;
        st.lastError.clear();
        return 0;
    }
    if (openSlotLocked(st, false, custom_name, vendor_id, product_id, err2)) {
        st.defaultBackend = AP_TOUCH_BACKEND_UINPUT;
        st.lastError.clear();
        return 0;
    }
    st.lastError = "UHID 失败(" + err1 + "); UINPUT 失败(" + err2 + ")";
    return -1;
}

AP_TOUCH_API void ap_touch_destroy_backend(int backend) {
    if (!gStateAlive.load()) {
        return;
    }
    auto& st = state();
    std::lock_guard<std::mutex> lock(st.apiMutex);
    if (backend == 0 || backend == AP_TOUCH_BACKEND_UINPUT) {
        if (st.uinputSlot.driver) {
            st.uinputSlot.driver->close();
            st.uinputSlot.driver.reset();
        }
        if (st.defaultBackend == AP_TOUCH_BACKEND_UINPUT) {
            st.defaultBackend = st.uhidSlot.driver ? AP_TOUCH_BACKEND_UHID : 0;
        }
    }
    if (backend == 0 || backend == AP_TOUCH_BACKEND_UHID) {
        if (st.uhidSlot.driver) {
            st.uhidSlot.driver->close();
            st.uhidSlot.driver.reset();
        }
        if (st.defaultBackend == AP_TOUCH_BACKEND_UHID) {
            st.defaultBackend = st.uinputSlot.driver ? AP_TOUCH_BACKEND_UINPUT : 0;
        }
    }
}

AP_TOUCH_API void ap_touch_destroy(void) {
    ap_touch_destroy_backend(0);
}

AP_TOUCH_API void ap_touch_set_display(int screen_w, int screen_h, int rotation) {
    auto& st = state();
    std::lock_guard<std::mutex> lock(st.apiMutex);
    if (screen_w > 0) st.screenW = screen_w;
    if (screen_h > 0) st.screenH = screen_h;
    st.rotation = rotation;
}

AP_TOUCH_API int ap_touch_get_backend(void) {
    auto& st = state();
    std::lock_guard<std::mutex> lock(st.apiMutex);
    return st.defaultBackend;
}

AP_TOUCH_API const char* ap_touch_last_error(void) {
    return state().lastError.c_str();
}

/* ==================== 按后端独立调用接口 ==================== */

AP_TOUCH_API int ap_touch_down_ex(int backend, int x, int y, int finger_id) {
    if (finger_id < 0 || finger_id > 9) {
        setError("finger_id 必须在 0..9 之间");
        return -2;
    }
    int32_t maxX = 32767, maxY = 32767;
    ITouchDriver* drv = resolveDriver(backend, maxX, maxY);
    if (!drv) return -1;

    double fx = static_cast<double>(x);
    double fy = static_cast<double>(y);
    int major = 40, minor = 32, pressure = 128;
    {
        std::lock_guard<std::mutex> lock(state().apiMutex);
        motionModel().applySubpixelJitter(fx, fy, 0.35);
        motionModel().sampleFingerPhysics(0.1, major, minor, pressure);
    }
    int32_t rx = 0, ry = 0;
    mapToRaw(fx, fy, maxX, maxY, rx, ry);
    return drv->sendDown(finger_id, rx, ry, major, minor, pressure) ? 0 : -3;
}

AP_TOUCH_API int ap_touch_move_ex(int backend, int x, int y, int finger_id) {
    if (finger_id < 0 || finger_id > 9) {
        setError("finger_id 必须在 0..9 之间");
        return -2;
    }
    int32_t maxX = 32767, maxY = 32767;
    ITouchDriver* drv = resolveDriver(backend, maxX, maxY);
    if (!drv) return -1;

    double fx = static_cast<double>(x);
    double fy = static_cast<double>(y);
    int major = 44, minor = 36, pressure = 135;
    {
        std::lock_guard<std::mutex> lock(state().apiMutex);
        motionModel().applySubpixelJitter(fx, fy, 0.25);
        motionModel().sampleFingerPhysics(0.5, major, minor, pressure);
    }
    int32_t rx = 0, ry = 0;
    mapToRaw(fx, fy, maxX, maxY, rx, ry);
    return drv->sendMove(finger_id, rx, ry, major, minor, pressure) ? 0 : -3;
}

AP_TOUCH_API int ap_touch_up_ex(int backend, int x, int y, int finger_id) {
    if (finger_id < 0 || finger_id > 9) {
        setError("finger_id 必须在 0..9 之间");
        return -2;
    }
    int32_t maxX = 32767, maxY = 32767;
    ITouchDriver* drv = resolveDriver(backend, maxX, maxY);
    if (!drv) return -1;

    int32_t rx = 0, ry = 0;
    mapToRaw(static_cast<double>(x), static_cast<double>(y), maxX, maxY, rx, ry);
    return drv->sendUp(finger_id, rx, ry) ? 0 : -3;
}

AP_TOUCH_API int ap_touch_release_all_ex(int backend) {
    auto& st = state();
    ITouchDriver* uinputDrv = nullptr;
    ITouchDriver* uhidDrv = nullptr;
    {
        std::lock_guard<std::mutex> lock(st.apiMutex);
        if (backend == 0 || backend == AP_TOUCH_BACKEND_UINPUT) {
            uinputDrv = st.uinputSlot.driver.get();
        }
        if (backend == 0 || backend == AP_TOUCH_BACKEND_UHID) {
            uhidDrv = st.uhidSlot.driver.get();
        }
    }
    if (uinputDrv) uinputDrv->releaseAll();
    if (uhidDrv) uhidDrv->releaseAll();
    return 0;
}

AP_TOUCH_API int ap_touch_click_ex(int backend, int x, int y, int finger_id) {
    std::vector<TouchPointSample> seq;
    {
        std::lock_guard<std::mutex> lock(state().apiMutex);
        seq = motionModel().generateClick(x, y);
    }
    return playSampleSequence(backend, seq, finger_id);
}

AP_TOUCH_API int ap_touch_long_click_ex(int backend, int x, int y, int duration_ms, int finger_id) {
    std::vector<TouchPointSample> seq;
    {
        std::lock_guard<std::mutex> lock(state().apiMutex);
        seq = motionModel().generateLongClick(x, y, duration_ms);
    }
    return playSampleSequence(backend, seq, finger_id);
}

AP_TOUCH_API int ap_touch_swipe_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id) {
    std::vector<TouchPointSample> seq;
    {
        std::lock_guard<std::mutex> lock(state().apiMutex);
        seq = motionModel().generateLinearSwipe(x1, y1, x2, y2, duration_ms);
    }
    return playSampleSequence(backend, seq, finger_id);
}

AP_TOUCH_API int ap_touch_swipe_bezier_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id) {
    std::vector<TouchPointSample> seq;
    {
        std::lock_guard<std::mutex> lock(state().apiMutex);
        seq = motionModel().generateBezierSwipe(x1, y1, x2, y2, duration_ms);
    }
    return playSampleSequence(backend, seq, finger_id);
}

/* ==================== 兼容默认后端简化接口 ==================== */

AP_TOUCH_API int ap_touch_down(int x, int y, int finger_id) {
    return ap_touch_down_ex(AP_TOUCH_BACKEND_AUTO, x, y, finger_id);
}
AP_TOUCH_API int ap_touch_move(int x, int y, int finger_id) {
    return ap_touch_move_ex(AP_TOUCH_BACKEND_AUTO, x, y, finger_id);
}
AP_TOUCH_API int ap_touch_up(int x, int y, int finger_id) {
    return ap_touch_up_ex(AP_TOUCH_BACKEND_AUTO, x, y, finger_id);
}
AP_TOUCH_API int ap_touch_release_all(void) {
    return ap_touch_release_all_ex(0);
}
AP_TOUCH_API int ap_touch_click(int x, int y, int finger_id) {
    return ap_touch_click_ex(AP_TOUCH_BACKEND_AUTO, x, y, finger_id);
}
AP_TOUCH_API int ap_touch_long_click(int x, int y, int duration_ms, int finger_id) {
    return ap_touch_long_click_ex(AP_TOUCH_BACKEND_AUTO, x, y, duration_ms, finger_id);
}
AP_TOUCH_API int ap_touch_swipe(int x1, int y1, int x2, int y2, int duration_ms, int finger_id) {
    return ap_touch_swipe_ex(AP_TOUCH_BACKEND_AUTO, x1, y1, x2, y2, duration_ms, finger_id);
}
AP_TOUCH_API int ap_touch_swipe_bezier(int x1, int y1, int x2, int y2, int duration_ms, int finger_id) {
    return ap_touch_swipe_bezier_ex(AP_TOUCH_BACKEND_AUTO, x1, y1, x2, y2, duration_ms, finger_id);
}

} // extern "C"
