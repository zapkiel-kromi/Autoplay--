use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

pub fn detect_repo_root() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        while let Some(dir) = cur {
            candidates.push(dir.to_path_buf());
            cur = dir.parent();
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let mut cur = Some(cwd.as_path());
        while let Some(dir) = cur {
            candidates.push(dir.to_path_buf());
            cur = dir.parent();
        }
    }

    // 1. 优先识别独立便携版 IDE 根目录（包含 runtime/dex/autoplay.dex 与 tools/scrcpy）
    for dir in &candidates {
        if dir.join("runtime").join("dex").join("autoplay.dex").exists()
            && dir.join("tools").join("scrcpy").exists()
        {
            return dir.clone();
        }
    }

    // 2. 源码开发仓库根目录（新布局：<repo>/Android/tools/build_all.ps1；兼容旧布局）
    for dir in &candidates {
        let android = dir.join("Android");
        if android.join("tools").join("build_all.ps1").exists() && android.join("runtime").exists() {
            return dir.clone();
        }
        if dir.join("tools").join("build_all.ps1").exists() && dir.join("runtime").exists() {
            return dir.clone();
        }
    }

    if let Some(ed) = exe_dir() {
        return ed;
    }

    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// 开发仓中 Android 端根目录（`<repo>/Android`；旧布局回退为仓库根）
pub fn android_root(repo_root: &Path) -> PathBuf {
    let a = repo_root.join("Android");
    if a.exists() {
        a
    } else {
        repo_root.to_path_buf()
    }
}

/// 开发仓中 IDE 根目录（`<repo>/AutoPlayIde`；旧布局回退为仓库根）
pub fn ide_root(repo_root: &Path) -> PathBuf {
    let a = repo_root.join("AutoPlayIde");
    if a.exists() {
        a
    } else {
        repo_root.to_path_buf()
    }
}

/// 统一解析运行期 Android 产物目录（便携版位于 `<exe_dir>/runtime`，开发仓位于 `<repo>/dist`）
pub fn resolve_runtime_root(repo_root: &Path) -> PathBuf {
    if let Some(ed) = exe_dir() {
        let bundled = ed.join("runtime");
        if bundled.join("dex").join("autoplay.dex").exists()
            || bundled.join("arm64-v8a").exists()
            || bundled.join("x86_64").exists()
        {
            return bundled;
        }
    }
    let repo_runtime = repo_root.join("runtime");
    if repo_runtime.join("dex").join("autoplay.dex").exists()
        || repo_runtime.join("arm64-v8a").exists()
    {
        return repo_runtime;
    }
    android_root(repo_root).join("dist")
}

pub fn resolve_dex_path(repo_root: &Path) -> PathBuf {
    resolve_runtime_root(repo_root).join("dex").join("autoplay.dex")
}

pub fn resolve_abi_dist_dir(repo_root: &Path, abi: &str) -> PathBuf {
    resolve_runtime_root(repo_root).join(abi)
}

pub fn resolve_ppocr_models_root(repo_root: &Path) -> PathBuf {
    let rt = resolve_runtime_root(repo_root).join("models").join("ppocr");
    if rt.exists() {
        return rt;
    }
    let ar = android_root(repo_root);
    let d1 = ar.join("dist").join("models").join("ppocr");
    if d1.exists() {
        return d1;
    }
    ar.join("assets").join("ppocr")
}

pub fn find_adb_path() -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(env_adb) = std::env::var("AUTOPLAY_ADB") {
        if !env_adb.trim().is_empty() {
            candidates.push(PathBuf::from(env_adb.trim()));
        }
    }

    // 1. 优先使用 IDE 自带打包目录中的 adb.exe（真正开箱即用）
    if let Some(ed) = exe_dir() {
        candidates.push(ed.join("tools").join("scrcpy").join("adb.exe"));
        candidates.push(ed.join("scrcpy").join("adb.exe"));
        candidates.push(ed.join("adb.exe"));
    }

    let root = detect_repo_root();
    candidates.push(root.join("tools").join("scrcpy").join("adb.exe"));
    candidates.push(
        root.join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("scrcpy")
            .join("adb.exe"),
    );
    candidates.push(
        ide_root(&root)
            .join("third_party")
            .join("scrcpy")
            .join("adb.exe"),
    );
    candidates.push(
        ide_root(&root)
            .join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("scrcpy")
            .join("adb.exe"),
    );

    // 2. 标准 Android SDK 路径回退
    if let Ok(home) = std::env::var("ANDROID_HOME") {
        candidates.push(PathBuf::from(home).join("platform-tools").join("adb.exe"));
    }
    if let Ok(home) = std::env::var("ANDROID_SDK_ROOT") {
        candidates.push(PathBuf::from(home).join("platform-tools").join("adb.exe"));
    }
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(la)
                .join("Android")
                .join("Sdk")
                .join("platform-tools")
                .join("adb.exe"),
        );
    }

    for p in candidates {
        if p.exists() {
            return Ok(p);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let exe = if cfg!(target_os = "windows") {
                dir.join("adb.exe")
            } else {
                dir.join("adb")
            };
            if exe.exists() {
                return Ok(exe);
            }
        }
    }

    Err("未找到 adb.exe，请确保 tools/scrcpy/adb.exe 存在或将其加入 PATH".to_string())
}

pub fn find_scrcpy_path() -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(env_sc) = std::env::var("AUTOPLAY_SCRCPY") {
        if !env_sc.trim().is_empty() {
            candidates.push(PathBuf::from(env_sc.trim()));
        }
    }

    if let Some(ed) = exe_dir() {
        candidates.push(ed.join("tools").join("scrcpy").join("scrcpy.exe"));
        candidates.push(ed.join("scrcpy").join("scrcpy.exe"));
    }

    let root = detect_repo_root();
    candidates.push(root.join("tools").join("scrcpy").join("scrcpy.exe"));
    candidates.push(
        root.join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("scrcpy")
            .join("scrcpy.exe"),
    );
    candidates.push(
        ide_root(&root)
            .join("third_party")
            .join("scrcpy")
            .join("scrcpy.exe"),
    );
    candidates.push(
        ide_root(&root)
            .join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("scrcpy")
            .join("scrcpy.exe"),
    );

    for p in candidates {
        if p.exists() {
            return Ok(p);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let exe = dir.join("scrcpy.exe");
            if exe.exists() {
                return Ok(exe);
            }
        }
    }

    Err("未找到内置 scrcpy.exe（期望位于 tools/scrcpy/scrcpy.exe）".to_string())
}

pub fn find_lua_ls_path() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(ed) = exe_dir() {
        candidates.push(
            ed.join("tools")
                .join("lua-ls")
                .join("bin")
                .join("lua-language-server.exe"),
        );
        candidates.push(ed.join("tools").join("lua-ls").join("lua-language-server.exe"));
    }
    let root = detect_repo_root();
    candidates.push(
        root.join("tools")
            .join("lua-ls")
            .join("bin")
            .join("lua-language-server.exe"),
    );
    let ir = ide_root(&root);
    candidates.push(
        ir.join("third_party")
            .join("lua-ls")
            .join("bin")
            .join("lua-language-server.exe"),
    );
    candidates.push(
        ir.join("dist")
            .join("AutoPlay-IDE")
            .join("tools")
            .join("lua-ls")
            .join("bin")
            .join("lua-language-server.exe"),
    );

    for p in candidates {
        if p.exists() {
            return Some(p);
        }
    }
    None
}

pub fn hidden_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn now_hms() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let local = (secs + 8 * 3600) % 86400;
    format!(
        "{:02}:{:02}:{:02}",
        local / 3600,
        (local % 3600) / 60,
        local % 60
    )
}
