use crate::core::project::{
    default_ui_xml_template, DIR_LIBS, DIR_RESOURCES, DIR_SCRIPTS, DIR_UI, PROJECT_MANIFEST,
};
use crate::core::state::{resolve_abi_dist_dir, resolve_dex_path};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct FileNode {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub children: Vec<FileNode>,
}

#[derive(Debug, Clone)]
pub struct ArtifactInfo {
    pub abi: String,
    pub autoplay_bytes: u64,
    pub touch_so_bytes: u64,
    pub files_so_bytes: u64,
    pub ready: bool,
}

#[derive(Debug, Clone)]
pub struct WorkspaceInfo {
    pub repo_root: PathBuf,
    pub dex_exists: bool,
    pub dex_bytes: u64,
    pub artifacts: Vec<ArtifactInfo>,
}

const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".vscode", "__pycache__"];

fn project_root_priority(name: &str, is_dir: bool) -> u8 {
    if is_dir {
        match name {
            DIR_SCRIPTS => 0,
            DIR_RESOURCES => 1,
            DIR_UI => 2,
            DIR_LIBS => 3,
            "build" => 4,
            _ => 10,
        }
    } else if name == PROJECT_MANIFEST {
        99
    } else {
        20
    }
}

fn collect_tree(current: &Path, depth: usize, is_project_root: bool) -> Result<Vec<FileNode>, String> {
    if depth > 8 {
        return Ok(Vec::new());
    }
    let entries =
        fs::read_dir(current).map_err(|e| format!("读取目录失败 {}: {}", current.display(), e))?;
    let mut nodes: Vec<FileNode> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_dir = meta.is_dir();
        if is_dir && SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let children = if is_dir {
            collect_tree(&path, depth + 1, false).unwrap_or_default()
        } else {
            Vec::new()
        };
        nodes.push(FileNode {
            name,
            path,
            is_dir,
            children,
        });
    }

    if is_project_root {
        nodes.sort_by(|a, b| {
            let pa = project_root_priority(&a.name, a.is_dir);
            let pb = project_root_priority(&b.name, b.is_dir);
            pa.cmp(&pb)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    } else {
        nodes.sort_by(|a, b| match (a.is_dir, b.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        });
    }

    Ok(nodes)
}

pub fn load_workspace_info(repo_root: &Path) -> WorkspaceInfo {
    let dex_path = resolve_dex_path(repo_root);
    let dex_bytes = fs::metadata(&dex_path).map(|m| m.len()).unwrap_or(0);

    let abis = ["arm64-v8a", "armeabi-v7a", "x86_64", "x86"];
    let artifacts = abis
        .iter()
        .map(|abi| {
            let dir = resolve_abi_dist_dir(repo_root, abi);
            let autoplay_bytes = fs::metadata(dir.join("autoplay")).map(|m| m.len()).unwrap_or(0);
            let touch_so_bytes = fs::metadata(dir.join("libautoplay_touch.so"))
                .map(|m| m.len())
                .unwrap_or(0);
            let files_so_bytes = fs::metadata(dir.join("libautoplay_files.so"))
                .map(|m| m.len())
                .unwrap_or(0);
            ArtifactInfo {
                abi: abi.to_string(),
                autoplay_bytes,
                touch_so_bytes,
                files_so_bytes,
                ready: autoplay_bytes > 0,
            }
        })
        .collect();

    WorkspaceInfo {
        repo_root: repo_root.to_path_buf(),
        dex_exists: dex_bytes > 0,
        dex_bytes,
        artifacts,
    }
}

pub fn list_project_files(project_root: &Path) -> Result<Vec<FileNode>, String> {
    if !project_root.exists() {
        return Err(format!("项目目录不存在: {}", project_root.display()));
    }
    collect_tree(project_root, 0, true)
}

pub fn read_file(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("读取文件失败 {}: {}", path.display(), e))
}

pub fn write_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {}", e))?;
    }
    fs::write(path, content.as_bytes())
        .map_err(|e| format!("写入文件失败 {}: {}", path.display(), e))
}

pub fn create_entry(parent_dir: &Path, name: &str, is_dir: bool) -> Result<PathBuf, String> {
    let clean = name.trim();
    if clean.is_empty()
        || clean.contains('/')
        || clean.contains('\\')
        || clean == "."
        || clean == ".."
    {
        return Err("无效的文件或目录名称".to_string());
    }
    let target = parent_dir.join(clean);
    if target.exists() {
        return Err(format!("目标已存在: {}", clean));
    }
    if is_dir {
        fs::create_dir_all(&target).map_err(|e| format!("创建文件夹失败: {}", e))?;
    } else {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建父目录失败: {}", e))?;
        }
        if clean.ends_with(".rc") {
            crate::core::rc_archive::create_default_rc_file(&target)?;
        } else {
            let template = if clean.ends_with(".lua") {
                let stem = clean.strip_suffix(".lua").unwrap_or("module");
                format!(
                    "-- AutoPlay 模块: {stem}.lua\nlocal M = {{}}\n\nfunction M.run()\n    print(\"[{stem}] 模块已调用\")\nend\n\nreturn M\n"
                )
            } else if clean.ends_with(".ui") || clean.ends_with(".xml") {
                let stem = clean
                    .strip_suffix(".ui")
                    .or_else(|| clean.strip_suffix(".xml"))
                    .unwrap_or("界面");
                default_ui_xml_template(stem, stem)
            } else {
                String::new()
            };
            fs::write(&target, template).map_err(|e| format!("创建文件失败: {}", e))?;
        }
    }
    Ok(target)
}

pub fn delete_entry(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("路径不存在".to_string());
    }
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("删除目录失败: {}", e))
    } else {
        fs::remove_file(path).map_err(|e| format!("删除文件失败: {}", e))
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "未编译".to_string();
    }
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
