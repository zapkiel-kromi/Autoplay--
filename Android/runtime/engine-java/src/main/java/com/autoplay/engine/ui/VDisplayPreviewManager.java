package com.autoplay.engine.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.PixelFormat;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.Process;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONObject;

import java.io.BufferedInputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/**
 * 虚拟屏幕原生悬浮预览窗口管理器（供 app_process Android 10~14 与 AutoPlayUIHost Android 15+ 共同复用）。
 *
 * 窗口交互特性：
 *  - 右上角三大原生按钮：最小化 (−/+) · 最大化 (□/❐) · 关闭 (×)
 *  - 拖动顶部标题栏可自由移动预览窗位置
 *  - 拖动右下角缩放手柄 (↘) 可等比自由放大缩小预览窗尺寸
 *  - 实时通过本地回环高速流接收虚拟屏画面，支持 90° 横屏旋转显示
 *  - 触摸预览画面实时映射为虚拟屏坐标 (vx, vy, action)，通过同一双工连接毫秒级回传 VDisplayEngine
 */
public final class VDisplayPreviewManager {

    private static final int TYPE_APPLICATION_OVERLAY = 2038;
    private static final int TYPE_PHONE = 2002;
    private static final int TYPE_SYSTEM_ALERT = 2003;

    // 反向控制消息类型（Preview -> VDisplayEngine）
    public static final int MSG_TOUCH = 1;
    public static final int MSG_STATE_MINIMIZED = 2;
    public static final int MSG_STATE_RESTORED = 3;
    public static final int MSG_STATE_CLOSED = 4;

    private final NativeUiEngine uiEngine;
    private final Handler mainHandler;
    private final Map<Integer, PreviewHolder> previews = new ConcurrentHashMap<>();

    public VDisplayPreviewManager(NativeUiEngine uiEngine) {
        this.uiEngine = uiEngine;
        this.mainHandler = new Handler(Looper.getMainLooper());
    }

    public JSONObject showPreview(final String jsonSpec) throws Exception {
        final JSONObject spec = new JSONObject(jsonSpec);
        final int displayId = spec.getInt("displayId");
        final int virtW = Math.max(120, spec.optInt("width", 720));
        final int virtH = Math.max(120, spec.optInt("height", 1280));
        final boolean rotated = spec.optBoolean("rotated", false);
        final String title = spec.optString("title", "虚拟屏 #" + displayId);

        return runOnMainSync(new Callable<JSONObject>() {
            @Override
            public JSONObject call() throws Exception {
                PreviewHolder existing = previews.get(displayId);
                if (existing != null) {
                    existing.rotated = rotated;
                    existing.title = title;
                    if (existing.titleView != null) {
                        existing.titleView.setText(title);
                    }
                    if (existing.minimized) {
                        toggleMinimizeOnMain(existing, false);
                    }
                    applyAspectResizeOnMain(existing, existing.contentWidthPx);
                    if (!existing.attached) {
                        attachWindowOnMain(existing);
                    } else {
                        existing.rootView.setVisibility(View.VISIBLE);
                        safeUpdateLayout(existing);
                    }
                    JSONObject resp = new JSONObject();
                    resp.put("displayId", displayId);
                    resp.put("streamPort", existing.streamPort);
                    return resp;
                }

                Context ctx = uiEngine.getHostContextForDisplay(0);
                WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
                if (wm == null) {
                    throw new IllegalStateException("无法获取 WindowManager");
                }

                PreviewHolder holder = buildPreviewWindowOnMain(displayId, virtW, virtH, rotated, title, ctx, wm);
                startStreamServer(holder);
                attachWindowOnMain(holder);
                previews.put(displayId, holder);

                JSONObject resp = new JSONObject();
                resp.put("displayId", displayId);
                resp.put("streamPort", holder.streamPort);
                return resp;
            }
        });
    }

    public boolean hidePreview(final int displayId) throws Exception {
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                PreviewHolder h = previews.get(displayId);
                if (h == null) {
                    return false;
                }
                if (h.attached) {
                    h.rootView.setVisibility(View.GONE);
                    safeUpdateLayout(h);
                }
                sendControlMsgAsync(h, MSG_STATE_MINIMIZED, 0, 0, 0);
                return true;
            }
        });
    }

    public boolean setTitle(final int displayId, final String title) throws Exception {
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                PreviewHolder h = previews.get(displayId);
                if (h == null) {
                    return false;
                }
                h.title = title != null ? title : "";
                if (h.titleView != null) {
                    h.titleView.setText(h.title);
                }
                return true;
            }
        });
    }

    public boolean closePreview(final int displayId) {
        try {
            return runOnMainSync(new Callable<Boolean>() {
                @Override
                public Boolean call() {
                    PreviewHolder h = previews.remove(displayId);
                    if (h == null) {
                        return false;
                    }
                    destroyHolderOnMain(h);
                    return true;
                }
            });
        } catch (Throwable ignored) {
            return false;
        }
    }

    public void destroyAll() {
        try {
            runOnMainSync(new Callable<Void>() {
                @Override
                public Void call() {
                    List<PreviewHolder> list = new ArrayList<>(previews.values());
                    previews.clear();
                    for (PreviewHolder h : list) {
                        destroyHolderOnMain(h);
                    }
                    return null;
                }
            });
        } catch (Throwable ignored) {
        }
    }

    // ==================== 原生预览窗 UI 构建 ====================

    private PreviewHolder buildPreviewWindowOnMain(
            final int displayId,
            final int virtW,
            final int virtH,
            final boolean rotated,
            final String title,
            final Context ctx,
            final WindowManager wm
    ) {
        final PreviewHolder h = new PreviewHolder(displayId, virtW, virtH, rotated, title, ctx, wm);

        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        int screenW = dm != null && dm.widthPixels > 0 ? dm.widthPixels : 720;
        int screenH = dm != null && dm.heightPixels > 0 ? dm.heightPixels : 1280;

        // 初始预览宽度约为物理屏宽的 52%（保持清晰且不遮满屏幕）
        int initW = Math.max(dp(ctx, 200), Math.min(dp(ctx, 320), (int) (screenW * 0.56f)));
        int titleBarH = dp(ctx, 36);
        int initContentH = computeAspectHeight(virtW, virtH, rotated, initW);
        int maxInitContentH = (int) (screenH * 0.58f);
        if (initContentH > maxInitContentH) {
            initContentH = maxInitContentH;
            initW = computeAspectWidth(virtW, virtH, rotated, initContentH);
        }
        h.titleBarHeightPx = titleBarH;
        h.contentWidthPx = initW;
        h.contentHeightPx = initContentH;

        WindowManager.LayoutParams lp = createLayoutParams(ctx, initW, titleBarH + initContentH);
        lp.gravity = Gravity.TOP | Gravity.START;
        lp.x = Math.max(dp(ctx, 14), (screenW - initW) / 2);
        lp.y = dp(ctx, 72);
        h.lp = lp;

        // 1. 卡片外框
        LinearLayout root = new LinearLayout(ctx);
        root.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(Color.parseColor("#EC12141B"));
        cardBg.setCornerRadius(dpF(ctx, 12));
        cardBg.setStroke(Math.max(1, dp(ctx, 1)), Color.parseColor("#38FFFFFF"));
        root.setBackground(cardBg);
        if (Build.VERSION.SDK_INT >= 21) {
            root.setElevation(dpF(ctx, 12));
            root.setClipToOutline(true);
        }
        h.rootView = root;

        // 2. 顶部标题栏（可自由拖动移动窗口；右上角：最小化、最大化、关闭）
        LinearLayout titleBar = new LinearLayout(ctx);
        titleBar.setOrientation(LinearLayout.HORIZONTAL);
        titleBar.setGravity(Gravity.CENTER_VERTICAL);
        titleBar.setPadding(dp(ctx, 10), 0, dp(ctx, 6), 0);
        titleBar.setBackgroundColor(Color.parseColor("#FF181B24"));

        // 绿色在线状态点
        View dot = new View(ctx);
        GradientDrawable dotBg = new GradientDrawable();
        dotBg.setShape(GradientDrawable.OVAL);
        dotBg.setColor(Color.parseColor("#34D399"));
        dot.setBackground(dotBg);
        LinearLayout.LayoutParams dotLp = new LinearLayout.LayoutParams(dp(ctx, 7), dp(ctx, 7));
        dotLp.rightMargin = dp(ctx, 7);
        titleBar.addView(dot, dotLp);

        // 标题文字
        TextView titleTv = new TextView(ctx);
        titleTv.setText(title);
        titleTv.setTextColor(Color.parseColor("#F3F5FA"));
        titleTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        titleTv.setTypeface(Typeface.DEFAULT_BOLD);
        titleTv.setSingleLine(true);
        titleTv.setEllipsize(android.text.TextUtils.TruncateAt.END);
        titleBar.addView(titleTv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        h.titleView = titleTv;

        // 右上角按钮 1：最小化 (− / +)
        final TextView minBtn = createControlBtn(ctx, "−", "#22FFFFFF", "#E2E6F0");
        minBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                toggleMinimizeOnMain(h, !h.minimized);
            }
        });
        h.minBtn = minBtn;
        titleBar.addView(minBtn);

        // 右上角按钮 2：最大化 (□ / ❐)
        final TextView maxBtn = createControlBtn(ctx, "□", "#22FFFFFF", "#E2E6F0");
        LinearLayout.LayoutParams maxLp = (LinearLayout.LayoutParams) maxBtn.getLayoutParams();
        maxLp.leftMargin = dp(ctx, 4);
        maxBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                toggleMaximizeOnMain(h);
            }
        });
        h.maxBtn = maxBtn;
        titleBar.addView(maxBtn);

        // 右上角按钮 3：关闭 (×)
        TextView closeBtn = createControlBtn(ctx, "×", "#38FF4D4F", "#FF8F91");
        LinearLayout.LayoutParams closeLp = (LinearLayout.LayoutParams) closeBtn.getLayoutParams();
        closeLp.leftMargin = dp(ctx, 4);
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (h.attached) {
                    h.rootView.setVisibility(View.GONE);
                    safeUpdateLayout(h);
                }
                sendControlMsgAsync(h, MSG_STATE_CLOSED, 0, 0, 0);
            }
        });
        titleBar.addView(closeBtn);

        // 标题栏自由拖动监听
        attachMoveDragListener(h, titleBar);
        root.addView(titleBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, titleBarH));

        // 3. 画面内容区（FrameLayout：底层虚拟屏画面 + 右下角缩放手柄）
        FrameLayout contentBox = new FrameLayout(ctx);
        contentBox.setBackgroundColor(Color.parseColor("#FF0A0C10"));
        h.contentBox = contentBox;

        final ImageView canvasView = new ImageView(ctx);
        canvasView.setScaleType(ImageView.ScaleType.FIT_XY);
        canvasView.setBackgroundColor(Color.parseColor("#FF0B0D12"));
        contentBox.addView(canvasView, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        h.canvasView = canvasView;

        // 占位提示（首帧到达后自动隐藏）
        TextView waitingTv = new TextView(ctx);
        waitingTv.setText("虚拟屏 #" + displayId + "\n等待画面渲染...");
        waitingTv.setTextColor(Color.parseColor("#7D8597"));
        waitingTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        waitingTv.setGravity(Gravity.CENTER);
        contentBox.addView(waitingTv, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        h.waitingView = waitingTv;

        // 画面触摸映射 -> 实时发回 VDisplayEngine（支持点击、长按、拖动滑动）
        canvasView.setOnTouchListener(new View.OnTouchListener() {
            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                int vw = v.getWidth();
                int vh = v.getHeight();
                if (vw <= 0 || vh <= 0) {
                    return true;
                }
                int mappedAction;
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        mappedAction = MotionEvent.ACTION_DOWN; // 0
                        break;
                    case MotionEvent.ACTION_MOVE:
                        mappedAction = MotionEvent.ACTION_MOVE; // 2
                        break;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        mappedAction = MotionEvent.ACTION_UP; // 1
                        break;
                    default:
                        return true;
                }

                float nx = Math.max(0f, Math.min(1f, ev.getX() / (float) vw));
                float ny = Math.max(0f, Math.min(1f, ev.getY() / (float) vh));
                int vx;
                int vy;
                if (!h.rotated) {
                    vx = Math.round(nx * h.virtW);
                    vy = Math.round(ny * h.virtH);
                } else {
                    // 画面顺时针旋转了 90° 显示：反向映射回原虚拟屏坐标
                    vx = Math.round(ny * h.virtW);
                    vy = Math.round((1f - nx) * h.virtH);
                }
                vx = Math.max(0, Math.min(h.virtW - 1, vx));
                vy = Math.max(0, Math.min(h.virtH - 1, vy));
                sendControlMsgAsync(h, MSG_TOUCH, vx, vy, mappedAction);
                return true;
            }
        });

        // 右下角自由缩放手柄 (↘)
        TextView resizeHandle = new TextView(ctx);
        resizeHandle.setText("◢");
        resizeHandle.setTextColor(Color.parseColor("#B8FFFFFF"));
        resizeHandle.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        resizeHandle.setGravity(Gravity.BOTTOM | Gravity.END);
        resizeHandle.setPadding(0, 0, dp(ctx, 4), dp(ctx, 2));
        GradientDrawable handleBg = new GradientDrawable();
        handleBg.setColor(Color.parseColor("#55000000"));
        handleBg.setCornerRadius(dpF(ctx, 6));
        resizeHandle.setBackground(handleBg);
        int gripSz = dp(ctx, 26);
        FrameLayout.LayoutParams gripLp = new FrameLayout.LayoutParams(gripSz, gripSz);
        gripLp.gravity = Gravity.BOTTOM | Gravity.END;
        gripLp.rightMargin = dp(ctx, 2);
        gripLp.bottomMargin = dp(ctx, 2);
        contentBox.addView(resizeHandle, gripLp);
        attachResizeDragListener(h, resizeHandle);

        root.addView(contentBox, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, initContentH));

        return h;
    }

    private TextView createControlBtn(Context ctx, String symbol, String bgHex, String fgHex) {
        TextView btn = new TextView(ctx);
        btn.setText(symbol);
        btn.setTextColor(Color.parseColor(fgHex));
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        btn.setTypeface(Typeface.DEFAULT_BOLD);
        btn.setGravity(Gravity.CENTER);
        int sz = dp(ctx, 24);
        btn.setLayoutParams(new LinearLayout.LayoutParams(sz, sz));
        GradientDrawable gd = new GradientDrawable();
        gd.setColor(Color.parseColor(bgHex));
        gd.setCornerRadius(dpF(ctx, 6));
        btn.setBackground(gd);
        return btn;
    }

    private void toggleMinimizeOnMain(PreviewHolder h, boolean minimize) {
        if (h.minimized == minimize) {
            return;
        }
        h.minimized = minimize;
        if (minimize) {
            h.contentBox.setVisibility(View.GONE);
            h.lp.height = h.titleBarHeightPx;
            h.lp.width = Math.max(dp(h.ctx, 180), Math.min(h.contentWidthPx, dp(h.ctx, 220)));
            if (h.minBtn != null) h.minBtn.setText("+");
            safeUpdateLayout(h);
            sendControlMsgAsync(h, MSG_STATE_MINIMIZED, 0, 0, 0);
        } else {
            h.contentBox.setVisibility(View.VISIBLE);
            if (h.minBtn != null) h.minBtn.setText("−");
            applyAspectResizeOnMain(h, h.contentWidthPx);
            sendControlMsgAsync(h, MSG_STATE_RESTORED, 0, 0, 0);
        }
    }

    private void toggleMaximizeOnMain(PreviewHolder h) {
        if (h.minimized) {
            toggleMinimizeOnMain(h, false);
        }
        DisplayMetrics dm = h.ctx.getResources().getDisplayMetrics();
        int screenW = dm != null && dm.widthPixels > 0 ? dm.widthPixels : 720;
        int screenH = dm != null && dm.heightPixels > 0 ? dm.heightPixels : 1280;

        if (!h.maximized) {
            h.savedX = h.lp.x;
            h.savedY = h.lp.y;
            h.savedWidth = h.contentWidthPx;
            h.maximized = true;

            int margin = dp(h.ctx, 12);
            int maxW = screenW - margin * 2;
            int maxContentH = screenH - h.titleBarHeightPx - dp(h.ctx, 56);
            int targetW = maxW;
            int targetH = computeAspectHeight(h.virtW, h.virtH, h.rotated, targetW);
            if (targetH > maxContentH) {
                targetH = maxContentH;
                targetW = computeAspectWidth(h.virtW, h.virtH, h.rotated, targetH);
            }
            h.lp.x = Math.max(0, (screenW - targetW) / 2);
            h.lp.y = dp(h.ctx, 28);
            if (h.maxBtn != null) h.maxBtn.setText("❐");
            applyAspectResizeOnMain(h, targetW);
        } else {
            h.maximized = false;
            h.lp.x = h.savedX;
            h.lp.y = h.savedY;
            if (h.maxBtn != null) h.maxBtn.setText("□");
            applyAspectResizeOnMain(h, h.savedWidth > 0 ? h.savedWidth : dp(h.ctx, 240));
        }
    }

    private void applyAspectResizeOnMain(PreviewHolder h, int newWidthPx) {
        DisplayMetrics dm = h.ctx.getResources().getDisplayMetrics();
        int screenW = dm != null && dm.widthPixels > 0 ? dm.widthPixels : 720;
        int screenH = dm != null && dm.heightPixels > 0 ? dm.heightPixels : 1280;

        int minW = dp(h.ctx, 150);
        int maxW = Math.max(minW, screenW - dp(h.ctx, 16));
        int w = Math.max(minW, Math.min(maxW, newWidthPx));
        int ch = computeAspectHeight(h.virtW, h.virtH, h.rotated, w);

        int maxContentH = Math.max(dp(h.ctx, 140), screenH - h.titleBarHeightPx - dp(h.ctx, 40));
        if (ch > maxContentH) {
            ch = maxContentH;
            w = Math.max(minW, computeAspectWidth(h.virtW, h.virtH, h.rotated, ch));
        }

        h.contentWidthPx = w;
        h.contentHeightPx = ch;
        if (!h.minimized) {
            ViewGroup.LayoutParams clp = h.contentBox.getLayoutParams();
            clp.width = ViewGroup.LayoutParams.MATCH_PARENT;
            clp.height = ch;
            h.contentBox.setLayoutParams(clp);
            h.lp.width = w;
            h.lp.height = h.titleBarHeightPx + ch;
            safeUpdateLayout(h);
        }
    }

    private void attachMoveDragListener(final PreviewHolder h, View handle) {
        handle.setOnTouchListener(new View.OnTouchListener() {
            private float downRawX, downRawY;
            private int startX, startY;

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downRawX = ev.getRawX();
                        downRawY = ev.getRawY();
                        startX = h.lp.x;
                        startY = h.lp.y;
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        h.lp.x = startX + Math.round(ev.getRawX() - downRawX);
                        h.lp.y = startY + Math.round(ev.getRawY() - downRawY);
                        safeUpdateLayout(h);
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    private void attachResizeDragListener(final PreviewHolder h, View handle) {
        handle.setOnTouchListener(new View.OnTouchListener() {
            private float downRawX, downRawY;
            private int startW;

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downRawX = ev.getRawX();
                        downRawY = ev.getRawY();
                        startW = h.contentWidthPx;
                        h.maximized = false;
                        if (h.maxBtn != null) h.maxBtn.setText("□");
                        return true;
                    case MotionEvent.ACTION_MOVE: {
                        int dx = Math.round(ev.getRawX() - downRawX);
                        int dy = Math.round(ev.getRawY() - downRawY);
                        // 综合水平与垂直拖动分量，拖右下角手势更跟手
                        int delta = Math.abs(dx) >= Math.abs(dy) ? dx : Math.round(dy * ((float) h.contentWidthPx / Math.max(1f, (float) h.contentHeightPx)));
                        applyAspectResizeOnMain(h, startW + delta);
                        return true;
                    }
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    // ==================== 本地回环画面帧流 + 触摸事件回传通道 ====================

    private void startStreamServer(final PreviewHolder h) throws Exception {
        final ServerSocket ss = new ServerSocket(0, 2, InetAddress.getByName("127.0.0.1"));
        h.serverSocket = ss;
        h.streamPort = ss.getLocalPort();

        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                while (!h.destroyed) {
                    Socket s = null;
                    try {
                        s = ss.accept();
                        s.setTcpNoDelay(true);
                        h.streamSocket = s;
                        synchronized (h.outLock) {
                            h.controlOut = new DataOutputStream(s.getOutputStream());
                        }
                        DataInputStream dis = new DataInputStream(new BufferedInputStream(s.getInputStream(), 65536));
                        while (!h.destroyed) {
                            int len = dis.readInt();
                            if (len <= 0 || len > 8 * 1024 * 1024) {
                                break;
                            }
                            byte[] jpeg = new byte[len];
                            dis.readFully(jpeg);
                            if (h.minimized || !h.attached) {
                                continue;
                            }
                            final Bitmap raw = BitmapFactory.decodeByteArray(jpeg, 0, len);
                            if (raw == null) {
                                continue;
                            }
                            final Bitmap displayBmp;
                            if (h.rotated) {
                                Matrix m = new Matrix();
                                m.postRotate(90f);
                                displayBmp = Bitmap.createBitmap(raw, 0, 0, raw.getWidth(), raw.getHeight(), m, false);
                                if (displayBmp != raw) {
                                    raw.recycle();
                                }
                            } else {
                                displayBmp = raw;
                            }
                            mainHandler.post(new Runnable() {
                                @Override
                                public void run() {
                                    if (h.destroyed) {
                                        displayBmp.recycle();
                                        return;
                                    }
                                    Bitmap old = h.lastBitmap;
                                    h.lastBitmap = displayBmp;
                                    h.canvasView.setImageBitmap(displayBmp);
                                    if (h.waitingView != null && h.waitingView.getVisibility() == View.VISIBLE) {
                                        h.waitingView.setVisibility(View.GONE);
                                    }
                                    if (old != null && old != displayBmp && !old.isRecycled()) {
                                        old.recycle();
                                    }
                                }
                            });
                        }
                    } catch (Throwable ignored) {
                    } finally {
                        synchronized (h.outLock) {
                            h.controlOut = null;
                        }
                        if (s != null) {
                            try { s.close(); } catch (Throwable ignored) {}
                        }
                        if (h.streamSocket == s) {
                            h.streamSocket = null;
                        }
                    }
                }
            }
        }, "autoplay-vdisp-preview-" + h.displayId);
        t.setDaemon(true);
        t.start();
    }

    private void sendControlMsgAsync(final PreviewHolder h, final int type, final int x, final int y, final int action) {
        h.controlExecutor.execute(new Runnable() {
            @Override
            public void run() {
                synchronized (h.outLock) {
                    if (h.controlOut == null) {
                        return;
                    }
                    try {
                        h.controlOut.writeInt(type);
                        h.controlOut.writeInt(x);
                        h.controlOut.writeInt(y);
                        h.controlOut.writeInt(action);
                        h.controlOut.flush();
                    } catch (Throwable ignored) {
                    }
                }
            }
        });
    }

    // ==================== WindowManager 工具 ====================

    private WindowManager.LayoutParams createLayoutParams(Context ctx, int width, int height) {
        int type = (Build.VERSION.SDK_INT >= 26) ? TYPE_APPLICATION_OVERLAY : TYPE_PHONE;
        int flags = WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                | WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL;
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                width, height, type, flags, PixelFormat.TRANSLUCENT);
        if (!uiEngine.isUsingHostAppContext() && Process.myUid() == 2000) {
            lp.packageName = "com.android.shell";
        } else {
            lp.packageName = ctx.getPackageName();
        }
        return lp;
    }

    private void attachWindowOnMain(PreviewHolder h) {
        if (h.attached) return;
        int[] types = (Build.VERSION.SDK_INT >= 26)
                ? new int[]{TYPE_APPLICATION_OVERLAY, TYPE_SYSTEM_ALERT}
                : new int[]{TYPE_PHONE, TYPE_SYSTEM_ALERT};
        Throwable last = null;
        for (int t : types) {
            h.lp.type = t;
            try {
                h.wm.addView(h.rootView, h.lp);
                h.attached = true;
                return;
            } catch (Throwable e) {
                last = e;
                try { h.wm.removeViewImmediate(h.rootView); } catch (Throwable ignored) {}
            }
        }
        throw new RuntimeException("挂载虚拟屏预览窗口失败: " + (last != null ? last.getMessage() : "unknown"));
    }

    private void destroyHolderOnMain(PreviewHolder h) {
        h.destroyed = true;
        if (h.attached) {
            h.attached = false;
            try {
                h.wm.removeViewImmediate(h.rootView);
            } catch (Throwable ignored) {
            }
        }
        if (h.serverSocket != null) {
            try { h.serverSocket.close(); } catch (Throwable ignored) {}
        }
        if (h.streamSocket != null) {
            try { h.streamSocket.close(); } catch (Throwable ignored) {}
        }
        h.controlExecutor.shutdownNow();
        if (h.lastBitmap != null && !h.lastBitmap.isRecycled()) {
            h.lastBitmap.recycle();
            h.lastBitmap = null;
        }
    }

    private void safeUpdateLayout(PreviewHolder h) {
        if (!h.attached) return;
        try {
            h.wm.updateViewLayout(h.rootView, h.lp);
        } catch (Throwable ignored) {
        }
    }

    private <T> T runOnMainSync(final Callable<T> task) throws Exception {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return task.call();
        }
        final CountDownLatch latch = new CountDownLatch(1);
        final AtomicReference<T> res = new AtomicReference<>();
        final AtomicReference<Throwable> err = new AtomicReference<>();
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                try {
                    res.set(task.call());
                } catch (Throwable t) {
                    err.set(t);
                } finally {
                    latch.countDown();
                }
            }
        });
        if (!latch.await(10, TimeUnit.SECONDS)) {
            throw new RuntimeException("预览窗主线程执行超时");
        }
        if (err.get() != null) {
            Throwable t = err.get();
            if (t instanceof Exception) throw (Exception) t;
            throw new RuntimeException(t);
        }
        return res.get();
    }

    private static int computeAspectHeight(int virtW, int virtH, boolean rotated, int targetW) {
        double srcW = rotated ? virtH : virtW;
        double srcH = rotated ? virtW : virtH;
        return Math.max(80, (int) Math.round(targetW * (srcH / Math.max(1.0, srcW))));
    }

    private static int computeAspectWidth(int virtW, int virtH, boolean rotated, int targetH) {
        double srcW = rotated ? virtH : virtW;
        double srcH = rotated ? virtW : virtH;
        return Math.max(80, (int) Math.round(targetH * (srcW / Math.max(1.0, srcH))));
    }

    private static int dp(Context ctx, float v) {
        return Math.round(dpF(ctx, v));
    }

    private static float dpF(Context ctx, float v) {
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        return v * (dm != null ? dm.density : 2.0f);
    }

    private static final class PreviewHolder {
        final int displayId;
        final int virtW;
        final int virtH;
        boolean rotated;
        String title;
        final Context ctx;
        final WindowManager wm;

        WindowManager.LayoutParams lp;
        View rootView;
        FrameLayout contentBox;
        ImageView canvasView;
        TextView waitingView;
        TextView titleView;
        TextView minBtn;
        TextView maxBtn;
        Bitmap lastBitmap;

        int titleBarHeightPx;
        int contentWidthPx;
        int contentHeightPx;
        int savedX, savedY, savedWidth;
        boolean attached;
        boolean minimized;
        boolean maximized;
        volatile boolean destroyed;

        int streamPort;
        ServerSocket serverSocket;
        volatile Socket streamSocket;
        final Object outLock = new Object();
        DataOutputStream controlOut;
        final java.util.concurrent.ExecutorService controlExecutor =
                java.util.concurrent.Executors.newSingleThreadExecutor();

        PreviewHolder(int displayId, int virtW, int virtH, boolean rotated, String title, Context ctx, WindowManager wm) {
            this.displayId = displayId;
            this.virtW = virtW;
            this.virtH = virtH;
            this.rotated = rotated;
            this.title = title;
            this.ctx = ctx;
            this.wm = wm;
        }
    }
}
