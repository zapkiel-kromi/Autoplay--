#include "yolo_api.h"

#include "cpu.h"
#include "mat.h"
#include "net.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <sys/stat.h>
#include <vector>

namespace {

thread_local std::string g_lastErr;

void setLastErr(const std::string& msg) {
    g_lastErr = msg;
}

bool fileExists(const char* path) {
    if (!path || !path[0]) return false;
    struct stat st {};
    return ::stat(path, &st) == 0 && S_ISREG(st.st_mode);
}

std::string toLowerAscii(const char* s) {
    if (!s) return "";
    std::string out(s);
    for (char& c : out) {
        if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
    }
    return out;
}

std::vector<std::string> parseLabelsCsv(const char* csv) {
    std::vector<std::string> out;
    if (!csv || !csv[0]) return out;
    const char* p = csv;
    while (true) {
        const char* comma = std::strchr(p, ',');
        const char* end = comma ? comma : (p + std::strlen(p));
        while (p < end && (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n')) ++p;
        const char* trimEnd = end;
        while (trimEnd > p && (trimEnd[-1] == ' ' || trimEnd[-1] == '\t' || trimEnd[-1] == '\r' || trimEnd[-1] == '\n')) {
            --trimEnd;
        }
        out.emplace_back(p, static_cast<size_t>(trimEnd - p));
        if (!comma) break;
        p = comma + 1;
    }
    return out;
}

static inline float sigmoid(float x) {
    return 1.0f / (1.0f + std::exp(-x));
}

struct Proposal {
    float x0 = 0.0f;
    float y0 = 0.0f;
    float x1 = 0.0f;
    float y1 = 0.0f;
    int classId = 0;
    float score = 0.0f;
};

static inline float calcIoU(const Proposal& a, const Proposal& b) {
    float ix0 = std::max(a.x0, b.x0);
    float iy0 = std::max(a.y0, b.y0);
    float ix1 = std::min(a.x1, b.x1);
    float iy1 = std::min(a.y1, b.y1);
    float iw = ix1 - ix0;
    float ih = iy1 - iy0;
    if (iw <= 0.0f || ih <= 0.0f) return 0.0f;
    float inter = iw * ih;
    float areaA = std::max(0.0f, a.x1 - a.x0) * std::max(0.0f, a.y1 - a.y0);
    float areaB = std::max(0.0f, b.x1 - b.x0) * std::max(0.0f, b.y1 - b.y0);
    return inter / std::max(1e-6f, areaA + areaB - inter);
}

void nmsClassAware(std::vector<Proposal>& props, float nmsThresh, std::vector<Proposal>& picked) {
    picked.clear();
    if (props.empty()) return;

    std::sort(props.begin(), props.end(), [](const Proposal& a, const Proposal& b) {
        return a.score > b.score;
    });
    if (props.size() > 300) {
        props.resize(300);
    }

    picked.reserve(props.size());
    for (const Proposal& cand : props) {
        bool keep = true;
        for (const Proposal& k : picked) {
            if (cand.classId == k.classId && calcIoU(cand, k) > nmsThresh) {
                keep = false;
                break;
            }
        }
        if (keep) {
            picked.push_back(cand);
        }
    }
}

void pushBoxIfValid(
    float bx0, float by0, float bx1, float by1,
    int classId, float score,
    int padLeft, int padTop, float scale, int imgW, int imgH,
    std::vector<Proposal>& out
) {
    float x0 = (bx0 - static_cast<float>(padLeft)) / scale;
    float y0 = (by0 - static_cast<float>(padTop)) / scale;
    float x1 = (bx1 - static_cast<float>(padLeft)) / scale;
    float y1 = (by1 - static_cast<float>(padTop)) / scale;

    x0 = std::max(0.0f, std::min(x0, static_cast<float>(imgW)));
    y0 = std::max(0.0f, std::min(y0, static_cast<float>(imgH)));
    x1 = std::max(0.0f, std::min(x1, static_cast<float>(imgW)));
    y1 = std::max(0.0f, std::min(y1, static_cast<float>(imgH)));

    if (x1 - x0 < 1.0f || y1 - y0 < 1.0f) return;
    Proposal p;
    p.x0 = x0;
    p.y0 = y0;
    p.x1 = x1;
    p.y1 = y1;
    p.classId = classId;
    p.score = score;
    out.push_back(p);
}

// Decode YOLOv8 single-head output:
// - Ultralytics decoded format: (4+C, N) or (N, 4+C)
// - Nihui / Tencent official concatenated DFL format: (N, 64+C) or (64+C, N) across strides 8/16/32
void decodeYoloV8Single(
    const ncnn::Mat& out,
    int hintClasses,
    int inPadW, int inPadH,
    float confThresh,
    int padLeft, int padTop, float scale, int imgW, int imgH,
    std::vector<Proposal>& props
) {
    const int h = out.h;
    const int w = out.w;
    if (h <= 4 || w <= 4) return;

    const int g8w = inPadW / 8,   g8h = inPadH / 8;
    const int g16w = inPadW / 16, g16h = inPadH / 16;
    const int g32w = inPadW / 32, g32h = inPadH / 32;
    const int expectedTotal = g8w * g8h + g16w * g16h + g32w * g32h;

    // Determine whether channels are along height (h = attrs, w = N) or width (w = attrs, h = N)
    bool channelsInRows = false;
    if (w == expectedTotal && h != expectedTotal) {
        channelsInRows = true;
    } else if (h == expectedTotal && w != expectedTotal) {
        channelsInRows = false;
    } else if (hintClasses > 0 && (h == 4 + hintClasses || h == 64 + hintClasses) && w != h) {
        channelsInRows = true;
    } else if (hintClasses > 0 && (w == 4 + hintClasses || w == 64 + hintClasses) && h != w) {
        channelsInRows = false;
    } else {
        channelsInRows = (h < w);
    }

    const int numAttrs = channelsInRows ? h : w;
    const int numBoxes = channelsInRows ? w : h;

    // Detect Nihui concatenated DFL layout: attrs == 64 + C (reg_max=16) with N == g8 + g16 + g32
    constexpr int kRegMax = 16;
    const bool isConcatDfl =
        (numBoxes == expectedTotal) &&
        (numAttrs > 4 * kRegMax) &&
        ((hintClasses > 0 && numAttrs == 4 * kRegMax + hintClasses) ||
         (hintClasses <= 0 && numAttrs >= 4 * kRegMax + 1 && numAttrs != 4 + 80));

    if (isConcatDfl) {
        const int numClasses = numAttrs - 4 * kRegMax;
        const float rawThresh = std::log(confThresh / std::max(1e-6f, 1.0f - confThresh));
        const int strides[3] = {8, 16, 32};
        const int gridWs[3] = {g8w, g16w, g32w};
        const int gridHs[3] = {g8h, g16h, g32h};
        int rowOffset = 0;

        for (int s = 0; s < 3; ++s) {
            const int stride = strides[s];
            const int gw = gridWs[s];
            const int gh = gridHs[s];
            for (int y = 0; y < gh; ++y) {
                for (int x = 0; x < gw; ++x) {
                    const int idx = rowOffset + y * gw + x;
                    int bestCls = -1;
                    float bestLogit = rawThresh;
                    if (!channelsInRows) {
                        const float* row = out.row(idx);
                        for (int c = 0; c < numClasses; ++c) {
                            float v = row[4 * kRegMax + c];
                            if (v >= bestLogit) {
                                bestLogit = v;
                                bestCls = c;
                            }
                        }
                        if (bestCls < 0) continue;
                        float score = sigmoid(bestLogit);
                        if (score < confThresh) continue;

                        float dist[4];
                        for (int k = 0; k < 4; ++k) {
                            const float* dPtr = row + k * kRegMax;
                            float maxV = dPtr[0];
                            for (int b = 1; b < kRegMax; ++b) {
                                if (dPtr[b] > maxV) maxV = dPtr[b];
                            }
                            float sumExp = 0.0f;
                            float acc = 0.0f;
                            for (int b = 0; b < kRegMax; ++b) {
                                float e = std::exp(dPtr[b] - maxV);
                                sumExp += e;
                                acc += e * static_cast<float>(b);
                            }
                            dist[k] = acc / std::max(1e-6f, sumExp);
                        }
                        float cx = static_cast<float>(x) + 0.5f;
                        float cy = static_cast<float>(y) + 0.5f;
                        pushBoxIfValid((cx - dist[0]) * stride, (cy - dist[1]) * stride,
                                       (cx + dist[2]) * stride, (cy + dist[3]) * stride,
                                       bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
                    } else {
                        for (int c = 0; c < numClasses; ++c) {
                            float v = out.row(4 * kRegMax + c)[idx];
                            if (v >= bestLogit) {
                                bestLogit = v;
                                bestCls = c;
                            }
                        }
                        if (bestCls < 0) continue;
                        float score = sigmoid(bestLogit);
                        if (score < confThresh) continue;

                        float dist[4];
                        for (int k = 0; k < 4; ++k) {
                            float maxV = out.row(k * kRegMax)[idx];
                            for (int b = 1; b < kRegMax; ++b) {
                                float v = out.row(k * kRegMax + b)[idx];
                                if (v > maxV) maxV = v;
                            }
                            float sumExp = 0.0f;
                            float acc = 0.0f;
                            for (int b = 0; b < kRegMax; ++b) {
                                float e = std::exp(out.row(k * kRegMax + b)[idx] - maxV);
                                sumExp += e;
                                acc += e * static_cast<float>(b);
                            }
                            dist[k] = acc / std::max(1e-6f, sumExp);
                        }
                        float cx = static_cast<float>(x) + 0.5f;
                        float cy = static_cast<float>(y) + 0.5f;
                        pushBoxIfValid((cx - dist[0]) * stride, (cy - dist[1]) * stride,
                                       (cx + dist[2]) * stride, (cy + dist[3]) * stride,
                                       bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
                    }
                }
            }
            rowOffset += gw * gh;
        }
        return;
    }

    const int numClasses = numAttrs - 4;
    if (numClasses <= 0 || numBoxes <= 0) return;

    // Check quickly if class scores are already probabilities [0,1] or raw logits
    bool needSigmoid = false;
    const int sampleCheck = std::min(numBoxes, 32);
    for (int i = 0; i < sampleCheck && !needSigmoid; ++i) {
        for (int c = 0; c < std::min(numClasses, 16); ++c) {
            float v = channelsInRows ? out.row(4 + c)[i] : out.row(i)[4 + c];
            if (v < -0.1f || v > 1.1f) {
                needSigmoid = true;
                break;
            }
        }
    }
    const float rawThresh = needSigmoid ? std::log(confThresh / std::max(1e-6f, 1.0f - confThresh)) : confThresh;

    if (channelsInRows) {
        const float* rowCx = out.row(0);
        const float* rowCy = out.row(1);
        const float* rowBw = out.row(2);
        const float* rowBh = out.row(3);

        for (int i = 0; i < numBoxes; ++i) {
            int bestCls = -1;
            float bestVal = rawThresh;
            for (int c = 0; c < numClasses; ++c) {
                float v = out.row(4 + c)[i];
                if (v >= bestVal) {
                    bestVal = v;
                    bestCls = c;
                }
            }
            if (bestCls < 0) continue;
            float score = needSigmoid ? sigmoid(bestVal) : bestVal;
            if (score < confThresh) continue;

            float cx = rowCx[i];
            float cy = rowCy[i];
            float bw = rowBw[i];
            float bh = rowBh[i];
            pushBoxIfValid(cx - 0.5f * bw, cy - 0.5f * bh, cx + 0.5f * bw, cy + 0.5f * bh,
                           bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
        }
    } else {
        for (int i = 0; i < numBoxes; ++i) {
            const float* row = out.row(i);
            int bestCls = -1;
            float bestVal = rawThresh;
            for (int c = 0; c < numClasses; ++c) {
                float v = row[4 + c];
                if (v >= bestVal) {
                    bestVal = v;
                    bestCls = c;
                }
            }
            if (bestCls < 0) continue;
            float score = needSigmoid ? sigmoid(bestVal) : bestVal;
            if (score < confThresh) continue;

            float cx = row[0];
            float cy = row[1];
            float bw = row[2];
            float bh = row[3];
            pushBoxIfValid(cx - 0.5f * bw, cy - 0.5f * bh, cx + 0.5f * bw, cy + 0.5f * bh,
                           bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
        }
    }
}

// Decode YOLOv8 3-head DFL output (strides 8, 16, 32)
void decodeYoloV8DflHead(
    const ncnn::Mat& feat,
    int stride,
    int inPadW, int inPadH,
    float confThresh,
    int padLeft, int padTop, float scale, int imgW, int imgH,
    std::vector<Proposal>& props
) {
    const int gridW = inPadW / stride;
    const int gridH = inPadH / stride;
    const int totalGrid = gridW * gridH;
    if (totalGrid <= 0) return;

    // Accept either (h=totalGrid, w=64+C) or (c=64+C, h=gridH, w=gridW)
    constexpr int kRegMax = 16;
    const float rawThresh = std::log(confThresh / std::max(1e-6f, 1.0f - confThresh));

    if (feat.dims == 2 && feat.h == totalGrid && feat.w > 4 * kRegMax) {
        const int numClasses = feat.w - 4 * kRegMax;
        for (int y = 0; y < gridH; ++y) {
            for (int x = 0; x < gridW; ++x) {
                const float* row = feat.row(y * gridW + x);
                int bestCls = -1;
                float bestLogit = rawThresh;
                for (int c = 0; c < numClasses; ++c) {
                    float v = row[4 * kRegMax + c];
                    if (v >= bestLogit) {
                        bestLogit = v;
                        bestCls = c;
                    }
                }
                if (bestCls < 0) continue;
                float score = sigmoid(bestLogit);
                if (score < confThresh) continue;

                float dist[4];
                for (int k = 0; k < 4; ++k) {
                    const float* dPtr = row + k * kRegMax;
                    float maxV = dPtr[0];
                    for (int b = 1; b < kRegMax; ++b) {
                        if (dPtr[b] > maxV) maxV = dPtr[b];
                    }
                    float sumExp = 0.0f;
                    float acc = 0.0f;
                    for (int b = 0; b < kRegMax; ++b) {
                        float e = std::exp(dPtr[b] - maxV);
                        sumExp += e;
                        acc += e * static_cast<float>(b);
                    }
                    dist[k] = acc / std::max(1e-6f, sumExp);
                }

                float cx = (static_cast<float>(x) + 0.5f);
                float cy = (static_cast<float>(y) + 0.5f);
                pushBoxIfValid((cx - dist[0]) * stride, (cy - dist[1]) * stride,
                               (cx + dist[2]) * stride, (cy + dist[3]) * stride,
                               bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
            }
        }
    } else if (feat.dims == 3 && feat.c > 4 * kRegMax && feat.h == gridH && feat.w == gridW) {
        const int numClasses = feat.c - 4 * kRegMax;
        for (int y = 0; y < gridH; ++y) {
            for (int x = 0; x < gridW; ++x) {
                const int idx = y * gridW + x;
                int bestCls = -1;
                float bestLogit = rawThresh;
                for (int c = 0; c < numClasses; ++c) {
                    float v = feat.channel(4 * kRegMax + c)[idx];
                    if (v >= bestLogit) {
                        bestLogit = v;
                        bestCls = c;
                    }
                }
                if (bestCls < 0) continue;
                float score = sigmoid(bestLogit);
                if (score < confThresh) continue;

                float dist[4];
                for (int k = 0; k < 4; ++k) {
                    float maxV = feat.channel(k * kRegMax)[idx];
                    for (int b = 1; b < kRegMax; ++b) {
                        float v = feat.channel(k * kRegMax + b)[idx];
                        if (v > maxV) maxV = v;
                    }
                    float sumExp = 0.0f;
                    float acc = 0.0f;
                    for (int b = 0; b < kRegMax; ++b) {
                        float e = std::exp(feat.channel(k * kRegMax + b)[idx] - maxV);
                        sumExp += e;
                        acc += e * static_cast<float>(b);
                    }
                    dist[k] = acc / std::max(1e-6f, sumExp);
                }

                float cx = (static_cast<float>(x) + 0.5f);
                float cy = (static_cast<float>(y) + 0.5f);
                pushBoxIfValid((cx - dist[0]) * stride, (cy - dist[1]) * stride,
                               (cx + dist[2]) * stride, (cy + dist[3]) * stride,
                               bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
            }
        }
    }
}

// Decode YOLOv5 single concatenated output: (N, 5+C) or (5+C, N)
void decodeYoloV5Single(
    const ncnn::Mat& out,
    int hintClasses,
    float confThresh,
    int padLeft, int padTop, float scale, int imgW, int imgH,
    std::vector<Proposal>& props
) {
    const int h = out.h;
    const int w = out.w;
    if (h <= 5 || w <= 5) return;

    bool channelsInRows = false;
    if (hintClasses > 0 && h == 5 + hintClasses && w != 5 + hintClasses) {
        channelsInRows = true;
    } else if (hintClasses > 0 && w == 5 + hintClasses && h != 5 + hintClasses) {
        channelsInRows = false;
    } else {
        channelsInRows = (h < w);
    }

    const int numAttrs = channelsInRows ? h : w;
    const int numBoxes = channelsInRows ? w : h;
    const int numClasses = numAttrs - 5;
    if (numClasses <= 0 || numBoxes <= 0) return;

    if (channelsInRows) {
        const float* rowCx = out.row(0);
        const float* rowCy = out.row(1);
        const float* rowBw = out.row(2);
        const float* rowBh = out.row(3);
        const float* rowObj = out.row(4);
        for (int i = 0; i < numBoxes; ++i) {
            float obj = rowObj[i];
            if (obj < confThresh) continue;
            int bestCls = 0;
            float bestClsProb = out.row(5)[i];
            for (int c = 1; c < numClasses; ++c) {
                float p = out.row(5 + c)[i];
                if (p > bestClsProb) {
                    bestClsProb = p;
                    bestCls = c;
                }
            }
            float score = obj * bestClsProb;
            if (score < confThresh) continue;

            float cx = rowCx[i];
            float cy = rowCy[i];
            float bw = rowBw[i];
            float bh = rowBh[i];
            pushBoxIfValid(cx - 0.5f * bw, cy - 0.5f * bh, cx + 0.5f * bw, cy + 0.5f * bh,
                           bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
        }
    } else {
        for (int i = 0; i < numBoxes; ++i) {
            const float* row = out.row(i);
            float obj = row[4];
            if (obj < confThresh) continue;
            int bestCls = 0;
            float bestClsProb = row[5];
            for (int c = 1; c < numClasses; ++c) {
                if (row[5 + c] > bestClsProb) {
                    bestClsProb = row[5 + c];
                    bestCls = c;
                }
            }
            float score = obj * bestClsProb;
            if (score < confThresh) continue;

            float cx = row[0];
            float cy = row[1];
            float bw = row[2];
            float bh = row[3];
            pushBoxIfValid(cx - 0.5f * bw, cy - 0.5f * bh, cx + 0.5f * bw, cy + 0.5f * bh,
                           bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
        }
    }
}

// Decode classic 3-head YOLOv5 anchor output (nihui yolov5.cpp format: c=3, h=gridH*gridW, w=5+C)
void decodeYoloV5AnchorHead(
    const ncnn::Mat& feat,
    int stride,
    const float anchors[6],
    int inPadW, int inPadH,
    float confThresh,
    int padLeft, int padTop, float scale, int imgW, int imgH,
    std::vector<Proposal>& props
) {
    const int gridW = inPadW / stride;
    const int gridH = inPadH / stride;
    if (gridW <= 0 || gridH <= 0) return;

    const float rawObjThresh = std::log(confThresh / std::max(1e-6f, 1.0f - confThresh));

    if (feat.dims == 3 && feat.c == 3 && feat.h == gridH * gridW && feat.w > 5) {
        const int numClasses = feat.w - 5;
        for (int q = 0; q < 3; ++q) {
            const float aw = anchors[q * 2];
            const float ah = anchors[q * 2 + 1];
            const ncnn::Mat ch = feat.channel(q);
            for (int y = 0; y < gridH; ++y) {
                for (int x = 0; x < gridW; ++x) {
                    const float* ptr = ch.row(y * gridW + x);
                    float rawObj = ptr[4];
                    if (rawObj < rawObjThresh) continue;
                    float obj = sigmoid(rawObj);

                    int bestCls = 0;
                    float bestRawCls = ptr[5];
                    for (int c = 1; c < numClasses; ++c) {
                        if (ptr[5 + c] > bestRawCls) {
                            bestRawCls = ptr[5 + c];
                            bestCls = c;
                        }
                    }
                    float score = obj * sigmoid(bestRawCls);
                    if (score < confThresh) continue;

                    float dx = sigmoid(ptr[0]);
                    float dy = sigmoid(ptr[1]);
                    float dw = sigmoid(ptr[2]);
                    float dh = sigmoid(ptr[3]);
                    float cx = (dx * 2.0f - 0.5f + static_cast<float>(x)) * static_cast<float>(stride);
                    float cy = (dy * 2.0f - 0.5f + static_cast<float>(y)) * static_cast<float>(stride);
                    float bw = (dw * 2.0f) * (dw * 2.0f) * aw;
                    float bh = (dh * 2.0f) * (dh * 2.0f) * ah;
                    pushBoxIfValid(cx - 0.5f * bw, cy - 0.5f * bh, cx + 0.5f * bw, cy + 0.5f * bh,
                                   bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
                }
            }
        }
    } else if (feat.dims == 3 && feat.h == gridH && feat.w == gridW && (feat.c % 3 == 0) && (feat.c / 3 > 5)) {
        const int strideCh = feat.c / 3;
        const int numClasses = strideCh - 5;
        for (int q = 0; q < 3; ++q) {
            const float aw = anchors[q * 2];
            const float ah = anchors[q * 2 + 1];
            const int baseC = q * strideCh;
            for (int y = 0; y < gridH; ++y) {
                for (int x = 0; x < gridW; ++x) {
                    const int idx = y * gridW + x;
                    float rawObj = feat.channel(baseC + 4)[idx];
                    if (rawObj < rawObjThresh) continue;
                    float obj = sigmoid(rawObj);

                    int bestCls = 0;
                    float bestRawCls = feat.channel(baseC + 5)[idx];
                    for (int c = 1; c < numClasses; ++c) {
                        float v = feat.channel(baseC + 5 + c)[idx];
                        if (v > bestRawCls) {
                            bestRawCls = v;
                            bestCls = c;
                        }
                    }
                    float score = obj * sigmoid(bestRawCls);
                    if (score < confThresh) continue;

                    float dx = sigmoid(feat.channel(baseC + 0)[idx]);
                    float dy = sigmoid(feat.channel(baseC + 1)[idx]);
                    float dw = sigmoid(feat.channel(baseC + 2)[idx]);
                    float dh = sigmoid(feat.channel(baseC + 3)[idx]);
                    float cx = (dx * 2.0f - 0.5f + static_cast<float>(x)) * static_cast<float>(stride);
                    float cy = (dy * 2.0f - 0.5f + static_cast<float>(y)) * static_cast<float>(stride);
                    float bw = (dw * 2.0f) * (dw * 2.0f) * aw;
                    float bh = (dh * 2.0f) * (dh * 2.0f) * ah;
                    pushBoxIfValid(cx - 0.5f * bw, cy - 0.5f * bh, cx + 0.5f * bw, cy + 0.5f * bh,
                                   bestCls, score, padLeft, padTop, scale, imgW, imgH, props);
                }
            }
        }
    }
}

} // namespace

struct ApYoloHandle {
    bool isV8 = true;
    int numThreads = 4;
    float confThresh = 0.25f;
    float nmsThresh = 0.45f;
    int targetSize = 640;
    std::vector<std::string> labels;
    std::string inputName;
    std::vector<std::string> outputNames;
    ncnn::Net net;
    std::mutex inferMu;
};

extern "C" {

AP_YOLO_EXPORT ApYoloHandle* ap_yolo_create(
    const char* version,
    int num_threads,
    const char* param_path,
    const char* bin_path,
    const char* labels_csv,
    float conf_thresh,
    float nms_thresh,
    int target_size
) {
    setLastErr("");
    std::string ver = toLowerAscii(version);
    if (ver != "v5" && ver != "v8") {
        setLastErr("yolo 仅支持模型版本 \"v5\" 或 \"v8\"，收到: " + std::string(version ? version : "(null)"));
        return nullptr;
    }
    if (!fileExists(param_path)) {
        setLastErr("未找到 YOLO .param 文件: " + std::string(param_path ? param_path : "(null)"));
        return nullptr;
    }
    if (!fileExists(bin_path)) {
        setLastErr("未找到 YOLO .bin 文件: " + std::string(bin_path ? bin_path : "(null)"));
        return nullptr;
    }

    auto* h = new ApYoloHandle();
    h->isV8 = (ver == "v8");
    h->labels = parseLabelsCsv(labels_csv);
    h->confThresh = (conf_thresh > 0.0f && conf_thresh < 1.0f) ? conf_thresh : 0.25f;
    h->nmsThresh = (nms_thresh > 0.0f && nms_thresh < 1.0f) ? nms_thresh : 0.45f;
    h->targetSize = (target_size >= 160 && target_size <= 1920) ? target_size : 640;

    int autoThreads = ncnn::get_big_cpu_count();
    if (autoThreads <= 0) autoThreads = ncnn::get_cpu_count();
    if (autoThreads < 1) autoThreads = 1;
    if (autoThreads > 4) autoThreads = 4;
    h->numThreads = (num_threads > 0) ? std::min(num_threads, 8) : autoThreads;

    h->net.opt.lightmode = true;
    h->net.opt.num_threads = h->numThreads;
    h->net.opt.use_packing_layout = true;
    h->net.opt.use_fp16_packed = true;
    h->net.opt.use_fp16_storage = true;
#if defined(__aarch64__) || defined(__arm__)
    h->net.opt.use_fp16_arithmetic = true;
#else
    h->net.opt.use_fp16_arithmetic = false;
#endif

    if (h->net.load_param(param_path) != 0) {
        setLastErr("加载 YOLO param 失败: " + std::string(param_path));
        delete h;
        return nullptr;
    }
    if (h->net.load_model(bin_path) != 0) {
        setLastErr("加载 YOLO bin 失败: " + std::string(bin_path));
        delete h;
        return nullptr;
    }

    const auto& inNames = h->net.input_names();
    const auto& outNames = h->net.output_names();
    if (inNames.empty() || outNames.empty()) {
        setLastErr("YOLO 模型缺少输入或输出节点");
        delete h;
        return nullptr;
    }
    h->inputName = inNames[0];
    for (const char* n : outNames) {
        if (n && n[0]) h->outputNames.emplace_back(n);
    }

    return h;
}

AP_YOLO_EXPORT void ap_yolo_destroy(ApYoloHandle* handle) {
    if (!handle) return;
    handle->net.clear();
    delete handle;
}

AP_YOLO_EXPORT int ap_yolo_detect_nrgba(
    ApYoloHandle* handle,
    const uint8_t* rgba,
    int width,
    int height,
    int stride,
    int offset_x,
    int offset_y,
    ApYoloResult** out_results,
    size_t* out_count
) {
    if (out_results) *out_results = nullptr;
    if (out_count) *out_count = 0;
    if (!handle || !rgba || width <= 0 || height <= 0) {
        setLastErr("无效的 YOLO 输入参数");
        return -1;
    }
    if (stride < width * 4) {
        stride = width * 4;
    }

    std::lock_guard<std::mutex> lock(handle->inferMu);

    const int target = handle->targetSize;
    int w = width;
    int h = height;
    float scale = 1.0f;
    if (w > h) {
        scale = static_cast<float>(target) / static_cast<float>(w);
        w = target;
        h = std::max(1, static_cast<int>(std::lround(static_cast<float>(height) * scale)));
    } else {
        scale = static_cast<float>(target) / static_cast<float>(h);
        h = target;
        w = std::max(1, static_cast<int>(std::lround(static_cast<float>(width) * scale)));
    }

    // Zero-copy RGBA -> RGB resize straight from caller's stride buffer
    ncnn::Mat in = ncnn::Mat::from_pixels_resize(
        rgba, ncnn::Mat::PIXEL_RGBA2RGB, width, height, stride, w, h
    );

    // Letterbox pad to exact square target x target (compatible with BOTH Ultralytics static 640x640 and dynamic NCNN exports)
    int wpad = target - w;
    int hpad = target - h;
    int padTop = hpad / 2;
    int padBottom = hpad - padTop;
    int padLeft = wpad / 2;
    int padRight = wpad - padLeft;

    ncnn::Mat inPad;
    ncnn::copy_make_border(
        in, inPad, padTop, padBottom, padLeft, padRight,
        ncnn::BORDER_CONSTANT, 114.0f
    );

    const float normVals[3] = {1.0f / 255.0f, 1.0f / 255.0f, 1.0f / 255.0f};
    inPad.substract_mean_normalize(nullptr, normVals);

    ncnn::Extractor ex = handle->net.create_extractor();
    ex.input(handle->inputName.c_str(), inPad);

    std::vector<ncnn::Mat> outs;
    outs.reserve(handle->outputNames.size());
    for (const std::string& name : handle->outputNames) {
        ncnn::Mat m;
        if (ex.extract(name.c_str(), m) == 0 && !m.empty()) {
            outs.push_back(m);
        }
    }
    if (outs.empty()) {
        return 0;
    }

    std::vector<Proposal> proposals;
    proposals.reserve(128);
    const int hintClasses = static_cast<int>(handle->labels.size());

    if (handle->isV8) {
        if (outs.size() == 1) {
            decodeYoloV8Single(outs[0], hintClasses, inPad.w, inPad.h, handle->confThresh,
                               padLeft, padTop, scale, width, height, proposals);
        } else if (outs.size() == 3) {
            // Sort 3 heads by spatial elements descending -> strides 8, 16, 32
            std::vector<int> order = {0, 1, 2};
            std::sort(order.begin(), order.end(), [&](int a, int b) {
                size_t sa = (outs[a].dims == 2) ? static_cast<size_t>(outs[a].h)
                                                : static_cast<size_t>(outs[a].h) * static_cast<size_t>(outs[a].w);
                size_t sb = (outs[b].dims == 2) ? static_cast<size_t>(outs[b].h)
                                                : static_cast<size_t>(outs[b].h) * static_cast<size_t>(outs[b].w);
                return sa > sb;
            });
            static constexpr int kStrides[3] = {8, 16, 32};
            for (int i = 0; i < 3; ++i) {
                decodeYoloV8DflHead(outs[order[i]], kStrides[i], inPad.w, inPad.h,
                                    handle->confThresh, padLeft, padTop, scale, width, height, proposals);
            }
        } else {
            decodeYoloV8Single(outs[0], hintClasses, inPad.w, inPad.h, handle->confThresh,
                               padLeft, padTop, scale, width, height, proposals);
        }
    } else {
        // YOLOv5
        if (outs.size() == 1) {
            decodeYoloV5Single(outs[0], hintClasses, handle->confThresh,
                               padLeft, padTop, scale, width, height, proposals);
        } else if (outs.size() == 3) {
            std::vector<int> order = {0, 1, 2};
            std::sort(order.begin(), order.end(), [&](int a, int b) {
                size_t sa = (outs[a].dims == 3 && outs[a].c == 3)
                    ? static_cast<size_t>(outs[a].h)
                    : static_cast<size_t>(outs[a].h) * static_cast<size_t>(outs[a].w);
                size_t sb = (outs[b].dims == 3 && outs[b].c == 3)
                    ? static_cast<size_t>(outs[b].h)
                    : static_cast<size_t>(outs[b].h) * static_cast<size_t>(outs[b].w);
                return sa > sb;
            });
            static constexpr int kStrides[3] = {8, 16, 32};
            static constexpr float kAnchors[3][6] = {
                {10.f, 13.f, 16.f, 30.f, 33.f, 23.f},
                {30.f, 61.f, 62.f, 45.f, 59.f, 119.f},
                {116.f, 90.f, 156.f, 198.f, 373.f, 326.f}
            };
            for (int i = 0; i < 3; ++i) {
                decodeYoloV5AnchorHead(outs[order[i]], kStrides[i], kAnchors[i], inPad.w, inPad.h,
                                       handle->confThresh, padLeft, padTop, scale, width, height, proposals);
            }
        } else {
            decodeYoloV5Single(outs[0], hintClasses, handle->confThresh,
                               padLeft, padTop, scale, width, height, proposals);
        }
    }

    if (proposals.empty()) {
        return 0;
    }

    std::vector<Proposal> picked;
    nmsClassAware(proposals, handle->nmsThresh, picked);
    if (picked.empty()) {
        return 0;
    }

    const size_t n = picked.size();
    ApYoloResult* res = static_cast<ApYoloResult*>(std::calloc(n, sizeof(ApYoloResult)));
    if (!res) {
        setLastErr("分配 YOLO 结果内存失败");
        return -1;
    }

    for (size_t i = 0; i < n; ++i) {
        const Proposal& p = picked[i];
        int rx = static_cast<int>(std::lround(p.x0)) + offset_x;
        int ry = static_cast<int>(std::lround(p.y0)) + offset_y;
        int rw = std::max(1, static_cast<int>(std::lround(p.x1 - p.x0)));
        int rh = std::max(1, static_cast<int>(std::lround(p.y1 - p.y0)));
        res[i].x = rx;
        res[i].y = ry;
        res[i].width = rw;
        res[i].height = rh;
        res[i].center_x = rx + rw / 2;
        res[i].center_y = ry + rh / 2;
        res[i].score = static_cast<double>(p.score);

        std::string lbl;
        if (p.classId >= 0 && static_cast<size_t>(p.classId) < handle->labels.size() &&
            !handle->labels[static_cast<size_t>(p.classId)].empty()) {
            lbl = handle->labels[static_cast<size_t>(p.classId)];
        } else {
            char buf[32];
            std::snprintf(buf, sizeof(buf), "class_%d", p.classId);
            lbl = buf;
        }
        res[i].label = static_cast<char*>(std::malloc(lbl.size() + 1));
        if (res[i].label) {
            std::memcpy(res[i].label, lbl.data(), lbl.size() + 1);
        }
    }

    if (out_results) *out_results = res;
    if (out_count) *out_count = n;
    return static_cast<int>(n);
}

AP_YOLO_EXPORT void ap_yolo_free_results(ApYoloResult* results, size_t count) {
    if (!results) return;
    for (size_t i = 0; i < count; ++i) {
        std::free(results[i].label);
    }
    std::free(results);
}

AP_YOLO_EXPORT const char* ap_yolo_last_error(void) {
    return g_lastErr.c_str();
}

} // extern "C"
