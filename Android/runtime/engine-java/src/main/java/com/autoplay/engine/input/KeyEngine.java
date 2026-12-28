package com.autoplay.engine.input;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;

import java.util.HashMap;
import java.util.Map;

/**
 * 按键注入引擎：基于 InputInjector 构造标准 KeyEvent，
 * 实现 Home / Back / Recents / VolumeUp / VolumeDown / Camera
 * 以及通用的 KeyAction / KeyActionDown / KeyActionUp（支持指定 displayId）。
 */
public final class KeyEngine {

    private static final long DEFAULT_KEY_PRESS_MS = 30L;

    private final InputInjector injector;
    /** 记录按下的键对应的 downTime，key = (displayId << 32) | (keyCode & 0xffffffffL) */
    private final Map<Long, Long> pressedDownTimes = new HashMap<>();

    public KeyEngine(InputInjector injector) {
        this.injector = injector;
    }

    /** 模拟按下 Home 键 */
    public boolean home(int displayId) {
        return keyAction(KeyEvent.KEYCODE_HOME, displayId);
    }

    /** 模拟按下返回键 */
    public boolean back(int displayId) {
        return keyAction(KeyEvent.KEYCODE_BACK, displayId);
    }

    /** 显示最近任务 */
    public boolean recents(int displayId) {
        return keyAction(KeyEvent.KEYCODE_APP_SWITCH, displayId);
    }

    /** 按下音量上键 */
    public boolean volumeUp(int displayId) {
        return keyAction(KeyEvent.KEYCODE_VOLUME_UP, displayId);
    }

    /** 按下音量下键 */
    public boolean volumeDown(int displayId) {
        return keyAction(KeyEvent.KEYCODE_VOLUME_DOWN, displayId);
    }

    /** 模拟按下照相键 */
    public boolean camera() {
        return keyAction(KeyEvent.KEYCODE_CAMERA, 0);
    }

    /** 模拟单击指定按键 */
    public boolean keyAction(int code, int displayId) {
        if (!keyActionDown(code, displayId)) {
            return false;
        }
        try {
            Thread.sleep(DEFAULT_KEY_PRESS_MS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } finally {
            keyActionUp(code, displayId);
        }
        return true;
    }

    /** 模拟按下指定按键 */
    public boolean keyActionDown(int code, int displayId) {
        long now = SystemClock.uptimeMillis();
        long mapKey = makeKey(displayId, code);
        synchronized (pressedDownTimes) {
            pressedDownTimes.put(mapKey, now);
        }
        return injectKey(now, now, KeyEvent.ACTION_DOWN, code, 0, 0, displayId);
    }

    /** 模拟弹起指定按键 */
    public boolean keyActionUp(int code, int displayId) {
        long now = SystemClock.uptimeMillis();
        long mapKey = makeKey(displayId, code);
        Long savedDownTime;
        synchronized (pressedDownTimes) {
            savedDownTime = pressedDownTimes.remove(mapKey);
        }
        long downTime = savedDownTime != null ? savedDownTime : now;
        long eventTime = Math.max(downTime, now);
        return injectKey(downTime, eventTime, KeyEvent.ACTION_UP, code, 0, 0, displayId);
    }

    /**
     * 模拟长按指定按键（可用于长按电源键等兜底场景）
     */
    public boolean keyLongPress(int code, long durationMs, int displayId) {
        long safeDuration = Math.max(500L, durationMs);
        long downTime = SystemClock.uptimeMillis();
        if (!injectKey(downTime, downTime, KeyEvent.ACTION_DOWN, code, 0, 0, displayId)) {
            return false;
        }
        try {
            long half = safeDuration / 2;
            Thread.sleep(half);
            // 补发一次带 FLAG_LONG_PRESS 和 repeat=1 的 DOWN 事件，触发系统长按逻辑
            long midTime = Math.max(downTime, SystemClock.uptimeMillis());
            injectKey(downTime, midTime, KeyEvent.ACTION_DOWN, code, 1, KeyEvent.FLAG_LONG_PRESS, displayId);
            Thread.sleep(safeDuration - half);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        } finally {
            long upTime = Math.max(downTime, SystemClock.uptimeMillis());
            injectKey(downTime, upTime, KeyEvent.ACTION_UP, code, 0, 0, displayId);
        }
        return true;
    }

    private boolean injectKey(
            long downTime,
            long eventTime,
            int action,
            int code,
            int repeat,
            int flags,
            int displayId
    ) {
        KeyEvent event = new KeyEvent(
                downTime,
                eventTime,
                action,
                code,
                repeat,
                0, // metaState
                KeyCharacterMap.VIRTUAL_KEYBOARD,
                0, // scancode
                flags,
                InputDevice.SOURCE_KEYBOARD
        );
        injector.setDisplayId(event, displayId);
        return injector.injectInputEvent(event, InputInjector.MODE_WAIT_FOR_RESULT);
    }

    private static long makeKey(int displayId, int code) {
        return (((long) displayId) << 32) | (code & 0xffffffffL);
    }
}
