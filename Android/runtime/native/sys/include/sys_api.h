#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void ap_sys_free(void* ptr);

// system 模块原生实现
int ap_sys_get_pid(const char* process_name);
int64_t ap_sys_get_mem_kb(int pid);
double ap_sys_get_cpu_pct(int pid);
int ap_sys_set_boot_start(
    int enable,
    const char* exe_path,
    const char* cwd,
    const char* const* argv,
    int argc,
    char** out_err);

// utils 模块原生实现
char* ap_sys_shell(const char* cmd, size_t* out_len);
int64_t ap_sys_random(int64_t min_val, int64_t max_val);
void ap_sys_log(int is_error, const char* label, const char* msg);

#ifdef __cplusplus
}
#endif
