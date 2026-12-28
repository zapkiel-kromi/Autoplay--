use crate::core::state::{detect_repo_root, exe_dir, ide_root};
use serde::Deserialize;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

const DEFAULT_API_JSON: &str = include_str!("../../config/api.json");

#[derive(Debug, Clone, Deserialize)]
pub struct ApiParam {
    pub name: String,
    #[serde(default = "default_any")]
    pub ty: String,
    #[serde(default)]
    pub desc: String,
}

fn default_any() -> String {
    "any".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiEntry {
    pub module: String,
    pub name: String,
    #[serde(default)]
    pub signature: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub params: Vec<ApiParam>,
    #[serde(default)]
    pub returns: String,
    #[serde(default)]
    pub example: String,
    #[serde(default)]
    pub insert_code: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiGlobalFn {
    pub name: String,
    #[serde(default)]
    pub params: Vec<ApiParam>,
    #[serde(default)]
    pub returns: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiConstant {
    pub module: String,
    pub name: String,
    #[serde(default = "default_any")]
    pub ty: String,
    #[serde(default)]
    pub desc: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiClassField {
    pub name: String,
    #[serde(default = "default_any")]
    pub ty: String,
    #[serde(default)]
    pub desc: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiClassDef {
    pub name: String,
    #[serde(default)]
    pub prefixes: Vec<String>,
    #[serde(default)]
    pub fields: Vec<ApiClassField>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawApiCategory {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub entries: Vec<ApiEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawApiConfig {
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub globals: Vec<ApiGlobalFn>,
    #[serde(default)]
    pub classes: Vec<ApiClassDef>,
    #[serde(default)]
    pub constants: Vec<ApiConstant>,
    #[serde(default)]
    pub categories: Vec<RawApiCategory>,
}

#[derive(Debug, Clone)]
pub struct ApiCategory {
    pub id: String,
    pub title: String,
    pub entries: Vec<Arc<ApiEntry>>,
}

#[derive(Debug, Clone)]
pub struct ApiRegistry {
    pub config_path: PathBuf,
    pub modules: Vec<String>,
    pub globals: Vec<ApiGlobalFn>,
    pub classes: Vec<ApiClassDef>,
    pub constants: Vec<ApiConstant>,
    pub categories: Vec<ApiCategory>,
}

impl ApiRegistry {
    pub fn total_entries(&self) -> usize {
        self.categories.iter().map(|c| c.entries.len()).sum()
    }

    /// 根据前缀（如 "page:" / "obj:"）归一化到 LuaLS @class 名
    pub fn resolve_class_method(&self, name: &str) -> Option<String> {
        for cls in &self.classes {
            for pfx in &cls.prefixes {
                if let Some(rest) = name.strip_prefix(pfx.as_str()) {
                    return Some(format!("{}:{}", cls.name, rest));
                }
            }
        }
        None
    }
}

/// 解析外部可编辑的 config/api.json 路径（优先 exe 同级 config/api.json，不存在时自动释出默认模板）
pub fn resolve_api_config_path() -> PathBuf {
    if let Some(ed) = exe_dir() {
        let p = ed.join("config").join("api.json");
        if p.exists() {
            return p;
        }
    }
    let repo = detect_repo_root();
    let dev_p = ide_root(&repo).join("config").join("api.json");
    if dev_p.exists() {
        return dev_p;
    }
    let root_p = repo.join("config").join("api.json");
    if root_p.exists() {
        return root_p;
    }
    // 首次运行时在 exe 同级自动释放 config/api.json，方便用户直接编辑
    if let Some(ed) = exe_dir() {
        let target = ed.join("config").join("api.json");
        if let Some(par) = target.parent() {
            let _ = fs::create_dir_all(par);
        }
        let _ = fs::write(&target, DEFAULT_API_JSON);
        return target;
    }
    dev_p
}

fn parse_registry(json_text: &str, config_path: PathBuf) -> Result<ApiRegistry, String> {
    let raw: RawApiConfig =
        serde_json::from_str(json_text).map_err(|e| format!("解析 api.json 失败: {}", e))?;

    let mut modules = raw.modules;
    let mut categories = Vec::with_capacity(raw.categories.len());

    for rc in raw.categories {
        let mut entries = Vec::with_capacity(rc.entries.len());
        for mut e in rc.entries {
            if !e.module.is_empty() && !modules.iter().any(|m| m == &e.module) {
                modules.push(e.module.clone());
            }
            if e.signature.trim().is_empty() {
                let ps: Vec<&str> = e.params.iter().map(|p| p.name.as_str()).collect();
                if e.returns.trim().is_empty() || e.returns == "void" {
                    e.signature = format!("{}({})", e.name, ps.join(", "));
                } else {
                    e.signature = format!("{}({}) -> {}", e.name, ps.join(", "), e.returns);
                }
            }
            if e.insert_code.trim().is_empty() {
                let ps: Vec<&str> = e.params.iter().map(|p| p.name.as_str()).collect();
                e.insert_code = format!("{}({})", e.name, ps.join(", "));
            }
            if e.example.trim().is_empty() {
                e.example = e.insert_code.clone();
            }
            entries.push(Arc::new(e));
        }
        categories.push(ApiCategory {
            id: rc.id,
            title: rc.title,
            entries,
        });
    }

    Ok(ApiRegistry {
        config_path,
        modules,
        globals: raw.globals,
        classes: raw.classes,
        constants: raw.constants,
        categories,
    })
}

fn load_from_disk_or_default() -> ApiRegistry {
    let path = resolve_api_config_path();
    if let Ok(txt) = fs::read_to_string(&path) {
        if let Ok(reg) = parse_registry(&txt, path.clone()) {
            return reg;
        }
    }
    parse_registry(DEFAULT_API_JSON, path).expect("内置默认 config/api.json 必须合法")
}

static REGISTRY: OnceLock<RwLock<Arc<ApiRegistry>>> = OnceLock::new();

pub fn api_registry() -> Arc<ApiRegistry> {
    let lock = REGISTRY.get_or_init(|| RwLock::new(Arc::new(load_from_disk_or_default())));
    lock.read().unwrap().clone()
}

/// 热重载外部 config/api.json（编辑保存 api.json 后调用，零重启更新补全与 LuaLS 注解）
pub fn reload_api_registry() -> Result<(PathBuf, usize), String> {
    let path = resolve_api_config_path();
    let txt = fs::read_to_string(&path)
        .map_err(|e| format!("读取 {} 失败: {}", path.display(), e))?;
    let reg = parse_registry(&txt, path.clone())?;
    let count = reg.total_entries();
    let lock = REGISTRY.get_or_init(|| RwLock::new(Arc::new(reg.clone())));
    if let Ok(mut guard) = lock.write() {
        *guard = Arc::new(reg);
    }
    Ok((path, count))
}
