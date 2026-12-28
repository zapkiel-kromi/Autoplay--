#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void ap_https_free(void* ptr);

// 发送 GET 请求；返回 HTTP 状态码（>0 成功，0 表示网络/TLS/超时错误，此时 *out_body 存放错误文本）
int ap_https_get(
    const char* url,
    int timeout_ms,
    uint8_t** out_body,
    size_t* out_len);

// 发送 POST 请求；未提供 Content-Type 时默认 application/json
int ap_https_post(
    const char* url,
    const uint8_t* body,
    size_t body_len,
    const char* const* header_keys,
    const char* const* header_vals,
    size_t header_count,
    int timeout_ms,
    uint8_t** out_body,
    size_t* out_len);

// 发送 multipart/form-data 文件上传请求
int ap_https_post_multipart(
    const char* url,
    const char* file_name,
    const uint8_t* file_data,
    size_t file_len,
    int timeout_ms,
    uint8_t** out_body,
    size_t* out_len);

#ifdef __cplusplus
}
#endif
