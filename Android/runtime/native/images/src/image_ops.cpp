#include "image_internal.h"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace apimg {

namespace {

inline uint8_t clamp8(int v) {
    return static_cast<uint8_t>(v < 0 ? 0 : (v > 255 ? 255 : v));
}

inline uint8_t rgbToGray(uint8_t r, uint8_t g, uint8_t b) {
    return static_cast<uint8_t>((77 * r + 150 * g + 29 * b + 128) >> 8);
}

struct ColorCandidate {
    uint8_t r = 0, g = 0, b = 0;
    uint8_t dr = 0, dg = 0, db = 0;
};

struct ColorRule {
    std::vector<ColorCandidate> items;
    bool match(uint8_t r, uint8_t g, uint8_t b, int simTol) const {
        for (const auto& c : items) {
            int tr = static_cast<int>(c.dr) + simTol;
            int tg = static_cast<int>(c.dg) + simTol;
            int tb = static_cast<int>(c.db) + simTol;
            if (std::abs(static_cast<int>(r) - static_cast<int>(c.r)) <= tr &&
                std::abs(static_cast<int>(g) - static_cast<int>(c.g)) <= tg &&
                std::abs(static_cast<int>(b) - static_cast<int>(c.b)) <= tb) {
                return true;
            }
        }
        return false;
    }
};

std::string trimStr(const std::string& s) {
    size_t a = 0, b = s.size();
    while (a < b && std::isspace(static_cast<unsigned char>(s[a]))) a++;
    while (b > a && std::isspace(static_cast<unsigned char>(s[b - 1]))) b--;
    return s.substr(a, b - a);
}

bool parseHexRgb(const std::string& raw, uint8_t& r, uint8_t& g, uint8_t& b) {
    std::string s = trimStr(raw);
    if (s.size() >= 2 && s[0] == '0' && (s[1] == 'x' || s[1] == 'X')) s = s.substr(2);
    else if (!s.empty() && s[0] == '#') s = s.substr(1);
    if (s.size() == 8) s = s.substr(2); // AARRGGBB -> RRGGBB
    if (s.size() != 6) return false;
    char* end = nullptr;
    unsigned long v = std::strtoul(s.c_str(), &end, 16);
    if (!end || *end != '\0') return false;
    r = static_cast<uint8_t>((v >> 16) & 0xFF);
    g = static_cast<uint8_t>((v >> 8) & 0xFF);
    b = static_cast<uint8_t>(v & 0xFF);
    return true;
}

bool parseColorRule(const std::string& spec, ColorRule& out) {
    out.items.clear();
    if (spec.empty()) return false;
    size_t start = 0;
    while (start <= spec.size()) {
        size_t bar = spec.find('|', start);
        std::string token = trimStr(bar == std::string::npos ? spec.substr(start) : spec.substr(start, bar - start));
        if (!token.empty()) {
            ColorCandidate cand{};
            size_t dash = token.find('-');
            if (dash == std::string::npos) {
                if (parseHexRgb(token, cand.r, cand.g, cand.b)) {
                    out.items.push_back(cand);
                }
            } else {
                std::string mainHex = token.substr(0, dash);
                std::string offHex = token.substr(dash + 1);
                if (parseHexRgb(mainHex, cand.r, cand.g, cand.b)) {
                    parseHexRgb(offHex, cand.dr, cand.dg, cand.db);
                    out.items.push_back(cand);
                }
            }
        }
        if (bar == std::string::npos) break;
        start = bar + 1;
    }
    return !out.items.empty();
}

inline int simToTolerance(float sim) {
    if (sim >= 1.0f) return 0;
    if (sim < 0.0f) sim = 0.0f;
    return static_cast<int>(std::lround((1.0f - sim) * 255.0f));
}

void clampRegion(const ImageData& img, int& x1, int& y1, int& x2, int& y2) {
    if (x1 < 0) x1 = 0;
    if (y1 < 0) y1 = 0;
    if (x2 <= 0 || x2 > img.width) x2 = img.width;
    if (y2 <= 0 || y2 > img.height) y2 = img.height;
}

std::vector<std::string> splitComma(const char* s) {
    std::vector<std::string> parts;
    if (!s) return parts;
    const char* cur = s;
    while (*cur) {
        const char* comma = std::strchr(cur, ',');
        if (!comma) {
            parts.push_back(trimStr(std::string(cur)));
            break;
        }
        parts.push_back(trimStr(std::string(cur, static_cast<size_t>(comma - cur))));
        cur = comma + 1;
    }
    return parts;
}

std::string upperStr(const char* s) {
    std::string r = s ? s : "";
    for (char& c : r) c = static_cast<char>(std::toupper(static_cast<unsigned char>(c)));
    return r;
}

int computeOtsuThreshold(const ImageData& img) {
    uint32_t hist[256]{};
    const uint64_t total = static_cast<uint64_t>(img.width) * static_cast<uint64_t>(img.height);
    if (total == 0) return 128;
    for (int y = 0; y < img.height; ++y) {
        const uint8_t* row = img.rowPtr(y);
        for (int x = 0; x < img.width; ++x) {
            hist[rgbToGray(row[x * 4], row[x * 4 + 1], row[x * 4 + 2])]++;
        }
    }
    double sum = 0.0;
    for (int i = 0; i < 256; ++i) sum += i * static_cast<double>(hist[i]);
    double sumB = 0.0;
    uint64_t wB = 0;
    double maxVar = -1.0;
    int bestT = 128;
    for (int t = 0; t < 256; ++t) {
        wB += hist[t];
        if (wB == 0) continue;
        uint64_t wF = total - wB;
        if (wF == 0) break;
        sumB += t * static_cast<double>(hist[t]);
        double mB = sumB / static_cast<double>(wB);
        double mF = (sum - sumB) / static_cast<double>(wF);
        double diff = mB - mF;
        double varBetween = static_cast<double>(wB) * static_cast<double>(wF) * diff * diff;
        if (varBetween > maxVar) {
            maxVar = varBetween;
            bestT = t;
        }
    }
    return bestT;
}

} // namespace

// ==================== 像素取色 / 单点比色 / 找色 / 多点比色找色 ====================

bool pixelHex(const ImageData& img, int x, int y, char* outHex7) {
    if (!img.valid() || x < 0 || y < 0 || x >= img.width || y >= img.height) {
        return false;
    }
    const uint8_t* p = img.rowPtr(y) + static_cast<size_t>(x) * 4;
    std::snprintf(outHex7, 7, "%02X%02X%02X", p[0], p[1], p[2]);
    return true;
}

bool cmpColor(const ImageData& img, int x, int y, const char* colorStr, float sim) {
    if (!img.valid() || !colorStr || x < 0 || y < 0 || x >= img.width || y >= img.height) {
        return false;
    }
    ColorRule rule;
    if (!parseColorRule(colorStr, rule)) return false;
    const uint8_t* p = img.rowPtr(y) + static_cast<size_t>(x) * 4;
    return rule.match(p[0], p[1], p[2], simToTolerance(sim));
}

bool findColor(const ImageData& img, int x1, int y1, int x2, int y2,
               const char* colorStr, float sim, int dir, int* outX, int* outY) {
    if (outX) *outX = -1;
    if (outY) *outY = -1;
    if (!img.valid() || !colorStr) return false;

    clampRegion(img, x1, y1, x2, y2);
    if (x2 <= x1 || y2 <= y1) return false;

    ColorRule rule;
    if (!parseColorRule(colorStr, rule)) return false;
    const int tol = simToTolerance(sim);

    const bool rightToLeft = (dir == 1 || dir == 3);
    const bool bottomToTop = (dir == 2 || dir == 3);

    const int yStart = bottomToTop ? (y2 - 1) : y1;
    const int yEnd   = bottomToTop ? (y1 - 1) : y2;
    const int yStep  = bottomToTop ? -1 : 1;

    const int xStart = rightToLeft ? (x2 - 1) : x1;
    const int xEnd   = rightToLeft ? (x1 - 1) : x2;
    const int xStep  = rightToLeft ? -1 : 1;

    for (int y = yStart; y != yEnd; y += yStep) {
        const uint8_t* row = img.rowPtr(y);
        for (int x = xStart; x != xEnd; x += xStep) {
            const uint8_t* p = row + static_cast<size_t>(x) * 4;
            if (rule.match(p[0], p[1], p[2], tol)) {
                if (outX) *outX = x;
                if (outY) *outY = y;
                return true;
            }
        }
    }
    return false;
}

int getColorCountInRegion(const ImageData& img, int x1, int y1, int x2, int y2,
                          const char* colorStr, float sim) {
    if (!img.valid() || !colorStr) return 0;
    clampRegion(img, x1, y1, x2, y2);
    if (x2 <= x1 || y2 <= y1) return 0;

    ColorRule rule;
    if (!parseColorRule(colorStr, rule)) return 0;
    const int tol = simToTolerance(sim);

    int count = 0;
    for (int y = y1; y < y2; ++y) {
        const uint8_t* row = img.rowPtr(y);
        for (int x = x1; x < x2; ++x) {
            const uint8_t* p = row + static_cast<size_t>(x) * 4;
            if (rule.match(p[0], p[1], p[2], tol)) count++;
        }
    }
    return count;
}

bool detectsMultiColors(const ImageData& img, const char* colors, float sim) {
    if (!img.valid() || !colors) return false;
    auto parts = splitComma(colors);
    if (parts.size() < 3 || (parts.size() % 3) != 0) return false;
    const int tol = simToTolerance(sim);

    for (size_t i = 0; i + 2 < parts.size(); i += 3) {
        int x = std::atoi(parts[i].c_str());
        int y = std::atoi(parts[i + 1].c_str());
        if (x < 0 || y < 0 || x >= img.width || y >= img.height) return false;
        ColorRule rule;
        if (!parseColorRule(parts[i + 2], rule)) return false;
        const uint8_t* p = img.rowPtr(y) + static_cast<size_t>(x) * 4;
        if (!rule.match(p[0], p[1], p[2], tol)) return false;
    }
    return true;
}

namespace {
struct OffsetColor {
    int dx;
    int dy;
    ColorRule rule;
};

bool parseMultiColorSpec(const char* colors, ColorRule& firstRule, std::vector<OffsetColor>& offsets) {
    auto parts = splitComma(colors);
    if (parts.empty()) return false;
    if (!parseColorRule(parts[0], firstRule)) return false;
    offsets.clear();
    for (size_t i = 1; i + 2 < parts.size(); i += 3) {
        OffsetColor oc{};
        oc.dx = std::atoi(parts[i].c_str());
        oc.dy = std::atoi(parts[i + 1].c_str());
        if (!parseColorRule(parts[i + 2], oc.rule)) return false;
        offsets.push_back(std::move(oc));
    }
    return true;
}
} // namespace

bool findMultiColors(const ImageData& img, int x1, int y1, int x2, int y2,
                     const char* colors, float sim, int dir, int* outX, int* outY) {
    if (outX) *outX = -1;
    if (outY) *outY = -1;
    if (!img.valid() || !colors) return false;
    clampRegion(img, x1, y1, x2, y2);
    if (x2 <= x1 || y2 <= y1) return false;

    ColorRule firstRule;
    std::vector<OffsetColor> offsets;
    if (!parseMultiColorSpec(colors, firstRule, offsets)) return false;
    const int tol = simToTolerance(sim);

    const bool rightToLeft = (dir == 1 || dir == 3);
    const bool bottomToTop = (dir == 2 || dir == 3);
    const int yStart = bottomToTop ? (y2 - 1) : y1;
    const int yEnd   = bottomToTop ? (y1 - 1) : y2;
    const int yStep  = bottomToTop ? -1 : 1;
    const int xStart = rightToLeft ? (x2 - 1) : x1;
    const int xEnd   = rightToLeft ? (x1 - 1) : x2;
    const int xStep  = rightToLeft ? -1 : 1;

    for (int y = yStart; y != yEnd; y += yStep) {
        const uint8_t* row = img.rowPtr(y);
        for (int x = xStart; x != xEnd; x += xStep) {
            const uint8_t* p = row + static_cast<size_t>(x) * 4;
            if (!firstRule.match(p[0], p[1], p[2], tol)) continue;

            bool allOk = true;
            for (const auto& oc : offsets) {
                int nx = x + oc.dx;
                int ny = y + oc.dy;
                if (nx < 0 || ny < 0 || nx >= img.width || ny >= img.height) {
                    allOk = false;
                    break;
                }
                const uint8_t* np = img.rowPtr(ny) + static_cast<size_t>(nx) * 4;
                if (!oc.rule.match(np[0], np[1], np[2], tol)) {
                    allOk = false;
                    break;
                }
            }
            if (allOk) {
                if (outX) *outX = x;
                if (outY) *outY = y;
                return true;
            }
        }
    }
    return false;
}

std::vector<ApPoint> findMultiColorsAll(const ImageData& img, int x1, int y1, int x2, int y2,
                                        const char* colors, float sim, int dir) {
    std::vector<ApPoint> results;
    if (!img.valid() || !colors) return results;
    clampRegion(img, x1, y1, x2, y2);
    if (x2 <= x1 || y2 <= y1) return results;

    ColorRule firstRule;
    std::vector<OffsetColor> offsets;
    if (!parseMultiColorSpec(colors, firstRule, offsets)) return results;
    const int tol = simToTolerance(sim);

    const bool rightToLeft = (dir == 1 || dir == 3);
    const bool bottomToTop = (dir == 2 || dir == 3);
    const int yStart = bottomToTop ? (y2 - 1) : y1;
    const int yEnd   = bottomToTop ? (y1 - 1) : y2;
    const int yStep  = bottomToTop ? -1 : 1;
    const int xStart = rightToLeft ? (x2 - 1) : x1;
    const int xEnd   = rightToLeft ? (x1 - 1) : x2;
    const int xStep  = rightToLeft ? -1 : 1;

    static constexpr size_t kMaxPoints = 4096;
    for (int y = yStart; y != yEnd && results.size() < kMaxPoints; y += yStep) {
        const uint8_t* row = img.rowPtr(y);
        for (int x = xStart; x != xEnd && results.size() < kMaxPoints; x += xStep) {
            const uint8_t* p = row + static_cast<size_t>(x) * 4;
            if (!firstRule.match(p[0], p[1], p[2], tol)) continue;

            bool allOk = true;
            for (const auto& oc : offsets) {
                int nx = x + oc.dx;
                int ny = y + oc.dy;
                if (nx < 0 || ny < 0 || nx >= img.width || ny >= img.height) {
                    allOk = false;
                    break;
                }
                const uint8_t* np = img.rowPtr(ny) + static_cast<size_t>(nx) * 4;
                if (!oc.rule.match(np[0], np[1], np[2], tol)) {
                    allOk = false;
                    break;
                }
            }
            if (allOk) {
                results.push_back(ApPoint{x, y});
            }
        }
    }
    return results;
}

// ==================== 图像几何变换与滤镜 ====================

ImagePtr resizeImage(const ImageData& img, int dstW, int dstH) {
    if (!img.valid() || dstW <= 0 || dstH <= 0) return nullptr;
    ImagePtr out = allocImage(dstW, dstH, img.displayId, img.frameSeq);
    if (!out) return nullptr;

    const double scaleX = static_cast<double>(img.width) / static_cast<double>(dstW);
    const double scaleY = static_cast<double>(img.height) / static_cast<double>(dstH);

    // 预计算水平映射坐标与定点权重 (0..256)
    std::vector<int> sx0(dstW), sx1(dstW), wx(dstW);
    for (int x = 0; x < dstW; ++x) {
        double fx = (x + 0.5) * scaleX - 0.5;
        int x0 = static_cast<int>(std::floor(fx));
        int x1 = x0 + 1;
        double frac = fx - x0;
        if (x0 < 0) { x0 = 0; frac = 0.0; }
        if (x1 >= img.width) x1 = img.width - 1;
        if (x0 >= img.width) x0 = img.width - 1;
        sx0[x] = x0;
        sx1[x] = x1;
        wx[x] = static_cast<int>(std::lround(frac * 256.0));
    }

    for (int y = 0; y < dstH; ++y) {
        double fy = (y + 0.5) * scaleY - 0.5;
        int y0 = static_cast<int>(std::floor(fy));
        int y1 = y0 + 1;
        double fracY = fy - y0;
        if (y0 < 0) { y0 = 0; fracY = 0.0; }
        if (y1 >= img.height) y1 = img.height - 1;
        if (y0 >= img.height) y0 = img.height - 1;
        int wy = static_cast<int>(std::lround(fracY * 256.0));
        int iwy = 256 - wy;

        const uint8_t* r0 = img.rowPtr(y0);
        const uint8_t* r1 = img.rowPtr(y1);
        uint8_t* dst = out->mutableRowPtr(y);

        for (int x = 0; x < dstW; ++x) {
            int w1 = wx[x];
            int w0 = 256 - w1;
            const uint8_t* p00 = r0 + static_cast<size_t>(sx0[x]) * 4;
            const uint8_t* p10 = r0 + static_cast<size_t>(sx1[x]) * 4;
            const uint8_t* p01 = r1 + static_cast<size_t>(sx0[x]) * 4;
            const uint8_t* p11 = r1 + static_cast<size_t>(sx1[x]) * 4;
            uint8_t* d = dst + static_cast<size_t>(x) * 4;
            for (int c = 0; c < 4; ++c) {
                int top = p00[c] * w0 + p10[c] * w1;
                int bot = p01[c] * w0 + p11[c] * w1;
                d[c] = static_cast<uint8_t>((top * iwy + bot * wy + 32768) >> 16);
            }
        }
    }
    return out;
}

ImagePtr rotateImage(const ImageData& img, int degree) {
    if (!img.valid()) return nullptr;
    int deg = ((degree % 360) + 360) % 360;

    if (deg == 0) {
        ImagePtr out = allocImage(img.width, img.height, img.displayId, img.frameSeq);
        if (!out) return nullptr;
        for (int y = 0; y < img.height; ++y) {
            std::memcpy(out->mutableRowPtr(y), img.rowPtr(y), static_cast<size_t>(img.width) * 4);
        }
        return out;
    }
    if (deg == 90) {
        ImagePtr out = allocImage(img.height, img.width, img.displayId, img.frameSeq);
        if (!out) return nullptr;
        for (int y = 0; y < img.height; ++y) {
            const uint8_t* srcRow = img.rowPtr(y);
            int dx = img.height - 1 - y;
            for (int x = 0; x < img.width; ++x) {
                std::memcpy(out->mutableRowPtr(x) + static_cast<size_t>(dx) * 4,
                            srcRow + static_cast<size_t>(x) * 4, 4);
            }
        }
        return out;
    }
    if (deg == 180) {
        ImagePtr out = allocImage(img.width, img.height, img.displayId, img.frameSeq);
        if (!out) return nullptr;
        for (int y = 0; y < img.height; ++y) {
            const uint8_t* srcRow = img.rowPtr(img.height - 1 - y);
            uint8_t* dstRow = out->mutableRowPtr(y);
            for (int x = 0; x < img.width; ++x) {
                std::memcpy(dstRow + static_cast<size_t>(x) * 4,
                            srcRow + static_cast<size_t>(img.width - 1 - x) * 4, 4);
            }
        }
        return out;
    }
    if (deg == 270) {
        ImagePtr out = allocImage(img.height, img.width, img.displayId, img.frameSeq);
        if (!out) return nullptr;
        for (int y = 0; y < img.height; ++y) {
            const uint8_t* srcRow = img.rowPtr(y);
            for (int x = 0; x < img.width; ++x) {
                int dy = img.width - 1 - x;
                std::memcpy(out->mutableRowPtr(dy) + static_cast<size_t>(y) * 4,
                            srcRow + static_cast<size_t>(x) * 4, 4);
            }
        }
        return out;
    }

    // 任意角度顺时针双线性旋转（自动计算外接包围盒）
    constexpr double kPi = 3.14159265358979323846;
    double rad = deg * kPi / 180.0;
    double cosA = std::cos(rad);
    double sinA = std::sin(rad);
    int dstW = std::max(1, static_cast<int>(std::ceil(std::abs(img.width * cosA) + std::abs(img.height * sinA))));
    int dstH = std::max(1, static_cast<int>(std::ceil(std::abs(img.width * sinA) + std::abs(img.height * cosA))));

    ImagePtr out = allocImage(dstW, dstH, img.displayId, img.frameSeq);
    if (!out) return nullptr;
    std::memset(out->mutableData, 0, static_cast<size_t>(dstW) * dstH * 4);

    double srcCx = (img.width - 1) * 0.5;
    double srcCy = (img.height - 1) * 0.5;
    double dstCx = (dstW - 1) * 0.5;
    double dstCy = (dstH - 1) * 0.5;

    for (int y = 0; y < dstH; ++y) {
        uint8_t* dstRow = out->mutableRowPtr(y);
        double dy = y - dstCy;
        for (int x = 0; x < dstW; ++x) {
            double dx = x - dstCx;
            double sx =  dx * cosA + dy * sinA + srcCx;
            double sy = -dx * sinA + dy * cosA + srcCy;
            int x0 = static_cast<int>(std::floor(sx));
            int y0 = static_cast<int>(std::floor(sy));
            if (x0 < 0 || y0 < 0 || x0 >= img.width || y0 >= img.height) continue;
            int x1 = std::min(x0 + 1, img.width - 1);
            int y1 = std::min(y0 + 1, img.height - 1);
            double fx = sx - x0;
            double fy = sy - y0;
            const uint8_t* p00 = img.rowPtr(y0) + static_cast<size_t>(x0) * 4;
            const uint8_t* p10 = img.rowPtr(y0) + static_cast<size_t>(x1) * 4;
            const uint8_t* p01 = img.rowPtr(y1) + static_cast<size_t>(x0) * 4;
            const uint8_t* p11 = img.rowPtr(y1) + static_cast<size_t>(x1) * 4;
            uint8_t* d = dstRow + static_cast<size_t>(x) * 4;
            for (int c = 0; c < 4; ++c) {
                double top = p00[c] * (1.0 - fx) + p10[c] * fx;
                double bot = p01[c] * (1.0 - fx) + p11[c] * fx;
                d[c] = clamp8(static_cast<int>(std::lround(top * (1.0 - fy) + bot * fy)));
            }
        }
    }
    return out;
}

ImagePtr grayscaleImage(const ImageData& img) {
    if (!img.valid()) return nullptr;
    ImagePtr out = allocImage(img.width, img.height, img.displayId, img.frameSeq);
    if (!out) return nullptr;
    for (int y = 0; y < img.height; ++y) {
        const uint8_t* src = img.rowPtr(y);
        uint8_t* dst = out->mutableRowPtr(y);
        for (int x = 0; x < img.width; ++x) {
            uint8_t g = rgbToGray(src[x * 4], src[x * 4 + 1], src[x * 4 + 2]);
            dst[x * 4 + 0] = g;
            dst[x * 4 + 1] = g;
            dst[x * 4 + 2] = g;
            dst[x * 4 + 3] = src[x * 4 + 3];
        }
    }
    return out;
}

ImagePtr applyThreshold(const ImageData& img, int threshold, int maxVal, const char* typ) {
    if (!img.valid()) return nullptr;
    ImagePtr out = allocImage(img.width, img.height, img.displayId, img.frameSeq);
    if (!out) return nullptr;

    std::string mode = upperStr(typ);
    uint8_t mv = clamp8(maxVal);
    int th = threshold;
    if (mode == "OTSU" || th < 0) {
        th = computeOtsuThreshold(img);
        mode = "BINARY";
    }
    uint8_t t8 = clamp8(th);

    enum Kind { K_BIN, K_BIN_INV, K_TRUNC, K_TOZERO, K_TOZERO_INV } kind = K_BIN;
    if (mode == "BINARY_INV" || mode == "THRESH_BINARY_INV") kind = K_BIN_INV;
    else if (mode == "TRUNC" || mode == "THRESH_TRUNC") kind = K_TRUNC;
    else if (mode == "TOZERO" || mode == "THRESH_TOZERO") kind = K_TOZERO;
    else if (mode == "TOZERO_INV" || mode == "THRESH_TOZERO_INV") kind = K_TOZERO_INV;

    for (int y = 0; y < img.height; ++y) {
        const uint8_t* src = img.rowPtr(y);
        uint8_t* dst = out->mutableRowPtr(y);
        for (int x = 0; x < img.width; ++x) {
            uint8_t g = rgbToGray(src[x * 4], src[x * 4 + 1], src[x * 4 + 2]);
            uint8_t v = 0;
            switch (kind) {
                case K_BIN:        v = (g > t8) ? mv : 0; break;
                case K_BIN_INV:    v = (g > t8) ? 0 : mv; break;
                case K_TRUNC:      v = (g > t8) ? t8 : g; break;
                case K_TOZERO:     v = (g > t8) ? g : 0; break;
                case K_TOZERO_INV: v = (g > t8) ? 0 : g; break;
            }
            dst[x * 4 + 0] = v;
            dst[x * 4 + 1] = v;
            dst[x * 4 + 2] = v;
            dst[x * 4 + 3] = src[x * 4 + 3];
        }
    }
    return out;
}

ImagePtr applyAdaptiveThreshold(const ImageData& img, double maxValue,
                                const char* adaptiveMethod, const char* thresholdType,
                                int blockSize, double cVal) {
    if (!img.valid()) return nullptr;
    if (blockSize < 3) blockSize = 3;
    if ((blockSize & 1) == 0) blockSize += 1;
    const int radius = blockSize / 2;
    const int w = img.width;
    const int h = img.height;
    const uint8_t mv = clamp8(static_cast<int>(std::lround(maxValue)));

    std::string am = upperStr(adaptiveMethod);
    std::string tt = upperStr(thresholdType);
    const bool isGaussian = (am.find("GAUSSIAN") != std::string::npos);
    const bool isInv = (tt.find("INV") != std::string::npos);

    // 1. 提取单通道灰度图
    std::vector<uint8_t> gray(static_cast<size_t>(w) * h);
    for (int y = 0; y < h; ++y) {
        const uint8_t* row = img.rowPtr(y);
        uint8_t* gRow = gray.data() + static_cast<size_t>(y) * w;
        for (int x = 0; x < w; ++x) {
            gRow[x] = rgbToGray(row[x * 4], row[x * 4 + 1], row[x * 4 + 2]);
        }
    }

    ImagePtr out = allocImage(w, h, img.displayId, img.frameSeq);
    if (!out) return nullptr;

    if (!isGaussian) {
        // MEAN_C：二维积分图，O(1) 任意窗口大小均值计算
        const int iw = w + 1;
        std::vector<uint64_t> integ(static_cast<size_t>(iw) * (h + 1), 0);
        for (int y = 0; y < h; ++y) {
            uint64_t rowSum = 0;
            const uint8_t* gRow = gray.data() + static_cast<size_t>(y) * w;
            uint64_t* cur = integ.data() + static_cast<size_t>(y + 1) * iw;
            const uint64_t* prev = integ.data() + static_cast<size_t>(y) * iw;
            for (int x = 0; x < w; ++x) {
                rowSum += gRow[x];
                cur[x + 1] = prev[x + 1] + rowSum;
            }
        }
        for (int y = 0; y < h; ++y) {
            int y0 = std::max(0, y - radius);
            int y1 = std::min(h - 1, y + radius);
            const uint8_t* gRow = gray.data() + static_cast<size_t>(y) * w;
            const uint8_t* srcRow = img.rowPtr(y);
            uint8_t* dstRow = out->mutableRowPtr(y);
            for (int x = 0; x < w; ++x) {
                int x0 = std::max(0, x - radius);
                int x1 = std::min(w - 1, x + radius);
                uint64_t sum = integ[static_cast<size_t>(y1 + 1) * iw + (x1 + 1)]
                             - integ[static_cast<size_t>(y0) * iw + (x1 + 1)]
                             - integ[static_cast<size_t>(y1 + 1) * iw + x0]
                             + integ[static_cast<size_t>(y0) * iw + x0];
                double area = static_cast<double>((x1 - x0 + 1) * (y1 - y0 + 1));
                double thresh = (static_cast<double>(sum) / area) - cVal;
                bool pass = static_cast<double>(gRow[x]) > thresh;
                uint8_t v = (isInv ? !pass : pass) ? mv : 0;
                dstRow[x * 4 + 0] = v;
                dstRow[x * 4 + 1] = v;
                dstRow[x * 4 + 2] = v;
                dstRow[x * 4 + 3] = srcRow[x * 4 + 3];
            }
        }
    } else {
        // GAUSSIAN_C：可分离 1D 水平 + 1D 垂直高斯滤波（比 2D 卷积快 blockSize 倍）
        double sigma = 0.3 * ((blockSize - 1) * 0.5 - 1.0) + 0.8;
        std::vector<float> kernel(blockSize);
        double kSum = 0.0;
        for (int i = -radius; i <= radius; ++i) {
            double val = std::exp(-(i * i) / (2.0 * sigma * sigma));
            kernel[i + radius] = static_cast<float>(val);
            kSum += val;
        }
        for (float& k : kernel) k = static_cast<float>(k / kSum);

        std::vector<float> tmp(static_cast<size_t>(w) * h);
        for (int y = 0; y < h; ++y) {
            const uint8_t* gRow = gray.data() + static_cast<size_t>(y) * w;
            float* tRow = tmp.data() + static_cast<size_t>(y) * w;
            for (int x = 0; x < w; ++x) {
                float acc = 0.0f;
                for (int k = -radius; k <= radius; ++k) {
                    int sx = std::max(0, std::min(w - 1, x + k));
                    acc += gRow[sx] * kernel[k + radius];
                }
                tRow[x] = acc;
            }
        }
        for (int y = 0; y < h; ++y) {
            const uint8_t* gRow = gray.data() + static_cast<size_t>(y) * w;
            const uint8_t* srcRow = img.rowPtr(y);
            uint8_t* dstRow = out->mutableRowPtr(y);
            for (int x = 0; x < w; ++x) {
                float acc = 0.0f;
                for (int k = -radius; k <= radius; ++k) {
                    int sy = std::max(0, std::min(h - 1, y + k));
                    acc += tmp[static_cast<size_t>(sy) * w + x] * kernel[k + radius];
                }
                bool pass = static_cast<double>(gRow[x]) > (static_cast<double>(acc) - cVal);
                uint8_t v = (isInv ? !pass : pass) ? mv : 0;
                dstRow[x * 4 + 0] = v;
                dstRow[x * 4 + 1] = v;
                dstRow[x * 4 + 2] = v;
                dstRow[x * 4 + 3] = srcRow[x * 4 + 3];
            }
        }
    }
    return out;
}

ImagePtr applyBinarization(const ImageData& img, int threshold) {
    return applyThreshold(img, threshold, 255, threshold < 0 ? "OTSU" : "BINARY");
}

} // namespace apimg
