#include "uinput_driver.h"

#include <cerrno>
#include <cstring>
#include <fcntl.h>
#include <linux/input.h>
#include <linux/uinput.h>
#include <sys/ioctl.h>
#include <unistd.h>

namespace autoplay {

namespace {

struct input_event makeEv(uint16_t type, uint16_t code, int32_t value) {
    struct input_event ev = {};
    ev.type = type;
    ev.code = code;
    ev.value = value;
    return ev;
}

bool setupAbsAxisModern(int fd, uint16_t code, int32_t minVal, int32_t maxVal, int32_t resolution) {
#ifdef UI_ABS_SETUP
    struct uinput_abs_setup absSetup = {};
    absSetup.code = code;
    absSetup.absinfo.minimum = minVal;
    absSetup.absinfo.maximum = maxVal;
    absSetup.absinfo.resolution = resolution;
    return ioctl(fd, UI_ABS_SETUP, &absSetup) == 0;
#else
    (void)fd; (void)code; (void)minVal; (void)maxVal; (void)resolution;
    return false;
#endif
}

} // namespace

UinputDriver::UinputDriver() = default;

UinputDriver::~UinputDriver() {
    close();
}

bool UinputDriver::open(const TouchDeviceProfile& profile, std::string& outError) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (fd_ >= 0) {
        return true;
    }

    int fd = ::open("/dev/uinput", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) {
        outError = "打开 /dev/uinput 失败: " + std::string(std::strerror(errno));
        return false;
    }

    // 1. 声明支持的事件类型与属性（INPUT_PROP_DIRECT 标识为直接触摸屏，无鼠标指针）
    if (ioctl(fd, UI_SET_EVBIT, EV_SYN) < 0 ||
        ioctl(fd, UI_SET_EVBIT, EV_KEY) < 0 ||
        ioctl(fd, UI_SET_EVBIT, EV_ABS) < 0 ||
        ioctl(fd, UI_SET_KEYBIT, BTN_TOUCH) < 0 ||
        ioctl(fd, UI_SET_PROPBIT, INPUT_PROP_DIRECT) < 0) {
        outError = "配置 uinput 事件位失败: " + std::string(std::strerror(errno));
        ::close(fd);
        return false;
    }

    // 2. 声明 MT Protocol Type B 多指绝对轴
    const uint16_t absAxes[] = {
        ABS_MT_SLOT,
        ABS_MT_TRACKING_ID,
        ABS_MT_POSITION_X,
        ABS_MT_POSITION_Y,
        ABS_MT_TOUCH_MAJOR,
        ABS_MT_TOUCH_MINOR,
        ABS_MT_PRESSURE,
        ABS_MT_TOOL_TYPE
    };
    for (uint16_t axis : absAxes) {
        if (ioctl(fd, UI_SET_ABSBIT, axis) < 0) {
            outError = "配置 uinput ABS 轴失败: " + std::string(std::strerror(errno));
            ::close(fd);
            return false;
        }
    }

    if (!profile.phys.empty()) {
        ioctl(fd, UI_SET_PHYS, profile.phys.c_str());
    }

    // 3. 优先采用现代 UI_ABS_SETUP + UI_DEV_SETUP（可设置真实物理密度 resolution）
    bool modernOk = false;
#ifdef UI_DEV_SETUP
    if (setupAbsAxisModern(fd, ABS_MT_SLOT, 0, kMaxFingers - 1, 0) &&
        setupAbsAxisModern(fd, ABS_MT_TRACKING_ID, 0, 65535, 0) &&
        setupAbsAxisModern(fd, ABS_MT_POSITION_X, 0, profile.maxX, profile.resolutionX) &&
        setupAbsAxisModern(fd, ABS_MT_POSITION_Y, 0, profile.maxY, profile.resolutionY) &&
        setupAbsAxisModern(fd, ABS_MT_TOUCH_MAJOR, 0, profile.maxMajor, 0) &&
        setupAbsAxisModern(fd, ABS_MT_TOUCH_MINOR, 0, profile.maxMinor, 0) &&
        setupAbsAxisModern(fd, ABS_MT_PRESSURE, 0, profile.maxPressure, 0) &&
        setupAbsAxisModern(fd, ABS_MT_TOOL_TYPE, 0, MT_TOOL_MAX, 0)) {

        struct uinput_setup usetup = {};
        usetup.id.bustype = profile.busType;
        usetup.id.vendor = profile.vendorId;
        usetup.id.product = profile.productId;
        usetup.id.version = profile.version;
        std::strncpy(usetup.name, profile.name.c_str(), UINPUT_MAX_NAME_SIZE - 1);
        if (ioctl(fd, UI_DEV_SETUP, &usetup) == 0) {
            modernOk = true;
        }
    }
#endif

    // 兼容旧版内核回退 uinput_user_dev
    if (!modernOk) {
        struct uinput_user_dev udev = {};
        std::strncpy(udev.name, profile.name.c_str(), UINPUT_MAX_NAME_SIZE - 1);
        udev.id.bustype = profile.busType;
        udev.id.vendor = profile.vendorId;
        udev.id.product = profile.productId;
        udev.id.version = profile.version;

        udev.absmin[ABS_MT_SLOT] = 0;
        udev.absmax[ABS_MT_SLOT] = kMaxFingers - 1;
        udev.absmin[ABS_MT_TRACKING_ID] = 0;
        udev.absmax[ABS_MT_TRACKING_ID] = 65535;
        udev.absmin[ABS_MT_POSITION_X] = 0;
        udev.absmax[ABS_MT_POSITION_X] = profile.maxX;
        udev.absmin[ABS_MT_POSITION_Y] = 0;
        udev.absmax[ABS_MT_POSITION_Y] = profile.maxY;
        udev.absmin[ABS_MT_TOUCH_MAJOR] = 0;
        udev.absmax[ABS_MT_TOUCH_MAJOR] = profile.maxMajor;
        udev.absmin[ABS_MT_TOUCH_MINOR] = 0;
        udev.absmax[ABS_MT_TOUCH_MINOR] = profile.maxMinor;
        udev.absmin[ABS_MT_PRESSURE] = 0;
        udev.absmax[ABS_MT_PRESSURE] = profile.maxPressure;
        udev.absmin[ABS_MT_TOOL_TYPE] = 0;
        udev.absmax[ABS_MT_TOOL_TYPE] = MT_TOOL_MAX;

        if (::write(fd, &udev, sizeof(udev)) != static_cast<ssize_t>(sizeof(udev))) {
            outError = "写入 uinput_user_dev 失败: " + std::string(std::strerror(errno));
            ::close(fd);
            return false;
        }
    }

    if (ioctl(fd, UI_DEV_CREATE) < 0) {
        outError = "UI_DEV_CREATE 创建虚拟触控屏失败: " + std::string(std::strerror(errno));
        ::close(fd);
        return false;
    }

    fd_ = fd;
    profile_ = profile;
    lastSlot_ = -1;
    nextTrackingId_ = 1;
    for (int i = 0; i < kMaxFingers; ++i) {
        slots_[i] = Slot{};
    }

    // 等待 Android EventHub/InputReader 完成热插拔设备枚举挂载
    usleep(180000);
    return true;
}

void UinputDriver::close() {
    std::lock_guard<std::mutex> lock(mutex_);
    if (fd_ < 0) {
        return;
    }
    for (int i = 0; i < kMaxFingers; ++i) {
        if (slots_[i].active) {
            sendUpLocked(i, slots_[i].x, slots_[i].y);
        }
    }
    ioctl(fd_, UI_DEV_DESTROY);
    ::close(fd_);
    fd_ = -1;
    lastSlot_ = -1;
}

bool UinputDriver::sendDown(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) {
    if (fingerId < 0 || fingerId >= kMaxFingers) return false;
    std::lock_guard<std::mutex> lock(mutex_);
    if (fd_ < 0) return false;

    if (slots_[fingerId].active) {
        sendUpLocked(fingerId, slots_[fingerId].x, slots_[fingerId].y);
    }

    bool firstFinger = (countActiveLocked() == 0);
    int32_t tid = nextTrackingId_++;
    if (nextTrackingId_ > 65530) nextTrackingId_ = 1;

    slots_[fingerId].active = true;
    slots_[fingerId].trackingId = tid;
    slots_[fingerId].x = rawX;
    slots_[fingerId].y = rawY;

    struct input_event evs[12];
    size_t n = 0;

    if (lastSlot_ != fingerId) {
        evs[n++] = makeEv(EV_ABS, ABS_MT_SLOT, fingerId);
        lastSlot_ = fingerId;
    }
    evs[n++] = makeEv(EV_ABS, ABS_MT_TRACKING_ID, tid);
    evs[n++] = makeEv(EV_ABS, ABS_MT_TOOL_TYPE, MT_TOOL_FINGER);
    evs[n++] = makeEv(EV_ABS, ABS_MT_POSITION_X, rawX);
    evs[n++] = makeEv(EV_ABS, ABS_MT_POSITION_Y, rawY);
    evs[n++] = makeEv(EV_ABS, ABS_MT_TOUCH_MAJOR, major);
    evs[n++] = makeEv(EV_ABS, ABS_MT_TOUCH_MINOR, minor);
    evs[n++] = makeEv(EV_ABS, ABS_MT_PRESSURE, pressure);
    if (firstFinger) {
        evs[n++] = makeEv(EV_KEY, BTN_TOUCH, 1);
    }
    evs[n++] = makeEv(EV_SYN, SYN_REPORT, 0);

    return writeFrame(evs, n);
}

bool UinputDriver::sendMove(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) {
    if (fingerId < 0 || fingerId >= kMaxFingers) return false;
    std::lock_guard<std::mutex> lock(mutex_);
    if (fd_ < 0 || !slots_[fingerId].active) return false;

    slots_[fingerId].x = rawX;
    slots_[fingerId].y = rawY;

    struct input_event evs[8];
    size_t n = 0;

    if (lastSlot_ != fingerId) {
        evs[n++] = makeEv(EV_ABS, ABS_MT_SLOT, fingerId);
        lastSlot_ = fingerId;
    }
    evs[n++] = makeEv(EV_ABS, ABS_MT_POSITION_X, rawX);
    evs[n++] = makeEv(EV_ABS, ABS_MT_POSITION_Y, rawY);
    evs[n++] = makeEv(EV_ABS, ABS_MT_TOUCH_MAJOR, major);
    evs[n++] = makeEv(EV_ABS, ABS_MT_TOUCH_MINOR, minor);
    evs[n++] = makeEv(EV_ABS, ABS_MT_PRESSURE, pressure);
    evs[n++] = makeEv(EV_SYN, SYN_REPORT, 0);

    return writeFrame(evs, n);
}

bool UinputDriver::sendUp(int fingerId, int32_t rawX, int32_t rawY) {
    if (fingerId < 0 || fingerId >= kMaxFingers) return false;
    std::lock_guard<std::mutex> lock(mutex_);
    if (fd_ < 0) return false;
    return sendUpLocked(fingerId, rawX, rawY);
}

void UinputDriver::releaseAll() {
    std::lock_guard<std::mutex> lock(mutex_);
    if (fd_ < 0) return;
    for (int i = 0; i < kMaxFingers; ++i) {
        if (slots_[i].active) {
            sendUpLocked(i, slots_[i].x, slots_[i].y);
        }
    }
}

bool UinputDriver::sendUpLocked(int fingerId, int32_t rawX, int32_t rawY) {
    if (!slots_[fingerId].active) {
        return false;
    }
    slots_[fingerId].active = false;
    slots_[fingerId].trackingId = -1;
    slots_[fingerId].x = rawX;
    slots_[fingerId].y = rawY;

    bool lastFinger = (countActiveLocked() == 0);

    struct input_event evs[6];
    size_t n = 0;

    if (lastSlot_ != fingerId) {
        evs[n++] = makeEv(EV_ABS, ABS_MT_SLOT, fingerId);
        lastSlot_ = fingerId;
    }
    evs[n++] = makeEv(EV_ABS, ABS_MT_TRACKING_ID, -1);
    if (lastFinger) {
        evs[n++] = makeEv(EV_KEY, BTN_TOUCH, 0);
    }
    evs[n++] = makeEv(EV_SYN, SYN_REPORT, 0);

    return writeFrame(evs, n);
}

bool UinputDriver::writeFrame(const struct input_event* events, size_t count) {
    const char* ptr = reinterpret_cast<const char*>(events);
    size_t total = count * sizeof(struct input_event);
    size_t written = 0;
    while (written < total) {
        ssize_t n = ::write(fd_, ptr + written, total - written);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        written += static_cast<size_t>(n);
    }
    return true;
}

int UinputDriver::countActiveLocked() const {
    int c = 0;
    for (int i = 0; i < kMaxFingers; ++i) {
        if (slots_[i].active) ++c;
    }
    return c;
}

} // namespace autoplay
