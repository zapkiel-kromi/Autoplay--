#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 后端类型常量 */
#define AP_TOUCH_BACKEND_AUTO   0 /* 优先尝试 UHID，不可用时回退 UINPUT */
#define AP_TOUCH_BACKEND_UINPUT 1 /* Linux /dev/uinput (MT Protocol Type B) */
#define AP_TOUCH_BACKEND_UHID   2 /* Linux /dev/uhid (USB/I2C Multi-Touch Digitizer) */

/* 可视导出宏 */
#define AP_TOUCH_API __attribute__((visibility("default")))

/* ==================== 生命周期与配置 ==================== */

AP_TOUCH_API int  ap_touch_init(int backend, int screen_w, int screen_h, int rotation);
AP_TOUCH_API int  ap_touch_init_ex(
        int backend,
        int screen_w,
        int screen_h,
        int rotation,
        const char* custom_name,
        uint16_t vendor_id,
        uint16_t product_id
);
AP_TOUCH_API void ap_touch_destroy(void);
/** 销毁指定后端（1=UINPUT, 2=UHID, 0=全部） */
AP_TOUCH_API void ap_touch_destroy_backend(int backend);
AP_TOUCH_API void ap_touch_set_display(int screen_w, int screen_h, int rotation);
AP_TOUCH_API int  ap_touch_get_backend(void);
AP_TOUCH_API const char* ap_touch_last_error(void);

/* ==================== 按后端独立调用接口（uinput 与 uhid 可同时共存互不干扰） ==================== */

AP_TOUCH_API int ap_touch_down_ex(int backend, int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_move_ex(int backend, int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_up_ex(int backend, int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_release_all_ex(int backend);
AP_TOUCH_API int ap_touch_click_ex(int backend, int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_long_click_ex(int backend, int x, int y, int duration_ms, int finger_id);
AP_TOUCH_API int ap_touch_swipe_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id);
AP_TOUCH_API int ap_touch_swipe_bezier_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id);

/* ==================== 兼容单后端简化接口（操作最近初始化的默认后端） ==================== */

AP_TOUCH_API int ap_touch_down(int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_move(int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_up(int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_release_all(void);
AP_TOUCH_API int ap_touch_click(int x, int y, int finger_id);
AP_TOUCH_API int ap_touch_long_click(int x, int y, int duration_ms, int finger_id);
AP_TOUCH_API int ap_touch_swipe(int x1, int y1, int x2, int y2, int duration_ms, int finger_id);
AP_TOUCH_API int ap_touch_swipe_bezier(int x1, int y1, int x2, int y2, int duration_ms, int finger_id);

#ifdef __cplusplus
}
#endif
