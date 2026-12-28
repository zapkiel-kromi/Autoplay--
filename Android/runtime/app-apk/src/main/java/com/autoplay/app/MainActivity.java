package com.autoplay.app;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;

/**
 * AutoPlay 独立 APK 启动与激活引导页（零 R.id 依赖，支持任意自定义包名/应用名/图标）。
 */
public final class MainActivity extends Activity {

    private static final int REQ_OVERLAY = 1001;
    private static final int REQ_NOTIF = 1002;

    private AppConfig config;
    private ShellClient shell;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());

    private TextView statusBadge;
    private TextView detailText;
    private String activateCmdLine = "";
    private String deployedLocalBinPath = "";
    private String deployedInternalBinPath = "";
    private String targetTmpBinPath = "";

    private volatile boolean destroyed = false;
    private volatile boolean activated = false;
    private volatile boolean tryRootNext = true;
    private long lastToastMs = 0L;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        config = AppConfig.load(this);
        shell = new ShellClient(this);
        targetTmpBinPath = "/data/local/tmp/autoplay/bin/" + config.packageName + "_app";

        buildUi();
        requestNotifPermIfNeeded();

        new Thread(new Runnable() {
            @Override
            public void run() {
                prepareLocalAssetsAndScript();
                activationLoop();
            }
        }, "autoplay-activate").start();
    }

    private void requestNotifPermIfNeeded() {
        if (Build.VERSION.SDK_INT >= 33) {
            if (checkSelfPermission("android.permission.POST_NOTIFICATIONS") != PackageManager.PERMISSION_GRANTED) {
                try {
                    requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, REQ_NOTIF);
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private void buildUi() {
        ScrollView sv = new ScrollView(this);
        sv.setFillViewport(true);
        sv.setBackgroundColor(0xFF0E121B);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setPadding(dp(22), dp(42), dp(22), dp(32));
        sv.addView(root, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        // 中心玻璃卡片
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setGravity(Gravity.CENTER_HORIZONTAL);
        card.setPadding(dp(22), dp(26), dp(22), dp(24));
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(0xFF171D2B);
        cardBg.setCornerRadius(dp(18));
        cardBg.setStroke(dp(1), 0x33FFFFFF);
        card.setBackground(cardBg);

        // 自定义应用图标
        ImageView iconView = new ImageView(this);
        try {
            Drawable d = getPackageManager().getApplicationIcon(getApplicationInfo());
            iconView.setImageDrawable(d);
        } catch (Throwable ignored) {
        }
        LinearLayout.LayoutParams iconLp = new LinearLayout.LayoutParams(dp(72), dp(72));
        iconLp.bottomMargin = dp(14);
        card.addView(iconView, iconLp);

        // 自定义应用名称
        TextView title = new TextView(this);
        title.setText(config.appName);
        title.setTextColor(0xFFF3F6FC);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setGravity(Gravity.CENTER);
        card.addView(title);

        TextView pkgLabel = new TextView(this);
        pkgLabel.setText(config.packageName);
        pkgLabel.setTextColor(0xFF8391A8);
        pkgLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        pkgLabel.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams pkgLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        pkgLp.topMargin = dp(4);
        pkgLp.bottomMargin = dp(18);
        card.addView(pkgLabel, pkgLp);

        // 激活提示文本状态胶囊（展示用户配置的 activationWaitingText）
        statusBadge = new TextView(this);
        statusBadge.setText(config.activationWaitingText);
        statusBadge.setTextColor(0xFF7CC4FA);
        statusBadge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f);
        statusBadge.setTypeface(Typeface.DEFAULT_BOLD);
        statusBadge.setGravity(Gravity.CENTER);
        statusBadge.setPadding(dp(18), dp(10), dp(18), dp(10));
        GradientDrawable badgeBg = new GradientDrawable();
        badgeBg.setColor(0x222F80ED);
        badgeBg.setCornerRadius(dp(12));
        badgeBg.setStroke(dp(1), 0x664DA3FF);
        statusBadge.setBackground(badgeBg);
        LinearLayout.LayoutParams badgeLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        badgeLp.bottomMargin = dp(14);
        card.addView(statusBadge, badgeLp);

        // ADB 激活命令提示框
        detailText = new TextView(this);
        detailText.setText("正在初始化运行资源...");
        detailText.setTextColor(0xFFB7C3D6);
        detailText.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        detailText.setTypeface(Typeface.MONOSPACE);
        detailText.setPadding(dp(12), dp(10), dp(12), dp(10));
        GradientDrawable codeBg = new GradientDrawable();
        codeBg.setColor(0xFF101520);
        codeBg.setCornerRadius(dp(10));
        codeBg.setStroke(dp(1), 0x26FFFFFF);
        detailText.setBackground(codeBg);
        LinearLayout.LayoutParams detailLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        detailLp.bottomMargin = dp(16);
        card.addView(detailText, detailLp);

        // 按钮行：复制激活命令 + 重试 Root
        LinearLayout btnRow = new LinearLayout(this);
        btnRow.setOrientation(LinearLayout.HORIZONTAL);

        Button copyBtn = createButton("复制激活命令", 0xFF2F80ED, Color.WHITE);
        copyBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (activateCmdLine.isEmpty()) return;
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("AutoPlayActivate", activateCmdLine));
                    Toast.makeText(MainActivity.this, "已复制激活命令", Toast.LENGTH_SHORT).show();
                }
            }
        });
        LinearLayout.LayoutParams b1Lp = new LinearLayout.LayoutParams(0, dp(42), 1f);
        b1Lp.rightMargin = dp(8);
        btnRow.addView(copyBtn, b1Lp);

        Button retryBtn = createButton("重试 Root 激活", 0xFF2B3448, 0xFFE5ECF6);
        retryBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                tryRootNext = true;
                Toast.makeText(MainActivity.this, "正在尝试 Root 激活...", Toast.LENGTH_SHORT).show();
            }
        });
        btnRow.addView(retryBtn, new LinearLayout.LayoutParams(0, dp(42), 1f));
        card.addView(btnRow, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // 行为配置摘要
        TextView cfgHint = new TextView(this);
        cfgHint.setText(String.format(
                "自动运行: %s  ·  日志记录: %s  ·  悬浮球: %s",
                config.defaultAutoRun ? "开" : "关",
                config.defaultRecordLog ? "开" : "关",
                config.showFloatingBall ? "显示" : "隐藏"
        ));
        cfgHint.setTextColor(0xFF7B889E);
        cfgHint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        cfgHint.setGravity(Gravity.CENTER);
        LinearLayout.LayoutParams hintLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        hintLp.topMargin = dp(14);
        card.addView(cfgHint, hintLp);

        root.addView(card, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        setContentView(sv);
    }

    private void prepareLocalAssetsAndScript() {
        File extDir = getExternalFilesDir(null);
        if (extDir == null) extDir = getFilesDir();
        if (!extDir.exists()) extDir.mkdirs();

        // 1. 按设备 ABI 匹配释放 assets/bin/<abi>/autoplay_app
        //    同时写入应用私有目录（供 Root 直接读取，规避 Android 11+ FUSE 挂载命名空间限制）
        //    以及外置 files 目录（供免 Root ADB activate.sh 读取）
        String pickedAbi = pickMatchingAssetAbi();
        File localBin = new File(extDir, "autoplay_app");
        File internalBin = new File(getFilesDir(), "autoplay_app");
        if (pickedAbi != null) {
            if (copyAssetFile("bin/" + pickedAbi + "/autoplay_app", internalBin)) {
                internalBin.setReadable(true, false);
                deployedInternalBinPath = internalBin.getAbsolutePath();
            }
            if (copyAssetFile("bin/" + pickedAbi + "/autoplay_app", localBin)) {
                localBin.setReadable(true, false);
                deployedLocalBinPath = localBin.getAbsolutePath();
            }
        }

        // 2. 生成免 Root ADB 激活脚本 activate.sh
        String token = randomHexToken();
        File infoFile = shell.getDaemonInfoFile();
        File actScript = new File(extDir, "activate.sh");
        StringBuilder sh = new StringBuilder();
        sh.append("#!/system/bin/sh\n");
        sh.append("PKG='").append(config.packageName).append("'\n");
        sh.append("APK=$(pm path \"$PKG\" 2>/dev/null | head -n 1 | sed 's/^package://')\n");
        sh.append("if [ -z \"$APK\" ]; then echo 'ERROR: package not found'; exit 1; fi\n");
        sh.append("appops set \"$PKG\" SYSTEM_ALERT_WINDOW allow 2>/dev/null\n");
        sh.append("dumpsys deviceidle whitelist +\"$PKG\" >/dev/null 2>&1\n");
        sh.append("mkdir -p /data/local/tmp/autoplay/bin\n");
        if (!deployedLocalBinPath.isEmpty()) {
            sh.append("cp -f '").append(deployedLocalBinPath).append("' '").append(targetTmpBinPath).append("'\n");
            sh.append("chmod 755 '").append(targetTmpBinPath).append("'\n");
        }
        sh.append("pkill -f \"com.autoplay.app.ShellDaemon $PKG \" 2>/dev/null || true\n");
        sh.append("nohup env CLASSPATH=\"$APK\" app_process / com.autoplay.app.ShellDaemon \"$PKG\" '")
                .append(token).append("' 0 '").append(infoFile.getAbsolutePath())
                .append("' >/dev/null 2>&1 &\n");
        sh.append("sleep 1\n");
        sh.append("echo '[AutoPlay] 激活成功: ' \"$PKG\"\n");

        writeSmallText(actScript, sh.toString());
        actScript.setReadable(true, false);
        activateCmdLine = "adb shell sh " + actScript.getAbsolutePath();

        final String msg = "支持 Root 自动激活，或电脑执行以下 ADB 命令免 Root 激活：\n\n" + activateCmdLine
                + (pickedAbi != null ? ("\n\n已匹配架构: " + pickedAbi) : "\n\n[警告] 未找到当前设备架构的内置二进制");
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                detailText.setText(msg);
            }
        });
    }

    private void activationLoop() {
        while (!destroyed && !activated) {
            boolean doRoot = tryRootNext;
            tryRootNext = false;
            if (shell.probeActivation(doRoot)) {
                activated = true;
                onPrivilegedReady();
                return;
            }
            long now = System.currentTimeMillis();
            if (now - lastToastMs >= 4000L) {
                lastToastMs = now;
                mainHandler.post(new Runnable() {
                    @Override
                    public void run() {
                        if (!destroyed && !activated) {
                            statusBadge.setText(config.activationWaitingText);
                            Toast.makeText(MainActivity.this, config.activationWaitingText, Toast.LENGTH_SHORT).show();
                        }
                    }
                });
            }
            try {
                Thread.sleep(900);
            } catch (InterruptedException ignored) {
                break;
            }
        }
    }

    private void onPrivilegedReady() {
        // 授予悬浮窗权限与电池优化白名单，并同步最新脚本二进制到 /data/local/tmp/autoplay/bin/（确保 chmod 755）
        shell.exec("appops set " + config.packageName + " SYSTEM_ALERT_WINDOW allow");
        shell.exec("dumpsys deviceidle whitelist +" + config.packageName);
        shell.ensureBinaryReady(targetTmpBinPath, deployedInternalBinPath, deployedLocalBinPath);

        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                if (destroyed) return;
                statusBadge.setText("激活成功，正在启动服务...");
                statusBadge.setTextColor(0xFF4ADE80);
                if (Build.VERSION.SDK_INT >= 23 && !Settings.canDrawOverlays(MainActivity.this)) {
                    Toast.makeText(MainActivity.this, "请授予" + config.appName + "悬浮窗权限", Toast.LENGTH_LONG).show();
                    try {
                        Intent intent = new Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
                                Uri.parse("package:" + getPackageName()));
                        startActivityForResult(intent, REQ_OVERLAY);
                        return;
                    } catch (Throwable ignored) {
                    }
                }
                launchFloatingServiceAndClose();
            }
        });
    }

    private void launchFloatingServiceAndClose() {
        Intent svc = new Intent(this, FloatingBallService.class);
        svc.putExtra("binPath", targetTmpBinPath);
        if (Build.VERSION.SDK_INT >= 26) {
            startForegroundService(svc);
        } else {
            startService(svc);
        }
        finish();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_OVERLAY) {
            if (Build.VERSION.SDK_INT < 23 || Settings.canDrawOverlays(this)) {
                launchFloatingServiceAndClose();
            }
        }
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        super.onDestroy();
    }

    private String pickMatchingAssetAbi() {
        String[] abis = Build.SUPPORTED_ABIS;
        if (abis != null) {
            for (String abi : abis) {
                if (assetExists("bin/" + abi + "/autoplay_app")) {
                    return abi;
                }
            }
        }
        for (String fallback : new String[]{"arm64-v8a", "armeabi-v7a", "x86_64", "x86"}) {
            if (assetExists("bin/" + fallback + "/autoplay_app")) {
                return fallback;
            }
        }
        return null;
    }

    private boolean assetExists(String path) {
        InputStream is = null;
        try {
            is = getAssets().open(path);
            return true;
        } catch (Throwable ignored) {
            return false;
        } finally {
            if (is != null) try { is.close(); } catch (Throwable ignored) {}
        }
    }

    private boolean copyAssetFile(String assetPath, File dst) {
        InputStream is = null;
        FileOutputStream fos = null;
        try {
            is = getAssets().open(assetPath);
            fos = new FileOutputStream(dst);
            byte[] buf = new byte[16384];
            int n;
            long total = 0;
            while ((n = is.read(buf)) != -1) {
                fos.write(buf, 0, n);
                total += n;
            }
            fos.flush();
            return total > 0;
        } catch (Throwable ignored) {
            return false;
        } finally {
            if (is != null) try { is.close(); } catch (Throwable ignored) {}
            if (fos != null) try { fos.close(); } catch (Throwable ignored) {}
        }
    }

    private static void writeSmallText(File f, String content) {
        FileOutputStream fos = null;
        try {
            fos = new FileOutputStream(f);
            fos.write(content.getBytes(StandardCharsets.UTF_8));
            fos.flush();
        } catch (Throwable ignored) {
        } finally {
            if (fos != null) try { fos.close(); } catch (Throwable ignored) {}
        }
    }

    private static String randomHexToken() {
        byte[] b = new byte[12];
        new SecureRandom().nextBytes(b);
        StringBuilder sb = new StringBuilder(24);
        for (byte v : b) {
            sb.append(Character.forDigit((v >> 4) & 0xF, 16));
            sb.append(Character.forDigit(v & 0xF, 16));
        }
        return sb.toString();
    }

    private Button createButton(String text, int bgColor, int fgColor) {
        Button b = new Button(this);
        b.setText(text);
        b.setAllCaps(false);
        b.setTextColor(fgColor);
        b.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f);
        GradientDrawable gd = new GradientDrawable();
        gd.setColor(bgColor);
        gd.setCornerRadius(dp(10));
        b.setBackground(gd);
        return b;
    }

    private int dp(float v) {
        DisplayMetrics dm = getResources().getDisplayMetrics();
        return Math.round(v * (dm != null ? dm.density : 2.0f));
    }
}
