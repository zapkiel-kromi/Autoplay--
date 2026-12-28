package com.autoplay.engine.app;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.drawable.Drawable;
import android.net.Uri;
import android.os.Build;
import android.util.Base64;
import android.webkit.MimeTypeMap;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Enumeration;
import java.util.Iterator;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.TimeUnit;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;

/**
 * Android 应用管理与 Intent 交互引擎（免 Root，适用于 app_process shell/root 环境）。
 *
 * 完整覆盖 AutoGo app 模块全部 26 个 API：
 *  CurrentPackage, CurrentActivity, Launch, SelfPackage, GetList, GetName, GetIcon,
 *  GetVersion, OpenSetting, ViewFile, EditFile, Uninstall, Install(apk/xapk), IsInstalled,
 *  Clear, ForceStop, Disable, Enable, EnableAccessibility, DisableAccessibility,
 *  IgnoreBattOpt, GetBrowserPackage, OpenUrl, StartActivity, SendBroadcast, StartService
 */
public final class AppEngine {

    private static final Pattern TOP_RESUMED_PATTERN = Pattern.compile(
            "topResumedActivity=ActivityRecord\\{[^}]*\\s([a-zA-Z0-9._]+)/([a-zA-Z0-9._$]+)"
    );
    private static final Pattern RESUMED_ACTIVITY_PATTERN = Pattern.compile(
            "(?:mResumedActivity|ResumedActivity):?\\s*ActivityRecord\\{[^}]*\\s([a-zA-Z0-9._]+)/([a-zA-Z0-9._$]+)"
    );
    private static final Pattern CURRENT_FOCUS_PATTERN = Pattern.compile(
            "mCurrentFocus=Window\\{[^}]*\\s([a-zA-Z0-9._]+)/([a-zA-Z0-9._$]+)\\}"
    );
    private static final Pattern SESSION_ID_PATTERN = Pattern.compile("\\[(\\d+)\\]");

    private volatile Context systemContext;
    private volatile PackageManager packageManager;

    public AppEngine() {
    }

    // ==================== 前台页面与自身信息 ====================

    public String currentPackage() {
        String[] comp = resolveTopComponent();
        return comp[0];
    }

    public String currentActivity() {
        String[] comp = resolveTopComponent();
        return comp[1];
    }

    public String selfPackage() {
        String envPkg = System.getenv("AUTOPLAY_SELF_PACKAGE");
        if (envPkg != null && !envPkg.trim().isEmpty()) {
            return envPkg.trim();
        }
        try {
            Class<?> atClass = Class.forName("android.app.ActivityThread");
            Method currentPkg = atClass.getMethod("currentPackageName");
            Object res = currentPkg.invoke(null);
            if (res instanceof String && !((String) res).isEmpty() && !"android".equals(res)) {
                return (String) res;
            }
        } catch (Throwable ignored) {
        }
        return "com.android.shell";
    }

    // ==================== 应用启动与列表查询 ====================

    public boolean launch(String packageOrComponent, int displayId) {
        if (packageOrComponent == null || packageOrComponent.trim().isEmpty()) {
            return false;
        }
        String target = packageOrComponent.trim();
        String component = null;

        if (target.contains("/")) {
            component = target;
        } else {
            component = resolveLauncherComponent(target);
            if (component == null) {
                // 回退 monkey 启动（不依赖 displayId 时有效）
                if (displayId <= 0) {
                    CmdResult r = execCmd("monkey", "-p", target, "-c", "android.intent.category.LAUNCHER", "1");
                    return r.exitCode == 0 && !r.output.contains("No activities found");
                }
                return false;
            }
        }

        List<String> cmd = new ArrayList<>();
        cmd.add("am");
        cmd.add("start");
        if (displayId > 0) {
            cmd.add("--display");
            cmd.add(String.valueOf(displayId));
        }
        cmd.add("-a");
        cmd.add(Intent.ACTION_MAIN);
        cmd.add("-c");
        cmd.add(Intent.CATEGORY_LAUNCHER);
        cmd.add("-f");
        cmd.add(String.valueOf(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED));
        cmd.add("-n");
        cmd.add(component);

        CmdResult r = execCmd(cmd);
        return r.exitCode == 0 && !r.output.contains("Error:") && !r.output.contains("Exception");
    }

    public JSONArray getList(boolean includeSystemApps) {
        JSONArray result = new JSONArray();
        PackageManager pm = getPackageManager();
        if (pm != null) {
            try {
                List<PackageInfo> pkgs = pm.getInstalledPackages(0);
                if (pkgs != null && !pkgs.isEmpty()) {
                    for (PackageInfo pi : pkgs) {
                        if (pi == null || pi.packageName == null) {
                            continue;
                        }
                        if (!includeSystemApps && pi.applicationInfo != null) {
                            int flags = pi.applicationInfo.flags;
                            boolean isSys = (flags & (ApplicationInfo.FLAG_SYSTEM | ApplicationInfo.FLAG_UPDATED_SYSTEM_APP)) != 0;
                            if (isSys) {
                                continue;
                            }
                        }
                        result.put(pi.packageName);
                    }
                    return result;
                }
            } catch (Throwable ignored) {
            }
        }

        // 回退 pm list packages
        CmdResult r = includeSystemApps
                ? execCmd("pm", "list", "packages")
                : execCmd("pm", "list", "packages", "-3");
        if (r.exitCode == 0) {
            String[] lines = r.output.split("\\r?\\n");
            for (String line : lines) {
                String trimmed = line.trim();
                if (trimmed.startsWith("package:")) {
                    result.put(trimmed.substring("package:".length()).trim());
                }
            }
        }
        return result;
    }

    public String getName(String packageName) {
        if (isEmpty(packageName)) {
            return "";
        }
        PackageManager pm = getPackageManager();
        if (pm == null) {
            return "";
        }
        try {
            ApplicationInfo ai = pm.getApplicationInfo(packageName.trim(), 0);
            CharSequence label = pm.getApplicationLabel(ai);
            return label == null ? "" : label.toString();
        } catch (Throwable ignored) {
            return "";
        }
    }

    /**
     * 获取应用图标的 PNG Base64 编码字符串（找不到时返回空字符串）
     */
    public String getIconBase64(String packageName) {
        if (isEmpty(packageName)) {
            return "";
        }
        PackageManager pm = getPackageManager();
        if (pm == null) {
            return "";
        }
        Bitmap bitmap = null;
        try {
            Drawable drawable = pm.getApplicationIcon(packageName.trim());
            if (drawable == null) {
                return "";
            }
            int w = drawable.getIntrinsicWidth();
            int h = drawable.getIntrinsicHeight();
            if (w <= 0 || h <= 0) {
                w = 192;
                h = 192;
            }
            // 防止超大 Vector/Adaptive 图标导致异常 OOM
            if (w > 512) w = 512;
            if (h > 512) h = 512;

            bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(bitmap);
            drawable.setBounds(0, 0, canvas.getWidth(), canvas.getHeight());
            drawable.draw(canvas);

            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, baos)) {
                return "";
            }
            return Base64.encodeToString(baos.toByteArray(), Base64.NO_WRAP);
        } catch (Throwable ignored) {
            return "";
        } finally {
            if (bitmap != null && !bitmap.isRecycled()) {
                bitmap.recycle();
            }
        }
    }

    public String getVersion(String packageName) {
        if (isEmpty(packageName)) {
            return "";
        }
        PackageManager pm = getPackageManager();
        if (pm == null) {
            return "";
        }
        try {
            PackageInfo pi = pm.getPackageInfo(packageName.trim(), 0);
            if (pi.versionName != null && !pi.versionName.isEmpty()) {
                return pi.versionName;
            }
            if (Build.VERSION.SDK_INT >= 28) {
                return String.valueOf(pi.getLongVersionCode());
            }
            return String.valueOf(pi.versionCode);
        } catch (Throwable ignored) {
            return "";
        }
    }

    public boolean isInstalled(String packageName) {
        if (isEmpty(packageName)) {
            return false;
        }
        String pkg = packageName.trim();
        PackageManager pm = getPackageManager();
        if (pm != null) {
            try {
                pm.getPackageInfo(pkg, 0);
                return true;
            } catch (PackageManager.NameNotFoundException e) {
                return false;
            } catch (Throwable ignored) {
            }
        }
        CmdResult r = execCmd("pm", "path", pkg);
        return r.exitCode == 0 && r.output.contains("package:");
    }

    // ==================== 文件、设置页、网址与浏览器 ====================

    public boolean openSetting(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        CmdResult r = execCmd(
                "am", "start",
                "-a", "android.settings.APPLICATION_DETAILS_SETTINGS",
                "-d", "package:" + packageName.trim(),
                "-f", String.valueOf(Intent.FLAG_ACTIVITY_NEW_TASK)
        );
        return r.exitCode == 0 && !r.output.contains("Error:");
    }

    public boolean viewFile(String path) {
        return openFileWithAction(Intent.ACTION_VIEW, path);
    }

    public boolean editFile(String path) {
        return openFileWithAction(Intent.ACTION_EDIT, path);
    }

    public String getBrowserPackage() {
        PackageManager pm = getPackageManager();
        if (pm == null) {
            return "";
        }
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse("https://www.example.com"));
            intent.addCategory(Intent.CATEGORY_BROWSABLE);

            ResolveInfo def = pm.resolveActivity(intent, PackageManager.MATCH_DEFAULT_ONLY);
            if (def != null && def.activityInfo != null
                    && !isEmpty(def.activityInfo.packageName)
                    && !"android".equals(def.activityInfo.packageName)) {
                return def.activityInfo.packageName;
            }

            int flags = Build.VERSION.SDK_INT >= 23 ? PackageManager.MATCH_ALL : 0;
            List<ResolveInfo> list = pm.queryIntentActivities(intent, flags);
            if (list != null) {
                for (ResolveInfo ri : list) {
                    if (ri != null && ri.activityInfo != null
                            && !isEmpty(ri.activityInfo.packageName)
                            && !"android".equals(ri.activityInfo.packageName)) {
                        return ri.activityInfo.packageName;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return "";
    }

    public boolean openUrl(String url) {
        if (isEmpty(url)) {
            return false;
        }
        String targetUrl = url.trim();
        if (!targetUrl.contains("://")) {
            targetUrl = "https://" + targetUrl;
        }
        List<String> cmd = new ArrayList<>();
        cmd.add("am");
        cmd.add("start");
        cmd.add("-a");
        cmd.add(Intent.ACTION_VIEW);
        cmd.add("-d");
        cmd.add(targetUrl);
        cmd.add("-f");
        cmd.add(String.valueOf(Intent.FLAG_ACTIVITY_NEW_TASK));

        String browserPkg = getBrowserPackage();
        if (!isEmpty(browserPkg)) {
            cmd.add("-p");
            cmd.add(browserPkg);
        }
        CmdResult r = execCmd(cmd);
        return r.exitCode == 0 && !r.output.contains("Error:");
    }

    // ==================== 安装、卸载、清理、启停与系统权限 ====================

    public boolean uninstall(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        CmdResult r = execCmdWithTimeout(60000L, "pm", "uninstall", packageName.trim());
        return r.exitCode == 0 && r.output.contains("Success");
    }

    /**
     * 安装应用：支持 .apk 与 .xapk（含多 Split APK 会话安装 + OBB 释放）
     */
    public boolean install(String path) {
        if (isEmpty(path)) {
            return false;
        }
        File file = new File(path.trim());
        if (!file.exists() || !file.isFile()) {
            return false;
        }
        String lower = file.getName().toLowerCase(Locale.ROOT);
        if (lower.endsWith(".xapk") || lower.endsWith(".apks") || lower.endsWith(".zip")) {
            return installXapk(file);
        }
        return installSingleApk(file);
    }

    public boolean clear(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        CmdResult r = execCmd("pm", "clear", packageName.trim());
        return r.exitCode == 0 && r.output.contains("Success");
    }

    public boolean forceStop(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        CmdResult r = execCmd("am", "force-stop", packageName.trim());
        return r.exitCode == 0;
    }

    public boolean disable(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        String pkg = packageName.trim();
        CmdResult r = execCmd("pm", "disable-user", "--user", "0", pkg);
        if (r.exitCode == 0 && !r.output.contains("Exception")) {
            return true;
        }
        r = execCmd("pm", "disable", pkg);
        return r.exitCode == 0 && !r.output.contains("Exception");
    }

    public boolean enable(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        String pkg = packageName.trim();
        CmdResult r = execCmd("pm", "enable", "--user", "0", pkg);
        if (r.exitCode == 0 && !r.output.contains("Exception")) {
            return true;
        }
        r = execCmd("pm", "enable", pkg);
        return r.exitCode == 0 && !r.output.contains("Exception");
    }

    public boolean enableAccessibility(String packageOrService) {
        if (isEmpty(packageOrService)) {
            return false;
        }
        List<String> services = resolveAccessibilityServices(packageOrService.trim());
        if (services.isEmpty()) {
            return false;
        }

        Set<String> enabled = readEnabledAccessibilityServices();
        enabled.addAll(services);
        String joined = joinStrings(enabled, ":");

        CmdResult r1 = execCmd("settings", "put", "secure", "enabled_accessibility_services", joined);
        CmdResult r2 = execCmd("settings", "put", "secure", "accessibility_enabled", "1");
        return r1.exitCode == 0 && r2.exitCode == 0;
    }

    public boolean disableAccessibility(String packageOrService) {
        if (isEmpty(packageOrService)) {
            return false;
        }
        String target = packageOrService.trim();
        ComponentName targetComp = target.contains("/") ? ComponentName.unflattenFromString(target) : null;
        Set<String> enabled = readEnabledAccessibilityServices();

        Iterator<String> it = enabled.iterator();
        while (it.hasNext()) {
            String item = it.next();
            if (target.contains("/")) {
                ComponentName itemComp = ComponentName.unflattenFromString(item);
                if (item.equals(target) || (targetComp != null && targetComp.equals(itemComp))) {
                    it.remove();
                }
            } else {
                if (item.startsWith(target + "/")) {
                    it.remove();
                }
            }
        }

        if (enabled.isEmpty()) {
            CmdResult r1 = execCmd("settings", "delete", "secure", "enabled_accessibility_services");
            CmdResult r2 = execCmd("settings", "put", "secure", "accessibility_enabled", "0");
            return r1.exitCode == 0 && r2.exitCode == 0;
        } else {
            String joined = joinStrings(enabled, ":");
            CmdResult r1 = execCmd("settings", "put", "secure", "enabled_accessibility_services", joined);
            return r1.exitCode == 0;
        }
    }

    public boolean ignoreBattOpt(String packageName) {
        if (!isValidPackageName(packageName)) {
            return false;
        }
        CmdResult r = execCmd("dumpsys", "deviceidle", "whitelist", "+" + packageName.trim());
        return r.exitCode == 0 && !r.output.contains("Bad") && !r.output.contains("Unknown");
    }

    // ==================== 进阶 Intent 交互 ====================

    public boolean startActivity(String optionsJson) throws Exception {
        JSONObject opt = parseOptions(optionsJson);
        List<String> cmd = new ArrayList<>();
        cmd.add("am");
        cmd.add("start");
        int displayId = optIntAlias(opt, "DisplayId", "displayId", 0);
        if (displayId > 0) {
            cmd.add("--display");
            cmd.add(String.valueOf(displayId));
        }
        appendIntentArgs(cmd, opt, true);
        CmdResult r = execCmd(cmd);
        return r.exitCode == 0 && !r.output.contains("Error:") && !r.output.contains("Exception");
    }

    public boolean sendBroadcast(String optionsJson) throws Exception {
        JSONObject opt = parseOptions(optionsJson);
        List<String> cmd = new ArrayList<>();
        cmd.add("am");
        cmd.add("broadcast");
        appendIntentArgs(cmd, opt, false);
        CmdResult r = execCmd(cmd);
        return r.exitCode == 0 && !r.output.contains("Error:") && !r.output.contains("Exception");
    }

    public boolean startService(String optionsJson) throws Exception {
        JSONObject opt = parseOptions(optionsJson);
        List<String> cmd = new ArrayList<>();
        cmd.add("am");
        boolean foreground = opt.optBoolean("Foreground", opt.optBoolean("foreground", false));
        cmd.add(foreground && Build.VERSION.SDK_INT >= 26 ? "start-foreground-service" : "startservice");
        appendIntentArgs(cmd, opt, false);
        CmdResult r = execCmd(cmd);
        return r.exitCode == 0 && !r.output.contains("Error:") && !r.output.contains("Exception");
    }

    // ==================== 内部实现细节 ====================

    private boolean openFileWithAction(String action, String path) {
        if (isEmpty(path)) {
            return false;
        }
        String trimmed = path.trim();
        // 使用 Uri.fromFile 自动完成中文/空格路径的 RFC 2396 编码，避免非法 URI
        String uriStr = (trimmed.startsWith("file://") || trimmed.startsWith("content://"))
                ? trimmed
                : Uri.fromFile(new File(trimmed)).toString();
        String mime = guessMimeType(trimmed);

        List<String> cmd = new ArrayList<>();
        cmd.add("am");
        cmd.add("start");
        cmd.add("-a");
        cmd.add(action);
        cmd.add("-d");
        cmd.add(uriStr);
        cmd.add("-t");
        cmd.add(mime);
        cmd.add("-f");
        cmd.add(String.valueOf(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION));
        CmdResult r = execCmd(cmd);
        return r.exitCode == 0 && !r.output.contains("Error:");
    }

    private boolean installSingleApk(File apkFile) {
        // 使用流式 stdin 喂给 pm install -S <size>，彻底规避 Android 10+ system_server 无权读 /sdcard 路径的问题
        long size = apkFile.length();
        try (FileInputStream fis = new FileInputStream(apkFile)) {
            CmdResult r = execCmdWithInput(fis, 120000L, "pm", "install", "-r", "-g", "-S", String.valueOf(size));
            if (r.exitCode == 0 && r.output.contains("Success")) {
                return true;
            }
        } catch (Throwable ignored) {
        }
        // 回退直接传路径
        CmdResult r = execCmdWithTimeout(120000L, "pm", "install", "-r", "-g", apkFile.getAbsolutePath());
        return r.exitCode == 0 && r.output.contains("Success");
    }

    private boolean installXapk(File xapkFile) {
        String sessionId = null;
        try (ZipFile zip = new ZipFile(xapkFile)) {
            List<ZipEntry> apkEntries = new ArrayList<>();
            List<ZipEntry> obbEntries = new ArrayList<>();

            Enumeration<? extends ZipEntry> entries = zip.entries();
            while (entries.hasMoreElements()) {
                ZipEntry entry = entries.nextElement();
                if (entry.isDirectory()) {
                    continue;
                }
                String name = entry.getName();
                String lower = name.toLowerCase(Locale.ROOT);
                if (lower.endsWith(".apk")) {
                    apkEntries.add(entry);
                } else if (lower.endsWith(".obb") && lower.contains("android/obb/")) {
                    obbEntries.add(entry);
                }
            }

            if (apkEntries.isEmpty()) {
                return false;
            }

            // 1. 创建安装会话
            CmdResult createRes = execCmd("pm", "install-create", "-r", "-g");
            if (createRes.exitCode != 0) {
                return false;
            }
            Matcher m = SESSION_ID_PATTERN.matcher(createRes.output);
            if (!m.find()) {
                return false;
            }
            sessionId = m.group(1);

            // 2. 逐个流式写入 APK 分包（含安全 split 名称，防止路径穿越）
            int splitIdx = 0;
            for (ZipEntry apk : apkEntries) {
                long size = apk.getSize();
                byte[] buffered = null;
                if (size < 0) {
                    // 某些压缩工具未在头里写入未压缩大小，需先读入内存获知精确字节数
                    buffered = readStreamBytes(zip.getInputStream(apk));
                    size = buffered.length;
                }
                String safeSplitName = "split_" + (splitIdx++) + ".apk";
                InputStream in = (buffered != null)
                        ? new java.io.ByteArrayInputStream(buffered)
                        : zip.getInputStream(apk);
                try {
                    CmdResult wr = execCmdWithInput(in, 120000L, "pm", "install-write", "-S", String.valueOf(size), sessionId, safeSplitName, "-");
                    if (wr.exitCode != 0 || !wr.output.contains("Success")) {
                        abandonSession(sessionId);
                        return false;
                    }
                } finally {
                    try { in.close(); } catch (Throwable ignored) {}
                }
            }

            // 3. 提交安装会话
            CmdResult commitRes = execCmdWithTimeout(120000L, "pm", "install-commit", sessionId);
            if (commitRes.exitCode != 0 || !commitRes.output.contains("Success")) {
                abandonSession(sessionId);
                return false;
            }
            sessionId = null;

            // 4. 若含 OBB 数据包，释放到 /sdcard/Android/obb/（防止 Zip Slip 路径穿越）
            for (ZipEntry obb : obbEntries) {
                String rel = obb.getName();
                int idx = rel.toLowerCase(Locale.ROOT).indexOf("android/obb/");
                if (idx < 0) continue;
                String subPath = rel.substring(idx);
                if (subPath.contains("..")) continue;
                File dest = new File("/sdcard/" + subPath);
                File parent = dest.getParentFile();
                if (parent != null && !parent.exists()) {
                    parent.mkdirs();
                }
                try (InputStream in = zip.getInputStream(obb);
                     FileOutputStream fos = new FileOutputStream(dest)) {
                    copyStream(in, fos);
                } catch (Throwable ignored) {
                }
            }
            return true;
        } catch (Throwable t) {
            if (sessionId != null) {
                abandonSession(sessionId);
            }
            return false;
        }
    }

    private void abandonSession(String sessionId) {
        try {
            execCmd("pm", "install-abandon", sessionId);
        } catch (Throwable ignored) {
        }
    }

    private void appendIntentArgs(List<String> cmd, JSONObject opt, boolean isActivity) throws Exception {
        String action = optStrAlias(opt, "Action", "action");
        if (!isEmpty(action)) {
            if (!action.contains(".")) {
                action = "android.intent.action." + action;
            }
            cmd.add("-a");
            cmd.add(action);
        }

        String data = optStrAlias(opt, "Data", "data");
        if (!isEmpty(data)) {
            cmd.add("-d");
            cmd.add(data);
        }

        String type = optStrAlias(opt, "Type", "type");
        if (!isEmpty(type)) {
            cmd.add("-t");
            cmd.add(type);
        }

        JSONArray categories = optArrayAlias(opt, "Category", "category");
        if (categories != null) {
            for (int i = 0; i < categories.length(); i++) {
                String cat = categories.optString(i, "").trim();
                if (!cat.isEmpty()) {
                    if (!cat.contains(".")) {
                        cat = "android.intent.category." + cat;
                    }
                    cmd.add("-c");
                    cmd.add(cat);
                }
            }
        }

        String pkg = optStrAlias(opt, "PackageName", "packageName");
        String cls = optStrAlias(opt, "ClassName", "className");
        if (!isEmpty(pkg)) {
            if (pkg.contains("/")) {
                cmd.add("-n");
                cmd.add(pkg);
            } else if (!isEmpty(cls)) {
                cmd.add("-n");
                cmd.add(pkg + "/" + cls);
            } else {
                cmd.add("-p");
                cmd.add(pkg);
            }
        }

        // 解析 Flags 字符串数组（通过反射 Intent.FLAG_* 字段转成整型掩码）
        int flagsMask = 0;
        boolean hasFlags = false;
        JSONArray flags = optArrayAlias(opt, "Flags", "flags");
        if (flags != null && flags.length() > 0) {
            for (int i = 0; i < flags.length(); i++) {
                String fName = flags.optString(i, "").trim();
                if (!fName.isEmpty()) {
                    flagsMask |= resolveIntentFlag(fName);
                    hasFlags = true;
                }
            }
        }
        // am start 从非 Activity 上下文启动时自动确保有 FLAG_ACTIVITY_NEW_TASK
        if (isActivity && (flagsMask & Intent.FLAG_ACTIVITY_NEW_TASK) == 0) {
            flagsMask |= Intent.FLAG_ACTIVITY_NEW_TASK;
            hasFlags = true;
        }
        if (hasFlags && flagsMask != 0) {
            cmd.add("-f");
            cmd.add(String.valueOf(flagsMask));
        }

        // 解析 Extras 键值对
        JSONObject extras = optObjAlias(opt, "Extras", "extras");
        if (extras != null) {
            Iterator<String> keys = extras.keys();
            while (keys.hasNext()) {
                String k = keys.next();
                if (extras.isNull(k)) {
                    continue;
                }
                Object val = extras.get(k);
                if (val instanceof Boolean) {
                    cmd.add("--ez");
                    cmd.add(k);
                    cmd.add(String.valueOf(val));
                } else if (val instanceof Integer) {
                    cmd.add("--ei");
                    cmd.add(k);
                    cmd.add(String.valueOf(val));
                } else if (val instanceof Long) {
                    cmd.add("--el");
                    cmd.add(k);
                    cmd.add(String.valueOf(val));
                } else if (val instanceof Double || val instanceof Float) {
                    cmd.add("--ef");
                    cmd.add(k);
                    cmd.add(String.valueOf(val));
                } else {
                    cmd.add("--es");
                    cmd.add(k);
                    cmd.add(String.valueOf(val));
                }
            }
        }
    }

    private static int resolveIntentFlag(String flagName) {
        // 支持直接传数字或十六进制
        try {
            if (flagName.startsWith("0x") || flagName.startsWith("0X")) {
                return (int) Long.parseLong(flagName.substring(2), 16);
            }
            if (flagName.matches("-?\\d+")) {
                return Integer.parseInt(flagName);
            }
        } catch (NumberFormatException ignored) {
        }

        String candidate = flagName.startsWith("FLAG_") ? flagName : ("FLAG_" + flagName);
        try {
            Field f = Intent.class.getField(candidate);
            return f.getInt(null);
        } catch (Throwable ignored) {
            return 0;
        }
    }

    private String[] resolveTopComponent() {
        // 1. 优先通过 dumpsys activity activities 匹配唯一顶层 topResumedActivity，其次 mResumedActivity
        CmdResult r = execCmd("dumpsys", "activity", "activities");
        if (r.exitCode == 0 && !r.output.isEmpty()) {
            Matcher top = TOP_RESUMED_PATTERN.matcher(r.output);
            if (top.find()) {
                return normalizeComponent(top.group(1), top.group(2));
            }
            Matcher resumed = RESUMED_ACTIVITY_PATTERN.matcher(r.output);
            if (resumed.find()) {
                return normalizeComponent(resumed.group(1), resumed.group(2));
            }
        }

        // 2. 回退 dumpsys window windows 的 mCurrentFocus
        CmdResult w = execCmd("dumpsys", "window", "windows");
        if (w.exitCode == 0 && !w.output.isEmpty()) {
            Matcher m = CURRENT_FOCUS_PATTERN.matcher(w.output);
            if (m.find()) {
                return normalizeComponent(m.group(1), m.group(2));
            }
        }

        return new String[]{"", ""};
    }

    private static String[] normalizeComponent(String pkg, String cls) {
        if (pkg == null) pkg = "";
        if (cls == null) cls = "";
        if (cls.startsWith(".")) {
            cls = pkg + cls;
        }
        return new String[]{pkg, cls};
    }

    private String resolveLauncherComponent(String packageName) {
        PackageManager pm = getPackageManager();
        if (pm != null) {
            try {
                Intent launch = pm.getLaunchIntentForPackage(packageName);
                if (launch != null && launch.getComponent() != null) {
                    ComponentName cn = launch.getComponent();
                    return cn.getPackageName() + "/" + cn.getClassName();
                }
            } catch (Throwable ignored) {
            }
        }
        // 回退 cmd package resolve-activity --brief
        CmdResult r = execCmd("cmd", "package", "resolve-activity", "--brief", packageName);
        if (r.exitCode == 0) {
            String[] lines = r.output.split("\\r?\\n");
            for (int i = lines.length - 1; i >= 0; i--) {
                String line = lines[i].trim();
                if (line.contains("/") && !line.contains(" ")) {
                    return line;
                }
            }
        }
        return null;
    }

    private List<String> resolveAccessibilityServices(String packageOrService) {
        List<String> list = new ArrayList<>();
        if (packageOrService.contains("/")) {
            list.add(packageOrService);
            return list;
        }
        PackageManager pm = getPackageManager();
        if (pm != null) {
            try {
                Intent intent = new Intent("android.accessibilityservice.AccessibilityService");
                intent.setPackage(packageOrService);
                int flags = Build.VERSION.SDK_INT >= 24 ? PackageManager.MATCH_DISABLED_COMPONENTS : 0;
                List<ResolveInfo> resolved = pm.queryIntentServices(intent, flags);
                if (resolved != null) {
                    for (ResolveInfo ri : resolved) {
                        if (ri != null && ri.serviceInfo != null) {
                            ServiceInfo si = ri.serviceInfo;
                            list.add(si.packageName + "/" + si.name);
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        return list;
    }

    private Set<String> readEnabledAccessibilityServices() {
        Set<String> set = new LinkedHashSet<>();
        CmdResult r = execCmd("settings", "get", "secure", "enabled_accessibility_services");
        if (r.exitCode == 0) {
            String val = r.output.trim();
            if (!val.isEmpty() && !"null".equalsIgnoreCase(val)) {
                String[] items = val.split(":");
                for (String item : items) {
                    String s = item.trim();
                    if (!s.isEmpty() && !"null".equalsIgnoreCase(s)) {
                        set.add(s);
                    }
                }
            }
        }
        return set;
    }

    private PackageManager getPackageManager() {
        if (packageManager != null) {
            return packageManager;
        }
        synchronized (this) {
            if (packageManager != null) {
                return packageManager;
            }
            try {
                Context ctx = getSystemContext();
                if (ctx != null) {
                    packageManager = ctx.getPackageManager();
                }
            } catch (Throwable ignored) {
            }
            return packageManager;
        }
    }

    private Context getSystemContext() {
        if (systemContext != null) {
            return systemContext;
        }
        try {
            Class<?> atClass = Class.forName("android.app.ActivityThread");
            Method currentAt = atClass.getMethod("currentActivityThread");
            Object at = currentAt.invoke(null);
            if (at == null) {
                Method sysMain = atClass.getMethod("systemMain");
                at = sysMain.invoke(null);
            }
            if (at != null) {
                Method getSysCtx = atClass.getMethod("getSystemContext");
                systemContext = (Context) getSysCtx.invoke(at);
            }
        } catch (Throwable ignored) {
        }
        return systemContext;
    }

    private static String guessMimeType(String path) {
        int dot = path.lastIndexOf('.');
        if (dot >= 0 && dot < path.length() - 1) {
            String ext = path.substring(dot + 1).toLowerCase(Locale.ROOT);
            String mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
            if (!isEmpty(mime)) {
                return mime;
            }
            switch (ext) {
                case "txt": case "log": case "md": case "lua": return "text/plain";
                case "json": return "application/json";
                case "jpg": case "jpeg": return "image/jpeg";
                case "png": return "image/png";
                case "mp4": return "video/mp4";
                case "mp3": return "audio/mpeg";
                case "pdf": return "application/pdf";
                case "apk": return "application/vnd.android.package-archive";
                default: break;
            }
        }
        return "*/*";
    }

    private static JSONObject parseOptions(String json) throws Exception {
        if (json == null || json.trim().isEmpty()) {
            return new JSONObject();
        }
        return new JSONObject(json);
    }

    private static String optStrAlias(JSONObject j, String k1, String k2) {
        if (j.has(k1) && !j.isNull(k1)) return j.optString(k1, "");
        if (j.has(k2) && !j.isNull(k2)) return j.optString(k2, "");
        return "";
    }

    private static int optIntAlias(JSONObject j, String k1, String k2, int def) {
        if (j.has(k1) && !j.isNull(k1)) return j.optInt(k1, def);
        if (j.has(k2) && !j.isNull(k2)) return j.optInt(k2, def);
        return def;
    }

    private static JSONArray optArrayAlias(JSONObject j, String k1, String k2) {
        if (j.has(k1) && !j.isNull(k1)) return j.optJSONArray(k1);
        if (j.has(k2) && !j.isNull(k2)) return j.optJSONArray(k2);
        return null;
    }

    private static JSONObject optObjAlias(JSONObject j, String k1, String k2) {
        if (j.has(k1) && !j.isNull(k1)) return j.optJSONObject(k1);
        if (j.has(k2) && !j.isNull(k2)) return j.optJSONObject(k2);
        return null;
    }

    private static String joinStrings(Set<String> items, String sep) {
        StringBuilder sb = new StringBuilder();
        for (String s : items) {
            if (sb.length() > 0) sb.append(sep);
            sb.append(s);
        }
        return sb.toString();
    }

    private static boolean isEmpty(String s) {
        return s == null || s.trim().isEmpty();
    }

    private static boolean isValidPackageName(String pkg) {
        if (isEmpty(pkg)) {
            return false;
        }
        String s = pkg.trim();
        if (s.startsWith("-")) {
            return false;
        }
        for (int i = 0; i < s.length(); i++) {
            if (Character.isWhitespace(s.charAt(i))) {
                return false;
            }
        }
        return true;
    }

    private static CmdResult execCmd(String... args) {
        return execCmdWithInput(null, 15000L, args);
    }

    private static CmdResult execCmd(List<String> cmd) {
        return execCmdWithInput(null, 15000L, cmd.toArray(new String[0]));
    }

    private static CmdResult execCmdWithTimeout(long timeoutMs, String... args) {
        return execCmdWithInput(null, timeoutMs, args);
    }

    private static CmdResult execCmdWithInput(final InputStream stdinData, long timeoutMs, String... cmd) {
        Process process = null;
        Thread writer = null;
        Thread reader = null;
        final ByteArrayOutputStream outBuf = new ByteArrayOutputStream();
        try {
            ProcessBuilder pb = new ProcessBuilder(cmd);
            pb.redirectErrorStream(true);
            process = pb.start();

            if (stdinData != null) {
                final OutputStream os = process.getOutputStream();
                writer = new Thread(new Runnable() {
                    @Override
                    public void run() {
                        try {
                            copyStream(stdinData, os);
                            os.flush();
                        } catch (Throwable ignored) {
                        } finally {
                            try { os.close(); } catch (Throwable ignored) {}
                        }
                    }
                }, "autoplay-cmd-writer");
                writer.start();
            } else {
                try {
                    process.getOutputStream().close();
                } catch (Throwable ignored) {
                }
            }

            // 后台并发排空 stdout：既防 64KB 管道写满死锁，又能让主线程 waitFor(timeout) 真正生效
            final InputStream procIn = process.getInputStream();
            reader = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        copyStream(procIn, outBuf);
                    } catch (Throwable ignored) {
                    } finally {
                        try { procIn.close(); } catch (Throwable ignored) {}
                    }
                }
            }, "autoplay-cmd-reader");
            reader.start();

            int code;
            if (Build.VERSION.SDK_INT >= 26 && timeoutMs > 0) {
                boolean finished = process.waitFor(timeoutMs, TimeUnit.MILLISECONDS);
                if (!finished) {
                    process.destroyForcibly();
                    try { reader.join(1000); } catch (InterruptedException ignored) {}
                    return new CmdResult(-1, "Exception: Command timeout after " + timeoutMs + "ms");
                }
                code = process.exitValue();
            } else {
                code = process.waitFor();
            }

            if (writer != null) {
                try { writer.join(5000); } catch (InterruptedException ignored) {}
            }
            try { reader.join(5000); } catch (InterruptedException ignored) {}

            return new CmdResult(code, new String(outBuf.toByteArray(), StandardCharsets.UTF_8));
        } catch (Throwable t) {
            return new CmdResult(-1, "Exception: " + t.getMessage());
        } finally {
            if (process != null) {
                try { process.destroy(); } catch (Throwable ignored) {}
            }
        }
    }

    private static void copyStream(InputStream in, OutputStream out) throws Exception {
        byte[] buf = new byte[16384];
        int n;
        while ((n = in.read(buf)) != -1) {
            out.write(buf, 0, n);
        }
    }

    private static byte[] readStreamBytes(InputStream in) throws Exception {
        ByteArrayOutputStream baos = new ByteArrayOutputStream();
        copyStream(in, baos);
        return baos.toByteArray();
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
