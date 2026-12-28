#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

namespace autoplay {

/**
 * 纯 C++ 零依赖 RFC 1321 MD5 流式哈希计算器。
 */
class Md5Hasher {
public:
    Md5Hasher();
    void update(const uint8_t* data, size_t len);
    std::string finalHex();

private:
    void transform(const uint8_t block[64]);

    uint32_t state_[4];
    uint64_t bitCount_;
    uint8_t buffer_[64];
    size_t bufferLen_;
};

} // namespace autoplay
