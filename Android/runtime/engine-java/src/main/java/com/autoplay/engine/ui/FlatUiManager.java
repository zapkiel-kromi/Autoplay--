package com.autoplay.engine.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ColorFilter;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.os.Build;
import android.text.Editable;
import android.text.InputType;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.Base64;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.webkit.JavascriptInterface;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.PopupWindow;
import android.widget.ProgressBar;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.ScrollView;
import android.widget.SeekBar;
import android.widget.Switch;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.Callable;

/**
 * 扁平函数式 Android 原生悬浮 UI 引擎（懒人精灵风格，零嵌套表 DSL）。
 *
 * 完整支持：
 *  - newLayout / newRow(含 gid) / show(底部控制栏、标题栏、位置) / dismiss
 *  - beginUiQueue / endUiQueue（通过 NUI_FLAT_BATCH 一次主线程事务批量构建）
 *  - addButton / addTextView / addEditText / addCheckBox / addRadioGroup / addSpinner
 *  - addImageView / addLine / addTabView / addTab / addWebView / callJs / addTableView
 *  - TableView 全套增删查改与样式配置
 *  - setButton / setTextView / setEditText / setEditHintText / setCheckBox / setRadioGroup
 *  - setSpinner / setImageView / setImageViewEx / setLine / setWebView
 *  - setText / setTextColor / setTextSize / setAutoFitSize / setBackground
 *  - setTitleText / setTitleBackground / setEnable / setFullScreen / setGravity
 *  - setInputType / setPadding / setVisiblity / setRowVisibleByGid
 *  - getText / getTextColor / getValue / getData / getEnable / getVisible
 *  - saveProfile / loadProfile
 *  - onClick / onChange / onClose / onBackEvent / WebView window.bridge.callLua
 */
public final class FlatUiManager {

    private static final int COLOR_SURFACE_BG   = 0xF21B202C;
    private static final int COLOR_TITLE_BG     = 0xFF232A3A;
    private static final int COLOR_BOTTOM_BG    = 0xFF1F2534;
    private static final int COLOR_BORDER       = 0x33FFFFFF;
    private static final int COLOR_ACCENT       = 0xFF2F80ED;
    private static final int COLOR_BTN_BG       = 0xFF2E384D;
    private static final int COLOR_INPUT_BG     = 0xFF141822;
    private static final int COLOR_TEXT_PRIMARY = 0xFFF1F5FB;
    private static final int COLOR_TEXT_HINT    = 0xFF8C97AB;
    private static final int COLOR_LINE_DEFAULT = 0x557B879E;
    private static final int COLOR_TAB_BG       = 0xFF252D3F;
    private static final int COLOR_TAB_ACTIVE   = 0xFF2F80ED;

    private final NativeUiEngine engine;

    // 全部布局（按名称索引）
    private final Map<String, LayoutHolder> layouts = new LinkedHashMap<>();
    // 可容纳子控件的容器（布局名 + 子标签页名）
    private final Map<String, ContainerTarget> containers = new LinkedHashMap<>();
    // 全部具名控件（含行容器、TabView、TableView、WebView 等）
    private final Map<String, FlatWidget> widgets = new LinkedHashMap<>();

    public FlatUiManager(NativeUiEngine engine) {
        this.engine = engine;
    }

    /**
     * 处理单条扁平 UI 指令：NUI_FLAT <json>
     */
    public String handleSingleCommand(final String jsonText) throws Exception {
        final JSONObject cmd = new JSONObject(jsonText);
        return engine.runOnMainSync(new Callable<String>() {
            @Override
            public String call() throws Exception {
                JSONObject res = executeOpOnMain(cmd);
                return "OK " + res.toString();
            }
        });
    }

    /**
     * 处理命令队列批量指令：NUI_FLAT_BATCH <json_array>
     * 整批命令在一次主线程调用中按顺序执行，彻底消除频繁跨进程 IPC 与布局重排开销。
     */
    public String handleBatchCommands(final String jsonArrayText) throws Exception {
        final JSONArray list = new JSONArray(jsonArrayText);
        return engine.runOnMainSync(new Callable<String>() {
            @Override
            public String call() throws Exception {
                int executed = 0;
                int failed = 0;
                String lastErr = "";
                for (int i = 0; i < list.length(); i++) {
                    JSONObject item = list.optJSONObject(i);
                    if (item == null) continue;
                    try {
                        JSONObject r = executeOpOnMain(item);
                        if (r.optBoolean("ok", true)) {
                            executed++;
                        } else {
                            failed++;
                            lastErr = r.optString("err", "");
                        }
                    } catch (Throwable t) {
                        failed++;
                        lastErr = t.getMessage() != null ? t.getMessage() : t.getClass().getSimpleName();
                    }
                }
                JSONObject out = new JSONObject();
                out.put("ok", failed == 0);
                out.put("executed", executed);
                out.put("failed", failed);
                if (!lastErr.isEmpty()) {
                    out.put("err", lastErr);
                }
                return "OK " + out.toString();
            }
        });
    }

    public void destroyAll() {
        try {
            engine.runOnMainSync(new Callable<Void>() {
                @Override
                public Void call() {
                    destroyAllOnMain();
                    return null;
                }
            });
        } catch (Throwable ignored) {
        }
    }

    private void destroyAllOnMain() {
        List<LayoutHolder> all = new ArrayList<>(layouts.values());
        layouts.clear();
        containers.clear();
        widgets.clear();
        for (LayoutHolder lh : all) {
            cleanupLayoutWebViews(lh);
            detachLayoutOnMain(lh);
        }
    }

    // ==================== 核心分发器（主线程） ====================

    private JSONObject executeOpOnMain(JSONObject req) throws Exception {
        String op = req.optString("op", "");
        switch (op) {
            case "newLayout":           return opNewLayout(req);
            case "newRow":              return opNewRow(req);
            case "show":                return opShow(req);
            case "dismiss":             return opDismiss(req);

            case "addButton":           return opAddButton(req);
            case "addTextView":         return opAddTextView(req);
            case "addEditText":         return opAddEditText(req);
            case "addCheckBox":         return opAddCheckBox(req);
            case "addRadioGroup":       return opAddRadioGroup(req);
            case "addSpinner":          return opAddSpinner(req);
            case "addImageView":        return opAddImageView(req);
            case "addLine":             return opAddLine(req);
            case "addTabView":          return opAddTabView(req);
            case "addTab":              return opAddTab(req);
            case "addWebView":          return opAddWebView(req);
            case "callJs":              return opCallJs(req);
            case "addTableView":        return opAddTableView(req);
            case "addSwitch":           return opAddSwitch(req);
            case "addSeekBar":          return opAddSeekBar(req);
            case "addProgressBar":      return opAddProgressBar(req);
            case "setPosition":         return opSetPosition(req);
            case "setProgress":         return opSetProgress(req);

            case "addTableViewRow":     return opAddTableViewRow(req);
            case "removeTableViewRow":  return opRemoveTableViewRow(req);
            case "getTableViewRowCnt":  return opGetTableViewRowCnt(req);
            case "getTableViewSelectIndex": return opGetTableViewSelectIndex(req);
            case "getTableViewRowData": return opGetTableViewRowData(req);
            case "getTableViewAllData": return opGetTableViewAllData(req);
            case "setTableViewAttrib":  return opSetTableViewAttrib(req);

            case "setButton":           return opSetButton(req);
            case "setTextView":         return opSetTextView(req);
            case "setEditText":         return opSetEditText(req);
            case "setEditHintText":     return opSetEditHintText(req);
            case "setCheckBox":         return opSetCheckBox(req);
            case "setRadioGroup":       return opSetRadioGroup(req);
            case "setSpinner":          return opSetSpinner(req);
            case "setImageView":        return opSetImageView(req);
            case "setImageViewEx":      return opSetImageViewEx(req);
            case "setLine":             return opSetLine(req);
            case "setWebView":          return opSetWebView(req);

            case "setText":             return opSetText(req);
            case "setTextColor":        return opSetTextColor(req);
            case "setTextSize":         return opSetTextSize(req);
            case "setAutoFitSize":      return opSetAutoFitSize(req);
            case "setBackground":       return opSetBackground(req);
            case "setTitleText":        return opSetTitleText(req);
            case "setTitleBackground":  return opSetTitleBackground(req);
            case "setEnable":           return opSetEnable(req);
            case "setFullScreen":       return opSetFullScreen(req);
            case "setGravity":          return opSetGravity(req);
            case "setInputType":        return opSetInputType(req);
            case "setPadding":          return opSetPadding(req);
            case "setVisiblity":        return opSetVisiblity(req);
            case "setRowVisibleByGid":  return opSetRowVisibleByGid(req);
            case "setBackEnabled":      return opSetBackEnabled(req);

            case "getText":             return opGetText(req);
            case "getTextColor":        return opGetTextColor(req);
            case "getValue":            return opGetValue(req);
            case "getData":             return opGetData();
            case "getEnable":           return opGetEnable(req);
            case "getVisible":          return opGetVisible(req);

            case "saveProfile":         return opSaveProfile(req);
            case "loadProfile":         return opLoadProfile(req);
            case "applyData":           return opApplyData(req);

            default:
                return errRes("未知扁平 UI 指令: " + op);
        }
    }

    // ==================== 布局创建、换行、显示与关闭 ====================

    private JSONObject opNewLayout(JSONObject req) throws Exception {
        String name = req.optString("name", "").trim();
        if (name.isEmpty()) return errRes("布局名称不能为空");
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);
        int displayId = req.optInt("displayId", 0);
        boolean absoluteMode = "absolute".equalsIgnoreCase(req.optString("mode", "").trim())
                || req.optBoolean("absolute", false);

        // 若同名布局已存在，先销毁旧布局及名下全部引用
        removeLayoutEntries(name);

        Context ctx = engine.requireContextOnMain(displayId);
        WindowManager wm = (WindowManager) ctx.getSystemService(Context.WINDOW_SERVICE);
        if (wm == null) return errRes("无法获取 WindowManager");

        final LayoutHolder lh = new LayoutHolder(name, ctx, wm, displayId, w, h);

        // 根卡片（覆盖 dispatchKeyEvent 以支持 setOnBackEvent）
        LinearLayout rootCard = new LinearLayout(ctx) {
            @Override
            public boolean dispatchKeyEvent(KeyEvent event) {
                if (event != null
                        && event.getKeyCode() == KeyEvent.KEYCODE_BACK
                        && event.getAction() == KeyEvent.ACTION_UP) {
                    engine.emitFlatEvent(lh.name, lh.name, "back", null, null, -1);
                    if (lh.backListenerEnabled) {
                        return true;
                    }
                }
                return super.dispatchKeyEvent(event);
            }
        };
        rootCard.setOrientation(LinearLayout.VERTICAL);
        rootCard.setFocusableInTouchMode(true);
        GradientDrawable cardBg = new GradientDrawable();
        cardBg.setColor(COLOR_SURFACE_BG);
        cardBg.setCornerRadius(dp(ctx, 14));
        cardBg.setStroke(Math.max(1, dp(ctx, 1)), COLOR_BORDER);
        rootCard.setBackground(cardBg);
        rootCard.setClipToOutline(true);
        rootCard.setOnTouchListener(new View.OnTouchListener() {
            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                if (ev.getActionMasked() == MotionEvent.ACTION_OUTSIDE && !lh.backListenerEnabled) {
                    setLayoutFocusableOnMain(lh, false);
                }
                return false;
            }
        });

        // 1. 标题栏（默认显示，可拖动，带关闭按钮）
        LinearLayout titleBar = new LinearLayout(ctx);
        titleBar.setOrientation(LinearLayout.HORIZONTAL);
        titleBar.setGravity(Gravity.CENTER_VERTICAL);
        titleBar.setPadding(dp(ctx, 14), dp(ctx, 10), dp(ctx, 10), dp(ctx, 10));
        titleBar.setBackgroundColor(COLOR_TITLE_BG);

        TextView titleView = new TextView(ctx);
        titleView.setText(name);
        titleView.setTextColor(COLOR_TEXT_PRIMARY);
        titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f);
        titleView.setTypeface(Typeface.DEFAULT_BOLD);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        titleBar.addView(titleView, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView closeBtn = new TextView(ctx);
        closeBtn.setText("×");
        closeBtn.setTextColor(0xFFFF8A8C);
        closeBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f);
        closeBtn.setTypeface(Typeface.DEFAULT_BOLD);
        closeBtn.setGravity(Gravity.CENTER);
        GradientDrawable closeBg = new GradientDrawable();
        closeBg.setColor(0x30FF4D4F);
        closeBg.setCornerRadius(dp(ctx, 8));
        closeBtn.setBackground(closeBg);
        int csz = dp(ctx, 26);
        closeBtn.setLayoutParams(new LinearLayout.LayoutParams(csz, csz));
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                closeLayoutFromUser(lh);
            }
        });
        titleBar.addView(closeBtn);
        attachDragListener(lh, titleBar);

        View titleDivider = new View(ctx);
        titleDivider.setBackgroundColor(COLOR_BORDER);

        rootCard.addView(titleBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        rootCard.addView(titleDivider, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, dp(ctx, 1))));

        // 2. 可滚动主体内容容器（支持传统流式行布局 & 自由绝对坐标画布）
        ScrollView bodyScroll = new ScrollView(ctx);
        bodyScroll.setOverScrollMode(View.OVER_SCROLL_NEVER);
        bodyScroll.setFillViewport(absoluteMode);
        LinearLayout contentColumn = new LinearLayout(ctx);
        contentColumn.setOrientation(LinearLayout.VERTICAL);
        FrameLayout absoluteCanvas = null;
        if (absoluteMode) {
            absoluteCanvas = new FrameLayout(ctx);
            absoluteCanvas.setClipChildren(false);
            absoluteCanvas.setClipToPadding(false);
            bodyScroll.addView(absoluteCanvas, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        } else {
            contentColumn.setPadding(dp(ctx, 12), dp(ctx, 10), dp(ctx, 12), dp(ctx, 10));
            bodyScroll.addView(contentColumn, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        LinearLayout.LayoutParams scrollLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f);
        rootCard.addView(bodyScroll, scrollLp);

        // 3. 底部默认控制栏（退出 / 继续，isShowBottom 控制显示）
        View bottomDivider = new View(ctx);
        bottomDivider.setBackgroundColor(COLOR_BORDER);
        LinearLayout bottomBar = new LinearLayout(ctx);
        bottomBar.setOrientation(LinearLayout.HORIZONTAL);
        bottomBar.setGravity(Gravity.CENTER_VERTICAL);
        bottomBar.setPadding(dp(ctx, 12), dp(ctx, 8), dp(ctx, 12), dp(ctx, 10));
        bottomBar.setBackgroundColor(COLOR_BOTTOM_BG);

        Button exitBtn = createStyledButton(ctx, "退出", 0xFF394256, COLOR_TEXT_PRIMARY);
        LinearLayout.LayoutParams exitLp = new LinearLayout.LayoutParams(0, dp(ctx, 36), 1f);
        exitLp.rightMargin = dp(ctx, 8);
        exitBtn.setLayoutParams(exitLp);
        exitBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                closeLayoutFromUser(lh);
            }
        });

        Button continueBtn = createStyledButton(ctx, "继续", COLOR_ACCENT, Color.WHITE);
        LinearLayout.LayoutParams contLp = new LinearLayout.LayoutParams(0, dp(ctx, 36), 1f);
        continueBtn.setLayoutParams(contLp);
        continueBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                closeLayoutFromUser(lh);
            }
        });

        bottomBar.addView(exitBtn);
        bottomBar.addView(continueBtn);

        rootCard.addView(bottomDivider, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, dp(ctx, 1))));
        rootCard.addView(bottomBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        lh.rootCard = rootCard;
        lh.titleBar = titleBar;
        lh.titleDivider = titleDivider;
        lh.titleView = titleView;
        lh.bodyScroll = bodyScroll;
        lh.contentColumn = contentColumn;
        lh.bottomDivider = bottomDivider;
        lh.bottomBar = bottomBar;

        // WindowManager LayoutParams
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        int screenW = (dm != null && dm.widthPixels > 0) ? dm.widthPixels : 720;
        int screenH = (dm != null && dm.heightPixels > 0) ? dm.heightPixels : 1280;
        int winW = resolveWindowWidth(ctx, w, screenW);
        int winH = resolveWindowHeight(h, screenH);

        if (h == ViewGroup.LayoutParams.WRAP_CONTENT) {
            // WRAP_CONTENT 时给 ScrollView 正常自适应，避免 weight=1 在 WRAP_CONTENT 窗口中高度塌陷
            bodyScroll.setLayoutParams(new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            rootCard.setMinimumWidth(Math.min(dp(ctx, 270), Math.round(screenW * 0.88f)));
        }

        lh.lp = engine.createBaseLayoutParamsOnMain(ctx, winW, winH, true, false);
        lh.lp.gravity = Gravity.CENTER;
        lh.lp.x = 0;
        lh.lp.y = 0;

        layouts.put(name, lh);
        ContainerTarget rootTarget = new ContainerTarget(name, lh, contentColumn, absoluteCanvas);
        containers.put(name, rootTarget);
        lh.ownedContainerNames.add(name);

        // 也把布局本身登记进 widgets，方便 ui.setBackground("layout1", ...) / setFullScreen("layout1")
        FlatWidget layoutWidget = new FlatWidget(name, "layout", lh, rootCard);
        widgets.put(name, layoutWidget);
        lh.ownedWidgetNames.add(name);

        return okRes();
    }

    private JSONObject opNewRow(JSONObject req) {
        String layoutName = req.optString("layout", "").trim();
        String rowId = req.optString("rowid", "").trim();
        int w = req.optInt("w", ViewGroup.LayoutParams.MATCH_PARENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);
        String gid = req.optString("gid", "").trim();

        ContainerTarget target = containers.get(layoutName);
        if (target == null) return errRes("目标布局或标签页不存在: " + layoutName);

        Context ctx = target.owner.ctx;
        LinearLayout row = new LinearLayout(ctx);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);

        int resolvedW = resolvePxDim(w, ViewGroup.LayoutParams.MATCH_PARENT);
        int resolvedH = resolvePxDim(h, ViewGroup.LayoutParams.WRAP_CONTENT);
        LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(resolvedW, resolvedH);
        rlp.topMargin = dp(ctx, 4);
        rlp.bottomMargin = dp(ctx, 4);
        target.column.addView(row, rlp);
        target.currentRow = row;

        RowRecord rec = new RowRecord(rowId, gid, row);
        target.owner.rows.add(rec);

        if (!rowId.isEmpty()) {
            FlatWidget fw = new FlatWidget(rowId, "row", target.owner, row);
            fw.gid = gid;
            widgets.put(rowId, fw);
            target.owner.ownedWidgetNames.add(rowId);
        }
        return okRes();
    }

    private JSONObject opShow(JSONObject req) {
        String name = req.optString("name", "").trim();
        LayoutHolder lh = layouts.get(name);
        if (lh == null) return errRes("布局不存在: " + name);

        boolean isShowBottom = req.optBoolean("isShowBottom", true);
        boolean isShowTitle = req.optBoolean("isShowTitle", true);
        boolean hasX = req.has("x") && !req.isNull("x");
        boolean hasY = req.has("y") && !req.isNull("y");

        lh.titleBar.setVisibility(isShowTitle ? View.VISIBLE : View.GONE);
        lh.titleDivider.setVisibility(isShowTitle ? View.VISIBLE : View.GONE);
        lh.bottomBar.setVisibility(isShowBottom ? View.VISIBLE : View.GONE);
        lh.bottomDivider.setVisibility(isShowBottom ? View.VISIBLE : View.GONE);

        if (hasX || hasY) {
            lh.lp.gravity = Gravity.TOP | Gravity.START;
            lh.lp.x = req.optInt("x", 0);
            lh.lp.y = req.optInt("y", 0);
        } else {
            lh.lp.gravity = Gravity.CENTER;
            lh.lp.x = 0;
            lh.lp.y = 0;
        }

        if (lh.backListenerEnabled) {
            lh.lp.flags &= ~WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        }

        if (!lh.attached) {
            lh.windowTypeUsed = engine.addViewWithFallbackTypeOnMain(lh.wm, lh.rootCard, lh.lp);
            lh.attached = true;
        } else {
            lh.rootCard.setVisibility(View.VISIBLE);
            safeUpdateLayout(lh);
        }
        return okRes();
    }

    private JSONObject opDismiss(JSONObject req) {
        String name = req.optString("name", "").trim();
        LayoutHolder lh = layouts.get(name);
        if (lh == null) {
            return okRes(false);
        }
        cleanupLayoutWebViews(lh);
        detachLayoutOnMain(lh);
        removeLayoutEntries(name);
        return okRes(true);
    }

    // ==================== 控件创建 (add*) ====================

    private JSONObject opAddButton(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        String text = req.optString("text", "");
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        Context ctx = target.owner.ctx;
        Button btn = createStyledButton(ctx, text, COLOR_BTN_BG, COLOR_TEXT_PRIMARY);
        attachWidget(target, btn, req, w, h, true);

        final FlatWidget fw = registerWidget(target.owner, name, "button", btn);
        fw.textColor = COLOR_TEXT_PRIMARY;
        final long[] lastEmitMs = new long[]{0L};
        final Runnable emitClick = new Runnable() {
            @Override
            public void run() {
                long now = System.currentTimeMillis();
                if (now - lastEmitMs[0] < 180L) return;
                lastEmitMs[0] = now;
                engine.emitFlatEvent(fw.owner.name, fw.name, "click", null, null, -1);
            }
        };
        btn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                emitClick.run();
            }
        });
        btn.setOnTouchListener(new View.OnTouchListener() {
            private float downX, downY;
            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                int act = ev.getActionMasked();
                if (act == MotionEvent.ACTION_DOWN) {
                    downX = ev.getX();
                    downY = ev.getY();
                } else if (act == MotionEvent.ACTION_UP) {
                    float dx = Math.abs(ev.getX() - downX);
                    float dy = Math.abs(ev.getY() - downY);
                    int slop = dp(v.getContext(), 24);
                    if (dx <= slop && dy <= slop && v.isEnabled()) {
                        emitClick.run();
                    }
                }
                return false;
            }
        });
        return okRes();
    }

    private JSONObject opAddTextView(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        String text = req.optString("text", "");
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        Context ctx = target.owner.ctx;
        TextView tv = new TextView(ctx);
        tv.setText(text);
        tv.setTextColor(COLOR_TEXT_PRIMARY);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        tv.setPadding(dp(ctx, 4), dp(ctx, 4), dp(ctx, 4), dp(ctx, 4));
        attachWidget(target, tv, req, w, h, false);

        final FlatWidget fw = registerWidget(target.owner, name, "textview", tv);
        fw.textColor = COLOR_TEXT_PRIMARY;
        tv.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                engine.emitFlatEvent(fw.owner.name, fw.name, "click", null, null, -1);
            }
        });
        return okRes();
    }

    private JSONObject opAddEditText(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        String text = req.optString("text", "");
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        final Context ctx = owner.ctx;
        final EditText et = new EditText(ctx);
        et.setText(text);
        et.setTextColor(COLOR_TEXT_PRIMARY);
        et.setHintTextColor(COLOR_TEXT_HINT);
        et.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        et.setPadding(dp(ctx, 10), dp(ctx, 8), dp(ctx, 10), dp(ctx, 8));
        et.setMinimumWidth(dp(ctx, 120));
        GradientDrawable bg = new GradientDrawable();
        bg.setColor(COLOR_INPUT_BG);
        bg.setCornerRadius(dp(ctx, 8));
        bg.setStroke(Math.max(1, dp(ctx, 1)), 0x448CA0C4);
        et.setBackground(bg);

        attachWidget(target, et, req, w, h, false);
        final FlatWidget fw = registerWidget(owner, name, "edittext", et);
        fw.textColor = COLOR_TEXT_PRIMARY;

        et.setOnTouchListener(new View.OnTouchListener() {
            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    setLayoutFocusableOnMain(owner, true);
                    v.post(new Runnable() {
                        @Override
                        public void run() {
                            et.requestFocus();
                            try {
                                InputMethodManager imm = (InputMethodManager) ctx.getSystemService(Context.INPUT_METHOD_SERVICE);
                                if (imm != null) {
                                    imm.showSoftInput(et, InputMethodManager.SHOW_IMPLICIT);
                                }
                            } catch (Throwable ignored) {
                            }
                        }
                    });
                }
                return false;
            }
        });
        et.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override
            public void afterTextChanged(Editable s) {
                if (!fw.suppressEvents) {
                    String val = s != null ? s.toString() : "";
                    engine.emitFlatEvent(owner.name, fw.name, "change", val, val, -1);
                }
            }
        });
        return okRes();
    }

    private JSONObject opAddCheckBox(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        String text = req.optString("text", "");
        boolean sel = req.optBoolean("sel", false);
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        CheckBox cb = new CheckBox(ctx);
        cb.setText(text);
        cb.setChecked(sel);
        cb.setTextColor(COLOR_TEXT_PRIMARY);
        cb.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        attachWidget(target, cb, req, w, h, false);

        final FlatWidget fw = registerWidget(owner, name, "checkbox", cb);
        fw.textColor = COLOR_TEXT_PRIMARY;
        fw.textSizeSp = 14f;
        cb.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(CompoundButton buttonView, boolean isChecked) {
                if (!fw.suppressEvents) {
                    engine.emitFlatEvent(owner.name, fw.name, "change", isChecked, isChecked ? "true" : "false", -1);
                }
            }
        });
        return okRes();
    }

    private JSONObject opAddRadioGroup(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        List<String> items = jsonArrayToList(req.optJSONArray("list"));
        int select = req.optInt("select", 0);
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);
        boolean horizontal = req.optBoolean("horizontal", false);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        RadioGroup rg = new RadioGroup(ctx);
        rg.setOrientation(horizontal ? RadioGroup.HORIZONTAL : RadioGroup.VERTICAL);
        attachWidget(target, rg, req, w, h, false);

        final FlatWidget fw = registerWidget(owner, name, "radiogroup", rg);
        fw.textColor = COLOR_TEXT_PRIMARY;
        fw.textSizeSp = 14f;
        populateRadioGroup(fw, rg, items, select, horizontal);
        return okRes();
    }

    private JSONObject opAddSpinner(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        List<String> items = jsonArrayToList(req.optJSONArray("list"));
        int select = req.optInt("select", 0);
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        FlatSpinnerView sp = new FlatSpinnerView(ctx);
        attachWidget(target, sp, req, w, h, false);

        final FlatWidget fw = registerWidget(owner, name, "spinner", sp);
        fw.textColor = COLOR_TEXT_PRIMARY;
        fw.textSizeSp = 14f;
        fw.options = new ArrayList<>(items);
        sp.setOnItemSelected(new FlatSpinnerView.OnItemSelected() {
            @Override
            public void onSelected(int index, String label) {
                if (!fw.suppressEvents) {
                    engine.emitFlatEvent(owner.name, fw.name, "change", index, label, index);
                }
            }
        });
        fw.suppressEvents = true;
        sp.setItems(items, select);
        fw.suppressEvents = false;
        return okRes();
    }

    private JSONObject opAddImageView(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        String path = req.optString("path", "").trim();
        String base64 = req.optString("base64", "").trim();
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        ImageView iv = new ImageView(ctx);
        iv.setAdjustViewBounds(true);
        iv.setScaleType(ImageView.ScaleType.FIT_CENTER);
        loadImageToView(iv, path, base64);
        attachWidget(target, iv, req, w, h, false);

        final FlatWidget fw = registerWidget(owner, name, "imageview", iv);
        iv.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                engine.emitFlatEvent(owner.name, fw.name, "click", null, null, -1);
            }
        });
        return okRes();
    }

    private JSONObject opAddLine(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        int w = req.has("w") ? req.optInt("w", ViewGroup.LayoutParams.MATCH_PARENT) : ViewGroup.LayoutParams.MATCH_PARENT;
        int h = req.has("h") ? req.optInt("h", Math.max(2, dp(target.owner.ctx, 1))) : Math.max(2, dp(target.owner.ctx, 1));

        Context ctx = target.owner.ctx;
        View line = new View(ctx);
        // 若用作行内水平占位（如 addLine("layout1", "line1", 10, -2)），背景默认透明以免出现竖杠，否则默认分割线色
        if (w > 0 && h == ViewGroup.LayoutParams.WRAP_CONTENT) {
            line.setBackgroundColor(Color.TRANSPARENT);
            h = 1;
        } else {
            line.setBackgroundColor(COLOR_LINE_DEFAULT);
        }
        attachWidget(target, line, req, w, h, false);
        registerWidget(target.owner, name, "line", line);
        return okRes();
    }

    private JSONObject opAddTabView(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        Context ctx = target.owner.ctx;
        LinearLayout root = new LinearLayout(ctx);
        root.setOrientation(LinearLayout.VERTICAL);

        HorizontalScrollView headerScroll = new HorizontalScrollView(ctx);
        headerScroll.setHorizontalScrollBarEnabled(false);
        headerScroll.setFillViewport(true);

        LinearLayout headerStrip = new LinearLayout(ctx);
        headerStrip.setOrientation(LinearLayout.HORIZONTAL);
        headerStrip.setBackgroundColor(COLOR_TAB_BG);
        headerStrip.setPadding(dp(ctx, 4), dp(ctx, 4), dp(ctx, 4), dp(ctx, 4));
        headerScroll.addView(headerStrip, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        FrameLayout pageHost = new FrameLayout(ctx);
        pageHost.setPadding(0, dp(ctx, 6), 0, 0);

        root.addView(headerScroll, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        root.addView(pageHost, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                h == ViewGroup.LayoutParams.WRAP_CONTENT ? ViewGroup.LayoutParams.WRAP_CONTENT : 0,
                h == ViewGroup.LayoutParams.WRAP_CONTENT ? 0f : 1f));

        int w = req.has("w") ? req.optInt("w", ViewGroup.LayoutParams.MATCH_PARENT) : ViewGroup.LayoutParams.MATCH_PARENT;
        attachWidget(target, root, req, w, h, false);

        FlatWidget fw = registerWidget(target.owner, name, "tabview", root);
        fw.tabHeaderStrip = headerStrip;
        fw.tabPageHost = pageHost;
        fw.tabButtons = new ArrayList<>();
        fw.tabPages = new ArrayList<>();
        return okRes();
    }

    private JSONObject opAddTab(JSONObject req) {
        String tabName = req.optString("tabName", "").trim();
        String name = req.optString("name", "").trim();
        String text = req.optString("text", name);

        final FlatWidget tabViewWidget = widgets.get(tabName);
        if (tabViewWidget == null || !"tabview".equals(tabViewWidget.type)) {
            return errRes("父标签页控件不存在: " + tabName);
        }

        Context ctx = tabViewWidget.owner.ctx;
        final int tabIndex = tabViewWidget.tabPages.size();

        TextView tabBtn = new TextView(ctx);
        tabBtn.setText(text);
        tabBtn.setGravity(Gravity.CENTER);
        tabBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        tabBtn.setTypeface(Typeface.DEFAULT_BOLD);
        tabBtn.setPadding(dp(ctx, 14), dp(ctx, 8), dp(ctx, 14), dp(ctx, 8));
        LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        blp.rightMargin = dp(ctx, 4);
        tabViewWidget.tabHeaderStrip.addView(tabBtn, blp);

        LinearLayout pageColumn = new LinearLayout(ctx);
        pageColumn.setOrientation(LinearLayout.VERTICAL);
        pageColumn.setVisibility(tabIndex == 0 ? View.VISIBLE : View.GONE);
        tabViewWidget.tabPageHost.addView(pageColumn, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        tabViewWidget.tabButtons.add(tabBtn);
        tabViewWidget.tabPages.add(pageColumn);
        styleTabHeaders(ctx, tabViewWidget, tabViewWidget.selectedTabIndex);

        tabBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                tabViewWidget.selectedTabIndex = tabIndex;
                for (int i = 0; i < tabViewWidget.tabPages.size(); i++) {
                    tabViewWidget.tabPages.get(i).setVisibility(i == tabIndex ? View.VISIBLE : View.GONE);
                }
                styleTabHeaders(tabViewWidget.owner.ctx, tabViewWidget, tabIndex);
                engine.emitFlatEvent(tabViewWidget.owner.name, tabViewWidget.name, "change", tabIndex, text, tabIndex);
            }
        });

        // 注册子标签页本身作为可添加控件的容器（ui.addButton("lab1", ...) / ui.newRow("lab1", ...)）
        ContainerTarget tabContainer = new ContainerTarget(name, tabViewWidget.owner, pageColumn, null);
        containers.put(name, tabContainer);
        tabViewWidget.owner.ownedContainerNames.add(name);

        FlatWidget tabPageWidget = registerWidget(tabViewWidget.owner, name, "tab", pageColumn);
        tabPageWidget.extraButton = tabBtn;
        return okRes();
    }

    private JSONObject opAddWebView(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        final String name = req.optString("name", "").trim();
        String url = normalizeUrl(req.optString("url", ""));
        int w = req.optInt("w", ViewGroup.LayoutParams.MATCH_PARENT);
        int h = req.optInt("h", dp(target.owner.ctx, 260));

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;

        View viewToAttach;
        WebView wv = null;
        try {
            wv = new WebView(ctx);
            WebSettings ws = wv.getSettings();
            ws.setJavaScriptEnabled(true);
            ws.setDomStorageEnabled(true);
            ws.setAllowFileAccess(true);
            try {
                ws.setAllowFileAccessFromFileURLs(true);
                ws.setAllowUniversalAccessFromFileURLs(true);
            } catch (Throwable ignored) {
            }
            wv.setWebViewClient(new WebViewClient());
            wv.addJavascriptInterface(new Object() {
                @JavascriptInterface
                public void callLua(String luaCode) {
                    if (luaCode != null && !luaCode.isEmpty()) {
                        engine.emitFlatEvent(owner.name, name, "callLua", luaCode, luaCode, -1);
                    }
                }
            }, "bridge");
            wv.setOnTouchListener(new View.OnTouchListener() {
                @Override
                public boolean onTouch(View v, MotionEvent ev) {
                    if (ev.getActionMasked() == MotionEvent.ACTION_DOWN) {
                        setLayoutFocusableOnMain(owner, true);
                    }
                    return false;
                }
            });
            if (!url.isEmpty()) {
                wv.loadUrl(url);
            }
            viewToAttach = wv;
        } catch (Throwable t) {
            // 裸 app_process(UID 2000) 下 AOSP 禁止初始化 WebView 时的优雅降级占位提示
            TextView fallback = new TextView(ctx);
            fallback.setText("[WebView] " + url + "\n(" + t.getMessage() + ")");
            fallback.setTextColor(0xFFFFB74D);
            fallback.setBackgroundColor(COLOR_INPUT_BG);
            fallback.setPadding(dp(ctx, 10), dp(ctx, 10), dp(ctx, 10), dp(ctx, 10));
            viewToAttach = fallback;
        }

        attachWidget(target, viewToAttach, req, w, h, false);
        FlatWidget fw = registerWidget(owner, name, "webview", viewToAttach);
        fw.webView = wv;
        return okRes();
    }

    private JSONObject opCallJs(JSONObject req) {
        String name = req.optString("name", "").trim();
        String js = req.optString("js", "");
        FlatWidget fw = widgets.get(name);
        if (fw == null || fw.webView == null) return okRes(false);

        String script = js.trim();
        if (script.toLowerCase(Locale.ROOT).startsWith("javascript:")) {
            script = script.substring("javascript:".length());
        }
        fw.webView.evaluateJavascript(script, null);
        return okRes(true);
    }

    // ==================== TableView 全套能力 ====================

    private JSONObject opAddTableView(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        List<String> headers = jsonArrayToList(req.optJSONArray("headers"));
        List<List<String>> data = json2DArrayToList(req.optJSONArray("data"));
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        TableViewHolder th = new TableViewHolder(ctx, owner, name, headers, data);
        attachWidget(target, th.root, req, w, h, false);

        FlatWidget fw = registerWidget(owner, name, "tableview", th.root);
        fw.tableHolder = th;
        return okRes();
    }

    private JSONObject opAddSwitch(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        String text = req.optString("text", "");
        boolean sel = req.optBoolean("sel", false);
        int w = req.optInt("w", ViewGroup.LayoutParams.WRAP_CONTENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        Switch sw = new Switch(ctx);
        sw.setText(text);
        sw.setChecked(sel);
        sw.setTextColor(COLOR_TEXT_PRIMARY);
        sw.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        attachWidget(target, sw, req, w, h, false);

        final FlatWidget fw = registerWidget(owner, name, "switch", sw);
        fw.textColor = COLOR_TEXT_PRIMARY;
        sw.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(CompoundButton buttonView, boolean isChecked) {
                if (!fw.suppressEvents) {
                    engine.emitFlatEvent(owner.name, fw.name, "change", isChecked, isChecked ? "true" : "false", -1);
                }
            }
        });
        return okRes();
    }

    private JSONObject opAddSeekBar(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        int maxVal = Math.max(1, req.optInt("max", 100));
        int prog = Math.max(0, Math.min(maxVal, req.optInt("progress", 50)));
        int w = req.optInt("w", ViewGroup.LayoutParams.MATCH_PARENT);
        int h = req.optInt("h", ViewGroup.LayoutParams.WRAP_CONTENT);

        final LayoutHolder owner = target.owner;
        Context ctx = owner.ctx;
        SeekBar sb = new SeekBar(ctx);
        sb.setMax(maxVal);
        sb.setProgress(prog);
        attachWidget(target, sb, req, w, h, false);

        final FlatWidget fw = registerWidget(owner, name, "seekbar", sb);
        sb.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar seekBar, int progress, boolean fromUser) {
                if (!fw.suppressEvents && fromUser) {
                    engine.emitFlatEvent(owner.name, fw.name, "change", progress, String.valueOf(progress), progress);
                }
            }
            @Override public void onStartTrackingTouch(SeekBar seekBar) {}
            @Override public void onStopTrackingTouch(SeekBar seekBar) {}
        });
        return okRes();
    }

    private JSONObject opAddProgressBar(JSONObject req) {
        ContainerTarget target = containers.get(req.optString("layout", "").trim());
        if (target == null) return errRes("布局不存在");
        String name = req.optString("name", "").trim();
        int maxVal = Math.max(1, req.optInt("max", 100));
        int prog = Math.max(0, Math.min(maxVal, req.optInt("progress", 50)));
        int w = req.optInt("w", ViewGroup.LayoutParams.MATCH_PARENT);
        int h = req.optInt("h", dp(target.owner.ctx, 14));

        Context ctx = target.owner.ctx;
        ProgressBar pb = new ProgressBar(ctx, null, android.R.attr.progressBarStyleHorizontal);
        pb.setIndeterminate(false);
        pb.setMax(maxVal);
        pb.setProgress(prog);
        attachWidget(target, pb, req, w, h, false);

        registerWidget(target.owner, name, "progressbar", pb);
        return okRes();
    }

    private JSONObject opSetPosition(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        ViewGroup.LayoutParams lp = fw.view.getLayoutParams();
        if (lp instanceof FrameLayout.LayoutParams) {
            FrameLayout.LayoutParams flp = (FrameLayout.LayoutParams) lp;
            if (req.has("x") && !req.isNull("x")) flp.leftMargin = Math.max(0, req.optInt("x", flp.leftMargin));
            if (req.has("y") && !req.isNull("y")) flp.topMargin = Math.max(0, req.optInt("y", flp.topMargin));
            if (req.has("w") && !req.isNull("w")) flp.width = resolvePxDim(req.optInt("w", flp.width), flp.width);
            if (req.has("h") && !req.isNull("h")) flp.height = resolvePxDim(req.optInt("h", flp.height), flp.height);
            flp.gravity = Gravity.TOP | Gravity.START;
            fw.view.setLayoutParams(flp);
            return okRes(true);
        }
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    private JSONObject opSetProgress(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        int prog = req.optInt("progress", 0);
        fw.suppressEvents = true;
        try {
            if (fw.view instanceof ProgressBar) {
                ProgressBar pb = (ProgressBar) fw.view;
                if (req.has("max") && !req.isNull("max")) pb.setMax(Math.max(1, req.optInt("max", pb.getMax())));
                pb.setProgress(Math.max(0, Math.min(pb.getMax(), prog)));
                return okRes(true);
            }
        } finally {
            fw.suppressEvents = false;
        }
        return okRes(false);
    }

    private JSONObject opAddTableViewRow(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || fw.tableHolder == null) return okRes(false);
        List<String> rowData = jsonArrayToList(req.optJSONArray("rowData"));
        return okRes(fw.tableHolder.addRow(rowData));
    }

    private JSONObject opRemoveTableViewRow(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || fw.tableHolder == null) return okRes(false);
        int rowIndex = req.optInt("row", -1);
        return okRes(fw.tableHolder.removeRow(rowIndex));
    }

    private JSONObject opGetTableViewRowCnt(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        int cnt = (fw == null || fw.tableHolder == null) ? -1 : fw.tableHolder.rows.size();
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", cnt);
        return out;
    }

    private JSONObject opGetTableViewSelectIndex(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        int idx = (fw == null || fw.tableHolder == null) ? -2 : fw.tableHolder.selectedIndex;
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", idx);
        return out;
    }

    private JSONObject opGetTableViewRowData(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        int rowIndex = req.optInt("rowIndex", -1);
        JSONObject out = new JSONObject();
        out.put("ok", true);
        if (fw == null || fw.tableHolder == null || rowIndex < 0 || rowIndex >= fw.tableHolder.rows.size()) {
            out.put("found", false);
        } else {
            JSONArray arr = new JSONArray();
            for (String cell : fw.tableHolder.rows.get(rowIndex)) {
                arr.put(cell);
            }
            out.put("found", true);
            out.put("value", arr.toString());
        }
        return out;
    }

    private JSONObject opGetTableViewAllData(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        JSONObject out = new JSONObject();
        out.put("ok", true);
        if (fw == null || fw.tableHolder == null) {
            out.put("found", false);
        } else {
            JSONArray all = new JSONArray();
            for (List<String> row : fw.tableHolder.rows) {
                JSONArray r = new JSONArray();
                for (String cell : row) r.put(cell);
                all.put(r);
            }
            out.put("found", true);
            out.put("value", all.toString());
        }
        return out;
    }

    private JSONObject opSetTableViewAttrib(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || fw.tableHolder == null) return okRes(false);
        JSONObject attribs = req.optJSONObject("attribs");
        if (attribs == null) return okRes(false);
        fw.tableHolder.applyAttribs(attribs);
        return okRes(true);
    }

    // ==================== 控件重设 (set<Widget>) ====================

    private JSONObject opSetButton(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof TextView)) return okRes(false);
        ((TextView) fw.view).setText(req.optString("text", ""));
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    private JSONObject opSetTextView(JSONObject req) {
        return opSetButton(req);
    }

    private JSONObject opSetEditText(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof EditText)) return okRes(false);
        fw.suppressEvents = true;
        ((EditText) fw.view).setText(req.optString("text", ""));
        fw.suppressEvents = false;
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    private JSONObject opSetEditHintText(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof EditText)) return okRes(false);
        ((EditText) fw.view).setHint(req.optString("hint", ""));
        return okRes(true);
    }

    private JSONObject opSetCheckBox(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof CheckBox)) return okRes(false);
        CheckBox cb = (CheckBox) fw.view;
        fw.suppressEvents = true;
        cb.setText(req.optString("text", ""));
        if (req.has("sel")) {
            cb.setChecked(req.optBoolean("sel", false));
        }
        fw.suppressEvents = false;
        applyOptionalSize(cb, req);
        return okRes(true);
    }

    private JSONObject opSetRadioGroup(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof RadioGroup)) return okRes(false);
        RadioGroup rg = (RadioGroup) fw.view;
        List<String> items = jsonArrayToList(req.optJSONArray("list"));
        int select = req.optInt("select", 0);
        boolean horizontal = req.has("horizontal")
                ? req.optBoolean("horizontal", false)
                : (rg.getOrientation() == RadioGroup.HORIZONTAL);
        populateRadioGroup(fw, rg, items, select, horizontal);
        applyOptionalSize(rg, req);
        return okRes(true);
    }

    private JSONObject opSetSpinner(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof FlatSpinnerView)) return okRes(false);
        FlatSpinnerView sp = (FlatSpinnerView) fw.view;
        List<String> items = jsonArrayToList(req.optJSONArray("list"));
        int select = req.optInt("select", 0);
        fw.options = new ArrayList<>(items);
        fw.suppressEvents = true;
        sp.setItems(items, select);
        fw.suppressEvents = false;
        applyOptionalSize(sp, req);
        return okRes(true);
    }

    private JSONObject opSetImageView(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof ImageView)) return okRes(false);
        loadImageToView((ImageView) fw.view, req.optString("path", ""), req.optString("base64", ""));
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    private JSONObject opSetImageViewEx(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof ImageView)) return okRes(false);
        loadImageToView((ImageView) fw.view, req.optString("path", ""), req.optString("base64", ""));
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    private JSONObject opSetLine(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    private JSONObject opSetWebView(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        String url = normalizeUrl(req.optString("url", ""));
        if (fw.webView != null && !url.isEmpty()) {
            fw.webView.loadUrl(url);
        }
        applyOptionalSize(fw.view, req);
        return okRes(true);
    }

    // ==================== 通用属性设置 ====================

    private JSONObject opSetText(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        String text = req.optString("text", "");
        if (fw.view instanceof TextView) {
            fw.suppressEvents = true;
            ((TextView) fw.view).setText(text);
            fw.suppressEvents = false;
            return okRes(true);
        }
        if (fw.extraButton != null) {
            fw.extraButton.setText(text);
            return okRes(true);
        }
        return okRes(false);
    }

    private JSONObject opSetTextColor(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        int color = parseColorFlexible(req.opt("color"), COLOR_TEXT_PRIMARY);
        fw.textColor = color;
        if (fw.view instanceof TextView) {
            ((TextView) fw.view).setTextColor(color);
            return okRes(true);
        }
        if (fw.view instanceof RadioGroup) {
            RadioGroup rg = (RadioGroup) fw.view;
            for (int i = 0; i < rg.getChildCount(); i++) {
                View c = rg.getChildAt(i);
                if (c instanceof RadioButton) {
                    ((RadioButton) c).setTextColor(color);
                }
            }
            return okRes(true);
        }
        if (fw.view instanceof FlatSpinnerView) {
            ((FlatSpinnerView) fw.view).setTextColor(color);
            return okRes(true);
        }
        if (fw.extraButton != null) {
            fw.extraButton.setTextColor(color);
            return okRes(true);
        }
        return okRes(false);
    }

    private JSONObject opSetTextSize(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        float sizeSp = (float) req.optDouble("size", 14.0);
        if (sizeSp <= 0f) sizeSp = 14f;
        fw.textSizeSp = sizeSp;
        applyTextSizeAndAutoFit(fw);
        return okRes(true);
    }

    private JSONObject opSetAutoFitSize(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        fw.autoFitSize = req.optBoolean("isFit", true);
        applyTextSizeAndAutoFit(fw);
        return okRes(true);
    }

    private JSONObject opSetBackground(JSONObject req) {
        String name = req.optString("name", "").trim();
        FlatWidget fw = widgets.get(name);
        if (fw == null) return okRes(false);
        int color = parseColorFlexible(req.opt("color"), COLOR_SURFACE_BG);
        if ("layout".equals(fw.type)) {
            GradientDrawable gd = new GradientDrawable();
            gd.setColor(color);
            gd.setCornerRadius(dp(fw.owner.ctx, 14));
            gd.setStroke(Math.max(1, dp(fw.owner.ctx, 1)), COLOR_BORDER);
            fw.view.setBackground(gd);
        } else if ("button".equals(fw.type) || "edittext".equals(fw.type)) {
            GradientDrawable gd = new GradientDrawable();
            gd.setColor(color);
            gd.setCornerRadius(dp(fw.owner.ctx, 8));
            fw.view.setBackground(gd);
        } else {
            fw.view.setBackgroundColor(color);
        }
        return okRes(true);
    }

    private JSONObject opSetTitleText(JSONObject req) {
        LayoutHolder lh = layouts.get(req.optString("layout", "").trim());
        if (lh == null || lh.titleView == null) return okRes(false);
        lh.titleView.setText(req.optString("text", ""));
        return okRes(true);
    }

    private JSONObject opSetTitleBackground(JSONObject req) {
        LayoutHolder lh = layouts.get(req.optString("layout", "").trim());
        if (lh == null || lh.titleBar == null) return okRes(false);
        int color = parseColorFlexible(req.opt("color"), COLOR_TITLE_BG);
        lh.titleBar.setBackgroundColor(color);
        return okRes(true);
    }

    private JSONObject opSetEnable(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        boolean enable = req.optBoolean("enable", true);
        fw.view.setEnabled(enable);
        fw.view.setAlpha(enable ? 1.0f : 0.48f);
        if (fw.view instanceof RadioGroup) {
            RadioGroup rg = (RadioGroup) fw.view;
            for (int i = 0; i < rg.getChildCount(); i++) {
                rg.getChildAt(i).setEnabled(enable);
            }
        }
        return okRes(true);
    }

    private JSONObject opSetFullScreen(JSONObject req) {
        String name = req.optString("name", "").trim();
        LayoutHolder lh = layouts.get(name);
        if (lh != null) {
            lh.lp.width = ViewGroup.LayoutParams.MATCH_PARENT;
            safeUpdateLayout(lh);
            return okRes(true);
        }
        FlatWidget fw = widgets.get(name);
        if (fw == null) return okRes(false);
        ViewGroup.LayoutParams lp = fw.view.getLayoutParams();
        if (lp != null) {
            lp.width = ViewGroup.LayoutParams.MATCH_PARENT;
            fw.view.setLayoutParams(lp);
        }
        if (fw.view.getParent() instanceof View) {
            View p = (View) fw.view.getParent();
            ViewGroup.LayoutParams plp = p.getLayoutParams();
            if (plp != null) {
                plp.width = ViewGroup.LayoutParams.MATCH_PARENT;
                p.setLayoutParams(plp);
            }
        }
        return okRes(true);
    }

    private JSONObject opSetGravity(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        int alignMode = req.optInt("alignMode", Gravity.CENTER);
        if (fw.view instanceof LinearLayout) {
            ((LinearLayout) fw.view).setGravity(alignMode);
        }
        if (fw.view instanceof TextView) {
            ((TextView) fw.view).setGravity(alignMode);
        }
        ViewGroup.LayoutParams lp = fw.view.getLayoutParams();
        if (lp instanceof LinearLayout.LayoutParams) {
            ((LinearLayout.LayoutParams) lp).gravity = alignMode;
            fw.view.setLayoutParams(lp);
        }
        return okRes(true);
    }

    private JSONObject opSetInputType(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null || !(fw.view instanceof EditText)) return okRes(false);
        int type = req.optInt("type", 1);
        int androidType;
        switch (type) {
            case 2:
                androidType = InputType.TYPE_CLASS_NUMBER;
                break;
            case 3:
                androidType = InputType.TYPE_CLASS_PHONE;
                break;
            case 4:
                androidType = InputType.TYPE_CLASS_DATETIME;
                break;
            case 128:
                androidType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD;
                break;
            case 1:
            default:
                androidType = InputType.TYPE_CLASS_TEXT;
                break;
        }
        ((EditText) fw.view).setInputType(androidType);
        return okRes(true);
    }

    private JSONObject opSetPadding(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        int l = req.optInt("l", 0);
        int t = req.optInt("t", 0);
        int r = req.optInt("r", 0);
        int b = req.optInt("b", 0);
        fw.view.setPadding(l, t, r, b);
        return okRes(true);
    }

    private JSONObject opSetVisiblity(JSONObject req) {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        if (fw == null) return okRes(false);
        int state = req.optInt("state", 0);
        fw.view.setVisibility(mapVisibilityState(state));
        return okRes(true);
    }

    private JSONObject opSetRowVisibleByGid(JSONObject req) {
        String layoutId = req.optString("layout", "").trim();
        String gid = req.optString("gid", "").trim();
        int state = req.optInt("state", 0);
        LayoutHolder lh = layouts.get(layoutId);
        if (lh == null || gid.isEmpty()) return okRes(false);
        int vis = mapVisibilityState(state);
        boolean matched = false;
        for (RowRecord rec : lh.rows) {
            if (gid.equals(rec.gid)) {
                rec.rowView.setVisibility(vis);
                matched = true;
            }
        }
        return okRes(matched);
    }

    private JSONObject opSetBackEnabled(JSONObject req) {
        LayoutHolder lh = layouts.get(req.optString("layout", "").trim());
        if (lh == null) return okRes(false);
        boolean enabled = req.optBoolean("enabled", true);
        lh.backListenerEnabled = enabled;
        if (lh.attached) {
            setLayoutFocusableOnMain(lh, enabled);
        }
        return okRes(true);
    }

    // ==================== 值读取与配置存取 ====================

    private JSONObject opGetText(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        String val = "";
        if (fw != null) {
            if (fw.view instanceof TextView) {
                CharSequence cs = ((TextView) fw.view).getText();
                val = cs != null ? cs.toString() : "";
            } else if (fw.view instanceof FlatSpinnerView) {
                val = ((FlatSpinnerView) fw.view).getSelectedText();
            } else if (fw.extraButton != null) {
                CharSequence cs = fw.extraButton.getText();
                val = cs != null ? cs.toString() : "";
            }
        }
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", val);
        return out;
    }

    private JSONObject opGetTextColor(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        int color = (fw != null) ? fw.textColor : COLOR_TEXT_PRIMARY;
        if (fw != null && fw.view instanceof TextView) {
            color = ((TextView) fw.view).getCurrentTextColor();
        }
        String hex = String.format(Locale.ROOT, "#%08x", color);
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", hex);
        return out;
    }

    private JSONObject opGetValue(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        String val = "";
        if (fw != null) {
            val = extractWidgetStringValue(fw);
        }
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", val);
        return out;
    }

    private JSONObject opGetData() throws Exception {
        JSONObject data = new JSONObject();
        for (FlatWidget fw : widgets.values()) {
            if (fw.name == null || fw.name.isEmpty()) continue;
            switch (fw.type) {
                case "checkbox":
                    data.put(fw.name, ((CheckBox) fw.view).isChecked());
                    break;
                case "edittext":
                    CharSequence cs = ((EditText) fw.view).getText();
                    data.put(fw.name, cs != null ? cs.toString() : "");
                    break;
                case "radiogroup":
                    data.put(fw.name, getRadioSelectedIndex((RadioGroup) fw.view));
                    break;
                case "spinner":
                    data.put(fw.name, ((FlatSpinnerView) fw.view).getSelectedIndex());
                    break;
                case "switch":
                    data.put(fw.name, ((Switch) fw.view).isChecked());
                    break;
                case "seekbar":
                case "progressbar":
                    data.put(fw.name, ((ProgressBar) fw.view).getProgress());
                    break;
                default:
                    break;
            }
        }
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("data", data);
        return out;
    }

    private JSONObject opGetEnable(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        boolean enabled = (fw != null) && fw.view.isEnabled();
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", enabled);
        return out;
    }

    private JSONObject opGetVisible(JSONObject req) throws Exception {
        FlatWidget fw = widgets.get(req.optString("name", "").trim());
        boolean visible = (fw != null) && (fw.view.getVisibility() == View.VISIBLE);
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("value", visible);
        return out;
    }

    private JSONObject opSaveProfile(JSONObject req) throws Exception {
        String path = req.optString("path", "").trim();
        if (path.isEmpty()) return okRes(false);
        JSONObject data = opGetData().getJSONObject("data");
        File f = new File(path);
        File parent = f.getParentFile();
        if (parent != null && !parent.exists()) {
            parent.mkdirs();
        }
        FileOutputStream fos = null;
        try {
            fos = new FileOutputStream(f);
            fos.write(data.toString(2).getBytes(StandardCharsets.UTF_8));
            fos.flush();
            return okRes(true);
        } catch (Throwable t) {
            return errRes("保存配置失败: " + t.getMessage());
        } finally {
            if (fos != null) {
                try { fos.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private JSONObject opLoadProfile(JSONObject req) throws Exception {
        String path = req.optString("path", "").trim();
        if (path.isEmpty()) return okRes(false);
        File f = new File(path);
        if (!f.exists() || !f.isFile()) return okRes(false);

        FileInputStream fis = null;
        try {
            fis = new FileInputStream(f);
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = fis.read(buf)) != -1) {
                baos.write(buf, 0, n);
            }
            String content = new String(baos.toByteArray(), StandardCharsets.UTF_8).trim();
            if (content.isEmpty()) return okRes(false);

            JSONObject obj = new JSONObject(content);
            applyDataObject(obj);
            return okRes(true);
        } catch (Throwable t) {
            return errRes("读取配置失败: " + t.getMessage());
        } finally {
            if (fis != null) {
                try { fis.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private JSONObject opApplyData(JSONObject req) {
        JSONObject data = req.optJSONObject("data");
        if (data == null) return okRes(false);
        applyDataObject(data);
        return okRes(true);
    }

    private void applyDataObject(JSONObject obj) {
        Iterator<String> keys = obj.keys();
        while (keys.hasNext()) {
            String k = keys.next();
            FlatWidget fw = widgets.get(k);
            if (fw == null) continue;
            Object val = obj.opt(k);
            fw.suppressEvents = true;
            try {
                switch (fw.type) {
                    case "checkbox":
                        ((CheckBox) fw.view).setChecked(toBool(val));
                        break;
                    case "edittext":
                        ((EditText) fw.view).setText(val != null ? String.valueOf(val) : "");
                        break;
                    case "radiogroup": {
                        RadioGroup rg = (RadioGroup) fw.view;
                        int idx = toInt(val, 0);
                        if (idx >= 0 && idx < rg.getChildCount()) {
                            View c = rg.getChildAt(idx);
                            if (c instanceof RadioButton) {
                                ((RadioButton) c).setChecked(true);
                            }
                        }
                        break;
                    }
                    case "spinner":
                        ((FlatSpinnerView) fw.view).setSelection(toInt(val, 0));
                        break;
                    case "switch":
                        ((Switch) fw.view).setChecked(toBool(val));
                        break;
                    case "seekbar":
                    case "progressbar":
                        ((ProgressBar) fw.view).setProgress(toInt(val, 0));
                        break;
                    default:
                        break;
                }
            } finally {
                fw.suppressEvents = false;
            }
        }
    }

    // ==================== 内部辅助方法 ====================

    private void populateRadioGroup(final FlatWidget fw, final RadioGroup rg, List<String> items, int select, boolean horizontal) {
        final LayoutHolder owner = fw.owner;
        Context ctx = owner.ctx;
        fw.suppressEvents = true;
        rg.setOnCheckedChangeListener(null);
        rg.removeAllViews();
        rg.setOrientation(horizontal ? RadioGroup.HORIZONTAL : RadioGroup.VERTICAL);
        fw.options = new ArrayList<>(items);

        int clampedSel = (items.isEmpty()) ? -1 : Math.max(0, Math.min(select, items.size() - 1));
        for (int i = 0; i < items.size(); i++) {
            RadioButton rb = new RadioButton(ctx);
            rb.setId(View.generateViewId());
            rb.setText(items.get(i));
            rb.setTextColor(fw.textColor);
            rb.setTextSize(TypedValue.COMPLEX_UNIT_SP, fw.textSizeSp);
            if (horizontal && i > 0) {
                RadioGroup.LayoutParams lp = new RadioGroup.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                lp.leftMargin = dp(ctx, 8);
                rg.addView(rb, lp);
            } else {
                rg.addView(rb);
            }
            if (i == clampedSel) {
                rb.setChecked(true);
            }
        }
        applyTextSizeAndAutoFit(fw);
        fw.suppressEvents = false;

        rg.setOnCheckedChangeListener(new RadioGroup.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(RadioGroup group, int checkedId) {
                if (!fw.suppressEvents) {
                    int idx = getRadioSelectedIndex(group);
                    String label = (idx >= 0 && idx < fw.options.size()) ? fw.options.get(idx) : "";
                    engine.emitFlatEvent(owner.name, fw.name, "change", idx, label, idx);
                }
            }
        });
    }

    private void applyTextSizeAndAutoFit(FlatWidget fw) {
        Context ctx = fw.owner.ctx;
        float sizeSp = fw.textSizeSp;
        if (fw.view instanceof CheckBox) {
            CheckBox cb = (CheckBox) fw.view;
            cb.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
            if (fw.autoFitSize) {
                float textPx = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, sizeSp, ctx.getResources().getDisplayMetrics());
                int boxPx = Math.max(dp(ctx, 10), Math.round(textPx * 1.25f));
                cb.setButtonDrawable(createScaledCheckDrawable(boxPx, COLOR_ACCENT, COLOR_TEXT_HINT));
                int pad = Math.max(2, Math.round(textPx * 0.25f));
                cb.setPadding(pad, pad, pad, pad);
                cb.setMinHeight(0);
                cb.setMinimumHeight(0);
            }
        } else if (fw.view instanceof RadioGroup) {
            RadioGroup rg = (RadioGroup) fw.view;
            float textPx = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, sizeSp, ctx.getResources().getDisplayMetrics());
            int circlePx = Math.max(dp(ctx, 10), Math.round(textPx * 1.25f));
            for (int i = 0; i < rg.getChildCount(); i++) {
                View c = rg.getChildAt(i);
                if (c instanceof RadioButton) {
                    RadioButton rb = (RadioButton) c;
                    rb.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
                    if (fw.autoFitSize) {
                        rb.setButtonDrawable(createScaledRadioDrawable(circlePx, COLOR_ACCENT, COLOR_TEXT_HINT));
                        int pad = Math.max(2, Math.round(textPx * 0.25f));
                        rb.setPadding(pad, pad, pad, pad);
                        rb.setMinHeight(0);
                        rb.setMinimumHeight(0);
                    }
                }
            }
        } else if (fw.view instanceof FlatSpinnerView) {
            FlatSpinnerView sp = (FlatSpinnerView) fw.view;
            sp.setTextSizeSp(sizeSp, fw.autoFitSize);
        } else if (fw.view instanceof TextView) {
            ((TextView) fw.view).setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
        } else if (fw.extraButton != null) {
            fw.extraButton.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp);
        }
    }

    private void attachWidget(ContainerTarget target, View view, JSONObject req, int w, int h, boolean isButton) {
        if (target.absoluteCanvas != null) {
            int resolvedW = resolvePxDim(w, ViewGroup.LayoutParams.WRAP_CONTENT);
            int resolvedH = resolvePxDim(h, ViewGroup.LayoutParams.WRAP_CONTENT);
            int x = Math.max(0, req.optInt("x", 0));
            int y = Math.max(0, req.optInt("y", 0));
            FrameLayout.LayoutParams flp = new FrameLayout.LayoutParams(resolvedW, resolvedH);
            flp.gravity = Gravity.TOP | Gravity.START;
            flp.leftMargin = x;
            flp.topMargin = y;
            target.absoluteCanvas.addView(view, flp);
            int needH = y + (resolvedH > 0 ? resolvedH : dp(target.owner.ctx, 48));
            if (target.absoluteCanvas.getMinimumHeight() < needH) {
                target.absoluteCanvas.setMinimumHeight(needH);
            }
            return;
        }
        attachToCurrentRow(target, view, w, h, isButton);
    }

    private void attachToCurrentRow(ContainerTarget target, View view, int w, int h, boolean isButton) {
        Context ctx = target.owner.ctx;
        if (target.currentRow == null) {
            LinearLayout row = new LinearLayout(ctx);
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(Gravity.CENTER_VERTICAL);
            LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            rlp.topMargin = dp(ctx, 4);
            rlp.bottomMargin = dp(ctx, 4);
            target.column.addView(row, rlp);
            target.currentRow = row;
            target.owner.rows.add(new RowRecord("", "", row));
        }

        int resolvedW = resolvePxDim(w, ViewGroup.LayoutParams.WRAP_CONTENT);
        int resolvedH = resolvePxDim(h, ViewGroup.LayoutParams.WRAP_CONTENT);
        LinearLayout.LayoutParams lp;
        if (resolvedW == ViewGroup.LayoutParams.MATCH_PARENT) {
            lp = new LinearLayout.LayoutParams(0, resolvedH, 1f);
        } else {
            lp = new LinearLayout.LayoutParams(resolvedW, resolvedH);
        }
        if (target.currentRow.getChildCount() > 0) {
            lp.leftMargin = dp(ctx, 6);
        }
        if (isButton && resolvedH == ViewGroup.LayoutParams.WRAP_CONTENT) {
            view.setMinimumHeight(dp(ctx, 36));
        }
        target.currentRow.addView(view, lp);
    }

    private void applyOptionalSize(View view, JSONObject req) {
        boolean hasW = req.has("w") && !req.isNull("w");
        boolean hasH = req.has("h") && !req.isNull("h");
        if (!hasW && !hasH) return;
        ViewGroup.LayoutParams lp = view.getLayoutParams();
        if (lp == null) return;
        if (hasW) lp.width = resolvePxDim(req.optInt("w", lp.width), lp.width);
        if (hasH) lp.height = resolvePxDim(req.optInt("h", lp.height), lp.height);
        view.setLayoutParams(lp);
    }

    private FlatWidget registerWidget(LayoutHolder owner, String name, String type, View view) {
        FlatWidget fw = new FlatWidget(name, type, owner, view);
        if (name != null && !name.isEmpty()) {
            widgets.put(name, fw);
            owner.ownedWidgetNames.add(name);
        }
        return fw;
    }

    private void closeLayoutFromUser(LayoutHolder lh) {
        if (lh == null) return;
        String name = lh.name;
        cleanupLayoutWebViews(lh);
        detachLayoutOnMain(lh);
        removeLayoutEntries(name);
        engine.emitFlatEvent(name, name, "close", null, null, -1);
    }

    private void removeLayoutEntries(String layoutName) {
        LayoutHolder old = layouts.remove(layoutName);
        if (old == null) return;
        detachLayoutOnMain(old);
        for (String cname : old.ownedContainerNames) {
            containers.remove(cname);
        }
        for (String wname : old.ownedWidgetNames) {
            widgets.remove(wname);
        }
    }

    private void cleanupLayoutWebViews(LayoutHolder lh) {
        for (String wname : lh.ownedWidgetNames) {
            FlatWidget fw = widgets.get(wname);
            if (fw != null && fw.webView != null) {
                try {
                    fw.webView.stopLoading();
                    fw.webView.destroy();
                } catch (Throwable ignored) {
                }
                fw.webView = null;
            }
        }
    }

    private void detachLayoutOnMain(LayoutHolder lh) {
        if (!lh.attached) return;
        lh.attached = false;
        try {
            lh.wm.removeViewImmediate(lh.rootCard);
        } catch (Throwable t) {
            try { lh.wm.removeView(lh.rootCard); } catch (Throwable ignored) {}
        }
    }

    private void safeUpdateLayout(LayoutHolder lh) {
        if (!lh.attached) return;
        try {
            lh.wm.updateViewLayout(lh.rootCard, lh.lp);
        } catch (Throwable ignored) {
        }
    }

    private void setLayoutFocusableOnMain(LayoutHolder lh, boolean focusable) {
        boolean cur = (lh.lp.flags & WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE) == 0;
        if (cur == focusable) return;
        if (focusable) {
            lh.lp.flags &= ~WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        } else {
            lh.lp.flags |= WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE;
        }
        safeUpdateLayout(lh);
    }

    private void attachDragListener(final LayoutHolder lh, View handle) {
        handle.setOnTouchListener(new View.OnTouchListener() {
            private float downRawX, downRawY;
            private int startX, startY;
            private boolean moved;

            @Override
            public boolean onTouch(View v, MotionEvent ev) {
                switch (ev.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downRawX = ev.getRawX();
                        downRawY = ev.getRawY();
                        startX = lh.lp.x;
                        startY = lh.lp.y;
                        moved = false;
                        return true;
                    case MotionEvent.ACTION_MOVE: {
                        int dx = Math.round(ev.getRawX() - downRawX);
                        int dy = Math.round(ev.getRawY() - downRawY);
                        if (Math.abs(dx) > 4 || Math.abs(dy) > 4) {
                            moved = true;
                        }
                        if (moved) {
                            lh.lp.x = startX + dx;
                            lh.lp.y = startY + dy;
                            safeUpdateLayout(lh);
                        }
                        return true;
                    }
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        return moved;
                    default:
                        return false;
                }
            }
        });
    }

    private Button createStyledButton(Context ctx, String text, int bgColor, int textColor) {
        Button btn = new Button(ctx);
        btn.setText(text);
        btn.setAllCaps(false);
        btn.setSoundEffectsEnabled(false);
        btn.setHapticFeedbackEnabled(false);
        btn.setTextColor(textColor);
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        btn.setPadding(dp(ctx, 12), dp(ctx, 6), dp(ctx, 12), dp(ctx, 6));
        btn.setMinWidth(0);
        btn.setMinimumWidth(0);
        btn.setMinHeight(0);
        btn.setMinimumHeight(0);
        GradientDrawable gd = new GradientDrawable();
        gd.setColor(bgColor);
        gd.setCornerRadius(dp(ctx, 8));
        btn.setBackground(gd);
        return btn;
    }

    private void styleTabHeaders(Context ctx, FlatWidget tabViewWidget, int selectedIdx) {
        for (int i = 0; i < tabViewWidget.tabButtons.size(); i++) {
            TextView b = tabViewWidget.tabButtons.get(i);
            GradientDrawable gd = new GradientDrawable();
            gd.setCornerRadius(dp(ctx, 7));
            if (i == selectedIdx) {
                gd.setColor(COLOR_TAB_ACTIVE);
                b.setTextColor(Color.WHITE);
            } else {
                gd.setColor(Color.TRANSPARENT);
                b.setTextColor(COLOR_TEXT_HINT);
            }
            b.setBackground(gd);
        }
    }

    private String extractWidgetStringValue(FlatWidget fw) {
        switch (fw.type) {
            case "checkbox":
                return ((CheckBox) fw.view).isChecked() ? "true" : "false";
            case "switch":
                return ((Switch) fw.view).isChecked() ? "true" : "false";
            case "seekbar":
            case "progressbar":
                return String.valueOf(((ProgressBar) fw.view).getProgress());
            case "edittext": {
                CharSequence cs = ((EditText) fw.view).getText();
                return cs != null ? cs.toString() : "";
            }
            case "radiogroup":
                return String.valueOf(getRadioSelectedIndex((RadioGroup) fw.view));
            case "spinner":
                return String.valueOf(((FlatSpinnerView) fw.view).getSelectedIndex());
            case "button":
            case "textview": {
                CharSequence cs = ((TextView) fw.view).getText();
                return cs != null ? cs.toString() : "";
            }
            default:
                return "";
        }
    }

    private static int getRadioSelectedIndex(RadioGroup rg) {
        int checkedId = rg.getCheckedRadioButtonId();
        if (checkedId == -1) return -1;
        for (int i = 0; i < rg.getChildCount(); i++) {
            if (rg.getChildAt(i).getId() == checkedId) {
                return i;
            }
        }
        return -1;
    }

    private static int mapVisibilityState(int state) {
        // 兼容懒人精灵 (0/1=显示, 2=隐藏占位, 3=隐藏不占位) 与 Android 原生 (0=VISIBLE, 4=INVISIBLE, 8=GONE)
        switch (state) {
            case 2:
            case View.INVISIBLE: // 4
                return View.INVISIBLE;
            case 3:
            case View.GONE: // 8
                return View.GONE;
            case 0:
            case 1:
            default:
                return View.VISIBLE;
        }
    }

    private static int resolvePxDim(int raw, int fallback) {
        if (raw == ViewGroup.LayoutParams.MATCH_PARENT || raw == ViewGroup.LayoutParams.WRAP_CONTENT) {
            return raw;
        }
        return raw > 0 ? raw : fallback;
    }

    private static int resolveWindowWidth(Context ctx, int rawW, int screenW) {
        if (rawW == ViewGroup.LayoutParams.MATCH_PARENT) {
            return Math.round(screenW * 0.94f);
        }
        if (rawW == ViewGroup.LayoutParams.WRAP_CONTENT) {
            return ViewGroup.LayoutParams.WRAP_CONTENT;
        }
        return rawW > 0 ? Math.min(rawW, screenW) : ViewGroup.LayoutParams.WRAP_CONTENT;
    }

    private static int resolveWindowHeight(int rawH, int screenH) {
        if (rawH == ViewGroup.LayoutParams.MATCH_PARENT) {
            return Math.round(screenH * 0.88f);
        }
        if (rawH == ViewGroup.LayoutParams.WRAP_CONTENT) {
            return ViewGroup.LayoutParams.WRAP_CONTENT;
        }
        return rawH > 0 ? Math.min(rawH, screenH) : ViewGroup.LayoutParams.WRAP_CONTENT;
    }

    private static String normalizeUrl(String url) {
        if (url == null) return "";
        String u = url.trim();
        if (u.isEmpty()) return "";
        String lower = u.toLowerCase(Locale.ROOT);
        if (lower.startsWith("http://") || lower.startsWith("https://")
                || lower.startsWith("file://") || lower.startsWith("data:")
                || lower.startsWith("about:")) {
            return u;
        }
        return "https://" + u;
    }

    private static void loadImageToView(ImageView iv, String path, String base64) {
        try {
            Bitmap bmp = null;
            if (base64 != null && !base64.isEmpty()) {
                byte[] bytes = Base64.decode(base64, Base64.DEFAULT);
                bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
            } else if (path != null && !path.isEmpty()) {
                File f = new File(path);
                if (f.exists() && f.isFile()) {
                    bmp = BitmapFactory.decodeFile(f.getAbsolutePath());
                }
            }
            if (bmp != null) {
                iv.setImageBitmap(bmp);
            }
        } catch (Throwable ignored) {
        }
    }

    private static int parseColorFlexible(Object raw, int fallback) {
        if (raw == null || raw == JSONObject.NULL) return fallback;
        if (raw instanceof Number) {
            long v = ((Number) raw).longValue();
            return (int) (v & 0xFFFFFFFFL);
        }
        String s = String.valueOf(raw).trim();
        if (s.isEmpty()) return fallback;
        try {
            if (s.startsWith("0x") || s.startsWith("0X")) {
                return (int) (Long.parseLong(s.substring(2), 16) & 0xFFFFFFFFL);
            }
            if (!s.startsWith("#")) {
                s = "#" + s;
            }
            return Color.parseColor(s);
        } catch (Throwable ignored) {
            return fallback;
        }
    }

    private static boolean toBool(Object v) {
        if (v instanceof Boolean) return (Boolean) v;
        if (v instanceof Number) return ((Number) v).intValue() != 0;
        if (v == null) return false;
        String s = String.valueOf(v).trim().toLowerCase(Locale.ROOT);
        return "true".equals(s) || "1".equals(s);
    }

    private static int toInt(Object v, int fallback) {
        if (v instanceof Number) return ((Number) v).intValue();
        if (v == null) return fallback;
        try {
            return Integer.parseInt(String.valueOf(v).trim());
        } catch (Throwable ignored) {
            return fallback;
        }
    }

    private static List<String> jsonArrayToList(JSONArray arr) {
        List<String> out = new ArrayList<>();
        if (arr != null) {
            for (int i = 0; i < arr.length(); i++) {
                out.add(arr.optString(i, ""));
            }
        }
        return out;
    }

    private static List<List<String>> json2DArrayToList(JSONArray arr) {
        List<List<String>> out = new ArrayList<>();
        if (arr != null) {
            for (int i = 0; i < arr.length(); i++) {
                JSONArray r = arr.optJSONArray(i);
                if (r != null) {
                    out.add(jsonArrayToList(r));
                }
            }
        }
        return out;
    }

    private static int dp(Context ctx, float value) {
        DisplayMetrics dm = ctx.getResources().getDisplayMetrics();
        return Math.round(value * (dm != null ? dm.density : 2.0f));
    }

    private static JSONObject okRes() {
        return okRes(true);
    }

    private static JSONObject okRes(boolean ok) {
        JSONObject o = new JSONObject();
        try {
            o.put("ok", ok);
        } catch (Throwable ignored) {
        }
        return o;
    }

    private static JSONObject errRes(String msg) {
        JSONObject o = new JSONObject();
        try {
            o.put("ok", false);
            o.put("err", msg != null ? msg : "error");
        } catch (Throwable ignored) {
        }
        return o;
    }

    // ==================== 自适应缩放 Vector 勾选框/单选框 Drawable ====================

    private static StateListDrawable createScaledCheckDrawable(final int sizePx, final int checkedColor, final int uncheckedColor) {
        StateListDrawable sld = new StateListDrawable();
        sld.addState(new int[]{android.R.attr.state_checked}, new CheckBoxShapeDrawable(sizePx, true, checkedColor));
        sld.addState(new int[]{}, new CheckBoxShapeDrawable(sizePx, false, uncheckedColor));
        return sld;
    }

    private static StateListDrawable createScaledRadioDrawable(final int sizePx, final int checkedColor, final int uncheckedColor) {
        StateListDrawable sld = new StateListDrawable();
        sld.addState(new int[]{android.R.attr.state_checked}, new RadioShapeDrawable(sizePx, true, checkedColor));
        sld.addState(new int[]{}, new RadioShapeDrawable(sizePx, false, uncheckedColor));
        return sld;
    }

    private static final class CheckBoxShapeDrawable extends Drawable {
        private final int size;
        private final boolean checked;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        CheckBoxShapeDrawable(int size, boolean checked, int color) {
            this.size = size;
            this.checked = checked;
            this.paint.setColor(color);
        }

        @Override public int getIntrinsicWidth() { return size; }
        @Override public int getIntrinsicHeight() { return size; }
        @Override public void setAlpha(int alpha) { paint.setAlpha(alpha); }
        @Override public void setColorFilter(ColorFilter cf) { paint.setColorFilter(cf); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }

        @Override
        public void draw(Canvas canvas) {
            float stroke = Math.max(1.5f, size * 0.12f);
            float pad = stroke;
            RectF rect = new RectF(pad, pad, size - pad, size - pad);
            float radius = size * 0.18f;
            if (checked) {
                paint.setStyle(Paint.Style.FILL);
                canvas.drawRoundRect(rect, radius, radius, paint);
                Paint tick = new Paint(Paint.ANTI_ALIAS_FLAG);
                tick.setColor(Color.WHITE);
                tick.setStyle(Paint.Style.STROKE);
                tick.setStrokeWidth(Math.max(1.5f, size * 0.13f));
                tick.setStrokeCap(Paint.Cap.ROUND);
                tick.setStrokeJoin(Paint.Join.ROUND);
                Path p = new Path();
                p.moveTo(size * 0.24f, size * 0.52f);
                p.lineTo(size * 0.43f, size * 0.72f);
                p.lineTo(size * 0.77f, size * 0.30f);
                canvas.drawPath(p, tick);
            } else {
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(stroke);
                canvas.drawRoundRect(rect, radius, radius, paint);
            }
        }
    }

    private static final class RadioShapeDrawable extends Drawable {
        private final int size;
        private final boolean checked;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        RadioShapeDrawable(int size, boolean checked, int color) {
            this.size = size;
            this.checked = checked;
            this.paint.setColor(color);
        }

        @Override public int getIntrinsicWidth() { return size; }
        @Override public int getIntrinsicHeight() { return size; }
        @Override public void setAlpha(int alpha) { paint.setAlpha(alpha); }
        @Override public void setColorFilter(ColorFilter cf) { paint.setColorFilter(cf); }
        @Override public int getOpacity() { return PixelFormat.TRANSLUCENT; }

        @Override
        public void draw(Canvas canvas) {
            float cx = size * 0.5f;
            float cy = size * 0.5f;
            float stroke = Math.max(1.5f, size * 0.12f);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(stroke);
            canvas.drawCircle(cx, cy, cx - stroke, paint);
            if (checked) {
                paint.setStyle(Paint.Style.FILL);
                canvas.drawCircle(cx, cy, size * 0.26f, paint);
            }
        }
    }

    // ==================== 抗 BadTokenException 定制原生下拉框控件 ====================

    private static final class FlatSpinnerView extends LinearLayout {
        interface OnItemSelected {
            void onSelected(int index, String label);
        }

        private final TextView labelView;
        private final TextView arrowView;
        private List<String> items = new ArrayList<>();
        private int selectedIndex = 0;
        private int textColor = COLOR_TEXT_PRIMARY;
        private float textSizeSp = 14f;
        private OnItemSelected listener;

        FlatSpinnerView(Context ctx) {
            super(ctx);
            setOrientation(HORIZONTAL);
            setGravity(Gravity.CENTER_VERTICAL);
            setPadding(dp(ctx, 10), dp(ctx, 6), dp(ctx, 10), dp(ctx, 6));
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(COLOR_INPUT_BG);
            bg.setCornerRadius(dp(ctx, 8));
            bg.setStroke(Math.max(1, dp(ctx, 1)), 0x448CA0C4);
            setBackground(bg);

            labelView = new TextView(ctx);
            labelView.setTextColor(textColor);
            labelView.setTextSize(TypedValue.COMPLEX_UNIT_SP, textSizeSp);
            labelView.setSingleLine(true);
            labelView.setEllipsize(TextUtils.TruncateAt.END);
            addView(labelView, new LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

            arrowView = new TextView(ctx);
            arrowView.setText("▼");
            arrowView.setTextColor(COLOR_TEXT_HINT);
            arrowView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f);
            LayoutParams alp = new LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            alp.leftMargin = dp(ctx, 8);
            addView(arrowView, alp);

            setOnClickListener(new OnClickListener() {
                @Override
                public void onClick(View v) {
                    showDropdown();
                }
            });
        }

        void setOnItemSelected(OnItemSelected l) {
            this.listener = l;
        }

        void setItems(List<String> newItems, int sel) {
            this.items = new ArrayList<>(newItems);
            if (items.isEmpty()) {
                this.selectedIndex = -1;
                labelView.setText("");
            } else {
                this.selectedIndex = Math.max(0, Math.min(sel, items.size() - 1));
                labelView.setText(items.get(this.selectedIndex));
            }
        }

        void setSelection(int sel) {
            if (items.isEmpty()) return;
            this.selectedIndex = Math.max(0, Math.min(sel, items.size() - 1));
            labelView.setText(items.get(this.selectedIndex));
        }

        int getSelectedIndex() {
            return selectedIndex;
        }

        String getSelectedText() {
            return (selectedIndex >= 0 && selectedIndex < items.size()) ? items.get(selectedIndex) : "";
        }

        void setTextColor(int color) {
            this.textColor = color;
            labelView.setTextColor(color);
        }

        void setTextSizeSp(float sp, boolean autoFit) {
            this.textSizeSp = sp;
            labelView.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
            if (autoFit) {
                arrowView.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(5f, sp * 0.72f));
                int padH = Math.max(4, Math.round(sp * 0.7f));
                int padV = Math.max(2, Math.round(sp * 0.42f));
                setPadding(dp(getContext(), padH * 0.5f), dp(getContext(), padV * 0.5f),
                        dp(getContext(), padH * 0.5f), dp(getContext(), padV * 0.5f));
            }
        }

        private void showDropdown() {
            if (items.isEmpty()) return;
            Context ctx = getContext();
            LinearLayout listLayout = new LinearLayout(ctx);
            listLayout.setOrientation(VERTICAL);
            GradientDrawable bg = new GradientDrawable();
            bg.setColor(0xF8242C3D);
            bg.setCornerRadius(dp(ctx, 8));
            bg.setStroke(Math.max(1, dp(ctx, 1)), COLOR_BORDER);
            listLayout.setBackground(bg);
            listLayout.setPadding(dp(ctx, 4), dp(ctx, 4), dp(ctx, 4), dp(ctx, 4));

            ScrollView sv = new ScrollView(ctx);
            sv.addView(listLayout);

            int popW = Math.max(getWidth(), dp(ctx, 140));
            final PopupWindow popup = new PopupWindow(sv, popW, ViewGroup.LayoutParams.WRAP_CONTENT, true);
            popup.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            popup.setOutsideTouchable(true);
            if (Build.VERSION.SDK_INT >= 21) {
                popup.setElevation(dp(ctx, 8));
            }

            for (int i = 0; i < items.size(); i++) {
                final int idx = i;
                final String itemText = items.get(i);
                TextView tv = new TextView(ctx);
                tv.setText(itemText);
                tv.setTextColor(i == selectedIndex ? Color.WHITE : COLOR_TEXT_PRIMARY);
                tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(11f, textSizeSp));
                tv.setPadding(dp(ctx, 10), dp(ctx, 8), dp(ctx, 10), dp(ctx, 8));
                if (i == selectedIndex) {
                    GradientDrawable selBg = new GradientDrawable();
                    selBg.setColor(COLOR_ACCENT);
                    selBg.setCornerRadius(dp(ctx, 6));
                    tv.setBackground(selBg);
                }
                tv.setOnClickListener(new OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        selectedIndex = idx;
                        labelView.setText(itemText);
                        popup.dismiss();
                        if (listener != null) {
                            listener.onSelected(idx, itemText);
                        }
                    }
                });
                listLayout.addView(tv, new LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            }

            try {
                popup.showAsDropDown(this, 0, dp(ctx, 2));
            } catch (Throwable ignored) {
                // 极端窗口 token 限制下轮转选择下一项作为兜底
                int next = (selectedIndex + 1) % items.size();
                selectedIndex = next;
                labelView.setText(items.get(next));
                if (listener != null) {
                    listener.onSelected(next, items.get(next));
                }
            }
        }
    }

    // ==================== 原生表格控件 (TableView) ====================

    private final class TableViewHolder {
        final Context ctx;
        final LayoutHolder owner;
        final String name;
        final LinearLayout root;
        final LinearLayout headerRow;
        final ScrollView bodyScroll;
        final LinearLayout bodyRows;

        final List<String> headers = new ArrayList<>();
        final List<List<String>> rows = new ArrayList<>();
        int selectedIndex = -1;

        boolean showHeader = true;
        int headerBgColor = 0xFF28344B;
        int headerTextColor = 0xFFFFFFFF;
        float headerTextSizeSp = 13f;
        int rowBgColor = 0xFF1E2534;
        int rowSelColor = 0xFF2F64A8;
        int rowTextColor = 0xFFE6ECF5;
        float rowTextSizeSp = 13f;
        int rowHeightPx = ViewGroup.LayoutParams.WRAP_CONTENT;

        TableViewHolder(Context ctx, LayoutHolder owner, String name, List<String> headers, List<List<String>> data) {
            this.ctx = ctx;
            this.owner = owner;
            this.name = name;
            this.headers.addAll(headers);
            for (List<String> r : data) {
                this.rows.add(new ArrayList<>(r));
            }

            this.root = new LinearLayout(ctx);
            this.root.setOrientation(LinearLayout.VERTICAL);
            GradientDrawable border = new GradientDrawable();
            border.setColor(0xFF161B26);
            border.setCornerRadius(dp(ctx, 6));
            border.setStroke(Math.max(1, dp(ctx, 1)), COLOR_BORDER);
            this.root.setBackground(border);
            this.root.setClipToOutline(true);

            this.headerRow = new LinearLayout(ctx);
            this.headerRow.setOrientation(LinearLayout.HORIZONTAL);
            this.root.addView(headerRow, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

            this.bodyScroll = new ScrollView(ctx);
            this.bodyRows = new LinearLayout(ctx);
            this.bodyRows.setOrientation(LinearLayout.VERTICAL);
            this.bodyScroll.addView(bodyRows, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            this.root.addView(bodyScroll, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

            rebuildAll();
        }

        boolean addRow(List<String> rowData) {
            if (rowData == null) return false;
            if (!headers.isEmpty() && rowData.size() != headers.size()) {
                return false;
            }
            rows.add(new ArrayList<>(rowData));
            rebuildRows();
            return true;
        }

        boolean removeRow(int idx) {
            if (idx < 0 || idx >= rows.size()) return false;
            rows.remove(idx);
            if (selectedIndex == idx) {
                selectedIndex = -1;
            } else if (selectedIndex > idx) {
                selectedIndex--;
            }
            rebuildRows();
            return true;
        }

        void applyAttribs(JSONObject a) {
            if (a.has("width") || a.has("height")) {
                ViewGroup.LayoutParams lp = root.getLayoutParams();
                if (lp != null) {
                    if (a.has("width")) lp.width = resolvePxDim(a.optInt("width", lp.width), lp.width);
                    if (a.has("height")) lp.height = resolvePxDim(a.optInt("height", lp.height), lp.height);
                    root.setLayoutParams(lp);
                    // 若 height 为 WRAP_CONTENT，bodyScroll 也切为 WRAP_CONTENT 避免塌陷
                    LinearLayout.LayoutParams slp = (LinearLayout.LayoutParams) bodyScroll.getLayoutParams();
                    if (lp.height == ViewGroup.LayoutParams.WRAP_CONTENT) {
                        slp.height = ViewGroup.LayoutParams.WRAP_CONTENT;
                        slp.weight = 0f;
                    } else {
                        slp.height = 0;
                        slp.weight = 1f;
                    }
                    bodyScroll.setLayoutParams(slp);
                }
            }
            if (a.has("showheader")) showHeader = a.optBoolean("showheader", true);
            if (a.has("headerbgcolor")) headerBgColor = parseColorFlexible(a.opt("headerbgcolor"), headerBgColor);
            if (a.has("headertextcolor")) headerTextColor = parseColorFlexible(a.opt("headertextcolor"), headerTextColor);
            if (a.has("headertextsize")) headerTextSizeSp = (float) a.optDouble("headertextsize", headerTextSizeSp);
            if (a.has("rowbgcolor")) rowBgColor = parseColorFlexible(a.opt("rowbgcolor"), rowBgColor);
            if (a.has("rowselcolor")) rowSelColor = parseColorFlexible(a.opt("rowselcolor"), rowSelColor);
            if (a.has("rowtextcolor")) rowTextColor = parseColorFlexible(a.opt("rowtextcolor"), rowTextColor);
            if (a.has("rowtextsize")) rowTextSizeSp = (float) a.optDouble("rowtextsize", rowTextSizeSp);
            if (a.has("rowheight")) {
                int rh = a.optInt("rowheight", ViewGroup.LayoutParams.WRAP_CONTENT);
                rowHeightPx = (rh > 0) ? rh : ViewGroup.LayoutParams.WRAP_CONTENT;
            }
            rebuildAll();
        }

        void rebuildAll() {
            headerRow.removeAllViews();
            headerRow.setVisibility(showHeader ? View.VISIBLE : View.GONE);
            headerRow.setBackgroundColor(headerBgColor);
            int padH = dp(ctx, 8);
            int padV = dp(ctx, 7);
            for (String col : headers) {
                TextView cell = new TextView(ctx);
                cell.setText(col);
                cell.setTextColor(headerTextColor);
                cell.setTextSize(TypedValue.COMPLEX_UNIT_SP, headerTextSizeSp);
                cell.setTypeface(Typeface.DEFAULT_BOLD);
                cell.setGravity(Gravity.CENTER);
                cell.setSingleLine(true);
                cell.setEllipsize(TextUtils.TruncateAt.END);
                cell.setPadding(padH, padV, padH, padV);
                headerRow.addView(cell, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
            }
            rebuildRows();
        }

        void rebuildRows() {
            bodyRows.removeAllViews();
            int padH = dp(ctx, 8);
            int padV = dp(ctx, 6);
            for (int r = 0; r < rows.size(); r++) {
                final int rowIdx = r;
                List<String> rowData = rows.get(r);
                LinearLayout rowView = new LinearLayout(ctx);
                rowView.setOrientation(LinearLayout.HORIZONTAL);
                rowView.setGravity(Gravity.CENTER_VERTICAL);
                rowView.setBackgroundColor(rowIdx == selectedIndex ? rowSelColor : rowBgColor);
                int colCount = Math.max(headers.size(), rowData.size());
                for (int c = 0; c < colCount; c++) {
                    String cellText = (c < rowData.size()) ? rowData.get(c) : "";
                    TextView tv = new TextView(ctx);
                    tv.setText(cellText);
                    tv.setTextColor(rowTextColor);
                    tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, rowTextSizeSp);
                    tv.setGravity(Gravity.CENTER);
                    tv.setSingleLine(true);
                    tv.setEllipsize(TextUtils.TruncateAt.END);
                    tv.setPadding(padH, padV, padH, padV);
                    rowView.addView(tv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
                }
                rowView.setOnClickListener(new View.OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        selectedIndex = rowIdx;
                        refreshSelectionColors();
                        engine.emitFlatEvent(owner.name, name, "change", rowIdx, null, rowIdx);
                    }
                });
                bodyRows.addView(rowView, new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, rowHeightPx));

                View sep = new View(ctx);
                sep.setBackgroundColor(0x22FFFFFF);
                bodyRows.addView(sep, new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, 1));
            }
        }

        private void refreshSelectionColors() {
            for (int r = 0; r < rows.size(); r++) {
                int childIdx = r * 2;
                if (childIdx < bodyRows.getChildCount()) {
                    bodyRows.getChildAt(childIdx).setBackgroundColor(r == selectedIndex ? rowSelColor : rowBgColor);
                }
            }
        }
    }

    // ==================== 数据结构 ====================

    private static final class LayoutHolder {
        final String name;
        final Context ctx;
        final WindowManager wm;
        final int displayId;
        final int initW;
        final int initH;

        WindowManager.LayoutParams lp;
        LinearLayout rootCard;
        LinearLayout titleBar;
        View titleDivider;
        TextView titleView;
        ScrollView bodyScroll;
        LinearLayout contentColumn;
        View bottomDivider;
        LinearLayout bottomBar;

        boolean attached;
        boolean backListenerEnabled;
        int windowTypeUsed;

        final List<RowRecord> rows = new ArrayList<>();
        final List<String> ownedContainerNames = new ArrayList<>();
        final List<String> ownedWidgetNames = new ArrayList<>();

        LayoutHolder(String name, Context ctx, WindowManager wm, int displayId, int w, int h) {
            this.name = name;
            this.ctx = ctx;
            this.wm = wm;
            this.displayId = displayId;
            this.initW = w;
            this.initH = h;
        }
    }

    private static final class ContainerTarget {
        final String name;
        final LayoutHolder owner;
        final LinearLayout column;
        final FrameLayout absoluteCanvas;
        LinearLayout currentRow;

        ContainerTarget(String name, LayoutHolder owner, LinearLayout column, FrameLayout absoluteCanvas) {
            this.name = name;
            this.owner = owner;
            this.column = column;
            this.absoluteCanvas = absoluteCanvas;
        }
    }

    private static final class RowRecord {
        final String rowId;
        final String gid;
        final LinearLayout rowView;

        RowRecord(String rowId, String gid, LinearLayout rowView) {
            this.rowId = rowId;
            this.gid = gid;
            this.rowView = rowView;
        }
    }

    private static final class FlatWidget {
        final String name;
        final String type;
        final LayoutHolder owner;
        final View view;

        String gid = "";
        int textColor = COLOR_TEXT_PRIMARY;
        float textSizeSp = 14f;
        boolean autoFitSize = false;
        boolean suppressEvents = false;

        List<String> options = new ArrayList<>();
        LinearLayout tabHeaderStrip;
        FrameLayout tabPageHost;
        List<TextView> tabButtons;
        List<View> tabPages;
        int selectedTabIndex = 0;
        TextView extraButton;
        WebView webView;
        TableViewHolder tableHolder;

        FlatWidget(String name, String type, LayoutHolder owner, View view) {
            this.name = name;
            this.type = type;
            this.owner = owner;
            this.view = view;
        }
    }
}
