#include "image_internal.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace apimg {

namespace {

inline uint8_t toGray(uint8_t r, uint8_t g, uint8_t b) {
    return static_cast<uint8_t>((77 * r + 150 * g + 29 * b + 128) >> 8);
}

struct Hit {
    int x;
    int y;
    float score;
};

struct Anchor {
    int dx;
    int dy;
    uint8_t c0;
    uint8_t c1;
    uint8_t c2;
};

struct PreparedTemplate {
    int w = 0;
    int h = 0;
    bool isGray = false;
    bool isTransparent = false;
    int validCount = 0;

    std::vector<uint8_t> pixels;
    std::vector<uint8_t> mask;

    double mean0 = 0.0, mean1 = 0.0, mean2 = 0.0;
    double normSq = 0.0;
    bool hasTexture = false;
    std::vector<Anchor> anchors;
};

struct RoiPlane {
    int w = 0;
    int h = 0;
    bool isGray = false;
    std::vector<uint8_t> pixels;
};

// O(1) 区域和积分图：用于单指令级均值早退（仅在非透明模板时启用）
struct IntegralFilter {
    int iw = 0;
    int ch = 1;
    std::vector<uint32_t> sum0;
    std::vector<uint32_t> sum1;
    std::vector<uint32_t> sum2;

    void build(const RoiPlane& roi) {
        iw = roi.w + 1;
        ch = roi.isGray ? 1 : 3;
        size_t sz = static_cast<size_t>(iw) * (roi.h + 1);
        sum0.assign(sz, 0);
        if (!roi.isGray) {
            sum1.assign(sz, 0);
            sum2.assign(sz, 0);
        }
        for (int y = 0; y < roi.h; ++y) {
            uint32_t r0 = 0, r1 = 0, r2 = 0;
            const uint8_t* p = roi.pixels.data() + static_cast<size_t>(y) * roi.w * ch;
            uint32_t* c0 = sum0.data() + static_cast<size_t>(y + 1) * iw;
            const uint32_t* p0 = sum0.data() + static_cast<size_t>(y) * iw;
            if (roi.isGray) {
                for (int x = 0; x < roi.w; ++x) {
                    r0 += p[x];
                    c0[x + 1] = p0[x + 1] + r0;
                }
            } else {
                uint32_t* c1 = sum1.data() + static_cast<size_t>(y + 1) * iw;
                uint32_t* c2 = sum2.data() + static_cast<size_t>(y + 1) * iw;
                const uint32_t* p1 = sum1.data() + static_cast<size_t>(y) * iw;
                const uint32_t* p2 = sum2.data() + static_cast<size_t>(y) * iw;
                for (int x = 0; x < roi.w; ++x) {
                    r0 += p[x * 3 + 0];
                    r1 += p[x * 3 + 1];
                    r2 += p[x * 3 + 2];
                    c0[x + 1] = p0[x + 1] + r0;
                    c1[x + 1] = p1[x + 1] + r1;
                    c2[x + 1] = p2[x + 1] + r2;
                }
            }
        }
    }

    inline uint32_t rectSum(const std::vector<uint32_t>& s, int x, int y, int tw, int th) const {
        const size_t y0 = static_cast<size_t>(y) * iw;
        const size_t y1 = static_cast<size_t>(y + th) * iw;
        return s[y1 + x + tw] - s[y0 + x + tw] - s[y1 + x] + s[y0 + x];
    }

    inline bool passMean(int x, int y, const PreparedTemplate& pt, int maxSumDiff) const {
        const double area = static_cast<double>(pt.w * pt.h);
        int d0 = std::abs(static_cast<int>(rectSum(sum0, x, y, pt.w, pt.h)) - static_cast<int>(pt.mean0 * area));
        if (d0 > maxSumDiff) return false;
        if (ch == 3) {
            int d1 = std::abs(static_cast<int>(rectSum(sum1, x, y, pt.w, pt.h)) - static_cast<int>(pt.mean1 * area));
            if (d0 + d1 > maxSumDiff) return false;
            int d2 = std::abs(static_cast<int>(rectSum(sum2, x, y, pt.w, pt.h)) - static_cast<int>(pt.mean2 * area));
            if (d0 + d1 + d2 > maxSumDiff) return false;
        }
        return true;
    }
};

void buildAnchorsAndStats(PreparedTemplate& pt) {
    const int n = pt.w * pt.h;
    const int ch = pt.isGray ? 1 : 3;
    if (pt.validCount == 0) return;

    double sum0 = 0.0, sum1 = 0.0, sum2 = 0.0;
    for (int i = 0; i < n; ++i) {
        if (!pt.mask[i]) continue;
        if (pt.isGray) {
            sum0 += pt.pixels[i];
        } else {
            sum0 += pt.pixels[i * 3 + 0];
            sum1 += pt.pixels[i * 3 + 1];
            sum2 += pt.pixels[i * 3 + 2];
        }
    }
    pt.mean0 = sum0 / pt.validCount;
    pt.mean1 = sum1 / pt.validCount;
    pt.mean2 = sum2 / pt.validCount;

    double varSum = 0.0;
    for (int i = 0; i < n; ++i) {
        if (!pt.mask[i]) continue;
        if (pt.isGray) {
            double d = pt.pixels[i] - pt.mean0;
            varSum += d * d;
        } else {
            double d0 = pt.pixels[i * 3 + 0] - pt.mean0;
            double d1 = pt.pixels[i * 3 + 1] - pt.mean1;
            double d2 = pt.pixels[i * 3 + 2] - pt.mean2;
            varSum += d0 * d0 + d1 * d1 + d2 * d2;
        }
    }
    pt.normSq = varSum;
    pt.hasTexture = (varSum / (static_cast<double>(pt.validCount) * ch)) > 16.0;

    // 挑选最多 16 个高对比度、空间均匀分布的锚点（前 4 个放极值点，后 12 个覆盖全区域）
    struct Cand { int x, y; double score; };
    std::vector<Cand> cands;
    int stepX = std::max(1, pt.w / 6);
    int stepY = std::max(1, pt.h / 6);
    for (int y = 0; y < pt.h; y += stepY) {
        for (int x = 0; x < pt.w; x += stepX) {
            int idx = y * pt.w + x;
            if (!pt.mask[idx]) continue;
            double dev = pt.isGray
                ? std::abs(pt.pixels[idx] - pt.mean0)
                : (std::abs(pt.pixels[idx * 3 + 0] - pt.mean0) +
                   std::abs(pt.pixels[idx * 3 + 1] - pt.mean1) +
                   std::abs(pt.pixels[idx * 3 + 2] - pt.mean2));
            cands.push_back(Cand{x, y, dev});
        }
    }
    std::sort(cands.begin(), cands.end(), [](const Cand& a, const Cand& b) {
        return a.score > b.score;
    });
    size_t maxAnchors = std::min<size_t>(16, cands.size());
    pt.anchors.clear();
    pt.anchors.reserve(maxAnchors);
    for (size_t i = 0; i < maxAnchors; ++i) {
        int idx = cands[i].y * pt.w + cands[i].x;
        Anchor a{};
        a.dx = cands[i].x;
        a.dy = cands[i].y;
        if (pt.isGray) {
            a.c0 = pt.pixels[idx];
        } else {
            a.c0 = pt.pixels[idx * 3 + 0];
            a.c1 = pt.pixels[idx * 3 + 1];
            a.c2 = pt.pixels[idx * 3 + 2];
        }
        pt.anchors.push_back(a);
    }
}

PreparedTemplate prepareTemplate(const ImageData& tpl, bool isGray, bool isTransparent) {
    PreparedTemplate pt;
    pt.w = tpl.width;
    pt.h = tpl.height;
    pt.isGray = isGray;
    pt.isTransparent = isTransparent;

    const int n = pt.w * pt.h;
    const int ch = isGray ? 1 : 3;
    pt.pixels.resize(static_cast<size_t>(n) * ch);
    pt.mask.assign(static_cast<size_t>(n), 1);

    uint8_t keyR = 0, keyG = 0, keyB = 0;
    if (isTransparent && tpl.valid()) {
        const uint8_t* p0 = tpl.rowPtr(0);
        keyR = p0[0]; keyG = p0[1]; keyB = p0[2];
    }

    for (int y = 0; y < pt.h; ++y) {
        const uint8_t* row = tpl.rowPtr(y);
        for (int x = 0; x < pt.w; ++x) {
            int idx = y * pt.w + x;
            const uint8_t* p = row + static_cast<size_t>(x) * 4;
            if (isTransparent && p[0] == keyR && p[1] == keyG && p[2] == keyB) {
                pt.mask[idx] = 0;
                continue;
            }
            pt.validCount++;
            if (isGray) {
                pt.pixels[idx] = toGray(p[0], p[1], p[2]);
            } else {
                pt.pixels[idx * 3 + 0] = p[0];
                pt.pixels[idx * 3 + 1] = p[1];
                pt.pixels[idx * 3 + 2] = p[2];
            }
        }
    }
    buildAnchorsAndStats(pt);
    return pt;
}

RoiPlane extractRoi(const ImageData& src, int x1, int y1, int rw, int rh, bool isGray) {
    RoiPlane rp;
    rp.w = rw;
    rp.h = rh;
    rp.isGray = isGray;
    const int ch = isGray ? 1 : 3;
    rp.pixels.resize(static_cast<size_t>(rw) * rh * ch);
    for (int y = 0; y < rh; ++y) {
        const uint8_t* srcRow = src.rowPtr(y1 + y) + static_cast<size_t>(x1) * 4;
        uint8_t* dstRow = rp.pixels.data() + static_cast<size_t>(y) * rw * ch;
        if (isGray) {
            for (int x = 0; x < rw; ++x) {
                dstRow[x] = toGray(srcRow[x * 4], srcRow[x * 4 + 1], srcRow[x * 4 + 2]);
            }
        } else {
            for (int x = 0; x < rw; ++x) {
                dstRow[x * 3 + 0] = srcRow[x * 4 + 0];
                dstRow[x * 3 + 1] = srcRow[x * 4 + 1];
                dstRow[x * 3 + 2] = srcRow[x * 4 + 2];
            }
        }
    }
    return rp;
}

RoiPlane downsampleRoi2x(const RoiPlane& src) {
    RoiPlane dst;
    dst.w = src.w / 2;
    dst.h = src.h / 2;
    dst.isGray = src.isGray;
    const int ch = src.isGray ? 1 : 3;
    dst.pixels.resize(static_cast<size_t>(dst.w) * dst.h * ch);
    for (int y = 0; y < dst.h; ++y) {
        const uint8_t* r0 = src.pixels.data() + static_cast<size_t>(y * 2) * src.w * ch;
        const uint8_t* r1 = src.pixels.data() + static_cast<size_t>(y * 2 + 1) * src.w * ch;
        uint8_t* d = dst.pixels.data() + static_cast<size_t>(y) * dst.w * ch;
        for (int x = 0; x < dst.w; ++x) {
            for (int c = 0; c < ch; ++c) {
                int s = r0[(x * 2) * ch + c] + r0[(x * 2 + 1) * ch + c]
                      + r1[(x * 2) * ch + c] + r1[(x * 2 + 1) * ch + c];
                d[x * ch + c] = static_cast<uint8_t>((s + 2) >> 2);
            }
        }
    }
    return dst;
}

PreparedTemplate downsampleTemplate2x(const PreparedTemplate& src) {
    PreparedTemplate dst;
    dst.w = src.w / 2;
    dst.h = src.h / 2;
    dst.isGray = src.isGray;
    dst.isTransparent = src.isTransparent;
    const int ch = src.isGray ? 1 : 3;
    dst.pixels.assign(static_cast<size_t>(dst.w) * dst.h * ch, 0);
    dst.mask.assign(static_cast<size_t>(dst.w) * dst.h, 0);

    for (int y = 0; y < dst.h; ++y) {
        for (int x = 0; x < dst.w; ++x) {
            int cnt = 0, s0 = 0, s1 = 0, s2 = 0;
            for (int dy = 0; dy < 2; ++dy) {
                for (int dx = 0; dx < 2; ++dx) {
                    int idx = (y * 2 + dy) * src.w + (x * 2 + dx);
                    if (!src.mask[idx]) continue;
                    cnt++;
                    if (src.isGray) s0 += src.pixels[idx];
                    else {
                        s0 += src.pixels[idx * 3 + 0];
                        s1 += src.pixels[idx * 3 + 1];
                        s2 += src.pixels[idx * 3 + 2];
                    }
                }
            }
            if (cnt == 0) continue;
            int dIdx = y * dst.w + x;
            dst.mask[dIdx] = 1;
            dst.validCount++;
            if (src.isGray) {
                dst.pixels[dIdx] = static_cast<uint8_t>(s0 / cnt);
            } else {
                dst.pixels[dIdx * 3 + 0] = static_cast<uint8_t>(s0 / cnt);
                dst.pixels[dIdx * 3 + 1] = static_cast<uint8_t>(s1 / cnt);
                dst.pixels[dIdx * 3 + 2] = static_cast<uint8_t>(s2 / cnt);
            }
        }
    }
    buildAnchorsAndStats(dst);
    return dst;
}

inline bool passAnchorQuickCheck(const RoiPlane& roi, const PreparedTemplate& pt,
                                 int rx, int ry, float minSadScore) {
    if (pt.anchors.empty()) return true;
    const int ch = pt.isGray ? 1 : 3;
    const int maxAnchorSad = static_cast<int>((1.0f - minSadScore) * 255.0f * ch * pt.anchors.size() * 1.25f) + 24;
    int sad = 0;
    if (pt.isGray) {
        for (const auto& a : pt.anchors) {
            uint8_t sv = roi.pixels[static_cast<size_t>(ry + a.dy) * roi.w + (rx + a.dx)];
            sad += std::abs(static_cast<int>(sv) - static_cast<int>(a.c0));
            if (sad > maxAnchorSad) return false;
        }
    } else {
        for (const auto& a : pt.anchors) {
            const uint8_t* sp = roi.pixels.data() + (static_cast<size_t>(ry + a.dy) * roi.w + (rx + a.dx)) * 3;
            sad += std::abs(static_cast<int>(sp[0]) - static_cast<int>(a.c0))
                 + std::abs(static_cast<int>(sp[1]) - static_cast<int>(a.c1))
                 + std::abs(static_cast<int>(sp[2]) - static_cast<int>(a.c2));
            if (sad > maxAnchorSad) return false;
        }
    }
    return true;
}

float evaluateMatchExact(const RoiPlane& roi, const PreparedTemplate& pt, int rx, int ry, float minSim) {
    const int ch = pt.isGray ? 1 : 3;
    const float minSadGuard = std::max(0.45f, minSim - 0.20f);
    if (!passAnchorQuickCheck(roi, pt, rx, ry, minSadGuard)) {
        return -1.0f;
    }

    const int64_t maxTotalSad = static_cast<int64_t>((1.0f - minSadGuard) * 255.0f * ch * pt.validCount) + 64;
    int64_t sad = 0;

    if (!pt.hasTexture) {
        for (int ty = 0; ty < pt.h; ++ty) {
            const uint8_t* sRow = roi.pixels.data() + (static_cast<size_t>(ry + ty) * roi.w + rx) * ch;
            const uint8_t* tRow = pt.pixels.data() + static_cast<size_t>(ty) * pt.w * ch;
            const uint8_t* mRow = pt.mask.data() + static_cast<size_t>(ty) * pt.w;
            if (pt.isGray) {
                for (int tx = 0; tx < pt.w; ++tx) {
                    if (pt.isTransparent && !mRow[tx]) continue;
                    sad += std::abs(static_cast<int>(sRow[tx]) - static_cast<int>(tRow[tx]));
                }
            } else {
                for (int tx = 0; tx < pt.w; ++tx) {
                    if (pt.isTransparent && !mRow[tx]) continue;
                    const int o = tx * 3;
                    sad += std::abs(static_cast<int>(sRow[o])     - static_cast<int>(tRow[o]))
                         + std::abs(static_cast<int>(sRow[o + 1]) - static_cast<int>(tRow[o + 1]))
                         + std::abs(static_cast<int>(sRow[o + 2]) - static_cast<int>(tRow[o + 2]));
                }
            }
            if (sad > maxTotalSad) return -1.0f;
        }
        return 1.0f - static_cast<float>(sad) / (255.0f * ch * pt.validCount);
    }

    uint64_t sumS0 = 0, sumS1 = 0, sumS2 = 0;
    uint64_t sumSS = 0;
    uint64_t sumST = 0;

    for (int ty = 0; ty < pt.h; ++ty) {
        const uint8_t* sRow = roi.pixels.data() + (static_cast<size_t>(ry + ty) * roi.w + rx) * ch;
        const uint8_t* tRow = pt.pixels.data() + static_cast<size_t>(ty) * pt.w * ch;
        const uint8_t* mRow = pt.mask.data() + static_cast<size_t>(ty) * pt.w;
        if (pt.isGray) {
            if (!pt.isTransparent) {
                for (int tx = 0; tx < pt.w; ++tx) {
                    uint32_t sv = sRow[tx];
                    uint32_t tv = tRow[tx];
                    sad += std::abs(static_cast<int>(sv) - static_cast<int>(tv));
                    sumS0 += sv;
                    sumSS += sv * sv;
                    sumST += sv * tv;
                }
            } else {
                for (int tx = 0; tx < pt.w; ++tx) {
                    if (!mRow[tx]) continue;
                    uint32_t sv = sRow[tx];
                    uint32_t tv = tRow[tx];
                    sad += std::abs(static_cast<int>(sv) - static_cast<int>(tv));
                    sumS0 += sv;
                    sumSS += sv * sv;
                    sumST += sv * tv;
                }
            }
        } else {
            if (!pt.isTransparent) {
                for (int tx = 0; tx < pt.w; ++tx) {
                    const int o = tx * 3;
                    uint32_t s0 = sRow[o], s1 = sRow[o + 1], s2 = sRow[o + 2];
                    uint32_t t0 = tRow[o], t1 = tRow[o + 1], t2 = tRow[o + 2];
                    sad += std::abs(static_cast<int>(s0) - static_cast<int>(t0))
                         + std::abs(static_cast<int>(s1) - static_cast<int>(t1))
                         + std::abs(static_cast<int>(s2) - static_cast<int>(t2));
                    sumS0 += s0; sumS1 += s1; sumS2 += s2;
                    sumSS += s0 * s0 + s1 * s1 + s2 * s2;
                    sumST += s0 * t0 + s1 * t1 + s2 * t2;
                }
            } else {
                for (int tx = 0; tx < pt.w; ++tx) {
                    if (!mRow[tx]) continue;
                    const int o = tx * 3;
                    uint32_t s0 = sRow[o], s1 = sRow[o + 1], s2 = sRow[o + 2];
                    uint32_t t0 = tRow[o], t1 = tRow[o + 1], t2 = tRow[o + 2];
                    sad += std::abs(static_cast<int>(s0) - static_cast<int>(t0))
                         + std::abs(static_cast<int>(s1) - static_cast<int>(t1))
                         + std::abs(static_cast<int>(s2) - static_cast<int>(t2));
                    sumS0 += s0; sumS1 += s1; sumS2 += s2;
                    sumSS += s0 * s0 + s1 * s1 + s2 * s2;
                    sumST += s0 * t0 + s1 * t1 + s2 * t2;
                }
            }
        }
        if (sad > maxTotalSad) return -1.0f;
    }

    const double invN = 1.0 / static_cast<double>(pt.validCount);
    double cov, varS;
    if (pt.isGray) {
        double dS0 = static_cast<double>(sumS0);
        cov = static_cast<double>(sumST) - dS0 * pt.mean0;
        varS = static_cast<double>(sumSS) - dS0 * (dS0 * invN);
    } else {
        double dS0 = static_cast<double>(sumS0);
        double dS1 = static_cast<double>(sumS1);
        double dS2 = static_cast<double>(sumS2);
        cov = static_cast<double>(sumST) - (dS0 * pt.mean0 + dS1 * pt.mean1 + dS2 * pt.mean2);
        varS = static_cast<double>(sumSS) - (dS0 * dS0 + dS1 * dS1 + dS2 * dS2) * invN;
    }

    if (varS <= 1e-6 || cov <= 0.0) return -1.0f;
    double denom = std::sqrt(varS * pt.normSq);
    if (denom <= 1e-6) return -1.0f;
    float ncc = static_cast<float>(cov / denom);
    float sadScore = 1.0f - static_cast<float>(sad) / (255.0f * ch * pt.validCount);
    return std::min(ncc, sadScore + 0.12f);
}

std::vector<Hit> applyNms(std::vector<Hit>& hits, int nmsX, int nmsY, size_t maxKeep) {
    std::sort(hits.begin(), hits.end(), [](const Hit& a, const Hit& b) {
        return a.score > b.score;
    });
    std::vector<Hit> kept;
    kept.reserve(std::min(hits.size(), maxKeep));
    for (const auto& h : hits) {
        bool overlap = false;
        for (const auto& k : kept) {
            if (std::abs(h.x - k.x) < nmsX && std::abs(h.y - k.y) < nmsY) {
                overlap = true;
                break;
            }
        }
        if (!overlap) {
            kept.push_back(h);
            if (kept.size() >= maxKeep) break;
        }
    }
    return kept;
}

// 粗层全扫 + 积分图 O(1) 均值剪枝 + 局部峰值 NMS 压缩候选集
std::vector<Hit> scanLevelFull(const RoiPlane& roi, const PreparedTemplate& pt,
                               float minSim, bool findAll, size_t maxKeep) {
    const int maxX = roi.w - pt.w;
    const int maxY = roi.h - pt.h;
    if (maxX < 0 || maxY < 0 || pt.validCount == 0) return {};

    IntegralFilter integ;
    const bool useInteg = (!pt.isTransparent);
    const int ch = pt.isGray ? 1 : 3;
    const float minSadGuard = std::max(0.45f, minSim - 0.20f);
    const int maxSumDiff = static_cast<int>((1.0f - minSadGuard) * 255.0f * ch * pt.w * pt.h) + 128;
    if (useInteg) {
        integ.build(roi);
    }

    std::vector<Hit> raw;
    for (int ry = 0; ry <= maxY; ++ry) {
        for (int rx = 0; rx <= maxX; ++rx) {
            if (useInteg && !integ.passMean(rx, ry, pt, maxSumDiff)) {
                continue;
            }
            float s = evaluateMatchExact(roi, pt, rx, ry, minSim);
            if (s >= minSim) {
                raw.push_back(Hit{rx, ry, s});
            }
        }
    }
    if (raw.empty()) return raw;
    int nmsX = std::max(3, pt.w / 3);
    int nmsY = std::max(3, pt.h / 3);
    return applyNms(raw, nmsX, nmsY, findAll ? maxKeep : std::min<size_t>(maxKeep, 48));
}

// 从上一级粗候选坐标在当前级 2x 放大邻域精查
std::vector<Hit> refineFromCoarse(const RoiPlane& roi, const PreparedTemplate& pt,
                                  const std::vector<Hit>& coarseHits,
                                  float minSim, bool findAll, size_t maxKeep) {
    const int maxX = roi.w - pt.w;
    const int maxY = roi.h - pt.h;
    if (maxX < 0 || maxY < 0 || coarseHits.empty()) return {};

    std::vector<uint8_t> visited(static_cast<size_t>(maxX + 1) * (maxY + 1), 0);
    std::vector<Hit> refined;
    Hit best{-1, -1, -1.0f};

    for (const auto& ch : coarseHits) {
        int fy0 = std::max(0, ch.y * 2 - 2);
        int fy1 = std::min(maxY, ch.y * 2 + 2);
        int fx0 = std::max(0, ch.x * 2 - 2);
        int fx1 = std::min(maxX, ch.x * 2 + 2);
        for (int fy = fy0; fy <= fy1; ++fy) {
            for (int fx = fx0; fx <= fx1; ++fx) {
                size_t idx = static_cast<size_t>(fy) * (maxX + 1) + fx;
                if (visited[idx]) continue;
                visited[idx] = 1;
                float s = evaluateMatchExact(roi, pt, fx, fy, minSim);
                if (s >= minSim) {
                    if (findAll) {
                        refined.push_back(Hit{fx, fy, s});
                    } else if (s > best.score) {
                        best = Hit{fx, fy, s};
                    }
                }
            }
        }
        if (!findAll && best.score >= 0.992f) {
            break;
        }
    }

    if (!findAll) {
        if (best.x >= 0) refined.push_back(best);
        return refined;
    }
    return applyNms(refined, std::max(4, pt.w / 2), std::max(4, pt.h / 2), maxKeep);
}

std::vector<Hit> matchCore(const ImageData& src, int x1, int y1, int x2, int y2,
                           const ImageData& tpl, bool isGray, bool isTransparent,
                           float sim, bool findAll) {
    std::vector<Hit> out;
    if (!src.valid() || !tpl.valid()) return out;

    if (x1 < 0) x1 = 0;
    if (y1 < 0) y1 = 0;
    if (x2 <= 0 || x2 > src.width) x2 = src.width;
    if (y2 <= 0 || y2 > src.height) y2 = src.height;

    const int rw = x2 - x1;
    const int rh = y2 - y1;
    if (rw < tpl.width || rh < tpl.height) return out;
    sim = std::max(0.1f, std::min(1.0f, sim));

    PreparedTemplate pt0 = prepareTemplate(tpl, isGray, isTransparent);
    if (pt0.validCount == 0) return out;

    RoiPlane roi0 = extractRoi(src, x1, y1, rw, rh, isGray);
    std::vector<Hit> localHits;

    const bool usePyr4 = (pt0.w >= 32 && pt0.h >= 32 && rw >= 128 && rh >= 128);
    const bool usePyr2 = (pt0.w >= 16 && pt0.h >= 16 && rw >= 64 && rh >= 64);

    if (usePyr4) {
        // 3 级金字塔：4x 极速初筛 -> 2x 精修 -> 1x 像素级精确锁定
        RoiPlane roi1 = downsampleRoi2x(roi0);
        PreparedTemplate pt1 = downsampleTemplate2x(pt0);
        RoiPlane roi2 = downsampleRoi2x(roi1);
        PreparedTemplate pt2 = downsampleTemplate2x(pt1);

        if (pt2.validCount > 0) {
            float min4 = std::max(0.40f, sim - 0.22f);
            float min2 = std::max(0.45f, sim - 0.14f);
            auto h4 = scanLevelFull(roi2, pt2, min4, true, findAll ? 512 : 64);
            auto h2 = refineFromCoarse(roi1, pt1, h4, min2, true, findAll ? 512 : 32);
            localHits = refineFromCoarse(roi0, pt0, h2, sim, findAll, 512);
        } else {
            localHits = scanLevelFull(roi0, pt0, sim, findAll, 512);
        }
    } else if (usePyr2) {
        RoiPlane roi1 = downsampleRoi2x(roi0);
        PreparedTemplate pt1 = downsampleTemplate2x(pt0);
        if (pt1.validCount > 0) {
            float min2 = std::max(0.42f, sim - 0.16f);
            auto h2 = scanLevelFull(roi1, pt1, min2, true, findAll ? 512 : 48);
            localHits = refineFromCoarse(roi0, pt0, h2, sim, findAll, 512);
        } else {
            localHits = scanLevelFull(roi0, pt0, sim, findAll, 512);
        }
    } else {
        // 小模板：O(1) 积分图均值剪枝 + 锚点早退直扫
        localHits = scanLevelFull(roi0, pt0, sim, findAll, 512);
        if (!findAll && localHits.size() > 1) {
            localHits.resize(1);
        }
    }

    out.reserve(localHits.size());
    for (const auto& h : localHits) {
        out.push_back(Hit{x1 + h.x, y1 + h.y, h.score});
    }
    return out;
}

} // namespace

bool findImageInImage(const ImageData& src, int x1, int y1, int x2, int y2,
                      const ImageData& tpl, bool isGray, bool isTransparent,
                      float sim, int* outX, int* outY) {
    if (outX) *outX = -1;
    if (outY) *outY = -1;
    auto hits = matchCore(src, x1, y1, x2, y2, tpl, isGray, isTransparent, sim, false);
    if (hits.empty()) return false;
    if (outX) *outX = hits[0].x;
    if (outY) *outY = hits[0].y;
    return true;
}

std::vector<ApPoint> findImageAllInImage(const ImageData& src, int x1, int y1, int x2, int y2,
                                         const ImageData& tpl, bool isGray, bool isTransparent,
                                         float sim) {
    auto hits = matchCore(src, x1, y1, x2, y2, tpl, isGray, isTransparent, sim, true);
    std::vector<ApPoint> pts;
    pts.reserve(hits.size());
    for (const auto& h : hits) {
        pts.push_back(ApPoint{h.x, h.y});
    }
    return pts;
}

} // namespace apimg
