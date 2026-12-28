#pragma once

#include "images_api.h"

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace apimg {

struct ImageData {
    std::shared_ptr<uint8_t> storage; // 底层像素内存引用计数（支持多视图零拷贝共享）
    const uint8_t* data = nullptr;    // 当前图像/ROI (0,0) 处指针，格式 NRGBA (R,G,B,A)
    uint8_t* mutableData = nullptr;   // 仅独占写入缓冲非空
    int32_t width = 0;
    int32_t height = 0;
    int32_t stride = 0;               // 行字节跨度 (>= width * 4)
    int32_t displayId = -1;
    uint64_t frameSeq = 0;

    bool valid() const {
        return data != nullptr && width > 0 && height > 0 && stride >= width * 4;
    }

    inline const uint8_t* rowPtr(int y) const {
        return data + static_cast<size_t>(y) * static_cast<size_t>(stride);
    }

    inline uint8_t* mutableRowPtr(int y) const {
        return mutableData + static_cast<size_t>(y) * static_cast<size_t>(stride);
    }
};

using ImagePtr = std::shared_ptr<ImageData>;

inline ImagePtr allocImage(int32_t w, int32_t h, int32_t displayId = -1, uint64_t seq = 0) {
    if (w <= 0 || h <= 0) return nullptr;
    size_t stride = static_cast<size_t>(w) * 4;
    size_t total = stride * static_cast<size_t>(h);
    uint8_t* raw = new (std::nothrow) uint8_t[total];
    if (!raw) return nullptr;
    auto img = std::make_shared<ImageData>();
    img->storage = std::shared_ptr<uint8_t>(raw, std::default_delete<uint8_t[]>());
    img->data = raw;
    img->mutableData = raw;
    img->width = w;
    img->height = h;
    img->stride = static_cast<int32_t>(stride);
    img->displayId = displayId;
    img->frameSeq = seq;
    return img;
}

// 零拷贝裁剪视图：直接共享底层 storage，仅偏移 data 指针
inline ImagePtr clipImageView(const ImagePtr& src, int x1, int y1, int x2, int y2) {
    if (!src || !src->valid()) return nullptr;
    if (x1 < 0) x1 = 0;
    if (y1 < 0) y1 = 0;
    if (x2 <= 0 || x2 > src->width) x2 = src->width;
    if (y2 <= 0 || y2 > src->height) y2 = src->height;
    if (x2 <= x1 || y2 <= y1) return nullptr;

    auto view = std::make_shared<ImageData>();
    view->storage = src->storage;
    view->data = src->data + static_cast<size_t>(y1) * static_cast<size_t>(src->stride)
                 + static_cast<size_t>(x1) * 4;
    view->mutableData = nullptr;
    view->width = x2 - x1;
    view->height = y2 - y1;
    view->stride = src->stride;
    view->displayId = src->displayId;
    view->frameSeq = src->frameSeq;
    return view;
}

void setLastError(const std::string& msg);
const char* getLastError();

// stream_decoder.cpp 接口
int connectHub(int port);
void disconnectHub();
int waitForFrame(int displayId, int timeoutMs);
ImagePtr getLatestFrame(int displayId);
int getDecoderStats(int displayId, ApDecoderStats* out);
void setCallbackEnabled(bool enabled);
ImagePtr pollCallbackFrame(int* outDisplayId);

// image_codec.cpp 接口
ImagePtr decodeImageBytes(const uint8_t* data, size_t len);
ImagePtr decodeImageFile(const char* path);
ImagePtr decodeImageBase64(const char* b64, size_t len);
bool encodeImageBytes(const ImageData& img, const char* format, int quality, std::vector<uint8_t>& out);
std::string encodeBase64(const uint8_t* data, size_t len);
bool decodeBase64(const char* str, size_t len, std::vector<uint8_t>& out);

// image_ops.cpp 接口
bool pixelHex(const ImageData& img, int x, int y, char* outHex7);
bool cmpColor(const ImageData& img, int x, int y, const char* colorStr, float sim);
bool findColor(const ImageData& img, int x1, int y1, int x2, int y2,
               const char* colorStr, float sim, int dir, int* outX, int* outY);
int getColorCountInRegion(const ImageData& img, int x1, int y1, int x2, int y2,
                          const char* colorStr, float sim);
bool detectsMultiColors(const ImageData& img, const char* colors, float sim);
bool findMultiColors(const ImageData& img, int x1, int y1, int x2, int y2,
                     const char* colors, float sim, int dir, int* outX, int* outY);
std::vector<ApPoint> findMultiColorsAll(const ImageData& img, int x1, int y1, int x2, int y2,
                                        const char* colors, float sim, int dir);

ImagePtr resizeImage(const ImageData& img, int dstW, int dstH);
ImagePtr rotateImage(const ImageData& img, int degree);
ImagePtr grayscaleImage(const ImageData& img);
ImagePtr applyThreshold(const ImageData& img, int threshold, int maxVal, const char* typ);
ImagePtr applyAdaptiveThreshold(const ImageData& img, double maxValue,
                                const char* adaptiveMethod, const char* thresholdType,
                                int blockSize, double cVal);
ImagePtr applyBinarization(const ImageData& img, int threshold);

// image_match.cpp 接口
bool findImageInImage(const ImageData& src, int x1, int y1, int x2, int y2,
                      const ImageData& tpl, bool isGray, bool isTransparent,
                      float sim, int* outX, int* outY);
std::vector<ApPoint> findImageAllInImage(const ImageData& src, int x1, int y1, int x2, int y2,
                                         const ImageData& tpl, bool isGray, bool isTransparent,
                                         float sim);

} // namespace apimg
