#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__GNUC__) || defined(__clang__)
#define AP_YOLO_EXPORT __attribute__((visibility("default")))
#else
#define AP_YOLO_EXPORT
#endif

typedef struct ApYoloHandle ApYoloHandle;

typedef struct ApYoloResult {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t center_x;
    int32_t center_y;
    double score;
    char* label;
} ApYoloResult;

// Create a YOLO detector instance (supports "v5" and "v8").
// num_threads: <= 0 for automatic CPU thread count.
// param_path / bin_path: NCNN model files.
// labels_csv: comma-separated class names, e.g. "person,bicycle,car".
// conf_thresh / nms_thresh / target_size: <= 0 uses optimal defaults (0.25, 0.45, 640).
AP_YOLO_EXPORT ApYoloHandle* ap_yolo_create(
    const char* version,
    int num_threads,
    const char* param_path,
    const char* bin_path,
    const char* labels_csv,
    float conf_thresh,
    float nms_thresh,
    int target_size
);

AP_YOLO_EXPORT void ap_yolo_destroy(ApYoloHandle* handle);

// Run detection directly on NRGBA (R,G,B,A) pixel buffer with arbitrary row stride (zero-copy).
// offset_x, offset_y are added to output X/Y/CenterX/CenterY (used for screen ROI).
// Returns >= 0 (number of detections) on success, or -1 on error.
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
);

AP_YOLO_EXPORT void ap_yolo_free_results(ApYoloResult* results, size_t count);

AP_YOLO_EXPORT const char* ap_yolo_last_error(void);

#ifdef __cplusplus
}
#endif
