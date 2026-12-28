package com.autoplay.app;

import android.content.Context;
import android.util.Base64;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayDeque;
import java.util.Date;
import java.util.Locale;

/**
 * 统一特权通道客户端：自动适配 Root (su) 与免 Root ADB ShellDaemon (127.0.0.1)。
 */
public final class ShellClient {

    public enum Mode {
        NONE,
        ROOT,
        DAEMON
    }

    private static final int MAX_ROOT_LOGS = 400;
    private static final Object ROOT_LOCK = new Object();
    private static Process rootScriptProc = null;
    private static String rootBinPath = "";
    private static final ArrayDeque<String> ROOT_LOGS = new ArrayDeque<>(MAX_ROOT_LOGS + 16);
    private static volatile String rootLogFile = "";

    private final Context ctx;
    private volatile Mode mode = Mode.NONE;
    private volatile int daemonPort = 0;
    private volatile String daemonToken = "";
    private volatile int shellUid = -1;

    public ShellClient(Context ctx) {
        this.ctx = ctx.getApplicationContext();
    }

    public Mode getMode() {
        return mode;
    }

    public int getShellUid() {
        return shellUid;
    }

    public File getDaemonInfoFile() {
        File ext = ctx.getExternalFilesDir(null);
        if (ext == null) ext = ctx.getFilesDir();
        return new File(ext, ".daemon_info");
    }

    public File getLogFile() {
        File ext = ctx.getExternalFilesDir(null);
        if (ext == null) ext = ctx.getFilesDir();
        return new File(ext, "autoplay.log");
    }

    public boolean probeActivation(boolean tryRoot) {
        // 1. 优先尝试连接已激活的 ADB/Shizuku ShellDaemon
        if (connectDaemon()) {
            mode = Mode.DAEMON;
            return true;
        }
        // 2. 尝试 Root (su)
        if (tryRoot && probeRoot()) {
            mode = Mode.ROOT;
            shellUid = 0;
            return true;
        }
        mode = Mode.NONE;
        return false;
    }

    private boolean probeRoot() {
        String out = execRawSu("id -u");
        return "0".equals(out.trim());
    }

    private boolean connectDaemon() {
        File info = getDaemonInfoFile();
        if (!info.exists() || !info.isFile()) return false;
        try {
            String content = readSmallText(info);
            String[] lines = content.split("\n");
            if (lines.length < 2) return false;
            int port = Integer.parseInt(lines[0].trim());
            String token = lines[1].trim();
            if (port <= 0 || token.isEmpty()) return false;

            String resp = sendDaemonCommand(port, token, "PING");
            if (resp != null && resp.startsWith("OK ")) {
                daemonPort = port;
                daemonToken = token;
                String[] parts = resp.split("\\s+");
                if (parts.length >= 2) {
                    try { shellUid = Integer.parseInt(parts[1]); } catch (Throwable ignored) {}
                }
                return true;
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    public String exec(String cmd) {
        if (mode == Mode.DAEMON) {
            String resp = sendDaemonCommand(daemonPort, daemonToken, "EXEC " + encodeB64(cmd));
            if (resp != null && resp.startsWith("OK ")) {
                return decodeB64(resp.substring(3).trim());
            }
            return "";
        }
        if (mode == Mode.ROOT) {
            return execRawSu(cmd);
        }
        return "";
    }

    /**
     * 确保目标可执行脚本已部署至 /data/local/tmp/autoplay/bin/ 并赋予 755 权限。
     * Root 模式优先读取应用私有目录 internalSrc（规避 Android 11+ FUSE 命名空间限制），
     * Daemon/ADB 模式读取外置目录 externalSrc。
     */
    public boolean ensureBinaryReady(String targetBinPath, String internalSrc, String externalSrc) {
        if (targetBinPath == null || targetBinPath.isEmpty()) return false;
        String safeDst = targetBinPath.replace("'", "'\\''");
        String primary = (mode == Mode.ROOT)
                ? (internalSrc != null && !internalSrc.isEmpty() ? internalSrc : externalSrc)
                : (externalSrc != null && !externalSrc.isEmpty() ? externalSrc : internalSrc);
        String fallback = (mode == Mode.ROOT) ? externalSrc : internalSrc;

        StringBuilder sb = new StringBuilder();
        sb.append("[ -f /data/local/tmp/autoplay ] && rm -f /data/local/tmp/autoplay; ");
        sb.append("mkdir -p /data/local/tmp/autoplay/bin && chmod 755 /data/local/tmp/autoplay /data/local/tmp/autoplay/bin; ");
        if (primary != null && !primary.isEmpty()) {
            String safeP = primary.replace("'", "'\\''");
            sb.append("if [ -s '").append(safeP).append("' ]; then cp -f '").append(safeP).append("' '").append(safeDst).append("'; ");
            if (fallback != null && !fallback.isEmpty() && !fallback.equals(primary)) {
                String safeF = fallback.replace("'", "'\\''");
                sb.append("elif [ -s '").append(safeF).append("' ]; then cp -f '").append(safeF).append("' '").append(safeDst).append("'; ");
            }
            sb.append("fi; ");
        }
        sb.append("if [ -s '").append(safeDst).append("' ]; then chmod 755 '").append(safeDst).append("' && echo READY; else echo MISSING; fi");

        String out = exec(sb.toString());
        return out != null && out.contains("READY");
    }

    public boolean startScript(final String binPath, final boolean recordLog) {
        final String logPath = recordLog ? getLogFile().getAbsolutePath() : "";
        if (mode == Mode.DAEMON) {
            String payload = binPath + "\n" + logPath;
            String resp = sendDaemonCommand(daemonPort, daemonToken, "START " + encodeB64(payload));
            return resp != null && resp.startsWith("OK");
        }
        if (mode == Mode.ROOT) {
            stopScript();
            try {
                String safeBin = binPath.replace("'", "'\\''");
                String cmd = "chmod 755 '" + safeBin + "' && exec '" + safeBin + "'";
                ProcessBuilder pb = new ProcessBuilder("su", "-c", cmd);
                pb.redirectErrorStream(true);
                final Process proc = pb.start();
                synchronized (ROOT_LOCK) {
                    rootScriptProc = proc;
                    rootBinPath = binPath;
                    rootLogFile = logPath;
                }
                appendRootLog("[系统] Root 模式已启动: " + new File(binPath).getName());
                new Thread(new Runnable() {
                    @Override
                    public void run() {
                        try {
                            BufferedReader br = new BufferedReader(
                                    new InputStreamReader(proc.getInputStream(), StandardCharsets.UTF_8));
                            String line;
                            while ((line = br.readLine()) != null) {
                                appendRootLog(line);
                            }
                            int code = proc.waitFor();
                            appendRootLog("[系统] 脚本运行结束 (exit=" + code + ")");
                        } catch (Throwable ignored) {
                        } finally {
                            synchronized (ROOT_LOCK) {
                                if (rootScriptProc == proc) rootScriptProc = null;
                            }
                        }
                    }
                }, "ap-root-log").start();
                return true;
            } catch (Throwable t) {
                appendRootLog("[错误] 启动失败: " + t.getMessage());
                return false;
            }
        }
        return false;
    }

    public void stopScript() {
        if (mode == Mode.DAEMON) {
            sendDaemonCommand(daemonPort, daemonToken, "STOP");
            return;
        }
        if (mode == Mode.ROOT) {
            Process proc;
            String bin;
            synchronized (ROOT_LOCK) {
                proc = rootScriptProc;
                bin = rootBinPath;
                rootScriptProc = null;
            }
            if (proc != null) {
                try { proc.destroy(); } catch (Throwable ignored) {}
            }
            if (bin != null && !bin.isEmpty()) {
                String base = new File(bin).getName();
                execRawSu("pkill -TERM -f '" + base.replace("'", "'\\''") + "' 2>/dev/null || true");
            }
        }
    }

    public boolean isScriptRunning() {
        if (mode == Mode.DAEMON) {
            String resp = sendDaemonCommand(daemonPort, daemonToken, "STATUS");
            return resp != null && resp.contains("RUNNING");
        }
        if (mode == Mode.ROOT) {
            synchronized (ROOT_LOCK) {
                if (rootScriptProc == null) return false;
                try {
                    rootScriptProc.exitValue();
                    rootScriptProc = null;
                    return false;
                } catch (IllegalThreadStateException alive) {
                    return true;
                }
            }
        }
        return false;
    }

    public String fetchLiveLogs() {
        if (mode == Mode.DAEMON) {
            String resp = sendDaemonCommand(daemonPort, daemonToken, "LOGS");
            if (resp != null && resp.startsWith("OK ")) {
                return decodeB64(resp.substring(3).trim());
            }
        }
        if (mode == Mode.ROOT) {
            StringBuilder sb = new StringBuilder();
            synchronized (ROOT_LOCK) {
                for (String s : ROOT_LOGS) sb.append(s).append('\n');
            }
            return sb.toString();
        }
        File lf = getLogFile();
        return lf.exists() ? readSmallText(lf) : "";
    }

    public void clearLogs() {
        if (mode == Mode.DAEMON) {
            sendDaemonCommand(daemonPort, daemonToken, "CLEAR_LOGS");
        }
        synchronized (ROOT_LOCK) {
            ROOT_LOGS.clear();
        }
        File lf = getLogFile();
        if (lf.exists()) {
            try { new FileOutputStream(lf, false).close(); } catch (Throwable ignored) {}
        }
    }

    private static void appendRootLog(String line) {
        String ts = new SimpleDateFormat("HH:mm:ss", Locale.ROOT).format(new Date());
        String formatted = "[" + ts + "] " + line;
        String lf;
        synchronized (ROOT_LOCK) {
            if (ROOT_LOGS.size() >= MAX_ROOT_LOGS) ROOT_LOGS.pollFirst();
            ROOT_LOGS.addLast(formatted);
            lf = rootLogFile;
        }
        if (lf != null && !lf.isEmpty()) {
            FileOutputStream fos = null;
            try {
                fos = new FileOutputStream(lf, true);
                fos.write((formatted + "\n").getBytes(StandardCharsets.UTF_8));
                fos.flush();
            } catch (Throwable ignored) {
            } finally {
                if (fos != null) try { fos.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private static String sendDaemonCommand(int port, String token, String cmdLine) {
        Socket sock = null;
        try {
            sock = new Socket();
            sock.connect(new InetSocketAddress("127.0.0.1", port), 1500);
            sock.setSoTimeout(10000);
            BufferedWriter bw = new BufferedWriter(new OutputStreamWriter(sock.getOutputStream(), StandardCharsets.UTF_8));
            BufferedReader br = new BufferedReader(new InputStreamReader(sock.getInputStream(), StandardCharsets.UTF_8));
            bw.write("AUTH " + token + "\n");
            bw.write(cmdLine + "\n");
            bw.flush();
            return br.readLine();
        } catch (Throwable ignored) {
            return null;
        } finally {
            if (sock != null) {
                try { sock.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private static String execRawSu(String cmd) {
        Process p = null;
        try {
            ProcessBuilder pb = new ProcessBuilder("su", "-c", cmd);
            pb.redirectErrorStream(true);
            p = pb.start();
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            InputStream is = p.getInputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = is.read(buf)) != -1) {
                baos.write(buf, 0, n);
            }
            p.waitFor();
            return new String(baos.toByteArray(), StandardCharsets.UTF_8);
        } catch (Throwable ignored) {
            return "";
        } finally {
            if (p != null) {
                try { p.destroy(); } catch (Throwable ignored) {}
            }
        }
    }

    private static String readSmallText(File f) {
        FileInputStream fis = null;
        try {
            fis = new FileInputStream(f);
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = fis.read(buf)) != -1) {
                baos.write(buf, 0, n);
            }
            return new String(baos.toByteArray(), StandardCharsets.UTF_8);
        } catch (Throwable ignored) {
            return "";
        } finally {
            if (fis != null) try { fis.close(); } catch (Throwable ignored) {}
        }
    }

    private static String encodeB64(String s) {
        if (s == null) return "";
        return Base64.encodeToString(s.getBytes(StandardCharsets.UTF_8), Base64.NO_WRAP);
    }

    private static String decodeB64(String b64) {
        if (b64 == null || b64.isEmpty()) return "";
        try {
            return new String(Base64.decode(b64, Base64.DEFAULT), StandardCharsets.UTF_8);
        } catch (Throwable ignored) {
            return "";
        }
    }
}
