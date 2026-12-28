use crate::core::project::ProjectContext;
use crate::core::runner::{IdeEvent, LogEntry, LogStream, RunningTaskHandle};
use crate::core::state::{
    exe_dir, hidden_command, now_hms, resolve_abi_dist_dir, resolve_ppocr_models_root,
    resolve_runtime_root, android_root, ide_root,
};
use eframe::egui;
use flate2::write::{DeflateEncoder, ZlibEncoder};
use flate2::Compression;
use image::{imageops::FilterType, ImageBuffer, Rgba};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;

pub const ALL_ABIS: &[(&str, &str)] = &[
    ("arm64-v8a", "真机 64 位 ARM（主流手机）"),
    ("armeabi-v7a", "真机 32 位 ARM（老旧机型）"),
    ("x86_64", "模拟器 64 位 x86_64"),
    ("x86", "模拟器 32 位 x86"),
];

pub struct PlatformSoSpec {
    pub file: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub needs_ncnn: bool,
}

pub const PLATFORM_SO_SPECS: &[PlatformSoSpec] = &[
    PlatformSoSpec {
        file: "libautoplay_sys.so",
        label: "系统与工具 (sys)",
        hint: "system.* / utils.Shell / LogI / LogE / Random",
        needs_ncnn: false,
    },
    PlatformSoSpec {
        file: "libautoplay_touch.so",
        label: "底层触控 (touch)",
        hint: "motion.*_uinput / motion.*_uhid",
        needs_ncnn: false,
    },
    PlatformSoSpec {
        file: "libautoplay_files.so",
        label: "文件操作 (files)",
        hint: "files.* 读写 / 复制 / MD5",
        needs_ncnn: false,
    },
    PlatformSoSpec {
        file: "libautoplay_images.so",
        label: "图像与找图 (images)",
        hint: "images.* H.264 视频流 / 找色 / 找图",
        needs_ncnn: false,
    },
    PlatformSoSpec {
        file: "libautoplay_https.so",
        label: "网络请求 (https)",
        hint: "https.Get / Post / PostMultipart",
        needs_ncnn: false,
    },
    PlatformSoSpec {
        file: "libautoplay_ppocr.so",
        label: "飞桨 OCR (ppocr)",
        hint: "ppocr.New(\"v5\"|\"v6\")（自动联动 libncnn.so）",
        needs_ncnn: true,
    },
    PlatformSoSpec {
        file: "libautoplay_yolo.so",
        label: "目标检测 (yolo)",
        hint: "yolo.New(\"v5\"|\"v8\")（自动联动 libncnn.so）",
        needs_ncnn: true,
    },
    PlatformSoSpec {
        file: "libncnn.so",
        label: "共享推理底座 (ncnn)",
        hint: "ppocr / yolo 共享 NCNN 运行库",
        needs_ncnn: false,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompileMode {
    /// 方案 3：Lua -> 符号混淆/字符串加密 C++20 -> 原生 ARM64/x86_64 ELF（零 LuaJIT 虚拟机）
    AotNative,
    /// 传统模式：LuaJIT 字节码 + 轻量外壳
    LuaJitBytecode,
}

#[derive(Debug, Clone)]
pub struct PackConfig {
    pub abis: Vec<String>,
    pub embed_deps: bool,
    pub selected_sos: BTreeSet<String>,
    pub include_ppocr_v5: bool,
    pub include_ppocr_v6: bool,
    pub compile_bytecode: bool,
    pub compile_mode: CompileMode,
    pub ollvm_obfuscate: bool,
    pub custom_clang_path: Option<PathBuf>,
    pub output_dir: PathBuf,
    pub binary_prefix: String,
}

#[derive(Debug, Clone)]
pub struct ApkPackConfig {
    pub app_name: String,
    pub package_name: String,
    pub icon_path: Option<PathBuf>,
    pub auto_run: bool,
    pub record_log: bool,
    pub show_floating_ball: bool,
    pub activation_waiting_text: String,
    pub abis: Vec<String>,
    pub selected_sos: BTreeSet<String>,
    pub include_ppocr_v5: bool,
    pub include_ppocr_v6: bool,
    pub compile_bytecode: bool,
    pub compile_mode: CompileMode,
    pub ollvm_obfuscate: bool,
    pub custom_clang_path: Option<PathBuf>,
    pub output_dir: PathBuf,
}

#[derive(Debug, Clone)]
pub enum PackRequest {
    Binary(PackConfig),
    Apk(ApkPackConfig),
}

#[derive(Debug, Clone, Default)]
pub struct DetectedModules {
    pub sos: BTreeSet<String>,
    pub ppocr_v5: bool,
    pub ppocr_v6: bool,
}

const APBK_MAGIC: &[u8; 8] = b"APBK0001";
const APBK_XOR_KEY: u8 = 0x5A;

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

pub fn detect_used_modules(project: Option<&ProjectContext>) -> DetectedModules {
    let mut det = DetectedModules::default();
    det.sos.insert("libautoplay_sys.so".to_string());

    let Some(proj) = project else {
        return det;
    };

    let mut all_code = String::new();
    for dir in [proj.scripts_dir(), proj.ui_dir()] {
        collect_lua_text(&dir, &mut all_code);
    }

    if all_code.contains("_uinput") || all_code.contains("_uhid") {
        det.sos.insert("libautoplay_touch.so".to_string());
    }
    if all_code.contains("files.") {
        det.sos.insert("libautoplay_files.so".to_string());
    }
    if all_code.contains("images.") {
        det.sos.insert("libautoplay_images.so".to_string());
    }
    if all_code.contains("https.") {
        det.sos.insert("libautoplay_https.so".to_string());
    }
    if all_code.contains("ppocr.") {
        det.sos.insert("libautoplay_ppocr.so".to_string());
        det.sos.insert("libautoplay_images.so".to_string());
        det.sos.insert("libncnn.so".to_string());
        if all_code.contains("\"v5\"") || all_code.contains("'v5'") {
            det.ppocr_v5 = true;
        }
        if all_code.contains("\"v6\"") || all_code.contains("'v6'") || !det.ppocr_v5 {
            det.ppocr_v6 = true;
        }
    }
    if all_code.contains("yolo.") {
        det.sos.insert("libautoplay_yolo.so".to_string());
        det.sos.insert("libautoplay_images.so".to_string());
        det.sos.insert("libncnn.so".to_string());
    }
    det
}

fn collect_lua_text(dir: &Path, out: &mut String) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for ent in entries.flatten() {
        let p = ent.path();
        if p.is_dir() {
            collect_lua_text(&p, out);
        } else if p
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("lua"))
            .unwrap_or(false)
        {
            if let Ok(txt) = fs::read_to_string(&p) {
                out.push_str(&txt);
                out.push('\n');
            }
        }
    }
}

pub fn resolve_dex_dir(repo_root: &Path) -> PathBuf {
    let rt = resolve_runtime_root(repo_root).join("dex");
    if rt.join("autoplay.dex").exists() {
        return rt;
    }
    android_root(repo_root).join("dist").join("dex")
}

fn find_luajit_host_exe(repo_root: &Path, abi: &str) -> Option<(PathBuf, PathBuf)> {
    let is_64 = abi == "arm64-v8a" || abi == "x86_64";
    let exe_name = if is_64 {
        "luajit-64.exe"
    } else {
        "luajit-32.exe"
    };
    let mut dirs = Vec::new();
    if let Some(ed) = exe_dir() {
        dirs.push(ed.join("tools").join("luajit-host"));
    }
    dirs.push(
        android_root(repo_root)
            .join("third_party")
            .join("luajit-prebuilt")
            .join("host"),
    );
    dirs.push(
        ide_root(repo_root)
            .join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("luajit-host"),
    );
    for d in dirs {
        let exe = d.join(exe_name);
        if exe.exists() {
            return Some((exe, d));
        }
    }
    None
}

fn compile_lua_to_bytecode(
    luajit_host: &Option<(PathBuf, PathBuf)>,
    src_lua: &Path,
) -> Option<Vec<u8>> {
    let (exe, host_dir) = luajit_host.as_ref()?;
    let tmp_out = std::env::temp_dir().join(format!(
        "autoplay_pack_{}_{}.luac",
        std::process::id(),
        crc32fast::hash(src_lua.to_string_lossy().as_bytes())
    ));
    let _ = fs::remove_file(&tmp_out);
    let lua_path = format!("{}\\?.lua;;", host_dir.display());
    let res = hidden_command(exe)
        .env("LUA_PATH", &lua_path)
        .current_dir(host_dir)
        .args(["-b"])
        .arg(src_lua)
        .arg(&tmp_out)
        .output();
    match res {
        Ok(o) if o.status.success() && tmp_out.exists() => {
            let bytes = fs::read(&tmp_out).ok();
            let _ = fs::remove_file(&tmp_out);
            bytes
        }
        _ => {
            let _ = fs::remove_file(&tmp_out);
            None
        }
    }
}

#[derive(Clone, Copy)]
struct BundleCrypto {
    magic: u64,
    seed: u64,
    m0: u64,
    m1: u64,
    k0: u64,
    k1: u64,
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn stream_xor_bytes(buf: &mut [u8], seed: u64) {
    let mut ks = splitmix64(seed);
    for (i, b) in buf.iter_mut().enumerate() {
        if (i & 7) == 0 && i > 0 {
            ks = splitmix64(ks ^ (i as u64));
        }
        *b ^= ((ks >> ((i & 7) * 8)) & 0xFF) as u8;
    }
}

impl BundleCrypto {
    fn random() -> Self {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0xCAFE_1234_5678_ABCD);
        let p = std::process::id() as u64;
        let s0 = splitmix64(t ^ p.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let magic = splitmix64(s0 ^ 0x1111_2222_3333_4444) | 0x0101_0101_0101_0101;
        let seed = splitmix64(s0 ^ 0x5555_6666_7777_8888) | 1;
        let m1 = splitmix64(s0 ^ 0x9999_AAAA_BBBB_CCCC);
        let k1 = splitmix64(s0 ^ 0xDDDD_EEEE_FFFF_1234);
        Self {
            magic,
            seed,
            m0: magic ^ m1,
            m1,
            k0: seed ^ k1,
            k1,
        }
    }
}

fn compress_and_stream_xor(raw: &[u8], seed: u64) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(raw)
        .map_err(|e| format!("zlib 写入失败: {}", e))?;
    let mut comp = encoder
        .finish()
        .map_err(|e| format!("zlib 完成失败: {}", e))?;
    stream_xor_bytes(&mut comp, seed);
    Ok(comp)
}

/// 抹除 ELF 节头表 (.shstrtab 与 Section Header Table)：
/// Linux/Android 内核及 Bionic linker 仅读取 Program Header (PT_LOAD/PT_DYNAMIC)，
/// 抹除 Section Header 零副作用且让 pyelftools / readelf -S / 静态节表分析直接失效。
fn strip_elf_section_headers(elf: &mut Vec<u8>) {
    if elf.len() < 64 || &elf[0..4] != b"\x7fELF" {
        return;
    }
    let ei_class = elf[4]; // 1 = ELF32, 2 = ELF64
    let mut max_end: usize = 0;

    if ei_class == 2 {
        // ELF64 (arm64-v8a / x86_64)
        let e_phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
        let e_phentsize = u16::from_le_bytes(elf[54..56].try_into().unwrap()) as usize;
        let e_phnum = u16::from_le_bytes(elf[56..58].try_into().unwrap()) as usize;
        max_end = max_end.max(e_phoff.saturating_add(e_phentsize.saturating_mul(e_phnum)));
        for i in 0..e_phnum {
            let ph = e_phoff.saturating_add(i * e_phentsize);
            if ph + 56 > elf.len() {
                return;
            }
            let p_offset = u64::from_le_bytes(elf[ph + 8..ph + 16].try_into().unwrap()) as usize;
            let p_filesz = u64::from_le_bytes(elf[ph + 32..ph + 40].try_into().unwrap()) as usize;
            if p_filesz > 0 {
                max_end = max_end.max(p_offset.saturating_add(p_filesz));
            }
        }
        // 清零 e_shoff (40..48), e_shentsize (58..60), e_shnum (60..62), e_shstrndx (62..64)
        elf[40..48].fill(0);
        elf[58..64].fill(0);
    } else if ei_class == 1 {
        // ELF32 (armeabi-v7a / x86)
        let e_phoff = u32::from_le_bytes(elf[28..32].try_into().unwrap()) as usize;
        let e_phentsize = u16::from_le_bytes(elf[42..44].try_into().unwrap()) as usize;
        let e_phnum = u16::from_le_bytes(elf[44..46].try_into().unwrap()) as usize;
        max_end = max_end.max(e_phoff.saturating_add(e_phentsize.saturating_mul(e_phnum)));
        for i in 0..e_phnum {
            let ph = e_phoff.saturating_add(i * e_phentsize);
            if ph + 32 > elf.len() {
                return;
            }
            let p_offset = u32::from_le_bytes(elf[ph + 4..ph + 8].try_into().unwrap()) as usize;
            let p_filesz = u32::from_le_bytes(elf[ph + 16..ph + 20].try_into().unwrap()) as usize;
            if p_filesz > 0 {
                max_end = max_end.max(p_offset.saturating_add(p_filesz));
            }
        }
        // 清零 e_shoff (32..36), e_shentsize (46..48), e_shnum (48..50), e_shstrndx (50..52)
        elf[32..36].fill(0);
        elf[46..52].fill(0);
    } else {
        return;
    }

    if max_end > 64 && max_end < elf.len() {
        let aligned = ((max_end + 15) & !15).min(elf.len());
        elf.truncate(aligned);
    }
}

fn compress_and_xor(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(raw)
        .map_err(|e| format!("zlib 写入失败: {}", e))?;
    let mut comp = encoder
        .finish()
        .map_err(|e| format!("zlib 完成失败: {}", e))?;
    for b in &mut comp {
        *b ^= APBK_XOR_KEY;
    }
    Ok(comp)
}

fn strip_existing_apbk(mut base: Vec<u8>) -> Vec<u8> {
    if base.len() >= 32 {
        let f = &base[base.len() - 32..];
        if &f[0..8] == APBK_MAGIC {
            let start_off = u64::from_le_bytes(f[8..16].try_into().unwrap_or([0; 8])) as usize;
            if start_off > 0 && start_off < base.len() {
                base.truncate(start_off);
            }
        }
    }
    base
}

struct PendingEntry {
    rel_path: String,
    mode_octal: u32,
    raw: Vec<u8>,
}

fn collect_dir_entries(
    base_dir: &Path,
    remote_prefix: &str,
    luajit_host: &Option<(PathBuf, PathBuf)>,
    compile_bc: bool,
    out: &mut Vec<PendingEntry>,
) -> Result<(), String> {
    if !base_dir.exists() || !base_dir.is_dir() {
        return Ok(());
    }
    let mut stack = vec![(base_dir.to_path_buf(), remote_prefix.to_string())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("读取目录 {} 失败: {}", dir.display(), e))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for ent in entries {
            let p = ent.path();
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", prefix, name)
            };
            if p.is_dir() {
                stack.push((p, rel));
            } else if p.is_file() {
                let is_lua = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("lua"))
                    .unwrap_or(false);
                let raw = if compile_bc && is_lua {
                    if let Some(bc) = compile_lua_to_bytecode(luajit_host, &p) {
                        bc
                    } else {
                        fs::read(&p).map_err(|e| format!("读取 {} 失败: {}", p.display(), e))?
                    }
                } else {
                    fs::read(&p).map_err(|e| format!("读取 {} 失败: {}", p.display(), e))?
                };
                out.push(PendingEntry {
                    rel_path: rel.clone(),
                    mode_octal: 0o644,
                    raw: raw.clone(),
                });
                // 若为 .rc 资源包容器，自动将其内部全部资源平铺释放到同级目录（./res/<entry>），便于脚本直接读取
                let is_rc = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("rc"))
                    .unwrap_or(false);
                if is_rc && crate::core::rc_archive::is_zip_bytes(&raw) {
                    if let Ok(arc) = crate::core::rc_archive::RcArchive::from_zip_bytes(&raw) {
                        for rc_ent in arc.entries {
                            let unpacked_rel = if prefix.is_empty() {
                                rc_ent.name
                            } else {
                                format!("{}/{}", prefix, rc_ent.name)
                            };
                            out.push(PendingEntry {
                                rel_path: unpacked_rel,
                                mode_octal: 0o644,
                                raw: rc_ent.data,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn sanitize_binary_prefix(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else if c.is_whitespace() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == '_' || c == '-');
    if trimmed.is_empty() {
        "autoplay_app".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn validate_package_name(pkg: &str) -> Result<(), String> {
    let p = pkg.trim();
    if p.is_empty() {
        return Err("应用包名不能为空".to_string());
    }
    let parts: Vec<&str> = p.split('.').collect();
    if parts.len() < 2 {
        return Err("应用包名至少包含两段，例如 com.autoplay.demo".to_string());
    }
    for seg in parts {
        if seg.is_empty() {
            return Err("应用包名不能包含连续点号或首尾点号".to_string());
        }
        let mut chars = seg.chars();
        let first = chars.next().unwrap();
        if !first.is_ascii_alphabetic() {
            return Err(format!("包名分段 \"{}\" 必须以英文字母开头", seg));
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("包名分段 \"{}\" 仅支持英文字母、数字和下划线", seg));
        }
    }
    Ok(())
}

pub fn find_ndk_clang(custom: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = custom {
        if !p.as_os_str().is_empty() && p.exists() && p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(ed) = exe_dir() {
        candidates.push(ed.join("tools").join("ndk-clang").join("bin").join("clang++.exe"));
    }
    for var in ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"] {
        if let Ok(ndk) = std::env::var(var) {
            candidates.push(
                PathBuf::from(ndk)
                    .join("toolchains")
                    .join("llvm")
                    .join("prebuilt")
                    .join("windows-x86_64")
                    .join("bin")
                    .join("clang++.exe"),
            );
        }
    }
    for sdk_var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Ok(sdk) = std::env::var(sdk_var) {
            let ndk_root = PathBuf::from(sdk).join("ndk");
            if let Ok(rd) = fs::read_dir(&ndk_root) {
                let mut vers: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
                vers.sort();
                vers.reverse();
                for v in vers {
                    candidates.push(
                        v.join("toolchains")
                            .join("llvm")
                            .join("prebuilt")
                            .join("windows-x86_64")
                            .join("bin")
                            .join("clang++.exe"),
                    );
                }
            }
        }
    }
    candidates.into_iter().find(|p| p.exists() && p.is_file())
}

fn resolve_aot_runtime_dir(repo_root: &Path) -> Option<PathBuf> {
    let mut dirs = vec![
        resolve_runtime_root(repo_root).join("aot-runtime"),
        android_root(repo_root).join("runtime").join("aot-runtime"),
    ];
    if let Some(ed) = exe_dir() {
        dirs.insert(0, ed.join("runtime").join("aot-runtime"));
    }
    dirs.into_iter()
        .find(|d| d.join("ap_aot_runtime.hpp").exists() && d.join("bundle_extractor.cpp").exists())
}

fn abi_to_clang_target(abi: &str) -> Result<&'static str, String> {
    match abi {
        "arm64-v8a" => Ok("aarch64-linux-android24"),
        "armeabi-v7a" => Ok("armv7a-linux-androideabi24"),
        "x86_64" => Ok("x86_64-linux-android24"),
        "x86" => Ok("i686-linux-android24"),
        other => Err(format!("不支持的 Android ABI: {}", other)),
    }
}

fn clang_supports_ollvm_fla(clang: &Path, target: &str, tmp_dir: &Path) -> bool {
    let probe_src = tmp_dir.join("_ollvm_probe.cpp");
    let probe_obj = tmp_dir.join("_ollvm_probe.o");
    if fs::write(&probe_src, b"int _ap_ollvm_probe(int x){return x+1;}\n").is_err() {
        return false;
    }
    let mut cmd = hidden_command(clang);
    if let Some(tc_root) = clang.parent().and_then(|p| p.parent()) {
        let sysroot = tc_root.join("sysroot");
        if sysroot.exists() {
            cmd.arg(format!("--sysroot={}", sysroot.display()));
        }
    }
    let ok = cmd
        .arg(format!("--target={}", target))
        .args(["-c", "-mllvm", "-fla", "-mllvm", "-bcf", "-mllvm", "-sub"])
        .arg(&probe_src)
        .arg("-o")
        .arg(&probe_obj)
        .output()
        .map(|o| o.status.success() && probe_obj.exists())
        .unwrap_or(false);
    let _ = fs::remove_file(&probe_src);
    let _ = fs::remove_file(&probe_obj);
    ok
}

fn compile_aot_native_elf(
    repo_root: &Path,
    project: Option<&ProjectContext>,
    fallback_entry: &Path,
    abi: &str,
    dynamic_libcxx: bool,
    ollvm_obfuscate: bool,
    custom_clang: Option<&Path>,
    bundle_crypto: BundleCrypto,
) -> Result<(Vec<u8>, usize), String> {
    let clang = find_ndk_clang(custom_clang).ok_or_else(|| {
        "未找到 Android NDK Clang++ 编译器（请设置 ANDROID_NDK_HOME 或在打包界面指定 clang++.exe 路径）".to_string()
    })?;
    let aot_rt = resolve_aot_runtime_dir(repo_root).ok_or_else(|| {
        "缺少零虚拟机 AOT 运行时目录 (runtime/aot-runtime/ap_aot_runtime.hpp)".to_string()
    })?;
    let target = abi_to_clang_target(abi)?;

    let (entry_lua, search_dirs) = if let Some(proj) = project {
        let entry = proj.scripts_dir().join(proj.manifest.language.entry_file());
        if !entry.exists() {
            return Err(format!("未找到入口脚本: {}", entry.display()));
        }
        (entry, vec![proj.scripts_dir(), proj.ui_dir()])
    } else {
        let parent = fallback_entry
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        (fallback_entry.to_path_buf(), vec![parent])
    };

    let (cpp_src, lua_mod_count) = crate::core::lua_aot::transpile_lua_project_to_cpp(
        &entry_lua,
        &search_dirs,
        &crate::core::lua_aot::AotCompileOptions {
            abi: abi.to_string(),
            obfuscate_symbols: true,
            encrypt_strings: true,
            flatten_cfg: ollvm_obfuscate,
        },
    )?;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir().join(format!(
        "autoplay_aot_{}_{}_{}",
        std::process::id(),
        abi,
        ts
    ));
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建临时编译目录失败: {}", e))?;

    let cpp_path = tmp_dir.join("user_aot.cpp");
    let out_elf = tmp_dir.join(format!("app_{}", abi));
    fs::write(&cpp_path, cpp_src.as_bytes()).map_err(|e| format!("写入生成 C++ 失败: {}", e))?;

    let mut cmd = hidden_command(&clang);
    if let Some(tc_root) = clang.parent().and_then(|p| p.parent()) {
        let sysroot = tc_root.join("sysroot");
        if sysroot.exists() {
            cmd.arg(format!("--sysroot={}", sysroot.display()));
        }
    }
    cmd.arg(format!("--target={}", target))
        .args([
            "-std=c++20",
            "-Oz",
            "-fno-rtti",
            "-fvisibility=hidden",
            "-ffunction-sections",
            "-fdata-sections",
            "-Wl,--gc-sections",
            "-Wl,--icf=all",
            "-s",
        ]);
    if dynamic_libcxx {
        // 热更新薄包模式：拆出 libc++_shared.so 动态链接，ELF 体积从 ~760KB 降至 ~200KB
        // 将运行目录 runtime/<abi>/ 加入链接搜索路径，确保精简便携版 NDK 也能找到 libc++_shared.so
        let abi_dist = resolve_abi_dist_dir(repo_root, abi);
        if abi_dist.exists() {
            cmd.arg(format!("-L{}", abi_dist.display()));
        }
        // 通过 DT_RUNPATH 自动查找设备 /data/local/tmp/autoplay 或同级目录下的 libc++_shared.so
        cmd.arg("-Wl,-rpath,/data/local/tmp/autoplay:/data/local/tmp/autoplay/libs:$ORIGIN");
    } else {
        // 单文件全量 / APK 模式：静态裁剪链接 libc++（零外部依赖启动，且体积比整份 libc++_shared.so 更小）
        cmd.arg("-static-libstdc++");
    }
    if ollvm_obfuscate && clang_supports_ollvm_fla(&clang, target, &tmp_dir) {
        cmd.args(["-mllvm", "-fla", "-mllvm", "-bcf", "-mllvm", "-sub"]);
    }
    cmd.arg(format!("-DAP_BN_M0=0x{:016x}ULL", bundle_crypto.m0))
        .arg(format!("-DAP_BN_M1=0x{:016x}ULL", bundle_crypto.m1))
        .arg(format!("-DAP_BN_K0=0x{:016x}ULL", bundle_crypto.k0))
        .arg(format!("-DAP_BN_K1=0x{:016x}ULL", bundle_crypto.k1))
        .arg("-I")
        .arg(&aot_rt)
        .arg(&cpp_path)
        .arg(aot_rt.join("bundle_extractor.cpp"))
        .arg("-o")
        .arg(&out_elf)
        .args(["-lz", "-ldl", "-lm"]);

    let output = cmd.output();
    let res = match output {
        Ok(o) if o.status.success() && out_elf.exists() => {
            fs::read(&out_elf)
                .map(|mut b| {
                    // 抹除 ELF 节头表与 .shstrtab，阻断 pyelftools/readelf 静态分析
                    strip_elf_section_headers(&mut b);
                    b
                })
                .map_err(|e| format!("读取编译产物失败: {}", e))
        }
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            Err(format!("Clang++ 交叉编译 {} 失败:\n{}", abi, stderr))
        }
        Err(e) => Err(format!("启动 Clang++ 失败 ({}): {}", clang.display(), e)),
    };

    let _ = fs::remove_dir_all(&tmp_dir);
    res.map(|bytes| (bytes, lua_mod_count))
}

fn collect_non_lua_dir_entries(
    base_dir: &Path,
    remote_prefix: &str,
    default_mode: u32,
    out: &mut Vec<PendingEntry>,
) -> Result<usize, String> {
    if !base_dir.exists() || !base_dir.is_dir() {
        return Ok(0);
    }
    let before = out.len();
    let mut stack = vec![(base_dir.to_path_buf(), remote_prefix.to_string())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("读取目录 {} 失败: {}", dir.display(), e))?
            .flatten()
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for ent in entries {
            let p = ent.path();
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", prefix, name)
            };
            if p.is_dir() {
                stack.push((p, rel));
            } else if p.is_file() {
                let is_lua = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("lua"))
                    .unwrap_or(false);
                if is_lua {
                    continue;
                }
                let raw = fs::read(&p).map_err(|e| format!("读取 {} 失败: {}", p.display(), e))?;
                let is_so = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("so"))
                    .unwrap_or(false);
                out.push(PendingEntry {
                    rel_path: rel,
                    mode_octal: if is_so { 0o755 } else { default_mode },
                    raw: raw.clone(),
                });
                // 若为 .rc 资源包容器，自动将其内部全部资源平铺释放到同级目录（./res/<entry>）
                let is_rc = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("rc"))
                    .unwrap_or(false);
                if is_rc && crate::core::rc_archive::is_zip_bytes(&raw) {
                    if let Ok(arc) = crate::core::rc_archive::RcArchive::from_zip_bytes(&raw) {
                        for rc_ent in arc.entries {
                            let unpacked_rel = if prefix.is_empty() {
                                rc_ent.name
                            } else {
                                format!("{}/{}", prefix, rc_ent.name)
                            };
                            out.push(PendingEntry {
                                rel_path: unpacked_rel,
                                mode_octal: 0o644,
                                raw: rc_ent.data,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(out.len() - before)
}

/// 收集项目 动态库/<abi>/ 及 动态库/ 根目录下直放的用户 .so
fn collect_user_libs_entries(
    proj: &ProjectContext,
    abi: &str,
    out: &mut Vec<PendingEntry>,
) -> Result<usize, String> {
    let mut cnt = 0usize;
    let libs_root = proj.libs_dir();
    cnt += collect_non_lua_dir_entries(&libs_root.join(abi), "libs", 0o755, out)?;
    // 兼容用户直接把 .so 放在 动态库/ 根目录的情况
    if let Ok(rd) = fs::read_dir(&libs_root) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("so"))
                    .unwrap_or(false)
            {
                let name = ent.file_name().to_string_lossy().to_string();
                let rel = format!("libs/{}", name);
                if !out.iter().any(|e| e.rel_path == rel) {
                    let raw = fs::read(&p).map_err(|e| format!("读取 {} 失败: {}", p.display(), e))?;
                    out.push(PendingEntry {
                        rel_path: rel,
                        mode_octal: 0o755,
                        raw,
                    });
                    cnt += 1;
                }
            }
        }
    }
    Ok(cnt)
}

/// 为指定 ABI 组装单文件二进制（支持方案 3 零虚拟机原生 AOT / LuaJIT 字节码；内嵌 DEX/APK/so + 项目 资源/界面/动态库）
#[allow(clippy::too_many_arguments)]
fn build_single_abi_binary(
    repo_root: &Path,
    project: Option<&ProjectContext>,
    fallback_entry: &Path,
    abi: &str,
    embed_deps: bool,
    selected_sos: &BTreeSet<String>,
    include_ppocr_v5: bool,
    include_ppocr_v6: bool,
    compile_bytecode: bool,
    compile_mode: CompileMode,
    ollvm_obfuscate: bool,
    custom_clang: Option<&Path>,
) -> Result<(Vec<u8>, usize, String), String> {
    let abi_dir = resolve_abi_dist_dir(repo_root, abi);

    let bundle_crypto = BundleCrypto::random();
    let (base_elf, mode_tag) = match compile_mode {
        CompileMode::AotNative => {
            // 不勾选「嵌入依赖文件」（热更新薄包）时自动拆出 libc++_shared.so 动态链接；
            // 勾选「嵌入依赖文件」时使用 -Oz 静态裁剪链接保证新机零依赖启动且总包更小
            let dynamic_libcxx = !embed_deps;
            let (elf, mod_cnt) = compile_aot_native_elf(
                repo_root,
                project,
                fallback_entry,
                abi,
                dynamic_libcxx,
                ollvm_obfuscate,
                custom_clang,
                bundle_crypto,
            )?;
            let link_tag = if dynamic_libcxx {
                "动态libc++"
            } else {
                "静态裁剪"
            };
            let tag = if ollvm_obfuscate {
                format!("多态VMP+无节表|{} ({}模块)", link_tag, mod_cnt)
            } else {
                format!("零VM原生AOT|{} ({}模块)", link_tag, mod_cnt)
            };
            (elf, tag)
        }
        CompileMode::LuaJitBytecode => {
            let base_shell_path = abi_dir.join("autoplay");
            if !base_shell_path.exists() {
                return Err(format!("缺少基础壳文件: {}", base_shell_path.display()));
            }
            let elf = strip_existing_apbk(
                fs::read(&base_shell_path).map_err(|e| format!("读取基础壳失败: {}", e))?,
            );
            let tag = if compile_bytecode {
                "LuaJIT字节码".to_string()
            } else {
                "压缩混淆源码".to_string()
            };
            (elf, tag)
        }
    };

    let luajit_host = if compile_mode == CompileMode::LuaJitBytecode && compile_bytecode {
        find_luajit_host_exe(repo_root, abi)
    } else {
        None
    };

    let mut entries: Vec<PendingEntry> = Vec::new();

    if embed_deps {
        let dex_dir = resolve_dex_dir(repo_root);
        let dex_path = dex_dir.join("autoplay.dex");
        let apk_path = dex_dir.join("autoplay-uihost.apk");
        if !dex_path.exists() {
            return Err(format!("未找到 autoplay.dex: {}", dex_path.display()));
        }
        entries.push(PendingEntry {
            rel_path: "autoplay.dex".to_string(),
            mode_octal: 0o444,
            raw: fs::read(&dex_path).map_err(|e| format!("读取 DEX 失败: {}", e))?,
        });
        if apk_path.exists() {
            entries.push(PendingEntry {
                rel_path: "autoplay-uihost.apk".to_string(),
                mode_octal: 0o644,
                raw: fs::read(&apk_path).map_err(|e| format!("读取 UIHost APK 失败: {}", e))?,
            });
        }

        let core_so_path = abi_dir.join("libautoplay.so");
        if !core_so_path.exists() {
            return Err(format!("缺少核心后端库: {}", core_so_path.display()));
        }
        entries.push(PendingEntry {
            rel_path: "libautoplay.so".to_string(),
            mode_octal: 0o755,
            raw: fs::read(&core_so_path).map_err(|e| format!("读取 libautoplay.so 失败: {}", e))?,
        });

        let mut sos = selected_sos.clone();
        sos.remove("libautoplay.so");
        if sos.contains("libautoplay_ppocr.so") || sos.contains("libautoplay_yolo.so") {
            sos.insert("libncnn.so".to_string());
        }
        for so_name in &sos {
            let sp = abi_dir.join(so_name);
            if !sp.exists() {
                return Err(format!("缺少动态库: {}", sp.display()));
            }
            entries.push(PendingEntry {
                rel_path: so_name.clone(),
                mode_octal: 0o755,
                raw: fs::read(&sp).map_err(|e| format!("读取 {} 失败: {}", so_name, e))?,
            });
        }

        let ppocr_root = resolve_ppocr_models_root(repo_root);
        if include_ppocr_v5 {
            let _ = collect_dir_entries(&ppocr_root.join("v5"), "ppocr/v5", &None, false, &mut entries);
        }
        if include_ppocr_v6 {
            let _ = collect_dir_entries(&ppocr_root.join("v6"), "ppocr/v6", &None, false, &mut entries);
        }
    }

    let entry_rel;
    if let Some(proj) = project {
        match compile_mode {
            CompileMode::AotNative => {
                // 零虚拟机模式：绝不内嵌任何 .lua 源码/字节码，仅内嵌项目 界面/(.ui) + 资源/(含 .rc 自动解包) + 动态库/(.so)
                let _ = collect_non_lua_dir_entries(&proj.ui_dir(), "ui", 0o644, &mut entries)?;
                let _ = collect_non_lua_dir_entries(&proj.resources_dir(), "res", 0o644, &mut entries)?;
                if embed_deps {
                    let _ = collect_user_libs_entries(proj, abi, &mut entries)?;
                }
                entry_rel = "<aot_native>".to_string();
            }
            CompileMode::LuaJitBytecode => {
                collect_dir_entries(
                    &proj.scripts_dir(),
                    "scripts",
                    &luajit_host,
                    compile_bytecode,
                    &mut entries,
                )?;
                let _ = collect_dir_entries(&proj.ui_dir(), "ui", &luajit_host, compile_bytecode, &mut entries);
                let _ = collect_dir_entries(&proj.resources_dir(), "res", &None, false, &mut entries);
                if embed_deps {
                    let _ = collect_user_libs_entries(proj, abi, &mut entries)?;
                }
                entry_rel = format!("scripts/{}", proj.manifest.language.entry_file());
            }
        }
    } else if compile_mode == CompileMode::AotNative {
        entry_rel = "<aot_native>".to_string();
    } else {
        let raw = if compile_bytecode {
            compile_lua_to_bytecode(&luajit_host, fallback_entry)
                .or_else(|| fs::read(fallback_entry).ok())
        } else {
            fs::read(fallback_entry).ok()
        }
        .ok_or_else(|| format!("无法读取入口脚本: {}", fallback_entry.display()))?;
        entries.push(PendingEntry {
            rel_path: "scripts/main.lua".to_string(),
            mode_octal: 0o644,
            raw,
        });
        entry_rel = "scripts/main.lua".to_string();
    }

    // 零虚拟机精简模式且没有任何资源/依赖时，直接返回纯 ELF
    if entries.is_empty() {
        return Ok((base_elf, 0, mode_tag));
    }

    let mut out_buf = base_elf;
    let bundle_start_off = out_buf.len() as u64;

    if compile_mode == CompileMode::AotNative {
        // 新一代随机二进制隐蔽封装：无 APBK0001 明文魔数、无 0x5A 固定异或、无 APBK_MANIFEST 文本
        let mut bin_manifest: Vec<u8> = Vec::new();
        bin_manifest.extend_from_slice(&(entries.len() as u32).to_le_bytes());

        let mut rel_offset = 0u64;
        for ent in &entries {
            let crc = crc32fast::hash(&ent.raw);
            let ent_seed = bundle_crypto.seed
                ^ rel_offset.wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ (ent.raw.len() as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let comp = compress_and_stream_xor(&ent.raw, ent_seed)?;
            let path_bytes = ent.rel_path.as_bytes();
            bin_manifest.extend_from_slice(&rel_offset.to_le_bytes());
            bin_manifest.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            bin_manifest.extend_from_slice(&(ent.raw.len() as u32).to_le_bytes());
            bin_manifest.extend_from_slice(&ent.mode_octal.to_le_bytes());
            bin_manifest.extend_from_slice(&crc.to_le_bytes());
            bin_manifest.extend_from_slice(&(path_bytes.len() as u16).to_le_bytes());
            bin_manifest.extend_from_slice(path_bytes);

            out_buf.extend_from_slice(&comp);
            rel_offset += comp.len() as u64;
        }

        let manifest_off = out_buf.len() as u64;
        let man_seed = bundle_crypto.seed
            ^ manifest_off.wrapping_mul(0x94d0_49bb_1331_11eb)
            ^ (bin_manifest.len() as u64);
        let comp_manifest = compress_and_stream_xor(&bin_manifest, man_seed)?;
        out_buf.extend_from_slice(&comp_manifest);

        let mut footer = [0u8; 32];
        footer[0..8].copy_from_slice(&bundle_crypto.magic.to_le_bytes());
        footer[8..16].copy_from_slice(&bundle_start_off.to_le_bytes());
        footer[16..24].copy_from_slice(&manifest_off.to_le_bytes());
        footer[24..28].copy_from_slice(&(comp_manifest.len() as u32).to_le_bytes());
        footer[28..32].copy_from_slice(&(bin_manifest.len() as u32).to_le_bytes());
        stream_xor_bytes(&mut footer, bundle_crypto.seed ^ 0xd1b5_4a32_d192_ed03);
        out_buf.extend_from_slice(&footer);
    } else {
        // 兼容旧版 LuaJIT 外壳的 APBK0001 格式
        let mut manifest = String::new();
        manifest.push_str("APBK_MANIFEST 1\n");
        manifest.push_str(&format!("ABI {}\n", abi));
        manifest.push_str(&format!("ENTRY {}\n", entry_rel));

        let mut rel_offset = 0u64;
        for ent in &entries {
            let crc = crc32fast::hash(&ent.raw);
            let comp = compress_and_xor(&ent.raw)?;
            manifest.push_str(&format!(
                "FILE {} {} {} {:o} {:08x} {}\n",
                rel_offset,
                comp.len(),
                ent.raw.len(),
                ent.mode_octal,
                crc,
                ent.rel_path
            ));
            out_buf.extend_from_slice(&comp);
            rel_offset += comp.len() as u64;
        }

        let manifest_bytes = manifest.as_bytes();
        let comp_manifest = compress_and_xor(manifest_bytes)?;
        let manifest_off = out_buf.len() as u64;
        out_buf.extend_from_slice(&comp_manifest);

        out_buf.extend_from_slice(APBK_MAGIC);
        out_buf.extend_from_slice(&bundle_start_off.to_le_bytes());
        out_buf.extend_from_slice(&manifest_off.to_le_bytes());
        out_buf.extend_from_slice(&(comp_manifest.len() as u32).to_le_bytes());
        out_buf.extend_from_slice(&(manifest_bytes.len() as u32).to_le_bytes());
    }

    Ok((out_buf, entries.len(), mode_tag))
}

// ==================== 1. 二进制打包（完整内嵌 / 精简热更新） ====================

pub fn spawn_pack_single_file(
    repo_root: PathBuf,
    project: Option<ProjectContext>,
    fallback_entry: PathBuf,
    config: PackConfig,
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

    send_status(
        &tx,
        &ctx,
        true,
        "build",
        if config.embed_deps {
            "正在打包完整单文件二进制..."
        } else {
            "正在打包精简热更新二进制..."
        },
    );

    thread::spawn(move || {
        if let Err(e) = fs::create_dir_all(&config.output_dir) {
            send_log(
                &tx,
                &ctx,
                LogStream::Stderr,
                format!("创建输出目录失败 ({}): {}", config.output_dir.display(), e),
            );
            send_status(&tx, &ctx, false, "build", "打包失败");
            return;
        }

        let prefix = sanitize_binary_prefix(&config.binary_prefix);
        let mode_label = if config.embed_deps {
            "完整自解压模式（内嵌 DEX + UIHost APK + 平台 .so + 项目资源/界面/动态库）"
        } else {
            "精简热更新模式（不含平台 DEX/APK/.so，复用设备 /data/local/tmp/autoplay/ 依赖）"
        };
        let compile_label = match config.compile_mode {
            CompileMode::AotNative => {
                if config.ollvm_obfuscate {
                    "零虚拟机原生 AOT + OLLVM 混淆"
                } else {
                    "零虚拟机原生 AOT（符号混淆 + 字符串加密）"
                }
            }
            CompileMode::LuaJitBytecode => "LuaJIT 字节码外壳",
        };
        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!(
                "开始二进制打包 | 编译: {} | 架构: [{}] | {}",
                compile_label,
                config.abis.join(", "),
                mode_label
            ),
        );

        let mut ok_count = 0usize;
        let mut fail_count = 0usize;

        for abi in &config.abis {
            let t0 = std::time::Instant::now();
            match build_single_abi_binary(
                &repo_root,
                project.as_ref(),
                &fallback_entry,
                abi,
                config.embed_deps,
                &config.selected_sos,
                config.include_ppocr_v5,
                config.include_ppocr_v6,
                config.compile_bytecode,
                config.compile_mode,
                config.ollvm_obfuscate,
                config.custom_clang_path.as_deref(),
            ) {
                Ok((bytes, file_cnt, bc_tag)) => {
                    let suffix = if config.embed_deps { "" } else { "_hotfix" };
                    let out_file = config.output_dir.join(format!("{}_{}{}", prefix, abi, suffix));
                    match fs::write(&out_file, &bytes) {
                        Ok(_) => {
                            ok_count += 1;
                            let mb = bytes.len() as f64 / (1024.0 * 1024.0);
                            send_log(
                                &tx,
                                &ctx,
                                LogStream::Stdout,
                                format!(
                                    "[{}] 打包成功 -> {} ({:.2} MB | 内嵌 {} 文件 | {} | {:.2}s)",
                                    abi,
                                    out_file.display(),
                                    mb,
                                    file_cnt,
                                    bc_tag,
                                    t0.elapsed().as_secs_f32()
                                ),
                            );
                        }
                        Err(e) => {
                            fail_count += 1;
                            send_log(
                                &tx,
                                &ctx,
                                LogStream::Stderr,
                                format!("[{}] 写入产物失败: {}", abi, e),
                            );
                        }
                    }
                }
                Err(e) => {
                    fail_count += 1;
                    send_log(&tx, &ctx, LogStream::Stderr, format!("[{}] {}", abi, e));
                }
            }
        }

        if ok_count > 0 && fail_count == 0 {
            send_log(
                &tx,
                &ctx,
                LogStream::System,
                format!(
                    "二进制打包完成！共生成 {} 个产物，已保存至: {}",
                    ok_count,
                    config.output_dir.display()
                ),
            );
            let _ = tx.send(IdeEvent::BuildFinished);
            send_status(&tx, &ctx, false, "build", format!("打包完成 ({} 架构)", ok_count));
        } else {
            send_log(
                &tx,
                &ctx,
                LogStream::Stderr,
                format!("打包结束：成功 {} 个，失败 {} 个", ok_count, fail_count),
            );
            send_status(&tx, &ctx, false, "build", "打包存在失败");
        }
    });
}

// ==================== 2. APK 打包（支持自定义应用名/包名/图标/行为开关） ====================

fn find_portable_java(repo_root: &Path) -> PathBuf {
    let mut cands = Vec::new();
    if let Some(ed) = exe_dir() {
        cands.push(ed.join("tools").join("jre").join("bin").join("java.exe"));
    }
    cands.push(
        ide_root(repo_root)
            .join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("jre")
            .join("bin")
            .join("java.exe"),
    );
    for c in cands {
        if c.exists() && c.is_file() {
            return c;
        }
    }
    PathBuf::from("java")
}

struct ApkTools {
    aapt2: PathBuf,
    zipalign: PathBuf,
    apksigner_jar: PathBuf,
    android_res_jar: PathBuf,
    template_dex: PathBuf,
    keystore: PathBuf,
}

fn find_apk_tools(repo_root: &Path) -> Result<ApkTools, String> {
    let mut tool_dirs: Vec<PathBuf> = Vec::new();
    if let Some(ed) = exe_dir() {
        tool_dirs.push(ed.join("tools").join("apk-tools"));
    }
    tool_dirs.push(ide_root(repo_root).join("dist").join("AutoPlay-IDE").join("tools").join("apk-tools"));

    // 1. 优先从便携目录 tools/apk-tools 查找（真正开箱即用）
    for d in &tool_dirs {
        let aapt2 = d.join("aapt2.exe");
        let zipalign = d.join("zipalign.exe");
        let apksigner_jar = d.join("apksigner.jar");
        let android_res_jar = d.join("android-res.jar");
        let template_dex = d.join("classes.dex");
        let keystore = d.join("autoplay-release.keystore");
        if aapt2.exists()
            && zipalign.exists()
            && apksigner_jar.exists()
            && android_res_jar.exists()
            && template_dex.exists()
            && keystore.exists()
        {
            return Ok(ApkTools {
                aapt2,
                zipalign,
                apksigner_jar,
                android_res_jar,
                template_dex,
                keystore,
            });
        }
    }

    // 2. 回退本机 Android SDK + dist/app-apk
    let app_apk_dir = android_root(repo_root).join("dist").join("app-apk");
    let template_dex = app_apk_dir.join("classes.dex");
    let android_res_jar = app_apk_dir.join("android-res.jar");
    let keystore = app_apk_dir.join("autoplay-release.keystore");

    let mut sdk_candidates: Vec<PathBuf> = Vec::new();
    if let Ok(h) = std::env::var("ANDROID_HOME") {
        sdk_candidates.push(PathBuf::from(h));
    }
    if let Ok(h) = std::env::var("ANDROID_SDK_ROOT") {
        sdk_candidates.push(PathBuf::from(h));
    }
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        sdk_candidates.push(PathBuf::from(la).join("Android").join("Sdk"));
    }

    for sdk in sdk_candidates {
        let bt_root = sdk.join("build-tools");
        if let Ok(entries) = fs::read_dir(&bt_root) {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            dirs.reverse();
            for bt in dirs {
                let aapt2 = bt.join("aapt2.exe");
                let zipalign = bt.join("zipalign.exe");
                let apksigner_jar = bt.join("lib").join("apksigner.jar");
                if aapt2.exists() && zipalign.exists() && apksigner_jar.exists() {
                    if !template_dex.exists() || !android_res_jar.exists() || !keystore.exists() {
                        return Err(format!(
                            "缺少 APK 宿主模板 ({})，请先运行 tools/build_app_apk_template.ps1",
                            app_apk_dir.display()
                        ));
                    }
                    return Ok(ApkTools {
                        aapt2,
                        zipalign,
                        apksigner_jar,
                        android_res_jar,
                        template_dex,
                        keystore,
                    });
                }
            }
        }
    }

    Err("未找到 APK 构建工具 (tools/apk-tools 或 Android SDK build-tools)".to_string())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn generate_default_icon() -> image::DynamicImage {
    let size = 192u32;
    let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(size, size);
    let c = size as f32 * 0.5;
    let r_corner = 42.0f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            // 圆角矩形裁剪
            let dx = (fx - c).abs() - (c - r_corner);
            let dy = (fy - c).abs() - (c - r_corner);
            let dist = (dx.max(0.0).hypot(dy.max(0.0))) - r_corner;
            if dist > 0.5 {
                img.put_pixel(x, y, Rgba([0, 0, 0, 0]));
                continue;
            }
            let t = ((fx + fy) / (2.0 * size as f32)).clamp(0.0, 1.0);
            let r = (36.0 + t * 52.0) as u8;
            let g = (106.0 + t * 70.0) as u8;
            let b = (232.0 - t * 22.0) as u8;

            // 中央白色播放三角形
            let px = (fx - size as f32 * 0.36) / (size as f32 * 0.34);
            let py = (fy - c).abs() / (size as f32 * 0.28);
            let in_tri = px >= 0.0 && px <= 1.0 && py <= (1.0 - px);
            if in_tri {
                img.put_pixel(x, y, Rgba([248, 250, 255, 255]));
            } else {
                let alpha = if dist > -0.5 {
                    ((0.5 - dist) * 255.0).clamp(0.0, 255.0) as u8
                } else {
                    255
                };
                img.put_pixel(x, y, Rgba([r, g, b, alpha]));
            }
        }
    }
    image::DynamicImage::ImageRgba8(img)
}

fn write_mipmap_icons(res_dir: &Path, custom_icon: Option<&Path>) -> Result<(), String> {
    let base_img = if let Some(icon_p) = custom_icon {
        image::open(icon_p).map_err(|e| format!("读取应用图标失败 ({}): {}", icon_p.display(), e))?
    } else {
        generate_default_icon()
    };

    for (bucket, px) in [
        ("mipmap-mdpi", 48u32),
        ("mipmap-hdpi", 72u32),
        ("mipmap-xhdpi", 96u32),
        ("mipmap-xxhdpi", 144u32),
        ("mipmap-xxxhdpi", 192u32),
    ] {
        let dir = res_dir.join(bucket);
        fs::create_dir_all(&dir).map_err(|e| format!("创建图标目录失败: {}", e))?;
        let resized = base_img.resize_exact(px, px, FilterType::Lanczos3);
        resized
            .save_with_format(dir.join("ic_launcher.png"), image::ImageFormat::Png)
            .map_err(|e| format!("保存 {} 图标失败: {}", bucket, e))?;
    }
    Ok(())
}

/// 纯 Rust 向标准 ZIP/APK 追加一个 Deflate 文件条目（免 Python / jar 依赖）
fn append_entry_to_zip(apk_path: &Path, entry_name: &str, raw: &[u8]) -> Result<(), String> {
    let mut data = fs::read(apk_path).map_err(|e| format!("读取 APK 失败: {}", e))?;
    if data.len() < 22 {
        return Err("无效的 ZIP/APK 文件".to_string());
    }

    // 从文件尾向前查找 EOCD (0x06054b50)
    let search_start = data.len().saturating_sub(65557);
    let mut eocd_pos: Option<usize> = None;
    for i in (search_start..=data.len() - 22).rev() {
        if data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd_pos = Some(i);
            break;
        }
    }
    let eocd_pos = eocd_pos.ok_or_else(|| "未找到 APK ZIP 尾记录 (EOCD)".to_string())?;
    let total_entries = u16::from_le_bytes([data[eocd_pos + 10], data[eocd_pos + 11]]);
    let cd_size = u32::from_le_bytes([
        data[eocd_pos + 12],
        data[eocd_pos + 13],
        data[eocd_pos + 14],
        data[eocd_pos + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd_pos + 16],
        data[eocd_pos + 17],
        data[eocd_pos + 18],
        data[eocd_pos + 19],
    ]) as usize;

    if cd_offset + cd_size > eocd_pos {
        return Err("APK Central Directory 边界异常".to_string());
    }

    let mut cd_bytes = data[cd_offset..cd_offset + cd_size].to_vec();
    data.truncate(cd_offset);

    let local_header_off = data.len() as u32;
    let crc = crc32fast::hash(raw);
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw)
        .map_err(|e| format!("压缩 {} 失败: {}", entry_name, e))?;
    let comp = enc
        .finish()
        .map_err(|e| format!("完成压缩 {} 失败: {}", entry_name, e))?;

    let name_bytes = entry_name.as_bytes();
    let comp_len = comp.len() as u32;
    let raw_len = raw.len() as u32;
    let name_len = name_bytes.len() as u16;

    // Local File Header (30 + name_len)
    data.extend_from_slice(&0x04034b50u32.to_le_bytes());
    data.extend_from_slice(&20u16.to_le_bytes()); // version needed
    data.extend_from_slice(&0u16.to_le_bytes()); // flags
    data.extend_from_slice(&8u16.to_le_bytes()); // deflate
    data.extend_from_slice(&0u16.to_le_bytes()); // mod time
    data.extend_from_slice(&0u16.to_le_bytes()); // mod date
    data.extend_from_slice(&crc.to_le_bytes());
    data.extend_from_slice(&comp_len.to_le_bytes());
    data.extend_from_slice(&raw_len.to_le_bytes());
    data.extend_from_slice(&name_len.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes()); // extra len
    data.extend_from_slice(name_bytes);
    data.extend_from_slice(&comp);

    // Central Directory Header (46 + name_len)
    cd_bytes.extend_from_slice(&0x02014b50u32.to_le_bytes());
    cd_bytes.extend_from_slice(&20u16.to_le_bytes()); // version made by
    cd_bytes.extend_from_slice(&20u16.to_le_bytes()); // version needed
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // flags
    cd_bytes.extend_from_slice(&8u16.to_le_bytes()); // deflate
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod time
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // mod date
    cd_bytes.extend_from_slice(&crc.to_le_bytes());
    cd_bytes.extend_from_slice(&comp_len.to_le_bytes());
    cd_bytes.extend_from_slice(&raw_len.to_le_bytes());
    cd_bytes.extend_from_slice(&name_len.to_le_bytes());
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // extra
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // comment
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // disk start
    cd_bytes.extend_from_slice(&0u16.to_le_bytes()); // internal attr
    cd_bytes.extend_from_slice(&0u32.to_le_bytes()); // external attr
    cd_bytes.extend_from_slice(&local_header_off.to_le_bytes());
    cd_bytes.extend_from_slice(name_bytes);

    let new_cd_offset = data.len() as u32;
    let new_cd_size = cd_bytes.len() as u32;
    let new_entries = total_entries.saturating_add(1);
    data.extend_from_slice(&cd_bytes);

    // EOCD (22 bytes)
    data.extend_from_slice(&0x06054b50u32.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());
    data.extend_from_slice(&new_entries.to_le_bytes());
    data.extend_from_slice(&new_entries.to_le_bytes());
    data.extend_from_slice(&new_cd_size.to_le_bytes());
    data.extend_from_slice(&new_cd_offset.to_le_bytes());
    data.extend_from_slice(&0u16.to_le_bytes());

    fs::write(apk_path, &data).map_err(|e| format!("回写 APK 失败: {}", e))?;
    Ok(())
}

pub fn spawn_pack_apk(
    repo_root: PathBuf,
    project: Option<ProjectContext>,
    fallback_entry: PathBuf,
    config: ApkPackConfig,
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

    send_status(&tx, &ctx, true, "build", "正在打包独立 Android APK...");

    thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let tools = match find_apk_tools(&repo_root) {
            Ok(t) => t,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, e);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
        };

        if let Err(e) = fs::create_dir_all(&config.output_dir) {
            send_log(&tx, &ctx, LogStream::Stderr, format!("创建输出目录失败: {}", e));
            send_status(&tx, &ctx, false, "build", "APK 打包失败");
            return;
        }

        let work_dir = std::env::temp_dir().join(format!(
            "autoplay_apk_build_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ));
        let res_dir = work_dir.join("res");
        let flat_dir = work_dir.join("flat");

        let cleanup = |wd: &Path| {
            let _ = fs::remove_dir_all(wd);
        };

        if let Err(e) = fs::create_dir_all(&res_dir)
            .and_then(|_| fs::create_dir_all(&flat_dir))
        {
            send_log(&tx, &ctx, LogStream::Stderr, format!("创建临时工作目录失败: {}", e));
            send_status(&tx, &ctx, false, "build", "APK 打包失败");
            return;
        }

        send_log(
            &tx,
            &ctx,
            LogStream::System,
            format!(
                "开始打包 APK | 应用名: {} | 包名: {} | 架构: [{}]",
                config.app_name,
                config.package_name,
                config.abis.join(", ")
            ),
        );

        // 1. 生成应用图标 (mipmap-*)
        if let Err(e) = write_mipmap_icons(&res_dir, config.icon_path.as_deref()) {
            send_log(&tx, &ctx, LogStream::Stderr, e);
            cleanup(&work_dir);
            send_status(&tx, &ctx, false, "build", "APK 打包失败");
            return;
        }

        // 2. 为每个选中架构构建完整自解压二进制（通过纯 Rust ZIP 注入，确保 POSIX `/` 路径，规避 Windows aapt2 反斜杠 bug）
        let mut extra_zip_entries: Vec<(String, Vec<u8>)> = Vec::new();
        for abi in &config.abis {
            send_log(&tx, &ctx, LogStream::Stdout, format!("  [1/4] 编译并封装 {} 内置自解压二进制（含项目资源/界面/动态库）...", abi));
            match build_single_abi_binary(
                &repo_root,
                project.as_ref(),
                &fallback_entry,
                abi,
                true,
                &config.selected_sos,
                config.include_ppocr_v5,
                config.include_ppocr_v6,
                config.compile_bytecode,
                config.compile_mode,
                config.ollvm_obfuscate,
                config.custom_clang_path.as_deref(),
            ) {
                Ok((bytes, cnt, mode_tag)) => {
                    let entry_path = format!("assets/bin/{}/autoplay_app", abi);
                    send_log(
                        &tx,
                        &ctx,
                        LogStream::Stdout,
                        format!(
                            "        -> {} ({:.2} MB, 内嵌 {} 项 | {})",
                            entry_path,
                            bytes.len() as f64 / 1048576.0,
                            cnt,
                            mode_tag
                        ),
                    );
                    extra_zip_entries.push((entry_path, bytes));
                }
                Err(e) => {
                    send_log(&tx, &ctx, LogStream::Stderr, format!("[{}] 封装二进制失败: {}", abi, e));
                    cleanup(&work_dir);
                    send_status(&tx, &ctx, false, "build", "APK 打包失败");
                    return;
                }
            }
        }

        // 3. 准备 assets/autoplay_config.json 与定制 AndroidManifest.xml
        let waiting_text = if config.activation_waiting_text.trim().is_empty() {
            "等待激活"
        } else {
            config.activation_waiting_text.trim()
        };
        let cfg_json = serde_json::json!({
            "appName": config.app_name,
            "packageName": config.package_name,
            "autoRun": config.auto_run,
            "recordLog": config.record_log,
            "showFloatingBall": config.show_floating_ball,
            "activationWaitingText": waiting_text,
        });
        extra_zip_entries.push((
            "assets/autoplay_config.json".to_string(),
            serde_json::to_string_pretty(&cfg_json)
                .unwrap_or_default()
                .into_bytes(),
        ));

        let manifest_xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0.0">

    <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="34" />

    <uses-permission android:name="android.permission.SYSTEM_ALERT_WINDOW" />
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />
    <uses-permission android:name="android.permission.FOREGROUND_SERVICE" />
    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_DATA_SYNC" />
    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />
    <uses-permission android:name="android.permission.READ_EXTERNAL_STORAGE" />
    <uses-permission android:name="android.permission.WRITE_EXTERNAL_STORAGE" />
    <uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED" />

    <application
        android:label="{app_name}"
        android:icon="@mipmap/ic_launcher"
        android:hasCode="true"
        android:usesCleartextTraffic="true"
        android:requestLegacyExternalStorage="true"
        android:allowBackup="false">

        <meta-data android:name="com.autoplay.AUTORUN" android:value="{auto_run}" />
        <meta-data android:name="com.autoplay.RECORD_LOG" android:value="{record_log}" />
        <meta-data android:name="com.autoplay.SHOW_FLOATING_BALL" android:value="{show_ball}" />
        <meta-data android:name="com.autoplay.ACTIVATION_WAITING_TEXT" android:value="{wait_text}" />

        <activity
            android:name="com.autoplay.app.MainActivity"
            android:exported="true"
            android:theme="@android:style/Theme.DeviceDefault.NoActionBar">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>

        <service
            android:name="com.autoplay.app.FloatingBallService"
            android:exported="false"
            android:foregroundServiceType="dataSync" />
    </application>
</manifest>
"#,
            pkg = xml_escape(config.package_name.trim()),
            app_name = xml_escape(config.app_name.trim()),
            auto_run = if config.auto_run { "true" } else { "false" },
            record_log = if config.record_log { "true" } else { "false" },
            show_ball = if config.show_floating_ball { "true" } else { "false" },
            wait_text = xml_escape(waiting_text),
        );

        let manifest_path = work_dir.join("AndroidManifest.xml");
        if let Err(e) = fs::write(&manifest_path, manifest_xml) {
            send_log(&tx, &ctx, LogStream::Stderr, format!("写入 Manifest 失败: {}", e));
            cleanup(&work_dir);
            send_status(&tx, &ctx, false, "build", "APK 打包失败");
            return;
        }

        // 4. aapt2 compile 资源（图标）+ aapt2 link 组装 base.apk（含 assets/）
        send_log(&tx, &ctx, LogStream::Stdout, "  [2/4] aapt2 编译图标并链接 Manifest 与资产...");
        let res_zip = flat_dir.join("res.zip");
        let comp_out = hidden_command(&tools.aapt2)
            .args(["compile", "--dir"])
            .arg(&res_dir)
            .arg("-o")
            .arg(&res_zip)
            .output();
        match comp_out {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stderr,
                    format!("aapt2 compile 失败: {}", String::from_utf8_lossy(&o.stderr)),
                );
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("启动 aapt2 失败: {}", e));
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
        }

        let base_apk = work_dir.join("base.apk");
        let link_out = hidden_command(&tools.aapt2)
            .arg("link")
            .arg("-I")
            .arg(&tools.android_res_jar)
            .arg("--manifest")
            .arg(&manifest_path)
            .arg("-o")
            .arg(&base_apk)
            .args(["--min-sdk-version", "24", "--target-sdk-version", "34"])
            .arg(&res_zip)
            .output();
        match link_out {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stderr,
                    format!("aapt2 link 失败: {}", String::from_utf8_lossy(&o.stderr)),
                );
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("执行 aapt2 link 失败: {}", e));
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
        }

        // 5. 纯 Rust 注入 classes.dex 与全部 assets/*（POSIX 路径）+ zipalign + apksigner V1/V2/V3 签名
        send_log(&tx, &ctx, LogStream::Stdout, "  [3/4] 注入宿主 classes.dex 与脚本资产并执行 zipalign 对齐...");
        let dex_bytes = match fs::read(&tools.template_dex) {
            Ok(b) => b,
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("读取模板 classes.dex 失败: {}", e));
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
        };
        if let Err(e) = append_entry_to_zip(&base_apk, "classes.dex", &dex_bytes) {
            send_log(&tx, &ctx, LogStream::Stderr, e);
            cleanup(&work_dir);
            send_status(&tx, &ctx, false, "build", "APK 打包失败");
            return;
        }
        for (entry_name, raw_bytes) in &extra_zip_entries {
            if let Err(e) = append_entry_to_zip(&base_apk, entry_name, raw_bytes) {
                send_log(&tx, &ctx, LogStream::Stderr, e);
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
        }

        let aligned_apk = work_dir.join("aligned.apk");
        let align_out = hidden_command(&tools.zipalign)
            .args(["-f", "-p", "4"])
            .arg(&base_apk)
            .arg(&aligned_apk)
            .output();
        match align_out {
            Ok(o) if o.status.success() => {}
            Ok(o) => {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stderr,
                    format!("zipalign 失败: {}", String::from_utf8_lossy(&o.stderr)),
                );
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
            Err(e) => {
                send_log(&tx, &ctx, LogStream::Stderr, format!("执行 zipalign 失败: {}", e));
                cleanup(&work_dir);
                send_status(&tx, &ctx, false, "build", "APK 打包失败");
                return;
            }
        }

        send_log(&tx, &ctx, LogStream::Stdout, "  [4/4] 执行 APK V1+V2+V3 正式签名...");
        let file_stem = sanitize_binary_prefix(&config.app_name);
        let final_apk = config.output_dir.join(format!("{}.apk", file_stem));
        let java_exe = find_portable_java(&repo_root);
        let sign_out = hidden_command(&java_exe)
            .args(["-jar"])
            .arg(&tools.apksigner_jar)
            .args(["sign", "--ks"])
            .arg(&tools.keystore)
            .args([
                "--ks-pass",
                "pass:autoplay123",
                "--ks-key-alias",
                "autoplay",
                "--key-pass",
                "pass:autoplay123",
                "--out",
            ])
            .arg(&final_apk)
            .arg(&aligned_apk)
            .output();

        cleanup(&work_dir);

        match sign_out {
            Ok(o) if o.status.success() && final_apk.exists() => {
                let sz = fs::metadata(&final_apk).map(|m| m.len()).unwrap_or(0);
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stdout,
                    format!(
                        "APK 打包并签名成功 -> {} ({:.2} MB | 耗时 {:.2}s)",
                        final_apk.display(),
                        sz as f64 / 1048576.0,
                        t0.elapsed().as_secs_f32()
                    ),
                );
                send_log(
                    &tx,
                    &ctx,
                    LogStream::System,
                    format!(
                        "APK 行为配置: 自动运行={} · 日志记录={} · 悬浮球={} · 激活提示=\"{}\"",
                        config.auto_run, config.record_log, config.show_floating_ball, waiting_text
                    ),
                );
                let _ = tx.send(IdeEvent::BuildFinished);
                send_status(&tx, &ctx, false, "build", "APK 打包完成");
            }
            Ok(o) => {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stderr,
                    format!(
                        "apksigner 签名失败（请确保本机已安装 Java）: {}",
                        String::from_utf8_lossy(&o.stderr)
                    ),
                );
                send_status(&tx, &ctx, false, "build", "APK 签名失败");
            }
            Err(e) => {
                send_log(
                    &tx,
                    &ctx,
                    LogStream::Stderr,
                    format!("启动 java apksigner 失败（请确认已安装 JRE/JDK）: {}", e),
                );
                send_status(&tx, &ctx, false, "build", "APK 签名失败");
            }
        }
    });
}

/// 同步二进制打包接口（供 MCP 工具 `pack_binary` 直接调用，无需 UI 线程）
pub fn pack_binary_sync(
    repo_root: &Path,
    project: &ProjectContext,
    config: &PackConfig,
) -> Result<String, String> {
    fs::create_dir_all(&config.output_dir)
        .map_err(|e| format!("创建输出目录失败 ({}): {}", config.output_dir.display(), e))?;
    let fallback_entry = project
        .scripts_dir()
        .join(project.manifest.language.entry_file());
    let prefix = sanitize_binary_prefix(&config.binary_prefix);
    let mut lines = Vec::new();
    let mut errs = Vec::new();

    for abi in &config.abis {
        let t0 = std::time::Instant::now();
        match build_single_abi_binary(
            repo_root,
            Some(project),
            &fallback_entry,
            abi,
            config.embed_deps,
            &config.selected_sos,
            config.include_ppocr_v5,
            config.include_ppocr_v6,
            config.compile_bytecode,
            config.compile_mode,
            config.ollvm_obfuscate,
            config.custom_clang_path.as_deref(),
        ) {
            Ok((bytes, file_cnt, bc_tag)) => {
                let suffix = if config.embed_deps { "" } else { "_hotfix" };
                let out_file = config.output_dir.join(format!("{}_{}{}", prefix, abi, suffix));
                match fs::write(&out_file, &bytes) {
                    Ok(_) => {
                        let mb = bytes.len() as f64 / (1024.0 * 1024.0);
                        lines.push(format!(
                            "[{}] 打包成功 -> {} ({:.2} MB | {} 项 | {} | {:.2}s)",
                            abi,
                            out_file.display(),
                            mb,
                            file_cnt,
                            bc_tag,
                            t0.elapsed().as_secs_f32()
                        ));
                    }
                    Err(e) => errs.push(format!("[{}] 写入产物失败: {}", abi, e)),
                }
            }
            Err(e) => errs.push(format!("[{}] {}", abi, e)),
        }
    }

    if !errs.is_empty() && lines.is_empty() {
        return Err(errs.join("\n"));
    }
    if !errs.is_empty() {
        lines.push(format!("部分失败:\n{}", errs.join("\n")));
    }
    Ok(lines.join("\n"))
}

/// 同步 APK 打包并签名接口（供 MCP 工具 `pack_apk` 直接调用，无需 UI 线程）
pub fn pack_apk_sync(
    repo_root: &Path,
    project: &ProjectContext,
    config: &ApkPackConfig,
) -> Result<String, String> {
    let t0 = std::time::Instant::now();
    validate_package_name(&config.package_name)?;
    let tools = find_apk_tools(repo_root)?;
    fs::create_dir_all(&config.output_dir)
        .map_err(|e| format!("创建输出目录失败: {}", e))?;

    let fallback_entry = project
        .scripts_dir()
        .join(project.manifest.language.entry_file());

    let work_dir = std::env::temp_dir().join(format!(
        "autoplay_mcp_apk_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    let res_dir = work_dir.join("res");
    let flat_dir = work_dir.join("flat");
    let cleanup = || {
        let _ = fs::remove_dir_all(&work_dir);
    };

    if let Err(e) = fs::create_dir_all(&res_dir).and_then(|_| fs::create_dir_all(&flat_dir)) {
        cleanup();
        return Err(format!("创建临时目录失败: {}", e));
    }

    if let Err(e) = write_mipmap_icons(&res_dir, config.icon_path.as_deref()) {
        cleanup();
        return Err(e);
    }

    let mut extra_zip_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut abi_summary = Vec::new();
    for abi in &config.abis {
        match build_single_abi_binary(
            repo_root,
            Some(project),
            &fallback_entry,
            abi,
            true,
            &config.selected_sos,
            config.include_ppocr_v5,
            config.include_ppocr_v6,
            config.compile_bytecode,
            config.compile_mode,
            config.ollvm_obfuscate,
            config.custom_clang_path.as_deref(),
        ) {
            Ok((bytes, cnt, mode_tag)) => {
                let entry_path = format!("assets/bin/{}/autoplay_app", abi);
                abi_summary.push(format!(
                    "{} ({:.2} MB, {} 项, {})",
                    abi,
                    bytes.len() as f64 / 1048576.0,
                    cnt,
                    mode_tag
                ));
                extra_zip_entries.push((entry_path, bytes));
            }
            Err(e) => {
                cleanup();
                return Err(format!("[{}] 封装二进制失败: {}", abi, e));
            }
        }
    }

    let waiting_text = if config.activation_waiting_text.trim().is_empty() {
        "等待激活"
    } else {
        config.activation_waiting_text.trim()
    };
    let cfg_json = serde_json::json!({
        "appName": config.app_name,
        "packageName": config.package_name,
        "autoRun": config.auto_run,
        "recordLog": config.record_log,
        "showFloatingBall": config.show_floating_ball,
        "activationWaitingText": waiting_text,
    });
    extra_zip_entries.push((
        "assets/autoplay_config.json".to_string(),
        serde_json::to_string_pretty(&cfg_json)
            .unwrap_or_default()
            .into_bytes(),
    ));

    let manifest_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{pkg}"
    android:versionCode="1"
    android:versionName="1.0.0">

    <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="34" />

    <uses-permission android:name="android.permission.SYSTEM_ALERT_WINDOW" />
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />
    <uses-permission android:name="android.permission.FOREGROUND_SERVICE" />
    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_DATA_SYNC" />
    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />
    <uses-permission android:name="android.permission.READ_EXTERNAL_STORAGE" />
    <uses-permission android:name="android.permission.WRITE_EXTERNAL_STORAGE" />
    <uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED" />

    <application
        android:label="{app_name}"
        android:icon="@mipmap/ic_launcher"
        android:hasCode="true"
        android:usesCleartextTraffic="true"
        android:requestLegacyExternalStorage="true"
        android:allowBackup="false">

        <meta-data android:name="com.autoplay.AUTORUN" android:value="{auto_run}" />
        <meta-data android:name="com.autoplay.RECORD_LOG" android:value="{record_log}" />
        <meta-data android:name="com.autoplay.SHOW_FLOATING_BALL" android:value="{show_ball}" />
        <meta-data android:name="com.autoplay.ACTIVATION_WAITING_TEXT" android:value="{wait_text}" />

        <activity
            android:name="com.autoplay.app.MainActivity"
            android:exported="true"
            android:theme="@android:style/Theme.DeviceDefault.NoActionBar">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>

        <service
            android:name="com.autoplay.app.FloatingBallService"
            android:exported="false"
            android:foregroundServiceType="dataSync" />
    </application>
</manifest>
"#,
        pkg = xml_escape(config.package_name.trim()),
        app_name = xml_escape(config.app_name.trim()),
        auto_run = if config.auto_run { "true" } else { "false" },
        record_log = if config.record_log { "true" } else { "false" },
        show_ball = if config.show_floating_ball { "true" } else { "false" },
        wait_text = xml_escape(waiting_text),
    );
    let manifest_path = work_dir.join("AndroidManifest.xml");
    if let Err(e) = fs::write(&manifest_path, manifest_xml) {
        cleanup();
        return Err(format!("写入 Manifest 失败: {}", e));
    }

    let res_zip = flat_dir.join("res.zip");
    let comp_out = hidden_command(&tools.aapt2)
        .args(["compile", "--dir"])
        .arg(&res_dir)
        .arg("-o")
        .arg(&res_zip)
        .output()
        .map_err(|e| {
            cleanup();
            format!("启动 aapt2 失败: {}", e)
        })?;
    if !comp_out.status.success() {
        cleanup();
        return Err(format!(
            "aapt2 compile 失败: {}",
            String::from_utf8_lossy(&comp_out.stderr)
        ));
    }

    let base_apk = work_dir.join("base.apk");
    let link_out = hidden_command(&tools.aapt2)
        .arg("link")
        .arg("-I")
        .arg(&tools.android_res_jar)
        .arg("--manifest")
        .arg(&manifest_path)
        .arg("-o")
        .arg(&base_apk)
        .args(["--min-sdk-version", "24", "--target-sdk-version", "34"])
        .arg(&res_zip)
        .output()
        .map_err(|e| {
            cleanup();
            format!("执行 aapt2 link 失败: {}", e)
        })?;
    if !link_out.status.success() {
        cleanup();
        return Err(format!(
            "aapt2 link 失败: {}",
            String::from_utf8_lossy(&link_out.stderr)
        ));
    }

    let dex_bytes = fs::read(&tools.template_dex).map_err(|e| {
        cleanup();
        format!("读取模板 classes.dex 失败: {}", e)
    })?;
    if let Err(e) = append_entry_to_zip(&base_apk, "classes.dex", &dex_bytes) {
        cleanup();
        return Err(e);
    }
    for (entry_name, raw_bytes) in &extra_zip_entries {
        if let Err(e) = append_entry_to_zip(&base_apk, entry_name, raw_bytes) {
            cleanup();
            return Err(e);
        }
    }

    let aligned_apk = work_dir.join("aligned.apk");
    let align_out = hidden_command(&tools.zipalign)
        .args(["-f", "-p", "4"])
        .arg(&base_apk)
        .arg(&aligned_apk)
        .output()
        .map_err(|e| {
            cleanup();
            format!("执行 zipalign 失败: {}", e)
        })?;
    if !align_out.status.success() {
        cleanup();
        return Err(format!(
            "zipalign 失败: {}",
            String::from_utf8_lossy(&align_out.stderr)
        ));
    }

    let file_stem = sanitize_binary_prefix(&config.app_name);
    let final_apk = config.output_dir.join(format!("{}.apk", file_stem));
    let java_exe = find_portable_java(repo_root);
    let sign_out = hidden_command(&java_exe)
        .args(["-jar"])
        .arg(&tools.apksigner_jar)
        .args(["sign", "--ks"])
        .arg(&tools.keystore)
        .args([
            "--ks-pass",
            "pass:autoplay123",
            "--ks-key-alias",
            "autoplay",
            "--key-pass",
            "pass:autoplay123",
            "--out",
        ])
        .arg(&final_apk)
        .arg(&aligned_apk)
        .output()
        .map_err(|e| {
            cleanup();
            format!("执行 apksigner 失败: {}", e)
        })?;

    cleanup();

    if !sign_out.status.success() || !final_apk.exists() {
        return Err(format!(
            "APK 签名失败: {}",
            String::from_utf8_lossy(&sign_out.stderr)
        ));
    }

    let sz = fs::metadata(&final_apk).map(|m| m.len()).unwrap_or(0);
    Ok(format!(
        "APK 打包并签名成功 -> {} ({:.2} MB | 包名: {} | 架构: [{}] | 耗时 {:.2}s)",
        final_apk.display(),
        sz as f64 / 1048576.0,
        config.package_name,
        abi_summary.join(", "),
        t0.elapsed().as_secs_f32()
    ))
}

#[cfg(test)]
mod aot_e2e_tests {
    use super::*;
    use crate::core::project::{ProjectContext, ProjectLanguage, ProjectManifest};

    #[test]
    fn test_aot_native_pack_e2e_x86_64() {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let tmp = std::env::temp_dir().join("autoplay_aot_e2e_proj");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("脚本")).unwrap();
        fs::create_dir_all(tmp.join("界面")).unwrap();
        fs::create_dir_all(tmp.join("资源")).unwrap();
        fs::create_dir_all(tmp.join("动态库").join("x86_64")).unwrap();

        fs::write(
            tmp.join("脚本").join("helper.lua"),
            r#"
local M = {}
function M.add(a, b)
    return a + b, "SECRET_KEY_998877"
end
return M
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("脚本").join("main.lua"),
            r#"
local helper = require("helper")
local sum, secret = helper.add(17, 25)
assert(sum == 42, "sum mismatch: " .. tostring(sum))
assert(secret == "SECRET_KEY_998877", "secret mismatch")
print("AOT_HELPER_OK", sum)

print("AOT_DEVICE", device.Width, device.Height, device.SdkInt)
local dw, dh = device.GetDisplayInfo(0)
print("AOT_DISPLAY", dw, dh)
assert(dw == 720 and dh == 1280, "device res mismatch")

local txt = files.Read("./res/hello.txt")
print("AOT_RES_OK", txt)
assert(txt == "HELLO_EMBEDDED_RES", "res mismatch: " .. tostring(txt))

local hasLib = files.Exists("./libs/libuser_dummy.so")
print("AOT_LIB_OK", hasLib)
assert(hasLib == true, "embedded user lib missing")

local page, err = ui.load("界面.ui")
assert(page, "ui.load failed: " .. tostring(err))
assert(page:show(), "page:show failed")
sleep(300)
local d = page:getData()
print("AOT_UI_DATA", d.et_name, d.sw_flag)
assert(d.et_name == "AOT_ZERO_VM", "et_name mismatch: " .. tostring(d.et_name))
assert(d.sw_flag == true, "sw_flag mismatch")
page:destroy()

local ch = thread.channel(4)
local th = thread.start(function(c, v)
    c:push(v * 2)
end, ch, 21)
local recvVal, ok = ch:pop(2000)
th:join()
assert(ok and recvVal == 42, "thread/channel failed")
print("AOT_ALL_E2E_PASS")
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("界面").join("界面.ui"),
            r##"<?xml version="1.0" encoding="utf-8"?>
<Layout id="aot_ui" title="零VM原生界面" w="560" h="-2" showTitle="true" showBottom="false">
    <Row>
        <EditText id="et_name" text="AOT_ZERO_VM" w="-1" />
    </Row>
    <Row>
        <Switch id="sw_flag" text="原生开关" checked="true" />
    </Row>
</Layout>
"##,
        )
        .unwrap();

        fs::write(tmp.join("资源").join("hello.txt"), "HELLO_EMBEDDED_RES").unwrap();
        fs::write(tmp.join("动态库").join("x86_64").join("libuser_dummy.so"), b"ELF_DUMMY_SO").unwrap();

        let proj = ProjectContext {
            root: tmp.clone(),
            manifest: ProjectManifest {
                name: "AotE2E".to_string(),
                language: ProjectLanguage::Lua,
                version: "1.0.0".to_string(),
                entry: "main.lua".to_string(),
            },
        };

        let mut sos = BTreeSet::new();
        sos.insert("libautoplay_files.so".to_string());

        let (bytes, file_cnt, tag) = build_single_abi_binary(
            &repo,
            Some(&proj),
            &tmp.join("脚本").join("main.lua"),
            "x86_64",
            true,
            &sos,
            false,
            false,
            true,
            CompileMode::AotNative,
            true,
            None,
        )
        .expect("AOT build_single_abi_binary failed");

        println!("BUILT_AOT_BIN: {} bytes | files={} | tag={}", bytes.len(), file_cnt, tag);

        // 验证编译出的 ELF 中不含明文敏感字符串且不含 LuaJIT 虚拟机
        let hay = &bytes;
        assert!(
            !hay.windows(b"SECRET_KEY_998877".len()).any(|w| w == b"SECRET_KEY_998877"),
            "plaintext secret leaked in binary!"
        );
        assert!(
            !hay.windows(b"luaL_loadbuffer".len()).any(|w| w == b"luaL_loadbuffer"),
            "LuaJIT VM symbol leaked in zero-VM binary!"
        );

        let out_bin = tmp.parent().unwrap().join("aot_e2e_x86_64");
        fs::write(&out_bin, &bytes).unwrap();
    }
}
