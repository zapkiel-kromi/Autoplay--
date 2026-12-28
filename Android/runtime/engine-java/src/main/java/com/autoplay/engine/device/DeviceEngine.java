package com.autoplay.engine.device;

import android.os.Build;
import android.os.IBinder;
import android.os.SystemClock;
import android.view.KeyEvent;

import com.autoplay.engine.input.KeyEngine;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.FileReader;
import java.io.InputStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.TimeUnit;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Android 设备信息与系统控制引擎（适配 app_process shell/root 环境）。
 *
 * 完整实现 AutoGo device 模块的 17 个静态属性与 32 个核心方法。
 */
public final class DeviceEngine {

    private static final int STREAM_MUSIC = 3;
    private static final int STREAM_ALARM = 4;
    private static final int STREAM_NOTIFICATION = 5;

    private static final int POWER_MODE_OFF = 0;
    private static final int POWER_MODE_NORMAL = 2;

    private static final Pattern MAC_PATTERN = Pattern.compile(
            "([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}"
    );
    private static final Pattern NOTIF_RECORD_PATTERN = Pattern.compile(
            "NotificationRecord\\([^\\n]*?pkg=([^\\s]+)\\s+user=[^\\s]+\\s+id=(-?\\d+)\\s+tag=([^\\s]+)"
    );
    private static final Pattern PARCEL_QUOTE_PATTERN = Pattern.compile("'([^']*)'");

    private final KeyEngine keyEngine;
    private volatile Object audioService;
    private volatile Object powerService;
    private volatile Object windowService;
    private volatile IBinder cachedDisplayToken;
    private volatile Class<?> cachedDisplayControlClass;

    public DeviceEngine(KeyEngine keyEngine) {
        this.keyEngine = keyEngine;
    }

    // ==================== 1. 静态设备信息（17 个字段） ====================

    public JSONObject getDeviceInfo() throws Exception {
        JSONObject j = new JSONObject();
        String cpuAbi = "";
        if (Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0) {
            cpuAbi = safeStr(Build.SUPPORTED_ABIS[0]);
        }
        if (cpuAbi.isEmpty()) {
            cpuAbi = getSystemProp("ro.product.cpu.abi");
        }

        String serial = getSystemProp("ro.serialno");
        if (serial.isEmpty() || "unknown".equalsIgnoreCase(serial)) {
            try {
                if (Build.VERSION.SDK_INT >= 26) {
                    String s = Build.getSerial();
                    if (!isEmpty(s) && !"unknown".equalsIgnoreCase(s)) {
                        serial = s;
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        if (serial.isEmpty()) {
            @SuppressWarnings("deprecation")
            String legacy = Build.SERIAL;
            serial = safeStr(legacy);
        }

        j.put("CpuAbi", cpuAbi);
        j.put("BuildId", safeStr(Build.ID));
        j.put("Broad", safeStr(Build.BOARD));
        j.put("Board", safeStr(Build.BOARD));
        j.put("Brand", safeStr(Build.BRAND));
        j.put("Device", safeStr(Build.DEVICE));
        j.put("Model", safeStr(Build.MODEL));
        j.put("Product", safeStr(Build.PRODUCT));
        j.put("Bootloader", safeStr(Build.BOOTLOADER));
        j.put("Hardware", safeStr(Build.HARDWARE));
        j.put("Fingerprint", safeStr(Build.FINGERPRINT));
        j.put("Serial", serial);
        j.put("SdkInt", Build.VERSION.SDK_INT);
        j.put("Incremental", safeStr(Build.VERSION.INCREMENTAL));
        j.put("Release", safeStr(Build.VERSION.RELEASE));
        j.put("BaseOS", Build.VERSION.SDK_INT >= 23 ? safeStr(Build.VERSION.BASE_OS) : "");
        j.put("SecurityPatch", Build.VERSION.SDK_INT >= 23 ? safeStr(Build.VERSION.SECURITY_PATCH) : "");
        j.put("Codename", safeStr(Build.VERSION.CODENAME));
        return j;
    }

    // ==================== 2. 屏幕信息 ====================

    /**
     * 获取指定屏幕分辨率信息：width, height, dpi, rotation (0/90/180/270)
     */
    public JSONObject getDisplayInfo(int displayId) throws Exception {
        int width = 0, height = 0, dpi = 0, rotation = 0;

        // 优先走 DisplayManagerGlobal.getInstance().getDisplayInfo(displayId)（全版本 + 支持虚拟屏）
        try {
            Class<?> dmgClass = Class.forName("android.hardware.display.DisplayManagerGlobal");
            Method getInst = dmgClass.getDeclaredMethod("getInstance");
            getInst.setAccessible(true);
            Object dmg = getInst.invoke(null);
            if (dmg != null) {
                Method getInfo = dmgClass.getMethod("getDisplayInfo", int.class);
                getInfo.setAccessible(true);
                Object info = getInfo.invoke(dmg, displayId);
                if (info != null) {
                    width = getIntField(info, "logicalWidth", 0);
                    height = getIntField(info, "logicalHeight", 0);
                    dpi = getIntField(info, "logicalDensityDpi", 0);
                    int rotEnum = getIntField(info, "rotation", 0);
                    rotation = (rotEnum >= 0 && rotEnum <= 3) ? (rotEnum * 90) : rotEnum;
                }
            }
        } catch (Throwable ignored) {
        }

        // 主屏兜底 wm size / wm density
        if ((width <= 0 || height <= 0) && displayId == 0) {
            CmdResult r = execCmd("wm", "size");
            if (r.exitCode == 0) {
                Matcher m = Pattern.compile("(?:Override|Physical) size:\\s*(\\d+)x(\\d+)").matcher(r.output);
                while (m.find()) {
                    width = parseIntSafe(m.group(1), width);
                    height = parseIntSafe(m.group(2), height);
                }
            }
        }
        if (dpi <= 0 && displayId == 0) {
            CmdResult r = execCmd("wm", "density");
            if (r.exitCode == 0) {
                Matcher m = Pattern.compile("(?:Override|Physical) density:\\s*(\\d+)").matcher(r.output);
                while (m.find()) {
                    dpi = parseIntSafe(m.group(1), dpi);
                }
            }
        }

        JSONObject j = new JSONObject();
        j.put("width", width);
        j.put("height", height);
        j.put("dpi", dpi);
        j.put("rotation", rotation);
        return j;
    }

    // ==================== 3. 标识与网络（IMEI / AndroidId / MAC / IP） ====================

    public String getImei() {
        // 1. 尝试通过 service call iphonesubinfo 1 解析（部分真机 shell 可用）
        try {
            CmdResult r = execCmd("service", "call", "iphonesubinfo", "1");
            if (r.exitCode == 0 && !r.output.isEmpty() && !r.output.contains("Exception") && !r.output.contains("SecurityException")) {
                String parsed = parseServiceCallString(r.output);
                if (parsed.matches("\\d{14,17}")) {
                    return parsed;
                }
            }
        } catch (Throwable ignored) {
        }

        // 2. 尝试读取常见基带系统属性
        String[] props = {"ro.ril.oem.imei", "persist.radio.imei", "gsm.imei", "ro.gsm.imei"};
        for (String p : props) {
            String val = getSystemProp(p);
            if (!val.isEmpty() && !"unknown".equalsIgnoreCase(val)) {
                return val;
            }
        }
        return "";
    }

    public String getAndroidId() {
        CmdResult r = execCmd("settings", "get", "secure", "android_id");
        if (r.exitCode == 0) {
            String s = r.output.trim();
            if (!s.isEmpty() && !"null".equalsIgnoreCase(s)) {
                return s;
            }
        }
        return "";
    }

    /** 获取 WIFI 网卡 (wlan0) MAC 地址 */
    public String getWifiMac() {
        String mac = readInterfaceMac("wlan0");
        if (!mac.isEmpty()) return mac;

        mac = readInterfaceMac("wlan1");
        if (!mac.isEmpty()) return mac;

        // 回退 dumpsys wifi
        CmdResult r = execCmd("dumpsys", "wifi");
        if (r.exitCode == 0) {
            Matcher m = Pattern.compile("(?:MAC|macAddress|mMacAddress)[:=]\\s*(([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2})").matcher(r.output);
            while (m.find()) {
                String candidate = m.group(1);
                if (isValidMac(candidate)) {
                    return candidate.toLowerCase(Locale.ROOT);
                }
            }
        }
        return "";
    }

    /** 获取以太网网卡 (eth0 等) MAC 地址 */
    public String getWlanMac() {
        String[] ethNames = {"eth0", "eth1", "enp0s3", "usb0"};
        for (String name : ethNames) {
            String mac = readInterfaceMac(name);
            if (!mac.isEmpty()) return mac;
        }
        // 遍历其他非 lo/wlan 网卡
        try {
            Enumeration<NetworkInterface> nis = NetworkInterface.getNetworkInterfaces();
            if (nis != null) {
                for (NetworkInterface ni : Collections.list(nis)) {
                    String n = ni.getName();
                    if (n == null || "lo".equals(n) || n.startsWith("wlan") || n.startsWith("dummy")) {
                        continue;
                    }
                    String mac = formatMacBytes(ni.getHardwareAddress());
                    if (!mac.isEmpty()) {
                        return mac;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        // 最后兜底返回 wlan0（部分纯无线设备没有 eth0）
        return readInterfaceMac("wlan0");
    }

    /** 获取设备局域网 IPv4 地址 */
    public String getIp() {
        String fallbackIp = "";
        try {
            Enumeration<NetworkInterface> nis = NetworkInterface.getNetworkInterfaces();
            if (nis != null) {
                for (NetworkInterface ni : Collections.list(nis)) {
                    if (!ni.isUp() || ni.isLoopback()) {
                        continue;
                    }
                    String ifName = ni.getName() == null ? "" : ni.getName();
                    Enumeration<InetAddress> addrs = ni.getInetAddresses();
                    while (addrs.hasMoreElements()) {
                        InetAddress addr = addrs.nextElement();
                        if (addr instanceof Inet4Address && !addr.isLoopbackAddress() && !addr.isLinkLocalAddress()) {
                            String ip = addr.getHostAddress();
                            if (ip == null || ip.startsWith("127.")) continue;
                            if (ifName.startsWith("wlan") || ifName.startsWith("eth")) {
                                return ip;
                            }
                            if (fallbackIp.isEmpty()) {
                                fallbackIp = ip;
                            }
                        }
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return fallbackIp;
    }

    // ==================== 4. 通知栏消息列表 ====================

    public JSONArray getNotifications() throws Exception {
        JSONArray result = new JSONArray();
        CmdResult r = execCmd("dumpsys", "notification", "--noredact");
        if (r.exitCode != 0 || r.output.isEmpty()) {
            r = execCmd("dumpsys", "notification");
        }
        if (r.exitCode != 0 || r.output.isEmpty()) {
            return result;
        }

        String[] lines = r.output.split("\\r?\\n");
        JSONObject current = null;
        boolean inNotificationList = false;

        for (String rawLine : lines) {
            String trimmed = rawLine.trim();
            if (trimmed.startsWith("Notification List:")) {
                inNotificationList = true;
                continue;
            }
            if (!inNotificationList) {
                continue;
            }
            if (trimmed.startsWith("Snoozed notifications:") || trimmed.startsWith("Ranking Config:") || trimmed.startsWith("Notification listeners:")) {
                break;
            }

            Matcher recM = NOTIF_RECORD_PATTERN.matcher(trimmed);
            if (recM.find()) {
                current = new JSONObject();
                String pkg = recM.group(1);
                String id = recM.group(2);
                String tag = recM.group(3);
                if ("null".equals(tag)) tag = "";
                current.put("Id", id);
                current.put("PackageName", pkg);
                current.put("Tag", tag);
                current.put("Title", "");
                current.put("Text", "");
                result.put(current);
                continue;
            }

            if (current != null) {
                if (trimmed.startsWith("android.title=")) {
                    String title = extractExtraValue(trimmed.substring("android.title=".length()));
                    if (!title.isEmpty()) current.put("Title", title);
                } else if (trimmed.startsWith("android.text=")) {
                    String text = extractExtraValue(trimmed.substring("android.text=".length()));
                    if (!text.isEmpty()) current.put("Text", text);
                } else if (trimmed.startsWith("android.bigText=") && current.optString("Text", "").isEmpty()) {
                    String text = extractExtraValue(trimmed.substring("android.bigText=".length()));
                    if (!text.isEmpty()) current.put("Text", text);
                }
            }
        }
        return result;
    }

    // ==================== 5. 亮度与音量 ====================

    public int getBrightness() {
        CmdResult r = execCmd("settings", "get", "system", "screen_brightness");
        if (r.exitCode == 0) {
            int v = parseIntSafe(r.output.trim(), -1);
            if (v >= 0) return v;
        }
        String sysVal = readFirstLine("/sys/class/leds/lcd-backlight/brightness");
        return parseIntSafe(sysVal, 0);
    }

    public int getBrightnessMode() {
        CmdResult r = execCmd("settings", "get", "system", "screen_brightness_mode");
        if (r.exitCode == 0) {
            return parseIntSafe(r.output.trim(), 0);
        }
        return 0;
    }

    public int getMusicVolume()        { return getStreamVolume(STREAM_MUSIC); }
    public int getNotificationVolume() { return getStreamVolume(STREAM_NOTIFICATION); }
    public int getAlarmVolume()        { return getStreamVolume(STREAM_ALARM); }

    public int getMusicMaxVolume()        { return getStreamMaxVolume(STREAM_MUSIC); }
    public int getNotificationMaxVolume() { return getStreamMaxVolume(STREAM_NOTIFICATION); }
    public int getAlarmMaxVolume()        { return getStreamMaxVolume(STREAM_ALARM); }

    public boolean setMusicVolume(int volume)        { return setStreamVolume(STREAM_MUSIC, volume); }
    public boolean setNotificationVolume(int volume) { return setStreamVolume(STREAM_NOTIFICATION, volume); }
    public boolean setAlarmVolume(int volume)        { return setStreamVolume(STREAM_ALARM, volume); }

    private int getStreamVolume(int streamType) {
        try {
            Object svc = getAudioService();
            if (svc != null) {
                Method m = svc.getClass().getMethod("getStreamVolume", int.class);
                m.setAccessible(true);
                Object res = m.invoke(svc, streamType);
                if (res instanceof Integer) return (Integer) res;
            }
        } catch (Throwable ignored) {
        }
        CmdResult r = execCmd("cmd", "media_session", "volume", "--stream", String.valueOf(streamType), "--get");
        if (r.exitCode == 0) {
            Matcher m = Pattern.compile("volume is (\\d+)").matcher(r.output);
            if (m.find()) return parseIntSafe(m.group(1), 0);
        }
        return 0;
    }

    private int getStreamMaxVolume(int streamType) {
        try {
            Object svc = getAudioService();
            if (svc != null) {
                Method m = svc.getClass().getMethod("getStreamMaxVolume", int.class);
                m.setAccessible(true);
                Object res = m.invoke(svc, streamType);
                if (res instanceof Integer) return (Integer) res;
            }
        } catch (Throwable ignored) {
        }
        CmdResult r = execCmd("cmd", "media_session", "volume", "--stream", String.valueOf(streamType), "--get");
        if (r.exitCode == 0) {
            Matcher m = Pattern.compile("range is \\d+\\.\\.(\\d+)").matcher(r.output);
            if (m.find()) return parseIntSafe(m.group(1), 15);
        }
        return 15;
    }

    private boolean setStreamVolume(int streamType, int volume) {
        int maxVol = getStreamMaxVolume(streamType);
        int safeVol = Math.max(0, Math.min(maxVol > 0 ? maxVol : 15, volume));

        try {
            Object svc = getAudioService();
            if (svc != null) {
                // 适配不同 Android 版本的 setStreamVolume 参数签名（4 参或 5 参）
                for (Method m : svc.getClass().getMethods()) {
                    if (!"setStreamVolume".equals(m.getName())) continue;
                    Class<?>[] pts = m.getParameterTypes();
                    if (pts.length == 4 && pts[0] == int.class && pts[1] == int.class && pts[2] == int.class && pts[3] == String.class) {
                        m.setAccessible(true);
                        m.invoke(svc, streamType, safeVol, 0, "com.android.shell");
                        return true;
                    }
                    if (pts.length == 5 && pts[0] == int.class && pts[1] == int.class && pts[2] == int.class && pts[3] == String.class) {
                        m.setAccessible(true);
                        m.invoke(svc, streamType, safeVol, 0, "com.android.shell", null);
                        return true;
                    }
                }
            }
        } catch (Throwable ignored) {
        }

        CmdResult r = execCmd("cmd", "media_session", "volume", "--stream", String.valueOf(streamType), "--set", String.valueOf(safeVol));
        return r.exitCode == 0 && !r.output.contains("Error");
    }

    // ==================== 6. 电池读写与模拟 ====================

    public int getBattery() {
        CmdResult r = execCmd("dumpsys", "battery");
        if (r.exitCode == 0) {
            Matcher m = Pattern.compile("\\blevel:\\s*(\\d+)").matcher(r.output);
            if (m.find()) return parseIntSafe(m.group(1), 0);
        }
        String cap = readFirstLine("/sys/class/power_supply/battery/capacity");
        return parseIntSafe(cap, 0);
    }

    public int getBatteryStatus() {
        CmdResult r = execCmd("dumpsys", "battery");
        if (r.exitCode == 0) {
            Matcher m = Pattern.compile("\\bstatus:\\s*(\\d+)").matcher(r.output);
            if (m.find()) return parseIntSafe(m.group(1), 1);
        }
        return 1;
    }

    public boolean setBatteryStatus(int status) {
        CmdResult r = execCmd("dumpsys", "battery", "set", "status", String.valueOf(status));
        return r.exitCode == 0;
    }

    public boolean setBatteryLevel(int level) {
        int safe = Math.max(0, Math.min(100, level));
        CmdResult r = execCmd("dumpsys", "battery", "set", "level", String.valueOf(safe));
        return r.exitCode == 0;
    }

    public boolean resetBattery() {
        CmdResult r = execCmd("dumpsys", "battery", "reset");
        return r.exitCode == 0;
    }

    // ==================== 7. 内存信息（单位 KB） ====================

    public long getTotalMem() {
        return readMemInfoKb("MemTotal:");
    }

    public long getAvailMem() {
        long avail = readMemInfoKb("MemAvailable:");
        if (avail > 0) return avail;
        long free = readMemInfoKb("MemFree:");
        long buffers = readMemInfoKb("Buffers:");
        long cached = readMemInfoKb("Cached:");
        return free + buffers + cached;
    }

    // ==================== 8. 屏幕电源、锁屏状态、唤醒、常亮与重启 ====================

    public boolean isScreenOn() {
        try {
            Object pm = getPowerService();
            if (pm != null) {
                Method m = pm.getClass().getMethod("isInteractive");
                m.setAccessible(true);
                Object res = m.invoke(pm);
                if (res instanceof Boolean) return (Boolean) res;
            }
        } catch (Throwable ignored) {
        }
        CmdResult r = execCmd("dumpsys", "power");
        if (r.exitCode == 0) {
            if (r.output.contains("mWakefulness=Awake") || r.output.contains("Display Power: state=ON")) {
                return true;
            }
            if (r.output.contains("mWakefulness=Asleep") || r.output.contains("Display Power: state=OFF")) {
                return false;
            }
        }
        return true;
    }

    public boolean isScreenUnlock() {
        try {
            Object wm = getWindowService();
            if (wm != null) {
                Method m = wm.getClass().getMethod("isKeyguardLocked");
                m.setAccessible(true);
                Object res = m.invoke(wm);
                if (res instanceof Boolean) return !((Boolean) res);
            }
        } catch (Throwable ignored) {
        }
        CmdResult r = execCmd("dumpsys", "window");
        if (r.exitCode == 0) {
            if (r.output.contains("mShowingLockscreen=true")
                    || r.output.contains("isStatusBarKeyguard=true")
                    || r.output.contains("mDreamingLockscreen=true")) {
                return false;
            }
        }
        return true;
    }

    /**
     * 设置屏幕物理电源模式（熄屏挂机：关闭物理屏幕背光但不锁屏、不影响脚本运行）。
     * 通过反射 SurfaceControl.setDisplayPowerMode 实现，兼容 Android 7 ~ 16。
     */
    public boolean setDisplayPower(boolean on) {
        int mode = on ? POWER_MODE_NORMAL : POWER_MODE_OFF;
        try {
            IBinder token = getBuiltInDisplayToken();
            if (token != null) {
                Class<?> scClass = Class.forName("android.view.SurfaceControl");
                Method setMode = scClass.getMethod("setDisplayPowerMode", IBinder.class, int.class);
                setMode.setAccessible(true);
                setMode.invoke(null, token, mode);
                return true;
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    public boolean wakeUp() {
        // 先确保物理背光恢复，再发唤醒信号
        setDisplayPower(true);
        try {
            Object pm = getPowerService();
            if (pm != null) {
                long now = SystemClock.uptimeMillis();
                // 适配 Android 9+ wakeUp(long, int, String, String) 及旧版 wakeUp(long, String, String)
                for (Method m : pm.getClass().getMethods()) {
                    if (!"wakeUp".equals(m.getName())) continue;
                    Class<?>[] pts = m.getParameterTypes();
                    if (pts.length == 4 && pts[0] == long.class && pts[1] == int.class && pts[2] == String.class && pts[3] == String.class) {
                        m.setAccessible(true);
                        m.invoke(pm, now, 0, "autoplay.wakeup", "com.android.shell");
                        return true;
                    }
                    if (pts.length == 3 && pts[0] == long.class && pts[1] == String.class && pts[2] == String.class) {
                        m.setAccessible(true);
                        m.invoke(pm, now, "autoplay.wakeup", "com.android.shell");
                        return true;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return keyEngine.keyAction(KeyEvent.KEYCODE_WAKEUP, 0);
    }

    public boolean keepScreenOn() {
        wakeUp();
        CmdResult r1 = execCmd("svc", "power", "stayon", "true");
        CmdResult r2 = execCmd("settings", "put", "system", "screen_off_timeout", "2147483647");
        return r1.exitCode == 0 || r2.exitCode == 0;
    }

    public boolean reboot() {
        CmdResult r = execCmd("svc", "power", "reboot");
        if (r.exitCode == 0) return true;
        r = execCmd("reboot");
        return r.exitCode == 0;
    }

    // ==================== 9. 震动控制 ====================

    public boolean vibrate(int ms) {
        if (ms <= 0) return true;
        String msStr = String.valueOf(ms);

        // 1. Android 12+ cmd vibrator_manager synced oneshot <ms>
        CmdResult r = execCmd("cmd", "vibrator_manager", "synced", "oneshot", msStr);
        if (r.exitCode == 0 && !r.output.contains("Error") && !r.output.contains("Unknown")) {
            return true;
        }
        // 2. Android 8~11 cmd vibrator vibrate <ms>
        r = execCmd("cmd", "vibrator", "vibrate", msStr);
        if (r.exitCode == 0 && !r.output.contains("Error") && !r.output.contains("Unknown")) {
            return true;
        }
        // 3. 老 Root 设备 sysfs 节点兜底
        return writeTextFile("/sys/class/timed_output/vibrator/enable", msStr);
    }

    public boolean cancelVibration() {
        CmdResult r = execCmd("cmd", "vibrator_manager", "cancel");
        if (r.exitCode == 0 && !r.output.contains("Error") && !r.output.contains("Unknown")) {
            return true;
        }
        r = execCmd("cmd", "vibrator", "cancel");
        if (r.exitCode == 0 && !r.output.contains("Error") && !r.output.contains("Unknown")) {
            return true;
        }
        return writeTextFile("/sys/class/timed_output/vibrator/enable", "0");
    }

    // ==================== 内部工具方法 ====================

    private IBinder getBuiltInDisplayToken() {
        if (cachedDisplayToken != null) {
            return cachedDisplayToken;
        }
        synchronized (this) {
            if (cachedDisplayToken != null) {
                return cachedDisplayToken;
            }

            // 1. Android 14+ (API 34+): 只加载一次 services.jar 与 libandroid_servers.so，避免二次 ClassLoader 冲突
            if (Build.VERSION.SDK_INT >= 34) {
                try {
                    Class<?> dcClass = cachedDisplayControlClass;
                    if (dcClass == null) {
                        Class<?> clfClass = Class.forName("com.android.internal.os.ClassLoaderFactory");
                        Method createCl = clfClass.getDeclaredMethod(
                                "createClassLoader",
                                String.class, String.class, String.class, ClassLoader.class,
                                int.class, boolean.class, String.class
                        );
                        createCl.setAccessible(true);
                        ClassLoader cl = (ClassLoader) createCl.invoke(
                                null,
                                "/system/framework/services.jar",
                                null, null,
                                ClassLoader.getSystemClassLoader(),
                                0, true, null
                        );
                        dcClass = cl.loadClass("com.android.server.display.DisplayControl");

                        try {
                            Method loadLib = Runtime.class.getDeclaredMethod("loadLibrary0", Class.class, String.class);
                            loadLib.setAccessible(true);
                            loadLib.invoke(Runtime.getRuntime(), dcClass, "android_servers");
                        } catch (NoSuchMethodException e) {
                            Method loadLib = Runtime.class.getDeclaredMethod("loadLibrary0", ClassLoader.class, String.class);
                            loadLib.setAccessible(true);
                            loadLib.invoke(Runtime.getRuntime(), cl, "android_servers");
                        }
                        cachedDisplayControlClass = dcClass;
                    }

                    Method getIds = dcClass.getMethod("getPhysicalDisplayIds");
                    getIds.setAccessible(true);
                    long[] ids = (long[]) getIds.invoke(null);
                    if (ids != null && ids.length > 0) {
                        Method getTok = dcClass.getMethod("getPhysicalDisplayToken", long.class);
                        getTok.setAccessible(true);
                        IBinder tok = (IBinder) getTok.invoke(null, ids[0]);
                        if (tok != null) {
                            cachedDisplayToken = tok;
                            return tok;
                        }
                    }
                } catch (Throwable ignored) {
                }
            }

            // 2. Android 10~13: SurfaceControl.getPhysicalDisplayIds / getInternalDisplayToken
            try {
                Class<?> scClass = Class.forName("android.view.SurfaceControl");
                try {
                    Method getIds = scClass.getMethod("getPhysicalDisplayIds");
                    long[] ids = (long[]) getIds.invoke(null);
                    if (ids != null && ids.length > 0) {
                        Method getTok = scClass.getMethod("getPhysicalDisplayToken", long.class);
                        IBinder tok = (IBinder) getTok.invoke(null, ids[0]);
                        if (tok != null) {
                            cachedDisplayToken = tok;
                            return tok;
                        }
                    }
                } catch (Throwable ignored) {
                }

                try {
                    Method getInternal = scClass.getMethod("getInternalDisplayToken");
                    IBinder tok = (IBinder) getInternal.invoke(null);
                    if (tok != null) {
                        cachedDisplayToken = tok;
                        return tok;
                    }
                } catch (Throwable ignored) {
                }

                // 3. Android 7~9: SurfaceControl.getBuiltInDisplay(0)
                try {
                    Method getBuiltIn = scClass.getMethod("getBuiltInDisplay", int.class);
                    IBinder tok = (IBinder) getBuiltIn.invoke(null, 0);
                    if (tok != null) {
                        cachedDisplayToken = tok;
                        return tok;
                    }
                } catch (Throwable ignored) {
                }
            } catch (Throwable ignored) {
            }
            return null;
        }
    }

    private String readInterfaceMac(String ifName) {
        // 1. Java NetworkInterface
        try {
            NetworkInterface ni = NetworkInterface.getByName(ifName);
            if (ni != null) {
                String mac = formatMacBytes(ni.getHardwareAddress());
                if (!mac.isEmpty()) return mac;
            }
        } catch (Throwable ignored) {
        }
        // 2. /sys/class/net/<if>/address
        String sysMac = readFirstLine("/sys/class/net/" + ifName + "/address").trim();
        if (isValidMac(sysMac)) {
            return sysMac.toLowerCase(Locale.ROOT);
        }
        // 3. ip link show <if>
        CmdResult r = execCmd("ip", "link", "show", ifName);
        if (r.exitCode == 0) {
            Matcher m = Pattern.compile("link/ether\\s+(([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2})").matcher(r.output);
            if (m.find() && isValidMac(m.group(1))) {
                return m.group(1).toLowerCase(Locale.ROOT);
            }
        }
        return "";
    }

    private static String formatMacBytes(byte[] mac) {
        if (mac == null || mac.length != 6) return "";
        StringBuilder sb = new StringBuilder(17);
        for (int i = 0; i < 6; i++) {
            if (i > 0) sb.append(':');
            sb.append(String.format(Locale.ROOT, "%02x", mac[i] & 0xFF));
        }
        String res = sb.toString();
        return isValidMac(res) ? res : "";
    }

    private static boolean isValidMac(String mac) {
        if (isEmpty(mac)) return false;
        String s = mac.trim().toLowerCase(Locale.ROOT);
        if (!MAC_PATTERN.matcher(s).matches()) return false;
        return !"00:00:00:00:00:00".equals(s) && !"02:00:00:00:00:00".equals(s);
    }

    private static long readMemInfoKb(String prefix) {
        try (BufferedReader br = new BufferedReader(new FileReader("/proc/meminfo"))) {
            String line;
            while ((line = br.readLine()) != null) {
                if (line.startsWith(prefix)) {
                    String[] parts = line.trim().split("\\s+");
                    if (parts.length >= 2) {
                        return Long.parseLong(parts[1]);
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return 0L;
    }

    private static String extractExtraValue(String raw) {
        String s = raw == null ? "" : raw.trim();
        // 形如: String (欢迎使用) 或 SpannableString (123) 或 CharSequence (abc)
        int lp = s.indexOf('(');
        int rp = s.lastIndexOf(')');
        if (lp >= 0 && rp > lp) {
            return s.substring(lp + 1, rp);
        }
        if ("null".equals(s)) return "";
        return s;
    }

    private static String parseServiceCallString(String out) {
        StringBuilder sb = new StringBuilder();
        Matcher m = PARCEL_QUOTE_PATTERN.matcher(out);
        while (m.find()) {
            String seg = m.group(1);
            for (int i = 0; i < seg.length(); i++) {
                char c = seg.charAt(i);
                if (c != '.' && c >= 0x20 && c < 0x7f) {
                    sb.append(c);
                }
            }
        }
        return sb.toString().trim();
    }

    private static String getSystemProp(String key) {
        try {
            Class<?> sp = Class.forName("android.os.SystemProperties");
            Method get = sp.getMethod("get", String.class, String.class);
            Object val = get.invoke(null, key, "");
            return val == null ? "" : val.toString().trim();
        } catch (Throwable ignored) {
            CmdResult r = execCmd("getprop", key);
            return r.exitCode == 0 ? r.output.trim() : "";
        }
    }

    private Object getAudioService() throws Exception {
        if (audioService != null) return audioService;
        IBinder b = getSystemServiceBinder("audio");
        if (b == null) return null;
        Class<?> stub = Class.forName("android.media.IAudioService$Stub");
        Method asI = stub.getDeclaredMethod("asInterface", IBinder.class);
        asI.setAccessible(true);
        audioService = asI.invoke(null, b);
        return audioService;
    }

    private Object getPowerService() throws Exception {
        if (powerService != null) return powerService;
        IBinder b = getSystemServiceBinder("power");
        if (b == null) return null;
        Class<?> stub = Class.forName("android.os.IPowerManager$Stub");
        Method asI = stub.getDeclaredMethod("asInterface", IBinder.class);
        asI.setAccessible(true);
        powerService = asI.invoke(null, b);
        return powerService;
    }

    private Object getWindowService() throws Exception {
        if (windowService != null) return windowService;
        IBinder b = getSystemServiceBinder("window");
        if (b == null) return null;
        Class<?> stub = Class.forName("android.view.IWindowManager$Stub");
        Method asI = stub.getDeclaredMethod("asInterface", IBinder.class);
        asI.setAccessible(true);
        windowService = asI.invoke(null, b);
        return windowService;
    }

    private static IBinder getSystemServiceBinder(String name) throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Method getService = sm.getDeclaredMethod("getService", String.class);
        getService.setAccessible(true);
        return (IBinder) getService.invoke(null, name);
    }

    private static int getIntField(Object obj, String fieldName, int def) {
        try {
            Field f = obj.getClass().getField(fieldName);
            f.setAccessible(true);
            return f.getInt(obj);
        } catch (Throwable ignored) {
            return def;
        }
    }

    private static String readFirstLine(String path) {
        File f = new File(path);
        if (!f.exists() || !f.canRead()) return "";
        try (BufferedReader br = new BufferedReader(new FileReader(f))) {
            String line = br.readLine();
            return line == null ? "" : line.trim();
        } catch (Throwable ignored) {
            return "";
        }
    }

    private static boolean writeTextFile(String path, String content) {
        File f = new File(path);
        if (!f.exists() || !f.canWrite()) return false;
        try (FileOutputStream fos = new FileOutputStream(f)) {
            fos.write(content.getBytes(StandardCharsets.UTF_8));
            fos.flush();
            return true;
        } catch (Throwable ignored) {
            return false;
        }
    }

    private static String safeStr(String s) {
        return s == null ? "" : s;
    }

    private static boolean isEmpty(String s) {
        return s == null || s.trim().isEmpty();
    }

    private static int parseIntSafe(String s, int def) {
        if (isEmpty(s)) return def;
        try {
            return Integer.parseInt(s.trim());
        } catch (NumberFormatException e) {
            return def;
        }
    }

    private static CmdResult execCmd(String... cmd) {
        Process process = null;
        final ByteArrayOutputStream outBuf = new ByteArrayOutputStream();
        try {
            ProcessBuilder pb = new ProcessBuilder(cmd);
            pb.redirectErrorStream(true);
            process = pb.start();
            try { process.getOutputStream().close(); } catch (Throwable ignored) {}

            final InputStream procIn = process.getInputStream();
            Thread reader = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        byte[] buf = new byte[8192];
                        int n;
                        while ((n = procIn.read(buf)) != -1) {
                            outBuf.write(buf, 0, n);
                        }
                    } catch (Throwable ignored) {
                    } finally {
                        try { procIn.close(); } catch (Throwable ignored) {}
                    }
                }
            }, "autoplay-dev-reader");
            reader.start();

            int code;
            if (Build.VERSION.SDK_INT >= 26) {
                boolean finished = process.waitFor(10000L, TimeUnit.MILLISECONDS);
                if (!finished) {
                    process.destroyForcibly();
                    try { reader.join(1000); } catch (InterruptedException ignored) {}
                    return new CmdResult(-1, "timeout");
                }
                code = process.exitValue();
            } else {
                code = process.waitFor();
            }
            try { reader.join(3000); } catch (InterruptedException ignored) {}
            return new CmdResult(code, new String(outBuf.toByteArray(), StandardCharsets.UTF_8));
        } catch (Throwable t) {
            return new CmdResult(-1, t.getMessage());
        } finally {
            if (process != null) {
                try { process.destroy(); } catch (Throwable ignored) {}
            }
        }
    }

    private static final class CmdResult {
        final int exitCode;
        final String output;

        CmdResult(int exitCode, String output) {
            this.exitCode = exitCode;
            this.output = output == null ? "" : output;
        }
    }
}
