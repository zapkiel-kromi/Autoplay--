#include "image_internal.h"
#include "images_api.h"

#include <cstdlib>
#include <cstring>
#include <fstream>
#include <mutex>

#define AP_EXPORT __attribute__((visibility("default")))

struct ApImageHandle {
    apimg::ImagePtr ptr;
};

namespace apimg {
namespace {
thread_local std::string gLastErr;
}

void setLastError(const std::string& msg) {
    gLastErr = msg;
}

const char* getLastError() {
    return gLastErr.c_str();
}

} // namespace apimg

namespace {

ApImageHandle* wrapImage(apimg::ImagePtr p) {
    if (!p || !p->valid()) return nullptr;
    auto* h = new (std::nothrow) ApImageHandle{std::move(p)};
    return h;
}

apimg::ImagePtr resolveTemplate(const uint8_t* tplBytes, size_t tplLen, const ApImageHandle* tplImgOpt) {
    if (tplImgOpt && tplImgOpt->ptr && tplImgOpt->ptr->valid()) {
        return tplImgOpt->ptr;
    }
    if (tplBytes && tplLen > 0) {
        return apimg::decodeImageBytes(tplBytes, tplLen);
    }
    apimg::setLastError("模板图像为空");
    return nullptr;
}

ApPoint* allocPointsArray(const std::vector<ApPoint>& vec, size_t* outCount) {
    if (outCount) *outCount = vec.size();
    if (vec.empty()) return nullptr;
    auto* arr = static_cast<ApPoint*>(std::malloc(vec.size() * sizeof(ApPoint)));
    if (!arr) {
        if (outCount) *outCount = 0;
        return nullptr;
    }
    std::memcpy(arr, vec.data(), vec.size() * sizeof(ApPoint));
    return arr;
}

} // namespace

extern "C" {

AP_EXPORT void ap_img_free(void* ptr) {
    std::free(ptr);
}

AP_EXPORT const char* ap_img_last_error(void) {
    return apimg::getLastError();
}

AP_EXPORT void ap_img_release(ApImageHandle* img) {
    delete img;
}

AP_EXPORT ApImageHandle* ap_img_retain(ApImageHandle* img) {
    if (!img || !img->ptr) return nullptr;
    return new (std::nothrow) ApImageHandle{img->ptr};
}

AP_EXPORT int ap_img_get_info(const ApImageHandle* img, ApImageInfo* out_info) {
    if (!img || !img->ptr || !img->ptr->valid() || !out_info) return 0;
    const auto& d = *img->ptr;
    out_info->width = d.width;
    out_info->height = d.height;
    out_info->stride = d.stride;
    out_info->display_id = d.displayId;
    out_info->frame_seq = d.frameSeq;
    out_info->data_ptr = reinterpret_cast<uintptr_t>(d.data);
    return 1;
}

// ==================== H.264 实时流解码器控制 ====================

AP_EXPORT int ap_img_connect_hub(int port) {
    return apimg::connectHub(port);
}

AP_EXPORT void ap_img_disconnect_hub(void) {
    apimg::disconnectHub();
}

AP_EXPORT int ap_img_wait_frame(int display_id, int timeout_ms) {
    return apimg::waitForFrame(display_id, timeout_ms);
}

AP_EXPORT int ap_img_get_decoder_stats(int display_id, ApDecoderStats* out_stats) {
    return apimg::getDecoderStats(display_id, out_stats);
}

AP_EXPORT void ap_img_set_callback_enabled(int enabled) {
    apimg::setCallbackEnabled(enabled != 0);
}

AP_EXPORT ApImageHandle* ap_img_poll_callback_frame(int* out_display_id) {
    auto img = apimg::pollCallbackFrame(out_display_id);
    return wrapImage(std::move(img));
}

// ==================== 零拷贝截屏与颜色操作 ====================

AP_EXPORT ApImageHandle* ap_img_capture_screen(int x1, int y1, int x2, int y2, int display_id) {
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) {
        apimg::setLastError("尚未收到 displayId=" + std::to_string(display_id) + " 的解码帧");
        return nullptr;
    }
    if (x1 <= 0 && y1 <= 0 && x2 <= 0 && y2 <= 0) {
        return wrapImage(std::move(frame));
    }
    return wrapImage(apimg::clipImageView(frame, x1, y1, x2, y2));
}

AP_EXPORT int ap_img_pixel(int x, int y, int display_id, char* out_hex7) {
    if (!out_hex7) return 0;
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    return apimg::pixelHex(*frame, x, y, out_hex7) ? 1 : 0;
}

AP_EXPORT int ap_img_cmp_color(int x, int y, const char* color_str, float sim, int display_id) {
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    return apimg::cmpColor(*frame, x, y, color_str, sim) ? 1 : 0;
}

AP_EXPORT int ap_img_find_color(int x1, int y1, int x2, int y2, const char* color_str, float sim, int dir, int display_id, int* out_x, int* out_y) {
    if (out_x) *out_x = -1;
    if (out_y) *out_y = -1;
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    return apimg::findColor(*frame, x1, y1, x2, y2, color_str, sim, dir, out_x, out_y) ? 1 : 0;
}

AP_EXPORT int ap_img_get_color_count(int x1, int y1, int x2, int y2, const char* color_str, float sim, int display_id) {
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    return apimg::getColorCountInRegion(*frame, x1, y1, x2, y2, color_str, sim);
}

AP_EXPORT int ap_img_detects_multi_colors(const char* colors, float sim, int display_id) {
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    return apimg::detectsMultiColors(*frame, colors, sim) ? 1 : 0;
}

AP_EXPORT int ap_img_find_multi_colors(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, int* out_x, int* out_y) {
    if (out_x) *out_x = -1;
    if (out_y) *out_y = -1;
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    return apimg::findMultiColors(*frame, x1, y1, x2, y2, colors, sim, dir, out_x, out_y) ? 1 : 0;
}

AP_EXPORT ApPoint* ap_img_find_multi_colors_all(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, size_t* out_count) {
    if (out_count) *out_count = 0;
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return nullptr;
    auto pts = apimg::findMultiColorsAll(*frame, x1, y1, x2, y2, colors, sim, dir);
    return allocPointsArray(pts, out_count);
}

// ==================== 图像 I/O & 编解码 ====================

AP_EXPORT ApImageHandle* ap_img_read_from_path(const char* path) {
    return wrapImage(apimg::decodeImageFile(path));
}

AP_EXPORT ApImageHandle* ap_img_read_from_bytes(const uint8_t* data, size_t len) {
    return wrapImage(apimg::decodeImageBytes(data, len));
}

AP_EXPORT ApImageHandle* ap_img_read_from_base64(const char* b64_str, size_t len) {
    return wrapImage(apimg::decodeImageBase64(b64_str, len));
}

AP_EXPORT int ap_img_save(const ApImageHandle* img, const char* path, int quality) {
    if (!img || !img->ptr || !path || !*path) return 0;
    std::string p(path);
    std::string fmt = "png";
    auto dot = p.rfind('.');
    if (dot != std::string::npos) {
        std::string ext = p.substr(dot + 1);
        for (char& c : ext) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
        if (ext == "jpg" || ext == "jpeg" || ext == "bmp" || ext == "png") {
            fmt = ext;
        }
    }
    std::vector<uint8_t> bytes;
    if (!apimg::encodeImageBytes(*img->ptr, fmt.c_str(), quality, bytes)) {
        return 0;
    }
    std::ofstream ofs(path, std::ios::binary | std::ios::trunc);
    if (!ofs) {
        apimg::setLastError(std::string("无法写入图片文件: ") + path);
        return 0;
    }
    ofs.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
    return ofs.good() ? 1 : 0;
}

AP_EXPORT uint8_t* ap_img_encode_to_bytes(const ApImageHandle* img, const char* format, int quality, size_t* out_len) {
    if (out_len) *out_len = 0;
    if (!img || !img->ptr) return nullptr;
    std::vector<uint8_t> bytes;
    if (!apimg::encodeImageBytes(*img->ptr, format, quality, bytes)) return nullptr;
    auto* buf = static_cast<uint8_t*>(std::malloc(bytes.size()));
    if (!buf) return nullptr;
    std::memcpy(buf, bytes.data(), bytes.size());
    if (out_len) *out_len = bytes.size();
    return buf;
}

AP_EXPORT char* ap_img_encode_to_base64(const ApImageHandle* img, const char* format, int quality, size_t* out_len) {
    if (out_len) *out_len = 0;
    if (!img || !img->ptr) return nullptr;
    std::vector<uint8_t> bytes;
    if (!apimg::encodeImageBytes(*img->ptr, format, quality, bytes)) return nullptr;
    std::string b64 = apimg::encodeBase64(bytes.data(), bytes.size());
    auto* buf = static_cast<char*>(std::malloc(b64.size() + 1));
    if (!buf) return nullptr;
    std::memcpy(buf, b64.data(), b64.size() + 1);
    if (out_len) *out_len = b64.size();
    return buf;
}

// ==================== 图像变换与滤镜 ====================

AP_EXPORT ApImageHandle* ap_img_to_nrgba(ApImageHandle* img) {
    // 内部统一为 NRGBA，直接增加引用计数零拷贝返回
    return ap_img_retain(img);
}

AP_EXPORT ApImageHandle* ap_img_clip(ApImageHandle* img, int x1, int y1, int x2, int y2) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::clipImageView(img->ptr, x1, y1, x2, y2));
}

AP_EXPORT ApImageHandle* ap_img_resize(const ApImageHandle* img, int width, int height) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::resizeImage(*img->ptr, width, height));
}

AP_EXPORT ApImageHandle* ap_img_rotate(const ApImageHandle* img, int degree) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::rotateImage(*img->ptr, degree));
}

AP_EXPORT ApImageHandle* ap_img_grayscale(const ApImageHandle* img) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::grayscaleImage(*img->ptr));
}

AP_EXPORT ApImageHandle* ap_img_apply_threshold(const ApImageHandle* img, int threshold, int max_val, const char* typ) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::applyThreshold(*img->ptr, threshold, max_val, typ));
}

AP_EXPORT ApImageHandle* ap_img_apply_adaptive_threshold(
    const ApImageHandle* img, double max_value, const char* adaptive_method,
    const char* threshold_type, int block_size, double c_val) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::applyAdaptiveThreshold(*img->ptr, max_value, adaptive_method, threshold_type, block_size, c_val));
}

AP_EXPORT ApImageHandle* ap_img_apply_binarization(const ApImageHandle* img, int threshold) {
    if (!img || !img->ptr) return nullptr;
    return wrapImage(apimg::applyBinarization(*img->ptr, threshold));
}

// ==================== 无 OpenCV 模板匹配 ====================

AP_EXPORT int ap_img_find_image(
    int x1, int y1, int x2, int y2,
    const uint8_t* tpl_bytes, size_t tpl_len,
    const ApImageHandle* tpl_img_opt,
    int is_gray, int is_transparent, float sim, int display_id,
    int* out_x, int* out_y) {
    if (out_x) *out_x = -1;
    if (out_y) *out_y = -1;
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return 0;
    auto tpl = resolveTemplate(tpl_bytes, tpl_len, tpl_img_opt);
    if (!tpl) return 0;
    return apimg::findImageInImage(*frame, x1, y1, x2, y2, *tpl, is_gray != 0, is_transparent != 0, sim, out_x, out_y) ? 1 : 0;
}

AP_EXPORT int ap_img_find_image_from_image(
    const ApImageHandle* src,
    const uint8_t* tpl_bytes, size_t tpl_len,
    const ApImageHandle* tpl_img_opt,
    int is_gray, int is_transparent, float sim,
    int* out_x, int* out_y) {
    if (out_x) *out_x = -1;
    if (out_y) *out_y = -1;
    if (!src || !src->ptr) return 0;
    auto tpl = resolveTemplate(tpl_bytes, tpl_len, tpl_img_opt);
    if (!tpl) return 0;
    return apimg::findImageInImage(*src->ptr, 0, 0, src->ptr->width, src->ptr->height, *tpl,
                                   is_gray != 0, is_transparent != 0, sim, out_x, out_y) ? 1 : 0;
}

AP_EXPORT ApPoint* ap_img_find_image_all(
    int x1, int y1, int x2, int y2,
    const uint8_t* tpl_bytes, size_t tpl_len,
    const ApImageHandle* tpl_img_opt,
    int is_gray, int is_transparent, float sim, int display_id,
    size_t* out_count) {
    if (out_count) *out_count = 0;
    auto frame = apimg::getLatestFrame(display_id);
    if (!frame) return nullptr;
    auto tpl = resolveTemplate(tpl_bytes, tpl_len, tpl_img_opt);
    if (!tpl) return nullptr;
    auto pts = apimg::findImageAllInImage(*frame, x1, y1, x2, y2, *tpl, is_gray != 0, is_transparent != 0, sim);
    return allocPointsArray(pts, out_count);
}

} // extern "C"
