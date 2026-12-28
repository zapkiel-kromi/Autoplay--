package com.autoplay.engine.media;

import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.media.MediaScannerConnection;
import android.net.Uri;
import android.os.Build;
import android.os.IBinder;
import android.telephony.SmsManager;

import com.autoplay.engine.ui.NativeUiEngine;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.InputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * 多媒体引擎 (media)：
 *  1) ScanFile(path)：将图片/视频/音频文件注册进 Android 系统媒体库（兼容 Android 7~16：MediaProvider scan_file + MediaScannerConnection + Broadcast）；
 *  2) PlayMP3(path)：使用 Android 原生 MediaPlayer 异步播放音频，自动释放旧实例与播完自动回收，零资源泄漏；
 *  3) SendSMS(number, message)：通过 SmsManager 发送短信（支持中文及长短信自动分片 sendMultipartTextMessage）。
 */
public final class MediaEngine {

    private final NativeUiEngine nativeUiEngine;
    private final Object playerLock = new Object();
    private MediaPlayer activePlayer;

    public MediaEngine(NativeUiEngine nativeUiEngine) {
        this.nativeUiEngine = nativeUiEngine;
    }

    // ==================== 1. 扫描媒体文件入库 ====================

    public boolean scanFile(String path) {
        if (path == null || path.trim().isEmpty()) {
            return false;
        }
        File file = new File(path.trim());
        String absPath = file.getAbsolutePath();
        if (!file.exists()) {
            return false;
        }

        // 1. Android 10+ (API 29+) 优先调用官方 MediaProvider scan_file（在 Shell/Root 下最稳定）
        if (Build.VERSION.SDK_INT >= 29) {
            CmdRes r = execCmd("content", "call",
                    "--uri", "content://media",
                    "--method", "scan_file",
                    "--arg", absPath);
            if (r.output.contains("Result:")) {
                return true;
            }
        }

        // 2. 尝试 MediaScannerConnection.scanFile 同步等待入库
        try {
            Context ctx = nativeUiEngine.getHostContextForDisplay(0);
            if (ctx != null) {
                final CountDownLatch latch = new CountDownLatch(1);
                final AtomicBoolean scanned = new AtomicBoolean(false);
                MediaScannerConnection.scanFile(
                        ctx,
                        new String[]{absPath},
                        null,
                        new MediaScannerConnection.OnScanCompletedListener() {
                            @Override
                            public void onScanCompleted(String p, Uri uri) {
                                if (uri != null) {
                                    scanned.set(true);
                                }
                                latch.countDown();
                            }
                        }
                );
                latch.await(2500, TimeUnit.MILLISECONDS);
                if (scanned.get()) {
                    return true;
                }
            }
        } catch (Throwable ignored) {
        }

        // 3. 回退经典 MEDIA_SCANNER_SCAN_FILE 广播（Android 7~10）
        CmdRes br = execCmd("am", "broadcast",
                "-a", "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
                "-d", "file://" + absPath);
        return br.exitCode == 0 && !br.output.contains("Error:");
    }

    // ==================== 2. 播放 MP3 / 音频文件 ====================

    public boolean playMp3(String path) throws Exception {
        if (path == null || path.trim().isEmpty()) {
            throw new IllegalArgumentException("音频路径不能为空");
        }
        File file = new File(path.trim());
        if (!file.exists() || !file.isFile() || !file.canRead()) {
            throw new IllegalArgumentException("音频文件不存在或不可读: " + path);
        }

        synchronized (playerLock) {
            releaseActivePlayerLocked();

            MediaPlayer mp = createSafeMediaPlayer();
            try {
                if (Build.VERSION.SDK_INT >= 21) {
                    mp.setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                            .build());
                } else {
                    mp.setAudioStreamType(AudioManager.STREAM_MUSIC);
                }

                mp.setOnCompletionListener(new MediaPlayer.OnCompletionListener() {
                    @Override
                    public void onCompletion(MediaPlayer p) {
                        synchronized (playerLock) {
                            if (activePlayer == p) {
                                activePlayer = null;
                            }
                        }
                        try { p.release(); } catch (Throwable ignored) {}
                    }
                });
                mp.setOnErrorListener(new MediaPlayer.OnErrorListener() {
                    @Override
                    public boolean onError(MediaPlayer p, int what, int extra) {
                        synchronized (playerLock) {
                            if (activePlayer == p) {
                                activePlayer = null;
                            }
                        }
                        try { p.release(); } catch (Throwable ignored) {}
                        return true;
                    }
                });

                mp.setDataSource(file.getAbsolutePath());
                mp.prepare();
                mp.start();
                activePlayer = mp;
                return true;
            } catch (Throwable t) {
                try { mp.release(); } catch (Throwable ignored) {}
                throw (t instanceof Exception) ? (Exception) t : new RuntimeException(t);
            }
        }
    }

    public boolean stopAudio() {
        synchronized (playerLock) {
            releaseActivePlayerLocked();
        }
        return true;
    }

    private MediaPlayer createSafeMediaPlayer() {
        // Android 12+ (API 31+) 传入已挂载 SafeContentResolver 的 Context，防止 SubtitleController 读 Settings 抛 SecurityException
        if (Build.VERSION.SDK_INT >= 31) {
            try {
                Context ctx = nativeUiEngine.getHostContextForDisplay(0);
                if (ctx != null) {
                    Constructor<MediaPlayer> ctor = MediaPlayer.class.getConstructor(Context.class);
                    return ctor.newInstance(ctx);
                }
            } catch (Throwable ignored) {
            }
        }
        return new MediaPlayer();
    }

    private void releaseActivePlayerLocked() {
        if (activePlayer != null) {
            MediaPlayer p = activePlayer;
            activePlayer = null;
            try {
                if (p.isPlaying()) {
                    p.stop();
                }
            } catch (Throwable ignored) {
            }
            try {
                p.release();
            } catch (Throwable ignored) {
            }
        }
    }

    // ==================== 3. 发送短信 ====================

    @SuppressWarnings("deprecation")
    public boolean sendSms(String number, String message) throws Exception {
        if (number == null || number.trim().isEmpty()) {
            throw new IllegalArgumentException("目标手机号不能为空");
        }
        String dest = number.trim();
        String body = (message == null) ? "" : message;

        Throwable primaryErr = null;
        try {
            SmsManager smsManager = null;
            if (Build.VERSION.SDK_INT >= 31) {
                try {
                    Context ctx = nativeUiEngine.getHostContextForDisplay(0);
                    if (ctx != null) {
                        smsManager = ctx.getSystemService(SmsManager.class);
                    }
                } catch (Throwable ignored) {
                }
            }
            if (smsManager == null) {
                smsManager = SmsManager.getDefault();
            }
            if (smsManager != null) {
                ArrayList<String> parts = smsManager.divideMessage(body);
                if (parts != null && parts.size() > 1) {
                    smsManager.sendMultipartTextMessage(dest, null, parts, null, null);
                } else {
                    smsManager.sendTextMessage(dest, null, body, null, null);
                }
                return true;
            }
        } catch (Throwable t) {
            primaryErr = t;
        }

        // 回退：直接通过 ServiceManager.getService("isms") 调用 ISms Binder（绕过 app_process 未初始化 TelephonyServiceManager）
        if (sendSmsViaIsmsBinder(dest, body)) {
            return true;
        }

        if (primaryErr != null) {
            throw new IllegalStateException("发送短信失败（设备无 SIM 卡或缺少 SEND_SMS 权限）: "
                    + primaryErr.getClass().getSimpleName() + ": " + primaryErr.getMessage());
        }
        throw new IllegalStateException("设备不支持短信发送或未检测到可用 SIM 卡");
    }

    private static boolean sendSmsViaIsmsBinder(String dest, String body) {
        try {
            Class<?> smCls = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) smCls.getMethod("getService", String.class).invoke(null, "isms");
            if (binder == null) {
                return false;
            }
            Class<?> stubCls = Class.forName("com.android.internal.telephony.ISms$Stub");
            Object isms = stubCls.getMethod("asInterface", IBinder.class).invoke(null, binder);
            if (isms == null) {
                return false;
            }
            // 获取默认短信订阅 ID
            int subId = 1;
            try {
                Method getSub = isms.getClass().getMethod("getPreferredSmsSubscription");
                Object res = getSub.invoke(isms);
                if (res instanceof Integer && ((Integer) res) > 0) {
                    subId = (Integer) res;
                }
            } catch (Throwable ignored) {
            }

            // 按方法名动态适配不同 Android 版本的 sendTextForSubscriber 签名
            for (Method m : isms.getClass().getMethods()) {
                if (!"sendTextForSubscriber".equals(m.getName())) continue;
                Class<?>[] pt = m.getParameterTypes();
                // Android 11+: (int subId, String callingPkg, String attributionTag, String destAddr, String scAddr, String text, PendingIntent sent, PendingIntent delivery, boolean persist, long messageId)
                if (pt.length == 10 && pt[0] == int.class && pt[1] == String.class && pt[2] == String.class && pt[9] == long.class) {
                    m.invoke(isms, subId, "com.android.shell", null, dest, null, body, null, null, false, 0L);
                    return true;
                }
                if (pt.length == 9 && pt[0] == int.class && pt[1] == String.class && pt[2] == String.class) {
                    m.invoke(isms, subId, "com.android.shell", null, dest, null, body, null, null, false);
                    return true;
                }
                if (pt.length == 8 && pt[0] == int.class && pt[1] == String.class && pt[7] == boolean.class) {
                    m.invoke(isms, subId, "com.android.shell", dest, null, body, null, null, false);
                    return true;
                }
                if (pt.length == 7 && pt[0] == int.class && pt[1] == String.class) {
                    m.invoke(isms, subId, "com.android.shell", dest, null, body, null, null);
                    return true;
                }
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    public void release() {
        stopAudio();
    }

    // ==================== Shell 辅助 ====================

    private static CmdRes execCmd(String... cmd) {
        Process p = null;
        try {
            ProcessBuilder pb = new ProcessBuilder(cmd);
            pb.redirectErrorStream(true);
            p = pb.start();
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            InputStream is = p.getInputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = is.read(buf)) != -1) {
                baos.write(buf, 0, n);
            }
            p.waitFor(8, TimeUnit.SECONDS);
            return new CmdRes(p.exitValue(), new String(baos.toByteArray(), StandardCharsets.UTF_8));
        } catch (Throwable t) {
            return new CmdRes(-1, t.getMessage() != null ? t.getMessage() : "exec error");
        } finally {
            if (p != null) {
                try { p.destroy(); } catch (Throwable ignored) {}
            }
        }
    }

    private static final class CmdRes {
        final int exitCode;
        final String output;

        CmdRes(int exitCode, String output) {
            this.exitCode = exitCode;
            this.output = output == null ? "" : output;
        }
    }
}
