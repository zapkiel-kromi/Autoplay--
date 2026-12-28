#include "uhid_driver.h"

#include <cerrno>
#include <chrono>
#include <cstring>
#include <fcntl.h>
#include <linux/uhid.h>
#include <poll.h>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>

namespace autoplay {

namespace {

bool kernelHasHidMultitouch() {
    struct stat st = {};
    return stat("/sys/bus/hid/drivers/hid-multitouch", &st) == 0;
}

int64_t steadyNowUs() {
    auto now = std::chrono::steady_clock::now().time_since_epoch();
    return std::chrono::duration_cast<std::chrono::microseconds>(now).count();
}

/**
 * 单指精简 Digitizer HID 描述符（专用于未编译 hid-multitouch、仅含 hid-generic 的精简内核）：
 *  Report ID 1 (7 bytes):
 *    [0] Report ID = 1
 *    [1] bit0=TipSwitch, bit1=InRange
 *    [2..3] X (uint16 LE, 0..32767)
 *    [4..5] Y (uint16 LE, 0..32767)
 *    [6] Tip Pressure (uint8, 0..255)
 */
std::vector<uint8_t> buildSingleTouchHidDescriptor() {
    return {
        0x05, 0x0D,             // Usage Page (Digitizer)
        0x09, 0x04,             // Usage (Touch Screen)
        0xA1, 0x01,             // Collection (Application)
        0x85, 0x01,             //   Report ID (1)
        0x09, 0x22,             //   Usage (Finger)
        0xA1, 0x02,             //   Collection (Logical)
        0x09, 0x42,             //     Usage (Tip Switch)
        0x09, 0x32,             //     Usage (In Range)
        0x15, 0x00,             //     Logical Minimum (0)
        0x25, 0x01,             //     Logical Maximum (1)
        0x75, 0x01,             //     Report Size (1)
        0x95, 0x02,             //     Report Count (2)
        0x81, 0x02,             //     Input (Data, Var, Abs)
        0x75, 0x06,             //     Report Size (6)
        0x95, 0x01,             //     Report Count (1)
        0x81, 0x03,             //     Input (Const, Var, Abs)
        0x05, 0x01,             //     Usage Page (Generic Desktop)
        0x09, 0x30,             //     Usage (X)
        0x09, 0x31,             //     Usage (Y)
        0x15, 0x00,             //     Logical Minimum (0)
        0x26, 0xFF, 0x7F,       //     Logical Maximum (32767)
        0x75, 0x10,             //     Report Size (16)
        0x95, 0x02,             //     Report Count (2)
        0x81, 0x02,             //     Input (Data, Var, Abs)
        0x05, 0x0D,             //     Usage Page (Digitizer)
        0x09, 0x30,             //     Usage (Tip Pressure)
        0x15, 0x00,             //     Logical Minimum (0)
        0x26, 0xFF, 0x00,       //     Logical Maximum (255)
        0x75, 0x08,             //     Report Size (8)
        0x95, 0x01,             //     Report Count (1)
        0x81, 0x02,             //     Input (Data, Var, Abs)
        0xC0,                   //   End Collection (Logical)
        0xC0,                   // End Collection (Application)
    };
}

/**
 * 构造符合 USB HID 1.11 与 Linux hid-multitouch 规范的多点触控屏 Report Descriptor：
 *  - Report ID 1 (Input, 94 bytes):
 *      10 x Finger Collection (每指 9 bytes):
 *        [0] bit0=TipSwitch, bit1=InRange, bit2..7=padding
 *        [1] Contact Identifier (0..255)
 *        [2..3] X (uint16 LE, 0..32767)
 *        [4..5] Y (uint16 LE, 0..32767)
 *        [6] Tip Pressure (uint8, 0..255)
 *        [7] Width / Touch Major (uint8, 0..255)
 *        [8] Height / Touch Minor (uint8, 0..255)
 *      [91..92] Scan Time (uint16 LE, 100us 递增计数)
 *      [93]     Contact Count (uint8, 0..10)
 *  - Report ID 2 (Feature, 2 bytes):
 *      [0] Report ID = 2
 *      [1] Contact Count Maximum = 10
 */
std::vector<uint8_t> buildMultiTouchHidDescriptor(int maxContacts) {
    std::vector<uint8_t> r;
    auto push = [&](std::initializer_list<uint8_t> bytes) {
        r.insert(r.end(), bytes.begin(), bytes.end());
    };

    // Usage Page (Digitizers), Usage (Touch Screen), Collection (Application)
    push({
        0x05, 0x0D,       // Usage Page (Digitizer)
        0x09, 0x04,       // Usage (Touch Screen)
        0xA1, 0x01,       // Collection (Application)
        0x85, 0x01,       //   Report ID (1)
    });

    // 10 个并行 Finger Logical Collection（每次循环开头显式复位 Global Physical/Unit 状态）
    for (int i = 0; i < maxContacts; ++i) {
        push({
            0x35, 0x00,             // Physical Minimum (0)
            0x45, 0x00,             // Physical Maximum (0)
            0x55, 0x00,             // Unit Exponent (0)
            0x65, 0x00,             // Unit (None)
            0x05, 0x0D,             // Usage Page (Digitizer)
            0x09, 0x22,             // Usage (Finger)
            0xA1, 0x02,             // Collection (Logical)
            0x09, 0x42,             //   Usage (Tip Switch)
            0x09, 0x32,             //   Usage (In Range)
            0x15, 0x00,             //   Logical Minimum (0)
            0x25, 0x01,             //   Logical Maximum (1)
            0x75, 0x01,             //   Report Size (1)
            0x95, 0x02,             //   Report Count (2)
            0x81, 0x02,             //   Input (Data, Var, Abs)
            0x75, 0x06,             //   Report Size (6) - 填充至 1 字节
            0x95, 0x01,             //   Report Count (1)
            0x81, 0x03,             //   Input (Const, Var, Abs)
            0x09, 0x51,             //   Usage (Contact Identifier)
            0x26, 0xFF, 0x00,       //   Logical Maximum (255)
            0x75, 0x08,             //   Report Size (8)
            0x95, 0x01,             //   Report Count (1)
            0x81, 0x02,             //   Input (Data, Var, Abs)
            0x05, 0x01,             //   Usage Page (Generic Desktop)
            0x09, 0x30,             //   Usage (X)
            0x15, 0x00,             //   Logical Minimum (0)
            0x26, 0xFF, 0x7F,       //   Logical Maximum (32767)
            0x35, 0x00,             //   Physical Minimum (0)
            0x46, 0x90, 0x1A,       //   Physical Maximum (6800 = 68.00 mm)
            0x55, 0x0E,             //   Unit Exponent (-2)
            0x65, 0x11,             //   Unit (SI Linear: cm)
            0x75, 0x10,             //   Report Size (16)
            0x95, 0x01,             //   Report Count (1)
            0x81, 0x02,             //   Input (Data, Var, Abs)
            0x09, 0x31,             //   Usage (Y)
            0x46, 0xD0, 0x39,       //   Physical Maximum (14800 = 148.00 mm)
            0x81, 0x02,             //   Input (Data, Var, Abs)
            0x35, 0x00,             //   Physical Minimum (0) - 立刻复位避免污染后续字段
            0x45, 0x00,             //   Physical Maximum (0)
            0x55, 0x00,             //   Unit Exponent (0)
            0x65, 0x00,             //   Unit (None)
            0x05, 0x0D,             //   Usage Page (Digitizer)
            0x09, 0x30,             //   Usage (Tip Pressure)
            0x15, 0x00,             //   Logical Minimum (0)
            0x26, 0xFF, 0x00,       //   Logical Maximum (255)
            0x75, 0x08,             //   Report Size (8)
            0x95, 0x01,             //   Report Count (1)
            0x81, 0x02,             //   Input (Data, Var, Abs)
            0x09, 0x48,             //   Usage (Width)
            0x09, 0x49,             //   Usage (Height)
            0x95, 0x02,             //   Report Count (2)
            0x81, 0x02,             //   Input (Data, Var, Abs)
            0xC0,                   // End Collection (Logical)
        });
    }

    // 帧尾：Scan Time + Contact Count + Feature Report (Contact Count Maximum)
    push({
        0x05, 0x0D,                         // Usage Page (Digitizer)
        0x09, 0x56,                         // Usage (Scan Time)
        0x55, 0x0C,                         // Unit Exponent (-4 => 100us)
        0x66, 0x01, 0x10,                   // Unit (Seconds)
        0x15, 0x00,                         // Logical Minimum (0)
        0x27, 0xFF, 0xFF, 0x00, 0x00,       // Logical Maximum (65535)
        0x75, 0x10,                         // Report Size (16)
        0x95, 0x01,                         // Report Count (1)
        0x81, 0x02,                         // Input (Data, Var, Abs)

        0x09, 0x54,                         // Usage (Contact Count)
        0x55, 0x00,                         // Unit Exponent (0)
        0x65, 0x00,                         // Unit (None)
        0x15, 0x00,                         // Logical Minimum (0)
        0x25, static_cast<uint8_t>(maxContacts), // Logical Maximum (10)
        0x75, 0x08,                         // Report Size (8)
        0x95, 0x01,                         // Report Count (1)
        0x81, 0x02,                         // Input (Data, Var, Abs)

        // Feature Report ID 2: Contact Count Maximum
        0x85, 0x02,                         // Report ID (2)
        0x09, 0x55,                         // Usage (Contact Count Maximum)
        0x15, 0x00,                         // Logical Minimum (0)
        0x25, static_cast<uint8_t>(maxContacts),
        0x75, 0x08,                         // Report Size (8)
        0x95, 0x01,                         // Report Count (1)
        0xB1, 0x02,                         // Feature (Data, Var, Abs)

        0xC0,                               // End Collection (Application)
    });

    return r;
}

} // namespace

UhidDriver::UhidDriver() = default;

UhidDriver::~UhidDriver() {
    close();
}

bool UhidDriver::open(const TouchDeviceProfile& profile, std::string& outError) {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (fd_ >= 0) {
        return true;
    }

    int fd = ::open("/dev/uhid", O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        outError = "打开 /dev/uhid 失败: " + std::string(std::strerror(errno));
        return false;
    }

    multiTouchMode_ = kernelHasHidMultitouch();
    std::vector<uint8_t> rdesc = multiTouchMode_
            ? buildMultiTouchHidDescriptor(kMaxFingers)
            : buildSingleTouchHidDescriptor();
    if (rdesc.size() > HID_MAX_DESCRIPTOR_SIZE) {
        outError = "HID 描述符超出最大长度限制";
        ::close(fd);
        return false;
    }

    struct uhid_event ev = {};
    ev.type = UHID_CREATE2;
    std::strncpy(reinterpret_cast<char*>(ev.u.create2.name), profile.name.c_str(), sizeof(ev.u.create2.name) - 1);
    std::strncpy(reinterpret_cast<char*>(ev.u.create2.phys), profile.phys.c_str(), sizeof(ev.u.create2.phys) - 1);
    std::strncpy(reinterpret_cast<char*>(ev.u.create2.uniq), profile.uniq.c_str(), sizeof(ev.u.create2.uniq) - 1);
    ev.u.create2.rd_size = static_cast<uint16_t>(rdesc.size());
    // 使用 BUS_I2C (0x18) 让 Android EventHub 识别为内置主屏触摸屏而非外接 USB 设备 (避免 EXTERNAL 标记)
    ev.u.create2.bus = BUS_I2C;
    ev.u.create2.vendor = profile.vendorId;
    ev.u.create2.product = profile.productId;
    ev.u.create2.version = profile.version;
    ev.u.create2.country = 0;
    std::memcpy(ev.u.create2.rd_data, rdesc.data(), rdesc.size());

    fd_ = fd;
    startTimeUs_ = steadyNowUs();
    kernelStarted_.store(false);
    running_.store(true);
    for (int i = 0; i < kMaxFingers; ++i) {
        fingers_[i] = FingerState{};
    }

    // 先启动后台应答线程，再发 UHID_CREATE2，确保第一时间响应内核的 UHID_GET_REPORT
    eventThread_ = std::thread(&UhidDriver::eventLoop, this);

    if (!writeUhidEvent(&ev, sizeof(ev))) {
        outError = "发送 UHID_CREATE2 失败: " + std::string(std::strerror(errno));
        running_.store(false);
        ::close(fd_);
        fd_ = -1;
        if (eventThread_.joinable()) {
            eventThread_.join();
        }
        return false;
    }

    // 等待内核 hid-multitouch 完成探测及 Android InputReader 挂载（最多 500ms）
    for (int i = 0; i < 25; ++i) {
        if (kernelStarted_.load()) {
            break;
        }
        usleep(20000);
    }
    // 再给 EventHub/InputReader 留出短时间完成设备注册
    usleep(180000);
    return true;
}

void UhidDriver::close() {
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (fd_ < 0) {
            return;
        }
        // 释放所有残留手指
        for (int i = 0; i < kMaxFingers; ++i) {
            if (fingers_[i].active) {
                sendReportLocked(i);
                fingers_[i].active = false;
            }
        }
        struct uhid_event ev = {};
        ev.type = UHID_DESTROY;
        writeUhidEvent(&ev, sizeof(ev));
        running_.store(false);
    }

    if (eventThread_.joinable()) {
        eventThread_.join();
    }

    std::lock_guard<std::mutex> lock(stateMutex_);
    if (fd_ >= 0) {
        ::close(fd_);
        fd_ = -1;
    }
}

void UhidDriver::eventLoop() {
    while (running_.load()) {
        struct pollfd pfd = {};
        pfd.fd = fd_;
        pfd.events = POLLIN;
        int ret = poll(&pfd, 1, 50);
        if (ret <= 0) {
            continue;
        }

        struct uhid_event ev = {};
        ssize_t n = ::read(fd_, &ev, sizeof(ev));
        if (n <= 0) {
            if (errno == EINTR || errno == EAGAIN) continue;
            break;
        }

        switch (ev.type) {
            case UHID_START:
            case UHID_OPEN:
                kernelStarted_.store(true);
                break;

            case UHID_GET_REPORT: {
                // 内核 hid-multitouch 读取 Feature Report (ID=2: Contact Count Maximum = 10)
                struct uhid_event reply = {};
                reply.type = UHID_GET_REPORT_REPLY;
                reply.u.get_report_reply.id = ev.u.get_report.id;
                if (ev.u.get_report.rnum == kReportIdMaxContacts) {
                    reply.u.get_report_reply.err = 0;
                    reply.u.get_report_reply.size = 2;
                    reply.u.get_report_reply.data[0] = kReportIdMaxContacts;
                    reply.u.get_report_reply.data[1] = static_cast<uint8_t>(kMaxFingers);
                } else {
                    reply.u.get_report_reply.err = 0;
                    reply.u.get_report_reply.size = 0;
                }
                writeUhidEvent(&reply, sizeof(reply));
                break;
            }

            case UHID_SET_REPORT: {
                struct uhid_event reply = {};
                reply.type = UHID_SET_REPORT_REPLY;
                reply.u.set_report_reply.id = ev.u.set_report.id;
                reply.u.set_report_reply.err = 0;
                writeUhidEvent(&reply, sizeof(reply));
                break;
            }

            default:
                break;
        }
    }
}

bool UhidDriver::sendDown(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) {
    if (fingerId < 0 || fingerId >= kMaxFingers) return false;
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (fd_ < 0) return false;

    if (fingers_[fingerId].active) {
        sendReportLocked(fingerId);
        fingers_[fingerId].active = false;
    }

    fingers_[fingerId].active = true;
    fingers_[fingerId].x = rawX;
    fingers_[fingerId].y = rawY;
    fingers_[fingerId].major = static_cast<uint8_t>(major & 0xFF);
    fingers_[fingerId].minor = static_cast<uint8_t>(minor & 0xFF);
    fingers_[fingerId].pressure = static_cast<uint8_t>(pressure & 0xFF);

    return sendReportLocked(-1);
}

bool UhidDriver::sendMove(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) {
    if (fingerId < 0 || fingerId >= kMaxFingers) return false;
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (fd_ < 0 || !fingers_[fingerId].active) return false;

    fingers_[fingerId].x = rawX;
    fingers_[fingerId].y = rawY;
    fingers_[fingerId].major = static_cast<uint8_t>(major & 0xFF);
    fingers_[fingerId].minor = static_cast<uint8_t>(minor & 0xFF);
    fingers_[fingerId].pressure = static_cast<uint8_t>(pressure & 0xFF);

    return sendReportLocked(-1);
}

bool UhidDriver::sendUp(int fingerId, int32_t rawX, int32_t rawY) {
    if (fingerId < 0 || fingerId >= kMaxFingers) return false;
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (fd_ < 0 || !fingers_[fingerId].active) return false;

    fingers_[fingerId].x = rawX;
    fingers_[fingerId].y = rawY;
    fingers_[fingerId].pressure = 0;

    // 抬起帧仍计入 Contact Count，但 TipSwitch=0 & InRange=0，随后移除活跃标记
    bool ok = sendReportLocked(fingerId);
    fingers_[fingerId].active = false;
    return ok;
}

void UhidDriver::releaseAll() {
    std::lock_guard<std::mutex> lock(stateMutex_);
    if (fd_ < 0) return;
    for (int i = 0; i < kMaxFingers; ++i) {
        if (fingers_[i].active) {
            sendReportLocked(i);
            fingers_[i].active = false;
        }
    }
}

bool UhidDriver::sendReportLocked(int releasingFingerId) {
    if (!multiTouchMode_) {
        // 精简内核 hid-generic 兼容单指报告 (7 bytes)
        int targetId = -1;
        bool isReleasing = false;
        if (releasingFingerId >= 0 && fingers_[releasingFingerId].active) {
            targetId = releasingFingerId;
            isReleasing = true;
        } else {
            for (int fid = 0; fid < kMaxFingers; ++fid) {
                if (fingers_[fid].active) {
                    targetId = fid;
                    break;
                }
            }
        }
        if (targetId < 0) {
            return true;
        }
        const FingerState& f = fingers_[targetId];
        uint16_t ux = static_cast<uint16_t>(f.x < 0 ? 0 : (f.x > 32767 ? 32767 : f.x));
        uint16_t uy = static_cast<uint16_t>(f.y < 0 ? 0 : (f.y > 32767 ? 32767 : f.y));
        uint8_t report[7] = {
            kReportIdTouch,
            static_cast<uint8_t>(isReleasing ? 0x00 : 0x03),
            static_cast<uint8_t>(ux & 0xFF),
            static_cast<uint8_t>((ux >> 8) & 0xFF),
            static_cast<uint8_t>(uy & 0xFF),
            static_cast<uint8_t>((uy >> 8) & 0xFF),
            static_cast<uint8_t>(isReleasing ? 0 : f.pressure),
        };
        struct uhid_event ev = {};
        ev.type = UHID_INPUT2;
        ev.u.input2.size = sizeof(report);
        std::memcpy(ev.u.input2.data, report, sizeof(report));
        return writeUhidEvent(&ev, sizeof(ev));
    }

    // Multi-Touch Parallel Mode: Report ID (1) + 10 * 9 bytes + ScanTime (2) + ContactCount (1) = 94 bytes
    constexpr size_t kReportSize = 1 + kMaxFingers * 9 + 2 + 1;
    uint8_t report[kReportSize] = {};
    report[0] = kReportIdTouch;

    uint8_t contactCount = 0;
    size_t offset = 1;

    for (int fid = 0; fid < kMaxFingers; ++fid) {
        if (!fingers_[fid].active) {
            continue;
        }
        bool isReleasing = (fid == releasingFingerId);
        const FingerState& f = fingers_[fid];

        // byte 0: bit0=TipSwitch, bit1=InRange
        report[offset + 0] = isReleasing ? 0x00 : 0x03;
        // byte 1: Contact Identifier
        report[offset + 1] = static_cast<uint8_t>(fid);
        // byte 2..3: X (uint16 LE)
        uint16_t ux = static_cast<uint16_t>(f.x < 0 ? 0 : (f.x > 32767 ? 32767 : f.x));
        report[offset + 2] = static_cast<uint8_t>(ux & 0xFF);
        report[offset + 3] = static_cast<uint8_t>((ux >> 8) & 0xFF);
        // byte 4..5: Y (uint16 LE)
        uint16_t uy = static_cast<uint16_t>(f.y < 0 ? 0 : (f.y > 32767 ? 32767 : f.y));
        report[offset + 4] = static_cast<uint8_t>(uy & 0xFF);
        report[offset + 5] = static_cast<uint8_t>((uy >> 8) & 0xFF);
        // byte 6: Tip Pressure
        report[offset + 6] = isReleasing ? 0 : f.pressure;
        // byte 7: Width (Touch Major)
        report[offset + 7] = isReleasing ? 0 : f.major;
        // byte 8: Height (Touch Minor)
        report[offset + 8] = isReleasing ? 0 : f.minor;

        offset += 9;
        contactCount++;
    }

    // 帧尾 Scan Time (位于固定槽位之后: 1 + 10*9 = 91)
    uint16_t scanTime = currentScanTime100Us();
    size_t tailOffset = 1 + kMaxFingers * 9;
    report[tailOffset + 0] = static_cast<uint8_t>(scanTime & 0xFF);
    report[tailOffset + 1] = static_cast<uint8_t>((scanTime >> 8) & 0xFF);
    report[tailOffset + 2] = contactCount;

    struct uhid_event ev = {};
    ev.type = UHID_INPUT2;
    ev.u.input2.size = static_cast<uint16_t>(kReportSize);
    std::memcpy(ev.u.input2.data, report, kReportSize);

    return writeUhidEvent(&ev, sizeof(ev));
}

bool UhidDriver::writeUhidEvent(const void* data, size_t size) {
    std::lock_guard<std::mutex> lock(ioMutex_);
    if (fd_ < 0) return false;
    const char* ptr = static_cast<const char*>(data);
    size_t written = 0;
    while (written < size) {
        ssize_t n = ::write(fd_, ptr + written, size - written);
        if (n < 0) {
            if (errno == EINTR) continue;
            return false;
        }
        written += static_cast<size_t>(n);
    }
    return true;
}

uint16_t UhidDriver::currentScanTime100Us() const {
    int64_t elapsedUs = steadyNowUs() - startTimeUs_;
    if (elapsedUs < 0) elapsedUs = 0;
    return static_cast<uint16_t>((elapsedUs / 100) & 0xFFFF);
}

} // namespace autoplay
