package com.autoplay.engine.ui;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.UiAutomation;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Rect;
import android.os.Build;
import android.os.Bundle;
import android.os.HandlerThread;
import android.os.Looper;
import android.util.SparseArray;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;

import com.autoplay.engine.input.TouchEngine;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.FileOutputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.atomic.AtomicLong;
import java.util.regex.Pattern;

/**
 * 免开启 App 无障碍服务的 UI 节点引擎（基于 shell 权限 UiAutomation）。
 *
 * 特性：
 *  - 懒加载常驻 UiAutomation（带 FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES，不干扰系统已有无障碍服务）
 *  - Android 11+ 支持按 displayId 获取虚拟屏幕节点树（getWindowsOnAllDisplays）
 *  - 支持全部 40+ 选择器条件、节点操作与父子节点遍历
 *  - 自动维护 LRU 节点句柄池，避免 AccessibilityNodeInfo 内存泄漏
 */
public final class UiAccEngine {

    private static final int MAX_CACHED_NODES = 4096;
    private static final int ACTION_SHOW_ON_SCREEN_ID = 0x01020036;

    private final TouchEngine touchEngine;
    private final Object connLock = new Object();
    private HandlerThread uiThread;
    private UiAutomation uiAutomation;

    private final AtomicLong idGenerator = new AtomicLong(1L);
    private final Object cacheLock = new Object();
    private final LinkedHashMap<Long, NodeEntry> nodeCache = new LinkedHashMap<Long, NodeEntry>(256, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<Long, NodeEntry> eldest) {
            if (size() > MAX_CACHED_NODES) {
                recycleQuietly(eldest.getValue().node);
                return true;
            }
            return false;
        }
    };

    public UiAccEngine(TouchEngine touchEngine) {
        this.touchEngine = touchEngine;
    }

    /**
     * 按 JSON 选择器查找节点
     *
     * @param selectorJson 选择器 JSON（含 displayId, limit 及各筛选条件）
     * @return 匹配节点 JSONArray
     */
    public JSONArray findNodes(String selectorJson) throws Exception {
        JSONObject sel = (selectorJson == null || selectorJson.trim().isEmpty())
                ? new JSONObject()
                : new JSONObject(selectorJson);

        int displayId = sel.optInt("displayId", 0);
        int limit = sel.optInt("limit", 0); // 0 表示不限制，1 表示 FindOnce
        boolean snapshot = sel.optBoolean("snapshot", false); // 轻量只读快照：不入 nodeCache、强制清缓存、实时刷新输入框
        CompiledSelector compiled = new CompiledSelector(sel);

        UiAutomation automation = ensureConnected();
        // 强制清理跨进程 AccessibilityInteractionClient 缓存，彻底解决输入文字/删除键后节点文本不刷新的问题
        clearAccessibilityCache(automation);
        List<AccessibilityNodeInfo> roots = collectRootNodes(automation, displayId);

        JSONArray results = new JSONArray();
        Set<AccessibilityNodeInfo> keptNodes = new HashSet<>();

        try {
            for (AccessibilityNodeInfo root : roots) {
                if (root == null) {
                    continue;
                }
                dfsMatch(root, 0, displayId, compiled, limit, snapshot, results, keptNodes);
                if (limit > 0 && results.length() >= limit) {
                    break;
                }
            }
        } finally {
            for (AccessibilityNodeInfo root : roots) {
                if (root != null && !keptNodes.contains(root)) {
                    recycleQuietly(root);
                }
            }
        }
        return results;
    }

    /**
     * 查找屏幕上的文本控件并点击（优先 performAction(ACTION_CLICK)，不可点则点击控件中心坐标）
     */
    public boolean clickText(int displayId, String text) throws Exception {
        if (text == null) {
            return false;
        }
        JSONObject sel = new JSONObject();
        sel.put("displayId", displayId);
        sel.put("limit", 1);
        sel.put("text", text);
        JSONArray arr = findNodes(sel.toString());
        if (arr.length() == 0) {
            return false;
        }
        JSONObject first = arr.getJSONObject(0);
        long nodeId = first.getLong("nodeId");

        // 若控件本身可点击，先尝试无障碍点击；否则直接用 InputManager 点击其中心点
        if (first.optBoolean("clickable", false)) {
            if (performNodeAction(nodeId, "CLICK", null)) {
                return true;
            }
        }
        return performNodeAction(nodeId, "CLICK_CENTER", null);
    }

    /**
     * 对指定 nodeId 执行交互操作
     */
    public boolean performNodeAction(long nodeId, String action, String argsJson) throws Exception {
        NodeEntry entry = getNodeEntry(nodeId);
        if (entry == null || entry.node == null) {
            return false;
        }
        AccessibilityNodeInfo node = entry.node;
        // 尽量刷新一下节点状态（部分节点不可刷新也没关系）
        try {
            node.refresh();
        } catch (Throwable ignored) {
        }

        JSONObject args = (argsJson != null && !argsJson.trim().isEmpty())
                ? new JSONObject(argsJson)
                : new JSONObject();

        String act = action == null ? "" : action.trim().toUpperCase();
        switch (act) {
            case "CLICK":
                return node.performAction(AccessibilityNodeInfo.ACTION_CLICK);

            case "CLICK_CENTER": {
                Rect r = new Rect();
                node.getBoundsInScreen(r);
                return touchEngine.click(r.centerX(), r.centerY(), 0, entry.displayId);
            }

            case "LONG_CLICK":
                return node.performAction(AccessibilityNodeInfo.ACTION_LONG_CLICK);

            case "COPY":
                return node.performAction(AccessibilityNodeInfo.ACTION_COPY);

            case "CUT":
                return node.performAction(AccessibilityNodeInfo.ACTION_CUT);

            case "PASTE":
                return node.performAction(AccessibilityNodeInfo.ACTION_PASTE);

            case "SCROLL_FORWARD":
                return node.performAction(AccessibilityNodeInfo.ACTION_SCROLL_FORWARD);

            case "SCROLL_BACKWARD":
                return node.performAction(AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD);

            case "COLLAPSE":
                return node.performAction(AccessibilityNodeInfo.ACTION_COLLAPSE);

            case "EXPAND":
                return node.performAction(AccessibilityNodeInfo.ACTION_EXPAND);

            case "SHOW":
                return node.performAction(ACTION_SHOW_ON_SCREEN_ID);

            case "SELECT":
                return node.performAction(AccessibilityNodeInfo.ACTION_SELECT);

            case "CLEAR_SELECT":
                return node.performAction(AccessibilityNodeInfo.ACTION_CLEAR_SELECTION);

            case "SET_SELECTION": {
                Bundle b = new Bundle();
                b.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, args.optInt("start", 0));
                b.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, args.optInt("end", 0));
                return node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, b);
            }

            case "SET_VISIBLE": {
                boolean visible = args.optBoolean("visible", true);
                try {
                    node.setVisibleToUser(visible);
                    return true;
                } catch (IllegalStateException sealed) {
                    // 节点已被系统 sealed 时，克隆一份设置并替换缓存
                    AccessibilityNodeInfo copy = AccessibilityNodeInfo.obtain(node);
                    copy.setVisibleToUser(visible);
                    synchronized (cacheLock) {
                        entry.node = copy;
                    }
                    recycleQuietly(node);
                    return true;
                }
            }

            case "SET_TEXT": {
                Bundle b = new Bundle();
                b.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, args.optString("text", ""));
                return node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, b);
            }

            default:
                throw new IllegalArgumentException("不支持的节点操作: " + action);
        }
    }

    /**
     * 获取指定节点的父节点
     */
    public JSONObject getParent(long nodeId) throws Exception {
        NodeEntry entry = getNodeEntry(nodeId);
        if (entry == null || entry.node == null) {
            return null;
        }
        AccessibilityNodeInfo parent = entry.node.getParent();
        if (parent == null) {
            return null;
        }
        int parentIndex = resolveIndexInParent(parent);
        return registerAndSerialize(parent, parentIndex, entry.displayId);
    }

    /**
     * 获取指定节点的第 index 个子节点（0-based）
     */
    public JSONObject getChild(long nodeId, int index) throws Exception {
        NodeEntry entry = getNodeEntry(nodeId);
        if (entry == null || entry.node == null) {
            return null;
        }
        if (index < 0 || index >= entry.node.getChildCount()) {
            return null;
        }
        AccessibilityNodeInfo child = entry.node.getChild(index);
        if (child == null) {
            return null;
        }
        return registerAndSerialize(child, index, entry.displayId);
    }

    /**
     * 获取指定节点的所有子节点
     */
    public JSONArray getChildren(long nodeId) throws Exception {
        JSONArray arr = new JSONArray();
        NodeEntry entry = getNodeEntry(nodeId);
        if (entry == null || entry.node == null) {
            return arr;
        }
        int count = entry.node.getChildCount();
        for (int i = 0; i < count; i++) {
            AccessibilityNodeInfo child = entry.node.getChild(i);
            if (child != null) {
                arr.put(registerAndSerialize(child, i, entry.displayId));
            }
        }
        return arr;
    }

    /**
     * 释放无障碍服务资源与所有缓存节点
     */
    public void release() {
        synchronized (cacheLock) {
            for (NodeEntry entry : nodeCache.values()) {
                recycleQuietly(entry.node);
            }
            nodeCache.clear();
        }

        synchronized (connLock) {
            if (uiAutomation != null) {
                try {
                    Method disconnect = UiAutomation.class.getDeclaredMethod("disconnect");
                    disconnect.setAccessible(true);
                    disconnect.invoke(uiAutomation);
                } catch (Throwable ignored) {
                }
                uiAutomation = null;
            }
            if (uiThread != null) {
                try {
                    uiThread.quitSafely();
                } catch (Throwable ignored) {
                }
                uiThread = null;
            }
        }
    }

    // ==================== UiAutomation 连接与窗口树收集 ====================

    private UiAutomation ensureConnected() throws Exception {
        synchronized (connLock) {
            if (uiAutomation != null) {
                return uiAutomation;
            }

            HandlerThread thread = new HandlerThread("autoplay-uiacc");
            thread.start();
            try {
                Looper looper = thread.getLooper();

                Class<?> connClass = Class.forName("android.app.UiAutomationConnection");
                Object connection = connClass.getDeclaredConstructor().newInstance();

                Class<?> iConnInterface = Class.forName("android.app.IUiAutomationConnection");
                Constructor<UiAutomation> ctor = UiAutomation.class.getDeclaredConstructor(Looper.class, iConnInterface);
                ctor.setAccessible(true);
                UiAutomation automation = ctor.newInstance(looper, connection);

                try {
                    // FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES = 1，不中断手机上已有的无障碍服务
                    Method connectWithFlags = UiAutomation.class.getDeclaredMethod("connect", int.class);
                    connectWithFlags.setAccessible(true);
                    connectWithFlags.invoke(automation, 1);
                } catch (Throwable firstConnectErr) {
                    // 部分 API 33 定制 ROM 或旧版本可能拒绝 connect(int)，回退无参 connect()
                    Method connect = UiAutomation.class.getDeclaredMethod("connect");
                    connect.setAccessible(true);
                    connect.invoke(automation);
                }

                // 开启全事件监听（含文本变更/内容变更）与交互窗口检索，防止输入框输入/删除后缓存过期
                try {
                    AccessibilityServiceInfo info = automation.getServiceInfo();
                    if (info == null) {
                        info = new AccessibilityServiceInfo();
                    }
                    info.eventTypes = AccessibilityEvent.TYPES_ALL_MASK;
                    info.feedbackType = AccessibilityServiceInfo.FEEDBACK_GENERIC;
                    info.notificationTimeout = 0;
                    info.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS
                            | AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS
                            | AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS;
                    automation.setServiceInfo(info);
                } catch (Throwable ignored) {
                }
                try {
                    automation.setOnAccessibilityEventListener(new UiAutomation.OnAccessibilityEventListener() {
                        @Override
                        public void onAccessibilityEvent(AccessibilityEvent event) {
                            // 保持事件泵活跃，使系统及时向本进程同步 TEXT_CHANGED / CONTENT_CHANGED 失效通知
                        }
                    });
                } catch (Throwable ignored) {
                }

                this.uiThread = thread;
                this.uiAutomation = automation;

                // 首次连接后等待 AccessibilityManagerService 同步首帧窗口树（避免首次 Find 返回空）
                for (int i = 0; i < 20; i++) {
                    try {
                        if (automation.getRootInActiveWindow() != null) {
                            break;
                        }
                        List<AccessibilityWindowInfo> ws = automation.getWindows();
                        if (ws != null && !ws.isEmpty()) {
                            break;
                        }
                    } catch (Throwable ignored) {
                    }
                    try {
                        Thread.sleep(30);
                    } catch (InterruptedException e) {
                        Thread.currentThread().interrupt();
                        break;
                    }
                }
                return automation;
            } catch (Throwable t) {
                try {
                    thread.quitSafely();
                } catch (Throwable ignored) {
                }
                Throwable root = (t instanceof java.lang.reflect.InvocationTargetException && t.getCause() != null)
                        ? t.getCause() : t;
                System.err.println("[AutoPlay-UiAcc] UiAutomation 连接失败: "
                        + root.getClass().getSimpleName() + ": " + root.getMessage());
                if (root instanceof Exception) {
                    throw (Exception) root;
                }
                throw new RuntimeException(root);
            }
        }
    }

    private static int windowPriority(AccessibilityWindowInfo w) {
        int type = w.getType();
        if (type == AccessibilityWindowInfo.TYPE_APPLICATION) {
            return w.isActive() ? 4 : 3;
        }
        if (type == AccessibilityWindowInfo.TYPE_INPUT_METHOD) {
            return 2;
        }
        if (type == AccessibilityWindowInfo.TYPE_SYSTEM) {
            return 0;
        }
        return 1;
    }

    /**
     * 抓取指定屏幕（含虚拟屏 displayId > 0）的 PNG 截图。
     * Android 14+ (API 34+) 通过 UiAutomation.takeScreenshot(AccessibilityWindowInfo) 跨进程合成虚拟屏全部窗口；
     * 主屏回退 UiAutomation.takeScreenshot()。
     */
    public boolean captureDisplayPng(int displayId, String outPath) {
        if (outPath == null || outPath.trim().isEmpty()) {
            return false;
        }
        Bitmap result = null;
        try {
            UiAutomation automation = ensureConnected();
            if (displayId == 0) {
                result = automation.takeScreenshot();
            } else if (Build.VERSION.SDK_INT >= 34) {
                List<AccessibilityWindowInfo> wins = collectWindowsForDisplay(automation, displayId);
                if (wins != null && !wins.isEmpty()) {
                    // 按层级从低到高排序合成，保证浮窗/弹窗盖在底层应用上
                    List<AccessibilityWindowInfo> sorted = new ArrayList<>(wins);
                    Collections.sort(sorted, new Comparator<AccessibilityWindowInfo>() {
                        @Override
                        public int compare(AccessibilityWindowInfo a, AccessibilityWindowInfo b) {
                            return Integer.compare(a.getLayer(), b.getLayer());
                        }
                    });
                    Method takeWinShot = UiAutomation.class.getMethod("takeScreenshot", AccessibilityWindowInfo.class);
                    int maxW = 0;
                    int maxH = 0;
                    List<Bitmap> shots = new ArrayList<>();
                    List<Rect> rects = new ArrayList<>();
                    for (AccessibilityWindowInfo w : sorted) {
                        if (w == null) continue;
                        Rect r = new Rect();
                        w.getBoundsInScreen(r);
                        if (r.width() <= 0 || r.height() <= 0) continue;
                        Bitmap wb = null;
                        try {
                            wb = (Bitmap) takeWinShot.invoke(automation, w);
                        } catch (Throwable ignored) {
                        }
                        if (wb != null) {
                            shots.add(wb);
                            rects.add(r);
                            if (r.right > maxW) maxW = r.right;
                            if (r.bottom > maxH) maxH = r.bottom;
                        }
                    }
                    if (!shots.isEmpty() && maxW > 0 && maxH > 0) {
                        if (shots.size() == 1 && rects.get(0).left == 0 && rects.get(0).top == 0
                                && shots.get(0).getWidth() == maxW && shots.get(0).getHeight() == maxH) {
                            result = shots.get(0);
                        } else {
                            Bitmap canvasBmp = Bitmap.createBitmap(maxW, maxH, Bitmap.Config.ARGB_8888);
                            Canvas cv = new Canvas(canvasBmp);
                            cv.drawColor(Color.BLACK);
                            for (int i = 0; i < shots.size(); i++) {
                                Bitmap sb = shots.get(i);
                                Rect dr = rects.get(i);
                                cv.drawBitmap(sb, null, dr, null);
                                sb.recycle();
                            }
                            result = canvasBmp;
                        }
                    }
                }
            }
            if (result == null) {
                return false;
            }
            try (FileOutputStream fos = new FileOutputStream(outPath)) {
                return result.compress(Bitmap.CompressFormat.PNG, 100, fos);
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay-UiAcc] captureDisplayPng(" + displayId + ") 失败: " + t.getMessage());
            return false;
        } finally {
            if (result != null && !result.isRecycled()) {
                result.recycle();
            }
        }
    }

    private List<AccessibilityWindowInfo> collectWindowsForDisplay(UiAutomation automation, int displayId) {
        List<AccessibilityWindowInfo> windows = null;
        int attempts = (displayId > 0) ? 6 : 2;
        for (int attempt = 0; attempt < attempts; attempt++) {
            if (Build.VERSION.SDK_INT >= 30) {
                try {
                    SparseArray<List<AccessibilityWindowInfo>> all = automation.getWindowsOnAllDisplays();
                    if (all != null) {
                        List<AccessibilityWindowInfo> list = all.get(displayId);
                        if (list != null && !list.isEmpty()) {
                            windows = list;
                            break;
                        }
                    }
                } catch (Throwable ignored) {
                }
            }
            // 回退 getWindows() 并按 getDisplayId() 过滤（兼容部分 ROM）
            try {
                List<AccessibilityWindowInfo> allFlat = automation.getWindows();
                if (allFlat != null && !allFlat.isEmpty()) {
                    if (displayId == 0) {
                        windows = allFlat;
                        break;
                    } else if (Build.VERSION.SDK_INT >= 30) {
                        List<AccessibilityWindowInfo> filtered = new ArrayList<>();
                        for (AccessibilityWindowInfo w : allFlat) {
                            if (w != null && w.getDisplayId() == displayId) {
                                filtered.add(w);
                            }
                        }
                        if (!filtered.isEmpty()) {
                            windows = filtered;
                            break;
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
            if (attempt + 1 < attempts) {
                try {
                    Thread.sleep(45);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    break;
                }
            }
        }
        return windows;
    }

    private List<AccessibilityNodeInfo> collectRootNodes(UiAutomation automation, int displayId) {
        List<AccessibilityNodeInfo> roots = new ArrayList<>();
        List<AccessibilityWindowInfo> windows = collectWindowsForDisplay(automation, displayId);

        if (windows != null && !windows.isEmpty()) {
            List<AccessibilityWindowInfo> sorted = new ArrayList<>(windows);
            // 优先应用活动窗口与弹窗，状态栏/导航栏(TYPE_SYSTEM)排在后面但仍可检索
            Collections.sort(sorted, new Comparator<AccessibilityWindowInfo>() {
                @Override
                public int compare(AccessibilityWindowInfo a, AccessibilityWindowInfo b) {
                    int pa = windowPriority(a);
                    int pb = windowPriority(b);
                    if (pa != pb) {
                        return Integer.compare(pb, pa);
                    }
                    return Integer.compare(b.getLayer(), a.getLayer());
                }
            });
            for (AccessibilityWindowInfo win : sorted) {
                if (win == null) {
                    continue;
                }
                AccessibilityNodeInfo root = win.getRoot();
                if (root != null) {
                    roots.add(root);
                }
            }
        }

        // 主屏兜底（部分 API 33 机型在 clearCache 后首帧可能瞬间为空，短等 40ms 重试一次）
        if (roots.isEmpty() && displayId == 0) {
            AccessibilityNodeInfo active = automation.getRootInActiveWindow();
            if (active != null) {
                roots.add(active);
            } else {
                try {
                    Thread.sleep(40);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                try {
                    List<AccessibilityWindowInfo> retryWins = automation.getWindows();
                    if (retryWins != null) {
                        for (AccessibilityWindowInfo win : retryWins) {
                            if (win == null) continue;
                            AccessibilityNodeInfo r = win.getRoot();
                            if (r != null) roots.add(r);
                        }
                    }
                } catch (Throwable ignored) {
                }
                if (roots.isEmpty()) {
                    AccessibilityNodeInfo retryActive = automation.getRootInActiveWindow();
                    if (retryActive != null) {
                        roots.add(retryActive);
                    }
                }
            }
        }
        return roots;
    }

    /**
     * 清理 UiAutomation / AccessibilityInteractionClient 本地节点缓存，
     * 避免输入框打字或按删除键时读到旧文本（直到点击或返回才刷新的经典 Android 缓存问题）。
     */
    private static void clearAccessibilityCache(UiAutomation automation) {
        if (automation != null && Build.VERSION.SDK_INT >= 33) {
            try {
                Method m = UiAutomation.class.getMethod("clearCache");
                m.invoke(automation);
                return;
            } catch (Throwable ignored) {
            }
        }
        try {
            Class<?> clientCls = Class.forName("android.view.accessibility.AccessibilityInteractionClient");
            Method getInst = clientCls.getMethod("getInstance");
            Object client = getInst.invoke(null);
            if (client != null) {
                Method clear = clientCls.getMethod("clearCache");
                clear.invoke(client);
            }
        } catch (Throwable ignored) {
        }
    }

    private void dfsMatch(
            AccessibilityNodeInfo node,
            int indexInParent,
            int displayId,
            CompiledSelector sel,
            int limit,
            boolean snapshot,
            JSONArray out,
            Set<AccessibilityNodeInfo> keptNodes
    ) throws Exception {
        if (node == null) {
            return;
        }
        if (limit > 0 && out.length() >= limit) {
            return;
        }

        // 对正在输入/聚焦的输入框主动 refresh，确保逐字输入和删除实时生效
        if (node.isEditable() || node.isFocused()) {
            try {
                node.refresh();
            } catch (Throwable ignored) {
            }
        }

        if (sel.matches(node, indexInParent)) {
            if (snapshot) {
                out.put(serializeNode(0L, node, indexInParent, displayId, true));
            } else {
                keptNodes.add(node);
                out.put(registerAndSerialize(node, indexInParent, displayId));
            }
            if (limit > 0 && out.length() >= limit) {
                return;
            }
        }

        int childCount = node.getChildCount();
        for (int i = 0; i < childCount; i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child == null) {
                continue;
            }
            dfsMatch(child, i, displayId, sel, limit, snapshot, out, keptNodes);
            if (!keptNodes.contains(child)) {
                recycleQuietly(child);
            }
            if (limit > 0 && out.length() >= limit) {
                return;
            }
        }
    }

    private JSONObject registerAndSerialize(AccessibilityNodeInfo node, int indexInParent, int displayId) throws Exception {
        long id = idGenerator.getAndIncrement();
        NodeEntry entry = new NodeEntry(node, displayId, indexInParent);
        synchronized (cacheLock) {
            nodeCache.put(id, entry);
        }
        return serializeNode(id, node, indexInParent, displayId, false);
    }

    private NodeEntry getNodeEntry(long nodeId) {
        synchronized (cacheLock) {
            return nodeCache.get(nodeId);
        }
    }

    private static int resolveIndexInParent(AccessibilityNodeInfo node) {
        AccessibilityNodeInfo parent = null;
        try {
            parent = node.getParent();
            if (parent == null) {
                return 0;
            }
            int count = parent.getChildCount();
            for (int i = 0; i < count; i++) {
                AccessibilityNodeInfo child = parent.getChild(i);
                if (child != null) {
                    boolean eq = child.equals(node);
                    recycleQuietly(child);
                    if (eq) {
                        return i;
                    }
                }
            }
        } catch (Throwable ignored) {
        } finally {
            recycleQuietly(parent);
        }
        return 0;
    }

    @SuppressWarnings("deprecation")
    private static JSONObject serializeNode(long nodeId, AccessibilityNodeInfo node, int indexInParent, int displayId, boolean lightSnapshot) throws Exception {
        JSONObject obj = new JSONObject();
        obj.put("nodeId", nodeId);
        obj.put("displayId", displayId);

        obj.put("id", safeStr(node.getViewIdResourceName()));
        obj.put("text", safeStr(node.getText()));
        obj.put("desc", safeStr(node.getContentDescription()));
        obj.put("hint", Build.VERSION.SDK_INT >= 26 ? safeStr(node.getHintText()) : "");
        obj.put("packageName", safeStr(node.getPackageName()));
        obj.put("className", safeStr(node.getClassName()));

        obj.put("clickable", node.isClickable());
        obj.put("longClickable", node.isLongClickable());
        obj.put("checkable", node.isCheckable());
        obj.put("selected", node.isSelected());
        obj.put("enabled", node.isEnabled());
        obj.put("scrollable", node.isScrollable());
        obj.put("editable", node.isEditable());
        obj.put("multiLine", node.isMultiLine());
        obj.put("checked", node.isChecked());
        obj.put("focused", node.isFocused());
        obj.put("focusable", node.isFocusable());
        obj.put("dismissable", node.isDismissable());
        obj.put("contextClickable", node.isContextClickable());
        obj.put("visible", node.isVisibleToUser());
        obj.put("password", node.isPassword());
        obj.put("accessibilityFocused", node.isAccessibilityFocused());

        obj.put("childCount", node.getChildCount());
        obj.put("drawingOrder", Build.VERSION.SDK_INT >= 24 ? node.getDrawingOrder() : 0);
        obj.put("index", indexInParent);

        Rect screenRect = new Rect();
        node.getBoundsInScreen(screenRect);
        obj.put("bounds", serializeRect(screenRect));

        if (!lightSnapshot) {
            Rect parentRect = new Rect();
            node.getBoundsInParent(parentRect);
            obj.put("boundsInParent", serializeRect(parentRect));
        }

        return obj;
    }

    private static JSONObject serializeRect(Rect r) throws Exception {
        JSONObject j = new JSONObject();
        j.put("Left", r.left);
        j.put("Top", r.top);
        j.put("Right", r.right);
        j.put("Bottom", r.bottom);
        j.put("CenterX", r.centerX());
        j.put("CenterY", r.centerY());
        j.put("Width", r.width());
        j.put("Height", r.height());
        return j;
    }

    private static String safeStr(CharSequence cs) {
        return cs == null ? "" : cs.toString();
    }

    private static void recycleQuietly(AccessibilityNodeInfo node) {
        if (node != null) {
            try {
                node.recycle();
            } catch (Throwable ignored) {
            }
        }
    }

    private static final class NodeEntry {
        AccessibilityNodeInfo node;
        final int displayId;
        final int indexInParent;

        NodeEntry(AccessibilityNodeInfo node, int displayId, int indexInParent) {
            this.node = node;
            this.displayId = displayId;
            this.indexInParent = indexInParent;
        }
    }

    /**
     * 预编译选择器（将正则表达式只编译一次，提升整棵树遍历匹配速度）
     */
    private static final class CompiledSelector {
        final String text, textContains, textStartsWith, textEndsWith;
        final Pattern textMatches;

        final String desc, descContains, descStartsWith, descEndsWith;
        final Pattern descMatches;

        final String id, idContains, idStartsWith, idEndsWith;
        final Pattern idMatches;

        final String className, classNameContains, classNameStartsWith, classNameEndsWith;
        final Pattern classNameMatches;

        final String packageName, packageNameContains, packageNameStartsWith, packageNameEndsWith;
        final Pattern packageNameMatches;

        final int[] bounds, boundsInside, boundsContains;
        final Integer drawingOrder, index;

        final Boolean clickable, longClickable, checkable, selected, enabled;
        final Boolean scrollable, editable, multiLine, checked, focusable;
        final Boolean dismissable, focused, contextClickable, visible, password;

        CompiledSelector(JSONObject j) {
            text = optNullableStr(j, "text");
            textContains = optNullableStr(j, "textContains");
            textStartsWith = optNullableStr(j, "textStartsWith");
            textEndsWith = optNullableStr(j, "textEndsWith");
            textMatches = optPattern(j, "textMatches");

            desc = optNullableStr(j, "desc");
            descContains = optNullableStr(j, "descContains");
            descStartsWith = optNullableStr(j, "descStartsWith");
            descEndsWith = optNullableStr(j, "descEndsWith");
            descMatches = optPattern(j, "descMatches");

            id = optNullableStr(j, "id");
            idContains = optNullableStr(j, "idContains");
            idStartsWith = optNullableStr(j, "idStartsWith");
            idEndsWith = optNullableStr(j, "idEndsWith");
            idMatches = optPattern(j, "idMatches");

            className = optNullableStr(j, "className");
            classNameContains = optNullableStr(j, "classNameContains");
            classNameStartsWith = optNullableStr(j, "classNameStartsWith");
            classNameEndsWith = optNullableStr(j, "classNameEndsWith");
            classNameMatches = optPattern(j, "classNameMatches");

            packageName = optNullableStr(j, "packageName");
            packageNameContains = optNullableStr(j, "packageNameContains");
            packageNameStartsWith = optNullableStr(j, "packageNameStartsWith");
            packageNameEndsWith = optNullableStr(j, "packageNameEndsWith");
            packageNameMatches = optPattern(j, "packageNameMatches");

            bounds = optRect(j, "bounds");
            boundsInside = optRect(j, "boundsInside");
            boundsContains = optRect(j, "boundsContains");

            drawingOrder = optNullableInt(j, "drawingOrder");
            index = optNullableInt(j, "index");

            clickable = optNullableBool(j, "clickable");
            longClickable = optNullableBool(j, "longClickable");
            checkable = optNullableBool(j, "checkable");
            selected = optNullableBool(j, "selected");
            enabled = optNullableBool(j, "enabled");
            scrollable = optNullableBool(j, "scrollable");
            editable = optNullableBool(j, "editable");
            multiLine = optNullableBool(j, "multiLine");
            checked = optNullableBool(j, "checked");
            focusable = optNullableBool(j, "focusable");
            dismissable = optNullableBool(j, "dismissable");
            focused = optNullableBool(j, "focused");
            contextClickable = optNullableBool(j, "contextClickable");
            visible = optNullableBool(j, "visible");
            password = optNullableBool(j, "password");
        }

        boolean matches(AccessibilityNodeInfo n, int indexInParent) {
            if (!matchString(safeStr(n.getText()), text, textContains, textStartsWith, textEndsWith, textMatches)) {
                return false;
            }
            if (!matchString(safeStr(n.getContentDescription()), desc, descContains, descStartsWith, descEndsWith, descMatches)) {
                return false;
            }
            if (!matchString(safeStr(n.getViewIdResourceName()), id, idContains, idStartsWith, idEndsWith, idMatches)) {
                return false;
            }
            if (!matchString(safeStr(n.getClassName()), className, classNameContains, classNameStartsWith, classNameEndsWith, classNameMatches)) {
                return false;
            }
            if (!matchString(safeStr(n.getPackageName()), packageName, packageNameContains, packageNameStartsWith, packageNameEndsWith, packageNameMatches)) {
                return false;
            }

            if (bounds != null || boundsInside != null || boundsContains != null) {
                Rect r = new Rect();
                n.getBoundsInScreen(r);
                if (bounds != null && (r.left != bounds[0] || r.top != bounds[1] || r.right != bounds[2] || r.bottom != bounds[3])) {
                    return false;
                }
                if (boundsInside != null && (r.left < boundsInside[0] || r.top < boundsInside[1] || r.right > boundsInside[2] || r.bottom > boundsInside[3])) {
                    return false;
                }
                if (boundsContains != null && (r.left > boundsContains[0] || r.top > boundsContains[1] || r.right < boundsContains[2] || r.bottom < boundsContains[3])) {
                    return false;
                }
            }

            if (drawingOrder != null && (Build.VERSION.SDK_INT >= 24 ? n.getDrawingOrder() : 0) != drawingOrder) {
                return false;
            }
            if (index != null && indexInParent != index) {
                return false;
            }

            if (clickable != null && n.isClickable() != clickable) return false;
            if (longClickable != null && n.isLongClickable() != longClickable) return false;
            if (checkable != null && n.isCheckable() != checkable) return false;
            if (selected != null && n.isSelected() != selected) return false;
            if (enabled != null && n.isEnabled() != enabled) return false;
            if (scrollable != null && n.isScrollable() != scrollable) return false;
            if (editable != null && n.isEditable() != editable) return false;
            if (multiLine != null && n.isMultiLine() != multiLine) return false;
            if (checked != null && n.isChecked() != checked) return false;
            if (focusable != null && n.isFocusable() != focusable) return false;
            if (dismissable != null && n.isDismissable() != dismissable) return false;
            if (focused != null) {
                boolean isFoc = n.isFocused() || n.isAccessibilityFocused();
                if (isFoc != focused) return false;
            }
            if (contextClickable != null && n.isContextClickable() != contextClickable) return false;
            if (visible != null && n.isVisibleToUser() != visible) return false;
            if (password != null && n.isPassword() != password) return false;

            return true;
        }

        private static boolean matchString(String actual, String eq, String contains, String starts, String ends, Pattern regex) {
            if (eq != null && !actual.equals(eq)) return false;
            if (contains != null && !actual.contains(contains)) return false;
            if (starts != null && !actual.startsWith(starts)) return false;
            if (ends != null && !actual.endsWith(ends)) return false;
            if (regex != null && !regex.matcher(actual).find()) return false;
            return true;
        }

        private static String optNullableStr(JSONObject j, String k) {
            return (j.has(k) && !j.isNull(k)) ? j.optString(k) : null;
        }

        private static Pattern optPattern(JSONObject j, String k) {
            String s = optNullableStr(j, k);
            return s != null ? Pattern.compile(s) : null;
        }

        private static Integer optNullableInt(JSONObject j, String k) {
            return (j.has(k) && !j.isNull(k)) ? j.optInt(k) : null;
        }

        private static Boolean optNullableBool(JSONObject j, String k) {
            return (j.has(k) && !j.isNull(k)) ? j.optBoolean(k) : null;
        }

        private static int[] optRect(JSONObject j, String k) {
            if (!j.has(k) || j.isNull(k)) return null;
            JSONArray a = j.optJSONArray(k);
            if (a == null || a.length() < 4) return null;
            return new int[]{a.optInt(0), a.optInt(1), a.optInt(2), a.optInt(3)};
        }
    }
}
