package com.autoplay.engine.ui;

import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.concurrent.TimeUnit;

/**
 * Android 15+ (API 35+) 轻量化宿主 APK (com.autoplay.uihost) 透明回环代理。
 *
 * 当运行在 Android 15+ 时，AOSP WindowManagerService.Session 要求调用进程在 AMS 中拥有合法 ProcessRecord。
 * 本代理自动完成：
 *  1) 检查 com.autoplay.uihost 是否已安装，未安装则自动从内嵌释放路径 `pm install -r -t -g` 静默安装；
 *  2) 通过 `appops set com.autoplay.uihost SYSTEM_ALERT_WINDOW allow` 自动授予悬浮窗权限；
 *  3) 监听随机本地回环端口 (127.0.0.1:0) + 随机 128-bit Token，拉起 UiHostService 反向建连；
 *  4) 透明转发全部 NUI_* 协议指令；外壳/DEX 退出时关闭 Socket，UiHostService 立即销毁所有浮窗并自停。
 */
public final class UiHostProxy {

    public static final String HOST_PACKAGE = "com.autoplay.uihost";
    public static final String HOST_COMPONENT = HOST_PACKAGE + "/.UiHostService";
    private static final int EXPECTED_VERSION_CODE = 15;

    private Socket clientSocket;
    private BufferedReader clientReader;
    private BufferedWriter clientWriter;
    private boolean hostPrepared = false;

    public synchronized String forwardCommand(String fullLine) throws Exception {
        ensureConnected();
        try {
            return exchangeLine(fullLine);
        } catch (Throwable firstErr) {
            // 连接意外断开时自动重连一次（如系统回收服务）
            closeSocketOnly();
            ensureConnected();
            return exchangeLine(fullLine);
        }
    }

    public synchronized void close() {
        if (clientWriter != null) {
            try {
                clientWriter.write("QUIT\n");
                clientWriter.flush();
            } catch (Throwable ignored) {
            }
        }
        closeSocketOnly();
    }

    private void closeSocketOnly() {
        if (clientSocket != null) {
            try { clientSocket.close(); } catch (Throwable ignored) {}
        }
        clientSocket = null;
        clientReader = null;
        clientWriter = null;
    }

    private String exchangeLine(String line) throws Exception {
        clientWriter.write(line);
        clientWriter.write('\n');
        clientWriter.flush();
        String resp = clientReader.readLine();
        if (resp == null) {
            throw new IllegalStateException("AutoPlayUIHost 连接已断开");
        }
        return resp;
    }

    private void ensureConnected() throws Exception {
        if (clientSocket != null && !clientSocket.isClosed() && clientSocket.isConnected()) {
            return;
        }
        closeSocketOnly();
        ensureHostInstalledAndPermitted();

        String token = randomHexToken();
        ServerSocket server = null;
        try {
            server = new ServerSocket(0, 4, InetAddress.getByName("127.0.0.1"));
            server.setSoTimeout(7000);
            int port = server.getLocalPort();

            // 优先普通 startservice（零通知栏图标，ADB shell / root 均豁免后台启动限制）
            CmdRes r = execCmd("am", "startservice",
                    "-n", HOST_COMPONENT,
                    "--ei", "port", String.valueOf(port),
                    "--es", "token", token);
            Socket accepted = null;
            if (r.exitCode == 0 && !r.output.contains("Error:")) {
                // 等待最多 1.5s 接受反向连接；成功则完全不需要再拉起前台服务
                server.setSoTimeout(1500);
                try {
                    accepted = acceptAndVerify(server, token);
                } catch (java.net.SocketTimeoutException ignored) {
                }
            }

            if (accepted == null) {
                // 回退前台服务模式（兼容激进定制 ROM）
                CmdRes r2 = execCmd("am", "start-foreground-service",
                        "-n", HOST_COMPONENT,
                        "--ez", "fg", "true",
                        "--ei", "port", String.valueOf(port),
                        "--es", "token", token);
                if (r2.exitCode != 0 || r2.output.contains("Error:")) {
                    throw new IllegalStateException("拉起 AutoPlayUIHost 失败: " + r.output.trim() + " | " + r2.output.trim());
                }
                server.setSoTimeout(6000);
                accepted = acceptAndVerify(server, token);
            }

            if (accepted == null) {
                throw new IllegalStateException("等待 AutoPlayUIHost 反向握手超时");
            }
            System.err.println("[AutoPlay-UI] 已连接宿主浮窗服务 (127.0.0.1:" + port + ")");
            return;
        } finally {
            if (server != null) {
                try { server.close(); } catch (Throwable ignored) {}
            }
        }
    }

    private Socket acceptAndVerify(ServerSocket server, String token) throws Exception {
        long deadline = System.currentTimeMillis() + server.getSoTimeout();
        while (System.currentTimeMillis() < deadline) {
            Socket accepted = server.accept();
            accepted.setTcpNoDelay(true);
            accepted.setSoTimeout(15000);
            BufferedReader br = new BufferedReader(
                    new InputStreamReader(accepted.getInputStream(), StandardCharsets.UTF_8));
            BufferedWriter bw = new BufferedWriter(
                    new OutputStreamWriter(accepted.getOutputStream(), StandardCharsets.UTF_8));
            String authLine = br.readLine();
            if (authLine != null && authLine.startsWith("AUTH " + token)) {
                accepted.setSoTimeout(60000);
                this.clientSocket = accepted;
                this.clientReader = br;
                this.clientWriter = bw;
                return accepted;
            }
            try { accepted.close(); } catch (Throwable ignored) {}
        }
        return null;
    }

    private void ensureHostInstalledAndPermitted() throws Exception {
        if (hostPrepared) {
            return;
        }
        CmdRes pathRes = execCmd("pm", "path", HOST_PACKAGE);
        boolean installed = (pathRes.exitCode == 0 && pathRes.output.contains("package:"));
        if (installed) {
            CmdRes dump = execCmd("dumpsys", "package", HOST_PACKAGE);
            int curVer = parseVersionCode(dump.output);
            if (curVer < EXPECTED_VERSION_CODE) {
                installed = false;
            }
        }

        if (!installed) {
            String apkPath = System.getenv("AUTOPLAY_UIHOST_APK");
            if (apkPath == null || apkPath.trim().isEmpty() || !new File(apkPath).exists()) {
                apkPath = "/data/local/tmp/autoplay-uihost.apk";
            }
            File apkFile = new File(apkPath);
            if (!apkFile.exists()) {
                throw new IllegalStateException(
                        "Android 15+ 悬浮窗需要安装宿主包 " + HOST_PACKAGE + "，但未找到 APK: " + apkPath);
            }
            System.err.println("[AutoPlay-UI] 首次运行，正在静默安装轻量化悬浮窗宿主 " + HOST_PACKAGE + "...");
            CmdRes ins = execCmd("pm", "install", "-r", "-t", "-g", apkFile.getAbsolutePath());
            if (ins.exitCode != 0 || !ins.output.contains("Success")) {
                // 部分 Android 11+ 设备不支持外部直接读 /data/local/tmp 路径，改用 stdin 流式安装
                CmdRes ins2 = execShell("pm install -r -t -g -S " + apkFile.length() + " < '" + apkFile.getAbsolutePath() + "'");
                if (ins2.exitCode != 0 || !ins2.output.contains("Success")) {
                    throw new IllegalStateException("安装 AutoPlayUIHost.apk 失败: "
                            + ins.output.trim() + " | " + ins2.output.trim());
                }
            }
            System.err.println("[AutoPlay-UI] AutoPlayUIHost 安装完成");
        }

        // 自动授予悬浮窗权限与省电白名单（免人工弹窗确认）
        execCmd("appops", "set", HOST_PACKAGE, "SYSTEM_ALERT_WINDOW", "allow");
        execCmd("dumpsys", "deviceidle", "whitelist", "+" + HOST_PACKAGE);
        hostPrepared = true;
    }

    private static int parseVersionCode(String dump) {
        if (dump == null) return 0;
        int idx = dump.indexOf("versionCode=");
        if (idx < 0) return 0;
        int start = idx + "versionCode=".length();
        int end = start;
        while (end < dump.length() && Character.isDigit(dump.charAt(end))) {
            end++;
        }
        try {
            return Integer.parseInt(dump.substring(start, end));
        } catch (Throwable ignored) {
            return 0;
        }
    }

    private static String randomHexToken() {
        byte[] b = new byte[16];
        new SecureRandom().nextBytes(b);
        StringBuilder sb = new StringBuilder(32);
        for (byte v : b) {
            sb.append(Character.forDigit((v >> 4) & 0xF, 16));
            sb.append(Character.forDigit(v & 0xF, 16));
        }
        return sb.toString();
    }

    private static CmdRes execShell(String script) {
        return execCmd("sh", "-c", script);
    }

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
            p.waitFor(15, TimeUnit.SECONDS);
            int code = p.exitValue();
            return new CmdRes(code, new String(baos.toByteArray(), StandardCharsets.UTF_8));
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
