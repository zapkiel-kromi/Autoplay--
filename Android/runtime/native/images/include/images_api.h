#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ApImageHandle ApImageHandle;

typedef struct ApPoint {
    int32_t x;
    int32_t y;
} ApPoint;

typedef struct ApImageInfo {
    int32_t width;
    int32_t height;
    int32_t stride;
    int32_t display_id;
    uint64_t frame_seq;
    uintptr_t data_ptr;
} ApImageInfo;

typedef struct ApDecoderStats {
    int32_t display_id;
    int32_t width;
    int32_t height;
    uint64_t frames_decoded;
    uint64_t last_frame_ms;
    int32_t active;
} ApDecoderStats;

// 基础生命周期与内存释放
void ap_img_free(void* ptr);
const char* ap_img_last_error(void);
void ap_img_release(ApImageHandle* img);
ApImageHandle* ap_img_retain(ApImageHandle* img);
int ap_img_get_info(const ApImageHandle* img, ApImageInfo* out_info);

// H.264 实时流解码器控制（连接 Java ScreenStreamEngine 本地 Hub）
int ap_img_connect_hub(int port);
void ap_img_disconnect_hub(void);
int ap_img_wait_frame(int display_id, int timeout_ms);
int ap_img_get_decoder_stats(int display_id, ApDecoderStats* out_stats);
void ap_img_set_callback_enabled(int enabled);
ApImageHandle* ap_img_poll_callback_frame(int* out_display_id);

// 零拷贝截屏与取色/找色（直接读取当前帧指针，不发生像素拷贝）
ApImageHandle* ap_img_capture_screen(int x1, int y1, int x2, int y2, int display_id);
int ap_img_pixel(int x, int y, int display_id, char* out_hex7);
int ap_img_cmp_color(int x, int y, const char* color_str, float sim, int display_id);
int ap_img_find_color(int x1, int y1, int x2, int y2, const char* color_str, float sim, int dir, int display_id, int* out_x, int* out_y);
int ap_img_get_color_count(int x1, int y1, int x2, int y2, const char* color_str, float sim, int display_id);
int ap_img_detects_multi_colors(const char* colors, float sim, int display_id);
int ap_img_find_multi_colors(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, int* out_x, int* out_y);
ApPoint* ap_img_find_multi_colors_all(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, size_t* out_count);

// 图片编解码与 I/O（纯 C++ PNG / JPEG / BMP / Base64，零 OpenCV）
ApImageHandle* ap_img_read_from_path(const char* path);
ApImageHandle* ap_img_read_from_bytes(const uint8_t* data, size_t len);
ApImageHandle* ap_img_read_from_base64(const char* b64_str, size_t len);
int ap_img_save(const ApImageHandle* img, const char* path, int quality);
uint8_t* ap_img_encode_to_bytes(const ApImageHandle* img, const char* format, int quality, size_t* out_len);
char* ap_img_encode_to_base64(const ApImageHandle* img, const char* format, int quality, size_t* out_len);

// 图像变换与滤波（Clip / ToNrgba 零拷贝）
ApImageHandle* ap_img_to_nrgba(ApImageHandle* img);
ApImageHandle* ap_img_clip(ApImageHandle* img, int x1, int y1, int x2, int y2);
ApImageHandle* ap_img_resize(const ApImageHandle* img, int width, int height);
ApImageHandle* ap_img_rotate(const ApImageHandle* img, int degree);
ApImageHandle* ap_img_grayscale(const ApImageHandle* img);
ApImageHandle* ap_img_apply_threshold(const ApImageHandle* img, int threshold, int max_val, const char* typ);
ApImageHandle* ap_img_apply_adaptive_threshold(
    const ApImageHandle* img, double max_value, const char* adaptive_method,
    const char* threshold_type, int block_size, double c_val);
ApImageHandle* ap_img_apply_binarization(const ApImageHandle* img, int threshold);

// 高性能无 OpenCV 模板匹配（支持灰度、透明图、粗到精金字塔 + 特征锚点早退 + NMS）
int ap_img_find_image(
    int x1, int y1, int x2, int y2,
    const uint8_t* tpl_bytes, size_t tpl_len,
    const ApImageHandle* tpl_img_opt,
    int is_gray, int is_transparent, float sim, int display_id,
    int* out_x, int* out_y);

int ap_img_find_image_from_image(
    const ApImageHandle* src,
    const uint8_t* tpl_bytes, size_t tpl_len,
    const ApImageHandle* tpl_img_opt,
    int is_gray, int is_transparent, float sim,
    int* out_x, int* out_y);

ApPoint* ap_img_find_image_all(
    int x1, int y1, int x2, int y2,
    const uint8_t* tpl_bytes, size_t tpl_len,
    const ApImageHandle* tpl_img_opt,
    int is_gray, int is_transparent, float sim, int display_id,
    size_t* out_count);

#ifdef __cplusplus
}
#endif
