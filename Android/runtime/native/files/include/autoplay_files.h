#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AP_FILES_API __attribute__((visibility("default")))

/**
 * 释放本库分配返回的字符串/字节缓冲区内存（ap_files_read_bytes / ap_files_get_* / ap_files_list_dir 等返回指针）。
 */
AP_FILES_API void ap_files_free(void* ptr);

/** 获取最近一次错误信息 */
AP_FILES_API const char* ap_files_last_error(void);

/* ==================== 状态判断与创建 ==================== */

AP_FILES_API int ap_files_is_file(const char* path);
AP_FILES_API int ap_files_is_dir(const char* path);
AP_FILES_API int ap_files_is_empty_dir(const char* path);
AP_FILES_API int ap_files_exists(const char* path);
AP_FILES_API int ap_files_ensure_dir(const char* path);
AP_FILES_API int ap_files_create(const char* path);

/* ==================== 读写与追加（二进制安全） ==================== */

/** 读取文件完整字节，成功返回新分配缓冲区指针（末尾额外补 '\0'），out_len 写入真实字节数；失败返回 NULL */
AP_FILES_API uint8_t* ap_files_read_bytes(const char* path, size_t* out_len);

/** 覆盖写入字节数据，返回 1 成功 / 0 失败 */
AP_FILES_API int ap_files_write_bytes(const char* path, const uint8_t* data, size_t len);

/** 追加写入字节数据，返回 1 成功 / 0 失败 */
AP_FILES_API int ap_files_append_bytes(const char* path, const uint8_t* data, size_t len);

/* ==================== 复制、移动、重命名、删除 ==================== */

AP_FILES_API int ap_files_copy(const char* from_path, const char* to_path);
AP_FILES_API int ap_files_move(const char* from_path, const char* to_path);
AP_FILES_API int ap_files_rename(const char* path, const char* new_name);
AP_FILES_API int ap_files_remove(const char* path);

/* ==================== 路径解析、MD5 与目录遍历（返回 malloc 字符串，需 ap_files_free） ==================== */

AP_FILES_API char* ap_files_get_name(const char* path);
AP_FILES_API char* ap_files_get_name_without_ext(const char* path);
AP_FILES_API char* ap_files_get_extension(const char* path);
AP_FILES_API char* ap_files_get_md5(const char* path);
AP_FILES_API char* ap_files_abs_path(const char* relative_path);

/**
 * 列出目录下所有条目名称，以 '\0' 分隔连续存放在返回缓冲区中，out_count 返回条目数量。
 * 调用方使用完后调用 ap_files_free() 释放。失败返回 NULL。
 */
AP_FILES_API char* ap_files_list_dir(const char* path, size_t* out_count);

#ifdef __cplusplus
}
#endif
