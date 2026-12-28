#pragma once

#include "device_profile.h"

#include <cstdint>
#include <linux/input.h>
#include <mutex>
#include <string>

namespace autoplay {

class ITouchDriver {
public:
    virtual ~ITouchDriver() = default;
    virtual bool open(const TouchDeviceProfile& profile, std::string& outError) = 0;
    virtual void close() = 0;
    virtual bool sendDown(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) = 0;
    virtual bool sendMove(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) = 0;
    virtual bool sendUp(int fingerId, int32_t rawX, int32_t rawY) = 0;
    virtual void releaseAll() = 0;
    virtual int backendType() const = 0;
};

/**
 * Linux /dev/uinput 虚拟电容触摸屏驱动（严格遵循 Multi-Touch Protocol Type B）
 */
class UinputDriver final : public ITouchDriver {
public:
    UinputDriver();
    ~UinputDriver() override;

    bool open(const TouchDeviceProfile& profile, std::string& outError) override;
    void close() override;

    bool sendDown(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) override;
    bool sendMove(int fingerId, int32_t rawX, int32_t rawY, int major, int minor, int pressure) override;
    bool sendUp(int fingerId, int32_t rawX, int32_t rawY) override;
    void releaseAll() override;
    int backendType() const override { return 1; }

private:
    static constexpr int kMaxFingers = 10;

    struct Slot {
        bool active = false;
        int32_t trackingId = -1;
        int32_t x = 0;
        int32_t y = 0;
    };

    bool writeFrame(const struct input_event* events, size_t count);
    int countActiveLocked() const;
    bool sendUpLocked(int fingerId, int32_t rawX, int32_t rawY);

    int fd_ = -1;
    int lastSlot_ = -1;
    int32_t nextTrackingId_ = 1;
    Slot slots_[kMaxFingers];
    TouchDeviceProfile profile_;
    std::mutex mutex_;
};

} // namespace autoplay
