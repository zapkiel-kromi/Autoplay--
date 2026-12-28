package com.autoplay.engine.input;

import android.accessibilityservice.AccessibilityService;
import android.app.UiAutomation;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.view.KeyEvent;

import java.lang.reflect.Constructor;
import java.lang.reflect.Method;

/**
 * 系统全局动作引擎：实现 Notifications / QuickSettings / PowerDialog / CollapsePanels。
 *
 * 底层依赖：
 *  - IStatusBarService ("statusbar"): 直接展开通知栏、快速设置与收起面板（免无障碍、毫秒级）
 *  - IWindowManager ("window") / UiAutomation(FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES) / 长按电源键兜底：弹出电源菜单
 */
public final class SystemActionEngine {

    private final KeyEngine keyEngine;
    private volatile Object statusBarService;
    private volatile Object windowManagerService;

    public SystemActionEngine(KeyEngine keyEngine) {
        this.keyEngine = keyEngine;
    }

    /**
     * 拉出通知栏
     *
     * @return 实际命中的底层实现名称（用于调试），失败时抛异常
     */
    public String notifications() {
        try {
            Object svc = getStatusBarService();
            if (svc != null) {
                Method m = svc.getClass().getMethod("expandNotificationsPanel");
                m.setAccessible(true);
                m.invoke(svc);
                return "IStatusBarService.expandNotificationsPanel";
            }
        } catch (Throwable ignored) {
            // 回退到 UiAutomation
        }

        if (performGlobalActionViaUiAutomation(AccessibilityService.GLOBAL_ACTION_NOTIFICATIONS)) {
            return "UiAutomation.GLOBAL_ACTION_NOTIFICATIONS";
        }
        throw new RuntimeException("拉出通知栏失败：IStatusBarService 与 UiAutomation 均不可用");
    }

    /**
     * 显示快速设置（下拉通知栏到底）
     */
    public String quickSettings() {
        try {
            Object svc = getStatusBarService();
            if (svc != null) {
                try {
                    Method m = svc.getClass().getMethod("expandSettingsPanel", String.class);
                    m.setAccessible(true);
                    m.invoke(svc, new Object[]{null});
                    return "IStatusBarService.expandSettingsPanel(null)";
                } catch (NoSuchMethodException e) {
                    Method m = svc.getClass().getMethod("expandSettingsPanel");
                    m.setAccessible(true);
                    m.invoke(svc);
                    return "IStatusBarService.expandSettingsPanel()";
                }
            }
        } catch (Throwable ignored) {
            // 回退到 UiAutomation
        }

        if (performGlobalActionViaUiAutomation(AccessibilityService.GLOBAL_ACTION_QUICK_SETTINGS)) {
            return "UiAutomation.GLOBAL_ACTION_QUICK_SETTINGS";
        }
        throw new RuntimeException("展开快速设置失败：IStatusBarService 与 UiAutomation 均不可用");
    }

    /**
     * 收起通知栏/快速设置面板（辅助调试方法）
     */
    public String collapsePanels() {
        try {
            Object svc = getStatusBarService();
            if (svc != null) {
                Method m = svc.getClass().getMethod("collapsePanels");
                m.setAccessible(true);
                m.invoke(svc);
                return "IStatusBarService.collapsePanels";
            }
        } catch (Throwable t) {
            throw new RuntimeException("收起通知栏失败: " + t.getMessage(), t);
        }
        throw new RuntimeException("无法获取 IStatusBarService");
    }

    /**
     * 弹出电源键菜单（依次尝试 IWindowManager -> UiAutomation -> 模拟长按 KEYCODE_POWER）
     */
    public String powerDialog() {
        // 1. 优先尝试 IWindowManager.showGlobalActions()（Root/System 权限直接生效，零副作用）
        try {
            Object wm = getWindowManagerService();
            if (wm != null) {
                Method m = wm.getClass().getMethod("showGlobalActions");
                m.setAccessible(true);
                m.invoke(wm);
                return "IWindowManager.showGlobalActions";
            }
        } catch (Throwable ignored) {
            // 非 System/Root 权限常见 SecurityException，自动降级
        }

        // 2. Shell 权限最稳方案：按需短连 UiAutomation (不压制其他无障碍服务) 执行 GLOBAL_ACTION_POWER_DIALOG
        if (performGlobalActionViaUiAutomation(AccessibilityService.GLOBAL_ACTION_POWER_DIALOG)) {
            return "UiAutomation.GLOBAL_ACTION_POWER_DIALOG";
        }

        // 3. 最终兜底：通过 InputManager 模拟长按电源键
        if (keyEngine.keyLongPress(KeyEvent.KEYCODE_POWER, 700L, 0)) {
            return "KeyEngine.longPress(KEYCODE_POWER)";
        }
        throw new RuntimeException("弹出电源菜单失败");
    }

    /**
     * 按需创建一次性 UiAutomation 会话执行全局动作，执行完立刻断开，
     * 并传入 FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES (1) 避免中断用户已开启的其他无障碍服务。
     */
    private boolean performGlobalActionViaUiAutomation(int globalAction) {
        HandlerThread thread = new HandlerThread("autoplay-uiauto");
        UiAutomation uiAutomation = null;
        try {
            thread.start();
            Looper looper = thread.getLooper();

            Class<?> connClass = Class.forName("android.app.UiAutomationConnection");
            Object connection = connClass.getDeclaredConstructor().newInstance();

            Class<?> iConnInterface = Class.forName("android.app.IUiAutomationConnection");
            Constructor<UiAutomation> ctor = UiAutomation.class.getDeclaredConstructor(Looper.class, iConnInterface);
            ctor.setAccessible(true);
            uiAutomation = ctor.newInstance(looper, connection);

            // 连接（优先使用 FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES = 1）
            try {
                Method connectWithFlags = UiAutomation.class.getDeclaredMethod("connect", int.class);
                connectWithFlags.setAccessible(true);
                connectWithFlags.invoke(uiAutomation, 1);
            } catch (NoSuchMethodException e) {
                Method connect = UiAutomation.class.getDeclaredMethod("connect");
                connect.setAccessible(true);
                connect.invoke(uiAutomation);
            }

            return uiAutomation.performGlobalAction(globalAction);
        } catch (Throwable ignored) {
            return false;
        } finally {
            if (uiAutomation != null) {
                try {
                    Method disconnect = UiAutomation.class.getDeclaredMethod("disconnect");
                    disconnect.setAccessible(true);
                    disconnect.invoke(uiAutomation);
                } catch (Throwable ignored) {
                }
            }
            thread.quitSafely();
        }
    }

    private Object getStatusBarService() throws Exception {
        if (statusBarService != null) {
            return statusBarService;
        }
        IBinder binder = getSystemServiceBinder("statusbar");
        if (binder == null) {
            return null;
        }
        Class<?> stub = Class.forName("com.android.internal.statusbar.IStatusBarService$Stub");
        Method asInterface = stub.getDeclaredMethod("asInterface", IBinder.class);
        asInterface.setAccessible(true);
        statusBarService = asInterface.invoke(null, binder);
        return statusBarService;
    }

    private Object getWindowManagerService() throws Exception {
        if (windowManagerService != null) {
            return windowManagerService;
        }
        IBinder binder = getSystemServiceBinder("window");
        if (binder == null) {
            return null;
        }
        Class<?> stub = Class.forName("android.view.IWindowManager$Stub");
        Method asInterface = stub.getDeclaredMethod("asInterface", IBinder.class);
        asInterface.setAccessible(true);
        windowManagerService = asInterface.invoke(null, binder);
        return windowManagerService;
    }

    private static IBinder getSystemServiceBinder(String name) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Method getService = sm.getDeclaredMethod("getService", String.class);
        getService.setAccessible(true);
        return (IBinder) getService.invoke(null, name);
    }
}
