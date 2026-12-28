package com.autoplay.app;

import android.util.Base64;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayDeque;
import java.util.Date;
import java.util.Locale;

/**
 * 轻量级免 Root / ADB Shell 守护服务（通过 app_process 直接从已安装 APK 自身拉起，零外部依赖）。
 *
 * 启动方式（由 activate.sh 以 uid=2000 shell 或 uid=0 root 权限执行）：
 *   CLASSPATH=$(pm path <pkg> | sed 's/package://') app_process / com.autoplay.app.ShellDaemon <pkg> <token> <port> <infoFile>
 */
public final class ShellDaemon {

    private static final int MAX_LOG_LINES = 400;
    private static final Object LOCK = new Object();
    private static Process activeScriptProc = null;
    private static String activeBinPath = "";
    private static final ArrayDeque<String> LOG_RING = new ArrayDeque<>(MAX_LOG_LINES + 16);
    private static volatile String activeLogFile = "";

    public static void main(String[] args) {
        if (args == null || args.length < 4) {
            System.err.println("Usage: ShellDaemon <pkg> <token> <port> <infoFile>");
            System.exit(1);
            return;
        }
        final String pkg = args[0];
        final String token = args[1];
        final int requestedPort = Integer.parseInt(args[2]);
        final String infoFile = args[3];

        ServerSocket server = null;
        try {
            server = new ServerSocket(requestedPort, 16, InetAddress.getByName("127.0.0.1"));
            int boundPort = server.getLocalPort();

            // 写入端口与鉴权 Token 供 APK 主进程读取连接
            writeInfoFile(infoFile, boundPort + "\n" + token + "\n" + android.os.Process.myPid() + "\n");
            System.out.println("[AutoPlay-Daemon] READY pkg=" + pkg + " port=" + boundPort
                    + " uid=" + android.os.Process.myUid() + " pid=" + android.os.Process.myPid());
            System.out.flush();

            while (true) {
                final Socket client = server.accept();
                new Thread(new Runnable() {
                    @Override
                    public void run() {
                        handleClient(client, token);
                    }
                }, "ap-daemon-conn").start();
            }
        } catch (Throwable t) {
            System.err.println("[AutoPlay-Daemon] Fatal: " + t.getMessage());
            System.exit(2);
        } finally {
            if (server != null) {
                try { server.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private static void writeInfoFile(String path, String content) {
        FileOutputStream fos = null;
        try {
            File f = new File(path);
            File parent = f.getParentFile();
            if (parent != null && !parent.exists()) parent.mkdirs();
            fos = new FileOutputStream(f);
            fos.write(content.getBytes(StandardCharsets.UTF_8));
            fos.flush();
            f.setReadable(true, false);
        } catch (Throwable t) {
            System.err.println("[AutoPlay-Daemon] writeInfoFile failed: " + t.getMessage());
        } finally {
            if (fos != null) {
                try { fos.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private static void handleClient(Socket sock, String expectedToken) {
        try {
            sock.setSoTimeout(15000);
            BufferedReader br = new BufferedReader(new InputStreamReader(sock.getInputStream(), StandardCharsets.UTF_8));
            BufferedWriter bw = new BufferedWriter(new OutputStreamWriter(sock.getOutputStream(), StandardCharsets.UTF_8));

            String auth = br.readLine();
            if (auth == null || !auth.equals("AUTH " + expectedToken)) {
                bw.write("ERR UNAUTHORIZED\n");
                bw.flush();
                return;
            }

            String cmdLine = br.readLine();
            if (cmdLine == null) return;
            cmdLine = cmdLine.trim();
            String resp = dispatch(cmdLine);
            bw.write(resp);
            bw.write('\n');
            bw.flush();
        } catch (Throwable ignored) {
        } finally {
            try { sock.close(); } catch (Throwable ignored) {}
        }
    }

    private static String dispatch(String line) {
        int sp = line.indexOf(' ');
        String op = (sp < 0 ? line : line.substring(0, sp)).toUpperCase(Locale.ROOT);
        String arg = (sp < 0 ? "" : line.substring(sp + 1).trim());

        switch (op) {
            case "PING":
                return "OK " + android.os.Process.myUid() + " " + android.os.Process.myPid();
            case "EXEC": {
                String shellCmd = decodeB64(arg);
                String out = execShell(shellCmd);
                return "OK " + encodeB64(out);
            }
            case "START": {
                String decoded = decodeB64(arg);
                int nl = decoded.indexOf('\n');
                String binPath = (nl < 0 ? decoded : decoded.substring(0, nl)).trim();
                String logPath = (nl < 0 ? "" : decoded.substring(nl + 1)).trim();
                return startScript(binPath, logPath);
            }
            case "STOP":
                stopScript();
                return "OK STOPPED";
            case "STATUS":
                return isScriptRunning() ? "OK RUNNING" : "OK IDLE";
            case "LOGS":
                return "OK " + encodeB64(snapshotLogs());
            case "CLEAR_LOGS":
                clearLogs();
                return "OK CLEARED";
            case "SHUTDOWN":
                stopScript();
                new Thread(new Runnable() {
                    @Override
                    public void run() {
                        try { Thread.sleep(150); } catch (Throwable ignored) {}
                        System.exit(0);
                    }
                }).start();
                return "OK BYE";
            default:
                return "ERR UNKNOWN_OP " + op;
        }
    }

    private static String startScript(final String binPath, final String logPath) {
        stopScript();
        if (binPath == null || binPath.isEmpty()) {
            return "ERR EMPTY_BIN_PATH";
        }
        try {
            execShell("chmod 755 '" + binPath.replace("'", "'\\''") + "'");
            ProcessBuilder pb = new ProcessBuilder(binPath);
            pb.redirectErrorStream(true);
            final Process proc = pb.start();
            synchronized (LOCK) {
                activeScriptProc = proc;
                activeBinPath = binPath;
                activeLogFile = logPath;
            }
            appendLog("[系统] 脚本已启动: " + new File(binPath).getName());

            new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        BufferedReader reader = new BufferedReader(
                                new InputStreamReader(proc.getInputStream(), StandardCharsets.UTF_8));
                        String l;
                        while ((l = reader.readLine()) != null) {
                            appendLog(l);
                        }
                        int code = proc.waitFor();
                        appendLog("[系统] 脚本运行结束 (exit=" + code + ")");
                    } catch (Throwable t) {
                        appendLog("[系统] 日志读取结束: " + t.getMessage());
                    } finally {
                        synchronized (LOCK) {
                            if (activeScriptProc == proc) {
                                activeScriptProc = null;
                            }
                        }
                    }
                }
            }, "ap-script-log").start();
            return "OK STARTED";
        } catch (Throwable t) {
            appendLog("[错误] 启动脚本失败: " + t.getMessage());
            return "ERR " + encodeB64(String.valueOf(t.getMessage()));
        }
    }

    private static void stopScript() {
        Process proc;
        String bin;
        synchronized (LOCK) {
            proc = activeScriptProc;
            bin = activeBinPath;
            activeScriptProc = null;
        }
        if (proc != null) {
            try {
                proc.destroy();
            } catch (Throwable ignored) {
            }
            try {
                if (android.os.Build.VERSION.SDK_INT >= 26) {
                    proc.destroyForcibly();
                }
            } catch (Throwable ignored) {
            }
        }
        if (bin != null && !bin.isEmpty()) {
            String base = new File(bin).getName();
            execShell("pkill -TERM -f '" + base.replace("'", "'\\''") + "' 2>/dev/null || true");
        }
    }

    private static boolean isScriptRunning() {
        synchronized (LOCK) {
            if (activeScriptProc == null) return false;
            try {
                activeScriptProc.exitValue();
                activeScriptProc = null;
                return false;
            } catch (IllegalThreadStateException alive) {
                return true;
            }
        }
    }

    private static void appendLog(String line) {
        String ts = new SimpleDateFormat("HH:mm:ss", Locale.ROOT).format(new Date());
        String formatted = "[" + ts + "] " + line;
        String logFile;
        synchronized (LOCK) {
            if (LOG_RING.size() >= MAX_LOG_LINES) {
                LOG_RING.pollFirst();
            }
            LOG_RING.addLast(formatted);
            logFile = activeLogFile;
        }
        if (logFile != null && !logFile.isEmpty()) {
            FileOutputStream fos = null;
            try {
                File f = new File(logFile);
                File p = f.getParentFile();
                if (p != null && !p.exists()) p.mkdirs();
                fos = new FileOutputStream(f, true);
                fos.write((formatted + "\n").getBytes(StandardCharsets.UTF_8));
                fos.flush();
            } catch (Throwable ignored) {
            } finally {
                if (fos != null) {
                    try { fos.close(); } catch (Throwable ignored) {}
                }
            }
        }
    }

    private static String snapshotLogs() {
        StringBuilder sb = new StringBuilder();
        synchronized (LOCK) {
            for (String s : LOG_RING) {
                sb.append(s).append('\n');
            }
        }
        return sb.toString();
    }

    private static void clearLogs() {
        String logFile;
        synchronized (LOCK) {
            LOG_RING.clear();
            logFile = activeLogFile;
        }
        if (logFile != null && !logFile.isEmpty()) {
            try {
                new FileOutputStream(logFile, false).close();
            } catch (Throwable ignored) {
            }
        }
    }

    private static String execShell(String cmd) {
        Process p = null;
        try {
            ProcessBuilder pb = new ProcessBuilder("sh", "-c", cmd);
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
        } catch (Throwable t) {
            return String.valueOf(t.getMessage());
        } finally {
            if (p != null) {
                try { p.destroy(); } catch (Throwable ignored) {}
            }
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
