package com.autoplay.engine.ui;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.text.Layout;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.StaticLayout;
import android.text.TextPaint;
import android.text.TextUtils;
import android.text.style.ForegroundColorSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.Callable;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

/**
 * 多实例原生悬浮 HUD 显示管理器（Android 7~14 app_process 与 Android 15+ AutoPlayUIHost 共享）。
 *
 * 特性：
 *  1) 支持同时创建多个独立 HUD 实例（hud_1, hud_2, ...）；
 *  2) 绝对坐标与尺寸定位 (x1, y1, x2, y2)，完全点击穿透 (FLAG_NOT_TOUCHABLE | FLAG_NOT_FOCUSABLE)，不遮挡操作；
 *  3) 背景色与文字色同时支持 "#RRGGBB" 及 CSS/Go 风格 "#RRGGBBAA"（自动转为 Android ARGB）；
 *  4) 多色富文本渲染（SpannableStringBuilder + ForegroundColorSpan），零重绘闪烁；
 *  5) 进程退出时 destroyAll() 自动卸载所有 HUD，零窗口残留。
 */
public final class HudManager {

    private static final int TYPE_APPLICATION_OVERLAY = 2038;
    private static final int TYPE_SECURE_SYSTEM_OVERLAY = 2015;
    private static final int TYPE_PHONE = 2002;
    private static final int TYPE_SYSTEM_ALERT = 2003;
    private static volatile boolean shellOverlayOpAttempted = false;

    private final NativeUiEngine uiEngine;
    private final Handler mainHandler;
    private final AtomicInteger seq = new AtomicInteger(1);
    private final Map<String, HudHolder> huds = new ConcurrentHashMap<>();
    private final Map<Integer, CanvasOverlayHolder> canvasOverlays = new ConcurrentHashMap<>();

    public HudManager(NativeUiEngine uiEngine) {
        this.uiEngine = uiEngine;
        this.mainHandler = new Handler(Looper.getMainLooper());
    }

    public JSONObject createHud(String jsonSpec) throws Exception {
        JSONObject req = (jsonSpec == null || jsonSpec.isEmpty()) ? new JSONObject() : new JSONObject(jsonSpec);
        int displayId = req.optInt("displayId", 0);
        String hudId = "hud_" + seq.getAndIncrement();
        HudHolder h = new HudHolder(hudId, displayId);
        huds.put(hudId, h);

        JSONObject resp = new JSONObject();
        resp.put("hudId", hudId);
        return resp;
    }

    public boolean setPosition(String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.get(req.optString("hudId", ""));
        if (h == null || h.destroyed) return false;

        final int x1 = req.optInt("x1", 50);
        final int y1 = req.optInt("y1", 100);
        final int x2 = req.optInt("x2", x1 + 300);
        final int y2 = req.optInt("y2", y1 + 50);
        h.x1 = x1;
        h.y1 = y1;
        h.width = Math.max(16, x2 - x1);
        h.height = Math.max(16, y2 - y1);

        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                if (h.attached && h.wm != null && h.container != null && h.lp != null) {
                    h.lp.x = h.x1;
                    h.lp.y = h.y1;
                    h.lp.width = h.width;
                    h.lp.height = h.height;
                    try {
                        h.wm.updateViewLayout(h.container, h.lp);
                    } catch (Throwable ignored) {
                    }
                }
                return true;
            }
        });
    }

    public boolean setBackgroundColor(String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.get(req.optString("hudId", ""));
        if (h == null || h.destroyed) return false;

        h.bgColor = parseHudColor(req.optString("color", "#2D2D30CC"), 0xCC2D2D30);
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                if (h.bgDrawable != null) {
                    h.bgDrawable.setColor(h.bgColor);
                }
                return true;
            }
        });
    }

    public boolean setTextSize(String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.get(req.optString("hudId", ""));
        if (h == null || h.destroyed) return false;

        final float px = Math.max(8f, (float) req.optDouble("size", 36.0) * 0.82f);
        h.textSizePx = px;
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                if (h.textView != null) {
                    h.textView.setTextSize(TypedValue.COMPLEX_UNIT_PX, h.textSizePx);
                }
                return true;
            }
        });
    }

    public boolean setText(String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.get(req.optString("hudId", ""));
        if (h == null || h.destroyed) return false;

        JSONArray items = req.optJSONArray("items");
        final SpannableStringBuilder ssb = new SpannableStringBuilder();
        if (items != null) {
            for (int i = 0; i < items.length(); i++) {
                JSONObject item = items.optJSONObject(i);
                if (item == null) continue;
                String text = item.optString("text", "");
                if (text.isEmpty()) continue;
                String colorStr = item.optString("color", "#FFFFFF");
                int argb = parseHudColor(colorStr, Color.WHITE);
                int start = ssb.length();
                ssb.append(text);
                ssb.setSpan(new ForegroundColorSpan(argb), start, ssb.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
        }
        h.lastText = ssb;

        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() throws Exception {
                if (h.destroyed) return false;
                // 若未主动调用 Hide()，首次 SetText 时自动挂载展示（兼容直接 SetPosition+SetText 循环用法）
                if (!h.explicitlyHidden && !h.attached) {
                    attachHudOnMain(h);
                }
                if (h.textView != null) {
                    h.textView.setText(h.lastText);
                }
                return true;
            }
        });
    }

    public boolean showHud(String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.get(req.optString("hudId", ""));
        if (h == null || h.destroyed) return false;

        h.explicitlyHidden = false;
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() throws Exception {
                if (h.destroyed) return false;
                if (!h.attached) {
                    attachHudOnMain(h);
                } else if (h.container != null) {
                    h.container.setVisibility(View.VISIBLE);
                    h.visible = true;
                }
                return h.visible;
            }
        });
    }

    public boolean hideHud(String jsonSpec) throws Exception {
        final JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.get(req.optString("hudId", ""));
        if (h == null || h.destroyed) return false;

        h.explicitlyHidden = true;
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                if (h.container != null) {
                    h.container.setVisibility(View.GONE);
                }
                h.visible = false;
                return true;
            }
        });
    }

    public boolean isVisible(String jsonSpec) throws Exception {
        JSONObject req = new JSONObject(jsonSpec);
        HudHolder h = huds.get(req.optString("hudId", ""));
        return h != null && !h.destroyed && h.attached && h.visible;
    }

    public boolean destroyHud(String jsonSpec) throws Exception {
        JSONObject req = new JSONObject(jsonSpec);
        final HudHolder h = huds.remove(req.optString("hudId", ""));
        if (h == null) return false;
        h.destroyed = true;
        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                detachHudOnMain(h);
                return true;
            }
        });
    }

    public boolean drawCanvas(String jsonSpec) throws Exception {
        final JSONObject req = (jsonSpec == null || jsonSpec.isEmpty()) ? new JSONObject() : new JSONObject(jsonSpec);
        final int displayId = req.optInt("displayId", 0);
        final JSONArray items = req.optJSONArray("items");
        final List<CanvasCmd> parsed = parseCanvasCommands(items);

        // 已挂载时走异步主线程投递，不阻塞 RPC 线程与目标 App 交互，彻底消除卡顿
        final CanvasOverlayHolder existing = canvasOverlays.get(displayId);
        if (existing != null && existing.attached && existing.view != null) {
            final CanvasOverlayView viewRef = existing.view;
            mainHandler.post(new Runnable() {
                @Override
                public void run() {
                    viewRef.setCommands(parsed);
                }
            });
            return true;
        }

        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() throws Exception {
                CanvasOverlayHolder holder = canvasOverlays.get(displayId);
                if (holder == null || !holder.attached || holder.view == null) {
                    holder = attachCanvasOnMain(displayId);
                    canvasOverlays.put(displayId, holder);
                }
                holder.view.setCommands(parsed);
                return true;
            }
        });
    }

    public boolean clearCanvas(String jsonSpec) throws Exception {
        final JSONObject req = (jsonSpec == null || jsonSpec.isEmpty()) ? new JSONObject() : new JSONObject(jsonSpec);
        final int displayId = req.optInt("displayId", 0);
        final boolean destroy = req.optBoolean("destroy", false);

        return runOnMainSync(new Callable<Boolean>() {
            @Override
            public Boolean call() {
                CanvasOverlayHolder holder = destroy ? canvasOverlays.remove(displayId) : canvasOverlays.get(displayId);
                if (holder == null) return true;
                if (destroy) {
                    detachCanvasOnMain(holder);
                } else if (holder.view != null) {
                    holder.view.setCommands(new ArrayList<CanvasCmd>());
                }
                return true;
            }
        });
    }

    public void destroyAll() {
        final List<HudHolder> all = new ArrayList<>(huds.values());
        huds.clear();
        for (HudHolder h : all) {
            h.destroyed = true;
        }
        final List<CanvasOverlayHolder> allCanvases = new ArrayList<>(canvasOverlays.values());
        canvasOverlays.clear();
        try {
            runOnMainSync(new Callable<Void>() {
                @Override
                public Void call() {
                    for (HudHolder h : all) {
                        detachHudOnMain(h);
                    }
                    for (CanvasOverlayHolder c : allCanvases) {
                        detachCanvasOnMain(c);
                    }
                    return null;
                }
            });
        } catch (Throwable ignored) {
        }
    }

    // ==================== 主线程视图构建与窗口挂载 ====================

    private void attachHudOnMain(HudHolder h) throws Exception {
        Context ctx = uiEngine.getHostContextForDisplay(h.displayId);
        WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
        if (wm == null) {
            throw new IllegalStateException("无法获取 WindowManager");
        }

        FrameLayout box = new FrameLayout(ctx);
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(h.bgColor);
        bg.setCornerRadius(dp(ctx, 6));
        box.setBackground(bg);
        int padH = dp(ctx, 8);
        int padV = dp(ctx, 2);
        box.setPadding(padH, padV, padH, padV);

        TextView tv = new TextView(ctx);
        tv.setTextColor(Color.WHITE);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_PX, h.textSizePx);
        tv.setIncludeFontPadding(false);
        tv.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        if (h.lastText != null) {
            tv.setText(h.lastText);
        }
        box.addView(tv, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
        ));

        int flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS;

        int type = (Build.VERSION.SDK_INT >= 26) ? TYPE_APPLICATION_OVERLAY : TYPE_PHONE;
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                h.width, h.height, type, flags, PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.TOP | Gravity.START;
        lp.x = h.x1;
        lp.y = h.y1;
        lp.setTitle("AutoPlayHUD_" + h.hudId);
        if (Build.VERSION.SDK_INT >= 28) {
            lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }

        addViewWithFallback(wm, box, lp);
        h.wm = wm;
        h.container = box;
        h.bgDrawable = bg;
        h.textView = tv;
        h.lp = lp;
        h.attached = true;
        h.visible = true;
    }

    private void detachHudOnMain(HudHolder h) {
        h.visible = false;
        if (h.attached && h.wm != null && h.container != null) {
            try {
                h.wm.removeViewImmediate(h.container);
            } catch (Throwable ignored) {
                try { h.wm.removeView(h.container); } catch (Throwable ignored2) {}
            }
        }
        h.attached = false;
        h.container = null;
        h.textView = null;
        h.bgDrawable = null;
        h.wm = null;
    }

    private static void ensureShellOverlayOp() {
        if (shellOverlayOpAttempted) return;
        shellOverlayOpAttempted = true;
        if (android.os.Process.myUid() != 2000) return;
        try {
            Process p = new ProcessBuilder("appops", "set", "com.android.shell", "SYSTEM_ALERT_WINDOW", "allow")
                    .redirectErrorStream(true)
                    .start();
            p.waitFor(2, TimeUnit.SECONDS);
            p.destroy();
        } catch (Throwable ignored) {
        }
    }

    private static void addViewWithFallback(WindowManager wm, View view, WindowManager.LayoutParams lp) {
        ensureShellOverlayOp();
        int[] types = (Build.VERSION.SDK_INT >= 26)
                ? new int[]{TYPE_APPLICATION_OVERLAY, TYPE_SECURE_SYSTEM_OVERLAY, TYPE_SYSTEM_ALERT, TYPE_PHONE}
                : new int[]{TYPE_PHONE, TYPE_SYSTEM_ALERT, TYPE_APPLICATION_OVERLAY};
        RuntimeException lastErr = null;
        for (int t : types) {
            lp.type = t;
            try {
                wm.addView(view, lp);
                return;
            } catch (RuntimeException e) {
                lastErr = e;
            }
        }
        if (lastErr != null) throw lastErr;
    }

    /**
     * 解析颜色字符串：
     *  - "#RRGGBB"   -> 0xFFRRGGBB
     *  - "#RRGGBBAA" -> 0xAARRGGBB（兼容 AutoGo / CSS RGBA 格式，如 "#00000080" 为半透明黑）
     *  - "#RGB"      -> 展开为 6 位不透明色
     */
    public static int parseHudColor(String raw, int fallback) {
        if (raw == null) return fallback;
        String s = raw.trim();
        if (s.startsWith("#")) s = s.substring(1);
        else if (s.startsWith("0x") || s.startsWith("0X")) s = s.substring(2);
        try {
            if (s.length() == 6) {
                int rgb = (int) Long.parseLong(s, 16);
                return 0xFF000000 | rgb;
            }
            if (s.length() == 8) {
                long rgba = Long.parseLong(s, 16);
                int r = (int) ((rgba >> 24) & 0xFF);
                int g = (int) ((rgba >> 16) & 0xFF);
                int b = (int) ((rgba >> 8) & 0xFF);
                int a = (int) (rgba & 0xFF);
                return (a << 24) | (r << 16) | (g << 8) | b;
            }
            if (s.length() == 3) {
                int r = Integer.parseInt(s.substring(0, 1), 16) * 17;
                int g = Integer.parseInt(s.substring(1, 2), 16) * 17;
                int b = Integer.parseInt(s.substring(2, 3), 16) * 17;
                return Color.rgb(r, g, b);
            }
            return Color.parseColor(raw);
        } catch (Throwable ignored) {
            return fallback;
        }
    }

    private static int dp(Context ctx, float dp) {
        float d = ctx.getResources().getDisplayMetrics().density;
        return Math.round(dp * (d > 0 ? d : 2f));
    }

    private <T> T runOnMainSync(final Callable<T> task) throws Exception {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            return task.call();
        }
        final CountDownLatch latch = new CountDownLatch(1);
        final AtomicReference<T> result = new AtomicReference<>();
        final AtomicReference<Throwable> err = new AtomicReference<>();
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                try {
                    result.set(task.call());
                } catch (Throwable t) {
                    err.set(t);
                } finally {
                    latch.countDown();
                }
            }
        });
        if (!latch.await(10, TimeUnit.SECONDS)) {
            throw new IllegalStateException("HUD 主线程操作超时");
        }
        if (err.get() != null) {
            Throwable t = err.get();
            throw (t instanceof Exception) ? (Exception) t : new RuntimeException(t);
        }
        return result.get();
    }

    private CanvasOverlayHolder attachCanvasOnMain(int displayId) throws Exception {
        Context ctx = uiEngine.getHostContextForDisplay(displayId);
        WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
        if (wm == null) {
            throw new IllegalStateException("无法获取 WindowManager");
        }

        CanvasOverlayView view = new CanvasOverlayView(ctx);
        int flags = WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                | WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                | WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS;

        int type = (Build.VERSION.SDK_INT >= 26) ? TYPE_APPLICATION_OVERLAY : TYPE_PHONE;
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.MATCH_PARENT,
                type,
                flags,
                PixelFormat.TRANSLUCENT
        );
        lp.gravity = Gravity.TOP | Gravity.START;
        lp.x = 0;
        lp.y = 0;
        lp.setTitle("AutoPlayCanvas_" + displayId);
        if (Build.VERSION.SDK_INT >= 31 && uiEngine.isUsingHostAppContext()) {
            // Android 12+ Untrusted Touch Blocking 阈值为 0.80f：
            // 宿主 App 渲染全屏点击穿透画布时将窗口 alpha 设为 0.78f，确保真实手指 100% 穿透到底层应用
            lp.alpha = 0.78f;
        }
        if (Build.VERSION.SDK_INT >= 28) {
            lp.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }

        addViewWithFallback(wm, view, lp);
        CanvasOverlayHolder holder = new CanvasOverlayHolder(displayId);
        holder.wm = wm;
        holder.view = view;
        holder.attached = true;
        return holder;
    }

    private void detachCanvasOnMain(CanvasOverlayHolder holder) {
        if (holder != null && holder.attached && holder.wm != null && holder.view != null) {
            try {
                holder.wm.removeViewImmediate(holder.view);
            } catch (Throwable ignored) {
                try { holder.wm.removeView(holder.view); } catch (Throwable ignored2) {}
            }
        }
        if (holder != null) {
            holder.attached = false;
            holder.view = null;
            holder.wm = null;
        }
    }

    private static List<CanvasCmd> parseCanvasCommands(JSONArray items) {
        List<CanvasCmd> list = new ArrayList<>();
        if (items == null) return list;
        for (int i = 0; i < items.length(); i++) {
            JSONObject obj = items.optJSONObject(i);
            if (obj == null) continue;
            CanvasCmd c = new CanvasCmd();
            c.type = obj.optString("type", "rect");
            c.x1 = (float) obj.optDouble("x1", 0);
            c.y1 = (float) obj.optDouble("y1", 0);
            c.x2 = (float) obj.optDouble("x2", 0);
            c.y2 = (float) obj.optDouble("y2", 0);
            c.cx = (float) obj.optDouble("cx", 0);
            c.cy = (float) obj.optDouble("cy", 0);
            c.r = (float) obj.optDouble("r", 0);
            c.radius = (float) obj.optDouble("radius", 0);
            c.fill = parseHudColor(obj.optString("fill", ""), 0);
            c.stroke = parseHudColor(obj.optString("stroke", ""), 0);
            c.strokeWidth = (float) obj.optDouble("strokeWidth", 2.0);
            c.text = obj.optString("text", "");
            c.textColor = parseHudColor(obj.optString("textColor", "#FFFFFFFF"), Color.WHITE);
            c.textSize = (float) obj.optDouble("textSize", 28.0);
            c.align = obj.optString("align", "left");
            c.bold = obj.optBoolean("bold", false);
            c.padH = (float) obj.optDouble("padH", 12.0);
            c.multiLine = obj.optBoolean("multiLine", false);
            list.add(c);
        }
        return list;
    }

    private static final class CanvasCmd {
        String type;
        float x1, y1, x2, y2;
        float cx, cy, r;
        float radius;
        int fill;
        int stroke;
        float strokeWidth;
        String text;
        int textColor;
        float textSize;
        String align;
        boolean bold;
        float padH;
        boolean multiLine;
    }

    private static final class CanvasOverlayHolder {
        final int displayId;
        volatile boolean attached = false;
        WindowManager wm;
        CanvasOverlayView view;

        CanvasOverlayHolder(int displayId) {
            this.displayId = displayId;
        }
    }

    private static final class CanvasOverlayView extends View {
        private List<CanvasCmd> cmds = new ArrayList<>();
        private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final TextPaint textPaint = new TextPaint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rectF = new RectF();
        private final int[] locOnScreen = new int[2];

        CanvasOverlayView(Context ctx) {
            super(ctx);
            fillPaint.setStyle(Paint.Style.FILL);
            strokePaint.setStyle(Paint.Style.STROKE);
        }

        void setCommands(List<CanvasCmd> list) {
            this.cmds = (list != null) ? list : new ArrayList<CanvasCmd>();
            invalidate();
        }

        @Override
        @SuppressWarnings("deprecation")
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            if (cmds == null || cmds.isEmpty()) return;

            getLocationOnScreen(locOnScreen);
            canvas.save();
            if (locOnScreen[0] != 0 || locOnScreen[1] != 0) {
                canvas.translate(-locOnScreen[0], -locOnScreen[1]);
            }

            for (int i = 0; i < cmds.size(); i++) {
                CanvasCmd c = cmds.get(i);
                if ("line".equals(c.type)) {
                    if (c.stroke != 0) {
                        strokePaint.setColor(c.stroke);
                        strokePaint.setStrokeWidth(Math.max(1f, c.strokeWidth));
                        canvas.drawLine(c.x1, c.y1, c.x2, c.y2, strokePaint);
                    }
                    continue;
                }

                if ("circle".equals(c.type)) {
                    if (c.fill != 0) {
                        fillPaint.setColor(c.fill);
                        canvas.drawCircle(c.cx, c.cy, c.r, fillPaint);
                    }
                    if (c.stroke != 0 && c.strokeWidth > 0f) {
                        strokePaint.setColor(c.stroke);
                        strokePaint.setStrokeWidth(c.strokeWidth);
                        canvas.drawCircle(c.cx, c.cy, c.r, strokePaint);
                    }
                    if (c.text != null && !c.text.isEmpty()) {
                        textPaint.setColor(c.textColor);
                        textPaint.setTextSize(Math.max(10f, c.textSize));
                        textPaint.setTypeface(c.bold ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
                        textPaint.setTextAlign(Paint.Align.CENTER);
                        Paint.FontMetrics fm = textPaint.getFontMetrics();
                        float baseY = c.cy - (fm.ascent + fm.descent) * 0.5f;
                        canvas.drawText(c.text, c.cx, baseY, textPaint);
                    }
                    continue;
                }

                // Default: "rect"
                rectF.set(c.x1, c.y1, c.x2, c.y2);
                if (c.fill != 0) {
                    fillPaint.setColor(c.fill);
                    if (c.radius > 0f) {
                        canvas.drawRoundRect(rectF, c.radius, c.radius, fillPaint);
                    } else {
                        canvas.drawRect(rectF, fillPaint);
                    }
                }
                if (c.stroke != 0 && c.strokeWidth > 0f) {
                    strokePaint.setColor(c.stroke);
                    strokePaint.setStrokeWidth(c.strokeWidth);
                    if (c.radius > 0f) {
                        canvas.drawRoundRect(rectF, c.radius, c.radius, strokePaint);
                    } else {
                        canvas.drawRect(rectF, strokePaint);
                    }
                }
                if (c.text != null && !c.text.isEmpty()) {
                    float boxW = Math.max(4f, c.x2 - c.x1);
                    float boxH = Math.max(4f, c.y2 - c.y1);
                    float pad = Math.min(c.padH, boxW * 0.2f);
                    float availW = Math.max(4f, boxW - pad * 2f);

                    textPaint.setColor(c.textColor);
                    textPaint.setTextSize(Math.max(10f, c.textSize));
                    textPaint.setTypeface(c.bold ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);

                    canvas.save();
                    canvas.clipRect(c.x1, c.y1, c.x2, c.y2);
                    if (c.multiLine && boxH >= c.textSize * 1.8f) {
                        textPaint.setTextAlign(Paint.Align.LEFT);
                        Layout.Alignment alignment = Layout.Alignment.ALIGN_NORMAL;
                        if ("center".equals(c.align)) alignment = Layout.Alignment.ALIGN_CENTER;
                        else if ("right".equals(c.align)) alignment = Layout.Alignment.ALIGN_OPPOSITE;
                        StaticLayout sl = new StaticLayout(
                                c.text, textPaint, Math.max(1, (int) availW), alignment, 1.05f, 0f, false);
                        float dy = c.y1 + Math.max(2f, (boxH - sl.getHeight()) * 0.5f);
                        canvas.translate(c.x1 + pad, dy);
                        sl.draw(canvas);
                    } else {
                        CharSequence ell = TextUtils.ellipsize(c.text, textPaint, availW, TextUtils.TruncateAt.END);
                        Paint.FontMetrics fm = textPaint.getFontMetrics();
                        float baseY = (c.y1 + c.y2) * 0.5f - (fm.ascent + fm.descent) * 0.5f;
                        float tx;
                        if ("center".equals(c.align)) {
                            textPaint.setTextAlign(Paint.Align.CENTER);
                            tx = (c.x1 + c.x2) * 0.5f;
                        } else if ("right".equals(c.align)) {
                            textPaint.setTextAlign(Paint.Align.RIGHT);
                            tx = c.x2 - pad;
                        } else {
                            textPaint.setTextAlign(Paint.Align.LEFT);
                            tx = c.x1 + pad;
                        }
                        canvas.drawText(ell, 0, ell.length(), tx, baseY, textPaint);
                    }
                    canvas.restore();
                }
            }
            canvas.restore();
        }
    }

    private static final class HudHolder {
        final String hudId;
        final int displayId;

        int x1 = 50;
        int y1 = 100;
        int width = 300;
        int height = 56;
        int bgColor = 0xCC2D2D30;
        float textSizePx = 36f;
        CharSequence lastText = "";

        volatile boolean attached = false;
        volatile boolean visible = false;
        volatile boolean explicitlyHidden = false;
        volatile boolean destroyed = false;

        WindowManager wm;
        FrameLayout container;
        GradientDrawable bgDrawable;
        TextView textView;
        WindowManager.LayoutParams lp;

        HudHolder(String hudId, int displayId) {
            this.hudId = hudId;
            this.displayId = displayId;
        }
    }
}
