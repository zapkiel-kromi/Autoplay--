#include "image_internal.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <zlib.h>

namespace apimg {

namespace {

inline uint8_t clamp8(int v) {
    return static_cast<uint8_t>(v < 0 ? 0 : (v > 255 ? 255 : v));
}

inline uint32_t readBe32(const uint8_t* p) {
    return (static_cast<uint32_t>(p[0]) << 24) |
           (static_cast<uint32_t>(p[1]) << 16) |
           (static_cast<uint32_t>(p[2]) << 8)  |
           static_cast<uint32_t>(p[3]);
}

inline uint16_t readBe16(const uint8_t* p) {
    return static_cast<uint16_t>((p[0] << 8) | p[1]);
}

inline void appendBe32(std::vector<uint8_t>& out, uint32_t v) {
    out.push_back(static_cast<uint8_t>((v >> 24) & 0xFF));
    out.push_back(static_cast<uint8_t>((v >> 16) & 0xFF));
    out.push_back(static_cast<uint8_t>((v >> 8) & 0xFF));
    out.push_back(static_cast<uint8_t>(v & 0xFF));
}

// ==================== PNG 解码 & 编码 (基于 NDK zlib) ====================

inline int paethPredictor(int a, int b, int c) {
    int p = a + b - c;
    int pa = std::abs(p - a);
    int pb = std::abs(p - b);
    int pc = std::abs(p - c);
    if (pa <= pb && pa <= pc) return a;
    if (pb <= pc) return b;
    return c;
}

bool unfilterScanline(uint8_t filter, const uint8_t* src, const uint8_t* prev,
                      uint8_t* dst, size_t rowBytes, size_t bpp) {
    switch (filter) {
        case 0: // None
            std::memcpy(dst, src, rowBytes);
            return true;
        case 1: // Sub
            for (size_t i = 0; i < rowBytes; ++i) {
                uint8_t a = (i >= bpp) ? dst[i - bpp] : 0;
                dst[i] = static_cast<uint8_t>(src[i] + a);
            }
            return true;
        case 2: // Up
            for (size_t i = 0; i < rowBytes; ++i) {
                uint8_t b = prev ? prev[i] : 0;
                dst[i] = static_cast<uint8_t>(src[i] + b);
            }
            return true;
        case 3: // Average
            for (size_t i = 0; i < rowBytes; ++i) {
                int a = (i >= bpp) ? dst[i - bpp] : 0;
                int b = prev ? prev[i] : 0;
                dst[i] = static_cast<uint8_t>(src[i] + ((a + b) >> 1));
            }
            return true;
        case 4: // Paeth
            for (size_t i = 0; i < rowBytes; ++i) {
                int a = (i >= bpp) ? dst[i - bpp] : 0;
                int b = prev ? prev[i] : 0;
                int c = (prev && i >= bpp) ? prev[i - bpp] : 0;
                dst[i] = static_cast<uint8_t>(src[i] + paethPredictor(a, b, c));
            }
            return true;
        default:
            return false;
    }
}

void writePngPixelRow(const uint8_t* row, int passW, int xStart, int xStep, int y,
                      int colorType, int bitDepth,
                      const std::vector<uint8_t>& plte,
                      const std::vector<uint8_t>& trns,
                      ImageData& img) {
    uint8_t* dstRow = img.mutableRowPtr(y);
    auto readSample = [&](int idx) -> int {
        if (bitDepth == 8) return row[idx];
        if (bitDepth == 16) return row[idx * 2];
        int ppb = 8 / bitDepth;
        int byteIdx = idx / ppb;
        int bitShift = (ppb - 1 - (idx % ppb)) * bitDepth;
        int mask = (1 << bitDepth) - 1;
        return (row[byteIdx] >> bitShift) & mask;
    };

    for (int i = 0; i < passW; ++i) {
        int x = xStart + i * xStep;
        uint8_t* p = dstRow + static_cast<size_t>(x) * 4;
        if (colorType == 6) { // RGBA
            int step = (bitDepth == 16) ? 2 : 1;
            const uint8_t* s = row + static_cast<size_t>(i) * 4 * step;
            p[0] = s[0];
            p[1] = s[step];
            p[2] = s[step * 2];
            p[3] = s[step * 3];
        } else if (colorType == 2) { // RGB
            int step = (bitDepth == 16) ? 2 : 1;
            const uint8_t* s = row + static_cast<size_t>(i) * 3 * step;
            p[0] = s[0];
            p[1] = s[step];
            p[2] = s[step * 2];
            p[3] = 255;
            if (trns.size() >= 6) {
                uint16_t tr = readBe16(trns.data());
                uint16_t tg = readBe16(trns.data() + 2);
                uint16_t tb = readBe16(trns.data() + 4);
                uint16_t sr = (bitDepth == 16) ? readBe16(s) : s[0];
                uint16_t sg = (bitDepth == 16) ? readBe16(s + 2) : s[1];
                uint16_t sb = (bitDepth == 16) ? readBe16(s + 4) : s[2];
                if (sr == tr && sg == tg && sb == tb) p[3] = 0;
            }
        } else if (colorType == 0) { // Grayscale
            int v = readSample(i);
            uint8_t g = (bitDepth < 8)
                ? static_cast<uint8_t>((v * 255) / ((1 << bitDepth) - 1))
                : static_cast<uint8_t>(v);
            p[0] = g; p[1] = g; p[2] = g; p[3] = 255;
            if (trns.size() >= 2 && v == readBe16(trns.data())) p[3] = 0;
        } else if (colorType == 4) { // Gray+Alpha
            int step = (bitDepth == 16) ? 2 : 1;
            const uint8_t* s = row + static_cast<size_t>(i) * 2 * step;
            p[0] = s[0]; p[1] = s[0]; p[2] = s[0]; p[3] = s[step];
        } else if (colorType == 3) { // Indexed Palette
            int idx = readSample(i);
            if (static_cast<size_t>(idx) * 3 + 2 < plte.size()) {
                p[0] = plte[idx * 3 + 0];
                p[1] = plte[idx * 3 + 1];
                p[2] = plte[idx * 3 + 2];
            } else {
                p[0] = p[1] = p[2] = 0;
            }
            p[3] = (static_cast<size_t>(idx) < trns.size()) ? trns[idx] : 255;
        }
    }
}

ImagePtr decodePng(const uint8_t* data, size_t len) {
    static const uint8_t kSig[8] = {137, 80, 78, 71, 13, 10, 26, 10};
    if (len < 33 || std::memcmp(data, kSig, 8) != 0) return nullptr;

    uint32_t w = 0, h = 0;
    int bitDepth = 0, colorType = 0, interlace = 0;
    bool gotIhdr = false;
    std::vector<uint8_t> plte, trns, idat;

    size_t pos = 8;
    while (pos + 12 <= len) {
        uint32_t chunkLen = readBe32(data + pos);
        const char* type = reinterpret_cast<const char*>(data + pos + 4);
        pos += 8;
        if (pos + chunkLen + 4 > len) break;
        const uint8_t* chunkData = data + pos;

        if (std::memcmp(type, "IHDR", 4) == 0 && chunkLen >= 13) {
            w = readBe32(chunkData + 0);
            h = readBe32(chunkData + 4);
            bitDepth = chunkData[8];
            colorType = chunkData[9];
            interlace = chunkData[12];
            gotIhdr = true;
        } else if (std::memcmp(type, "PLTE", 4) == 0) {
            plte.assign(chunkData, chunkData + chunkLen);
        } else if (std::memcmp(type, "tRNS", 4) == 0) {
            trns.assign(chunkData, chunkData + chunkLen);
        } else if (std::memcmp(type, "IDAT", 4) == 0) {
            idat.insert(idat.end(), chunkData, chunkData + chunkLen);
        } else if (std::memcmp(type, "IEND", 4) == 0) {
            break;
        }
        pos += chunkLen + 4;
    }

    if (!gotIhdr || w == 0 || h == 0 || w > 16384 || h > 16384 || idat.empty()) {
        setLastError("无效的 PNG 头或图像数据");
        return nullptr;
    }

    int channels = 0;
    switch (colorType) {
        case 0: channels = 1; break;
        case 2: channels = 3; break;
        case 3: channels = 1; break;
        case 4: channels = 2; break;
        case 6: channels = 4; break;
        default: setLastError("不支持的 PNG colorType"); return nullptr;
    }
    size_t bitsPerPixel = static_cast<size_t>(channels) * static_cast<size_t>(bitDepth);
    size_t bpp = std::max<size_t>(1, (bitsPerPixel + 7) / 8);

    // zlib 解压 IDAT
    z_stream zs{};
    if (inflateInit(&zs) != Z_OK) return nullptr;
    zs.next_in = idat.data();
    zs.avail_in = static_cast<uInt>(idat.size());

    std::vector<uint8_t> raw;
    raw.reserve(static_cast<size_t>(w) * h * bpp + h);
    uint8_t tmp[32768];
    int zret = Z_OK;
    while (zret == Z_OK) {
        zs.next_out = tmp;
        zs.avail_out = sizeof(tmp);
        zret = inflate(&zs, Z_NO_FLUSH);
        size_t produced = sizeof(tmp) - zs.avail_out;
        if (produced > 0) raw.insert(raw.end(), tmp, tmp + produced);
    }
    inflateEnd(&zs);
    if (zret != Z_STREAM_END && raw.empty()) {
        setLastError("PNG zlib 解压失败");
        return nullptr;
    }

    ImagePtr img = allocImage(static_cast<int32_t>(w), static_cast<int32_t>(h));
    if (!img) return nullptr;

    if (interlace == 0) {
        size_t rowBytes = (static_cast<size_t>(w) * bitsPerPixel + 7) / 8;
        if (raw.size() < static_cast<size_t>(h) * (1 + rowBytes)) {
            setLastError("PNG 像素流不完整");
            return nullptr;
        }
        std::vector<uint8_t> prev(rowBytes, 0), curr(rowBytes, 0);
        size_t off = 0;
        for (uint32_t y = 0; y < h; ++y) {
            uint8_t flt = raw[off++];
            if (!unfilterScanline(flt, raw.data() + off, (y == 0 ? nullptr : prev.data()), curr.data(), rowBytes, bpp)) {
                setLastError("PNG 行滤波类型不支持");
                return nullptr;
            }
            off += rowBytes;
            writePngPixelRow(curr.data(), static_cast<int>(w), 0, 1, static_cast<int>(y),
                             colorType, bitDepth, plte, trns, *img);
            prev.swap(curr);
        }
    } else if (interlace == 1) {
        // Adam7 隔行扫描支持
        static const int xStart[7] = {0, 4, 0, 2, 0, 1, 0};
        static const int yStart[7] = {0, 0, 4, 0, 2, 0, 1};
        static const int xStep[7]  = {8, 8, 4, 4, 2, 2, 1};
        static const int yStep[7]  = {8, 8, 8, 4, 4, 2, 2};
        size_t off = 0;
        for (int p = 0; p < 7; ++p) {
            if (static_cast<int>(w) <= xStart[p] || static_cast<int>(h) <= yStart[p]) continue;
            int pw = (static_cast<int>(w) - xStart[p] + xStep[p] - 1) / xStep[p];
            int ph = (static_cast<int>(h) - yStart[p] + yStep[p] - 1) / yStep[p];
            size_t rowBytes = (static_cast<size_t>(pw) * bitsPerPixel + 7) / 8;
            std::vector<uint8_t> prev(rowBytes, 0), curr(rowBytes, 0);
            for (int py = 0; py < ph; ++py) {
                if (off + 1 + rowBytes > raw.size()) break;
                uint8_t flt = raw[off++];
                unfilterScanline(flt, raw.data() + off, (py == 0 ? nullptr : prev.data()), curr.data(), rowBytes, bpp);
                off += rowBytes;
                writePngPixelRow(curr.data(), pw, xStart[p], xStep[p], yStart[p] + py * yStep[p],
                                 colorType, bitDepth, plte, trns, *img);
                prev.swap(curr);
            }
        }
    } else {
        setLastError("不支持的 PNG 隔行模式");
        return nullptr;
    }

    return img;
}

void writePngChunk(std::vector<uint8_t>& out, const char type[4], const uint8_t* data, size_t len) {
    appendBe32(out, static_cast<uint32_t>(len));
    size_t typePos = out.size();
    out.insert(out.end(), type, type + 4);
    if (len > 0) {
        out.insert(out.end(), data, data + len);
    }
    uLong crc = crc32(0L, Z_NULL, 0);
    crc = crc32(crc, out.data() + typePos, static_cast<uInt>(4 + len));
    appendBe32(out, static_cast<uint32_t>(crc));
}

bool encodePng(const ImageData& img, std::vector<uint8_t>& out) {
    out.clear();
    static const uint8_t kSig[8] = {137, 80, 78, 71, 13, 10, 26, 10};
    out.insert(out.end(), kSig, kSig + 8);

    uint8_t ihdr[13];
    ihdr[0] = (img.width >> 24) & 0xFF;
    ihdr[1] = (img.width >> 16) & 0xFF;
    ihdr[2] = (img.width >> 8) & 0xFF;
    ihdr[3] = img.width & 0xFF;
    ihdr[4] = (img.height >> 24) & 0xFF;
    ihdr[5] = (img.height >> 16) & 0xFF;
    ihdr[6] = (img.height >> 8) & 0xFF;
    ihdr[7] = img.height & 0xFF;
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // RGBA
    ihdr[10] = 0;
    ihdr[11] = 0;
    ihdr[12] = 0;
    writePngChunk(out, "IHDR", ihdr, 13);

    const size_t rowBytes = static_cast<size_t>(img.width) * 4;
    std::vector<uint8_t> raw(static_cast<size_t>(img.height) * (1 + rowBytes));
    // 使用 Sub 滤波器显著提高截图压缩率并保持编码极速
    for (int y = 0; y < img.height; ++y) {
        const uint8_t* src = img.rowPtr(y);
        uint8_t* dst = raw.data() + static_cast<size_t>(y) * (1 + rowBytes);
        dst[0] = 1; // Sub filter
        for (size_t i = 0; i < 4 && i < rowBytes; ++i) {
            dst[1 + i] = src[i];
        }
        for (size_t i = 4; i < rowBytes; ++i) {
            dst[1 + i] = static_cast<uint8_t>(src[i] - src[i - 4]);
        }
    }

    uLongf compSize = compressBound(static_cast<uLong>(raw.size()));
    std::vector<uint8_t> comp(compSize);
    if (compress2(comp.data(), &compSize, raw.data(), static_cast<uLong>(raw.size()), 3) != Z_OK) {
        setLastError("PNG zlib 压缩失败");
        return false;
    }
    writePngChunk(out, "IDAT", comp.data(), compSize);
    writePngChunk(out, "IEND", nullptr, 0);
    return true;
}

// ==================== Baseline JPEG 编码 & 解码 (纯 C++ 零外部依赖) ====================

static const uint8_t kZigZag[64] = {
     0,  1,  5,  6, 14, 15, 27, 28,
     2,  4,  7, 13, 16, 26, 29, 42,
     3,  8, 12, 17, 25, 30, 41, 43,
     9, 11, 18, 24, 31, 40, 44, 53,
    10, 19, 23, 32, 39, 45, 52, 54,
    20, 22, 33, 38, 46, 51, 55, 60,
    21, 34, 37, 47, 50, 56, 59, 61,
    35, 36, 48, 49, 57, 58, 62, 63
};

static const uint8_t kUnZigZag[64] = {
     0,  1,  8, 16,  9,  2,  3, 10,
    17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63
};

static const uint8_t kStdQuantY[64] = {
    16,11,10,16,24,40,51,61, 12,12,14,19,26,58,60,55,
    14,13,16,24,40,57,69,56, 14,17,22,29,51,87,80,62,
    18,22,37,56,68,109,103,77, 24,35,55,64,81,104,113,92,
    49,64,78,87,103,121,120,101, 72,92,95,98,112,100,103,99
};

static const uint8_t kStdQuantC[64] = {
    17,18,24,47,99,99,99,99, 18,21,26,66,99,99,99,99,
    24,26,56,99,99,99,99,99, 47,66,99,99,99,99,99,99,
    99,99,99,99,99,99,99,99, 99,99,99,99,99,99,99,99,
    99,99,99,99,99,99,99,99, 99,99,99,99,99,99,99,99
};

static const uint8_t kDcLumBits[16] = {0,1,5,1,1,1,1,1,1,0,0,0,0,0,0,0};
static const uint8_t kDcLumVals[12] = {0,1,2,3,4,5,6,7,8,9,10,11};
static const uint8_t kDcChrBits[16] = {0,3,1,1,1,1,1,1,1,1,1,0,0,0,0,0};
static const uint8_t kDcChrVals[12] = {0,1,2,3,4,5,6,7,8,9,10,11};

static const uint8_t kAcLumBits[16] = {0,2,1,3,3,2,4,3,5,5,4,4,0,0,1,125};
static const uint8_t kAcLumVals[162] = {
    0x01,0x02,0x03,0x00,0x04,0x11,0x05,0x12,0x21,0x31,0x41,0x06,0x13,0x51,0x61,0x07,
    0x22,0x71,0x14,0x32,0x81,0x91,0xa1,0x08,0x23,0x42,0xb1,0xc1,0x15,0x52,0xd1,0xf0,
    0x24,0x33,0x62,0x72,0x82,0x09,0x0a,0x16,0x17,0x18,0x19,0x1a,0x25,0x26,0x27,0x28,
    0x29,0x2a,0x34,0x35,0x36,0x37,0x38,0x39,0x3a,0x43,0x44,0x45,0x46,0x47,0x48,0x49,
    0x4a,0x53,0x54,0x55,0x56,0x57,0x58,0x59,0x5a,0x63,0x64,0x65,0x66,0x67,0x68,0x69,
    0x6a,0x73,0x74,0x75,0x76,0x77,0x78,0x79,0x7a,0x83,0x84,0x85,0x86,0x87,0x88,0x89,
    0x8a,0x92,0x93,0x94,0x95,0x96,0x97,0x98,0x99,0x9a,0xa2,0xa3,0xa4,0xa5,0xa6,0xa7,
    0xa8,0xa9,0xaa,0xb2,0xb3,0xb4,0xb5,0xb6,0xb7,0xb8,0xb9,0xba,0xc2,0xc3,0xc4,0xc5,
    0xc6,0xc7,0xc8,0xc9,0xca,0xd2,0xd3,0xd4,0xd5,0xd6,0xd7,0xd8,0xd9,0xda,0xe1,0xe2,
    0xe3,0xe4,0xe5,0xe6,0xe7,0xe8,0xe9,0xea,0xf1,0xf2,0xf3,0xf4,0xf5,0xf6,0xf7,0xf8,
    0xf9,0xfa
};

static const uint8_t kAcChrBits[16] = {0,2,1,2,4,4,3,4,7,5,4,4,0,1,2,119};
static const uint8_t kAcChrVals[162] = {
    0x00,0x01,0x02,0x03,0x11,0x04,0x05,0x21,0x31,0x06,0x12,0x41,0x51,0x07,0x61,0x71,
    0x13,0x22,0x32,0x81,0x08,0x14,0x42,0x91,0xa1,0xb1,0xc1,0x09,0x23,0x33,0x52,0xf0,
    0x15,0x62,0x72,0xd1,0x0a,0x16,0x24,0x34,0xe1,0x25,0xf1,0x17,0x18,0x19,0x1a,0x26,
    0x27,0x28,0x29,0x2a,0x35,0x36,0x37,0x38,0x39,0x3a,0x43,0x44,0x45,0x46,0x47,0x48,
    0x49,0x4a,0x53,0x54,0x55,0x56,0x57,0x58,0x59,0x5a,0x63,0x64,0x65,0x66,0x67,0x68,
    0x69,0x6a,0x73,0x74,0x75,0x76,0x77,0x78,0x79,0x7a,0x82,0x83,0x84,0x85,0x86,0x87,
    0x88,0x89,0x8a,0x92,0x93,0x94,0x95,0x96,0x97,0x98,0x99,0x9a,0xa2,0xa3,0xa4,0xa5,
    0xa6,0xa7,0xa8,0xa9,0xaa,0xb2,0xb3,0xb4,0xb5,0xb6,0xb7,0xb8,0xb9,0xba,0xc2,0xc3,
    0xc4,0xc5,0xc6,0xc7,0xc8,0xc9,0xca,0xd2,0xd3,0xd4,0xd5,0xd6,0xd7,0xd8,0xd9,0xda,
    0xe2,0xe3,0xe4,0xe5,0xe6,0xe7,0xe8,0xe9,0xea,0xf2,0xf3,0xf4,0xf5,0xf6,0xf7,0xf8,
    0xf9,0xfa
};

struct HuffEncCode { uint16_t code; uint8_t len; };

void buildHuffEncTable(const uint8_t bits[16], const uint8_t* vals, HuffEncCode out[256]) {
    std::memset(out, 0, sizeof(HuffEncCode) * 256);
    uint16_t code = 0;
    int idx = 0;
    for (int len = 1; len <= 16; ++len) {
        for (int i = 0; i < bits[len - 1]; ++i) {
            uint8_t sym = vals[idx++];
            out[sym].code = code;
            out[sym].len = static_cast<uint8_t>(len);
            code++;
        }
        code <<= 1;
    }
}

struct BitWriter {
    std::vector<uint8_t>& out;
    uint32_t buf = 0;
    int bits = 0;

    void putBits(uint32_t val, int n) {
        buf = (buf << n) | (val & ((1u << n) - 1u));
        bits += n;
        while (bits >= 8) {
            bits -= 8;
            uint8_t b = static_cast<uint8_t>((buf >> bits) & 0xFF);
            out.push_back(b);
            if (b == 0xFF) out.push_back(0x00);
        }
    }

    void flush() {
        if (bits > 0) {
            putBits((1u << (8 - bits)) - 1u, 8 - bits);
        }
    }
};

struct DctTables {
    float cosT[8][8];
    DctTables() {
        constexpr float kPi = 3.14159265358979323846f;
        for (int u = 0; u < 8; ++u) {
            float cu = (u == 0) ? (1.0f / std::sqrt(2.0f)) : 1.0f;
            for (int x = 0; x < 8; ++x) {
                cosT[u][x] = cu * 0.5f * std::cos(((2.0f * x + 1.0f) * u * kPi) / 16.0f);
            }
        }
    }
};

const DctTables& dctTables() {
    static DctTables t;
    return t;
}

void fdct8x8(const float in[64], float out[64]) {
    const auto& C = dctTables().cosT;
    float tmp[64];
    for (int y = 0; y < 8; ++y) {
        for (int u = 0; u < 8; ++u) {
            float s = 0.0f;
            for (int x = 0; x < 8; ++x) s += in[y * 8 + x] * C[u][x];
            tmp[y * 8 + u] = s;
        }
    }
    for (int u = 0; u < 8; ++u) {
        for (int v = 0; v < 8; ++v) {
            float s = 0.0f;
            for (int y = 0; y < 8; ++y) s += tmp[y * 8 + u] * C[v][y];
            out[v * 8 + u] = s;
        }
    }
}

void idct8x8(const float in[64], uint8_t out[64]) {
    const auto& C = dctTables().cosT;
    float tmp[64];
    for (int y = 0; y < 8; ++y) {
        for (int x = 0; x < 8; ++x) {
            float s = 0.0f;
            for (int u = 0; u < 8; ++u) s += in[y * 8 + u] * C[u][x];
            tmp[y * 8 + x] = s;
        }
    }
    for (int x = 0; x < 8; ++x) {
        for (int y = 0; y < 8; ++y) {
            float s = 0.0f;
            for (int v = 0; v < 8; ++v) s += tmp[v * 8 + x] * C[v][y];
            out[y * 8 + x] = clamp8(static_cast<int>(std::lround(s + 128.0f)));
        }
    }
}

int encodeCategory(int v, uint32_t& bitsOut) {
    if (v == 0) { bitsOut = 0; return 0; }
    int av = v < 0 ? -v : v;
    int cat = 0;
    int t = av;
    while (t > 0) { t >>= 1; cat++; }
    bitsOut = (v > 0) ? static_cast<uint32_t>(v)
                      : static_cast<uint32_t>(v + (1 << cat) - 1);
    return cat;
}

void encodeJpegBlock(const float block[64], const uint8_t qtable[64],
                     const HuffEncCode dcTbl[256], const HuffEncCode acTbl[256],
                     int& prevDc, BitWriter& bw) {
    float dct[64];
    fdct8x8(block, dct);
    int zz[64];
    for (int i = 0; i < 64; ++i) {
        int q = static_cast<int>(std::lround(dct[i] / static_cast<float>(qtable[i])));
        zz[kZigZag[i]] = q;
    }

    int diff = zz[0] - prevDc;
    prevDc = zz[0];
    uint32_t cbits = 0;
    int cat = encodeCategory(diff, cbits);
    bw.putBits(dcTbl[cat].code, dcTbl[cat].len);
    if (cat > 0) bw.putBits(cbits, cat);

    int lastNz = 63;
    while (lastNz > 0 && zz[lastNz] == 0) lastNz--;

    int run = 0;
    for (int i = 1; i <= lastNz; ++i) {
        if (zz[i] == 0) {
            run++;
            if (run == 16) {
                bw.putBits(acTbl[0xF0].code, acTbl[0xF0].len);
                run = 0;
            }
        } else {
            int acCat = encodeCategory(zz[i], cbits);
            uint8_t sym = static_cast<uint8_t>((run << 4) | acCat);
            bw.putBits(acTbl[sym].code, acTbl[sym].len);
            bw.putBits(cbits, acCat);
            run = 0;
        }
    }
    if (lastNz < 63) {
        bw.putBits(acTbl[0x00].code, acTbl[0x00].len); // EOB
    }
}

bool encodeJpeg(const ImageData& img, int quality, std::vector<uint8_t>& out) {
    out.clear();
    quality = std::max(1, std::min(100, quality));
    int scale = (quality < 50) ? (5000 / quality) : (200 - quality * 2);

    uint8_t qY[64], qC[64];
    for (int i = 0; i < 64; ++i) {
        int yv = (kStdQuantY[i] * scale + 50) / 100;
        int cv = (kStdQuantC[i] * scale + 50) / 100;
        qY[i] = static_cast<uint8_t>(std::max(1, std::min(255, yv)));
        qC[i] = static_cast<uint8_t>(std::max(1, std::min(255, cv)));
    }

    HuffEncCode dcLum[256], dcChr[256], acLum[256], acChr[256];
    buildHuffEncTable(kDcLumBits, kDcLumVals, dcLum);
    buildHuffEncTable(kDcChrBits, kDcChrVals, dcChr);
    buildHuffEncTable(kAcLumBits, kAcLumVals, acLum);
    buildHuffEncTable(kAcChrBits, kAcChrVals, acChr);

    auto putMarker = [&](uint8_t m) { out.push_back(0xFF); out.push_back(m); };
    auto putBe16 = [&](uint16_t v) { out.push_back((v >> 8) & 0xFF); out.push_back(v & 0xFF); };

    // SOI + APP0 (JFIF)
    putMarker(0xD8);
    putMarker(0xE0);
    putBe16(16);
    const char jfif[5] = {'J','F','I','F',0};
    out.insert(out.end(), jfif, jfif + 5);
    out.push_back(1); out.push_back(1); out.push_back(0);
    putBe16(1); putBe16(1); out.push_back(0); out.push_back(0);

    // DQT (Y & C in zigzag order)
    auto writeDqt = [&](uint8_t id, const uint8_t qt[64]) {
        putMarker(0xDB);
        putBe16(67);
        out.push_back(id);
        for (int i = 0; i < 64; ++i) out.push_back(qt[kUnZigZag[i]]);
    };
    writeDqt(0, qY);
    writeDqt(1, qC);

    // SOF0 (Baseline 4:4:4 3 components)
    putMarker(0xC0);
    putBe16(17);
    out.push_back(8);
    putBe16(static_cast<uint16_t>(img.height));
    putBe16(static_cast<uint16_t>(img.width));
    out.push_back(3);
    out.push_back(1); out.push_back(0x11); out.push_back(0);
    out.push_back(2); out.push_back(0x11); out.push_back(1);
    out.push_back(3); out.push_back(0x11); out.push_back(1);

    // DHT x4
    auto writeDht = [&](uint8_t info, const uint8_t bits[16], const uint8_t* vals, size_t nVals) {
        putMarker(0xC4);
        putBe16(static_cast<uint16_t>(19 + nVals));
        out.push_back(info);
        out.insert(out.end(), bits, bits + 16);
        out.insert(out.end(), vals, vals + nVals);
    };
    writeDht(0x00, kDcLumBits, kDcLumVals, sizeof(kDcLumVals));
    writeDht(0x10, kAcLumBits, kAcLumVals, sizeof(kAcLumVals));
    writeDht(0x01, kDcChrBits, kDcChrVals, sizeof(kDcChrVals));
    writeDht(0x11, kAcChrBits, kAcChrVals, sizeof(kAcChrVals));

    // SOS
    putMarker(0xDA);
    putBe16(12);
    out.push_back(3);
    out.push_back(1); out.push_back(0x00);
    out.push_back(2); out.push_back(0x11);
    out.push_back(3); out.push_back(0x11);
    out.push_back(0); out.push_back(63); out.push_back(0);

    BitWriter bw{out, 0, 0};
    int dcY = 0, dcCb = 0, dcCr = 0;
    float by[64], bcb[64], bcr[64];

    for (int my = 0; my < img.height; my += 8) {
        for (int mx = 0; mx < img.width; mx += 8) {
            for (int dy = 0; dy < 8; ++dy) {
                int sy = std::min(my + dy, img.height - 1);
                const uint8_t* row = img.rowPtr(sy);
                for (int dx = 0; dx < 8; ++dx) {
                    int sx = std::min(mx + dx, img.width - 1);
                    const uint8_t* p = row + static_cast<size_t>(sx) * 4;
                    float r = p[0], g = p[1], b = p[2];
                    int k = dy * 8 + dx;
                    by[k]  =  0.299f * r + 0.587f * g + 0.114f * b - 128.0f;
                    bcb[k] = -0.168736f * r - 0.331264f * g + 0.5f * b;
                    bcr[k] =  0.5f * r - 0.418688f * g - 0.081312f * b;
                }
            }
            encodeJpegBlock(by,  qY, dcLum, acLum, dcY,  bw);
            encodeJpegBlock(bcb, qC, dcChr, acChr, dcCb, bw);
            encodeJpegBlock(bcr, qC, dcChr, acChr, dcCr, bw);
        }
    }
    bw.flush();
    putMarker(0xD9); // EOI
    return true;
}

// Baseline JPEG 解码器（支持灰度及 YCbCr 4:4:4 / 4:2:2 / 4:2:0 + DRI）
struct JpegHuffDec {
    int maxCode[17]{};
    int minCode[17]{};
    int valPtr[17]{};
    uint8_t vals[256]{};
    bool valid = false;

    void build(const uint8_t counts[16], const uint8_t* symbols) {
        int code = 0, k = 0;
        for (int len = 1; len <= 16; ++len) {
            if (counts[len - 1] == 0) {
                maxCode[len] = -1;
            } else {
                valPtr[len] = k;
                minCode[len] = code;
                for (int i = 0; i < counts[len - 1]; ++i) {
                    vals[k++] = symbols[k];
                }
                code += counts[len - 1];
                maxCode[len] = code - 1;
            }
            code <<= 1;
        }
        valid = true;
    }
};

struct JpegBitReader {
    const uint8_t* data;
    size_t len;
    size_t pos;
    uint32_t buf = 0;
    int bits = 0;
    bool eof = false;

    void fill() {
        while (bits < 24 && pos < len) {
            uint8_t b = data[pos++];
            if (b == 0xFF) {
                if (pos < len && data[pos] == 0x00) {
                    pos++; // byte stuffing
                } else {
                    pos--; // hit next marker
                    eof = true;
                    break;
                }
            }
            buf = (buf << 8) | b;
            bits += 8;
        }
    }

    int getBit() {
        if (bits == 0) fill();
        if (bits == 0) return 0;
        bits--;
        return static_cast<int>((buf >> bits) & 1u);
    }

    int getBits(int n) {
        if (n <= 0) return 0;
        if (bits < n) fill();
        if (bits < n) {
            int v = static_cast<int>(buf << (n - bits));
            bits = 0;
            return v & ((1 << n) - 1);
        }
        bits -= n;
        return static_cast<int>((buf >> bits) & ((1u << n) - 1u));
    }

    int decodeHuff(const JpegHuffDec& h) {
        int code = 0;
        for (int len = 1; len <= 16; ++len) {
            code = (code << 1) | getBit();
            if (code <= h.maxCode[len]) {
                int idx = h.valPtr[len] + (code - h.minCode[len]);
                return h.vals[idx & 255];
            }
        }
        return 0;
    }

    static int extendSign(int v, int n) {
        if (n <= 0) return 0;
        int vt = 1 << (n - 1);
        return (v < vt) ? (v + (-1 << n) + 1) : v;
    }
};

ImagePtr decodeJpeg(const uint8_t* data, size_t len) {
    if (len < 4 || data[0] != 0xFF || data[1] != 0xD8) return nullptr;

    uint16_t quant[4][64]{};
    JpegHuffDec dcHuff[4], acHuff[4];
    int width = 0, height = 0, numComp = 0;
    struct Comp { int id, hSamp, vSamp, qtId, dcId, acId, prevDc; } comps[4]{};
    int restartInterval = 0;

    size_t pos = 2;
    bool gotSos = false;
    while (pos + 2 <= len && !gotSos) {
        while (pos < len && data[pos] != 0xFF) pos++;
        while (pos < len && data[pos] == 0xFF) pos++;
        if (pos >= len) break;
        uint8_t marker = data[pos++];
        if (marker == 0xD9 || marker == 0x00) break;
        if (marker >= 0xD0 && marker <= 0xD7) continue;
        if (pos + 2 > len) break;
        uint16_t segLen = readBe16(data + pos);
        if (segLen < 2 || pos + segLen > len) break;
        const uint8_t* seg = data + pos + 2;
        size_t payLen = segLen - 2;

        if (marker == 0xDB) { // DQT
            size_t p = 0;
            while (p < payLen) {
                uint8_t info = seg[p++];
                int prec = (info >> 4) & 0xF;
                int id = info & 0xF;
                if (id >= 4) break;
                for (int i = 0; i < 64 && p < payLen; ++i) {
                    if (prec == 0) {
                        quant[id][kUnZigZag[i]] = seg[p++];
                    } else if (p + 1 < payLen) {
                        quant[id][kUnZigZag[i]] = readBe16(seg + p);
                        p += 2;
                    }
                }
            }
        } else if (marker == 0xC4) { // DHT
            size_t p = 0;
            while (p + 17 <= payLen) {
                uint8_t info = seg[p++];
                int cls = (info >> 4) & 0xF;
                int id = info & 0xF;
                const uint8_t* counts = seg + p;
                p += 16;
                int total = 0;
                for (int i = 0; i < 16; ++i) total += counts[i];
                if (p + total > payLen) break;
                if (id < 4) {
                    if (cls == 0) dcHuff[id].build(counts, seg + p);
                    else acHuff[id].build(counts, seg + p);
                }
                p += total;
            }
        } else if (marker == 0xC0) { // SOF0 Baseline
            if (payLen < 6) return nullptr;
            height = readBe16(seg + 1);
            width = readBe16(seg + 3);
            numComp = seg[5];
            if (numComp != 1 && numComp != 3) {
                setLastError("JPEG 仅支持 1/3 通道 Baseline");
                return nullptr;
            }
            for (int c = 0; c < numComp && 6 + c * 3 + 2 < static_cast<int>(payLen); ++c) {
                comps[c].id = seg[6 + c * 3];
                comps[c].hSamp = (seg[6 + c * 3 + 1] >> 4) & 0xF;
                comps[c].vSamp = seg[6 + c * 3 + 1] & 0xF;
                comps[c].qtId = seg[6 + c * 3 + 2] & 0x3;
                comps[c].prevDc = 0;
            }
        } else if (marker == 0xC2) {
            setLastError("暂不支持 Progressive JPEG，请使用 Baseline JPEG 或 PNG");
            return nullptr;
        } else if (marker == 0xDD && payLen >= 2) {
            restartInterval = readBe16(seg);
        } else if (marker == 0xDA) { // SOS
            if (payLen < 1) return nullptr;
            int ns = seg[0];
            for (int i = 0; i < ns && 1 + i * 2 + 1 < static_cast<int>(payLen); ++i) {
                int cid = seg[1 + i * 2];
                uint8_t tdta = seg[1 + i * 2 + 1];
                for (int c = 0; c < numComp; ++c) {
                    if (comps[c].id == cid) {
                        comps[c].dcId = (tdta >> 4) & 0x3;
                        comps[c].acId = tdta & 0x3;
                    }
                }
            }
            pos += segLen;
            gotSos = true;
            break;
        }
        pos += segLen;
    }

    if (!gotSos || width <= 0 || height <= 0 || width > 16384 || height > 16384) {
        setLastError("无效的 Baseline JPEG 数据");
        return nullptr;
    }

    int maxH = 1, maxV = 1;
    for (int c = 0; c < numComp; ++c) {
        maxH = std::max(maxH, comps[c].hSamp);
        maxV = std::max(maxV, comps[c].vSamp);
    }
    int mcuW = maxH * 8;
    int mcuH = maxV * 8;
    int mcusX = (width + mcuW - 1) / mcuW;
    int mcusY = (height + mcuH - 1) / mcuH;

    ImagePtr img = allocImage(width, height);
    if (!img) return nullptr;

    JpegBitReader br{data, len, pos, 0, 0, false};
    int mcuCount = 0;
    uint8_t compBuf[3][256]; // up to 16x16 per component in one MCU

    auto decodeBlock = [&](Comp& c, uint8_t outBlock[64]) {
        float coeffs[64]{};
        int t = br.decodeHuff(dcHuff[c.dcId]);
        int diff = JpegBitReader::extendSign(br.getBits(t), t);
        c.prevDc += diff;
        coeffs[0] = static_cast<float>(c.prevDc * quant[c.qtId][0]);

        for (int k = 1; k < 64; ) {
            int rs = br.decodeHuff(acHuff[c.acId]);
            int run = (rs >> 4) & 0xF;
            int sz = rs & 0xF;
            if (sz == 0) {
                if (run == 15) { k += 16; continue; }
                break; // EOB
            }
            k += run;
            if (k >= 64) break;
            int val = JpegBitReader::extendSign(br.getBits(sz), sz);
            int idx = kUnZigZag[k];
            coeffs[idx] = static_cast<float>(val * quant[c.qtId][idx]);
            k++;
        }
        idct8x8(coeffs, outBlock);
    };

    for (int my = 0; my < mcusY; ++my) {
        for (int mx = 0; mx < mcusX; ++mx) {
            if (restartInterval > 0 && mcuCount > 0 && (mcuCount % restartInterval) == 0) {
                br.bits = 0;
                br.buf = 0;
                br.eof = false;
                if (br.pos + 2 <= br.len && br.data[br.pos] == 0xFF &&
                    br.data[br.pos + 1] >= 0xD0 && br.data[br.pos + 1] <= 0xD7) {
                    br.pos += 2;
                }
                for (int c = 0; c < numComp; ++c) comps[c].prevDc = 0;
            }
            mcuCount++;

            for (int c = 0; c < numComp; ++c) {
                int cw = comps[c].hSamp * 8;
                for (int vy = 0; vy < comps[c].vSamp; ++vy) {
                    for (int hx = 0; hx < comps[c].hSamp; ++hx) {
                        uint8_t blk[64];
                        decodeBlock(comps[c], blk);
                        for (int r = 0; r < 8; ++r) {
                            std::memcpy(&compBuf[c][(vy * 8 + r) * cw + hx * 8], blk + r * 8, 8);
                        }
                    }
                }
            }

            for (int dy = 0; dy < mcuH; ++dy) {
                int py = my * mcuH + dy;
                if (py >= height) break;
                uint8_t* dstRow = img->mutableRowPtr(py);
                for (int dx = 0; dx < mcuW; ++dx) {
                    int px = mx * mcuW + dx;
                    if (px >= width) break;
                    uint8_t* p = dstRow + static_cast<size_t>(px) * 4;
                    if (numComp == 1) {
                        int yv = compBuf[0][(dy * comps[0].vSamp / maxV) * (comps[0].hSamp * 8)
                                            + (dx * comps[0].hSamp / maxH)];
                        p[0] = p[1] = p[2] = static_cast<uint8_t>(yv);
                        p[3] = 255;
                    } else {
                        int yv = compBuf[0][(dy * comps[0].vSamp / maxV) * (comps[0].hSamp * 8)
                                            + (dx * comps[0].hSamp / maxH)];
                        int cb = compBuf[1][(dy * comps[1].vSamp / maxV) * (comps[1].hSamp * 8)
                                            + (dx * comps[1].hSamp / maxH)] - 128;
                        int cr = compBuf[2][(dy * comps[2].vSamp / maxV) * (comps[2].hSamp * 8)
                                            + (dx * comps[2].hSamp / maxH)] - 128;
                        p[0] = clamp8(yv + ((359 * cr + 128) >> 8));
                        p[1] = clamp8(yv - ((88 * cb + 183 * cr + 128) >> 8));
                        p[2] = clamp8(yv + ((454 * cb + 128) >> 8));
                        p[3] = 255;
                    }
                }
            }
        }
    }
    return img;
}

// ==================== BMP 24/32-bit 兜底支持 ====================

ImagePtr decodeBmp(const uint8_t* data, size_t len) {
    if (len < 54 || data[0] != 'B' || data[1] != 'M') return nullptr;
    auto rd32 = [&](size_t off) -> uint32_t {
        return data[off] | (data[off + 1] << 8) | (data[off + 2] << 16) | (data[off + 3] << 24);
    };
    uint32_t pixOff = rd32(10);
    int32_t w = static_cast<int32_t>(rd32(18));
    int32_t h = static_cast<int32_t>(rd32(22));
    uint16_t bpp = static_cast<uint16_t>(data[28] | (data[29] << 8));
    bool topDown = (h < 0);
    if (h < 0) h = -h;
    if (w <= 0 || h <= 0 || (bpp != 24 && bpp != 32)) return nullptr;

    size_t srcStride = ((static_cast<size_t>(w) * (bpp / 8)) + 3) & ~size_t(3);
    if (pixOff + srcStride * h > len) return nullptr;

    ImagePtr img = allocImage(w, h);
    if (!img) return nullptr;
    for (int y = 0; y < h; ++y) {
        int sy = topDown ? y : (h - 1 - y);
        const uint8_t* s = data + pixOff + static_cast<size_t>(sy) * srcStride;
        uint8_t* d = img->mutableRowPtr(y);
        for (int x = 0; x < w; ++x) {
            d[x * 4 + 0] = s[x * (bpp / 8) + 2];
            d[x * 4 + 1] = s[x * (bpp / 8) + 1];
            d[x * 4 + 2] = s[x * (bpp / 8) + 0];
            d[x * 4 + 3] = (bpp == 32) ? s[x * 4 + 3] : 255;
        }
    }
    return img;
}

bool encodeBmp(const ImageData& img, std::vector<uint8_t>& out) {
    size_t rowBytes = static_cast<size_t>(img.width) * 4;
    uint32_t imgSize = static_cast<uint32_t>(rowBytes * img.height);
    uint32_t fileSize = 54 + imgSize;
    out.assign(fileSize, 0);
    out[0] = 'B'; out[1] = 'M';
    auto wr32 = [&](size_t off, uint32_t v) {
        out[off] = v & 0xFF; out[off + 1] = (v >> 8) & 0xFF;
        out[off + 2] = (v >> 16) & 0xFF; out[off + 3] = (v >> 24) & 0xFF;
    };
    wr32(2, fileSize);
    wr32(10, 54);
    wr32(14, 40);
    wr32(18, static_cast<uint32_t>(img.width));
    wr32(22, static_cast<uint32_t>(-img.height)); // top-down
    out[26] = 1;
    out[28] = 32;
    wr32(34, imgSize);
    for (int y = 0; y < img.height; ++y) {
        const uint8_t* s = img.rowPtr(y);
        uint8_t* d = out.data() + 54 + static_cast<size_t>(y) * rowBytes;
        for (int x = 0; x < img.width; ++x) {
            d[x * 4 + 0] = s[x * 4 + 2];
            d[x * 4 + 1] = s[x * 4 + 1];
            d[x * 4 + 2] = s[x * 4 + 0];
            d[x * 4 + 3] = s[x * 4 + 3];
        }
    }
    return true;
}

} // namespace

// ==================== 对外编解码接口 ====================

std::string encodeBase64(const uint8_t* data, size_t len) {
    static const char kTbl[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    out.reserve(((len + 2) / 3) * 4);
    size_t i = 0;
    while (i + 3 <= len) {
        uint32_t v = (data[i] << 16) | (data[i + 1] << 8) | data[i + 2];
        out.push_back(kTbl[(v >> 18) & 63]);
        out.push_back(kTbl[(v >> 12) & 63]);
        out.push_back(kTbl[(v >> 6) & 63]);
        out.push_back(kTbl[v & 63]);
        i += 3;
    }
    if (i < len) {
        uint32_t v = data[i] << 16;
        out.push_back(kTbl[(v >> 18) & 63]);
        if (i + 1 < len) {
            v |= data[i + 1] << 8;
            out.push_back(kTbl[(v >> 12) & 63]);
            out.push_back(kTbl[(v >> 6) & 63]);
            out.push_back('=');
        } else {
            out.push_back(kTbl[(v >> 12) & 63]);
            out.push_back('=');
            out.push_back('=');
        }
    }
    return out;
}

bool decodeBase64(const char* str, size_t len, std::vector<uint8_t>& out) {
    out.clear();
    if (!str || len == 0) return false;

    // 自动剥离 data:image/...;base64, 前缀
    const char* start = str;
    size_t rem = len;
    const char* comma = static_cast<const char*>(std::memchr(str, ',', std::min<size_t>(len, 64)));
    if (comma && std::strstr(str, "base64") != nullptr && comma > str) {
        rem = len - static_cast<size_t>(comma - str + 1);
        start = comma + 1;
    }

    static const int8_t kDec[256] = {
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,62,-1,-1,-1,63,
        52,53,54,55,56,57,58,59,60,61,-1,-1,-1,-2,-1,-1,
        -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,
        15,16,17,18,19,20,21,22,23,24,25,-1,-1,-1,-1,-1,
        -1,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,
        41,42,43,44,45,46,47,48,49,50,51,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1
    };

    out.reserve((rem * 3) / 4);
    uint32_t val = 0;
    int valb = -8;
    for (size_t i = 0; i < rem; ++i) {
        int8_t d = kDec[static_cast<uint8_t>(start[i])];
        if (d == -1) continue;
        if (d == -2) break;
        val = (val << 6) | static_cast<uint32_t>(d);
        valb += 6;
        if (valb >= 0) {
            out.push_back(static_cast<uint8_t>((val >> valb) & 0xFF));
            valb -= 8;
        }
    }
    return !out.empty();
}

ImagePtr decodeImageBytes(const uint8_t* data, size_t len) {
    if (!data || len < 8) {
        setLastError("图像字节数据为空或过短");
        return nullptr;
    }
    if (data[0] == 0x89 && data[1] == 'P' && data[2] == 'N' && data[3] == 'G') {
        return decodePng(data, len);
    }
    if (data[0] == 0xFF && data[1] == 0xD8) {
        return decodeJpeg(data, len);
    }
    if (data[0] == 'B' && data[1] == 'M') {
        return decodeBmp(data, len);
    }
    setLastError("不支持的图片格式（支持 PNG / JPEG / BMP）");
    return nullptr;
}

ImagePtr decodeImageFile(const char* path) {
    if (!path || !*path) {
        setLastError("文件路径为空");
        return nullptr;
    }
    std::ifstream ifs(path, std::ios::binary | std::ios::ate);
    if (!ifs) {
        setLastError(std::string("无法打开图片文件: ") + path);
        return nullptr;
    }
    std::streamsize sz = ifs.tellg();
    if (sz <= 0 || sz > 128 * 1024 * 1024) {
        setLastError("图片文件为空或过大");
        return nullptr;
    }
    std::vector<uint8_t> buf(static_cast<size_t>(sz));
    ifs.seekg(0, std::ios::beg);
    if (!ifs.read(reinterpret_cast<char*>(buf.data()), sz)) {
        setLastError("读取图片文件失败");
        return nullptr;
    }
    return decodeImageBytes(buf.data(), buf.size());
}

ImagePtr decodeImageBase64(const char* b64, size_t len) {
    std::vector<uint8_t> bytes;
    if (!decodeBase64(b64, len, bytes)) {
        setLastError("Base64 解码失败");
        return nullptr;
    }
    return decodeImageBytes(bytes.data(), bytes.size());
}

bool encodeImageBytes(const ImageData& img, const char* format, int quality, std::vector<uint8_t>& out) {
    if (!img.valid()) {
        setLastError("无效的图像对象");
        return false;
    }
    std::string fmt = format ? format : "png";
    for (char& c : fmt) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    if (fmt == "jpg" || fmt == "jpeg") {
        return encodeJpeg(img, quality <= 0 ? 90 : quality, out);
    }
    if (fmt == "bmp") {
        return encodeBmp(img, out);
    }
    return encodePng(img, out);
}

} // namespace apimg
