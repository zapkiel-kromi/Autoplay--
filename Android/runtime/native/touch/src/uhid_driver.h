#pragma once

#include "uinput_driver.h"

#include <atomic>
#include <cstdint>
#include <mutex>
#include <string>
#include <thread>

namespace autoplay {

/**
 * Linux /dev/uhid USB HID Multi-Touch Digitizer 虚拟触摸屏驱动：
 *  - 注册标准 USB HID 1.11 Multi-Touch Touch Screen (Usage Page 0x0D, Usage 0x04)
 *  - 内核 hid-multitouch 驱动原生加载，自动挂载为直接多指物理触屏（无鼠标指针）
 *  - 专用后台响应线程实时应答内核 UHID_GET_REPORT (Feature: Contact Count Maximum = 10)
 *  - Parallel Mode 单包支持 10 指并发 + 动态压力/接触面积 + 100us 硬件 ScanTime 递增
 */
class UhidDriver final : public ITouchDriver {
public:
    UhidDriver();
    ~UhidDriver() override;

    bool open(const TouchDeviceProfile& profile, std::string& outError) override;
    void close() override;

    bool sendDown(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) override;
    bool sendMove(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) override;
    bool sendUp(int fingerId, int32_t rawX, int32_t rawY) override;
    void releaseAll() override;
    int backendType() const override { return 2; }

private:
    static constexpr int kMaxFingers = 10;
    static constexpr uint8_t kReportIdTouch = 1;
    static constexpr uint8_t kReportIdMaxContacts = 2;

    struct FingerState {
        bool active = false;
        int32_t x = 0;
        int32_t y = 0;
        uint8_t major = 40;
        uint8_t minor = 32;
        uint8_t pressure = 128;
    };

    void eventLoop();
    bool sendReportLocked(int releasingFingerId);
    bool writeUhidEvent(const void* data, size_t size);
    uint16_t currentScanTime100Us() const;

    int fd_ = -1;
    bool multiTouchMode_ = true;
    std::atomic<bool> running_{false};
    std::atomic<bool> kernelStarted_{false};
    std::thread eventThread_;
    FingerState fingers_[kMaxFingers];
    int64_t startTimeUs_ = 0;
    std::mutex ioMutex_;
    std::mutex stateMutex_;
};

} // namespace autoplay
