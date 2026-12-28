package com.autoplay.engine.ui;

import android.content.ContentResolver;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.IContentProvider;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.hardware.display.DisplayManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.Process;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.ContextThemeWrapper;
import android.view.Display;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.lang.reflect.Field;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.Callable;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * 原生悬浮 UI 宿主内核（Android 7~14 app_process 与 Android 15+ AutoPlayUIHost 共享）。
 *
 * 职责聚焦：
 *  1) 初始化系统/宿主 Context（自动修复 Android 12+ uid=2000 shell 包名、ContentResolver 与字体表）；
 *  2) 统一主线程同步调度 (runOnMainSync)、WindowManager 窗口类型回退与 Toast 显示；
 *  3) 统一事件队列 (emitFlatEvent / pollEvents) 与退出清理 (destroyAll)；
 *  4) 协议分发至三大专业管理器：FlatUiManager (扁平/XML 浮窗)、HudManager (HUD/透视画布)、VDisplayPreviewManager (虚拟屏预览)。
 */
public final class NativeUiEngine {

    private static final int TYPE_APPLICATION_OVERLAY = 2038;
    private static final int TYPE_PHONE = 2002;
    private static final int TYPE_SYSTEM_ALERT = 2003;
    private static final int TYPE_ACCESSIBILITY_OVERLAY = 2032;
    private static final int TYPE_SECURE_SYSTEM_OVERLAY = 2015;

    private final Handler mainHandler;
    private final LinkedBlockingQueue<JSONObject> eventQueue = new LinkedBlockingQueue<>(2048);

    private volatile Context systemContext;
    private volatile boolean contextInitAttempted = false;
    private final boolean usingHostAppContext;
    private final VDisplayPreviewManager vdisplayPreviewManager;
    private final HudManager hudManager;
    private final FlatUiManager flatUiManager;

    private View activeToastView;
    private WindowManager activeToastWm;
    private Runnable activeToastDismissTask;
    private volatile long activeToastExpireAtMs = 0L;

    public NativeUiEngine() {
        this.mainHandler = new Handler(Looper.getMainLooper());
        this.usingHostAppContext = false;
        this.vdisplayPreviewManager = new VDisplayPreviewManager(this);
        this.hudManager = new HudManager(this);
        this.flatUiManager = new FlatUiManager(this);
    }

    /**
     * 供轻量化宿主 APK (AutoPlayUIHost) 传入真实 Application Context 使用。
     */
    public NativeUiEngine(Context hostAppContext) {
        this.mainHandler = new Handler(Looper.getMainLooper());
        this.usingHostAppContext = true;
        this.contextInitAttempted = true;
        this.systemContext = new ContextThemeWrapper(hostAppContext, android.R.style.Theme_DeviceDefault);
        this.vdisplayPreviewManager = new VDisplayPreviewManager(this);
        this.hudManager = new HudManager(this);
        this.flatUiManager = new FlatUiManager(this);
    }

    public boolean isUsingHostAppContext() {
        return usingHostAppContext;
    }

    public Context getHostContextForDisplay(final int displayId) throws Exception {
        if (systemContext == null) {
            runOnMainSync(new Callable<Void>() {
                @Override
                public Void call() {
                    ensureSystemContextOnMainThread();
                    return null;
                }
            });
        }
        return requireContext(displayId);
    }

    /**
     * 必须在 Main Thread 初始化 ActivityThread.systemMain()。
     */
    public void ensureSystemContextOnMainThread() {
        if (systemContext != null || contextInitAttempted) {
            return;
        }
        contextInitAttempted = true;
        ensureTypefaceInitialized();
        try {
            Class<?> atClass = Class.forName("android.app.ActivityThread");
            Object at = null;
            try {
                at = atClass.getMethod("currentActivityThread").invoke(null);
            } catch (Throwable ignored) {
            }
            if (at == null) {
                at = atClass.getMethod("systemMain").invoke(null);
            }
            if (at != null) {
                Context base = (Context) atClass.getMethod("getSystemContext").invoke(at);
                if (base != null) {
                    if (Process.myUid() == 2000) {
                        patchActivityThreadForShell(at, "com.android.shell");
                        patchContextPackageForShell(base, "com.android.shell");
                        try {
                            Context shellCtx = base.createPackageContext(
                                    "com.android.shell", Context.CONTEXT_IGNORE_SECURITY);
                            if (shellCtx != null) {
                                base = shellCtx;
                            }
                        } catch (Throwable t) {
                            System.err.println("[AutoPlay-UI] createPackageContext(com.android.shell) 失败: " + t.getMessage());
                        }
                        patchContextPackageForShell(base, "com.android.shell");
                    }
                    final String effectivePkg = (Process.myUid() == 2000) ? "com.android.shell" : base.getPackageName();
                    final ContentResolver safeResolver = createSafeContentResolver(base);
                    if (Process.myUid() == 2000) {
                        installSafeResolverOnInitialApp(at, safeResolver);
                    }
                    systemContext = new ContextThemeWrapper(base, android.R.style.Theme_DeviceDefault) {
                        @Override
                        public String getPackageName() {
                            return effectivePkg;
                        }

                        public String getOpPackageName() {
                            return effectivePkg;
                        }

                        @Override
                        public ContentResolver getContentResolver() {
                            return safeResolver;
                        }
                    };
                    System.err.println("[AutoPlay-UI] ActivityThread.systemMain() 初始化成功, pkg="
                            + systemContext.getPackageName() + ", uid=" + Process.myUid());
                }
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay-UI] 初始化 systemContext 失败: " + t.getClass().getSimpleName() + ": " + t.getMessage());
        }
    }

    private void ensureTypefaceInitialized() {
        try {
            if (Build.VERSION.SDK_INT >= 31) {
                Method loadFonts = Typeface.class.getDeclaredMethod("loadPreinstalledSystemFontMap");
                loadFonts.setAccessible(true);
                loadFonts.invoke(null);
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay-UI] loadPreinstalledSystemFontMap 提示: " + t.getMessage());
        }
    }

    private void patchActivityThreadForShell(Object activityThread, String pkgName) {
        if (activityThread == null) return;
        try {
            Field fBound = activityThread.getClass().getDeclaredField("mBoundApplication");
            fBound.setAccessible(true);
            Object bound = fBound.get(activityThread);
            if (bound != null) {
                try {
                    Field fProcess = bound.getClass().getDeclaredField("processName");
                    fProcess.setAccessible(true);
                    fProcess.set(bound, pkgName);
                } catch (Throwable ignored) {}
                try {
                    Field fAppInfo = bound.getClass().getDeclaredField("appInfo");
                    fAppInfo.setAccessible(true);
                    Object appInfo = fAppInfo.get(bound);
                    if (appInfo != null) {
                        Field fPkg = appInfo.getClass().getField("packageName");
                        fPkg.set(appInfo, pkgName);
                    }
                } catch (Throwable ignored) {}
            }
        } catch (Throwable ignored) {}
        try {
            Field fInitApp = activityThread.getClass().getDeclaredField("mInitialApplication");
            fInitApp.setAccessible(true);
            Object initApp = fInitApp.get(activityThread);
            if (initApp instanceof Context) {
                patchContextPackageForShell((Context) initApp, pkgName);
            }
        } catch (Throwable ignored) {}
    }

    private ContentResolver createSafeContentResolver(Context base) {
        IContentProvider proxy = null;
        try {
            proxy = (IContentProvider) Proxy.newProxyInstance(
                    IContentProvider.class.getClassLoader(),
                    new Class<?>[]{IContentProvider.class},
                    new InvocationHandler() {
                        @Override
                        public Object invoke(Object p, Method method, Object[] args) {
                            String name = method.getName();
                            if ("asBinder".equals(name)) return new android.os.Binder();
                            Class<?> rt = method.getReturnType();
                            if (rt == Bundle.class) return new Bundle();
                            if (rt == boolean.class) return false;
                            if (rt == int.class) return 0;
                            if (rt == long.class) return 0L;
                            if (rt == String.class) return "";
                            return null;
                        }
                    }
            );
        } catch (Throwable ignored) {
        }
        final IContentProvider noopProvider = proxy;
        return new ContentResolver(base) {
            protected IContentProvider acquireProvider(Context c, String name) { return noopProvider; }
            protected IContentProvider acquireUnstableProvider(Context c, String name) { return noopProvider; }
            public boolean releaseProvider(IContentProvider icp) { return true; }
            public boolean releaseUnstableProvider(IContentProvider icp) { return true; }
            public void unstableProviderDied(IContentProvider icp) {}
        };
    }

    private void installSafeResolverOnInitialApp(Object activityThread, final ContentResolver safeResolver) {
        if (activityThread == null) return;
        try {
            Field fInitApp = activityThread.getClass().getDeclaredField("mInitialApplication");
            fInitApp.setAccessible(true);
            Object initApp = fInitApp.get(activityThread);
            if (initApp instanceof ContextWrapper) {
                ContextWrapper app = (ContextWrapper) initApp;
                final Context origBase = app.getBaseContext();
                if (origBase != null) {
                    Context wrapped = new ContextWrapper(origBase) {
                        @Override
                        public ContentResolver getContentResolver() {
                            return safeResolver;
                        }
                    };
                    Field fBase = ContextWrapper.class.getDeclaredField("mBase");
                    fBase.setAccessible(true);
                    fBase.set(app, wrapped);
                }
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay-UI] installSafeResolver 提示: " + t.getMessage());
        }
    }

    private void patchContextPackageForShell(Context ctx, String pkgName) {
        if (ctx == null) return;
        try {
            Object resolver = ctx.getContentResolver();
            if (resolver != null) {
                Class<?> rc = resolver.getClass();
                while (rc != null) {
                    try {
                        Field fPkg = rc.getDeclaredField("mPackageName");
                        fPkg.setAccessible(true);
                        fPkg.set(resolver, pkgName);
                    } catch (Throwable ignored) {}
                    rc = rc.getSuperclass();
                }
            }
        } catch (Throwable ignored) {}

        if (ctx instanceof ContextWrapper) {
            Context inner = ((ContextWrapper) ctx).getBaseContext();
            if (inner != null && inner != ctx) {
                patchContextPackageForShell(inner, pkgName);
            }
        }

        Class<?> c = ctx.getClass();
        while (c != null) {
            try {
                Field fBase = c.getDeclaredField("mBasePackageName");
                fBase.setAccessible(true);
                fBase.set(ctx, pkgName);
            } catch (Throwable ignored) {}
            try {
                Field fOp = c.getDeclaredField("mOpPackageName");
                fOp.setAccessible(true);
                fOp.set(ctx, pkgName);
            } catch (Throwable ignored) {}
            if (Build.VERSION.SDK_INT >= 31) {
                try {
                    Field fAttr = c.getDeclaredField("mAttributionSource");
                    fAttr.setAccessible(true);
                    Class<?> builderCls = Class.forName("android.content.AttributionSource$Builder");
                    Object builder = builderCls.getConstructor(int.class).newInstance(Process.myUid());
                    builderCls.getMethod("setPackageName", String.class).invoke(builder, pkgName);
                    fAttr.set(ctx, builderCls.getMethod("build").invoke(builder));
                } catch (Throwable ignored) {}
            }
            c = c.getSuperclass();
        }
    }

    private Context requireContext(int displayId) {
        ensureSystemContextOnMainThread();
        Context base = systemContext;
        if (base == null) {
            throw new IllegalStateException("系统 Context 未就绪（ActivityThread.systemMain 失败）");
        }
        if (displayId > 0) {
            try {
                DisplayManager dm = (DisplayManager) base.getSystemService(Context.DISPLAY_SERVICE);
                if (dm != null) {
                    Display disp = dm.getDisplay(displayId);
                    if (disp != null) {
                        return new ContextThemeWrapper(
                                base.createDisplayContext(disp),
                                android.R.style.Theme_DeviceDefault
                        );
                    }
                }
            } catch (Throwable t) {
                System.err.println("[AutoPlay-UI] 创建 displayId=" + displayId + " Context 失败，回退主屏: " + t.getMessage());
            }
        }
        return base;
    }

    // ==================== Toast 与事件队列 ====================

    public boolean showToast(final String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final String text = req.optString("text", "");
        int rawDur = req.optInt("duration", 2000);
        final int durationMs = Math.max(400, Math.min(30000, rawDur <= 0 ? 2000 : rawDur));
        final int displayId = req.optInt("displayId", 0);
        final int customX = req.optInt("x", -1);
        final int customY = req.optInt("y", -1);

        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                dismissActiveToastOnMain();

                Context ctx = requireContext(displayId);
                WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
                if (wm == null) return false;

                TextView tv = new TextView(ctx);
                tv.setText(text);
                tv.setTextColor(Color.parseColor("#F5F6FA"));
                tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
                tv.setGravity(Gravity.CENTER);
                int padH = dp(ctx, 18);
                int padV = dp(ctx, 10);
                tv.setPadding(padH, padV, padH, padV);

                GradientDrawable bg = new GradientDrawable();
                bg.setColor(Color.parseColor("#E6161820"));
                bg.setCornerRadius(dp(ctx, 20));
                bg.setStroke(dp(ctx, 1), Color.parseColor("#30FFFFFF"));
                tv.setBackground(bg);
                if (Build.VERSION.SDK_INT >= 21) {
                    tv.setElevation(dp(ctx, 8));
                }

                WindowManager.LayoutParams lp = createBaseLayoutParams(
                        ctx, WindowManager.LayoutParams.WRAP_CONTENT,
                        WindowManager.LayoutParams.WRAP_CONTENT, false, false);
                if (customX >= 0 && customY >= 0) {
                    lp.gravity = Gravity.TOP | Gravity.START;
                    lp.x = customX;
                    lp.y = customY;
                } else if (customX >= 0) {
                    lp.gravity = Gravity.BOTTOM | Gravity.START;
                    lp.x = customX;
                    lp.y = dp(ctx, 88);
                } else if (customY >= 0) {
                    lp.gravity = Gravity.TOP | Gravity.CENTER_HORIZONTAL;
                    lp.x = 0;
                    lp.y = customY;
                } else {
                    lp.gravity = Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL;
                    lp.y = dp(ctx, 88);
                }

                addViewWithFallbackType(wm, tv, lp);
                activeToastView = tv;
                activeToastWm = wm;
                activeToastExpireAtMs = System.currentTimeMillis() + durationMs;
                activeToastDismissTask = new Runnable() {
                    @Override
                    public void run() {
                        dismissActiveToastOnMain();
                    }
                };
                mainHandler.postDelayed(activeToastDismissTask, durationMs);
                return true;
            }
        });
    }

    public JSONArray pollEvents(int timeoutMs) {
        JSONArray arr = new JSONArray();
        try {
            JSONObject first = (timeoutMs <= 0)
                    ? eventQueue.poll()
                    : eventQueue.poll(Math.min(timeoutMs, 10000), TimeUnit.MILLISECONDS);
            if (first != null) {
                arr.put(first);
                List<JSONObject> rest = new ArrayList<>();
                eventQueue.drainTo(rest, 128);
                for (JSONObject ev : rest) arr.put(ev);
            }
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return arr;
    }

    // ==================== 协议分发器 ====================

    public String handleProtocolCommand(String cmd, String rest) throws Exception {
        switch (cmd) {
            case "NUI_TOAST":
                return showToast(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_TOAST_HIDE":
                runOnMainSync(new Callable<Void>() {
                    @Override
                    public Void call() {
                        dismissActiveToastOnMain();
                        return null;
                    }
                });
                return "OK";
            case "NUI_FLAT":
                return flatUiManager.handleSingleCommand(rest);
            case "NUI_FLAT_BATCH":
                return flatUiManager.handleBatchCommands(rest);
            case "NUI_POLL": {
                int timeoutMs = rest.isEmpty() ? 0 : Integer.parseInt(rest);
                return "OK " + pollEvents(timeoutMs).toString();
            }
            case "NUI_CLOSE_ALL":
                destroyAll();
                return "OK";
            case "NUI_VDP_SHOW":
                return "OK " + vdisplayPreviewManager.showPreview(rest).toString();
            case "NUI_VDP_HIDE": {
                JSONObject r = new JSONObject(rest);
                return vdisplayPreviewManager.hidePreview(r.getInt("displayId")) ? "OK" : "ERR ACTION_FAILED";
            }
            case "NUI_VDP_TITLE": {
                JSONObject r = new JSONObject(rest);
                return vdisplayPreviewManager.setTitle(r.getInt("displayId"), r.optString("title", "")) ? "OK" : "ERR ACTION_FAILED";
            }
            case "NUI_VDP_CLOSE": {
                JSONObject r = new JSONObject(rest);
                return vdisplayPreviewManager.closePreview(r.getInt("displayId")) ? "OK" : "ERR ACTION_FAILED";
            }
            case "NUI_HUD_CREATE":
                return "OK " + hudManager.createHud(rest).toString();
            case "NUI_HUD_POS":
                return hudManager.setPosition(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_BG":
                return hudManager.setBackgroundColor(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_TEXT_SIZE":
                return hudManager.setTextSize(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_TEXT":
                return hudManager.setText(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_SHOW":
                return hudManager.showHud(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_HIDE":
                return hudManager.hideHud(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_VISIBLE":
                return "OK " + (hudManager.isVisible(rest) ? "true" : "false");
            case "NUI_HUD_DESTROY":
                return hudManager.destroyHud(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_DESTROY_ALL":
                hudManager.destroyAll();
                return "OK";
            case "NUI_HUD_CANVAS":
                return hudManager.drawCanvas(rest) ? "OK" : "ERR ACTION_FAILED";
            case "NUI_HUD_CANVAS_CLEAR":
                return hudManager.clearCanvas(rest) ? "OK" : "ERR ACTION_FAILED";
            default:
                return null;
        }
    }

    public void destroyAll() {
        destroyAllInternal(true);
    }

    public long destroyAllKeepActiveToast() {
        destroyAllInternal(false);
        long rem = activeToastExpireAtMs - System.currentTimeMillis();
        return Math.max(0L, Math.min(rem, 30000L));
    }

    private void destroyAllInternal(final boolean dismissToast) {
        try { flatUiManager.destroyAll(); } catch (Throwable ignored) {}
        try { hudManager.destroyAll(); } catch (Throwable ignored) {}
        try { vdisplayPreviewManager.destroyAll(); } catch (Throwable ignored) {}
        try {
            runOnMainSync(new Callable<Void>() {
                @Override
                public Void call() {
                    if (dismissToast) dismissActiveToastOnMain();
                    eventQueue.clear();
                    return null;
                }
            });
        } catch (Throwable ignored) {}
    }

    // ==================== 供子管理器复用的包内工具 ====================

    Context requireContextOnMain(int displayId) {
        return requireContext(displayId);
    }

    WindowManager.LayoutParams createBaseLayoutParamsOnMain(
            Context ctx, int width, int height, boolean touchable, boolean focusable) {
        return createBaseLayoutParams(ctx, width, height, touchable, focusable);
    }

    int addViewWithFallbackTypeOnMain(WindowManager wm, View view, WindowManager.LayoutParams lp) {
        return addViewWithFallbackType(wm, view, lp);
    }

    void emitFlatEvent(String layoutName, String id, String type, Object value, String text, int index) {
        try {
            JSONObject ev = new JSONObject();
            ev.put("winId", layoutName);
            ev.put("id", id);
            ev.put("type", type);
            if (value != null) ev.put("value", value);
            if (text != null) ev.put("text", text);
            if (index >= 0) ev.put("index", index);
            ev.put("ts", System.currentTimeMillis());
            if (!eventQueue.offer(ev)) {
                eventQueue.poll();
                eventQueue.offer(ev);
            }
        } catch (Throwable ignored) {}
    }

    <T> T runOnMainSync(final Callable<T> task) throws Exception {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return task.call();
        }
        final CountDownLatch latch = new CountDownLatch(1);
        final AtomicReference<T> resultRef = new AtomicReference<>();
        final AtomicReference<Throwable> errRef = new AtomicReference<>();
        boolean posted = mainHandler.post(new Runnable() {
            @Override
            public void run() {
                try {
                    resultRef.set(task.call());
                } catch (Throwable t) {
                    errRef.set(t);
                } finally {
                    latch.countDown();
                }
            }
        });
        if (!posted) throw new IllegalStateException("主线程 Looper 未运行，无法投递 UI 任务");
        if (!latch.await(10, TimeUnit.SECONDS)) throw new RuntimeException("UI 主线程执行超时 (10s)");
        Throwable err = errRef.get();
        if (err != null) {
            if (err instanceof Exception) throw (Exception) err;
            throw new RuntimeException(err);
        }
        return resultRef.get();
    }

    private WindowManager.LayoutParams createBaseLayoutParams(
            Context ctx, int width, int height, boolean touchable, boolean focusable) {
        int type = (Build.VERSION.SDK_INT >= 26) ? TYPE_APPLICATION_OVERLAY : TYPE_PHONE;
        int flags = WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH;
        if (!focusable) flags |= WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        if (!touchable) flags |= WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE;
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                width, height, type, flags, PixelFormat.TRANSLUCENT);
        lp.softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE;
        lp.packageName = (!usingHostAppContext && Process.myUid() == 2000)
                ? "com.android.shell" : ctx.getPackageName();
        return lp;
    }

    private int addViewWithFallbackType(WindowManager wm, View view, WindowManager.LayoutParams lp) {
        int[] candidates = (Build.VERSION.SDK_INT >= 26)
                ? new int[]{TYPE_APPLICATION_OVERLAY, TYPE_SYSTEM_ALERT, TYPE_ACCESSIBILITY_OVERLAY, TYPE_SECURE_SYSTEM_OVERLAY}
                : new int[]{TYPE_PHONE, TYPE_SYSTEM_ALERT, TYPE_APPLICATION_OVERLAY};
        Throwable lastErr = null;
        for (int candidateType : candidates) {
            lp.type = candidateType;
            try {
                wm.addView(view, lp);
                return candidateType;
            } catch (Throwable t) {
                lastErr = t;
                try { wm.removeViewImmediate(view); } catch (Throwable ignored) {}
            }
        }
        String errMsg = (lastErr != null) ? (lastErr.getClass().getSimpleName() + ": " + lastErr.getMessage()) : "unknown";
        throw new RuntimeException("WindowManager.addView 失败 (所有窗口类型均不可用): " + errMsg);
    }

    private void dismissActiveToastOnMain() {
        if (activeToastDismissTask != null) {
            mainHandler.removeCallbacks(activeToastDismissTask);
            activeToastDismissTask = null;
        }
        if (activeToastView != null && activeToastWm != null) {
            try {
                activeToastWm.removeViewImmediate(activeToastView);
            } catch (Throwable t) {
                try { activeToastWm.removeView(activeToastView); } catch (Throwable ignored) {}
            }
        }
        activeToastView = null;
        activeToastWm = null;
        activeToastExpireAtMs = 0L;
    }

    private static int dp(Context ctx, float value) {
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        return Math.round(value * (dm != null ? dm.density : 2.0f));
    }
}
