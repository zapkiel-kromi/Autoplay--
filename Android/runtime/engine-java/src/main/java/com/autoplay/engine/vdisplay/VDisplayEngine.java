package com.autoplay.engine.vdisplay;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Display;
import android.view.MotionEvent;
import android.view.Surface;

import com.autoplay.engine.input.TouchEngine;
import com.autoplay.engine.ui.NativeUiEngine;
import com.autoplay.engine.ui.UiHostProxy;
import com.autoplay.engine.ui.VDisplayPreviewManager;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.InputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Android 10+ (API 29+) 虚拟屏幕管理引擎 (vdisplay)。
 *
 * 核心能力：
 *  1) 创建真实系统 VirtualDisplay（带 PUBLIC / OWN_CONTENT_ONLY / SUPPORTS_TOUCH / TRUSTED 等标志），
 *     支持 scrcpy --display-id=<id>、am start --display <id>、InputManager 触控注入与 UiAutomation 节点查找；
 *  2) LaunchApp(packageName)：支持包名或 "包名/类名" 直接在对应虚拟屏启动应用；
 *  3) 原生悬浮预览窗（Android 10~14 直连 / Android 15+ 经由 AutoPlayUIHost 自动承载）：
 *     支持自由拖动、右下角放大缩小、右上角最小化/最大化/关闭、横屏 90° 旋转预览；
 *  4) 触摸闭环：
 *     - 默认模式（未设置 SetTouchCallback）：用户在预览窗点击/滑动哪个位置，毫秒级直接注入到虚拟屏对应坐标；
 *     - 自定义回调模式（设置了 SetTouchCallback）：将 (x, y, action, displayId) 推入事件队列交由 Lua 回调处理。
 */
public final class VDisplayEngine {

    private static final int FLAG_PUBLIC = 1 << 0;                          // 1
    private static final int FLAG_OWN_CONTENT_ONLY = 1 << 3;                // 8
    private static final int FLAG_SUPPORTS_TOUCH = 1 << 6;                  // 64
    private static final int FLAG_ROTATES_WITH_CONTENT = 1 << 7;            // 128
    private static final int FLAG_DESTROY_CONTENT_ON_REMOVAL = 1 << 8;      // 256
    private static final int FLAG_SHOULD_SHOW_SYSTEM_DECORATIONS = 1 << 9;  // 512
    private static final int FLAG_TRUSTED = 1 << 10;                        // 1024
    private static final int FLAG_OWN_DISPLAY_GROUP = 1 << 11;              // 2048
    private static final int FLAG_ALWAYS_UNLOCKED = 1 << 12;                // 4096
    private static final int FLAG_TOUCH_FEEDBACK_DISABLED = 1 << 13;        // 8192

    private final TouchEngine touchEngine;
    private final NativeUiEngine nativeUiEngine;
    private final UiHostProxy uiHostProxy;
    private final boolean useHostProxy;
    private final AtomicInteger seq = new AtomicInteger(1);

    public interface DisplayLifecycleListener {
        void onVirtualDisplayCreated(int displayId, int width, int height, int dpi);
        void onVirtualDisplayDestroyed(int displayId);
    }

    private final Map<Integer, VirtualDisplayHolder> displays = new ConcurrentHashMap<>();
    private final LinkedBlockingQueue<JSONObject> touchEventQueue = new LinkedBlockingQueue<>(512);
    private volatile DisplayLifecycleListener lifecycleListener;

    private HandlerThread captureThread;
    private Handler captureHandler;

    public VDisplayEngine(TouchEngine touchEngine, NativeUiEngine nativeUiEngine, UiHostProxy uiHostProxy) {
        this.touchEngine = touchEngine;
        this.nativeUiEngine = nativeUiEngine;
        this.uiHostProxy = uiHostProxy;
        this.useHostProxy = (Build.VERSION.SDK_INT >= 35);
    }

    public void setLifecycleListener(DisplayLifecycleListener listener) {
        this.lifecycleListener = listener;
    }

    public List<Integer> getActiveDisplayIds() {
        return new ArrayList<>(displays.keySet());
    }

    public boolean hasDisplay(int displayId) {
        VirtualDisplayHolder h = displays.get(displayId);
        return h != null && !h.destroyed;
    }

    public int[] getDisplayDimensions(int displayId) {
        VirtualDisplayHolder h = displays.get(displayId);
        if (h == null || h.destroyed) {
            return null;
        }
        return new int[]{h.width, h.height, h.dpi};
    }

    /**
     * 绑定 H.264 MediaCodec 输入 Surface 到指定虚拟屏，避免重复创建镜像 VirtualDisplay 并兼容 Android 10~16。
     * 绑定后立即补绘一帧当前画面（若尚未首帧则绘制黑帧），确保编码器毫秒级产出 SPS/PPS 与首个 IDR 帧。
     */
    public boolean attachStreamSurface(int displayId, final Surface surface, final int targetW, final int targetH) {
        final VirtualDisplayHolder h = displays.get(displayId);
        if (h == null || h.destroyed || surface == null || !surface.isValid()) {
            return false;
        }
        synchronized (h.codecSurfaceLock) {
            h.codecInputSurface = surface;
            h.codecTargetW = targetW;
            h.codecTargetH = targetH;
        }
        getCaptureHandler().post(new Runnable() {
            @Override
            public void run() {
                blitBitmapToCodecSurface(h, h.reusableCropBitmap);
            }
        });
        return true;
    }

    public void detachStreamSurface(int displayId, Surface surface) {
        VirtualDisplayHolder h = displays.get(displayId);
        if (h == null) {
            return;
        }
        synchronized (h.codecSurfaceLock) {
            if (surface == null || h.codecInputSurface == surface) {
                h.codecInputSurface = null;
            }
        }
    }

    private synchronized Handler getCaptureHandler() {
        if (captureHandler == null) {
            captureThread = new HandlerThread("autoplay-vdisp-capture");
            captureThread.start();
            captureHandler = new Handler(captureThread.getLooper());
        }
        return captureHandler;
    }

    // ==================== 对外 RPC 接口 ====================

    public JSONObject create(int width, int height, int dpi) throws Exception {
        if (Build.VERSION.SDK_INT < 29) {
            throw new UnsupportedOperationException("vdisplay 虚拟屏幕需要 Android 10 (API 29) 及以上版本");
        }
        int w = Math.max(120, Math.min(4096, width));
        int h = Math.max(120, Math.min(4096, height));
        int d = Math.max(72, Math.min(960, dpi));

        Context ctx = nativeUiEngine.getHostContextForDisplay(0);
        ImageReader reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 3);
        String name = "AutoPlayVD_" + seq.getAndIncrement();

        VirtualDisplay vd = createSystemVirtualDisplay(ctx, name, w, h, d, reader.getSurface());
        if (vd == null || vd.getDisplay() == null) {
            reader.close();
            throw new IllegalStateException("创建 VirtualDisplay 失败（返回 null）");
        }

        int displayId = vd.getDisplay().getDisplayId();
        final VirtualDisplayHolder holder = new VirtualDisplayHolder(displayId, w, h, d, vd, reader);
        displays.put(displayId, holder);

        reader.setOnImageAvailableListener(new ImageReader.OnImageAvailableListener() {
            @Override
            public void onImageAvailable(ImageReader r) {
                onVirtualFrameAvailable(holder, r);
            }
        }, getCaptureHandler());

        System.err.println("[AutoPlay-VDisplay] 虚拟屏创建成功: displayId=" + displayId
                + " (" + w + "x" + h + "@" + d + "dpi)");

        DisplayLifecycleListener listener = this.lifecycleListener;
        if (listener != null) {
            try {
                listener.onVirtualDisplayCreated(displayId, w, h, d);
            } catch (Throwable t) {
                System.err.println("[AutoPlay-VDisplay] 生命周期回调异常: " + t.getMessage());
            }
        }

        JSONObject resp = new JSONObject();
        resp.put("displayId", displayId);
        resp.put("width", w);
        resp.put("height", h);
        resp.put("dpi", d);
        return resp;
    }

    public boolean launchApp(int displayId, String packageOrComponent) {
        if (packageOrComponent == null || packageOrComponent.trim().isEmpty()) {
            return false;
        }
        String target = packageOrComponent.trim();
        String component = target.contains("/") ? target : resolveLauncherComponent(target);
        if (component == null || component.isEmpty()) {
            return false;
        }

        // 在目标 displayId 上启动应用（带 --display 与 NEW_TASK）
        CmdRes r = execCmd("am", "start",
                "--user", "0",
                "--display", String.valueOf(displayId),
                "-n", component,
                "-f", "0x10200000");
        if (r.exitCode == 0 && !r.output.contains("Error:") && !r.output.contains("Exception")) {
            return true;
        }
        // 回退不带 --user 参数
        CmdRes r2 = execCmd("am", "start",
                "--display", String.valueOf(displayId),
                "-n", component);
        return r2.exitCode == 0 && !r2.output.contains("Error:") && !r2.output.contains("Exception");
    }

    public boolean setTitle(int displayId, String title) throws Exception {
        VirtualDisplayHolder h = displays.get(displayId);
        if (h == null) {
            return false;
        }
        h.title = (title != null && !title.isEmpty()) ? title : ("虚拟屏 #" + displayId);
        if (h.previewShown) {
            JSONObject req = new JSONObject();
            req.put("displayId", displayId);
            req.put("title", h.title);
            sendPreviewCmd("NUI_VDP_TITLE", req);
        }
        return true;
    }

    public boolean setTouchCallbackEnabled(int displayId, boolean enabled) {
        VirtualDisplayHolder h = displays.get(displayId);
        if (h == null) {
            return false;
        }
        h.hasCustomTouchCallback = enabled;
        return true;
    }

    public boolean showPreviewWindow(int displayId, boolean rotated) throws Exception {
        final VirtualDisplayHolder h = displays.get(displayId);
        if (h == null) {
            throw new IllegalArgumentException("虚拟屏不存在: displayId=" + displayId);
        }
        h.rotated = rotated;

        JSONObject req = new JSONObject();
        req.put("displayId", displayId);
        req.put("width", h.width);
        req.put("height", h.height);
        req.put("rotated", rotated);
        req.put("title", h.title);

        String resp = sendPreviewCmd("NUI_VDP_SHOW", req);
        if (resp == null || !resp.startsWith("OK ")) {
            throw new IllegalStateException("显示虚拟屏预览窗失败: " + resp);
        }
        JSONObject info = new JSONObject(resp.substring(3));
        int streamPort = info.optInt("streamPort", -1);
        if (streamPort <= 0) {
            throw new IllegalStateException("预览窗未返回有效画面流端口");
        }

        h.previewShown = true;
        h.previewStreaming = true;
        ensureStreamConnected(h, streamPort);
        return true;
    }

    public boolean hidePreviewWindow(int displayId) throws Exception {
        VirtualDisplayHolder h = displays.get(displayId);
        if (h == null) {
            return false;
        }
        h.previewShown = false;
        h.previewStreaming = false;
        JSONObject req = new JSONObject();
        req.put("displayId", displayId);
        sendPreviewCmd("NUI_VDP_HIDE", req);
        return true;
    }

    public boolean destroy(int displayId) {
        VirtualDisplayHolder h = displays.remove(displayId);
        if (h == null) {
            return false;
        }
        cleanupHolder(h);
        return true;
    }

    public void destroyAll() {
        List<VirtualDisplayHolder> all = new ArrayList<>(displays.values());
        displays.clear();
        for (VirtualDisplayHolder h : all) {
            cleanupHolder(h);
        }
        touchEventQueue.clear();
    }

    public JSONArray pollTouchEvents(int timeoutMs) {
        JSONArray arr = new JSONArray();
        try {
            JSONObject first = (timeoutMs <= 0)
                    ? touchEventQueue.poll()
                    : touchEventQueue.poll(Math.min(timeoutMs, 5000), TimeUnit.MILLISECONDS);
            if (first != null) {
                arr.put(first);
                List<JSONObject> rest = new ArrayList<>();
                touchEventQueue.drainTo(rest, 128);
                for (JSONObject o : rest) {
                    arr.put(o);
                }
            }
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return arr;
    }

    // ==================== 内部：系统 VirtualDisplay 创建 ====================

    private VirtualDisplay createSystemVirtualDisplay(
            Context ctx, String name, int width, int height, int dpi, Surface surface) throws Exception {
        DisplayManager dm = (DisplayManager) ctx.getSystemService(Context.DISPLAY_SERVICE);

        // 组合高能力标志集，逐步降级以兼容 Android 10 ~ Android 15 各大厂商 ROM
        int flagsFull = FLAG_PUBLIC
                | FLAG_OWN_CONTENT_ONLY
                | FLAG_SUPPORTS_TOUCH
                | FLAG_ROTATES_WITH_CONTENT
                | FLAG_DESTROY_CONTENT_ON_REMOVAL
                | FLAG_TRUSTED
                | FLAG_OWN_DISPLAY_GROUP
                | FLAG_ALWAYS_UNLOCKED
                | FLAG_TOUCH_FEEDBACK_DISABLED;
        int flagsTrusted = FLAG_PUBLIC
                | FLAG_OWN_CONTENT_ONLY
                | FLAG_SUPPORTS_TOUCH
                | FLAG_DESTROY_CONTENT_ON_REMOVAL
                | FLAG_TRUSTED;
        int flagsBasic = FLAG_PUBLIC
                | FLAG_OWN_CONTENT_ONLY
                | FLAG_SUPPORTS_TOUCH;
        int flagsMinimal = FLAG_PUBLIC | FLAG_OWN_CONTENT_ONLY;

        int[] flagSets = new int[]{flagsFull, flagsTrusted, flagsBasic, flagsMinimal};
        Throwable lastErr = null;

        // 1. 优先 DisplayManager.createVirtualDisplay(...)
        if (dm != null) {
            for (int flags : flagSets) {
                try {
                    VirtualDisplay vd = dm.createVirtualDisplay(name, width, height, dpi, surface, flags);
                    if (vd != null) {
                        return vd;
                    }
                } catch (Throwable t) {
                    lastErr = t;
                }
            }
        }

        // 2. 回退 Android 11+ VirtualDisplayConfig.Builder（支持隐藏配置字段）
        if (Build.VERSION.SDK_INT >= 30 && dm != null) {
            for (int flags : flagSets) {
                try {
                    Class<?> cfgBuilderCls = Class.forName("android.hardware.display.VirtualDisplayConfig$Builder");
                    Constructor<?> ctor = cfgBuilderCls.getConstructor(String.class, int.class, int.class, int.class);
                    Object builder = ctor.newInstance(name, width, height, dpi);
                    cfgBuilderCls.getMethod("setFlags", int.class).invoke(builder, flags);
                    cfgBuilderCls.getMethod("setSurface", Surface.class).invoke(builder, surface);
                    Object cfg = cfgBuilderCls.getMethod("build").invoke(builder);

                    Class<?> cfgCls = Class.forName("android.hardware.display.VirtualDisplayConfig");
                    Method createM = DisplayManager.class.getMethod("createVirtualDisplay", cfgCls);
                    VirtualDisplay vd = (VirtualDisplay) createM.invoke(dm, cfg);
                    if (vd != null) {
                        return vd;
                    }
                } catch (Throwable t) {
                    lastErr = t;
                }
            }
        }

        throw new RuntimeException("创建系统 VirtualDisplay 失败: "
                + (lastErr != null ? lastErr.getClass().getSimpleName() + ": " + lastErr.getMessage() : "unknown"));
    }

    // ==================== 内部：画面帧采集推流 + 触摸反传 ====================

    private void blitBitmapToCodecSurface(VirtualDisplayHolder h, Bitmap bmp) {
        synchronized (h.codecSurfaceLock) {
            Surface s = h.codecInputSurface;
            if (h.destroyed || s == null || !s.isValid()) {
                return;
            }
            Canvas canvas = null;
            try {
                canvas = s.lockCanvas(null);
                if (canvas != null) {
                    if (bmp != null && !bmp.isRecycled()) {
                        h.srcRect.set(0, 0, bmp.getWidth(), bmp.getHeight());
                        h.dstRect.set(0, 0, canvas.getWidth(), canvas.getHeight());
                        canvas.drawBitmap(bmp, h.srcRect, h.dstRect, null);
                    } else {
                        canvas.drawColor(Color.BLACK);
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                if (canvas != null) {
                    try {
                        s.unlockCanvasAndPost(canvas);
                    } catch (Throwable ignored) {
                    }
                }
            }
        }
    }

    private void onVirtualFrameAvailable(VirtualDisplayHolder h, ImageReader reader) {
        Image image = null;
        try {
            image = reader.acquireLatestImage();
            if (image == null || h.destroyed) {
                return;
            }
            boolean needCodec = (h.codecInputSurface != null);
            boolean needPreview = (h.previewShown && h.previewStreaming && h.streamOut != null);
            long nowMs = System.currentTimeMillis();
            boolean needLiveSnap = (nowMs - h.lastLiveSnapMs >= 700L);
            if (!needCodec && !needPreview && !needLiveSnap) {
                return;
            }

            Image.Plane[] planes = image.getPlanes();
            if (planes == null || planes.length == 0) {
                return;
            }
            ByteBuffer buf = planes[0].getBuffer();
            int pixelStride = planes[0].getPixelStride();
            int rowStride = planes[0].getRowStride();
            int rowPadding = rowStride - pixelStride * h.width;
            int bmpW = h.width + rowPadding / Math.max(1, pixelStride);

            // 复用固定 Bitmap，消除每帧 Bitmap 分配导致的 GC 与内存抖动
            if (h.reusableFullBitmap == null || h.reusableFullBitmap.isRecycled()
                    || h.reusableFullBitmap.getWidth() != bmpW
                    || h.reusableFullBitmap.getHeight() != h.height) {
                if (h.reusableFullBitmap != null && !h.reusableFullBitmap.isRecycled()) {
                    h.reusableFullBitmap.recycle();
                }
                h.reusableFullBitmap = Bitmap.createBitmap(bmpW, h.height, Bitmap.Config.ARGB_8888);
            }
            h.reusableFullBitmap.copyPixelsFromBuffer(buf);

            Bitmap frameBmp;
            if (bmpW == h.width) {
                frameBmp = h.reusableFullBitmap;
            } else {
                if (h.reusableCropBitmap == null || h.reusableCropBitmap.isRecycled()
                        || h.reusableCropBitmap.getWidth() != h.width
                        || h.reusableCropBitmap.getHeight() != h.height) {
                    if (h.reusableCropBitmap != null && !h.reusableCropBitmap.isRecycled()) {
                        h.reusableCropBitmap.recycle();
                    }
                    h.reusableCropBitmap = Bitmap.createBitmap(h.width, h.height, Bitmap.Config.ARGB_8888);
                    h.reusableCropCanvas = new Canvas(h.reusableCropBitmap);
                }
                h.srcRect.set(0, 0, h.width, h.height);
                h.dstRect.set(0, 0, h.width, h.height);
                h.reusableCropCanvas.drawBitmap(h.reusableFullBitmap, h.srcRect, h.dstRect, null);
                frameBmp = h.reusableCropBitmap;
            }
            if (bmpW == h.width) {
                h.reusableCropBitmap = frameBmp;
            }

            // 1. 实时推送到 H.264 MediaCodec 输入 Surface（无额外限帧，保持流畅实时流）
            // 定期原子刷新当前虚拟屏最新画面快照，供 IDE「节点调试 / 图色调试」跨进程直接读取真实虚拟屏画面
            if (needLiveSnap && frameBmp != null && !frameBmp.isRecycled()) {
                h.lastLiveSnapMs = nowMs;
                try {
                    String livePath = "/data/local/tmp/autoplay_vd_live_" + h.displayId + ".png";
                    String tmpPath = livePath + ".tmp";
                    try (java.io.FileOutputStream fos = new java.io.FileOutputStream(tmpPath)) {
                        frameBmp.compress(Bitmap.CompressFormat.PNG, 90, fos);
                    }
                    java.io.File tf = new java.io.File(tmpPath);
                    tf.setReadable(true, false);
                    tf.renameTo(new java.io.File(livePath));
                } catch (Throwable ignored) {
                }
            }

            if (needCodec) {
                blitBitmapToCodecSurface(h, frameBmp);
            }

            // 2. 可选：推送到原生悬浮预览窗（限帧 ~25 FPS）
            if (needPreview) {
                long now = System.currentTimeMillis();
                if (now - h.lastSentFrameMs >= 38L) {
                    h.lastSentFrameMs = now;
                    Bitmap previewBmp = frameBmp;
                    int maxSide = Math.max(frameBmp.getWidth(), frameBmp.getHeight());
                    if (maxSide > 640) {
                        float ratio = 640f / (float) maxSide;
                        int sw = Math.max(64, Math.round(frameBmp.getWidth() * ratio));
                        int sh = Math.max(64, Math.round(frameBmp.getHeight() * ratio));
                        if (h.reusablePreviewBitmap == null || h.reusablePreviewBitmap.isRecycled()
                                || h.reusablePreviewBitmap.getWidth() != sw
                                || h.reusablePreviewBitmap.getHeight() != sh) {
                            if (h.reusablePreviewBitmap != null && !h.reusablePreviewBitmap.isRecycled()) {
                                h.reusablePreviewBitmap.recycle();
                            }
                            h.reusablePreviewBitmap = Bitmap.createBitmap(sw, sh, Bitmap.Config.ARGB_8888);
                            h.reusablePreviewCanvas = new Canvas(h.reusablePreviewBitmap);
                        }
                        h.srcRect.set(0, 0, frameBmp.getWidth(), frameBmp.getHeight());
                        h.dstRect.set(0, 0, sw, sh);
                        h.reusablePreviewCanvas.drawBitmap(frameBmp, h.srcRect, h.dstRect, null);
                        previewBmp = h.reusablePreviewBitmap;
                    }

                    h.reusableJpegOut.reset();
                    previewBmp.compress(Bitmap.CompressFormat.JPEG, 72, h.reusableJpegOut);
                    byte[] jpeg = h.reusableJpegOut.toByteArray();

                    synchronized (h.streamLock) {
                        if (h.streamOut != null && !h.destroyed) {
                            h.streamOut.writeInt(jpeg.length);
                            h.streamOut.write(jpeg);
                            h.streamOut.flush();
                        }
                    }
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (image != null) {
                try { image.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private void ensureStreamConnected(final VirtualDisplayHolder h, final int streamPort) throws Exception {
        synchronized (h.streamLock) {
            if (h.streamSocket != null && !h.streamSocket.isClosed() && h.streamPort == streamPort) {
                return;
            }
            closeStreamOnly(h);
            Socket sock = new Socket();
            sock.setTcpNoDelay(true);
            sock.connect(new InetSocketAddress("127.0.0.1", streamPort), 4000);
            h.streamSocket = sock;
            h.streamPort = streamPort;
            h.streamOut = new DataOutputStream(sock.getOutputStream());

            // 启动反向触摸与窗口状态监听线程
            final DataInputStream dis = new DataInputStream(sock.getInputStream());
            Thread rx = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        while (!h.destroyed && !sock.isClosed()) {
                            int msgType = dis.readInt();
                            int x = dis.readInt();
                            int y = dis.readInt();
                            int action = dis.readInt();
                            handlePreviewControlMessage(h, msgType, x, y, action);
                        }
                    } catch (Throwable ignored) {
                    }
                }
            }, "autoplay-vdisp-rx-" + h.displayId);
            rx.setDaemon(true);
            rx.start();
        }
    }

    private void handlePreviewControlMessage(VirtualDisplayHolder h, int msgType, int x, int y, int action) {
        switch (msgType) {
            case VDisplayPreviewManager.MSG_STATE_MINIMIZED:
                h.previewStreaming = false;
                return;
            case VDisplayPreviewManager.MSG_STATE_RESTORED:
                h.previewStreaming = true;
                return;
            case VDisplayPreviewManager.MSG_STATE_CLOSED:
                h.previewShown = false;
                h.previewStreaming = false;
                return;
            case VDisplayPreviewManager.MSG_TOUCH:
                break;
            default:
                return;
        }

        if (h.hasCustomTouchCallback) {
            // 用户自定义了 SetTouchCallback：将事件交给 Lua 回调
            try {
                JSONObject ev = new JSONObject();
                ev.put("displayId", h.displayId);
                ev.put("x", x);
                ev.put("y", y);
                ev.put("action", action);
                if (!touchEventQueue.offer(ev)) {
                    touchEventQueue.poll();
                    touchEventQueue.offer(ev);
                }
            } catch (Throwable ignored) {
            }
        } else {
            // 默认行为：直接把预览窗点击/滑动透传注入到对应虚拟屏！
            try {
                if (action == MotionEvent.ACTION_DOWN) {
                    touchEngine.touchDown(x, y, 0, h.displayId);
                } else if (action == MotionEvent.ACTION_MOVE) {
                    touchEngine.touchMove(x, y, 0, h.displayId);
                } else {
                    touchEngine.touchUp(x, y, 0, h.displayId);
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private String sendPreviewCmd(String cmd, JSONObject payload) throws Exception {
        String line = cmd + " " + payload.toString();
        if (useHostProxy) {
            return uiHostProxy.forwardCommand(line);
        }
        return nativeUiEngine.handleProtocolCommand(cmd, payload.toString());
    }

    private void closeStreamOnly(VirtualDisplayHolder h) {
        synchronized (h.streamLock) {
            if (h.streamSocket != null) {
                try { h.streamSocket.close(); } catch (Throwable ignored) {}
            }
            h.streamSocket = null;
            h.streamOut = null;
            h.streamPort = 0;
        }
    }

    private void cleanupHolder(VirtualDisplayHolder h) {
        boolean wasPreviewShown = h.previewShown;
        h.destroyed = true;
        h.previewShown = false;
        h.previewStreaming = false;
        synchronized (h.codecSurfaceLock) {
            h.codecInputSurface = null;
        }
        DisplayLifecycleListener listener = this.lifecycleListener;
        if (listener != null) {
            try {
                listener.onVirtualDisplayDestroyed(h.displayId);
            } catch (Throwable ignored) {
            }
        }
        if (wasPreviewShown) {
            try {
                JSONObject req = new JSONObject();
                req.put("displayId", h.displayId);
                sendPreviewCmd("NUI_VDP_CLOSE", req);
            } catch (Throwable ignored) {
            }
        }
        try {
            new java.io.File("/data/local/tmp/autoplay_vd_live_" + h.displayId + ".png").delete();
        } catch (Throwable ignored) {
        }
        closeStreamOnly(h);
        try {
            touchEngine.releaseAll(h.displayId);
        } catch (Throwable ignored) {
        }
        try {
            h.virtualDisplay.release();
        } catch (Throwable ignored) {
        }
        try {
            h.imageReader.close();
        } catch (Throwable ignored) {
        }
        // 主动释放复用 Bitmap，杜绝 native 堆内存泄漏
        try {
            if (h.reusableCropBitmap != null && h.reusableCropBitmap != h.reusableFullBitmap
                    && !h.reusableCropBitmap.isRecycled()) {
                h.reusableCropBitmap.recycle();
            }
            if (h.reusableFullBitmap != null && !h.reusableFullBitmap.isRecycled()) {
                h.reusableFullBitmap.recycle();
            }
            if (h.reusablePreviewBitmap != null && !h.reusablePreviewBitmap.isRecycled()) {
                h.reusablePreviewBitmap.recycle();
            }
        } catch (Throwable ignored) {
        }
        h.reusableFullBitmap = null;
        h.reusableCropBitmap = null;
        h.reusablePreviewBitmap = null;
        h.reusableCropCanvas = null;
        h.reusablePreviewCanvas = null;
    }

    // ==================== 解析应用 Launcher Component ====================

    private static String resolveLauncherComponent(String pkg) {
        CmdRes r = execCmd("cmd", "package", "resolve-activity", "--brief", pkg);
        if (r.exitCode == 0 && r.output != null) {
            String[] lines = r.output.split("\\r?\\n");
            for (int i = lines.length - 1; i >= 0; i--) {
                String line = lines[i].trim();
                if (line.contains("/") && !line.startsWith("priority=") && !line.contains(" ")) {
                    return line;
                }
            }
        }
        return null;
    }

    private static CmdRes execCmd(String... cmd) {
        Process p = null;
        try {
            ProcessBuilder pb = new ProcessBuilder(cmd);
            pb.redirectErrorStream(true);
            p = pb.start();
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            InputStream is = p.getInputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = is.read(buf)) != -1) {
                baos.write(buf, 0, n);
            }
            p.waitFor(10, TimeUnit.SECONDS);
            return new CmdRes(p.exitValue(), new String(baos.toByteArray(), StandardCharsets.UTF_8));
        } catch (Throwable t) {
            return new CmdRes(-1, t.getMessage() != null ? t.getMessage() : "exec error");
        } finally {
            if (p != null) {
                try { p.destroy(); } catch (Throwable ignored) {}
            }
        }
    }

    private static final class CmdRes {
        final int exitCode;
        final String output;

        CmdRes(int exitCode, String output) {
            this.exitCode = exitCode;
            this.output = output == null ? "" : output;
        }
    }

    private static final class VirtualDisplayHolder {
        final int displayId;
        final int width;
        final int height;
        final int dpi;
        final VirtualDisplay virtualDisplay;
        final ImageReader imageReader;

        volatile String title;
        volatile boolean rotated;
        volatile boolean previewShown;
        volatile boolean previewStreaming;
        volatile boolean hasCustomTouchCallback;
        volatile boolean destroyed;
        volatile long lastSentFrameMs;
        volatile long lastLiveSnapMs;

        final Object streamLock = new Object();
        int streamPort;
        Socket streamSocket;
        DataOutputStream streamOut;

        final Object codecSurfaceLock = new Object();
        volatile Surface codecInputSurface;
        int codecTargetW;
        int codecTargetH;

        Bitmap reusableFullBitmap;
        Bitmap reusableCropBitmap;
        Canvas reusableCropCanvas;
        Bitmap reusablePreviewBitmap;
        Canvas reusablePreviewCanvas;
        final ByteArrayOutputStream reusableJpegOut = new ByteArrayOutputStream(32 * 1024);
        final Rect srcRect = new Rect();
        final Rect dstRect = new Rect();

        VirtualDisplayHolder(int displayId, int width, int height, int dpi,
                             VirtualDisplay virtualDisplay, ImageReader imageReader) {
            this.displayId = displayId;
            this.width = width;
            this.height = height;
            this.dpi = dpi;
            this.virtualDisplay = virtualDisplay;
            this.imageReader = imageReader;
            this.title = "虚拟屏 #" + displayId;
        }
    }
}
