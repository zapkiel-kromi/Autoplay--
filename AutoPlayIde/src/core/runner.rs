use crate::core::adb::{DeviceInfo, DisplayInfoItem, ScreenFrame, UiNode};
use crate::core::project::ProjectContext;
use crate::core::state::{
    find_adb_path, hidden_command, now_hms, resolve_abi_dist_dir, resolve_dex_path,
    resolve_ppocr_models_root, resolve_runtime_root,
};
use eframe::egui;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub ts: String,
    pub stream: LogStream,
    pub text: String,
}

#[derive(Debug)]
pub enum IdeEvent {
    Log(LogEntry),
    TaskStatus {
        running: bool,
        kind: String,
        message: String,
    },
    DevicesUpdated(Result<Vec<DeviceInfo>, String>),
    DisplaysListed(Result<Vec<DisplayInfoItem>, String>),
    ScreenCaptured(Result<ScreenFrame, String>),
    UiNodesDumped(Result<(ScreenFrame, Vec<UiNode>), String>),
    BuildFinished,
    TerminalOutput(LogEntry),
    TerminalDone(i32),
    Ai(crate::core::ai_agent::AiEvent),
}

pub struct RunningTask {
    pub pid: u32,
    pub serial: Option<String>,
    pub kind: String,
}

pub type RunningTaskHandle = Arc<Mutex<Option<RunningTask>>>;

fn send_log(tx: &Sender<IdeEvent>, ctx: &egui::Context, stream: LogStream, text: impl Into<String>) {
    let _ = tx.send(IdeEvent::Log(LogEntry {
        ts: now_hms(),
        stream,
        text: text.into(),
    }));
    ctx.request_repaint();
}

fn send_status(
    tx: &Sender<IdeEvent>,
    ctx: &egui::Context,
    running: bool,
    kind: &str,
    message: impl Into<String>,
) {
    let _ = tx.send(IdeEvent::TaskStatus {
        running,
        kind: kind.to_string(),
        message: message.into(),
    });
    ctx.request_repaint();
}

fn push_file(adb: &Path, serial: &str, local: &Path, remote: &str) -> Result<(), String> {
    let out = hidden_command(adb)
        .args(["-s", serial, "push"])
        .arg(local)
        .arg(remote)
        .output()
        .map_err(|e| format!("adb push 执行失败: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "推送 {} 失败: {}",
            local.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// 递归同步本地目录到 Android 设备目录（保持子目录结构，兼容中文文件名）
fn sync_dir_to_device(
    adb: &Path,
    serial: &str,
    local_dir: &Path,
    remote_dir: &str,
) -> Result<usize, String> {
    if !local_dir.exists() || !local_dir.is_dir() {
        return Ok(0);
    }
    let _ = hidden_command(adb)
        .args(["-s", serial, "shell", &format!("mkdir -p '{}'", remote_dir)])
        .output();

    let mut count = 0usize;
    let entries = fs::read_dir(local_dir).map_err(|e| format!("遍历目录失败: {}", e))?;
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let remote_child = format!("{}/{}", remote_dir, name);
        if p.is_dir() {
            count += sync_dir_to_device(adb, serial, &p, &remote_child)?;
        } else {
            push_file(adb, serial, &p, &remote_child)?;
            count += 1;
        }
    }
    Ok(count)
}

/// 一键同步全部底层运行依赖到设备：autoplay + autoplay.dex + autoplay-uihost.apk + 全部平台 .so + OCR 模型 + 项目用户 .so
pub fn spawn_sync_runtime_resources(
    repo_root: PathBuf,
    serial: String,
    project: Option<ProjectContext>,
    running: RunningTaskHandle,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    if let Ok(guard) = running.lock() {
        if guard.is_some() {
            send_log(&tx, &ctx, LogStream::Stderr, "已有正在运行的任务，请先停止");
            return;
        }
    }

    send_status(&tx, &ctx, true, "sync", "正在同步运行资源到设备...");

    thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let adb = match find_adb_path() {
            Ok(a) => a,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, e);
                send_status(&tx, &ctx, false, "sync", "未找到 ADB");
                return;
            }
        };

        if let Ok(mut guard) = running.lock() {
            *guard = Some(RunningTask {
                pid: 0,
                serial: Some(serial.clone()),
                kind: "sync".to_string(),
            });
        }

        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!("开始同步运行资源到设备: {}", serial),
        );

        let abi_out = hidden_command(&adb)
            .args(["-s", &serial, "shell", "getprop ro.product.cpu.abi"])
            .output();
        let abi = match abi_out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
            Ok(o) => {
                if let Ok(mut g) = running.lock() {
                    *g = None;
                }
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stderr,
                    format!("检测设备 ABI 失败: {}", String::from_utf8_lossy(&o.stderr)),
                );
                send_status(&tx, &ctx, false, "sync", "ABI 检测失败");
                return;
            }
            Err(e) => {
                if let Ok(mut g) = running.lock() {
                    *g = None;
                }
                send_log(&tx, &ctx, LogStream::Stderr, format!("执行 adb 失败: {}", e));
                send_status(&tx, &ctx, false, "sync", "ADB 执行失败");
                return;
            }
        };

        let dist_dir = resolve_abi_dist_dir(&repo_root, &abi);
        let bin_path = dist_dir.join("autoplay");
        let dex_path = resolve_dex_path(&repo_root);
        let apk_path = resolve_runtime_root(&repo_root)
            .join("dex")
            .join("autoplay-uihost.apk");
        let core_so_path = dist_dir.join("libautoplay.so");

        if !bin_path.exists() || !core_so_path.exists() || !dex_path.exists() {
            if let Ok(mut g) = running.lock() {
                *g = None;
            }
            send_log(
                &tx,
                &ctx,
                LogStream::Stderr,
                format!(
                    "缺少 ABI={} 核心引擎产物（检查 autoplay / libautoplay.so / autoplay.dex），请先构建引擎",
                    abi
                ),
            );
            send_status(&tx, &ctx, false, "sync", "缺少引擎产物");
            return;
        }

        let runtime_dir = "/data/local/tmp/autoplay";
        let debug_dir = "/data/local/tmp/autoplay/debug";
        let debug_bin = "/data/local/tmp/autoplay/debug/autoplay";
        let remote_libs = "/data/local/tmp/autoplay/debug/proj/libs";
        let _ = hidden_command(&adb)
            .args([
                "-s",
                &serial,
                "shell",
                &format!(
                    "[ -f '{rt}' ] && rm -f '{rt}'; [ -d '{bin}' ] && rm -rf '{bin}'; mkdir -p '{dbg}' '{libs}'",
                    rt = runtime_dir,
                    bin = debug_bin,
                    dbg = debug_dir,
                    libs = remote_libs
                ),
            ])
            .output();

        // 1. 推送唯一轻量外壳 autoplay
        if let Err(e) = push_file(&adb, &serial, &bin_path, debug_bin) {
            if let Ok(mut g) = running.lock() {
                *g = None;
            }
            send_log(&tx, &ctx, LogStream::Stderr, e);
            send_status(&tx, &ctx, false, "sync", "推送 autoplay 失败");
            return;
        }
        send_log(&tx, &ctx, LogStream::Stdout, format!("  ✓ 引擎外壳 -> {}", debug_bin));

        // 2. 推送 autoplay.dex 与 autoplay-uihost.apk（先删旧只读 0444 DEX，防止 adb push 报 Permission denied）
        let _ = hidden_command(&adb)
            .args([
                "-s",
                &serial,
                "shell",
                &format!("rm -f '{rt}/autoplay.dex'", rt = runtime_dir),
            ])
            .output();
        let mut dex_apk_cnt = 0usize;
        if let Err(e) = push_file(&adb, &serial, &dex_path, &format!("{}/autoplay.dex", runtime_dir)) {
            if let Ok(mut g) = running.lock() {
                *g = None;
            }
            send_log(&tx, &ctx, LogStream::Stderr, e);
            send_status(&tx, &ctx, false, "sync", "推送 DEX 失败");
            return;
        }
        dex_apk_cnt += 1;
        send_log(&tx, &ctx, LogStream::Stdout, format!("  ✓ 系统引擎 -> {}/autoplay.dex", runtime_dir));

        if apk_path.exists() {
            if let Err(e) = push_file(
                &adb,
                &serial,
                &apk_path,
                &format!("{}/autoplay-uihost.apk", runtime_dir),
            ) {
                send_log(&tx, &ctx, LogStream::Stderr, e);
            } else {
                dex_apk_cnt += 1;
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stdout,
                    format!("  ✓ 浮窗宿主 -> {}/autoplay-uihost.apk", runtime_dir),
                );
            }
        }

        // 3. 推送全部平台原生 .so（含 libautoplay.so、libluajit.so 及 7 大功能子库）
        let mut so_cnt = 0usize;
        for so_name in [
            "libautoplay.so",
            "libluajit.so",
            "libautoplay_touch.so",
            "libautoplay_files.so",
            "libautoplay_images.so",
            "libautoplay_https.so",
            "libautoplay_sys.so",
            "libautoplay_ppocr.so",
            "libautoplay_yolo.so",
        ] {
            let so_path = dist_dir.join(so_name);
            if so_path.exists() {
                match push_file(&adb, &serial, &so_path, &format!("{}/{}", runtime_dir, so_name)) {
                    Ok(_) => {
                        so_cnt += 1;
                        send_log(
                            &tx,
                            &ctx,
                            LogStream::Stdout,
                            format!("  ✓ 动态库 -> {}/{}", runtime_dir, so_name),
                        );
                    }
                    Err(e) => send_log(&tx, &ctx, LogStream::Stderr, e),
                }
            }
        }

        // 4. 推送共享 C++ 运行库 libc++_shared.so（供热更新薄包动态链接，尺寸一致时自动跳过）
        let libcxx_path = dist_dir.join("libc++_shared.so");
        if let Ok(meta) = std::fs::metadata(&libcxx_path) {
            let expected_len = meta.len().to_string();
            let remote_cxx = format!("{}/libc++_shared.so", runtime_dir);
            let check_cxx = hidden_command(&adb)
                .args([
                    "-s",
                    &serial,
                    "shell",
                    &format!("stat -c %s '{}' 2>/dev/null || echo 0", remote_cxx),
                ])
                .output();
            let remote_len = check_cxx
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if remote_len != expected_len {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stdout,
                    format!("  → 推送 C++ 运行库 libc++_shared.so 到 {} ...", remote_cxx),
                );
                if push_file(&adb, &serial, &libcxx_path, &remote_cxx).is_ok() {
                    so_cnt += 1;
                }
            } else {
                so_cnt += 1;
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stdout,
                    format!("  ✓ C++ 运行库已是最新 -> {}", remote_cxx),
                );
            }
        }

        // 5. 推送共享推理底座 libncnn.so（尺寸一致时自动跳过以节省时间）
        let ncnn_path = dist_dir.join("libncnn.so");
        if let Ok(meta) = std::fs::metadata(&ncnn_path) {
            let expected_len = meta.len().to_string();
            let remote_ncnn = format!("{}/libncnn.so", runtime_dir);
            let check_ncnn = hidden_command(&adb)
                .args([
                    "-s",
                    &serial,
                    "shell",
                    &format!("stat -c %s '{}' 2>/dev/null || echo 0", remote_ncnn),
                ])
                .output();
            let remote_len = check_ncnn
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if remote_len != expected_len {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stdout,
                    format!("  → 推送推理底座 libncnn.so 到 {} ...", remote_ncnn),
                );
                if push_file(&adb, &serial, &ncnn_path, &remote_ncnn).is_ok() {
                    so_cnt += 1;
                }
            } else {
                so_cnt += 1;
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stdout,
                    "  ✓ 推理底座 libncnn.so 已是最新（跳过重复传输）",
                );
            }
        }

        // 5. 同步外置 PP-OCRv5 / PP-OCRv6 模型（设备已存在时自动跳过）
        let ppocr_models_root = resolve_ppocr_models_root(&repo_root);
        let mut model_cnt = 0usize;
        if ppocr_models_root.exists() {
            for ver in ["v5", "v6"] {
                let local_ver = ppocr_models_root.join(ver);
                if !local_ver.join("rec.bin").exists() {
                    continue;
                }
                let check = hidden_command(&adb)
                    .args([
                        "-s",
                        &serial,
                        "shell",
                        &format!(
                            "([ -f '{rt}/ppocr/{v}/rec.bin' ] && [ -f '{rt}/ppocr/{v}/dict.txt' ]) && echo OK",
                            rt = runtime_dir,
                            v = ver
                        ),
                    ])
                    .output();
                let already_present = check
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "OK")
                    .unwrap_or(false);
                if !already_present {
                    let remote_ocr_dir = format!("{}/ppocr/{}", runtime_dir, ver);
                    send_log(
                        &tx,
                        &ctx,
                        LogStream::Stdout,
                        format!("  → 推送 PP-OCR {} 模型到 {} ...", ver, remote_ocr_dir),
                    );
                    model_cnt += sync_dir_to_device(&adb, &serial, &local_ver, &remote_ocr_dir).unwrap_or(0);
                } else {
                    send_log(
                        &tx,
                        &ctx,
                        LogStream::Stdout,
                        format!("  ✓ PP-OCR {} 模型已就绪", ver),
                    );
                }
            }
        }

        // 6. 若当前已打开项目，一并同步项目用户自定义动态库 动态库/<abi>/
        let mut user_so_cnt = 0usize;
        if let Some(proj) = project {
            let user_so_dir = proj.libs_dir().join(&abi);
            if user_so_dir.exists() {
                user_so_cnt = sync_dir_to_device(&adb, &serial, &user_so_dir, remote_libs).unwrap_or(0);
            }
        }

        // 7. 统一授予可执行与可读权限
        let _ = hidden_command(&adb)
            .args([
                "-s",
                &serial,
                "shell",
                &format!(
                    "chmod 755 '{bin}' '{rt}'/libautoplay.so '{rt}'/libc++_shared.so 2>/dev/null; chmod 644 '{rt}'/libautoplay_*.so '{rt}'/libluajit.so '{rt}'/libncnn.so '{rt}'/autoplay-uihost.apk '{libs}'/*.so 2>/dev/null; chmod 444 '{rt}'/autoplay.dex 2>/dev/null",
                    bin = debug_bin,
                    rt = runtime_dir,
                    libs = remote_libs
                ),
            ])
            .output();

        if let Ok(mut g) = running.lock() {
            *g = None;
        }

        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!(
                "资源同步完成 ({}) | 外壳 1 · DEX/APK {} · 平台 .so {} · OCR新文件 {} · 用户 .so {} | 耗时 {:.2}s（后续点「运行项目」仅推 Lua 即可秒启）",
                abi,
                dex_apk_cnt,
                so_cnt,
                model_cnt,
                user_so_cnt,
                t0.elapsed().as_secs_f32()
            ),
        );
        send_status(&tx, &ctx, false, "sync", format!("资源已同步 ({})", abi));
    });
}

pub fn spawn_run_project(
    _repo_root: PathBuf,
    serial: String,
    project: ProjectContext,
    running: RunningTaskHandle,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    if let Ok(guard) = running.lock() {
        if guard.is_some() {
            send_log(&tx, &ctx, LogStream::Stderr, "已有正在运行的任务，请先停止");
            return;
        }
    }

    send_status(&tx, &ctx, true, "script", "正在推送 Lua 脚本并启动...");

    thread::spawn(move || {
        let adb = match find_adb_path() {
            Ok(a) => a,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, e);
                send_status(&tx, &ctx, false, "script", "未找到 ADB");
                return;
            }
        };

        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!(
                "启动项目: {} ({})  |  设备: {}",
                project.manifest.name,
                project.manifest.language.label(),
                serial
            ),
        );

        let runtime_dir = "/data/local/tmp/autoplay";
        let debug_bin = "/data/local/tmp/autoplay/debug/autoplay";
        let remote_root = "/data/local/tmp/autoplay/debug/proj";

        // 1. 毫秒级检查设备是否已通过「同步资源」就绪底层引擎（不再重复推 .so / .dex / .apk / autoplay）
        let check_rt = hidden_command(&adb)
            .args([
                "-s",
                &serial,
                "shell",
                &format!(
                    "[ -x '{bin}' ] && [ -f '{rt}/libautoplay.so' ] && [ -f '{rt}/autoplay.dex' ] && echo READY || echo MISSING",
                    bin = debug_bin,
                    rt = runtime_dir
                ),
            ])
            .output();
        let rt_ready = check_rt
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "READY")
            .unwrap_or(false);
        if !rt_ready {
            send_log(
                &tx,
                &ctx,
                LogStream::Stderr,
                "设备尚未同步运行资源（缺少 autoplay / libautoplay.so / autoplay.dex），请先点击顶部「同步资源」按钮！",
            );
            send_status(&tx, &ctx, false, "script", "请先同步资源");
            return;
        }

        // 1.5 先清理可能残留的旧调试进程与失效虚拟屏快照，防止跨重启/异常中断后虚拟屏累加
        cleanup_remote_debug_autoplay(&adb, &serial);

        // 2. 仅清理并同步项目 脚本/、界面/、资源/（保留已同步的 libs/）
        let _ = hidden_command(&adb)
            .args([
                "-s",
                &serial,
                "shell",
                &format!(
                    "rm -rf '{r}/scripts' '{r}/res' '{r}/ui' && mkdir -p '{r}/scripts' '{r}/res' '{r}/ui' '{r}/libs'",
                    r = remote_root
                ),
            ])
            .output();

        let script_cnt = match sync_dir_to_device(
            &adb,
            &serial,
            &project.scripts_dir(),
            &format!("{}/scripts", remote_root),
        ) {
            Ok(n) => n,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("同步脚本目录失败: {}", e));
                send_status(&tx, &ctx, false, "script", "同步脚本失败");
                return;
            }
        };

        let mut res_cnt = sync_dir_to_device(
            &adb,
            &serial,
            &project.resources_dir(),
            &format!("{}/res", remote_root),
        )
        .unwrap_or(0);

        // 若 资源/ 中包含标准 ZIP .rc 资源包，自动解包其内部文件同步至 ./res/，便于脚本直接读取
        if let Ok(entries) = fs::read_dir(project.resources_dir()) {
            let stage_dir = std::env::temp_dir().join(format!(
                "autoplay_rc_stage_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&stage_dir);
            let mut has_unpacked = false;
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|s| s.to_str())
                        .map(|e| e.eq_ignore_ascii_case("rc"))
                        .unwrap_or(false)
                {
                    if let Ok(bytes) = fs::read(&p) {
                        if crate::core::rc_archive::is_zip_bytes(&bytes) {
                            if let Ok(arc) = crate::core::rc_archive::RcArchive::from_zip_bytes(&bytes) {
                                for item in arc.entries {
                                    let dst = stage_dir.join(&item.name);
                                    if let Some(par) = dst.parent() {
                                        let _ = fs::create_dir_all(par);
                                    }
                                    if fs::write(&dst, &item.data).is_ok() {
                                        has_unpacked = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if has_unpacked {
                res_cnt += sync_dir_to_device(
                    &adb,
                    &serial,
                    &stage_dir,
                    &format!("{}/res", remote_root),
                )
                .unwrap_or(0);
            }
            let _ = fs::remove_dir_all(&stage_dir);
        }

        let ui_cnt = sync_dir_to_device(
            &adb,
            &serial,
            &project.ui_dir(),
            &format!("{}/ui", remote_root),
        )
        .unwrap_or(0);

        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!(
                "已推送项目文件 | 脚本 {} 个 · 界面 {} 个 · 资源 {} 个",
                script_cnt, ui_cnt, res_cnt
            ),
        );

        let entry_file = project.manifest.language.entry_file();
        let shell_cmd = format!(
            "cd '{r}' && AUTOPLAY_RUNTIME_DIR='{rt}' LUA_PATH='{r}/scripts/?.lua;{r}/scripts/?/init.lua;{r}/ui/?.lua;{r}/ui/?/init.lua;;' LD_LIBRARY_PATH='{r}/libs:{rt}:/data/local/tmp' \
             '{bin}' --script '{r}/scripts/{entry}'",
            bin = debug_bin,
            rt = runtime_dir,
            r = remote_root,
            entry = entry_file
        );

        let mut child = match hidden_command(&adb)
            .args(["-s", &serial, "shell", &shell_cmd])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("启动进程失败: {}", e));
                send_status(&tx, &ctx, false, "script", "启动失败");
                return;
            }
        };

        let pid = child.id();
        if let Ok(mut guard) = running.lock() {
            *guard = Some(RunningTask {
                pid,
                serial: Some(serial.clone()),
                kind: "script".to_string(),
            });
        }
        send_status(&tx, &ctx, true, "script", "脚本运行中");

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let tx_out = tx.clone();
        let ctx_out = ctx.clone();
        let t_out = thread::spawn(move || {
            if let Some(out) = stdout {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    send_log(&tx_out, &ctx_out, LogStream::Stdout, line);
                }
            }
        });

        let tx_err = tx.clone();
        let ctx_err = ctx.clone();
        let t_err = thread::spawn(move || {
            if let Some(err) = stderr {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    send_log(&tx_err, &ctx_err, LogStream::Stderr, line);
                }
            }
        });

        let status = child.wait();
        let _ = t_out.join();
        let _ = t_err.join();

        if let Ok(mut guard) = running.lock() {
            *guard = None;
        }

        let code = status.ok().and_then(|s| s.code()).unwrap_or(-1);
        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!("项目执行结束 (exit code: {})", code),
        );
        send_status(
            &tx,
            &ctx,
            false,
            "script",
            if code == 0 { "执行完成" } else { "已停止" },
        );
    });
}

pub fn spawn_build_project(
    repo_root: PathBuf,
    entry_script: PathBuf,
    skip_dex: bool,
    running: RunningTaskHandle,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    if let Ok(guard) = running.lock() {
        if guard.is_some() {
            send_log(&tx, &ctx, LogStream::Stderr, "已有正在运行的任务，请先停止");
            return;
        }
    }

    let build_ps1 = crate::core::state::android_root(&repo_root)
        .join("tools")
        .join("build_all.ps1");
    if !build_ps1.exists() {
        send_log(
            &tx,
            &ctx,
            LogStream::Stderr,
            format!("未找到构建脚本: {}", build_ps1.display()),
        );
        return;
    }

    send_status(&tx, &ctx, true, "build", "正在编译全 4 ABI 外壳与动态库...");

    thread::spawn(move || {
        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!(
                "开始编译打包 | 入口: {} | skipDex={}",
                entry_script.display(),
                skip_dex
            ),
        );

        let mut cmd = hidden_command("powershell");
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&build_ps1)
            .arg("-LuaScript")
            .arg(&entry_script);
        if skip_dex {
            cmd.arg("-SkipDex");
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("启动构建失败: {}", e));
                send_status(&tx, &ctx, false, "build", "构建启动失败");
                return;
            }
        };

        let pid = child.id();
        if let Ok(mut guard) = running.lock() {
            *guard = Some(RunningTask {
                pid,
                serial: None,
                kind: "build".to_string(),
            });
        }

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let tx_out = tx.clone();
        let ctx_out = ctx.clone();
        let t_out = thread::spawn(move || {
            if let Some(out) = stdout {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    send_log(&tx_out, &ctx_out, LogStream::Stdout, line);
                }
            }
        });

        let tx_err = tx.clone();
        let ctx_err = ctx.clone();
        let t_err = thread::spawn(move || {
            if let Some(err) = stderr {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    send_log(&tx_err, &ctx_err, LogStream::Stderr, line);
                }
            }
        });

        let status = child.wait();
        let _ = t_out.join();
        let _ = t_err.join();

        if let Ok(mut guard) = running.lock() {
            *guard = None;
        }

        let code = status.ok().and_then(|s| s.code()).unwrap_or(-1);
        let ok = code == 0;
        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!("构建结束 (exit code: {})", code),
        );
        send_status(
            &tx,
            &ctx,
            false,
            "build",
            if ok { "编译打包成功" } else { "编译失败" },
        );
        let _ = tx.send(IdeEvent::BuildFinished);
        ctx.request_repaint();
    });
}

/// 彻底结束设备上残留的调试外壳进程（先 SIGTERM 让 DEX/VirtualDisplay 优雅释放，超时后 SIGKILL 兜底，
/// 并清理已失效虚拟屏遗留的 autoplay_vd_live_*.png）
fn cleanup_remote_debug_autoplay(adb: &Path, serial: &str) {
    let script = r#"pkill -TERM -f '/data/local/tmp/autoplay/debug/autoplay' 2>/dev/null || true
i=0
while [ $i -lt 10 ]; do
  pgrep -f '/data/local/tmp/autoplay/debug/autoplay' >/dev/null 2>&1 || break
  sleep 0.05
  i=$((i+1))
done
pkill -KILL -f '/data/local/tmp/autoplay/debug/autoplay' 2>/dev/null || true
ACTIVE=$(cmd display get-displays 2>/dev/null || dumpsys display 2>/dev/null)
for f in /data/local/tmp/autoplay_vd_live_*.png /data/local/tmp/autoplay_vd_live_*.png.tmp; do
  [ -e "$f" ] || continue
  id=${f#/data/local/tmp/autoplay_vd_live_}
  id=${id%.tmp}
  id=${id%.png}
  echo "$ACTIVE" | grep -q "displayId $id," || rm -f "$f"
done"#;
    let _ = hidden_command(adb)
        .args(["-s", serial, "shell", script])
        .output();
}

pub fn stop_running_task(running: &RunningTaskHandle, tx: &Sender<IdeEvent>, ctx: &egui::Context) {
    let task = running.lock().ok().and_then(|mut g| g.take());
    if let Some(t) = task {
        send_log(
            tx,
            ctx,
            LogStream::System,
            format!("正在停止任务 ({}, PID={})...", t.kind, t.pid),
        );
        #[cfg(target_os = "windows")]
        {
            let _ = hidden_command("taskkill")
                .args(["/F", "/T", "/PID", &t.pid.to_string()])
                .output();
        }
        if let Some(serial) = t.serial {
            if let Ok(adb) = find_adb_path() {
                cleanup_remote_debug_autoplay(&adb, &serial);
            }
        }
        send_status(tx, ctx, false, &t.kind, "已手动停止");
    }
}

fn send_term(tx: &Sender<IdeEvent>, ctx: &egui::Context, stream: LogStream, text: impl Into<String>) {
    let _ = tx.send(IdeEvent::TerminalOutput(LogEntry {
        ts: now_hms(),
        stream,
        text: text.into(),
    }));
    ctx.request_repaint();
}

/// 在底部「终端」栏目中异步执行一条 PowerShell 命令并实时流式回显输出
pub fn spawn_terminal_command(
    cwd: PathBuf,
    command: String,
    term_pid: Arc<Mutex<Option<u32>>>,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    thread::spawn(move || {
        let mut cmd = hidden_command("powershell");
        // 将 adb/scrcpy 所在目录自动加入终端 PATH，方便直接敲 adb / scrcpy 命令
        if let Ok(adb_path) = find_adb_path() {
            if let Some(dir) = adb_path.parent() {
                let cur_path = std::env::var("PATH").unwrap_or_default();
                let merged = format!("{};{}", dir.display(), cur_path);
                cmd.env("PATH", merged);
            }
        }
        let wrapped = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; {}",
            command
        );
        cmd.current_dir(&cwd)
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &wrapped])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                send_term(&tx, &ctx, LogStream::Stderr, format!("启动终端命令失败: {}", e));
                let _ = tx.send(IdeEvent::TerminalDone(-1));
                ctx.request_repaint();
                return;
            }
        };

        if let Ok(mut g) = term_pid.lock() {
            *g = Some(child.id());
        }

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let tx_out = tx.clone();
        let ctx_out = ctx.clone();
        let t_out = thread::spawn(move || {
            if let Some(out) = stdout {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    send_term(&tx_out, &ctx_out, LogStream::Stdout, line);
                }
            }
        });

        let tx_err = tx.clone();
        let ctx_err = ctx.clone();
        let t_err = thread::spawn(move || {
            if let Some(err) = stderr {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    send_term(&tx_err, &ctx_err, LogStream::Stderr, line);
                }
            }
        });

        let code = child
            .wait()
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(-1);
        let _ = t_out.join();
        let _ = t_err.join();

        if let Ok(mut g) = term_pid.lock() {
            *g = None;
        }
        let _ = tx.send(IdeEvent::TerminalDone(code));
        ctx.request_repaint();
    });
}

pub fn stop_terminal_command(
    term_pid: &Arc<Mutex<Option<u32>>>,
    tx: &Sender<IdeEvent>,
    ctx: &egui::Context,
) {
    let pid = term_pid.lock().ok().and_then(|mut g| g.take());
    if let Some(pid) = pid {
        #[cfg(target_os = "windows")]
        {
            let _ = hidden_command("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .output();
        }
        send_term(tx, ctx, LogStream::System, format!("^C 已终止终端进程 (PID={})", pid));
        let _ = tx.send(IdeEvent::TerminalDone(-1));
        ctx.request_repaint();
    }
}
