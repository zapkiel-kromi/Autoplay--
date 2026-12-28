package com.autoplay.app;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.CompoundButton;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;
import android.widget.Toast;

/**
 * AutoPlay 悬浮球与脚本生命周期核心前台服务：
 *  - 支持：打开自动运行、默认开启日志记录模式、显示/隐藏悬浮球
 *  - 悬浮球支持拖动贴边、展开/收起工具条（启动/停止、实时日志查看器、设置面板、退出）
 */
public final class FloatingBallService extends Service {

    private static final String CHANNEL_ID = "autoplay_app_fgs";
    private static final int NOTIF_ID = 2001;

    private AppConfig config;
    private ShellClient shell;
    private WindowManager wm;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());

    private String scriptBinPath = "";
    private volatile boolean scriptRunning = false;
    private volatile boolean menuExpanded = false;

    private LinearLayout ballRoot;
    private WindowManager.LayoutParams ballLp;
    private ImageView ballIconView;
    private GradientDrawable ballRingBg;
    private LinearLayout menuCapsule;
    private TextView startStopBtn;

    private View logPanelView;
    private TextView logContentView;
    private ScrollView logScrollView;
    private View settingsPanelView;

    private final Runnable statusPoller = new Runnable() {
        @Override
        public void run() {
            new Thread(new Runnable() {
                @Override
                public void run() {
                    final boolean running = shell != null && shell.isScriptRunning();
                    final String logs = (logPanelView != null) ? shell.fetchLiveLogs() : null;
                    mainHandler.post(new Runnable() {
                        @Override
                        public void run() {
                            if (scriptRunning != running) {
                                scriptRunning = running;
                                refreshBallVisual();
                            }
                            if (logs != null && logContentView != null) {
                                logContentView.setText(logs.isEmpty() ? "(暂无日志输出)" : logs);
                            }
                        }
                    });
                }
            }).start();
            mainHandler.postDelayed(this, 1200L);
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        config = AppConfig.load(this);
        shell = new ShellClient(this);
        wm = (WindowManager) getSystemService(Context.WINDOW_SERVICE);
        promoteForeground();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null) {
            String bp = intent.getStringExtra("binPath");
            if (bp != null && !bp.trim().isEmpty()) {
                scriptBinPath = bp.trim();
            }
        }
        if (scriptBinPath.isEmpty()) {
            scriptBinPath = "/data/local/tmp/autoplay/bin/" + config.packageName + "_app";
        }

        new Thread(new Runnable() {
            @Override
            public void run() {
                shell.probeActivation(true);
                mainHandler.post(new Runnable() {
                    @Override
                    public void run() {
                        if (config.showFloatingBall && ballRoot == null) {
                            attachFloatingBall();
                        }
                        mainHandler.removeCallbacks(statusPoller);
                        mainHandler.post(statusPoller);

                        if (AppConfig.isAutoRunEnabled(FloatingBallService.this, config) || !config.showFloatingBall) {
                            toggleScriptRun(true);
                        }
                    }
                });
            }
        }, "autoplay-svc-init").start();

        return START_STICKY;
    }

    private void promoteForeground() {
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                if (nm != null) {
                    NotificationChannel ch = new NotificationChannel(
                            CHANNEL_ID, config.appName, NotificationManager.IMPORTANCE_LOW);
                    ch.setShowBadge(false);
                    nm.createNotificationChannel(ch);
                }
                Notification n = new Notification.Builder(this, CHANNEL_ID)
                        .setContentTitle(config.appName)
                        .setContentText("自动化服务运行中")
                        .setSmallIcon(getApplicationInfo().icon != 0
                                ? getApplicationInfo().icon
                                : android.R.drawable.ic_media_play)
                        .setOngoing(true)
                        .build();
                startForeground(NOTIF_ID, n);
            }
        } catch (Throwable ignored) {
        }
    }

    private void attachFloatingBall() {
        if (wm == null) return;
        ballRoot = new LinearLayout(this);
        ballRoot.setOrientation(LinearLayout.HORIZONTAL);
        ballRoot.setGravity(Gravity.CENTER_VERTICAL);

        // 圆形悬浮球（展示用户自定义应用图标 + 运行态状态环）
        ballIconView = new ImageView(this);
        try {
            Drawable icon = getPackageManager().getApplicationIcon(getApplicationInfo());
            ballIconView.setImageDrawable(icon);
        } catch (Throwable ignored) {
        }
        ballIconView.setScaleType(ImageView.ScaleType.CENTER_CROP);
        int ballPx = dp(44);
        int pad = dp(4);
        ballIconView.setPadding(pad, pad, pad, pad);
        ballRingBg = new GradientDrawable();
        ballRingBg.setShape(GradientDrawable.OVAL);
        ballRingBg.setColor(0xE6181E2B);
        ballRingBg.setStroke(dp(2), 0xFF4DA3FF);
        ballIconView.setBackground(ballRingBg);
        ballIconView.setClipToOutline(true);
        if (Build.VERSION.SDK_INT >= 21) {
            ballIconView.setElevation(dp(6));
        }

        // 展开菜单胶囊（启动/停止 · 日志 · 设置 · 退出）
        menuCapsule = new LinearLayout(this);
        menuCapsule.setOrientation(LinearLayout.HORIZONTAL);
        menuCapsule.setGravity(Gravity.CENTER_VERTICAL);
        menuCapsule.setPadding(dp(8), dp(5), dp(8), dp(5));
        GradientDrawable capBg = new GradientDrawable();
        capBg.setColor(0xEB181E2B);
        capBg.setCornerRadius(dp(22));
        capBg.setStroke(dp(1), 0x44FFFFFF);
        menuCapsule.setBackground(capBg);
        menuCapsule.setVisibility(View.GONE);

        startStopBtn = createMenuPill("▶ 启动", 0xFF2F80ED);
        startStopBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                toggleScriptRun(!scriptRunning);
            }
        });

        TextView logBtn = createMenuPill("日志", 0xFF2A3447);
        logBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                setMenuExpanded(false);
                toggleLogViewer();
            }
        });

        TextView cfgBtn = createMenuPill("设置", 0xFF2A3447);
        cfgBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                setMenuExpanded(false);
                toggleSettingsPanel();
            }
        });

        TextView exitBtn = createMenuPill("✕", 0x44FF4D4F);
        exitBtn.setTextColor(0xFFFF8A8C);
        exitBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                shutdownService();
            }
        });

        menuCapsule.addView(startStopBtn);
        menuCapsule.addView(logBtn);
        menuCapsule.addView(cfgBtn);
        menuCapsule.addView(exitBtn);

        LinearLayout.LayoutParams capLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        capLp.leftMargin = dp(6);

        ballRoot.addView(ballIconView, new LinearLayout.LayoutParams(ballPx, ballPx));
        ballRoot.addView(menuCapsule, capLp);

        int type = (Build.VERSION.SDK_INT >= 26)
                ? WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
                : WindowManager.LayoutParams.TYPE_PHONE;
        ballLp = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.WRAP_CONTENT,
                WindowManager.LayoutParams.WRAP_CONTENT,
                type,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                PixelFormat.TRANSLUCENT
        );
        ballLp.gravity = Gravity.TOP | Gravity.START;
        ballLp.x = dp(12);
        ballLp.y = dp(220);

        attachBallDragAndClick();
        try {
            wm.addView(ballRoot, ballLp);
        } catch (Throwable t) {
            Toast.makeText(this, "挂载悬浮球失败: " + t.getMessage(), Toast.LENGTH_LONG).show();
        }
        refreshBallVisual();
    }

    private void attachBallDragAndClick() {
        ballIconView.setOnTouchListener(new View.OnTouchListener() {
            private float downX, downY;
            private int startX, startY;
            private boolean dragged;

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downX = ev.getRawX();
                        downY = ev.getRawY();
                        startX = ballLp.x;
                        startY = ballLp.y;
                        dragged = false;
                        return true;
                    case MotionEvent.ACTION_MOVE: {
                        int dx = Math.round(ev.getRawX() - downX);
                        int dy = Math.round(ev.getRawY() - downY);
                        if (Math.abs(dx) > 8 || Math.abs(dy) > 8) dragged = true;
                        if (dragged) {
                            ballLp.x = Math.max(0, startX + dx);
                            ballLp.y = Math.max(0, startY + dy);
                            try { wm.updateViewLayout(ballRoot, ballLp); } catch (Throwable ignored) {}
                        }
                        return true;
                    }
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        if (!dragged) {
                            setMenuExpanded(!menuExpanded);
                        } else if (!menuExpanded) {
                            DisplayMetrics dm = getResources().getDisplayMetrics();
                            int sw = dm != null ? dm.widthPixels : 720;
                            ballLp.x = (ballLp.x + dp(22) < sw / 2) ? dp(8) : Math.max(0, sw - dp(52));
                            try { wm.updateViewLayout(ballRoot, ballLp); } catch (Throwable ignored) {}
                        }
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    private void setMenuExpanded(boolean expanded) {
        menuExpanded = expanded;
        if (menuCapsule != null) {
            menuCapsule.setVisibility(expanded ? View.VISIBLE : View.GONE);
            try { wm.updateViewLayout(ballRoot, ballLp); } catch (Throwable ignored) {}
        }
    }

    private void refreshBallVisual() {
        if (ballRingBg != null) {
            ballRingBg.setStroke(dp(2.5f), scriptRunning ? 0xFF22C55E : 0xFF4DA3FF);
        }
        if (startStopBtn != null) {
            startStopBtn.setText(scriptRunning ? "⏹ 停止" : "▶ 启动");
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(scriptRunning ? 0xFFD94646 : 0xFF2F80ED);
            bg.setCornerRadius(dp(14));
            startStopBtn.setBackground(bg);
        }
    }

    private void toggleScriptRun(final boolean wantRun) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                if (wantRun) {
                    java.io.File internalBin = new java.io.File(getFilesDir(), "autoplay_app");
                    java.io.File extDir = getExternalFilesDir(null);
                    java.io.File externalBin = new java.io.File(extDir != null ? extDir : getFilesDir(), "autoplay_app");
                    shell.ensureBinaryReady(
                            scriptBinPath,
                            internalBin.exists() ? internalBin.getAbsolutePath() : "",
                            externalBin.exists() ? externalBin.getAbsolutePath() : ""
                    );
                    boolean rec = AppConfig.isRecordLogEnabled(FloatingBallService.this, config);
                    final boolean ok = shell.startScript(scriptBinPath, rec);
                    mainHandler.post(new Runnable() {
                        @Override
                        public void run() {
                            scriptRunning = ok;
                            refreshBallVisual();
                            setMenuExpanded(false);
                            Toast.makeText(FloatingBallService.this,
                                    ok ? (config.appName + " 已启动") : "启动脚本失败，请检查激活状态",
                                    Toast.LENGTH_SHORT).show();
                        }
                    });
                } else {
                    shell.stopScript();
                    mainHandler.post(new Runnable() {
                        @Override
                        public void run() {
                            scriptRunning = false;
                            refreshBallVisual();
                            setMenuExpanded(false);
                            Toast.makeText(FloatingBallService.this, config.appName + " 已停止", Toast.LENGTH_SHORT).show();
                        }
                    });
                }
            }
        }).start();
    }

    // ==================== 实时悬浮日志查看器 ====================

    private void toggleLogViewer() {
        if (logPanelView != null) {
            dismissLogViewer();
            return;
        }
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xF2151A25);
        bg.setCornerRadius(dp(14));
        bg.setStroke(dp(1), 0x44FFFFFF);
        card.setBackground(bg);
        card.setPadding(dp(12), dp(10), dp(12), dp(10));

        LinearLayout hdr = new LinearLayout(this);
        hdr.setOrientation(LinearLayout.HORIZONTAL);
        hdr.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = new TextView(this);
        title.setText(config.appName + " · 运行日志");
        title.setTextColor(0xFFF3F6FC);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        hdr.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView clearBtn = createMenuPill("清空", 0xFF2A3447);
        clearBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                new Thread(new Runnable() {
                    @Override
                    public void run() {
                        shell.clearLogs();
                        mainHandler.post(new Runnable() {
                            @Override
                            public void run() {
                                if (logContentView != null) logContentView.setText("(日志已清空)");
                            }
                        });
                    }
                }).start();
            }
        });
        TextView closeBtn = createMenuPill("×", 0x44FF4D4F);
        closeBtn.setTextColor(0xFFFF8A8C);
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                dismissLogViewer();
            }
        });
        hdr.addView(clearBtn);
        hdr.addView(closeBtn);
        card.addView(hdr);

        logScrollView = new ScrollView(this);
        logContentView = new TextView(this);
        logContentView.setText("正在加载日志...");
        logContentView.setTextColor(0xFFD5E1F2);
        logContentView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f);
        logContentView.setTypeface(Typeface.MONOSPACE);
        logContentView.setPadding(dp(8), dp(8), dp(8), dp(8));
        logScrollView.setBackgroundColor(0xFF0E121B);
        logScrollView.addView(logContentView);

        LinearLayout.LayoutParams slp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(260));
        slp.topMargin = dp(8);
        card.addView(logScrollView, slp);

        TextView pathTip = new TextView(this);
        pathTip.setText("日志文件: " + shell.getLogFile().getAbsolutePath());
        pathTip.setTextColor(0xFF7B889E);
        pathTip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
        LinearLayout.LayoutParams plp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        plp.topMargin = dp(6);
        card.addView(pathTip, plp);

        DisplayMetrics dm = getResources().getDisplayMetrics();
        int w = Math.round((dm != null ? dm.widthPixels : 720) * 0.90f);
        int type = (Build.VERSION.SDK_INT >= 26)
                ? WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
                : WindowManager.LayoutParams.TYPE_PHONE;
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                w, WindowManager.LayoutParams.WRAP_CONTENT, type,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE, PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.CENTER;

        try {
            wm.addView(card, lp);
            logPanelView = card;
        } catch (Throwable ignored) {
        }
    }

    private void dismissLogViewer() {
        if (logPanelView != null && wm != null) {
            try { wm.removeViewImmediate(logPanelView); } catch (Throwable ignored) {}
        }
        logPanelView = null;
        logContentView = null;
        logScrollView = null;
    }

    // ==================== 悬浮设置面板 ====================

    private void toggleSettingsPanel() {
        if (settingsPanelView != null) {
            dismissSettingsPanel();
            return;
        }
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(0xF5171D2B);
        bg.setCornerRadius(dp(14));
        bg.setStroke(dp(1), 0x44FFFFFF);
        card.setBackground(bg);
        card.setPadding(dp(16), dp(14), dp(16), dp(14));

        LinearLayout hdr = new LinearLayout(this);
        hdr.setOrientation(LinearLayout.HORIZONTAL);
        hdr.setGravity(Gravity.CENTER_VERTICAL);
        TextView title = new TextView(this);
        title.setText(config.appName + " · 设置");
        title.setTextColor(0xFFF3F6FC);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14.5f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        hdr.addView(title, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        TextView closeBtn = createMenuPill("×", 0x44FF4D4F);
        closeBtn.setTextColor(0xFFFF8A8C);
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                dismissSettingsPanel();
            }
        });
        hdr.addView(closeBtn);
        card.addView(hdr);

        TextView modeInfo = new TextView(this);
        modeInfo.setText("权限通道: " + shell.getMode() + " (uid=" + shell.getShellUid() + ")");
        modeInfo.setTextColor(0xFF7CC4FA);
        modeInfo.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        LinearLayout.LayoutParams mlp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        mlp.topMargin = dp(8);
        mlp.bottomMargin = dp(10);
        card.addView(modeInfo, mlp);

        Switch logSwitch = new Switch(this);
        logSwitch.setText("开启日志记录模式");
        logSwitch.setTextColor(0xFFE5ECF6);
        logSwitch.setChecked(AppConfig.isRecordLogEnabled(this, config));
        logSwitch.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(CompoundButton buttonView, boolean isChecked) {
                AppConfig.setRecordLogEnabled(FloatingBallService.this, isChecked);
            }
        });
        card.addView(logSwitch);

        Switch autoRunSwitch = new Switch(this);
        autoRunSwitch.setText("打开后自动运行脚本");
        autoRunSwitch.setTextColor(0xFFE5ECF6);
        autoRunSwitch.setChecked(AppConfig.isAutoRunEnabled(this, config));
        autoRunSwitch.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(CompoundButton buttonView, boolean isChecked) {
                AppConfig.setAutoRunEnabled(FloatingBallService.this, isChecked);
            }
        });
        LinearLayout.LayoutParams arp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        arp.topMargin = dp(8);
        arp.bottomMargin = dp(14);
        card.addView(autoRunSwitch, arp);

        Button exitAll = new Button(this);
        exitAll.setText("停止脚本并彻底退出");
        exitAll.setAllCaps(false);
        exitAll.setTextColor(Color.WHITE);
        GradientDrawable ebg = new GradientDrawable();
        ebg.setColor(0xFFD94646);
        ebg.setCornerRadius(dp(9));
        exitAll.setBackground(ebg);
        exitAll.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                shutdownService();
            }
        });
        card.addView(exitAll, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(38)));

        DisplayMetrics dm = getResources().getDisplayMetrics();
        int w = Math.round((dm != null ? dm.widthPixels : 720) * 0.82f);
        int type = (Build.VERSION.SDK_INT >= 26)
                ? WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
                : WindowManager.LayoutParams.TYPE_PHONE;
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                w, WindowManager.LayoutParams.WRAP_CONTENT, type,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE, PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.CENTER;

        try {
            wm.addView(card, lp);
            settingsPanelView = card;
        } catch (Throwable ignored) {
        }
    }

    private void dismissSettingsPanel() {
        if (settingsPanelView != null && wm != null) {
            try { wm.removeViewImmediate(settingsPanelView); } catch (Throwable ignored) {}
        }
        settingsPanelView = null;
    }

    private void shutdownService() {
        mainHandler.removeCallbacks(statusPoller);
        dismissLogViewer();
        dismissSettingsPanel();
        if (ballRoot != null && wm != null) {
            try { wm.removeViewImmediate(ballRoot); } catch (Throwable ignored) {}
            ballRoot = null;
        }
        new Thread(new Runnable() {
            @Override
            public void run() {
                if (shell != null) shell.stopScript();
                mainHandler.post(new Runnable() {
                    @Override
                    public void run() {
                        try { stopForeground(true); } catch (Throwable ignored) {}
                        stopSelf();
                    }
                });
            }
        }).start();
    }

    private TextView createMenuPill(String text, int bgColor) {
        TextView tv = new TextView(this);
        tv.setText(text);
        tv.setTextColor(0xFFF3F6FC);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setGravity(Gravity.CENTER);
        tv.setPadding(dp(10), dp(6), dp(10), dp(6));
        GradientDrawable gd = new GradientDrawable();
        gd.setColor(bgColor);
        gd.setCornerRadius(dp(14));
        tv.setBackground(gd);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.leftMargin = dp(5);
        tv.setLayoutParams(lp);
        return tv;
    }

    private int dp(float v) {
        DisplayMetrics dm = getResources().getDisplayMetrics();
        return Math.round(v * (dm != null ? dm.density : 2.0f));
    }

    @Override
    public void onDestroy() {
        mainHandler.removeCallbacks(statusPoller);
        dismissLogViewer();
        dismissSettingsPanel();
        if (ballRoot != null && wm != null) {
            try { wm.removeViewImmediate(ballRoot); } catch (Throwable ignored) {}
            ballRoot = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
