#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(__GNUC__) || defined(__clang__)
#define AP_PPOCR_EXPORT __attribute__((visibility("default")))
#else
#define AP_PPOCR_EXPORT
#endif

typedef struct ApPpocrHandle ApPpocrHandle;

typedef struct ApPpocrResult {
    int32_t x;
    int32_t y;
    int32_t width;
    int32_t height;
    int32_t center_x;
    int32_t center_y;
    double score;
    char* label;
} ApPpocrResult;

// Create a PP-OCR instance.
// version: "v5" or "v6"
// model_dir: optional explicit directory containing det.param/det.bin/rec.param/rec.bin/dict.txt
//            pass NULL or "" to auto-locate /data/local/tmp/ppocr/<version>
// num_threads: <= 0 for automatic optimal thread count
AP_PPOCR_EXPORT ApPpocrHandle* ap_ppocr_create(
    const char* version,
    const char* model_dir,
    int num_threads
);

AP_PPOCR_EXPORT void ap_ppocr_destroy(ApPpocrHandle* handle);

// Run OCR directly on NRGBA (R, G, B, A) pixel buffer with arbitrary row stride (zero-copy).
// offset_x, offset_y are added to output X/Y/CenterX/CenterY (used for screen ROI).
// color_str: NULL or "" for no filter, or "FFFFFF" / "FFFFFF-101010" / "FFFFFF|CCCCCC-101010".
// Returns >= 0 (number of results) on success, or -1 on error.
// Free out_results with ap_ppocr_free_results().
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
);

AP_PPOCR_EXPORT void ap_ppocr_free_results(ApPpocrResult* results, size_t count);

AP_PPOCR_EXPORT const char* ap_ppocr_last_error(void);

#ifdef __cplusplus
}
#endif
