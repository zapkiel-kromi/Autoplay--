package com.autoplay.engine;

import android.os.Looper;

import com.autoplay.engine.app.AppEngine;
import com.autoplay.engine.device.DeviceEngine;
import com.autoplay.engine.input.InputInjector;
import com.autoplay.engine.input.KeyEngine;
import com.autoplay.engine.input.SystemActionEngine;
import com.autoplay.engine.input.TouchEngine;
import com.autoplay.engine.media.MediaEngine;
import com.autoplay.engine.server.StdioBridgeServer;
import com.autoplay.engine.stream.ScreenStreamEngine;
import com.autoplay.engine.ui.NativeUiEngine;
import com.autoplay.engine.ui.UiAccEngine;
import com.autoplay.engine.ui.UiHostProxy;
import com.autoplay.engine.vdisplay.VDisplayEngine;

/**
 * Android app_process 入口类（C++ 外壳高速管道桥接模式）。
 *
 * 运行命令：
 *   CLASSPATH=/data/local/tmp/autoplay.dex app_process / com.autoplay.engine.Main --stdio
 */
public final class Main {

    public static void main(String[] args) {
        try {
            if (Looper.getMainLooper() == null) {
                Looper.prepareMainLooper();
            }
        } catch (Throwable ignored) {
        }

        try {
            InputInjector injector = new InputInjector();
            final TouchEngine touchEngine = new TouchEngine(injector);
            final KeyEngine keyEngine = new KeyEngine(injector);
            final SystemActionEngine systemActionEngine = new SystemActionEngine(keyEngine);
            final UiAccEngine uiAccEngine = new UiAccEngine(touchEngine);
            final AppEngine appEngine = new AppEngine();
            final DeviceEngine deviceEngine = new DeviceEngine(keyEngine);
            final NativeUiEngine nativeUiEngine = new NativeUiEngine();
            final UiHostProxy uiHostProxy = new UiHostProxy();
            final VDisplayEngine vDisplayEngine = new VDisplayEngine(touchEngine, nativeUiEngine, uiHostProxy);
            final ScreenStreamEngine screenStreamEngine = new ScreenStreamEngine(nativeUiEngine, vDisplayEngine);
            final MediaEngine mediaEngine = new MediaEngine(nativeUiEngine);

            Runtime.getRuntime().addShutdownHook(new Thread(new Runnable() {
                @Override
                public void run() {
                    mediaEngine.release();
                    screenStreamEngine.destroyAll();
                    vDisplayEngine.destroyAll();
                    uiHostProxy.close();
                    nativeUiEngine.destroyAll();
                    touchEngine.releaseAllDisplays();
                    uiAccEngine.release();
                }
            }));

            final StdioBridgeServer stdioServer = new StdioBridgeServer(
                    touchEngine, keyEngine, systemActionEngine, uiAccEngine, appEngine,
                    deviceEngine, nativeUiEngine, uiHostProxy, vDisplayEngine, screenStreamEngine, mediaEngine);

            Thread stdioThread = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        stdioServer.runLoop();
                    } finally {
                        System.exit(0);
                    }
                }
            }, "autoplay-stdio-loop");
            stdioThread.start();

            // 主线程运行 Android Looper，支撑 ActivityThread.systemMain() 与 WindowManager 原生浮窗/HUD 渲染
            // 兜底捕获系统框架内部异步 Handler 异常（如 MediaPlayer SubtitleController 在 app_process 访问 Settings）
            while (true) {
                try {
                    Looper.loop();
                    break;
                } catch (Throwable loopErr) {
                    System.err.println("[AutoPlay-Looper] 捕获框架内部异步异常（已隔离）: "
                            + loopErr.getClass().getSimpleName() + ": " + loopErr.getMessage());
                }
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay] 启动失败: " + t.getMessage());
            t.printStackTrace(System.err);
            System.exit(1);
        }
    }
}
