#include "ppocr_api.h"

#include "cpu.h"
#include "mat.h"
#include "net.h"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <sys/stat.h>
#include <vector>

#if defined(_OPENMP)
#include <omp.h>
#endif

namespace {

thread_local std::string g_lastErr;

void setLastErr(const std::string& msg) {
    g_lastErr = msg;
}

bool fileExists(const std::string& path) {
    struct stat st {};
    return ::stat(path.c_str(), &st) == 0 && S_ISREG(st.st_mode);
}

bool dirHasModels(const std::string& dir) {
    return fileExists(dir + "/det.param") &&
           fileExists(dir + "/det.bin") &&
           fileExists(dir + "/rec.param") &&
           fileExists(dir + "/rec.bin") &&
           fileExists(dir + "/dict.txt");
}

std::string toLowerAscii(const char* s) {
    if (!s) return "";
    std::string out(s);
    for (char& c : out) {
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
    }
    return out;
}

struct PpocrConfig {
    float detThresh = 0.25f;
    float boxThresh = 0.50f;
    float unclipRatio = 1.65f;
    int targetSize = 736;
};

void loadMetaIni(const std::string& path, PpocrConfig& cfg) {
    FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) return;
    char line[256];
    while (std::fgets(line, sizeof(line), f)) {
        char* eq = std::strchr(line, '=');
        if (!eq) continue;
        *eq = '\0';
        const char* k = line;
        const char* v = eq + 1;
        while (*k == ' ' || *k == '\t') ++k;
        if (std::strncmp(k, "det_thresh", 10) == 0) {
            float val = std::strtof(v, nullptr);
            if (val > 0.01f && val < 0.99f) cfg.detThresh = val;
        } else if (std::strncmp(k, "box_thresh", 10) == 0) {
            float val = std::strtof(v, nullptr);
            if (val > 0.01f && val < 0.99f) cfg.boxThresh = val;
        } else if (std::strncmp(k, "unclip_ratio", 12) == 0) {
            float val = std::strtof(v, nullptr);
            if (val >= 1.0f && val <= 3.5f) cfg.unclipRatio = val;
        } else if (std::strncmp(k, "target_size", 11) == 0) {
            int val = std::atoi(v);
            if (val >= 320 && val <= 1920) cfg.targetSize = val;
        }
    }
    std::fclose(f);
}

bool loadDictFile(const std::string& path, std::vector<std::string>& dict) {
    FILE* f = std::fopen(path.c_str(), "rb");
    if (!f) return false;
    dict.clear();
    dict.reserve(19000);
    std::string cur;
    char buf[4096];
    while (true) {
        size_t n = std::fread(buf, 1, sizeof(buf), f);
        if (n == 0) break;
        for (size_t i = 0; i < n; ++i) {
            char c = buf[i];
            if (c == '\n') {
                if (!cur.empty() && cur.back() == '\r') cur.pop_back();
                dict.push_back(cur);
                cur.clear();
            } else {
                cur.push_back(c);
            }
        }
    }
    if (!cur.empty()) {
        if (cur.back() == '\r') cur.pop_back();
        if (!cur.empty()) dict.push_back(cur);
    }
    std::fclose(f);
    // Strip UTF-8 BOM on first entry if present
    if (!dict.empty() && dict[0].size() >= 3 &&
        static_cast<uint8_t>(dict[0][0]) == 0xEF &&
        static_cast<uint8_t>(dict[0][1]) == 0xBB &&
        static_cast<uint8_t>(dict[0][2]) == 0xBF) {
        dict[0].erase(0, 3);
    }
    return !dict.empty();
}

// ---------- Color Filter Parsing ("FFFFFF", "FFFFFF-101010", "c1|c2-tol") ----------

struct ColorRule {
    int r = 0, g = 0, b = 0;
    int dr = 10, dg = 10, db = 10;
};

int hexVal(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

bool parseHexRgb(const char* s, size_t len, int& r, int& g, int& b) {
    if (len >= 2 && s[0] == '0' && (s[1] == 'x' || s[1] == 'X')) {
        s += 2;
        len -= 2;
    } else if (len >= 1 && s[0] == '#') {
        s += 1;
        len -= 1;
    }
    if (len != 6) return false;
    int h[6];
    for (int i = 0; i < 6; ++i) {
        h[i] = hexVal(s[i]);
        if (h[i] < 0) return false;
    }
    r = (h[0] << 4) | h[1];
    g = (h[2] << 4) | h[3];
    b = (h[4] << 4) | h[5];
    return true;
}

std::vector<ColorRule> parseColorRules(const char* colorStr) {
    std::vector<ColorRule> rules;
    if (!colorStr || !colorStr[0]) return rules;

    const char* p = colorStr;
    while (*p) {
        while (*p == ' ' || *p == '\t' || *p == '|') ++p;
        if (!*p) break;
        const char* end = p;
        while (*end && *end != '|') ++end;

        // Trim trailing whitespace
        const char* segEnd = end;
        while (segEnd > p && (segEnd[-1] == ' ' || segEnd[-1] == '\t')) --segEnd;

        // Find '-' or ',' separator for tolerance
        const char* sep = nullptr;
        for (const char* q = p; q < segEnd; ++q) {
            if (*q == '-' || *q == ',') {
                sep = q;
                break;
            }
        }
        ColorRule rule;
        if (sep) {
            if (parseHexRgb(p, static_cast<size_t>(sep - p), rule.r, rule.g, rule.b)) {
                int dr = 10, dg = 10, db = 10;
                if (parseHexRgb(sep + 1, static_cast<size_t>(segEnd - (sep + 1)), dr, dg, db)) {
                    rule.dr = dr;
                    rule.dg = dg;
                    rule.db = db;
                }
                rules.push_back(rule);
            }
        } else {
            if (parseHexRgb(p, static_cast<size_t>(segEnd - p), rule.r, rule.g, rule.b)) {
                rule.dr = rule.dg = rule.db = 10;
                rules.push_back(rule);
            }
        }
        p = (*end == '|') ? (end + 1) : end;
    }
    return rules;
}

// Anti-aliased soft color mask: matching pixels -> crisp black (0,0,0),
// near-matching font halo -> smooth grayscale, background -> pure white (255,255,255).
void applyColorFilter(
    const uint8_t* srcRgba,
    int width,
    int height,
    int srcStride,
    const std::vector<ColorRule>& rules,
    std::vector<uint8_t>& outRgba
) {
    outRgba.resize(static_cast<size_t>(width) * static_cast<size_t>(height) * 4u);
    const int kSoftHalo = 28;
    const size_t nRules = rules.size();
    const ColorRule* rPtr = rules.data();

    for (int y = 0; y < height; ++y) {
        const uint8_t* sRow = srcRgba + static_cast<size_t>(y) * static_cast<size_t>(srcStride);
        uint8_t* dRow = outRgba.data() + static_cast<size_t>(y) * static_cast<size_t>(width) * 4u;
        for (int x = 0; x < width; ++x) {
            const int sr = sRow[x * 4 + 0];
            const int sg = sRow[x * 4 + 1];
            const int sb = sRow[x * 4 + 2];

            int bestExcess = kSoftHalo + 1;
            for (size_t i = 0; i < nRules; ++i) {
                const ColorRule& c = rPtr[i];
                int er = std::abs(sr - c.r) - c.dr;
                int eg = std::abs(sg - c.g) - c.dg;
                int eb = std::abs(sb - c.b) - c.db;
                int ex = er;
                if (eg > ex) ex = eg;
                if (eb > ex) ex = eb;
                if (ex <= 0) {
                    bestExcess = 0;
                    break;
                }
                if (ex < bestExcess) bestExcess = ex;
            }

            uint8_t v = 255;
            if (bestExcess <= 0) {
                v = 0;
            } else if (bestExcess < kSoftHalo) {
                v = static_cast<uint8_t>((bestExcess * 255) / kSoftHalo);
            }
            dRow[x * 4 + 0] = v;
            dRow[x * 4 + 1] = v;
            dRow[x * 4 + 2] = v;
            dRow[x * 4 + 3] = 255;
        }
    }
}

// ---------- Pure C++ Geometry: Convex Hull & Oriented MinAreaRect ----------

struct Pt2f {
    float x;
    float y;
};

static inline float cross2(const Pt2f& o, const Pt2f& a, const Pt2f& b) {
    return (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
}

void computeConvexHull(std::vector<Pt2f>& pts, std::vector<Pt2f>& hull) {
    hull.clear();
    const size_t n = pts.size();
    if (n == 0) return;
    if (n <= 2) {
        hull = pts;
        return;
    }
    std::sort(pts.begin(), pts.end(), [](const Pt2f& a, const Pt2f& b) {
        return (a.x < b.x) || (a.x == b.x && a.y < b.y);
    });

    hull.resize(2 * n);
    size_t k = 0;
    for (size_t i = 0; i < n; ++i) {
        while (k >= 2 && cross2(hull[k - 2], hull[k - 1], pts[i]) <= 0.0f) --k;
        hull[k++] = pts[i];
    }
    for (size_t i = n - 1, t = k + 1; i > 0; --i) {
        while (k >= t && cross2(hull[k - 2], hull[k - 1], pts[i - 1]) <= 0.0f) --k;
        hull[k++] = pts[i - 1];
    }
    if (k > 1) hull.resize(k - 1);
    else hull.resize(k);
}

struct TextBox {
    // Center in original image coordinates
    float cx = 0.0f;
    float cy = 0.0f;
    // Unit reading-direction vector (u: left->right along text) and perpendicular (v: top->bottom)
    float ux = 1.0f;
    float uy = 0.0f;
    float vx = 0.0f;
    float vy = 1.0f;
    // Full extent along u (text length) and v (text height)
    float lenU = 0.0f;
    float lenV = 0.0f;
    // Clamped axis-aligned bounding box in original image coordinates
    int x0 = 0, y0 = 0, x1 = 0, y1 = 0;
    float detScore = 0.0f;
    std::string label;
    double recScore = 0.0;
};

struct RawOrientedRect {
    float cx = 0.0f;
    float cy = 0.0f;
    float ux = 1.0f;
    float uy = 0.0f;
    float vx = 0.0f;
    float vy = 1.0f;
    float w = 0.0f;
    float h = 0.0f;
};

RawOrientedRect computeMinAreaRect(const std::vector<Pt2f>& hull) {
    RawOrientedRect best;
    const size_t m = hull.size();
    if (m == 0) return best;
    if (m == 1) {
        best.cx = hull[0].x;
        best.cy = hull[0].y;
        best.w = 1.0f;
        best.h = 1.0f;
        return best;
    }

    float minArea = 1e30f;
    for (size_t i = 0; i < m; ++i) {
        const Pt2f& p0 = hull[i];
        const Pt2f& p1 = hull[(i + 1) % m];
        float ex = p1.x - p0.x;
        float ey = p1.y - p0.y;
        float elen = std::hypot(ex, ey);
        if (elen < 1e-5f) continue;

        float ux = ex / elen;
        float uy = ey / elen;
        float vx = -uy;
        float vy = ux;

        float minU = 1e30f, maxU = -1e30f;
        float minV = 1e30f, maxV = -1e30f;
        for (size_t j = 0; j < m; ++j) {
            float u = hull[j].x * ux + hull[j].y * uy;
            float v = hull[j].x * vx + hull[j].y * vy;
            if (u < minU) minU = u;
            if (u > maxU) maxU = u;
            if (v < minV) minV = v;
            if (v > maxV) maxV = v;
        }
        float w = (maxU - minU) + 1.0f;
        float h = (maxV - minV) + 1.0f;
        float area = w * h;
        if (area < minArea) {
            minArea = area;
            float midU = 0.5f * (minU + maxU);
            float midV = 0.5f * (minV + maxV);
            best.cx = midU * ux + midV * vx;
            best.cy = midU * uy + midV * vy;
            best.ux = ux;
            best.uy = uy;
            best.vx = vx;
            best.vy = vy;
            best.w = w;
            best.h = h;
        }
    }
    return best;
}

// Compute IoU between two axis-aligned boxes
float boxIoU(const TextBox& a, const TextBox& b) {
    int ix0 = std::max(a.x0, b.x0);
    int iy0 = std::max(a.y0, b.y0);
    int ix1 = std::min(a.x1, b.x1);
    int iy1 = std::min(a.y1, b.y1);
    int iw = ix1 - ix0;
    int ih = iy1 - iy0;
    if (iw <= 0 || ih <= 0) return 0.0f;
    float inter = static_cast<float>(iw) * static_cast<float>(ih);
    float areaA = static_cast<float>(std::max(1, a.x1 - a.x0)) * static_cast<float>(std::max(1, a.y1 - a.y0));
    float areaB = static_cast<float>(std::max(1, b.x1 - b.x0)) * static_cast<float>(std::max(1, b.y1 - b.y0));
    return inter / std::max(1.0f, areaA + areaB - inter);
}

// Direct bilinear oriented crop from NRGBA buffer into normalized planar BGR ncnn::Mat (48 x dstW x 3).
// Eliminates intermediate RGB crop buffer + separate normalization pass!
ncnn::Mat cropRotatedBoxToRecMat(
    const uint8_t* rgba,
    int imgW,
    int imgH,
    int stride,
    const TextBox& box
) {
    constexpr int kRecH = 48;
    float ratio = box.lenU / std::max(1.0f, box.lenV);
    int dstW = static_cast<int>(std::lround(ratio * static_cast<float>(kRecH)));
    if (dstW < 16) dstW = 16;
    if (dstW > 1600) dstW = 1600;

    ncnn::Mat dst(dstW, kRecH, 3);
    float* chB = dst.channel(0);
    float* chG = dst.channel(1);
    float* chR = dst.channel(2);

    const float halfU = 0.5f * box.lenU;
    const float halfV = 0.5f * box.lenV;
    const float stepU = box.lenU / static_cast<float>(dstW);
    const float stepV = box.lenV / static_cast<float>(kRecH);

    const float maxX = static_cast<float>(imgW - 1);
    const float maxY = static_cast<float>(imgH - 1);
    constexpr float kInv1275 = 1.0f / 127.5f;

    // Origin at pixel center (0.5, 0.5)
    const float baseX = box.cx - halfU * box.ux - halfV * box.vx + 0.5f * (stepU * box.ux + stepV * box.vx);
    const float baseY = box.cy - halfU * box.uy - halfV * box.vy + 0.5f * (stepU * box.uy + stepV * box.vy);
    const float dux = stepU * box.ux;
    const float duy = stepU * box.uy;
    const float dvx = stepV * box.vx;
    const float dvy = stepV * box.vy;

    for (int y = 0; y < kRecH; ++y) {
        float sx = baseX + static_cast<float>(y) * dvx;
        float sy = baseY + static_cast<float>(y) * dvy;
        float* rowB = chB + y * dstW;
        float* rowG = chG + y * dstW;
        float* rowR = chR + y * dstW;

        for (int x = 0; x < dstW; ++x) {
            float cx = sx < 0.0f ? 0.0f : (sx > maxX ? maxX : sx);
            float cy = sy < 0.0f ? 0.0f : (sy > maxY ? maxY : sy);

            int x0 = static_cast<int>(cx);
            int y0 = static_cast<int>(cy);
            int x1 = (x0 + 1 < imgW) ? (x0 + 1) : x0;
            int y1 = (y0 + 1 < imgH) ? (y0 + 1) : y0;
            float fx = cx - static_cast<float>(x0);
            float fy = cy - static_cast<float>(y0);
            float w00 = (1.0f - fx) * (1.0f - fy);
            float w10 = fx * (1.0f - fy);
            float w01 = (1.0f - fx) * fy;
            float w11 = fx * fy;

            const uint8_t* p00 = rgba + static_cast<size_t>(y0) * static_cast<size_t>(stride) + static_cast<size_t>(x0) * 4u;
            const uint8_t* p10 = rgba + static_cast<size_t>(y0) * static_cast<size_t>(stride) + static_cast<size_t>(x1) * 4u;
            const uint8_t* p01 = rgba + static_cast<size_t>(y1) * static_cast<size_t>(stride) + static_cast<size_t>(x0) * 4u;
            const uint8_t* p11 = rgba + static_cast<size_t>(y1) * static_cast<size_t>(stride) + static_cast<size_t>(x1) * 4u;

            float r = p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11;
            float g = p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11;
            float b = p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11;

            rowB[x] = (b - 127.5f) * kInv1275;
            rowG[x] = (g - 127.5f) * kInv1275;
            rowR[x] = (r - 127.5f) * kInv1275;

            sx += dux;
            sy += duy;
        }
    }

    return dst;
}

std::string trimAsciiSpaces(const std::string& s) {
    size_t start = 0;
    while (start < s.size() && (s[start] == ' ' || s[start] == '\t' || s[start] == '\r' || s[start] == '\n')) {
        ++start;
    }
    size_t end = s.size();
    while (end > start && (s[end - 1] == ' ' || s[end - 1] == '\t' || s[end - 1] == '\r' || s[end - 1] == '\n')) {
        --end;
    }
    return s.substr(start, end - start);
}

} // namespace

struct ApPpocrHandle {
    std::string version;
    std::string modelDir;
    PpocrConfig cfg;
    int numThreads = 4;
    ncnn::Net detNet;
    ncnn::Net recNet;
    std::vector<std::string> dict;
    std::mutex inferMu;

    void detectBoxes(const uint8_t* rgba, int imgW, int imgH, int stride, std::vector<TextBox>& boxes) {
        boxes.clear();
        constexpr int kStride32 = 32;

        int dstW = imgW;
        int dstH = imgH;
        float scale = 1.0f;
        int maxSide = std::max(imgW, imgH);
        if (maxSide > cfg.targetSize) {
            scale = static_cast<float>(cfg.targetSize) / static_cast<float>(maxSide);
            dstW = std::max(1, static_cast<int>(std::lround(imgW * scale)));
            dstH = std::max(1, static_cast<int>(std::lround(imgH * scale)));
        }

        // Zero-copy RGBA->BGR resize straight from caller's stride buffer
        ncnn::Mat in = ncnn::Mat::from_pixels_resize(
            rgba, ncnn::Mat::PIXEL_RGBA2BGR, imgW, imgH, stride, dstW, dstH
        );

        int padW = ((dstW + kStride32 - 1) / kStride32) * kStride32 - dstW;
        int padH = ((dstH + kStride32 - 1) / kStride32) * kStride32 - dstH;
        int padTop = padH / 2;
        int padBottom = padH - padTop;
        int padLeft = padW / 2;
        int padRight = padW - padLeft;

        ncnn::Mat inPad;
        ncnn::copy_make_border(
            in, inPad, padTop, padBottom, padLeft, padRight,
            ncnn::BORDER_CONSTANT, 114.0f
        );

        const float meanVals[3] = {0.485f * 255.0f, 0.456f * 255.0f, 0.406f * 255.0f};
        const float normVals[3] = {
            1.0f / (0.229f * 255.0f),
            1.0f / (0.224f * 255.0f),
            1.0f / (0.225f * 255.0f)
        };
        inPad.substract_mean_normalize(meanVals, normVals);

        ncnn::Extractor ex = detNet.create_extractor();
        ex.input("in0", inPad);

        ncnn::Mat out;
        if (ex.extract("out0", out) != 0 || out.empty() || out.w <= 0 || out.h <= 0) {
            return;
        }

        const int mapW = out.w;
        const int mapH = out.h;
        const float* prob = out.channel(0);
        const float outScaleX = static_cast<float>(inPad.w) / static_cast<float>(mapW);
        const float outScaleY = static_cast<float>(inPad.h) / static_cast<float>(mapH);

        // 8-connected component BFS over probability map >= detThresh
        std::vector<uint8_t> visited(static_cast<size_t>(mapW) * static_cast<size_t>(mapH), 0);
        std::vector<int> queue;
        queue.reserve(2048);
        std::vector<Pt2f> boundary;
        boundary.reserve(512);
        std::vector<Pt2f> hull;
        hull.reserve(128);

        static constexpr int kDx8[8] = {-1, 0, 1, -1, 1, -1, 0, 1};
        static constexpr int kDy8[8] = {-1, -1, -1, 0, 0, 1, 1, 1};
        static constexpr int kDx4[4] = {-1, 1, 0, 0};
        static constexpr int kDy4[4] = {0, 0, -1, 1};

        const float thresh = cfg.detThresh;
        const float boxThresh = cfg.boxThresh;
        const float unclip = cfg.unclipRatio;
        const float minBoxSide = std::max(2.5f, 3.0f * scale);
        constexpr size_t kMaxCandidates = 1000;

        for (int y = 0; y < mapH; ++y) {
            const size_t rowOff = static_cast<size_t>(y) * static_cast<size_t>(mapW);
            for (int x = 0; x < mapW; ++x) {
                const size_t idx0 = rowOff + static_cast<size_t>(x);
                if (visited[idx0] || prob[idx0] < thresh) continue;

                visited[idx0] = 1;
                queue.clear();
                boundary.clear();
                queue.push_back(static_cast<int>(idx0));

                size_t qHead = 0;
                double probSum = 0.0;
                int minX = x, maxX = x, minY = y, maxY = y;

                while (qHead < queue.size()) {
                    int cur = queue[qHead++];
                    int cy = cur / mapW;
                    int cx = cur - cy * mapW;
                    probSum += static_cast<double>(prob[cur]);
                    if (cx < minX) minX = cx;
                    if (cx > maxX) maxX = cx;
                    if (cy < minY) minY = cy;
                    if (cy > maxY) maxY = cy;

                    bool isBorder = false;
                    for (int k = 0; k < 4; ++k) {
                        int nx = cx + kDx4[k];
                        int ny = cy + kDy4[k];
                        if (nx < 0 || nx >= mapW || ny < 0 || ny >= mapH ||
                            prob[static_cast<size_t>(ny) * static_cast<size_t>(mapW) + static_cast<size_t>(nx)] < thresh) {
                            isBorder = true;
                            break;
                        }
                    }
                    if (isBorder) {
                        boundary.push_back({static_cast<float>(cx), static_cast<float>(cy)});
                    }

                    for (int k = 0; k < 8; ++k) {
                        int nx = cx + kDx8[k];
                        int ny = cy + kDy8[k];
                        if (nx < 0 || nx >= mapW || ny < 0 || ny >= mapH) continue;
                        size_t nIdx = static_cast<size_t>(ny) * static_cast<size_t>(mapW) + static_cast<size_t>(nx);
                        if (!visited[nIdx] && prob[nIdx] >= thresh) {
                            visited[nIdx] = 1;
                            queue.push_back(static_cast<int>(nIdx));
                        }
                    }
                }

                const size_t pixCount = queue.size();
                if (pixCount < 6 || boundary.size() < 3) continue;

                const float meanScore = static_cast<float>(probSum / static_cast<double>(pixCount));
                if (meanScore < boxThresh) continue;

                // Quick reject tiny blobs
                if ((maxX - minX + 1) < 2 && (maxY - minY + 1) < 2) continue;

                computeConvexHull(boundary, hull);
                if (hull.size() < 3) continue;

                RawOrientedRect r = computeMinAreaRect(hull);
                if (std::max(r.w, r.h) < minBoxSide) continue;

                // Ensure u-axis points along the longer side (reading direction)
                float ux = r.ux, uy = r.uy, vx = r.vx, vy = r.vy;
                float lenU = r.w, lenV = r.h;
                if (lenV > lenU) {
                    std::swap(lenU, lenV);
                    std::swap(ux, vx);
                    std::swap(uy, vy);
                }

                // Orient u-axis naturally (always keeping right-handed v = (-uy, ux) so crops are never mirrored):
                // - Horizontal / diagonal text: left -> right (ux > 0)
                // - Strongly vertical text (|uy| > |ux| * 1.732, i.e. > 60 deg): top -> bottom (uy > 0)
                const bool isVertical = (std::fabs(uy) > std::fabs(ux) * 1.732f) && (lenU > lenV * 2.2f);
                if (!isVertical) {
                    if (ux < 0.0f) {
                        ux = -ux;
                        uy = -uy;
                    }
                } else {
                    if (uy < 0.0f) {
                        ux = -ux;
                        uy = -uy;
                    }
                }
                vx = -uy;
                vy = ux;

                // DBNet polygon unclip distance: d = area * unclip_ratio / perimeter
                float perim = 2.0f * (lenU + lenV);
                float d = (perim > 1e-4f) ? ((lenU * lenV * unclip) / perim) : 0.0f;
                float expU = lenU + 2.0f * d;
                float expV = lenV + 2.0f * d;

                // Map from probability map coordinates back to original image coordinates
                float origCx = (r.cx * outScaleX - static_cast<float>(padLeft)) / scale;
                float origCy = (r.cy * outScaleY - static_cast<float>(padTop)) / scale;
                float origLenU = (expU * outScaleX) / scale;
                float origLenV = (expV * outScaleY) / scale;

                // Compute 4 corners in original image space for clamped AABB
                float huX = 0.5f * origLenU * ux;
                float huY = 0.5f * origLenU * uy;
                float hvX = 0.5f * origLenV * vx;
                float hvY = 0.5f * origLenV * vy;

                float xs[4] = {
                    origCx - huX - hvX,
                    origCx + huX - hvX,
                    origCx + huX + hvX,
                    origCx - huX + hvX
                };
                float ys[4] = {
                    origCy - huY - hvY,
                    origCy + huY - hvY,
                    origCy + huY + hvY,
                    origCy - huY + hvY
                };

                float fMinX = std::min(std::min(xs[0], xs[1]), std::min(xs[2], xs[3]));
                float fMaxX = std::max(std::max(xs[0], xs[1]), std::max(xs[2], xs[3]));
                float fMinY = std::min(std::min(ys[0], ys[1]), std::min(ys[2], ys[3]));
                float fMaxY = std::max(std::max(ys[0], ys[1]), std::max(ys[2], ys[3]));

                int bx0 = std::max(0, static_cast<int>(std::floor(fMinX)));
                int by0 = std::max(0, static_cast<int>(std::floor(fMinY)));
                int bx1 = std::min(imgW, static_cast<int>(std::ceil(fMaxX)));
                int by1 = std::min(imgH, static_cast<int>(std::ceil(fMaxY)));
                if (bx1 - bx0 < 4 || by1 - by0 < 4) continue;

                TextBox tb;
                tb.cx = origCx;
                tb.cy = origCy;
                tb.ux = ux;
                tb.uy = uy;
                tb.vx = vx;
                tb.vy = vy;
                tb.lenU = origLenU;
                tb.lenV = origLenV;
                tb.x0 = bx0;
                tb.y0 = by0;
                tb.x1 = bx1;
                tb.y1 = by1;
                tb.detScore = meanScore;
                boxes.push_back(tb);

                if (boxes.size() >= kMaxCandidates) break;
            }
            if (boxes.size() >= kMaxCandidates) break;
        }

        // Fast NMS to drop duplicate overlapping boxes
        if (boxes.size() > 1) {
            std::sort(boxes.begin(), boxes.end(), [](const TextBox& a, const TextBox& b) {
                return a.detScore > b.detScore;
            });
            std::vector<TextBox> kept;
            kept.reserve(boxes.size());
            for (const TextBox& cand : boxes) {
                bool dup = false;
                for (const TextBox& k : kept) {
                    if (boxIoU(cand, k) > 0.72f) {
                        dup = true;
                        break;
                    }
                }
                if (!dup) kept.push_back(cand);
            }
            boxes.swap(kept);
        }
    }

    void recognizeBox(const uint8_t* rgba, int imgW, int imgH, int stride, TextBox& box) const {
        ncnn::Mat in = cropRotatedBoxToRecMat(rgba, imgW, imgH, stride, box);

        ncnn::Extractor ex = recNet.create_extractor();
        ex.input("in0", in);

        ncnn::Mat out;
        if (ex.extract("out0", out) != 0 || out.empty() || out.h <= 0 || out.w <= 1) {
            box.label.clear();
            box.recScore = 0.0;
            return;
        }

        const int timesteps = out.h;
        const int numClasses = out.w;
        const size_t dictSize = dict.size();

        int lastToken = 0;
        double probSum = 0.0;
        int charCount = 0;
        std::string text;
        text.reserve(static_cast<size_t>(timesteps) * 3u);

        for (int t = 0; t < timesteps; ++t) {
            const float* row = out.row(t);
            int bestIdx = 0;
            float bestProb = row[0];
            for (int c = 1; c < numClasses; ++c) {
                if (row[c] > bestProb) {
                    bestProb = row[c];
                    bestIdx = c;
                }
            }

            if (bestIdx == lastToken) continue;
            lastToken = bestIdx;
            if (bestIdx <= 0) continue;

            const size_t dictIdx = static_cast<size_t>(bestIdx - 1);
            if (dictIdx < dictSize) {
                text += dict[dictIdx];
                probSum += static_cast<double>(bestProb);
                ++charCount;
            } else {
                // Trailing space class (index == dictSize + 1)
                if (!text.empty() && text.back() != ' ') {
                    text.push_back(' ');
                }
                probSum += static_cast<double>(bestProb);
                ++charCount;
            }
        }

        box.label = trimAsciiSpaces(text);
        box.recScore = (charCount > 0) ? (probSum / static_cast<double>(charCount)) : 0.0;
    }
};

extern "C" {

AP_PPOCR_EXPORT ApPpocrHandle* ap_ppocr_create(
    const char* version,
    const char* model_dir,
    int num_threads
) {
    setLastErr("");
    std::string ver = toLowerAscii(version);
    if (ver != "v5" && ver != "v6") {
        setLastErr("ppocr 仅支持模型版本 \"v5\" 或 \"v6\"，收到: " + std::string(version ? version : "(null)"));
        return nullptr;
    }

    std::string dir;
    if (model_dir && model_dir[0]) {
        dir = model_dir;
        while (dir.size() > 1 && dir.back() == '/') dir.pop_back();
        if (!dirHasModels(dir)) {
            setLastErr("指定模型目录缺少 det/rec/dict 文件: " + dir);
            return nullptr;
        }
    } else {
        const std::string candidates[4] = {
            "/data/local/tmp/ppocr/" + ver,
            "/data/local/tmp/models/ppocr/" + ver,
            "./ppocr/" + ver,
            "./assets/ppocr/" + ver
        };
        for (const auto& c : candidates) {
            if (dirHasModels(c)) {
                dir = c;
                break;
            }
        }
        if (dir.empty()) {
            setLastErr("未找到 PP-OCR " + ver + " 模型目录 (期望 /data/local/tmp/ppocr/" + ver + "/ 下存在 det.param, det.bin, rec.param, rec.bin, dict.txt)");
            return nullptr;
        }
    }

    ApPpocrHandle* h = new ApPpocrHandle();
    h->version = ver;
    h->modelDir = dir;

    if (ver == "v5") {
        h->cfg.detThresh = 0.30f;
        h->cfg.boxThresh = 0.55f;
        h->cfg.unclipRatio = 1.80f;
        h->cfg.targetSize = 736;
    } else {
        h->cfg.detThresh = 0.20f;
        h->cfg.boxThresh = 0.45f;
        h->cfg.unclipRatio = 1.55f;
        h->cfg.targetSize = 736;
    }
    loadMetaIni(dir + "/meta.ini", h->cfg);

    if (!loadDictFile(dir + "/dict.txt", h->dict)) {
        setLastErr("加载字典失败: " + dir + "/dict.txt");
        delete h;
        return nullptr;
    }

    int autoThreads = ncnn::get_big_cpu_count();
    if (autoThreads <= 0) autoThreads = ncnn::get_cpu_count();
    if (autoThreads < 1) autoThreads = 1;
    if (autoThreads > 4) autoThreads = 4;
    h->numThreads = (num_threads > 0) ? std::min(num_threads, 8) : autoThreads;

    auto configureOpt = [&](ncnn::Option& opt, int threads) {
        opt.lightmode = true;
        opt.num_threads = threads;
        opt.use_packing_layout = true;
        opt.use_fp16_packed = true;
        opt.use_fp16_storage = true;
#if defined(__aarch64__) || defined(__arm__)
        opt.use_fp16_arithmetic = true;
#else
        opt.use_fp16_arithmetic = false;
#endif
    };

    configureOpt(h->detNet.opt, h->numThreads);
    configureOpt(h->recNet.opt, 1);

    if (h->detNet.load_param((dir + "/det.param").c_str()) != 0 ||
        h->detNet.load_model((dir + "/det.bin").c_str()) != 0) {
        setLastErr("加载检测模型失败: " + dir + "/det.{param,bin}");
        delete h;
        return nullptr;
    }

    if (h->recNet.load_param((dir + "/rec.param").c_str()) != 0 ||
        h->recNet.load_model((dir + "/rec.bin").c_str()) != 0) {
        setLastErr("加载识别模型失败: " + dir + "/rec.{param,bin}");
        delete h;
        return nullptr;
    }

    return h;
}

AP_PPOCR_EXPORT void ap_ppocr_destroy(ApPpocrHandle* handle) {
    if (!handle) return;
    handle->detNet.clear();
    handle->recNet.clear();
    delete handle;
}

AP_PPOCR_EXPORT int ap_ppocr_detect_nrgba(
    ApPpocrHandle* handle,
    const uint8_t* rgba,
    int width,
    int height,
    int stride,
    int offset_x,
    int offset_y,
    const char* color_str,
    ApPpocrResult** out_results,
    size_t* out_count
) {
    if (out_results) *out_results = nullptr;
    if (out_count) *out_count = 0;
    if (!handle || !rgba || width <= 0 || height <= 0) {
        setLastErr("无效的 OCR 输入参数");
        return -1;
    }
    if (stride < width * 4) {
        stride = width * 4;
    }

    std::lock_guard<std::mutex> lock(handle->inferMu);

    const uint8_t* workPtr = rgba;
    int workStride = stride;
    std::vector<uint8_t> filteredBuf;

    std::vector<ColorRule> rules = parseColorRules(color_str);
    if (!rules.empty()) {
        applyColorFilter(rgba, width, height, stride, rules, filteredBuf);
        workPtr = filteredBuf.data();
        workStride = width * 4;
    }

    std::vector<TextBox> boxes;
    handle->detectBoxes(workPtr, width, height, workStride, boxes);

    if (boxes.empty()) {
        return 0;
    }

    const int nBoxes = static_cast<int>(boxes.size());
    if (nBoxes >= 2 && handle->numThreads > 1) {
#if defined(_OPENMP)
        #pragma omp parallel for num_threads(handle->numThreads) schedule(dynamic)
#endif
        for (int i = 0; i < nBoxes; ++i) {
            handle->recognizeBox(workPtr, width, height, workStride, boxes[static_cast<size_t>(i)]);
        }
    } else {
        for (int i = 0; i < nBoxes; ++i) {
            handle->recognizeBox(workPtr, width, height, workStride, boxes[static_cast<size_t>(i)]);
        }
    }

    // Filter empty / very low-confidence noise
    std::vector<TextBox> valid;
    valid.reserve(boxes.size());
    for (auto& b : boxes) {
        if (b.label.empty()) continue;
        if (b.recScore < 0.35) continue;
        valid.push_back(std::move(b));
    }

    if (valid.empty()) {
        return 0;
    }

    // Sort in natural reading order (strictly transitive: sort by centerY, then group visual lines & sort by x0)
    std::sort(valid.begin(), valid.end(), [](const TextBox& a, const TextBox& b) {
        int aCy = (a.y0 + a.y1) / 2;
        int bCy = (b.y0 + b.y1) / 2;
        if (aCy != bCy) return aCy < bCy;
        return a.x0 < b.x0;
    });
    size_t lineStart = 0;
    while (lineStart < valid.size()) {
        int anchorCy = (valid[lineStart].y0 + valid[lineStart].y1) / 2;
        int anchorH = std::max(1, valid[lineStart].y1 - valid[lineStart].y0);
        size_t lineEnd = lineStart + 1;
        while (lineEnd < valid.size()) {
            int curCy = (valid[lineEnd].y0 + valid[lineEnd].y1) / 2;
            int curH = std::max(1, valid[lineEnd].y1 - valid[lineEnd].y0);
            int tol = (std::min(anchorH, curH) * 55) / 100;
            if (curCy - anchorCy <= tol) {
                ++lineEnd;
            } else {
                break;
            }
        }
        if (lineEnd - lineStart > 1) {
            std::sort(valid.begin() + static_cast<ptrdiff_t>(lineStart),
                      valid.begin() + static_cast<ptrdiff_t>(lineEnd),
                      [](const TextBox& a, const TextBox& b) { return a.x0 < b.x0; });
        }
        lineStart = lineEnd;
    }

    const size_t n = valid.size();
    ApPpocrResult* res = static_cast<ApPpocrResult*>(std::calloc(n, sizeof(ApPpocrResult)));
    if (!res) {
        setLastErr("分配 OCR 结果内存失败");
        return -1;
    }

    for (size_t i = 0; i < n; ++i) {
        const TextBox& b = valid[i];
        int rx = b.x0 + offset_x;
        int ry = b.y0 + offset_y;
        int rw = std::max(1, b.x1 - b.x0);
        int rh = std::max(1, b.y1 - b.y0);
        res[i].x = rx;
        res[i].y = ry;
        res[i].width = rw;
        res[i].height = rh;
        res[i].center_x = rx + rw / 2;
        res[i].center_y = ry + rh / 2;
        res[i].score = b.recScore;
        res[i].label = static_cast<char*>(std::malloc(b.label.size() + 1));
        if (res[i].label) {
            std::memcpy(res[i].label, b.label.data(), b.label.size() + 1);
        }
    }

    if (out_results) *out_results = res;
    if (out_count) *out_count = n;
    return static_cast<int>(n);
}

AP_PPOCR_EXPORT void ap_ppocr_free_results(ApPpocrResult* results, size_t count) {
    if (!results) return;
    for (size_t i = 0; i < count; ++i) {
        std::free(results[i].label);
    }
    std::free(results);
}

AP_PPOCR_EXPORT const char* ap_ppocr_last_error(void) {
    return g_lastErr.c_str();
}

} // extern "C"
