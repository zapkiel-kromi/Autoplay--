#pragma once

#include <cstdint>
#include <string>

namespace autoplay {

/**
 * 硬件触控屏身份与物理参数配置（用于打造与真实硬件一致的设备描述）
 */
struct TouchDeviceProfile {
    std::string name;
    std::string phys;
    std::string uniq;
    uint16_t busType = 0x18;   // BUS_I2C (uinput 默认)，uhid 模式下自动使用 BUS_USB (0x03)
    uint16_t vendorId = 0x27C6; // Goodix 常见 VID
    uint16_t productId = 0x011A;
    uint16_t version = 0x0100;

    // 逻辑高分辨率坐标范围（使用 0..32767 保留亚像素浮点精度）
    int32_t maxX = 32767;
    int32_t maxY = 32767;
    int32_t maxMajor = 255;
    int32_t maxMinor = 255;
    int32_t maxPressure = 255;
    int32_t resolutionX = 16; // units/mm (约 400dpi 手机触屏物理密度)
    int32_t resolutionY = 16;

    // 真实屏幕自然竖屏物理尺寸（像素）
    int naturalWidth = 1080;
    int naturalHeight = 2400;
};

/**
 * 自动探测本机真实触摸屏硬件特征（名称、VID/PID、总线类型等）以及屏幕物理分辨率。
 * 若无法读取 /dev/input/event*，则回退到逼真的主流手机触控 IC 参数（不含任何虚拟/脚本特征词）。
 */
TouchDeviceProfile probeDeviceProfile(
        bool forUhid,
        const char* customName,
        uint16_t customVendor,
        uint16_t customProduct
);

/**
 * 尝试自动探测设备屏幕分辨率（通过 wm size 或 /dev/input 兜底）。
 */
bool probeScreenSize(int& outWidth, int& outHeight);

} // namespace autoplay
