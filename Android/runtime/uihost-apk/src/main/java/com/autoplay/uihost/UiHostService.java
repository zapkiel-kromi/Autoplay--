package com.autoplay.uihost;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.Log;

import com.autoplay.engine.ui.NativeUiEngine;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * 极轻量 Android 15+ 原生悬浮窗宿主 Service (com.autoplay.uihost)。
 *
 * 支持多脚本并发独立会话：
 *  1) 每次外部外壳/脚本连接都会基于唯一 token 创建独立的 NativeUiEngine 与 Socket 会话，互不抢占；
 *  2) 某个脚本退出/强杀导致其 Socket EOF 时，仅销毁该脚本自己的浮窗与虚拟屏预览窗；
 *  3) 当所有并发会话全部结束时，自动 stopSelf() 释放资源，零残留。
 */
public final class UiHostService extends Service {

    private static final String TAG = "AutoPlayUIHost";
    private static final String CHANNEL_ID = "autoplay_uihost_ch";
    private static final int NOTIF_ID = 1001;

    private final Map<String, Session> sessions = new ConcurrentHashMap<>();
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private Runnable pendingStopTask;

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null) {
            if (sessions.isEmpty()) stopSelf();
            return START_NOT_STICKY;
        }
        boolean asForeground = intent.getBooleanExtra("fg", false);
        if (asForeground) {
            promoteToForeground();
        }

        final int port = intent.getIntExtra("port", -1);
        final String token = intent.getStringExtra("token");
        if (port <= 0 || token == null || token.isEmpty()) {
            if (sessions.isEmpty()) stopSelf();
            return START_NOT_STICKY;
        }

        final Session newSession = new Session(token, new NativeUiEngine(getApplicationContext()));
        if (sessions.putIfAbsent(token, newSession) != null) {
            // 同 token 重复拉起，忽略
            return START_NOT_STICKY;
        }
        cancelPendingStop();

        Thread worker = new Thread(new Runnable() {
            @Override
            public void run() {
                runBridgeSession(newSession, port);
            }
        }, "autoplay-uihost-" + port);
        worker.start();

        return START_NOT_STICKY;
    }

    private void promoteToForeground() {
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                if (nm != null) {
                    NotificationChannel ch = new NotificationChannel(
                            CHANNEL_ID, "AutoPlay UI", NotificationManager.IMPORTANCE_MIN);
                    ch.setShowBadge(false);
                    nm.createNotificationChannel(ch);
                }
                Notification notif = new Notification.Builder(this, CHANNEL_ID)
                        .setContentTitle("AutoPlay UI")
                        .setContentText("脚本交互浮窗运行中")
                        .setSmallIcon(android.R.drawable.ic_menu_view)
                        .setOngoing(true)
                        .build();
                startForeground(NOTIF_ID, notif);
            }
        } catch (Throwable t) {
            Log.w(TAG, "promoteToForeground ignored: " + t.getMessage());
        }
    }

    private void runBridgeSession(Session session, int port) {
        Socket sock = null;
        try {
            sock = new Socket();
            sock.setTcpNoDelay(true);
            sock.connect(new InetSocketAddress("127.0.0.1", port), 5000);
            session.socket = sock;

            BufferedWriter writer = new BufferedWriter(
                    new OutputStreamWriter(sock.getOutputStream(), StandardCharsets.UTF_8));
            BufferedReader reader = new BufferedReader(
                    new InputStreamReader(sock.getInputStream(), StandardCharsets.UTF_8));

            writer.write("AUTH " + session.token + " " + android.os.Process.myPid() + "\n");
            writer.flush();

            String line;
            while ((line = reader.readLine()) != null) {
                line = line.trim();
                if (line.isEmpty()) {
                    continue;
                }
                if ("QUIT".equalsIgnoreCase(line)) {
                    writer.write("OK BYE\n");
                    writer.flush();
                    break;
                }
                String resp = dispatchLine(session.engine, line);
                writer.write(resp);
                writer.write('\n');
                writer.flush();
            }
        } catch (Throwable t) {
            Log.i(TAG, "Bridge session (" + port + ") ended: " + t.getMessage());
        } finally {
            sessions.remove(session.token, session);
            long toastRemainMs = 0L;
            try {
                toastRemainMs = session.engine.destroyAllKeepActiveToast();
            } catch (Throwable ignored) {
            }
            if (sock != null) {
                try { sock.close(); } catch (Throwable ignored) {}
            }
            if (sessions.isEmpty()) {
                scheduleStopWhenIdle(toastRemainMs > 0L ? (toastRemainMs + 200L) : 0L);
            }
        }
    }

    private synchronized void cancelPendingStop() {
        if (pendingStopTask != null) {
            mainHandler.removeCallbacks(pendingStopTask);
            pendingStopTask = null;
        }
    }

    private synchronized void scheduleStopWhenIdle(long delayMs) {
        cancelPendingStop();
        pendingStopTask = new Runnable() {
            @Override
            public void run() {
                if (sessions.isEmpty()) {
                    try {
                        stopForeground(true);
                    } catch (Throwable ignored) {
                    }
                    stopSelf();
                }
            }
        };
        if (delayMs <= 0L) {
            mainHandler.post(pendingStopTask);
        } else {
            mainHandler.postDelayed(pendingStopTask, delayMs);
        }
    }

    private String dispatchLine(NativeUiEngine engine, String line) {
        int firstSpace = line.indexOf(' ');
        String cmd = (firstSpace < 0 ? line : line.substring(0, firstSpace)).toUpperCase(Locale.ROOT);
        String rest = (firstSpace < 0 ? "" : line.substring(firstSpace + 1).trim());
        try {
            String resp = engine.handleProtocolCommand(cmd, rest);
            if (resp != null) {
                return resp;
            }
            return "ERR UNKNOWN_NUI_CMD " + cmd;
        } catch (Throwable t) {
            String msg = t.getClass().getSimpleName() + ": " + t.getMessage();
            return "ERR " + msg.replace('\r', ' ').replace('\n', ' ');
        }
    }

    @Override
    public void onDestroy() {
        List<Session> all = new ArrayList<>(sessions.values());
        sessions.clear();
        for (Session s : all) {
            try {
                if (s.socket != null) s.socket.close();
            } catch (Throwable ignored) {
            }
            try {
                s.engine.destroyAll();
            } catch (Throwable ignored) {
            }
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private static final class Session {
        final String token;
        final NativeUiEngine engine;
        volatile Socket socket;

        Session(String token, NativeUiEngine engine) {
            this.token = token;
            this.engine = engine;
        }
    }
}
