package com.autoplay.engine.input;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.MotionEvent;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ThreadLocalRandom;

/**
 * 触控动作引擎：基于 InputInjector 实现完整的多点触控 (fingerID 0-9) 与多屏 (displayId) 隔离状态机。
 *
 * 对齐 AutoGo motion 核心能力：
 *  - touchDown(x, y, fingerID, displayId)
 *  - touchMove(x, y, fingerID, displayId)
 *  - touchUp(x, y, fingerID, displayId)
 *  - click(x, y, fingerID, displayId)
 *  - longClick(x, y, duration, fingerID, displayId)
 *  - swipe(x1, y1, x2, y2, duration, fingerID, displayId)
 *  - swipe2(x1, y1, x2, y2, duration, fingerID, displayId)  // 三阶贝塞尔曲线自然滑动
 */
public final class TouchEngine {

    public static final int MIN_FINGER_ID = 0;
    public static final int MAX_FINGER_ID = 9;
    private static final int MAX_FINGERS = MAX_FINGER_ID + 1;

    private static final float DEFAULT_PRESSURE = 1.0f;
    private static final float DEFAULT_SIZE = 0.1f;
    private static final long DEFAULT_CLICK_DURATION_MS = 50L;

    private final InputInjector injector;

    /**
     * 按 displayId 隔离触摸状态，每块屏幕各自维护独立的 downTime 和 0..9 手指槽位。
     * 仅在单次原子事件注入时加锁，sleep 在锁外执行，从而支持同屏多指真正并发操作。
     */
    private final Map<Integer, DisplayTouchState> displayStates = new HashMap<>();

    public TouchEngine(InputInjector injector) {
        this.injector = injector;
    }

    public String getBackendName() {
        return injector.getBackendName();
    }

    /**
     * 模拟触摸屏按下操作。
     *
     * @param x         触摸点的 X 坐标
     * @param y         触摸点的 Y 坐标
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean touchDown(int x, int y, int fingerID, int displayId) {
        return touchDownFloat(x, y, fingerID, displayId);
    }

    /**
     * 模拟触摸屏移动操作。
     *
     * @param x         移动到的 X 坐标
     * @param y         移动到的 Y 坐标
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean touchMove(int x, int y, int fingerID, int displayId) {
        return touchMoveFloat(x, y, fingerID, displayId);
    }

    /**
     * 模拟触摸屏抬起操作。
     *
     * @param x         抬起点的 X 坐标
     * @param y         抬起点的 Y 坐标
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean touchUp(int x, int y, int fingerID, int displayId) {
        return touchUpFloat(x, y, fingerID, displayId);
    }

    /**
     * 模拟单击操作。
     *
     * @param x         单击点的 X 坐标
     * @param y         单击点的 Y 坐标
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean click(int x, int y, int fingerID, int displayId) {
        return longClick(x, y, (int) DEFAULT_CLICK_DURATION_MS, fingerID, displayId);
    }

    /**
     * 模拟长按操作（同时作为带自定义按压时长的点击实现）。
     *
     * @param x         长按点的 X 坐标
     * @param y         长按点的 Y 坐标
     * @param duration  长按持续时间（毫秒）
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean longClick(int x, int y, int duration, int fingerID, int displayId) {
        validateFingerId(fingerID);
        long safeDuration = Math.max(0L, duration);

        if (!touchDownFloat(x, y, fingerID, displayId)) {
            return false;
        }
        try {
            if (safeDuration > 0) {
                sleepSafely(safeDuration);
            }
        } finally {
            touchUpFloat(x, y, fingerID, displayId);
        }
        return true;
    }

    /**
     * 模拟标准滑动操作（直线平滑插值）。
     *
     * @param x1        起始点 X 坐标
     * @param y1        起始点 Y 坐标
     * @param x2        结束点 X 坐标
     * @param y2        结束点 Y 坐标
     * @param duration  滑动持续时间（毫秒）
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean swipe(int x1, int y1, int x2, int y2, int duration, int fingerID, int displayId) {
        validateFingerId(fingerID);
        long safeDuration = Math.max(10L, duration);
        int steps = (int) Math.max(2, Math.min(200, safeDuration / 10));

        if (!touchDownFloat(x1, y1, fingerID, displayId)) {
            return false;
        }

        long startTime = SystemClock.uptimeMillis();
        float curX = x1;
        float curY = y1;
        try {
            for (int i = 1; i <= steps; i++) {
                float progress = (float) i / (float) steps;
                curX = x1 + (x2 - x1) * progress;
                curY = y1 + (y2 - y1) * progress;

                long targetTime = startTime + (long) (safeDuration * progress);
                long waitMs = targetTime - SystemClock.uptimeMillis();
                if (waitMs > 0) {
                    sleepSafely(waitMs);
                }

                touchMoveFloat(curX, curY, fingerID, displayId);
            }
        } finally {
            touchUpFloat(x2, y2, fingerID, displayId);
        }
        return true;
    }

    /**
     * 使用三阶贝塞尔曲线方式进行滑动（轨迹弧度与速度加减速更加自然）。
     *
     * @param x1        起始点 X 坐标
     * @param y1        起始点 Y 坐标
     * @param x2        结束点 X 坐标
     * @param y2        结束点 Y 坐标
     * @param duration  滑动持续时间（毫秒）
     * @param fingerID  触摸点的指针 ID（0-9）
     * @param displayId 屏幕 ID（0 表示主屏幕，其他值表示虚拟屏幕）
     */
    public boolean swipe2(int x1, int y1, int x2, int y2, int duration, int fingerID, int displayId) {
        validateFingerId(fingerID);
        long safeDuration = Math.max(20L, duration);
        // 约 10ms 一帧（贴合 90Hz/120Hz 屏幕采样），同时避免步数过少或过多
        int steps = (int) Math.max(6, Math.min(240, safeDuration / 10));

        ThreadLocalRandom rng = ThreadLocalRandom.current();

        double dx = x2 - x1;
        double dy = y2 - y1;
        double distance = Math.hypot(dx, dy);

        // 垂直于起止连线的单位法向量
        double nx = distance > 1e-3 ? (-dy / distance) : 0.0;
        double ny = distance > 1e-3 ? (dx / distance) : 0.0;

        // 随机决定弧线偏向左/右侧，偏移量随距离自适应并设上限，避免大距离弧度过分夸张
        double side = rng.nextBoolean() ? 1.0 : -1.0;
        double maxOffset = Math.min(90.0, Math.max(12.0, distance * 0.16));
        double offset1 = side * maxOffset * rng.nextDouble(0.45, 1.0);
        double offset2 = side * maxOffset * rng.nextDouble(0.25, 0.85);

        // 三阶贝塞尔的两个控制点 P1, P2
        double t1 = rng.nextDouble(0.24, 0.38);
        double t2 = rng.nextDouble(0.62, 0.78);
        double cx1 = x1 + dx * t1 + nx * offset1;
        double cy1 = y1 + dy * t1 + ny * offset1;
        double cx2 = x1 + dx * t2 + nx * offset2;
        double cy2 = y1 + dy * t2 + ny * offset2;

        if (!touchDownFloat(x1, y1, fingerID, displayId)) {
            return false;
        }

        long startTime = SystemClock.uptimeMillis();
        try {
            for (int i = 1; i <= steps; i++) {
                double linearProgress = (double) i / (double) steps;
                // Smoothstep + 轻微混合线性进度，既有人手起步加速与收尾减速，又保留自然滑动惯性
                double smooth = linearProgress * linearProgress * (3.0 - 2.0 * linearProgress);
                double t = 0.75 * smooth + 0.25 * linearProgress;

                double oneMinusT = 1.0 - t;
                double b0 = oneMinusT * oneMinusT * oneMinusT;
                double b1 = 3.0 * oneMinusT * oneMinusT * t;
                double b2 = 3.0 * oneMinusT * t * t;
                double b3 = t * t * t;

                double px = b0 * x1 + b1 * cx1 + b2 * cx2 + b3 * x2;
                double py = b0 * y1 + b1 * cy1 + b2 * cy2 + b3 * y2;

                // 中间过程加入极微小的人手微抖动（首尾收敛为 0）
                if (i < steps) {
                    double jitterEnvelope = Math.sin(Math.PI * linearProgress);
                    px += rng.nextDouble(-1.2, 1.2) * jitterEnvelope;
                    py += rng.nextDouble(-1.2, 1.2) * jitterEnvelope;
                }

                // 时间戳同样带极轻微随机波动（不超出总时长）
                long jitterTime = (i < steps) ? rng.nextLong(-1L, 2L) : 0L;
                long targetTime = startTime + (long) (safeDuration * linearProgress) + jitterTime;
                long waitMs = targetTime - SystemClock.uptimeMillis();
                if (waitMs > 0) {
                    sleepSafely(waitMs);
                }

                touchMoveFloat((float) px, (float) py, fingerID, displayId);
            }
        } finally {
            touchUpFloat(x2, y2, fingerID, displayId);
        }
        return true;
    }

    /**
     * 释放指定屏幕上所有处于按下状态的手指（异常恢复或调试清空）
     */
    public int releaseAll(int displayId) {
        DisplayTouchState state = getDisplayState(displayId);
        int released = 0;
        synchronized (state) {
            List<Integer> ids = new ArrayList<>();
            for (int i = 0; i < MAX_FINGERS; i++) {
                if (state.fingers[i].active) {
                    ids.add(i);
                }
            }
            for (int fid : ids) {
                FingerSlot slot = state.fingers[fid];
                if (touchUpLocked(state, slot.x, slot.y, fid, displayId)) {
                    released++;
                }
            }
        }
        return released;
    }

    /**
     * 释放所有屏幕上残留的按下手指（进程退出时调用）
     */
    public int releaseAllDisplays() {
        List<Integer> displayIds;
        synchronized (displayStates) {
            displayIds = new ArrayList<>(displayStates.keySet());
        }
        int total = 0;
        for (int displayId : displayIds) {
            total += releaseAll(displayId);
        }
        return total;
    }

    /**
     * 获取当前所有屏幕活跃按下的手指快照（供 /health 状态排查）
     */
    public Map<Integer, List<Integer>> getActiveFingersSnapshot() {
        List<Integer> displayIds;
        synchronized (displayStates) {
            displayIds = new ArrayList<>(displayStates.keySet());
        }
        Map<Integer, List<Integer>> snapshot = new HashMap<>();
        for (int displayId : displayIds) {
            DisplayTouchState state = getDisplayState(displayId);
            synchronized (state) {
                List<Integer> active = new ArrayList<>();
                for (int i = 0; i < MAX_FINGERS; i++) {
                    if (state.fingers[i].active) {
                        active.add(i);
                    }
                }
                if (!active.isEmpty()) {
                    snapshot.put(displayId, active);
                }
            }
        }
        return snapshot;
    }

    // ==================== 底层多指事件状态机 ====================

    private boolean touchDownFloat(float x, float y, int fingerID, int displayId) {
        validateFingerId(fingerID);
        DisplayTouchState state = getDisplayState(displayId);
        synchronized (state) {
            FingerSlot slot = state.fingers[fingerID];
            if (slot.active) {
                // 该 fingerID 尚未抬起又收到新的 Down：先自动抬起旧触点再重新按下，避免槽位冲突
                touchUpLocked(state, slot.x, slot.y, fingerID, displayId);
            }

            long now = SystemClock.uptimeMillis();
            slot.active = true;
            slot.x = x;
            slot.y = y;
            slot.pressure = DEFAULT_PRESSURE;

            int activeCount = state.countActive();
            if (activeCount == 1) {
                state.downTime = now;
            }
            long eventTime = Math.max(state.downTime, now);

            return injectSnapshotLocked(
                    state,
                    eventTime,
                    fingerID,
                    activeCount == 1 ? EventKind.FIRST_DOWN : EventKind.POINTER_DOWN,
                    displayId,
                    InputInjector.MODE_WAIT_FOR_RESULT
            );
        }
    }

    private boolean touchMoveFloat(float x, float y, int fingerID, int displayId) {
        validateFingerId(fingerID);
        DisplayTouchState state = getDisplayState(displayId);
        synchronized (state) {
            FingerSlot slot = state.fingers[fingerID];
            if (!slot.active) {
                return false;
            }
            slot.x = x;
            slot.y = y;
            slot.pressure = DEFAULT_PRESSURE;

            long eventTime = Math.max(state.downTime, SystemClock.uptimeMillis());
            return injectSnapshotLocked(
                    state,
                    eventTime,
                    fingerID,
                    EventKind.MOVE,
                    displayId,
                    InputInjector.MODE_ASYNC
            );
        }
    }

    private boolean touchUpFloat(float x, float y, int fingerID, int displayId) {
        validateFingerId(fingerID);
        DisplayTouchState state = getDisplayState(displayId);
        synchronized (state) {
            return touchUpLocked(state, x, y, fingerID, displayId);
        }
    }

    private boolean touchUpLocked(DisplayTouchState state, float x, float y, int fingerID, int displayId) {
        FingerSlot slot = state.fingers[fingerID];
        if (!slot.active) {
            return false;
        }
        slot.x = x;
        slot.y = y;
        slot.pressure = 0.0f;

        int activeCount = state.countActive();
        long eventTime = Math.max(state.downTime, SystemClock.uptimeMillis());

        boolean ok;
        try {
            ok = injectSnapshotLocked(
                    state,
                    eventTime,
                    fingerID,
                    activeCount == 1 ? EventKind.LAST_UP : EventKind.POINTER_UP,
                    displayId,
                    InputInjector.MODE_WAIT_FOR_RESULT
            );
        } finally {
            slot.active = false;
            slot.pressure = 0.0f;
            if (state.countActive() == 0) {
                state.downTime = 0L;
            }
        }
        return ok;
    }

    private boolean injectSnapshotLocked(
            DisplayTouchState state,
            long eventTime,
            int targetFingerId,
            EventKind kind,
            int displayId,
            int injectMode
    ) {
        int count = state.countActive();
        if (count <= 0) {
            return false;
        }

        MotionEvent.PointerProperties[] properties = new MotionEvent.PointerProperties[count];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];

        int idx = 0;
        int targetPointerIndex = 0;
        for (int fid = 0; fid < MAX_FINGERS; fid++) {
            FingerSlot slot = state.fingers[fid];
            if (!slot.active) {
                continue;
            }
            if (fid == targetFingerId) {
                targetPointerIndex = idx;
            }

            MotionEvent.PointerProperties pp = new MotionEvent.PointerProperties();
            pp.id = fid;
            pp.toolType = MotionEvent.TOOL_TYPE_FINGER;
            properties[idx] = pp;

            MotionEvent.PointerCoords pc = new MotionEvent.PointerCoords();
            pc.x = slot.x;
            pc.y = slot.y;
            pc.pressure = slot.pressure;
            pc.size = DEFAULT_SIZE;
            coords[idx] = pc;
            idx++;
        }

        int action;
        switch (kind) {
            case FIRST_DOWN:
                action = MotionEvent.ACTION_DOWN;
                break;
            case POINTER_DOWN:
                action = MotionEvent.ACTION_POINTER_DOWN
                        | (targetPointerIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
                break;
            case MOVE:
                action = MotionEvent.ACTION_MOVE;
                break;
            case POINTER_UP:
                action = MotionEvent.ACTION_POINTER_UP
                        | (targetPointerIndex << MotionEvent.ACTION_POINTER_INDEX_SHIFT);
                break;
            case LAST_UP:
            default:
                action = MotionEvent.ACTION_UP;
                break;
        }

        MotionEvent event = MotionEvent.obtain(
                state.downTime,
                eventTime,
                action,
                count,
                properties,
                coords,
                0, // metaState
                0, // buttonState
                1.0f, // xPrecision
                1.0f, // yPrecision
                0, // deviceId
                0, // edgeFlags
                InputDevice.SOURCE_TOUCHSCREEN,
                0 // flags
        );

        try {
            event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
            injector.setDisplayId(event, displayId);
            return injector.injectInputEvent(event, injectMode);
        } finally {
            event.recycle();
        }
    }

    private DisplayTouchState getDisplayState(int displayId) {
        synchronized (displayStates) {
            DisplayTouchState state = displayStates.get(displayId);
            if (state == null) {
                state = new DisplayTouchState();
                displayStates.put(displayId, state);
            }
            return state;
        }
    }

    private static void validateFingerId(int fingerID) {
        if (fingerID < MIN_FINGER_ID || fingerID > MAX_FINGER_ID) {
            throw new IllegalArgumentException(
                    "fingerID 超出范围 [" + MIN_FINGER_ID + ", " + MAX_FINGER_ID + "]: " + fingerID
            );
        }
    }

    private static void sleepSafely(long ms) {
        if (ms <= 0) {
            return;
        }
        try {
            Thread.sleep(ms);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private enum EventKind {
        FIRST_DOWN,
        POINTER_DOWN,
        MOVE,
        POINTER_UP,
        LAST_UP
    }

    private static final class FingerSlot {
        boolean active = false;
        float x = 0f;
        float y = 0f;
        float pressure = 0f;
    }

    private static final class DisplayTouchState {
        long downTime = 0L;
        final FingerSlot[] fingers = new FingerSlot[MAX_FINGERS];

        DisplayTouchState() {
            for (int i = 0; i < MAX_FINGERS; i++) {
                fingers[i] = new FingerSlot();
            }
        }

        int countActive() {
            int c = 0;
            for (int i = 0; i < MAX_FINGERS; i++) {
                if (fingers[i].active) {
                    c++;
                }
            }
            return c;
        }
    }
}
