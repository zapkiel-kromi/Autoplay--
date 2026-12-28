#include "md5.h"

#include <cstdio>
#include <cstring>

namespace autoplay {

namespace {

constexpr uint32_t kShifts[64] = {
    7, 12, 17, 22,  7, 12, 17, 22,  7, 12, 17, 22,  7, 12, 17, 22,
    5,  9, 14, 20,  5,  9, 14, 20,  5,  9, 14, 20,  5,  9, 14, 20,
    4, 11, 16, 23,  4, 11, 16, 23,  4, 11, 16, 23,  4, 11, 16, 23,
    6, 10, 15, 21,  6, 10, 15, 21,  6, 10, 15, 21,  6, 10, 15, 21
};

constexpr uint32_t kTable[64] = {
    0xd76aa478u, 0xe8c7b756u, 0x242070dbu, 0xc1bdceeeu,
    0xf57c0fafu, 0x4787c62au, 0xa8304613u, 0xfd469501u,
    0x698098d8u, 0x8b44f7afu, 0xffff5bb1u, 0x895cd7beu,
    0x6b901122u, 0xfd987193u, 0xa679438eu, 0x49b40821u,
    0xf61e2562u, 0xc040b340u, 0x265e5a51u, 0xe9b6c7aau,
    0xd62f105du, 0x02441453u, 0xd8a1e681u, 0xe7d3fbc8u,
    0x21e1cde6u, 0xc33707d6u, 0xf4d50d87u, 0x455a14edu,
    0xa9e3e905u, 0xfcefa3f8u, 0x676f02d9u, 0x8d2a4c8au,
    0xfffa3942u, 0x8771f681u, 0x6d9d6122u, 0xfde5380cu,
    0xa4beea44u, 0x4bdecfa9u, 0xf6bb4b60u, 0xbebfbc70u,
    0x289b7ec6u, 0xeaa127fau, 0xd4ef3085u, 0x04881d05u,
    0xd9d4d039u, 0xe6db99e5u, 0x1fa27cf8u, 0xc4ac5665u,
    0xf4292244u, 0x432aff97u, 0xab9423a7u, 0xfc93a039u,
    0x655b59c3u, 0x8f0ccc92u, 0xffeff47du, 0x85845dd1u,
    0x6fa87e4fu, 0xfe2ce6e0u, 0xa3014314u, 0x4e0811a1u,
    0xf7537e82u, 0xbd3af235u, 0x2ad7d2bbu, 0xeb86d391u
};

inline uint32_t rotl32(uint32_t x, uint32_t n) {
    return (x << n) | (x >> (32u - n));
}

inline uint32_t readLE32(const uint8_t* p) {
    return static_cast<uint32_t>(p[0])
            | (static_cast<uint32_t>(p[1]) << 8)
            | (static_cast<uint32_t>(p[2]) << 16)
            | (static_cast<uint32_t>(p[3]) << 24);
}

inline void writeLE32(uint8_t* p, uint32_t v) {
    p[0] = static_cast<uint8_t>(v & 0xFFu);
    p[1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
    p[2] = static_cast<uint8_t>((v >> 16) & 0xFFu);
    p[3] = static_cast<uint8_t>((v >> 24) & 0xFFu);
}

} // namespace

Md5Hasher::Md5Hasher() : bitCount_(0), bufferLen_(0) {
    state_[0] = 0x67452301u;
    state_[1] = 0xefcdab89u;
    state_[2] = 0x98badcfeu;
    state_[3] = 0x10325476u;
}

void Md5Hasher::update(const uint8_t* data, size_t len) {
    if (!data || len == 0) return;
    bitCount_ += static_cast<uint64_t>(len) * 8u;

    size_t offset = 0;
    if (bufferLen_ > 0) {
        size_t need = 64 - bufferLen_;
        if (len < need) {
            std::memcpy(buffer_ + bufferLen_, data, len);
            bufferLen_ += len;
            return;
        }
        std::memcpy(buffer_ + bufferLen_, data, need);
        transform(buffer_);
        offset += need;
        bufferLen_ = 0;
    }

    while (offset + 64 <= len) {
        transform(data + offset);
        offset += 64;
    }

    if (offset < len) {
        bufferLen_ = len - offset;
        std::memcpy(buffer_, data + offset, bufferLen_);
    }
}

std::string Md5Hasher::finalHex() {
    uint8_t lenBytes[8];
    writeLE32(lenBytes, static_cast<uint32_t>(bitCount_ & 0xFFFFFFFFu));
    writeLE32(lenBytes + 4, static_cast<uint32_t>((bitCount_ >> 32) & 0xFFFFFFFFu));

    uint8_t pad[64] = {};
    pad[0] = 0x80u;
    size_t padLen = (bufferLen_ < 56) ? (56 - bufferLen_) : (120 - bufferLen_);

    // 不修改 bitCount_
    uint64_t savedBits = bitCount_;
    update(pad, padLen);
    update(lenBytes, 8);
    bitCount_ = savedBits;

    uint8_t digest[16];
    for (int i = 0; i < 4; ++i) {
        writeLE32(digest + i * 4, state_[i]);
    }

    char hex[33];
    for (int i = 0; i < 16; ++i) {
        std::snprintf(hex + i * 2, 3, "%02x", digest[i]);
    }
    hex[32] = '\0';
    return std::string(hex);
}

void Md5Hasher::transform(const uint8_t block[64]) {
    uint32_t M[16];
    for (int i = 0; i < 16; ++i) {
        M[i] = readLE32(block + i * 4);
    }

    uint32_t A = state_[0];
    uint32_t B = state_[1];
    uint32_t C = state_[2];
    uint32_t D = state_[3];

    for (uint32_t i = 0; i < 64; ++i) {
        uint32_t F = 0;
        uint32_t g = 0;
        if (i < 16) {
            F = (B & C) | ((~B) & D);
            g = i;
        } else if (i < 32) {
            F = (D & B) | ((~D) & C);
            g = (5 * i + 1) % 16;
        } else if (i < 48) {
            F = B ^ C ^ D;
            g = (3 * i + 5) % 16;
        } else {
            F = C ^ (B | (~D));
            g = (7 * i) % 16;
        }
        uint32_t tmp = D;
        D = C;
        C = B;
        B = B + rotl32(A + F + kTable[i] + M[g], kShifts[i]);
        A = tmp;
    }

    state_[0] += A;
    state_[1] += B;
    state_[2] += C;
    state_[3] += D;
}

} // namespace autoplay
