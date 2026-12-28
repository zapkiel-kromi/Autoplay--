use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const PROJECT_MANIFEST: &str = "autoplay.project.json";
pub const DIR_SCRIPTS: &str = "脚本";
pub const DIR_RESOURCES: &str = "资源";
pub const DIR_UI: &str = "界面";
pub const DIR_LIBS: &str = "动态库";
pub const TARGET_ABIS: [&str; 4] = ["arm64-v8a", "armeabi-v7a", "x86_64", "x86"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectLanguage {
    Lua,
    JavaScript,
    Python,
    TypeScript,
}

impl ProjectLanguage {
    pub const ALL: [ProjectLanguage; 4] = [
        ProjectLanguage::Lua,
        ProjectLanguage::JavaScript,
        ProjectLanguage::Python,
        ProjectLanguage::TypeScript,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lua => "Lua (LuaJIT 2.1)",
            Self::JavaScript => "JavaScript",
            Self::Python => "Python",
            Self::TypeScript => "TypeScript",
        }
    }

    pub fn short_badge(self) -> &'static str {
        match self {
            Self::Lua => "LUA",
            Self::JavaScript => "JS",
            Self::Python => "PY",
            Self::TypeScript => "TS",
        }
    }

    pub fn is_supported_now(self) -> bool {
        matches!(self, Self::Lua)
    }

    pub fn entry_file(self) -> &'static str {
        match self {
            Self::Lua => "main.lua",
            Self::JavaScript => "main.js",
            Self::Python => "main.py",
            Self::TypeScript => "main.ts",
        }
    }

    pub fn default_ext(self) -> &'static str {
        match self {
            Self::Lua => "lua",
            Self::JavaScript => "js",
            Self::Python => "py",
            Self::TypeScript => "ts",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectManifest {
    pub name: String,
    pub language: ProjectLanguage,
    pub entry: String,
    pub version: String,
}

#[derive(Debug, Clone)]
pub struct ProjectContext {
    pub root: PathBuf,
    pub manifest: ProjectManifest,
}

impl ProjectContext {
    pub fn scripts_dir(&self) -> PathBuf {
        self.root.join(DIR_SCRIPTS)
    }

    pub fn resources_dir(&self) -> PathBuf {
        self.root.join(DIR_RESOURCES)
    }

    pub fn ui_dir(&self) -> PathBuf {
        self.root.join(DIR_UI)
    }

    pub fn libs_dir(&self) -> PathBuf {
        self.root.join(DIR_LIBS)
    }

    pub fn entry_path(&self) -> PathBuf {
        self.root.join(&self.manifest.entry)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RecentStore {
    recent_projects: Vec<String>,
}

fn recent_store_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("AutoPlayIDE");
    let _ = fs::create_dir_all(&base);
    base.join("recent_projects.json")
}

pub fn load_recent_projects() -> Vec<PathBuf> {
    let p = recent_store_path();
    let Ok(text) = fs::read_to_string(&p) else {
        return Vec::new();
    };
    let Ok(store) = serde_json::from_str::<RecentStore>(&text) else {
        return Vec::new();
    };
    store
        .recent_projects
        .into_iter()
        .map(PathBuf::from)
        .filter(|dir| dir.join(PROJECT_MANIFEST).exists())
        .collect()
}

pub fn record_recent_project(project_root: &Path) {
    let mut list = load_recent_projects();
    list.retain(|p| p != project_root);
    list.insert(0, project_root.to_path_buf());
    list.truncate(10);

    let store = RecentStore {
        recent_projects: list
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&store) {
        let _ = fs::write(recent_store_path(), json);
    }
}

pub fn default_projects_parent(repo_root: &Path) -> PathBuf {
    let dir = repo_root.join("projects");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn default_ui_xml_template(layout_name: &str, title: &str) -> String {
    format!(
        r##"<?xml version="1.0" encoding="UTF-8"?>
<!--
  AutoPlay XML 界面布局 (.ui)
  在 Lua 中加载、绑定事件、展示与销毁：
    local page = ui.load("{layout_name}.ui")
    page:onClick("btn_start", function()
        local data = page:getData()
        utils.Toast("已启动: " .. tostring(data.et_keyword), -1, -1, 1500)
    end)
    page:onClick("btn_close", function() page:destroy() end)
    page:show()
-->
<Layout id="{layout_name}" title="{title}" w="660" h="-2" showTitle="true" showBottom="false">
    <Row id="row_status" gravity="center_vertical" padding="6,4,6,4">
        <TextView id="tv_status" text="状态：等待启动" textColor="#A7F3D0" textSize="15" />
    </Row>

    <Line id="line_top" h="2" color="#33FFFFFF" />

    <Row id="row_input" gravity="center_vertical">
        <TextView id="lbl_keyword" text="关键词：" textSize="14" />
        <EditText id="et_keyword" w="-1" text="" hint="请输入参数内容" />
    </Row>

    <Row id="row_options" gravity="center_vertical">
        <CheckBox id="cb_auto" text="自动循环" checked="true" autoFit="true" />
        <Spinner id="sp_mode" options="标准模式|极速模式|节能模式" selected="0" />
    </Row>

    <Line id="line_bottom" h="2" color="#33FFFFFF" />

    <Row id="row_actions" gravity="center">
        <Button id="btn_start" text="开始运行" bg="#1DB954" textColor="#0B0E11" w="240" />
        <Button id="btn_close" text="关闭界面" bg="#374151" textColor="#F3F4F6" w="240" />
    </Row>
</Layout>
"##
    )
}

fn default_main_lua_template(project_name: &str) -> String {
    format!(
        r#"-- ============================================================
-- 项目: {project_name}
-- 引擎: AutoPlay LuaJIT 2.1（模块化命名空间: motion / uiacc / vdisplay / ui / app / device / files）
-- 目录约定（运行时工作目录已自动同步）：
--   脚本: ./scripts/      -> 可直接 require("模块名") 引用同目录其他 .lua
--   界面: ./ui/           -> 存放 XML 界面布局 (.ui)，通过 ui.load("界面.ui") 加载
--   资源: ./res/          -> 存放 .rc / 找图 png / 找色配置 / txt
--   动态库: ./libs/       -> 已自动推送当前设备 ABI 对应的用户自定义 .so
-- ============================================================

local w, h, dpi, rot = device.GetDisplayInfo(0)
print(string.format("[{project_name}] 启动成功 | 设备: %s (%dx%d@%d rot=%d)", device.Model, w, h, dpi, rot))

-- 示例：读取资源目录下的 资源.rc
if files.Exists("./res/资源.rc") then
    print("[{project_name}] 已加载资源文件: ./res/资源.rc")
end

-- 示例：加载 界面/界面.ui (XML 布局)、绑定交互方法并展示
-- local page, err = ui.load("界面.ui")
-- if page then
--     page:bind({{
--         btn_start = function()
--             local cfg = page:getData()
--             page:setText("tv_status", "状态：运行中 (" .. tostring(cfg.et_keyword) .. ")")
--         end,
--         btn_close = function()
--             page:destroy()
--         end,
--     }})
--     page:show()
--     while page:isShown() do sleep(100) end
-- else
--     print("加载界面失败:", err)
-- end
"#
    )
}

pub fn user_desktop_dir() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    let desktop = PathBuf::from(profile).join("Desktop");
    if desktop.is_dir() {
        Some(desktop)
    } else {
        None
    }
}

/// 规范化项目父目录路径：去除引号与 `\\?\` 前缀，并将只读的公共桌面自动映射为用户桌面
pub fn normalize_parent_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim();
    if trimmed.is_empty() {
        return Err("请选择或输入项目保存路径".to_string());
    }

    let cleaned = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);

    if cleaned.eq_ignore_ascii_case("桌面") || cleaned.eq_ignore_ascii_case("desktop") {
        if let Some(desk) = user_desktop_dir() {
            return Ok(desk);
        }
    }

    let lower = cleaned
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    if lower == r"c:\users\public\desktop" {
        if let Some(desk) = user_desktop_dir() {
            return Ok(desk);
        }
    }

    Ok(PathBuf::from(cleaned))
}

fn format_fs_err(action: &str, path: &Path, err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        format!(
            "{} ({}): {}。提示：若 EXE 继承了 Low 完整性标签或目标目录为受保护目录，请对 autoplay-ide.exe 执行 icacls /setintegritylevel M 或换用可写路径",
            action,
            path.display(),
            err
        )
    } else {
        format!("{} ({}): {}", action, path.display(), err)
    }
}

pub fn create_project(
    parent_dir: &Path,
    raw_name: &str,
    language: ProjectLanguage,
) -> Result<ProjectContext, String> {
    let parent_dir = normalize_parent_dir(&parent_dir.to_string_lossy())?;
    let name = raw_name.trim();
    if name.is_empty() {
        return Err("请输入项目名称".to_string());
    }
    if name.contains('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('*')
        || name.contains('?')
        || name.contains('"')
        || name.contains('<')
        || name.contains('>')
        || name.contains('|')
        || name == "."
        || name == ".."
    {
        return Err("项目名称包含非法路径字符".to_string());
    }
    if !language.is_supported_now() {
        return Err(format!("{} 语言引擎即将支持，当前请选择 Lua", language.label()));
    }

    if !parent_dir.exists() {
        fs::create_dir_all(&parent_dir)
            .map_err(|e| format_fs_err("创建保存路径失败", &parent_dir, &e))?;
    } else if !parent_dir.is_dir() {
        return Err(format!("保存路径不是有效文件夹: {}", parent_dir.display()));
    }

    let project_root = parent_dir.join(name);
    if project_root.exists() {
        return Err(format!("目标目录已存在: {}", project_root.display()));
    }

    fs::create_dir(&project_root)
        .map_err(|e| format_fs_err("创建项目根目录失败", &project_root, &e))?;

    let init_result: Result<ProjectManifest, String> = (|| {
        // 1. 创建四大核心目录
        let scripts_dir = project_root.join(DIR_SCRIPTS);
        let resources_dir = project_root.join(DIR_RESOURCES);
        let ui_dir = project_root.join(DIR_UI);
        let libs_dir = project_root.join(DIR_LIBS);

        fs::create_dir(&scripts_dir)
            .map_err(|e| format_fs_err("创建脚本目录失败", &scripts_dir, &e))?;
        fs::create_dir(&resources_dir)
            .map_err(|e| format_fs_err("创建资源目录失败", &resources_dir, &e))?;
        fs::create_dir(&ui_dir)
            .map_err(|e| format_fs_err("创建界面目录失败", &ui_dir, &e))?;
        fs::create_dir(&libs_dir)
            .map_err(|e| format_fs_err("创建动态库目录失败", &libs_dir, &e))?;
        for abi in TARGET_ABIS {
            let abi_dir = libs_dir.join(abi);
            fs::create_dir(&abi_dir).map_err(|e| {
                format_fs_err(&format!("创建动态库架构目录 {} 失败", abi), &abi_dir, &e)
            })?;
        }

        // 2. 生成入口脚本 (main.lua)
        let entry_rel = format!("{}/{}", DIR_SCRIPTS, language.entry_file());
        let entry_file = scripts_dir.join(language.entry_file());
        let entry_content = default_main_lua_template(name);
        fs::write(&entry_file, entry_content)
            .map_err(|e| format_fs_err("创建入口脚本失败", &entry_file, &e))?;

        // 3. 生成默认资源包容器 资源/资源.rc（标准 ZIP，内置 compare-colors.txt / find-colors.txt / fonts.txt）
        let rc_file = resources_dir.join("资源.rc");
        crate::core::rc_archive::create_default_rc_file(&rc_file)
            .map_err(|e| format!("创建默认资源.rc失败 ({}): {}", rc_file.display(), e))?;

        // 3.5 生成默认 XML 界面布局文件 界面/界面.ui
        let ui_file = ui_dir.join("界面.ui");
        fs::write(&ui_file, default_ui_xml_template("界面", name))
            .map_err(|e| format_fs_err("创建默认界面.ui失败", &ui_file, &e))?;

        // 4. 生成项目清单 autoplay.project.json
        let manifest = ProjectManifest {
            name: name.to_string(),
            language,
            entry: entry_rel,
            version: "1.0.0".to_string(),
        };
        let manifest_json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| format!("序列化清单失败: {}", e))?;
        let manifest_file = project_root.join(PROJECT_MANIFEST);
        fs::write(&manifest_file, manifest_json)
            .map_err(|e| format_fs_err("写入项目清单失败", &manifest_file, &e))?;

        Ok(manifest)
    })();

    let manifest = match init_result {
        Ok(m) => m,
        Err(err) => {
            let _ = fs::remove_dir_all(&project_root);
            return Err(err);
        }
    };

    record_recent_project(&project_root);

    Ok(ProjectContext {
        root: project_root,
        manifest,
    })
}

pub fn open_project(project_root: &Path) -> Result<ProjectContext, String> {
    if !project_root.exists() || !project_root.is_dir() {
        return Err(format!("项目目录不存在: {}", project_root.display()));
    }
    let manifest_path = project_root.join(PROJECT_MANIFEST);
    let manifest = if manifest_path.exists() {
        let text = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("读取项目清单失败: {}", e))?;
        serde_json::from_str::<ProjectManifest>(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("解析项目清单失败: {}", e))?
    } else {
        // 兼容直接打开已有标准结构目录，自动补齐清单
        let name = project_root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "AutoPlayProject".to_string());
        let scripts_dir = project_root.join(DIR_SCRIPTS);
        if !scripts_dir.exists() {
            return Err(format!(
                "所选目录不是有效的 AutoPlay 项目（缺少 {} 或 {} 目录）",
                PROJECT_MANIFEST, DIR_SCRIPTS
            ));
        }
        ProjectManifest {
            name,
            language: ProjectLanguage::Lua,
            entry: format!("{}/main.lua", DIR_SCRIPTS),
            version: "1.0.0".to_string(),
        }
    };

    // 确保 4 大目录与 4 ABI 子目录完整
    let _ = fs::create_dir_all(project_root.join(DIR_SCRIPTS));
    let _ = fs::create_dir_all(project_root.join(DIR_RESOURCES));
    let _ = fs::create_dir_all(project_root.join(DIR_UI));
    for abi in TARGET_ABIS {
        let _ = fs::create_dir_all(project_root.join(DIR_LIBS).join(abi));
    }

    record_recent_project(project_root);
    Ok(ProjectContext {
        root: project_root.to_path_buf(),
        manifest,
    })
}

pub fn copy_so_into_abi(project: &ProjectContext, abi: &str, src_so: &Path) -> Result<PathBuf, String> {
    let fname = src_so
        .file_name()
        .ok_or_else(|| "无效的 .so 文件路径".to_string())?;
    let target_dir = project.libs_dir().join(abi);
    fs::create_dir_all(&target_dir).map_err(|e| format!("创建目标架构目录失败: {}", e))?;
    let dst = target_dir.join(fname);
    fs::copy(src_so, &dst).map_err(|e| format!("复制动态库失败: {}", e))?;
    Ok(dst)
}
