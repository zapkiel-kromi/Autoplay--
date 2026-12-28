#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__GNUC__) || defined(__clang__)
#define AP_API __attribute__((visibility("default")))
#else
#define AP_API
#endif

/* ==================== 共享数据结构（与各子 .so 保持二进制一致） ==================== */

typedef struct ApImageHandle ApImageHandle;
typedef struct ApPpocrHandle ApPpocrHandle;
typedef struct ApYoloHandle  ApYoloHandle;

typedef struct ApPoint {
    int32_t x;
    int32_t y;
} ApPoint;

typedef struct ApImageInfo {
    int32_t  width;
    int32_t  height;
    int32_t  stride;
    int32_t  display_id;
    uint64_t frame_seq;
    uintptr_t data_ptr;
} ApImageInfo;

typedef struct ApDecoderStats {
    int32_t  display_id;
    int32_t  width;
    int32_t  height;
    uint64_t frames_decoded;
    uint64_t last_frame_ms;
    int32_t  active;
} ApDecoderStats;

typedef struct ApPpocrResult {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t center_x;
    int32_t center_y;
    double  score;
    char*   label;
} ApPpocrResult;

typedef struct ApYoloResult {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t center_x;
    int32_t center_y;
    double  score;
    char*   label;
} ApYoloResult;

/* ==================== 1. 核心生命周期 & DEX 管道 RPC ==================== */

AP_API void        ap_core_set_runtime_dir(const char* dir);
AP_API const char* ap_core_get_runtime_dir(void);
AP_API void        ap_core_set_args(int argc, const char* const* argv);

/* 从磁盘路径初始化 DEX 引擎；dex_path/uihost_apk_path 传 NULL/"" 时自动在 runtime_dir 查找 */
AP_API int         ap_core_init(const char* dex_path, const char* uihost_apk_path);

/* 从内存原始字节（解压后的 DEX + 可选 UIHost APK）初始化 DEX 引擎 */
AP_API int         ap_core_init_from_memory(const uint8_t* dex_data, size_t dex_size,
                                            const uint8_t* uihost_apk_data, size_t uihost_apk_size);

AP_API int         ap_core_is_initialized(void);
AP_API void        ap_core_shutdown(void);

AP_API int         ap_core_dex_pid(void);
AP_API int         ap_core_sdk_int(void);
AP_API const char* ap_core_backend_name(void);
AP_API const char* ap_core_target_abi(void);

AP_API int64_t     ap_core_now_ms(void);
AP_API void        ap_core_sleep(int64_t ms);
AP_API void        ap_core_free(void* ptr);
AP_API const char* ap_core_last_error(void);

/* 通用线程安全 DEX RPC：返回 1 成功 / 0 失败；out_payload 需通过 ap_core_free 释放 */
AP_API int         ap_dex_rpc(const char* cmd, char** out_payload, size_t* out_len);

/* ==================== 0. 万能动态分发入口（供 Lua / Python / JS 等极薄语言前端通用接入） ==================== */

/* 调用模块静态函数：out_json 返回 {"ok":true,"r":[...]} 或 {"ok":false,"err":"..."}，需 ap_core_free 释放 */
AP_API int         ap_invoke(const char* module, const char* method,
                             const char* args_json, char** out_json, size_t* out_len);

/* 调用对象句柄方法：kind 如 "image"/"ppocr"/"yolo"/"uiacc"/"uiobj"/"hud"/"vdisplay"/"uilayout" */
AP_API int         ap_invoke_obj(const char* kind, int64_t handle_id, const char* method,
                                 const char* args_json, char** out_json, size_t* out_len);

/* 加密签名分发入口（供零虚拟机 AOT 原生二进制调用：不暴露任何明文模块/方法名） */
AP_API int         ap_invoke_enc(const uint8_t* enc_mod_method, size_t enc_len, uint32_t key,
                                 const char* args_json, char** out_json, size_t* out_len);
AP_API int         ap_invoke_obj_enc(const char* kind, int64_t handle_id,
                                     const uint8_t* enc_method, size_t enc_len, uint32_t key,
                                     const char* args_json, char** out_json, size_t* out_len);

/* 释放对象句柄（供各语言 GC / 析构器调用） */
AP_API void        ap_release_handle(const char* kind, int64_t handle_id);

/* 返回平台支持的所有模块名称清单 (JSON 数组) */
AP_API const char* ap_list_api_json(void);

/* 导出示例原生 C 函数（兼容测试） */
AP_API int         autoplay_native_add(int a, int b);

/* ==================== 2. 独立硬件触控 (libautoplay_touch.so: 1=uinput, 2=uhid) ==================== */

AP_API void ap_touch_set_so_path(const char* path);
AP_API void ap_touch_set_display(int width, int height, int rotation);
AP_API int  ap_touch_down_ex(int backend, int x, int y, int finger_id);
AP_API int  ap_touch_move_ex(int backend, int x, int y, int finger_id);
AP_API int  ap_touch_up_ex(int backend, int x, int y, int finger_id);
AP_API int  ap_touch_release_all_ex(int backend);
AP_API int  ap_touch_click_ex(int backend, int x, int y, int finger_id);
AP_API int  ap_touch_long_click_ex(int backend, int x, int y, int duration_ms, int finger_id);
AP_API int  ap_touch_swipe_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id);
AP_API int  ap_touch_swipe_bezier_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id);

/* ==================== 3. 原生文件操作 (libautoplay_files.so) ==================== */

AP_API void     ap_files_set_so_path(const char* path);
AP_API void     ap_files_free_buf(void* ptr);
AP_API int      ap_files_is_file(const char* path);
AP_API int      ap_files_is_dir(const char* path);
AP_API int      ap_files_is_empty_dir(const char* path);
AP_API int      ap_files_exists(const char* path);
AP_API int      ap_files_ensure_dir(const char* path);
AP_API int      ap_files_create(const char* path);
AP_API uint8_t* ap_files_read_bytes(const char* path, size_t* out_len);
AP_API int      ap_files_write_bytes(const char* path, const uint8_t* data, size_t len);
AP_API int      ap_files_append_bytes(const char* path, const uint8_t* data, size_t len);
AP_API int      ap_files_copy(const char* from_path, const char* to_path);
AP_API int      ap_files_move(const char* from_path, const char* to_path);
AP_API int      ap_files_rename(const char* path, const char* new_name);
AP_API int      ap_files_remove(const char* path);
AP_API char*    ap_files_get_name(const char* path);
AP_API char*    ap_files_get_name_without_ext(const char* path);
AP_API char*    ap_files_get_extension(const char* path);
AP_API char*    ap_files_get_md5(const char* path);
AP_API char*    ap_files_abs_path(const char* path);
AP_API char*    ap_files_list_dir(const char* path, size_t* out_count);

/* ==================== 4. 原生图色 + H.264 截屏流 (libautoplay_images.so + DEX Hub) ==================== */

AP_API void           ap_img_set_so_path(const char* path);
AP_API void           ap_img_free_buf(void* ptr);
AP_API int            ap_img_start_stream(int display_id, int fps, int bitrate);
AP_API int            ap_img_stop_stream(int display_id);
AP_API int            ap_img_ensure_stream(int display_id, int wait_ms);
AP_API int            ap_img_get_decoder_stats(int display_id, ApDecoderStats* out_stats);
AP_API int            ap_img_set_callback_enabled(int enabled);
AP_API ApImageHandle* ap_img_poll_callback_frame(int* out_display_id);

AP_API void           ap_img_release(ApImageHandle* img);
AP_API ApImageHandle* ap_img_retain(ApImageHandle* img);
AP_API int            ap_img_get_info(const ApImageHandle* img, ApImageInfo* out_info);

AP_API ApImageHandle* ap_img_capture_screen(int x1, int y1, int x2, int y2, int display_id);
AP_API int            ap_img_pixel(int x, int y, int display_id, char* out_hex7);
AP_API int            ap_img_cmp_color(int x, int y, const char* color_str, float sim, int display_id);
AP_API int            ap_img_find_color(int x1, int y1, int x2, int y2, const char* color_str, float sim, int dir, int display_id, int* out_x, int* out_y);
AP_API int            ap_img_get_color_count(int x1, int y1, int x2, int y2, const char* color_str, float sim, int display_id);
AP_API int            ap_img_detects_multi_colors(const char* colors, float sim, int display_id);
AP_API int            ap_img_find_multi_colors(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, int* out_x, int* out_y);
AP_API ApPoint*       ap_img_find_multi_colors_all(int x1, int y1, int x2, int y2, const char* colors, float sim, int dir, int display_id, size_t* out_count);

AP_API ApImageHandle* ap_img_read_from_path(const char* path);
AP_API ApImageHandle* ap_img_read_from_bytes(const uint8_t* data, size_t len);
AP_API ApImageHandle* ap_img_read_from_base64(const char* b64_str, size_t len);
AP_API int            ap_img_save(const ApImageHandle* img, const char* path, int quality);
AP_API uint8_t*       ap_img_encode_to_bytes(const ApImageHandle* img, const char* format, int quality, size_t* out_len);
AP_API char*          ap_img_encode_to_base64(const ApImageHandle* img, const char* format, int quality, size_t* out_len);

AP_API ApImageHandle* ap_img_to_nrgba(ApImageHandle* img);
AP_API ApImageHandle* ap_img_clip(ApImageHandle* img, int x1, int y1, int x2, int y2);
AP_API ApImageHandle* ap_img_resize(const ApImageHandle* img, int width, int height);
AP_API ApImageHandle* ap_img_rotate(const ApImageHandle* img, int degree);
AP_API ApImageHandle* ap_img_grayscale(const ApImageHandle* img);
AP_API ApImageHandle* ap_img_apply_threshold(const ApImageHandle* img, int threshold, int max_val, const char* typ);
AP_API ApImageHandle* ap_img_apply_adaptive_threshold(const ApImageHandle* img, double max_value, const char* adaptive_method, const char* threshold_type, int block_size, double c_val);
AP_API ApImageHandle* ap_img_apply_binarization(const ApImageHandle* img, int threshold);

AP_API int            ap_img_find_image(int x1, int y1, int x2, int y2, const uint8_t* tpl_bytes, size_t tpl_len, const ApImageHandle* tpl_img_opt, int is_gray, int is_transparent, float sim, int display_id, int* out_x, int* out_y);
AP_API int            ap_img_find_image_from_image(const ApImageHandle* src, const uint8_t* tpl_bytes, size_t tpl_len, const ApImageHandle* tpl_img_opt, int is_gray, int is_transparent, float sim, int* out_x, int* out_y);
AP_API ApPoint*       ap_img_find_image_all(int x1, int y1, int x2, int y2, const uint8_t* tpl_bytes, size_t tpl_len, const ApImageHandle* tpl_img_opt, int is_gray, int is_transparent, float sim, int display_id, size_t* out_count);

/* ==================== 5. 原生 HTTP/HTTPS (libautoplay_https.so) ==================== */

AP_API void ap_https_free_buf(void* ptr);
AP_API int  ap_https_get(const char* url, int timeout_ms, uint8_t** out_body, size_t* out_len);
AP_API int  ap_https_post(const char* url, const uint8_t* body, size_t body_len,
                          const char* const* header_keys, const char* const* header_vals, size_t header_count,
                          int timeout_ms, uint8_t** out_body, size_t* out_len);
AP_API int  ap_https_post_multipart(const char* url, const char* file_name,
                                    const uint8_t* file_data, size_t file_len,
                                    int timeout_ms, uint8_t** out_body, size_t* out_len);

/* ==================== 6. 系统与工具 (libautoplay_sys.so + 进程/编解码辅助) ==================== */

AP_API void    ap_sys_free_buf(void* ptr);
AP_API int     ap_sys_get_pid(const char* name);
AP_API double  ap_sys_get_mem_kb(int pid);
AP_API double  ap_sys_get_cpu_pct(int pid);
AP_API int     ap_sys_restart_self(void);
AP_API int     ap_sys_set_boot_start(int enable, char** out_err);

AP_API char*   ap_utils_shell(const char* cmd, size_t* out_len);
AP_API int64_t ap_utils_random(int64_t min_val, int64_t max_val);
AP_API void    ap_utils_log(int level, const char* tag, const char* msg);
AP_API uint8_t* ap_utils_base64_decode(const char* src, size_t src_len, size_t* out_len);
AP_API char*    ap_utils_base64_encode(const uint8_t* src, size_t src_len, size_t* out_len);

/* ==================== 7. PP-OCR 推理 (libautoplay_ppocr.so + libncnn.so) ==================== */

AP_API ApPpocrHandle* ap_ppocr_create(const char* version, const char* model_dir, int num_threads);
AP_API void           ap_ppocr_destroy(ApPpocrHandle* handle);
AP_API int            ap_ppocr_ocr_screen(ApPpocrHandle* handle, int x1, int y1, int x2, int y2, const char* color_str, int display_id, ApPpocrResult** out_results, size_t* out_count);
AP_API int            ap_ppocr_ocr_image(ApPpocrHandle* handle, const ApImageHandle* img, const char* color_str, ApPpocrResult** out_results, size_t* out_count);
AP_API int            ap_ppocr_ocr_base64(ApPpocrHandle* handle, const char* b64, size_t b64_len, const char* color_str, ApPpocrResult** out_results, size_t* out_count);
AP_API int            ap_ppocr_ocr_path(ApPpocrHandle* handle, const char* path, const char* color_str, ApPpocrResult** out_results, size_t* out_count);
AP_API void           ap_ppocr_free_results(ApPpocrResult* results, size_t count);

/* ==================== 8. YOLO 目标检测 (libautoplay_yolo.so + libncnn.so) ==================== */

AP_API ApYoloHandle*  ap_yolo_create(const char* version, int num_threads, const char* param_path, const char* bin_path, const char* labels_csv, float conf_thresh, float nms_thresh, int target_size);
AP_API void           ap_yolo_destroy(ApYoloHandle* handle);
AP_API int            ap_yolo_detect_screen(ApYoloHandle* handle, int x1, int y1, int x2, int y2, int display_id, ApYoloResult** out_results, size_t* out_count);
AP_API int            ap_yolo_detect_image(ApYoloHandle* handle, const ApImageHandle* img, ApYoloResult** out_results, size_t* out_count);
AP_API int            ap_yolo_detect_base64(ApYoloHandle* handle, const char* b64, size_t b64_len, ApYoloResult** out_results, size_t* out_count);
AP_API int            ap_yolo_detect_path(ApYoloHandle* handle, const char* path, ApYoloResult** out_results, size_t* out_count);
AP_API void           ap_yolo_free_results(ApYoloResult* results, size_t count);

#ifdef __cplusplus
}
#endif
