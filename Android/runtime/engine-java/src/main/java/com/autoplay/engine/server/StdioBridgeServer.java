package com.autoplay.engine.server;

import android.os.Build;
import android.os.Process;

import com.autoplay.engine.app.AppEngine;
import com.autoplay.engine.device.DeviceEngine;
import com.autoplay.engine.input.KeyEngine;
import com.autoplay.engine.input.SystemActionEngine;
import com.autoplay.engine.input.TouchEngine;
import com.autoplay.engine.media.MediaEngine;
import com.autoplay.engine.stream.ScreenStreamEngine;
import com.autoplay.engine.ui.NativeUiEngine;
import com.autoplay.engine.ui.UiAccEngine;
import com.autoplay.engine.ui.UiHostProxy;
import com.autoplay.engine.vdisplay.VDisplayEngine;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.util.Locale;

/**
 * 面向 C++ 外壳的高速管道 RPC 服务（--stdio 模式）。
 *
 * 通信约定：
 *  - stdin  接收单行文本指令：<CMD> [arg1 arg2 ...]
 *  - stdout 仅输出协议响应行：READY ... / OK [payload] / ERR <message>
 *  - stderr 输出所有日志，避免污染 stdout 协议流
 *
 * 生命周期绑定（同生共死核心）：
 *  - 当 C++ 父进程退出、崩溃或被 kill -9 强杀时，Linux 内核会立刻关闭管道写端，
 *    BufferedReader.readLine() 毫秒级返回 null (EOF)，随即自动释放全部残留手指并退出进程。
 */
public final class StdioBridgeServer {

    private final TouchEngine touchEngine;
    private final KeyEngine keyEngine;
    private final SystemActionEngine systemActionEngine;
    private final UiAccEngine uiAccEngine;
    private final AppEngine appEngine;
    private final DeviceEngine deviceEngine;
    private final NativeUiEngine nativeUiEngine;
    private final UiHostProxy uiHostProxy;
    private final VDisplayEngine vDisplayEngine;
    private final ScreenStreamEngine screenStreamEngine;
    private final MediaEngine mediaEngine;
    private volatile boolean useUiHostProxy = (Build.VERSION.SDK_INT >= 31);

    public StdioBridgeServer(
            TouchEngine touchEngine,
            KeyEngine keyEngine,
            SystemActionEngine systemActionEngine,
            UiAccEngine uiAccEngine,
            AppEngine appEngine,
            DeviceEngine deviceEngine,
            NativeUiEngine nativeUiEngine,
            UiHostProxy uiHostProxy,
            VDisplayEngine vDisplayEngine,
            ScreenStreamEngine screenStreamEngine,
            MediaEngine mediaEngine
    ) {
        this.touchEngine = touchEngine;
        this.keyEngine = keyEngine;
        this.systemActionEngine = systemActionEngine;
        this.uiAccEngine = uiAccEngine;
        this.appEngine = appEngine;
        this.deviceEngine = deviceEngine;
        this.nativeUiEngine = nativeUiEngine;
        this.uiHostProxy = uiHostProxy;
        this.vDisplayEngine = vDisplayEngine;
        this.screenStreamEngine = screenStreamEngine;
        this.mediaEngine = mediaEngine;
    }

    public void runLoop() {
        PrintStream protoOut = System.out;
        try {
            // 向 C++ 父进程发送就绪握手行
            protoOut.println("READY " + touchEngine.getBackendName()
                    + " " + Process.myPid()
                    + " " + Build.VERSION.SDK_INT);
            protoOut.flush();

            BufferedReader reader = new BufferedReader(
                    new InputStreamReader(System.in, StandardCharsets.UTF_8)
            );
            String line;
            while ((line = reader.readLine()) != null) {
                line = line.trim();
                if (line.isEmpty()) {
                    continue;
                }
                if ("QUIT".equalsIgnoreCase(line) || "EXIT".equalsIgnoreCase(line)) {
                    protoOut.println("OK BYE");
                    protoOut.flush();
                    break;
                }
                String response = handleCommand(line);
                protoOut.println(response);
                protoOut.flush();
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay-Stdio] 异常退出: " + t.getMessage());
        } finally {
            // 无论正常退出还是父进程崩溃导致 EOF，务必停止音频、视频流、销毁虚拟屏、卸载全部浮窗并释放残留按下触点
            try {
                mediaEngine.release();
            } catch (Throwable ignored) {
            }
            try {
                screenStreamEngine.destroyAll();
            } catch (Throwable ignored) {
            }
            try {
                vDisplayEngine.destroyAll();
            } catch (Throwable ignored) {
            }
            try {
                uiHostProxy.close();
            } catch (Throwable ignored) {
            }
            try {
                nativeUiEngine.destroyAll();
            } catch (Throwable ignored) {
            }
            try {
                int released = touchEngine.releaseAllDisplays();
                if (released > 0) {
                    System.err.println("[AutoPlay-Stdio] 退出前自动释放残留手指: " + released);
                }
            } catch (Throwable ignored) {
            }
            try {
                uiAccEngine.release();
            } catch (Throwable ignored) {
            }
        }
    }

    private String handleCommand(String line) {
        int firstSpace = line.indexOf(' ');
        String cmd = (firstSpace < 0 ? line : line.substring(0, firstSpace)).toUpperCase(Locale.ROOT);
        String rest = (firstSpace < 0 ? "" : line.substring(firstSpace + 1).trim());

        // 带 JSON 负载的 UI 节点命令单独解析，避免 JSON 中的空格被 split 截断
        try {
            switch (cmd) {
                case "UI_FIND": {
                    JSONArray nodes = uiAccEngine.findNodes(rest);
                    return "OK " + nodes.toString();
                }
                case "UI_CAPTURE_DISPLAY": {
                    String[] p = rest.split("\\s+", 2);
                    int did = p.length >= 1 && !p[0].isEmpty() ? Integer.parseInt(p[0]) : 0;
                    String outPath = p.length >= 2 ? p[1].trim() : "/data/local/tmp/autoplay_vdisp_cap.png";
                    return boolResult(uiAccEngine.captureDisplayPng(did, outPath));
                }
                case "UI_CLICK_TEXT": {
                    JSONObject req = new JSONObject(rest);
                    int displayId = req.optInt("displayId", 0);
                    String text = req.optString("text", "");
                    return boolResult(uiAccEngine.clickText(displayId, text));
                }
                case "UI_NODE_ACTION": {
                    JSONObject req = new JSONObject(rest);
                    long nodeId = req.getLong("nodeId");
                    String action = req.getString("action");
                    JSONObject args = req.optJSONObject("args");
                    return boolResult(uiAccEngine.performNodeAction(nodeId, action, args == null ? null : args.toString()));
                }
                case "UI_NODE_PARENT": {
                    long nodeId = Long.parseLong(rest);
                    JSONObject parent = uiAccEngine.getParent(nodeId);
                    return "OK " + (parent == null ? "null" : parent.toString());
                }
                case "UI_NODE_CHILD": {
                    String[] p = rest.split("\\s+");
                    if (p.length < 2) {
                        throw new IllegalArgumentException("UI_NODE_CHILD 需要 nodeId 和 index");
                    }
                    JSONObject child = uiAccEngine.getChild(Long.parseLong(p[0]), Integer.parseInt(p[1]));
                    return "OK " + (child == null ? "null" : child.toString());
                }
                case "UI_NODE_CHILDREN": {
                    long nodeId = Long.parseLong(rest);
                    JSONArray children = uiAccEngine.getChildren(nodeId);
                    return "OK " + children.toString();
                }
                case "UI_RELEASE": {
                    uiAccEngine.release();
                    return "OK";
                }
                // ==================== 原生悬浮 UI 模块命令 (Android 7~14 直连 / 失败或 Android 15+ 自动宿主代理) ====================
                case "NUI_TOAST":
                case "NUI_TOAST_HIDE":
                case "NUI_FLAT":
                case "NUI_FLAT_BATCH":
                case "NUI_POLL":
                case "NUI_CLOSE_ALL":
                case "NUI_HUD_CREATE":
                case "NUI_HUD_POS":
                case "NUI_HUD_BG":
                case "NUI_HUD_TEXT_SIZE":
                case "NUI_HUD_TEXT":
                case "NUI_HUD_SHOW":
                case "NUI_HUD_HIDE":
                case "NUI_HUD_VISIBLE":
                case "NUI_HUD_DESTROY":
                case "NUI_HUD_DESTROY_ALL":
                case "NUI_HUD_CANVAS":
                case "NUI_HUD_CANVAS_CLEAR": {
                    if (useUiHostProxy) {
                        try {
                            return uiHostProxy.forwardCommand(line);
                        } catch (Throwable hostErr) {
                            if (Build.VERSION.SDK_INT < 35) {
                                System.err.println("[AutoPlay-UI] 宿主浮窗不可用 ("
                                        + hostErr.getClass().getSimpleName() + ": " + hostErr.getMessage()
                                        + ")，回退 app_process 直连模式...");
                                useUiHostProxy = false;
                                String resp = nativeUiEngine.handleProtocolCommand(cmd, rest);
                                return resp != null ? resp : "ERR UNKNOWN_NUI_CMD";
                            }
                            throw hostErr;
                        }
                    }
                    try {
                        String resp = nativeUiEngine.handleProtocolCommand(cmd, rest);
                        return resp != null ? resp : "ERR UNKNOWN_NUI_CMD";
                    } catch (Throwable directErr) {
                        // Android 8~14 部分厂商 ROM (MIUI/HyperOS/ColorOS/OneUI 等) 会拒绝 app_process 直连 addView，
                        // 自动降级到 AutoPlayUIHost 宿主 APK 模式并重试当前命令
                        if (Build.VERSION.SDK_INT >= 26) {
                            System.err.println("[AutoPlay-UI] 直连浮窗失败 ("
                                    + directErr.getClass().getSimpleName() + ": " + directErr.getMessage()
                                    + ")，自动切换至 AutoPlayUIHost 宿主模式...");
                            useUiHostProxy = true;
                            return uiHostProxy.forwardCommand(line);
                        }
                        throw directErr;
                    }
                }
                // ==================== 虚拟屏幕 vdisplay 模块命令 (Android 10+) ====================
                case "VDISP_CREATE": {
                    JSONObject req = new JSONObject(rest);
                    JSONObject created = vDisplayEngine.create(
                            req.optInt("width", 720),
                            req.optInt("height", 1280),
                            req.optInt("dpi", 320)
                    );
                    return "OK " + created.toString();
                }
                case "VDISP_LAUNCH_APP": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(vDisplayEngine.launchApp(
                            req.getInt("displayId"),
                            req.optString("pkg", "")
                    ));
                }
                case "VDISP_SET_TITLE": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(vDisplayEngine.setTitle(
                            req.getInt("displayId"),
                            req.optString("title", "")
                    ));
                }
                case "VDISP_SET_TOUCH_CB": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(vDisplayEngine.setTouchCallbackEnabled(
                            req.getInt("displayId"),
                            req.optBoolean("enabled", false)
                    ));
                }
                case "VDISP_SHOW_PREVIEW": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(vDisplayEngine.showPreviewWindow(
                            req.getInt("displayId"),
                            req.optBoolean("rotated", false)
                    ));
                }
                case "VDISP_HIDE_PREVIEW": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(vDisplayEngine.hidePreviewWindow(req.getInt("displayId")));
                }
                case "VDISP_DESTROY": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(vDisplayEngine.destroy(req.getInt("displayId")));
                }
                case "VDISP_DESTROY_ALL":
                    vDisplayEngine.destroyAll();
                    return "OK";
                case "VDISP_POLL_TOUCH": {
                    int t = rest.isEmpty() ? 0 : Integer.parseInt(rest);
                    return "OK " + vDisplayEngine.pollTouchEvents(t).toString();
                }
                // ==================== 实时多屏 H.264 视频流与投屏模块 ====================
                case "IMG_STREAM_HUB_PORT": {
                    return "OK " + screenStreamEngine.ensureHubStarted();
                }
                case "IMG_STREAM_START": {
                    JSONObject req = rest.isEmpty() ? new JSONObject() : new JSONObject(rest);
                    JSONObject info = screenStreamEngine.startStream(
                            req.optInt("displayId", -1),
                            req.optInt("fps", 30),
                            req.optInt("bitrate", 4_000_000)
                    );
                    return "OK " + info.toString();
                }
                case "IMG_STREAM_STOP": {
                    JSONObject req = rest.isEmpty() ? new JSONObject() : new JSONObject(rest);
                    return boolResult(screenStreamEngine.stopStream(req.optInt("displayId", -1)));
                }
                case "IMG_STREAM_INFO": {
                    JSONObject req = rest.isEmpty() ? new JSONObject() : new JSONObject(rest);
                    return "OK " + screenStreamEngine.getStreamInfo(req.optInt("displayId", -1)).toString();
                }
                case "IMG_CAST_START": {
                    JSONObject req = new JSONObject(rest);
                    JSONObject res = screenStreamEngine.startCastServer(
                            req.getInt("port"),
                            req.optInt("displayId", 0)
                    );
                    return "OK " + res.toString();
                }
                case "IMG_CAST_STOP": {
                    JSONObject req = rest.isEmpty() ? new JSONObject() : new JSONObject(rest);
                    return boolResult(screenStreamEngine.stopCastServer(req.optInt("port", 0)));
                }
                case "IMG_PUSH_START": {
                    JSONObject req = new JSONObject(rest);
                    JSONObject res = screenStreamEngine.pushStream(
                            req.getString("host"),
                            req.getInt("port"),
                            req.optInt("displayId", 0)
                    );
                    return "OK " + res.toString();
                }
                case "IMG_PUSH_STOP": {
                    JSONObject req = rest.isEmpty() ? new JSONObject() : new JSONObject(rest);
                    return boolResult(screenStreamEngine.stopPushStream(req.optInt("displayId", -1)));
                }
                // ==================== Media 多媒体模块 ====================
                case "MEDIA_SCAN_FILE": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(mediaEngine.scanFile(req.optString("path", "")));
                }
                case "MEDIA_PLAY_MP3": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(mediaEngine.playMp3(req.optString("path", "")));
                }
                case "MEDIA_STOP_AUDIO": {
                    return boolResult(mediaEngine.stopAudio());
                }
                case "MEDIA_SEND_SMS": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(mediaEngine.sendSms(
                            req.optString("number", ""),
                            req.optString("message", "")
                    ));
                }
                // ==================== App 模块命令 (统一 JSON 传参，支持空格/特殊字符) ====================
                case "APP_CURRENT_PACKAGE":
                    return "OK " + JSONObject.quote(appEngine.currentPackage());
                case "APP_CURRENT_ACTIVITY":
                    return "OK " + JSONObject.quote(appEngine.currentActivity());
                case "APP_SELF_PACKAGE":
                    return "OK " + JSONObject.quote(appEngine.selfPackage());
                case "APP_GET_LIST": {
                    JSONObject req = rest.isEmpty() ? new JSONObject() : new JSONObject(rest);
                    return "OK " + appEngine.getList(req.optBoolean("includeSystem", true)).toString();
                }
                case "APP_GET_NAME": {
                    JSONObject req = new JSONObject(rest);
                    return "OK " + JSONObject.quote(appEngine.getName(req.optString("pkg", "")));
                }
                case "APP_GET_ICON": {
                    JSONObject req = new JSONObject(rest);
                    return "OK " + appEngine.getIconBase64(req.optString("pkg", ""));
                }
                case "APP_GET_VERSION": {
                    JSONObject req = new JSONObject(rest);
                    return "OK " + JSONObject.quote(appEngine.getVersion(req.optString("pkg", "")));
                }
                case "APP_OPEN_SETTING": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.openSetting(req.optString("pkg", "")));
                }
                case "APP_VIEW_FILE": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.viewFile(req.optString("path", "")));
                }
                case "APP_EDIT_FILE": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.editFile(req.optString("path", "")));
                }
                case "APP_UNINSTALL": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.uninstall(req.optString("pkg", "")));
                }
                case "APP_INSTALL": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.install(req.optString("path", "")));
                }
                case "APP_IS_INSTALLED": {
                    JSONObject req = new JSONObject(rest);
                    return "OK " + (appEngine.isInstalled(req.optString("pkg", "")) ? "true" : "false");
                }
                case "APP_CLEAR": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.clear(req.optString("pkg", "")));
                }
                case "APP_FORCE_STOP": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.forceStop(req.optString("pkg", "")));
                }
                case "APP_DISABLE": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.disable(req.optString("pkg", "")));
                }
                case "APP_ENABLE": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.enable(req.optString("pkg", "")));
                }
                case "APP_ENABLE_ACC": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.enableAccessibility(req.optString("pkg", "")));
                }
                case "APP_DISABLE_ACC": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.disableAccessibility(req.optString("pkg", "")));
                }
                case "APP_IGNORE_BATT": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.ignoreBattOpt(req.optString("pkg", "")));
                }
                case "APP_GET_BROWSER":
                    return "OK " + JSONObject.quote(appEngine.getBrowserPackage());
                case "APP_OPEN_URL": {
                    JSONObject req = new JSONObject(rest);
                    return boolResult(appEngine.openUrl(req.optString("url", "")));
                }
                case "APP_START_ACTIVITY":
                    return boolResult(appEngine.startActivity(rest));
                case "APP_SEND_BROADCAST":
                    return boolResult(appEngine.sendBroadcast(rest));
                case "APP_START_SERVICE":
                    return boolResult(appEngine.startService(rest));
                // ==================== Device 模块命令 ====================
                case "DEV_INFO":
                    return "OK " + deviceEngine.getDeviceInfo().toString();
                case "DEV_DISPLAY_INFO": {
                    int did = rest.isEmpty() ? 0 : Integer.parseInt(rest);
                    return "OK " + deviceEngine.getDisplayInfo(did).toString();
                }
                case "DEV_IMEI":
                    return "OK " + JSONObject.quote(deviceEngine.getImei());
                case "DEV_ANDROID_ID":
                    return "OK " + JSONObject.quote(deviceEngine.getAndroidId());
                case "DEV_WIFI_MAC":
                    return "OK " + JSONObject.quote(deviceEngine.getWifiMac());
                case "DEV_WLAN_MAC":
                    return "OK " + JSONObject.quote(deviceEngine.getWlanMac());
                case "DEV_IP":
                    return "OK " + JSONObject.quote(deviceEngine.getIp());
                case "DEV_NOTIFICATIONS":
                    return "OK " + deviceEngine.getNotifications().toString();
                case "DEV_BRIGHTNESS":
                    return "OK " + deviceEngine.getBrightness();
                case "DEV_BRIGHTNESS_MODE":
                    return "OK " + deviceEngine.getBrightnessMode();
                case "DEV_MUSIC_VOL":
                    return "OK " + deviceEngine.getMusicVolume();
                case "DEV_NOTIF_VOL":
                    return "OK " + deviceEngine.getNotificationVolume();
                case "DEV_ALARM_VOL":
                    return "OK " + deviceEngine.getAlarmVolume();
                case "DEV_MUSIC_MAX_VOL":
                    return "OK " + deviceEngine.getMusicMaxVolume();
                case "DEV_NOTIF_MAX_VOL":
                    return "OK " + deviceEngine.getNotificationMaxVolume();
                case "DEV_ALARM_MAX_VOL":
                    return "OK " + deviceEngine.getAlarmMaxVolume();
                case "DEV_SET_MUSIC_VOL":
                    return boolResult(deviceEngine.setMusicVolume(Integer.parseInt(rest)));
                case "DEV_SET_NOTIF_VOL":
                    return boolResult(deviceEngine.setNotificationVolume(Integer.parseInt(rest)));
                case "DEV_SET_ALARM_VOL":
                    return boolResult(deviceEngine.setAlarmVolume(Integer.parseInt(rest)));
                case "DEV_BATTERY":
                    return "OK " + deviceEngine.getBattery();
                case "DEV_BATTERY_STATUS":
                    return "OK " + deviceEngine.getBatteryStatus();
                case "DEV_SET_BATTERY_STATUS":
                    return boolResult(deviceEngine.setBatteryStatus(Integer.parseInt(rest)));
                case "DEV_SET_BATTERY_LEVEL":
                    return boolResult(deviceEngine.setBatteryLevel(Integer.parseInt(rest)));
                case "DEV_RESET_BATTERY":
                    return boolResult(deviceEngine.resetBattery());
                case "DEV_TOTAL_MEM":
                    return "OK " + deviceEngine.getTotalMem();
                case "DEV_AVAIL_MEM":
                    return "OK " + deviceEngine.getAvailMem();
                case "DEV_IS_SCREEN_ON":
                    return "OK " + (deviceEngine.isScreenOn() ? "true" : "false");
                case "DEV_IS_SCREEN_UNLOCK":
                    return "OK " + (deviceEngine.isScreenUnlock() ? "true" : "false");
                case "DEV_SET_DISPLAY_POWER":
                    return boolResult(deviceEngine.setDisplayPower("1".equals(rest) || "true".equalsIgnoreCase(rest)));
                case "DEV_WAKE_UP":
                    return boolResult(deviceEngine.wakeUp());
                case "DEV_REBOOT":
                    return boolResult(deviceEngine.reboot());
                case "DEV_KEEP_SCREEN_ON":
                    return boolResult(deviceEngine.keepScreenOn());
                case "DEV_VIBRATE":
                    return boolResult(deviceEngine.vibrate(Integer.parseInt(rest)));
                case "DEV_CANCEL_VIBRATE":
                    return boolResult(deviceEngine.cancelVibration());
                default:
                    break;
            }
        } catch (Throwable t) {
            return "ERR " + sanitize(t.getClass().getSimpleName() + ": " + t.getMessage());
        }

        String[] parts = line.split("\\s+");

        try {
            switch (cmd) {
                case "PING":
                    return "OK PONG";

                case "TOUCH_DOWN":
                    requireArgs(parts, 5);
                    return boolResult(touchEngine.touchDown(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4])));

                case "TOUCH_MOVE":
                    requireArgs(parts, 5);
                    return boolResult(touchEngine.touchMove(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4])));

                case "TOUCH_UP":
                    requireArgs(parts, 5);
                    return boolResult(touchEngine.touchUp(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4])));

                case "CLICK":
                    requireArgs(parts, 5);
                    return boolResult(touchEngine.click(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4])));

                case "LONG_CLICK":
                    requireArgs(parts, 6);
                    return boolResult(touchEngine.longClick(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4]), parseInt(parts[5])));

                case "SWIPE":
                    requireArgs(parts, 8);
                    return boolResult(touchEngine.swipe(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4]),
                            parseInt(parts[5]), parseInt(parts[6]), parseInt(parts[7])));

                case "SWIPE2":
                    requireArgs(parts, 8);
                    return boolResult(touchEngine.swipe2(
                            parseInt(parts[1]), parseInt(parts[2]),
                            parseInt(parts[3]), parseInt(parts[4]),
                            parseInt(parts[5]), parseInt(parts[6]), parseInt(parts[7])));

                case "HOME":
                    return boolResult(keyEngine.home(parts.length > 1 ? parseInt(parts[1]) : 0));

                case "BACK":
                    return boolResult(keyEngine.back(parts.length > 1 ? parseInt(parts[1]) : 0));

                case "RECENTS":
                    return boolResult(keyEngine.recents(parts.length > 1 ? parseInt(parts[1]) : 0));

                case "VOLUME_UP":
                    return boolResult(keyEngine.volumeUp(parts.length > 1 ? parseInt(parts[1]) : 0));

                case "VOLUME_DOWN":
                    return boolResult(keyEngine.volumeDown(parts.length > 1 ? parseInt(parts[1]) : 0));

                case "CAMERA":
                    return boolResult(keyEngine.camera());

                case "KEY_ACTION":
                    requireArgs(parts, 3);
                    return boolResult(keyEngine.keyAction(parseInt(parts[1]), parseInt(parts[2])));

                case "KEY_DOWN":
                    requireArgs(parts, 3);
                    return boolResult(keyEngine.keyActionDown(parseInt(parts[1]), parseInt(parts[2])));

                case "KEY_UP":
                    requireArgs(parts, 3);
                    return boolResult(keyEngine.keyActionUp(parseInt(parts[1]), parseInt(parts[2])));

                case "POWER_DIALOG":
                    return "OK " + sanitize(systemActionEngine.powerDialog());

                case "NOTIFICATIONS":
                    return "OK " + sanitize(systemActionEngine.notifications());

                case "QUICK_SETTINGS":
                    return "OK " + sanitize(systemActionEngine.quickSettings());

                case "COLLAPSE_PANELS":
                    return "OK " + sanitize(systemActionEngine.collapsePanels());

                case "RESET": {
                    int released = (parts.length > 1)
                            ? touchEngine.releaseAll(parseInt(parts[1]))
                            : touchEngine.releaseAllDisplays();
                    return "OK " + released;
                }

                default:
                    return "ERR UNKNOWN_CMD " + sanitize(cmd);
            }
        } catch (Throwable t) {
            return "ERR " + sanitize(t.getClass().getSimpleName() + ": " + t.getMessage());
        }
    }

    private static void requireArgs(String[] parts, int expected) {
        if (parts.length < expected) {
            throw new IllegalArgumentException("参数数量不足，需要 " + (expected - 1) + " 个参数");
        }
    }

    private static int parseInt(String s) {
        return Integer.parseInt(s);
    }

    private static String boolResult(boolean ok) {
        return ok ? "OK" : "ERR ACTION_FAILED";
    }

    private static String sanitize(String s) {
        if (s == null) {
            return "";
        }
        return s.replace('\r', ' ').replace('\n', ' ');
    }
}
