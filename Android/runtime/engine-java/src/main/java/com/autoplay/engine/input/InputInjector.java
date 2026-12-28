package com.autoplay.engine.input;

import android.os.IBinder;
import android.view.InputEvent;

import java.lang.reflect.Method;

/**
 * 封装 Android 系统隐藏 API InputManager / InputManagerGlobal / IInputManager，
 * 实现跨 Android 版本 (Android 7 ~ Android 16+) 的系统级事件注入。
 */
public final class InputInjector {

    /** 异步注入：立即返回，不等待事件分发完成（最适合高频/滑动场景） */
    public static final int MODE_ASYNC = 0;

    /** 同步等待注入结果 */
    public static final int MODE_WAIT_FOR_RESULT = 1;

    /** 同步等待目标窗口处理完成 */
    public static final int MODE_WAIT_FOR_FINISH = 2;

    private final Object targetInstance;
    private final Method injectMethod;
    private final Method setDisplayIdMethod;
    private final String backendName;

    public InputInjector() throws Exception {
        BackendHolder holder = resolveBackend();
        this.targetInstance = holder.instance;
        this.injectMethod = holder.injectMethod;
        this.backendName = holder.name;
        this.setDisplayIdMethod = resolveSetDisplayIdMethod();
    }

    /**
     * 向 InputDispatcher 注入一个 InputEvent（MotionEvent / KeyEvent）
     */
    public boolean injectInputEvent(InputEvent event, int mode) {
        try {
            Object result = injectMethod.invoke(targetInstance, event, mode);
            return Boolean.TRUE.equals(result);
        } catch (Throwable t) {
            throw new RuntimeException("injectInputEvent 调用失败 (" + backendName + "): " + getRootMessage(t), t);
        }
    }

    /**
     * 为事件设置目标屏幕 displayId（Android 10+ 有效，低版本自动忽略）
     */
    public void setDisplayId(InputEvent event, int displayId) {
        if (displayId <= 0 || setDisplayIdMethod == null) {
            return;
        }
        try {
            setDisplayIdMethod.invoke(event, displayId);
        } catch (Throwable ignored) {
            // 部分 ROM 或低版本不支持时忽略，退回默认屏幕
        }
    }

    public String getBackendName() {
        return backendName;
    }

    private static BackendHolder resolveBackend() throws Exception {
        Exception lastError = null;

        // 1. 优先尝试 Android 14+ (API 34+): android.hardware.input.InputManagerGlobal
        try {
            Class<?> clazz = Class.forName("android.hardware.input.InputManagerGlobal");
            Method getInstance = clazz.getDeclaredMethod("getInstance");
            getInstance.setAccessible(true);
            Object instance = getInstance.invoke(null);
            if (instance != null) {
                Method inject = clazz.getMethod("injectInputEvent", InputEvent.class, int.class);
                inject.setAccessible(true);
                return new BackendHolder(instance, inject, "InputManagerGlobal");
            }
        } catch (Exception e) {
            lastError = e;
        }

        // 2. 回退 Android 13 及以下: android.hardware.input.InputManager
        try {
            Class<?> clazz = Class.forName("android.hardware.input.InputManager");
            Method getInstance = clazz.getDeclaredMethod("getInstance");
            getInstance.setAccessible(true);
            Object instance = getInstance.invoke(null);
            if (instance != null) {
                Method inject = clazz.getMethod("injectInputEvent", InputEvent.class, int.class);
                inject.setAccessible(true);
                return new BackendHolder(instance, inject, "InputManager");
            }
        } catch (Exception e) {
            lastError = e;
        }

        // 3. 最终兜底：直接通过 ServiceManager 获取 Binder 并转为 IInputManager
        try {
            Class<?> serviceManagerClass = Class.forName("android.os.ServiceManager");
            Method getService = serviceManagerClass.getDeclaredMethod("getService", String.class);
            getService.setAccessible(true);
            IBinder binder = (IBinder) getService.invoke(null, "input");
            if (binder != null) {
                Class<?> stubClass = Class.forName("android.hardware.input.IInputManager$Stub");
                Method asInterface = stubClass.getDeclaredMethod("asInterface", IBinder.class);
                asInterface.setAccessible(true);
                Object iInputManager = asInterface.invoke(null, binder);
                if (iInputManager != null) {
                    Method inject = iInputManager.getClass().getMethod("injectInputEvent", InputEvent.class, int.class);
                    inject.setAccessible(true);
                    return new BackendHolder(iInputManager, inject, "IInputManager(ServiceManager)");
                }
            }
        } catch (Exception e) {
            lastError = e;
        }

        throw new IllegalStateException("无法初始化任何 InputManager 注入后端，请确认运行在 Android app_process (shell/root) 环境中", lastError);
    }

    private static Method resolveSetDisplayIdMethod() {
        try {
            Method method = InputEvent.class.getMethod("setDisplayId", int.class);
            method.setAccessible(true);
            return method;
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static String getRootMessage(Throwable t) {
        Throwable cur = t;
        while (cur.getCause() != null) {
            cur = cur.getCause();
        }
        return cur.getClass().getSimpleName() + ": " + cur.getMessage();
    }

    private static final class BackendHolder {
        final Object instance;
        final Method injectMethod;
        final String name;

        BackendHolder(Object instance, Method injectMethod, String name) {
            this.instance = instance;
            this.injectMethod = injectMethod;
            this.name = name;
        }
    }
}
