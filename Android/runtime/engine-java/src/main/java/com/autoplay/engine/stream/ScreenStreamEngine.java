package com.autoplay.engine.stream;

import android.content.Context;
import android.graphics.Point;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.Surface;

import com.autoplay.engine.ui.NativeUiEngine;
import com.autoplay.engine.vdisplay.VDisplayEngine;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.DataOutputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * 多屏实时 H.264 视频流采集与投屏引擎。
 *
 * 核心设计：
 *  1) 同时支持主屏 (displayId=0) 与所有虚拟屏 (displayId>0) 的实时硬件/低延迟 H.264 Annex-B 编码；
 *  2) 主屏兼容 Android 7~16（Android 14+ 优先 DisplayManager AUTO_MIRROR，旧版自动回退 SurfaceControl）；
 *  3) 虚拟屏直接复用 VDisplayEngine 渲染回调写入 MediaCodec InputSurface，零额外反射风险且与预览窗共存；
 *  4) 内置本机 127.0.0.1 二进制 Hub（供 C++ libautoplay_images.so 实时解码并零拷贝提供帧指针）；
 *  5) 内置远程 TCP 投屏服务端 (StartCastServer) 与主动推流客户端 (PushStream)，支持 ffplay / VLC / 自定义客户端秒开播放；
 *  6) 严格零泄漏策略：有界丢帧队列防止慢客户端堆积内存、finally 必然 releaseOutputBuffer、退出与销毁虚拟屏时彻底释放所有 Codec / Surface / Socket。
 */
public final class ScreenStreamEngine implements VDisplayEngine.DisplayLifecycleListener {

    private static final int HUB_MAGIC = 0x41504832; // "APH2"
    private static final int PKT_FLAG_CONFIG = 1;
    private static final int PKT_FLAG_KEYFRAME = 2;
    private static final int PKT_FLAG_STOPPED = 4;

    private static final int VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR = 1 << 4; // 16
    private static final int DEFAULT_FPS = 30;
    private static final int DEFAULT_BITRATE = 4_000_000;

    private final NativeUiEngine nativeUiEngine;
    private final VDisplayEngine vDisplayEngine;

    private final Map<Integer, DisplayStream> streams = new ConcurrentHashMap<>();
    private final CopyOnWriteArrayList<HubClient> hubClients = new CopyOnWriteArrayList<>();
    private final Map<Integer, CastServer> castServers = new ConcurrentHashMap<>();
    private final Map<Integer, PushClient> pushClients = new ConcurrentHashMap<>();

    private final Object hubLock = new Object();
    private ServerSocket hubServerSocket;
    private Thread hubAcceptThread;
    private volatile int hubPort = 0;
    private volatile boolean destroyed = false;

    // 一旦开启多屏流或主屏流，后续新建的虚拟屏也会自动同步开启 H.264 流
    private volatile boolean autoStreamVirtualDisplays = false;
    private volatile int defaultFps = DEFAULT_FPS;
    private volatile int defaultBitrate = DEFAULT_BITRATE;

    public ScreenStreamEngine(NativeUiEngine nativeUiEngine, VDisplayEngine vDisplayEngine) {
        this.nativeUiEngine = nativeUiEngine;
        this.vDisplayEngine = vDisplayEngine;
        if (this.vDisplayEngine != null) {
            this.vDisplayEngine.setLifecycleListener(this);
        }
    }

    // ==================== VDisplayEngine 生命周期联动 ====================

    @Override
    public void onVirtualDisplayCreated(int displayId, int width, int height, int dpi) {
        if (destroyed || !autoStreamVirtualDisplays) {
            return;
        }
        try {
            startSingleStream(displayId, defaultFps, defaultBitrate);
        } catch (Throwable t) {
            System.err.println("[AutoPlay-Stream] 自动开启虚拟屏 #" + displayId + " H.264 流失败: " + t.getMessage());
        }
    }

    @Override
    public void onVirtualDisplayDestroyed(int displayId) {
        stopStream(displayId);
        stopPushStream(displayId);
    }

    // ==================== 内部 Hub 服务（面向 C++ libautoplay_images.so） ====================

    public int ensureHubStarted() throws IOException {
        synchronized (hubLock) {
            if (destroyed) {
                throw new IllegalStateException("ScreenStreamEngine 已销毁");
            }
            if (hubServerSocket != null && !hubServerSocket.isClosed() && hubPort > 0) {
                return hubPort;
            }
            ServerSocket ss = new ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"));
            ss.setReuseAddress(true);
            hubServerSocket = ss;
            hubPort = ss.getLocalPort();

            Thread t = new Thread(new Runnable() {
                @Override
                public void run() {
                    acceptHubClients(ss);
                }
            }, "autoplay-h264-hub-accept");
            t.setDaemon(true);
            t.start();
            hubAcceptThread = t;
            System.err.println("[AutoPlay-Stream] 本地 H.264 Hub 已监听 127.0.0.1:" + hubPort);
            return hubPort;
        }
    }

    private void acceptHubClients(final ServerSocket ss) {
        while (!destroyed && !ss.isClosed()) {
            try {
                Socket sock = ss.accept();
                sock.setTcpNoDelay(true);
                sock.setSendBufferSize(512 * 1024);
                HubClient client = new HubClient(sock);
                hubClients.add(client);
                client.start();

                // 新客户端接入：立刻补发所有活跃屏幕的 SPS/PPS 并请求关键帧，秒级出图
                for (DisplayStream ds : streams.values()) {
                    if (ds.running.get()) {
                        byte[] cfg = ds.spsPps;
                        if (cfg != null && cfg.length > 0) {
                            client.offer(new HubPacket(ds.displayId, ds.width, ds.height, PKT_FLAG_CONFIG, cfg));
                        }
                        ds.requestKeyFrame();
                    }
                }
            } catch (Throwable ignored) {
                if (destroyed || ss.isClosed()) {
                    break;
                }
            }
        }
    }

    // ==================== 对外 RPC 控制接口 ====================

    /**
     * 启动实时 H.264 采集流。
     * displayId < 0：同时启动主屏 (0) 以及当前所有活跃虚拟屏，并对后续新建的虚拟屏自动开启流。
     * displayId >= 0：启动指定屏幕（若为 0 同时也会对已有及后续虚拟屏保持多屏同步能力）。
     */
    public JSONObject startStream(int displayId, int fps, int bitrate) throws Exception {
        ensureHubStarted();
        int useFps = (fps > 0 && fps <= 120) ? fps : DEFAULT_FPS;
        int useBitrate = (bitrate >= 200_000 && bitrate <= 40_000_000) ? bitrate : DEFAULT_BITRATE;
        this.defaultFps = useFps;
        this.defaultBitrate = useBitrate;

        if (displayId < 0) {
            this.autoStreamVirtualDisplays = true;
            startSingleStream(0, useFps, useBitrate);
            if (vDisplayEngine != null) {
                for (Integer did : vDisplayEngine.getActiveDisplayIds()) {
                    try {
                        startSingleStream(did, useFps, useBitrate);
                    } catch (Throwable t) {
                        System.err.println("[AutoPlay-Stream] 启动虚拟屏 #" + did + " 失败: " + t.getMessage());
                    }
                }
            }
        } else {
            this.autoStreamVirtualDisplays = true;
            startSingleStream(displayId, useFps, useBitrate);
            // 当启动主屏流时，顺带确保已存在的虚拟屏也同步输出 H.264 流
            if (displayId == 0 && vDisplayEngine != null) {
                for (Integer did : vDisplayEngine.getActiveDisplayIds()) {
                    if (!streams.containsKey(did)) {
                        try {
                            startSingleStream(did, useFps, useBitrate);
                        } catch (Throwable ignored) {
                        }
                    }
                }
            }
        }
        return getStreamInfo(displayId);
    }

    public boolean stopStream(int displayId) {
        if (displayId < 0) {
            autoStreamVirtualDisplays = false;
            List<Integer> ids = new ArrayList<>(streams.keySet());
            for (Integer id : ids) {
                stopSingleStream(id);
            }
            return true;
        }
        return stopSingleStream(displayId);
    }

    public JSONObject startCastServer(int port, final int displayId) throws Exception {
        if (port <= 0 || port > 65535) {
            throw new IllegalArgumentException("无效投屏端口: " + port);
        }
        int targetDid = Math.max(0, displayId);
        ensureHubStarted();
        startSingleStream(targetDid, defaultFps, defaultBitrate);

        // 若该端口已有旧投屏服务，先安全关闭
        stopCastServer(port);

        ServerSocket ss = new ServerSocket();
        ss.setReuseAddress(true);
        // 使用双栈通配端口绑定，同时接受 IPv4 (0.0.0.0 / 127.0.0.1) 与 IPv6 (:: / ::1) 投屏客户端
        ss.bind(new InetSocketAddress(port), 16);

        final CastServer cs = new CastServer(port, targetDid, ss);
        castServers.put(port, cs);
        cs.start();

        JSONObject resp = new JSONObject();
        resp.put("port", port);
        resp.put("displayId", targetDid);
        resp.put("running", true);
        return resp;
    }

    public boolean stopCastServer(int port) {
        if (port <= 0) {
            List<Integer> ports = new ArrayList<>(castServers.keySet());
            for (Integer p : ports) {
                CastServer cs = castServers.remove(p);
                if (cs != null) {
                    cs.close();
                }
            }
            return true;
        }
        CastServer cs = castServers.remove(port);
        if (cs != null) {
            cs.close();
            return true;
        }
        return false;
    }

    public JSONObject pushStream(String host, int port, int displayId) throws Exception {
        if (host == null || host.trim().isEmpty()) {
            throw new IllegalArgumentException("推流目标主机不能为空");
        }
        if (port <= 0 || port > 65535) {
            throw new IllegalArgumentException("无效推流端口: " + port);
        }
        int targetDid = Math.max(0, displayId);
        ensureHubStarted();
        startSingleStream(targetDid, defaultFps, defaultBitrate);

        stopPushStream(targetDid);

        Socket sock = new Socket();
        sock.setTcpNoDelay(true);
        sock.connect(new InetSocketAddress(host.trim(), port), 5000);

        PushClient pc = new PushClient(targetDid, host.trim(), port, sock);
        pushClients.put(targetDid, pc);
        pc.start();

        DisplayStream ds = streams.get(targetDid);
        if (ds != null && ds.running.get()) {
            byte[] cfg = ds.spsPps;
            if (cfg != null && cfg.length > 0) {
                pc.offer(cfg, true);
            }
            ds.requestKeyFrame();
        }

        JSONObject resp = new JSONObject();
        resp.put("host", host.trim());
        resp.put("port", port);
        resp.put("displayId", targetDid);
        resp.put("connected", true);
        return resp;
    }

    public boolean stopPushStream(int displayId) {
        if (displayId < 0) {
            List<Integer> ids = new ArrayList<>(pushClients.keySet());
            for (Integer id : ids) {
                PushClient pc = pushClients.remove(id);
                if (pc != null) {
                    pc.close();
                }
            }
            return true;
        }
        PushClient pc = pushClients.remove(displayId);
        if (pc != null) {
            pc.close();
            return true;
        }
        return false;
    }

    public JSONObject getStreamInfo(int displayId) throws Exception {
        JSONObject root = new JSONObject();
        root.put("hubPort", hubPort);
        root.put("autoStreamVirtualDisplays", autoStreamVirtualDisplays);

        JSONArray arr = new JSONArray();
        for (DisplayStream ds : streams.values()) {
            if (displayId >= 0 && ds.displayId != displayId) {
                continue;
            }
            JSONObject item = new JSONObject();
            item.put("displayId", ds.displayId);
            item.put("width", ds.width);
            item.put("height", ds.height);
            item.put("fps", ds.fps);
            item.put("bitrate", ds.bitrate);
            item.put("running", ds.running.get());
            item.put("framesEncoded", ds.framesEncoded.get());
            item.put("bytesEncoded", ds.bytesEncoded.get());
            item.put("hasSpsPps", ds.spsPps != null && ds.spsPps.length > 0);
            item.put("sourceMode", ds.sourceMode);

            int castCnt = 0;
            for (CastServer cs : castServers.values()) {
                if (cs.displayId == ds.displayId) {
                    castCnt += cs.clients.size();
                }
            }
            item.put("castClients", castCnt);
            item.put("pushing", pushClients.containsKey(ds.displayId));
            arr.put(item);
        }
        root.put("streams", arr);
        return root;
    }

    public void destroyAll() {
        destroyed = true;
        autoStreamVirtualDisplays = false;
        stopCastServer(0);
        stopPushStream(-1);
        stopStream(-1);

        for (HubClient hc : hubClients) {
            hc.close();
        }
        hubClients.clear();

        synchronized (hubLock) {
            if (hubServerSocket != null) {
                try { hubServerSocket.close(); } catch (Throwable ignored) {}
                hubServerSocket = null;
            }
            hubPort = 0;
        }
    }

    // ==================== 内部：单屏 H.264 编码器生命周期 ====================

    private synchronized DisplayStream startSingleStream(int displayId, int fps, int bitrate) throws Exception {
        DisplayStream existing = streams.get(displayId);
        if (existing != null && existing.running.get()) {
            existing.requestKeyFrame();
            return existing;
        }
        if (existing != null) {
            streams.remove(displayId);
            existing.stopAndRelease();
        }

        int[] dims = resolveDisplayDimensions(displayId);
        // H.264 要求宽高必须为偶数
        int w = Math.max(64, dims[0] & ~1);
        int h = Math.max(64, dims[1] & ~1);
        int dpi = Math.max(72, dims[2]);

        MediaCodec codec = createAndConfigureAvcEncoder(w, h, fps, bitrate);
        Surface inputSurface = null;
        VirtualDisplay mirrorVd = null;
        IBinder surfaceControlDisplay = null;
        boolean attachedToVDisplay = false;
        String sourceMode;

        try {
            inputSurface = codec.createInputSurface();
            codec.start();

            if (displayId == 0) {
                MirrorHandle mh = attachPrimaryDisplayMirror(w, h, dpi, inputSurface);
                mirrorVd = mh.virtualDisplay;
                surfaceControlDisplay = mh.surfaceControlToken;
                sourceMode = mh.mode;
            } else if (vDisplayEngine != null && vDisplayEngine.hasDisplay(displayId)) {
                boolean ok = vDisplayEngine.attachStreamSurface(displayId, inputSurface, w, h);
                if (!ok) {
                    throw new IllegalStateException("无法绑定虚拟屏 #" + displayId + " 渲染表面");
                }
                attachedToVDisplay = true;
                sourceMode = "VDisplayFeeder";
            } else {
                MirrorHandle mh = attachExternalDisplayMirror(displayId, w, h, dpi, inputSurface);
                mirrorVd = mh.virtualDisplay;
                sourceMode = mh.mode;
            }
        } catch (Throwable t) {
            if (mirrorVd != null) {
                try { mirrorVd.release(); } catch (Throwable ignored) {}
            }
            if (surfaceControlDisplay != null) {
                destroySurfaceControlDisplay(surfaceControlDisplay);
            }
            if (inputSurface != null) {
                try { inputSurface.release(); } catch (Throwable ignored) {}
            }
            try { codec.stop(); } catch (Throwable ignored) {}
            try { codec.release(); } catch (Throwable ignored) {}
            throw (t instanceof Exception) ? (Exception) t : new RuntimeException(t);
        }

        final DisplayStream ds = new DisplayStream(
                displayId, w, h, fps, bitrate, codec, inputSurface,
                mirrorVd, surfaceControlDisplay, attachedToVDisplay, sourceMode
        );
        streams.put(displayId, ds);
        ds.startDrainThread();

        System.err.println("[AutoPlay-Stream] H.264 流启动成功: displayId=" + displayId
                + " (" + w + "x" + h + "@" + fps + "fps, " + (bitrate / 1000) + "kbps, mode=" + sourceMode + ")");
        return ds;
    }

    private synchronized boolean stopSingleStream(int displayId) {
        DisplayStream ds = streams.remove(displayId);
        if (ds == null) {
            return false;
        }
        ds.stopAndRelease();
        // 通知 C++ Hub 释放该屏幕解码器
        broadcastToHub(new HubPacket(displayId, ds.width, ds.height, PKT_FLAG_STOPPED, new byte[0]));
        return true;
    }

    private int[] resolveDisplayDimensions(int displayId) {
        if (displayId > 0 && vDisplayEngine != null) {
            int[] vdDims = vDisplayEngine.getDisplayDimensions(displayId);
            if (vdDims != null) {
                return vdDims;
            }
        }
        try {
            Context ctx = nativeUiEngine.getHostContextForDisplay(0);
            DisplayManager dm = (DisplayManager) ctx.getSystemService(Context.DISPLAY_SERVICE);
            if (dm != null) {
                Display d = dm.getDisplay(displayId);
                if (d != null) {
                    Point p = new Point();
                    d.getRealSize(p);
                    DisplayMetrics metrics = new DisplayMetrics();
                    d.getRealMetrics(metrics);
                    if (p.x > 0 && p.y > 0) {
                        return new int[]{p.x, p.y, metrics.densityDpi > 0 ? metrics.densityDpi : 320};
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return new int[]{720, 1280, 320};
    }

    private MediaCodec createAndConfigureAvcEncoder(int w, int h, int fps, int bitrate) throws IOException {
        MediaCodec codec = MediaCodec.createEncoderByType("video/avc");
        try {
            MediaFormat fmt = MediaFormat.createVideoFormat("video/avc", w, h);
            fmt.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
            fmt.setInteger(MediaFormat.KEY_BIT_RATE, bitrate);
            fmt.setInteger(MediaFormat.KEY_FRAME_RATE, fps);
            fmt.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
            // 静态画面每 100ms 重复编码一帧，保证脚本与投屏始终能立刻拿到帧
            fmt.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000L);
            fmt.setFloat("max-fps-to-encoder", (float) fps);
            try {
                codec.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                return codec;
            } catch (Throwable firstErr) {
                // 回退最简标准 H.264 编码参数以兼容特殊硬件编码器
                codec.reset();
                MediaFormat simple = MediaFormat.createVideoFormat("video/avc", w, h);
                simple.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
                simple.setInteger(MediaFormat.KEY_BIT_RATE, bitrate);
                simple.setInteger(MediaFormat.KEY_FRAME_RATE, fps);
                simple.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
                codec.configure(simple, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                return codec;
            }
        } catch (Throwable t) {
            try { codec.release(); } catch (Throwable ignored) {}
            if (t instanceof IOException) {
                throw (IOException) t;
            }
            throw new IOException("配置 H.264 MediaCodec 失败: " + t.getMessage(), t);
        }
    }

    // ==================== 内部：主屏 & 外部屏镜像绑定 ====================

    private static final class MirrorHandle {
        final VirtualDisplay virtualDisplay;
        final IBinder surfaceControlToken;
        final String mode;

        MirrorHandle(VirtualDisplay vd, IBinder scToken, String mode) {
            this.virtualDisplay = vd;
            this.surfaceControlToken = scToken;
            this.mode = mode;
        }
    }

    private MirrorHandle attachPrimaryDisplayMirror(int w, int h, int dpi, Surface surface) throws Exception {
        Context ctx = nativeUiEngine.getHostContextForDisplay(0);
        DisplayManager dm = (DisplayManager) ctx.getSystemService(Context.DISPLAY_SERVICE);
        Throwable lastErr = null;

        // 1. 优先 DisplayManager.createVirtualDisplay(AUTO_MIRROR) — Android 14/15/16 官方安全路径
        if (dm != null) {
            try {
                VirtualDisplay vd = dm.createVirtualDisplay(
                        "AutoPlayStream_0", w, h, dpi, surface, VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR);
                if (vd != null) {
                    return new MirrorHandle(vd, null, "DisplayManager.AutoMirror");
                }
            } catch (Throwable t) {
                lastErr = t;
            }
        }

        // 2. 尝试 Android 14+ VirtualDisplayConfig.Builder + setDisplayIdToMirror(0)
        if (Build.VERSION.SDK_INT >= 30 && dm != null) {
            try {
                VirtualDisplay vd = createMirrorViaConfigBuilder(dm, "AutoPlayStream_0", 0, w, h, dpi, surface);
                if (vd != null) {
                    return new MirrorHandle(vd, null, "VirtualDisplayConfig.Mirror0");
                }
            } catch (Throwable t) {
                lastErr = t;
            }
        }

        // 3. 回退 Android 7~13 SurfaceControl.createDisplay
        try {
            IBinder token = createSurfaceControlMirror("AutoPlayStream_0", w, h, surface);
            if (token != null) {
                return new MirrorHandle(null, token, "SurfaceControl.Mirror0");
            }
        } catch (Throwable t) {
            lastErr = t;
        }

        throw new RuntimeException("无法镜像主屏幕到 H.264 编码器: "
                + (lastErr != null ? lastErr.getClass().getSimpleName() + ": " + lastErr.getMessage() : "unknown"));
    }

    private MirrorHandle attachExternalDisplayMirror(int displayId, int w, int h, int dpi, Surface surface) throws Exception {
        Context ctx = nativeUiEngine.getHostContextForDisplay(0);
        DisplayManager dm = (DisplayManager) ctx.getSystemService(Context.DISPLAY_SERVICE);
        if (Build.VERSION.SDK_INT >= 30 && dm != null) {
            VirtualDisplay vd = createMirrorViaConfigBuilder(
                    dm, "AutoPlayStream_" + displayId, displayId, w, h, dpi, surface);
            if (vd != null) {
                return new MirrorHandle(vd, null, "VirtualDisplayConfig.Mirror" + displayId);
            }
        }
        throw new UnsupportedOperationException("无法镜像外部虚拟屏 displayId=" + displayId);
    }

    private static VirtualDisplay createMirrorViaConfigBuilder(
            DisplayManager dm, String name, int mirrorDisplayId,
            int w, int h, int dpi, Surface surface) throws Exception {
        Class<?> builderCls = Class.forName("android.hardware.display.VirtualDisplayConfig$Builder");
        Constructor<?> ctor = builderCls.getConstructor(String.class, int.class, int.class, int.class);
        Object builder = ctor.newInstance(name, w, h, dpi);
        builderCls.getMethod("setFlags", int.class).invoke(builder, VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR);
        builderCls.getMethod("setSurface", Surface.class).invoke(builder, surface);
        try {
            builderCls.getMethod("setDisplayIdToMirror", int.class).invoke(builder, mirrorDisplayId);
        } catch (NoSuchMethodException ignored) {
        }
        Object cfg = builderCls.getMethod("build").invoke(builder);
        Class<?> cfgCls = Class.forName("android.hardware.display.VirtualDisplayConfig");
        Method m = DisplayManager.class.getMethod("createVirtualDisplay", cfgCls);
        return (VirtualDisplay) m.invoke(dm, cfg);
    }

    private static IBinder createSurfaceControlMirror(String name, int w, int h, Surface surface) throws Exception {
        Class<?> scCls = Class.forName("android.view.SurfaceControl");
        Method createDisplay = scCls.getMethod("createDisplay", String.class, boolean.class);
        IBinder displayToken = (IBinder) createDisplay.invoke(null, name, false);
        if (displayToken == null) {
            return null;
        }
        Method openTx = scCls.getMethod("openTransaction");
        Method closeTx = scCls.getMethod("closeTransaction");
        Method setSurface = scCls.getMethod("setDisplaySurface", IBinder.class, Surface.class);
        Method setProj = scCls.getMethod("setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class);
        Method setStack = scCls.getMethod("setDisplayLayerStack", IBinder.class, int.class);

        Rect rect = new Rect(0, 0, w, h);
        openTx.invoke(null);
        try {
            setSurface.invoke(null, displayToken, surface);
            setProj.invoke(null, displayToken, 0, rect, rect);
            setStack.invoke(null, displayToken, 0);
        } finally {
            closeTx.invoke(null);
        }
        return displayToken;
    }

    private static void destroySurfaceControlDisplay(IBinder token) {
        if (token == null) {
            return;
        }
        try {
            Class<?> scCls = Class.forName("android.view.SurfaceControl");
            Method destroyDisplay = scCls.getMethod("destroyDisplay", IBinder.class);
            destroyDisplay.invoke(null, token);
        } catch (Throwable ignored) {
        }
    }

    // ==================== 内部：分发到 Hub / Cast / Push ====================

    private void broadcastToHub(HubPacket pkt) {
        for (HubClient hc : hubClients) {
            if (!hc.closed.get()) {
                hc.offer(pkt);
            }
        }
    }

    private void broadcastEncodedUnit(DisplayStream ds, byte[] data, int flags) {
        boolean isConfig = (flags & PKT_FLAG_CONFIG) != 0;

        // 1. 推送给本地 C++ Hub 客户端
        if (!hubClients.isEmpty()) {
            HubPacket pkt = new HubPacket(ds.displayId, ds.width, ds.height, flags, data);
            broadcastToHub(pkt);
        }

        // 2. 推送给匹配该 displayId 的远程投屏服务器客户端
        for (CastServer cs : castServers.values()) {
            if (cs.displayId == ds.displayId) {
                cs.broadcast(data, isConfig);
            }
        }

        // 3. 推送给主动推流客户端
        PushClient pc = pushClients.get(ds.displayId);
        if (pc != null && !pc.closed.get()) {
            pc.offer(data, isConfig);
        }
    }

    private boolean hasAnySubscriber(int displayId) {
        if (!hubClients.isEmpty()) {
            return true;
        }
        PushClient pc = pushClients.get(displayId);
        if (pc != null && !pc.closed.get()) {
            return true;
        }
        for (CastServer cs : castServers.values()) {
            if (cs.displayId == displayId && !cs.clients.isEmpty()) {
                return true;
            }
        }
        return false;
    }

    // ==================== 内部类：DisplayStream ====================

    private final class DisplayStream {
        final int displayId;
        final int width;
        final int height;
        final int fps;
        final int bitrate;
        final MediaCodec codec;
        final Surface inputSurface;
        final VirtualDisplay mirrorVd;
        final IBinder surfaceControlToken;
        final boolean attachedToVDisplay;
        final String sourceMode;

        final AtomicBoolean running = new AtomicBoolean(true);
        final AtomicLong framesEncoded = new AtomicLong(0);
        final AtomicLong bytesEncoded = new AtomicLong(0);
        volatile byte[] spsPps;
        private Thread drainThread;

        DisplayStream(int displayId, int width, int height, int fps, int bitrate,
                      MediaCodec codec, Surface inputSurface,
                      VirtualDisplay mirrorVd, IBinder surfaceControlToken,
                      boolean attachedToVDisplay, String sourceMode) {
            this.displayId = displayId;
            this.width = width;
            this.height = height;
            this.fps = fps;
            this.bitrate = bitrate;
            this.codec = codec;
            this.inputSurface = inputSurface;
            this.mirrorVd = mirrorVd;
            this.surfaceControlToken = surfaceControlToken;
            this.attachedToVDisplay = attachedToVDisplay;
            this.sourceMode = sourceMode;
        }

        void startDrainThread() {
            drainThread = new Thread(new Runnable() {
                @Override
                public void run() {
                    drainLoop();
                }
            }, "autoplay-h264-enc-" + displayId);
            drainThread.setDaemon(true);
            drainThread.start();
        }

        void requestKeyFrame() {
            if (!running.get()) {
                return;
            }
            try {
                Bundle params = new Bundle();
                params.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0);
                codec.setParameters(params);
            } catch (Throwable ignored) {
            }
        }

        private void drainLoop() {
            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            while (running.get() && !destroyed) {
                int outIndex = -1;
                try {
                    outIndex = codec.dequeueOutputBuffer(info, 50_000L);
                } catch (IllegalStateException e) {
                    break;
                } catch (Throwable t) {
                    if (!running.get()) {
                        break;
                    }
                    continue;
                }

                if (outIndex >= 0) {
                    try {
                        if (info.size > 0) {
                            ByteBuffer outBuf = codec.getOutputBuffer(outIndex);
                            if (outBuf != null) {
                                outBuf.position(info.offset);
                                outBuf.limit(info.offset + info.size);

                                boolean isConfig = (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
                                boolean isKey = (info.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0;

                                if (isConfig) {
                                    byte[] cfg = new byte[info.size];
                                    outBuf.get(cfg);
                                    this.spsPps = cfg;
                                    bytesEncoded.addAndGet(cfg.length);
                                    broadcastEncodedUnit(this, cfg, PKT_FLAG_CONFIG);
                                } else {
                                    framesEncoded.incrementAndGet();
                                    bytesEncoded.addAndGet(info.size);
                                    // 仅在存在消费者（C++ 解码器 / 投屏客户端 / 推流端）时拷贝字节，零冗余 GC
                                    if (hasAnySubscriber(displayId)) {
                                        byte[] frame = new byte[info.size];
                                        outBuf.get(frame);
                                        int pktFlags = isKey ? PKT_FLAG_KEYFRAME : 0;
                                        broadcastEncodedUnit(this, frame, pktFlags);
                                    }
                                }
                            }
                        }
                    } catch (Throwable ignored) {
                    } finally {
                        try {
                            codec.releaseOutputBuffer(outIndex, false);
                        } catch (Throwable ignored) {
                        }
                    }
                }
            }
        }

        void stopAndRelease() {
            if (!running.compareAndSet(true, false)) {
                return;
            }
            if (attachedToVDisplay && vDisplayEngine != null) {
                try {
                    vDisplayEngine.detachStreamSurface(displayId, inputSurface);
                } catch (Throwable ignored) {
                }
            }
            try {
                codec.signalEndOfInputStream();
            } catch (Throwable ignored) {
            }
            if (drainThread != null) {
                try {
                    drainThread.join(400);
                } catch (InterruptedException ignored) {
                    Thread.currentThread().interrupt();
                }
            }
            if (mirrorVd != null) {
                try { mirrorVd.release(); } catch (Throwable ignored) {}
            }
            if (surfaceControlToken != null) {
                destroySurfaceControlDisplay(surfaceControlToken);
            }
            try { codec.stop(); } catch (Throwable ignored) {}
            try { codec.release(); } catch (Throwable ignored) {}
            try { inputSurface.release(); } catch (Throwable ignored) {}
            System.err.println("[AutoPlay-Stream] H.264 流已释放: displayId=" + displayId
                    + " (总计编码 " + framesEncoded.get() + " 帧)");
        }
    }

    // ==================== 内部类：本地 C++ Hub 客户端 ====================

    private static final class HubPacket {
        final int displayId;
        final int width;
        final int height;
        final int flags;
        final byte[] payload;

        HubPacket(int displayId, int width, int height, int flags, byte[] payload) {
            this.displayId = displayId;
            this.width = width;
            this.height = height;
            this.flags = flags;
            this.payload = payload;
        }
    }

    private final class HubClient {
        final Socket socket;
        final ArrayBlockingQueue<HubPacket> queue = new ArrayBlockingQueue<>(12);
        final AtomicBoolean closed = new AtomicBoolean(false);

        HubClient(Socket socket) {
            this.socket = socket;
        }

        void offer(HubPacket pkt) {
            if (closed.get()) {
                return;
            }
            boolean important = (pkt.flags & (PKT_FLAG_CONFIG | PKT_FLAG_STOPPED)) != 0;
            if (!queue.offer(pkt)) {
                if (important) {
                    queue.poll();
                    queue.offer(pkt);
                } else {
                    // 队列满时丢弃最旧的非关键普通帧，确保低延迟与内存有界
                    HubPacket head = queue.peek();
                    if (head != null && (head.flags & (PKT_FLAG_CONFIG | PKT_FLAG_STOPPED)) == 0) {
                        queue.poll();
                        queue.offer(pkt);
                    }
                }
            }
        }

        void start() {
            Thread t = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        DataOutputStream out = new DataOutputStream(socket.getOutputStream());
                        while (!closed.get() && !destroyed) {
                            HubPacket pkt = queue.take();
                            out.writeInt(HUB_MAGIC);
                            out.writeInt(pkt.displayId);
                            out.writeInt(pkt.width);
                            out.writeInt(pkt.height);
                            out.writeInt(pkt.flags);
                            out.writeInt(pkt.payload.length);
                            if (pkt.payload.length > 0) {
                                out.write(pkt.payload);
                            }
                            out.flush();
                        }
                    } catch (Throwable ignored) {
                    } finally {
                        close();
                        hubClients.remove(HubClient.this);
                    }
                }
            }, "autoplay-h264-hub-tx");
            t.setDaemon(true);
            t.start();
        }

        void close() {
            if (closed.compareAndSet(false, true)) {
                queue.clear();
                try { socket.close(); } catch (Throwable ignored) {}
            }
        }
    }

    // ==================== 内部类：远程投屏 TCP 服务器 (Raw Annex-B H.264) ====================

    private final class CastServer {
        final int port;
        final int displayId;
        final ServerSocket serverSocket;
        final CopyOnWriteArrayList<RawStreamClient> clients = new CopyOnWriteArrayList<>();
        final AtomicBoolean closed = new AtomicBoolean(false);

        CastServer(int port, int displayId, ServerSocket ss) {
            this.port = port;
            this.displayId = displayId;
            this.serverSocket = ss;
        }

        void start() {
            Thread t = new Thread(new Runnable() {
                @Override
                public void run() {
                    while (!closed.get() && !destroyed && !serverSocket.isClosed()) {
                        try {
                            Socket sock = serverSocket.accept();
                            sock.setTcpNoDelay(true);
                            sock.setSendBufferSize(256 * 1024);
                            RawStreamClient rc = new RawStreamClient(sock, clients);
                            clients.add(rc);
                            rc.start();

                            DisplayStream ds = streams.get(displayId);
                            if (ds != null && ds.running.get()) {
                                byte[] cfg = ds.spsPps;
                                if (cfg != null && cfg.length > 0) {
                                    rc.offer(cfg, true);
                                }
                                ds.requestKeyFrame();
                            }
                        } catch (Throwable ignored) {
                            if (closed.get() || destroyed) {
                                break;
                            }
                        }
                    }
                }
            }, "autoplay-h264-cast-" + port);
            t.setDaemon(true);
            t.start();
        }

        void broadcast(byte[] data, boolean isConfig) {
            for (RawStreamClient rc : clients) {
                if (!rc.closed.get()) {
                    rc.offer(data, isConfig);
                }
            }
        }

        void close() {
            if (closed.compareAndSet(false, true)) {
                try { serverSocket.close(); } catch (Throwable ignored) {}
                for (RawStreamClient rc : clients) {
                    rc.close();
                }
                clients.clear();
            }
        }
    }

    private final class RawStreamClient {
        final Socket socket;
        final CopyOnWriteArrayList<RawStreamClient> ownerList;
        final ArrayBlockingQueue<byte[]> queue = new ArrayBlockingQueue<>(16);
        final AtomicBoolean closed = new AtomicBoolean(false);

        RawStreamClient(Socket socket, CopyOnWriteArrayList<RawStreamClient> ownerList) {
            this.socket = socket;
            this.ownerList = ownerList;
        }

        void offer(byte[] data, boolean priority) {
            if (closed.get()) {
                return;
            }
            if (!queue.offer(data)) {
                queue.poll();
                queue.offer(data);
            }
        }

        void start() {
            Thread t = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        OutputStream out = socket.getOutputStream();
                        while (!closed.get() && !destroyed) {
                            byte[] buf = queue.take();
                            out.write(buf);
                            out.flush();
                        }
                    } catch (Throwable ignored) {
                    } finally {
                        close();
                        if (ownerList != null) {
                            ownerList.remove(RawStreamClient.this);
                        }
                    }
                }
            }, "autoplay-h264-raw-tx");
            t.setDaemon(true);
            t.start();
        }

        void close() {
            if (closed.compareAndSet(false, true)) {
                queue.clear();
                try { socket.close(); } catch (Throwable ignored) {}
            }
        }
    }

    // ==================== 内部类：主动推流客户端 (Raw Annex-B H.264) ====================

    private final class PushClient {
        final int displayId;
        final String host;
        final int port;
        final Socket socket;
        final ArrayBlockingQueue<byte[]> queue = new ArrayBlockingQueue<>(16);
        final AtomicBoolean closed = new AtomicBoolean(false);

        PushClient(int displayId, String host, int port, Socket socket) {
            this.displayId = displayId;
            this.host = host;
            this.port = port;
            this.socket = socket;
        }

        void offer(byte[] data, boolean priority) {
            if (closed.get()) {
                return;
            }
            if (!queue.offer(data)) {
                queue.poll();
                queue.offer(data);
            }
        }

        void start() {
            Thread t = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        OutputStream out = socket.getOutputStream();
                        while (!closed.get() && !destroyed) {
                            byte[] buf = queue.take();
                            out.write(buf);
                            out.flush();
                        }
                    } catch (Throwable ignored) {
                    } finally {
                        close();
                        pushClients.remove(displayId, PushClient.this);
                    }
                }
            }, "autoplay-h264-push-" + displayId);
            t.setDaemon(true);
            t.start();
        }

        void close() {
            if (closed.compareAndSet(false, true)) {
                queue.clear();
                try { socket.close(); } catch (Throwable ignored) {}
            }
        }
    }
}
