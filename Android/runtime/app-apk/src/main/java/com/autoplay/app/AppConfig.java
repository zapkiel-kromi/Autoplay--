package com.autoplay.app;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.os.Bundle;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

/**
 * 读取打包阶段写入 AndroidManifest.xml (<meta-data>) 与 assets/autoplay_config.json 的应用配置与行为开关。
 */
public final class AppConfig {

    public static final String META_AUTORUN = "com.autoplay.AUTORUN";
    public static final String META_RECORD_LOG = "com.autoplay.RECORD_LOG";
    public static final String META_SHOW_FLOATING_BALL = "com.autoplay.SHOW_FLOATING_BALL";
    public static final String META_ACTIVATION_WAITING_TEXT = "com.autoplay.ACTIVATION_WAITING_TEXT";

    private static final String PREF_NAME = "autoplay_host_prefs";
    private static final String KEY_RECORD_LOG_INIT = "record_log_initialized";
    private static final String KEY_RECORD_LOG = "record_log_enabled";
    private static final String KEY_AUTORUN = "autorun_enabled";

    public final String appName;
    public final String packageName;
    public final boolean defaultAutoRun;
    public final boolean defaultRecordLog;
    public final boolean showFloatingBall;
    public final String activationWaitingText;

    private AppConfig(
            String appName,
            String packageName,
            boolean defaultAutoRun,
            boolean defaultRecordLog,
            boolean showFloatingBall,
            String activationWaitingText
    ) {
        this.appName = appName;
        this.packageName = packageName;
        this.defaultAutoRun = defaultAutoRun;
        this.defaultRecordLog = defaultRecordLog;
        this.showFloatingBall = showFloatingBall;
        this.activationWaitingText = activationWaitingText;
    }

    public static AppConfig load(Context ctx) {
        String pkg = ctx.getPackageName();
        String label = pkg;
        boolean autoRun = false;
        boolean recordLog = false;
        boolean showBall = true;
        String waitingText = "等待激活";

        try {
            PackageManager pm = ctx.getPackageManager();
            ApplicationInfo ai = pm.getApplicationInfo(pkg, PackageManager.GET_META_DATA);
            CharSequence cs = pm.getApplicationLabel(ai);
            if (cs != null && cs.length() > 0) {
                label = cs.toString();
            }
            Bundle meta = ai.metaData;
            if (meta != null) {
                autoRun = meta.getBoolean(META_AUTORUN, autoRun);
                recordLog = meta.getBoolean(META_RECORD_LOG, recordLog);
                showBall = meta.getBoolean(META_SHOW_FLOATING_BALL, showBall);
                String wt = meta.getString(META_ACTIVATION_WAITING_TEXT);
                if (wt != null && !wt.trim().isEmpty()) {
                    waitingText = wt.trim();
                }
            }
        } catch (Throwable ignored) {
        }

        // 同时兼容 assets/autoplay_config.json（作为兜底或扩展配置）
        try {
            InputStream is = ctx.getAssets().open("autoplay_config.json");
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            byte[] buf = new byte[2048];
            int n;
            while ((n = is.read(buf)) != -1) {
                baos.write(buf, 0, n);
            }
            is.close();
            JSONObject obj = new JSONObject(new String(baos.toByteArray(), StandardCharsets.UTF_8));
            if (obj.has("autoRun")) autoRun = obj.optBoolean("autoRun", autoRun);
            if (obj.has("recordLog")) recordLog = obj.optBoolean("recordLog", recordLog);
            if (obj.has("showFloatingBall")) showBall = obj.optBoolean("showFloatingBall", showBall);
            String wt = obj.optString("activationWaitingText", "");
            if (!wt.trim().isEmpty()) waitingText = wt.trim();
        } catch (Throwable ignored) {
        }

        // 不显示悬浮球时自动开启运行脚本（与 AutoGo 行为一致，避免无界面入口）
        if (!showBall) {
            autoRun = true;
        }

        SharedPreferences sp = ctx.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE);
        if (!sp.getBoolean(KEY_RECORD_LOG_INIT, false)) {
            sp.edit()
                    .putBoolean(KEY_RECORD_LOG_INIT, true)
                    .putBoolean(KEY_RECORD_LOG, recordLog)
                    .putBoolean(KEY_AUTORUN, autoRun)
                    .apply();
        }

        return new AppConfig(label, pkg, autoRun, recordLog, showBall, waitingText);
    }

    public static boolean isRecordLogEnabled(Context ctx, AppConfig cfg) {
        SharedPreferences sp = ctx.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE);
        return sp.getBoolean(KEY_RECORD_LOG, cfg.defaultRecordLog);
    }

    public static void setRecordLogEnabled(Context ctx, boolean enabled) {
        ctx.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_RECORD_LOG, enabled)
                .apply();
    }

    public static boolean isAutoRunEnabled(Context ctx, AppConfig cfg) {
        SharedPreferences sp = ctx.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE);
        return sp.getBoolean(KEY_AUTORUN, cfg.defaultAutoRun);
    }

    public static void setAutoRunEnabled(Context ctx, boolean enabled) {
        ctx.getSharedPreferences(PREF_NAME, Context.MODE_PRIVATE)
                .edit()
                .putBoolean(KEY_AUTORUN, enabled)
                .apply();
    }
}
