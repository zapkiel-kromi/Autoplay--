#include "device_profile.h"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dirent.h>
#include <fcntl.h>
#include <linux/input.h>
#include <sys/ioctl.h>
#include <unistd.h>

namespace autoplay {

namespace {

bool testBit(const unsigned long* bits, int bit) {
    return (bits[bit / (sizeof(unsigned long) * 8)] & (1UL << (bit % (sizeof(unsigned long) * 8)))) != 0;
}

bool containsVirtualKeyword(const std::string& s) {
    std::string low = s;
    for (char& c : low) {
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
    }
    return low.find("virtual") != std::string::npos
            || low.find("uinput") != std::string::npos
            || low.find("uhid") != std::string::npos
            || low.find("scrcpy") != std::string::npos
            || low.find("auto") != std::string::npos;
}

} // namespace

bool probeScreenSize(int& outWidth, int& outHeight) {
    FILE* fp = popen("wm size 2>/dev/null", "r");
    if (!fp) {
        return false;
    }
    char line[256];
    int physW = 0, physH = 0;
    int overW = 0, overH = 0;
    while (std::fgets(line, sizeof(line), fp)) {
        int w = 0, h = 0;
        if (std::sscanf(line, "Override size: %dx%d", &w, &h) == 2 && w > 0 && h > 0) {
            overW = w;
            overH = h;
        } else if (std::sscanf(line, "Physical size: %dx%d", &w, &h) == 2 && w > 0 && h > 0) {
            physW = w;
            physH = h;
        }
    }
    pclose(fp);
    if (overW > 0 && overH > 0) {
        outWidth = overW;
        outHeight = overH;
        return true;
    }
    if (physW > 0 && physH > 0) {
        outWidth = physW;
        outHeight = physH;
        return true;
    }
    return false;
}

TouchDeviceProfile probeDeviceProfile(
        bool forUhid,
        const char* customName,
        uint16_t customVendor,
        uint16_t customProduct
) {
    TouchDeviceProfile profile;

    // 默认采用主流真机触控 IC 身份（Goodix / FocalTech 风格，BUS_I2C 标识为内置主屏）
    if (forUhid) {
        profile.name = "goodix_ts";
        profile.phys = "i2c-2/2-005d/input0";
        profile.uniq = "";
        profile.busType = BUS_I2C;
        profile.vendorId = 0x27C6;
        profile.productId = 0x011A;
        profile.version = 0x0111;
    } else {
        profile.name = "fts_ts";
        profile.phys = "i2c-3/3-0038/input0";
        profile.uniq = "";
        profile.busType = BUS_I2C;
        profile.vendorId = 0x2808;
        profile.productId = 0x5426;
        profile.version = 0x0100;
    }

    int sw = 0, sh = 0;
    if (probeScreenSize(sw, sh)) {
        profile.naturalWidth = sw;
        profile.naturalHeight = sh;
    }

    // 尝试扫描 /dev/input/event* 镜像本机真实物理触摸屏的设备名、VID/PID 与物理分辨率
    DIR* dir = opendir("/dev/input");
    if (dir) {
        struct dirent* ent = nullptr;
        while ((ent = readdir(dir)) != nullptr) {
            if (std::strncmp(ent->d_name, "event", 5) != 0) {
                continue;
            }
            std::string path = std::string("/dev/input/") + ent->d_name;
            int fd = open(path.c_str(), O_RDONLY | O_NONBLOCK);
            if (fd < 0) {
                continue;
            }

            unsigned long absBits[(ABS_MAX / (sizeof(unsigned long) * 8)) + 1] = {};
            unsigned long propBits[(INPUT_PROP_MAX / (sizeof(unsigned long) * 8)) + 1] = {};
            bool hasMt = (ioctl(fd, EVIOCGBIT(EV_ABS, sizeof(absBits)), absBits) >= 0)
                    && testBit(absBits, ABS_MT_POSITION_X)
                    && testBit(absBits, ABS_MT_POSITION_Y);
            bool isDirect = (ioctl(fd, EVIOCGPROP(sizeof(propBits)), propBits) >= 0)
                    && testBit(propBits, INPUT_PROP_DIRECT);

            if (hasMt) {
                char devName[128] = {};
                if (ioctl(fd, EVIOCGNAME(sizeof(devName) - 1), devName) > 0) {
                    std::string nameStr(devName);
                    if (!nameStr.empty() && !containsVirtualKeyword(nameStr)) {
                        profile.name = nameStr;
                        struct input_id id = {};
                        if (ioctl(fd, EVIOCGID, &id) == 0) {
                            if (!forUhid && id.bustype != 0 && id.bustype != BUS_VIRTUAL) {
                                profile.busType = id.bustype;
                            }
                            if (id.vendor != 0) profile.vendorId = id.vendor;
                            if (id.product != 0) profile.productId = id.product;
                            if (id.version != 0) profile.version = id.version;
                        }
                        struct input_absinfo absX = {}, absY = {};
                        if (ioctl(fd, EVIOCGABS(ABS_MT_POSITION_X), &absX) == 0 && absX.resolution > 0) {
                            profile.resolutionX = absX.resolution;
                        }
                        if (ioctl(fd, EVIOCGABS(ABS_MT_POSITION_Y), &absY) == 0 && absY.resolution > 0) {
                            profile.resolutionY = absY.resolution;
                        }
                        close(fd);
                        if (isDirect) {
                            break;
                        }
                        continue;
                    }
                }
            }
            close(fd);
        }
        closedir(dir);
    }

    // 显式外部覆盖优先
    if (customName && customName[0] != '\0') {
        profile.name = customName;
    }
    if (customVendor != 0) {
        profile.vendorId = customVendor;
    }
    if (customProduct != 0) {
        profile.productId = customProduct;
    }

    return profile;
}

} // namespace autoplay
