#pragma once

#include <lua.hpp>

using AutoPlayStateInitFn = void (*)(lua_State* L);

/**
 * 注册子线程 LuaJIT 状态机初始化回调（由 main.cpp 设置，确保每个子线程拥有完整 AutoPlay API）。
 */
void setLuaThreadStateInitializer(AutoPlayStateInitFn initFn);

/**
 * 注册 thread.* 多线程模块（支持独立 OS 线程、跨线程传参/upvalue 捕获、共享 KV、Mutex、Channel）。
 */
void registerLuaThreadApi(lua_State* L);

/**
 * 支持协同中断唤醒的毫秒休眠：
 *  - 主线程中执行高精度毫秒休眠；
 *  - 子线程中通过条件变量等待，收到 interrupt/stop 后 <1ms 立即唤醒并返回 false。
 */
bool autoplayThreadSleepMs(long ms);

/**
 * 查询当前执行线程是否已收到中断请求。
 */
bool autoplayThreadIsInterrupted();

/**
 * 进程退出前优雅中断并回收所有工作线程，保证在 DexBridge / .so 卸载前 100% 退出。
 */
void shutdownLuaThreads();
