use crate::core::snippets::{api_registry, ApiEntry};
use crate::core::state::{find_lua_ls_path, hidden_command};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Module,
    Function,
    Method,
    Field,
    Variable,
    Keyword,
    Snippet,
}

impl CompletionKind {
    pub fn badge(self) -> &'static str {
        match self {
            CompletionKind::Module => "M",
            CompletionKind::Function => "F",
            CompletionKind::Method => "m",
            CompletionKind::Field => "p",
            CompletionKind::Variable => "v",
            CompletionKind::Keyword => "K",
            CompletionKind::Snippet => "S",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompletionItem {
    pub label: String,
    pub insert_text: String,
    pub detail: String,
    pub doc: String,
    pub kind: CompletionKind,
    pub score: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagSeverity {
    Error,
    Warning,
    Info,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct DiagnosticItem {
    pub line: usize,     // 1-based
    pub col: usize,      // 1-based
    pub end_col: usize,  // 1-based
    pub severity: DiagSeverity,
    pub message: String,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct SignatureHint {
    pub api: Arc<ApiEntry>,
    pub active_param: usize,
}

#[derive(Debug, Clone)]
pub enum DefinitionTarget {
    FileLocation { path: PathBuf, line: usize },
    BuiltinApi(Arc<ApiEntry>),
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum LspEvent {
    Status { online: bool, label: String },
    Diagnostics { path: PathBuf, items: Vec<DiagnosticItem> },
    Completions { req_id: u64, items: Vec<CompletionItem> },
    Hover { text: String },
}

// ==================== 1. 自动生成完整 EmmyLua 注解库（喂给官方 lua-language-server） ====================

const DISABLED_LUALS_DIAGS: &[&str] = &[
    "lowercase-global",
    "undefined-doc-name",
    "need-check-nil",
    "param-type-mismatch",
    "missing-parameter",
    "redundant-parameter",
];

fn collect_diag_globals() -> Vec<String> {
    let reg = api_registry();
    let mut diag_globals: Vec<String> = Vec::new();
    for m in &reg.modules {
        if !m.is_empty() && !diag_globals.iter().any(|g| g == m) {
            diag_globals.push(m.clone());
        }
    }
    for gfn in &reg.globals {
        if !gfn.name.is_empty() && !diag_globals.iter().any(|g| g == &gfn.name) {
            diag_globals.push(gfn.name.clone());
        }
    }
    diag_globals
}

pub fn generate_autoplay_emmy_stubs(stubs_dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(stubs_dir).map_err(|e| format!("创建 Lua 注解目录失败: {}", e))?;
    let out_file = stubs_dir.join("autoplay_api.lua");
    let reg = api_registry();

    let mut s = String::with_capacity(64 * 1024);
    s.push_str("---@meta\n");
    s.push_str(&format!(
        "-- AutoPlay Studio 从 {} 自动生成的 EmmyLua/LuaLS 平台接口定义\n\n",
        reg.config_path.display()
    ));

    // 基础数据结构类声明
    s.push_str(
        r##"---@class Rect
---@field Left integer 矩形左边界
---@field Top integer 矩形上边界
---@field Right integer 矩形右边界
---@field Bottom integer 矩形下边界
---@field CenterX integer 中心 X 坐标
---@field CenterY integer 中心 Y 坐标
---@field Width integer 宽度
---@field Height integer 高度

---@class OcrResult
---@field X integer 左上角 X
---@field Y integer 左上角 Y
---@field Width integer 宽度
---@field Height integer 高度
---@field Label string 识别到的文本
---@field Score number 置信度 (0.0 ~ 1.0)
---@field CenterX integer 中心 X
---@field CenterY integer 中心 Y

---@class YoloResult
---@field X integer 检测框左上角 X
---@field Y integer 检测框左上角 Y
---@field Width integer 宽度
---@field Height integer 高度
---@field Label string 类别标签
---@field Score number 置信度 (0.0 ~ 1.0)
---@field CenterX integer 中心 X
---@field CenterY integer 中心 Y

---@class Point
---@field x integer X 坐标
---@field y integer Y 坐标

---@class TextItem
---@field TextColor string 颜色，如 "#FFFFFF"
---@field Text string 文本内容

---@class IntentOptions
---@field Action? string
---@field Type? string
---@field Data? string
---@field Category? string[]
---@field PackageName? string
---@field Extras? table<string, string>
---@field Flags? string[]

"##,
    );

    // 动态声明配置中的全部对象句柄类及其字段
    for cls in &reg.classes {
        s.push_str(&format!("---@class {}\n", cls.name));
        for fld in &cls.fields {
            s.push_str(&format!(
                "---@field {} {} {}\n",
                fld.name,
                fld.ty,
                fld.desc.replace('\n', " ")
            ));
        }
        s.push_str(&format!("local {} = {{}}\n\n", cls.name));
    }

    // 动态声明全局函数（如 sleep）
    for gfn in &reg.globals {
        if !gfn.summary.is_empty() {
            s.push_str(&format!("---{}\n", gfn.summary.replace('\n', " ")));
        }
        let mut pnames = Vec::new();
        for p in &gfn.params {
            let clean = p.name.trim_end_matches('?').replace("...", "vararg");
            let opt = if p.name.ends_with('?') { "?" } else { "" };
            s.push_str(&format!(
                "---@param {}{} {} {}\n",
                clean,
                opt,
                map_param_type(&p.ty),
                p.desc.replace('\n', " ")
            ));
            pnames.push(clean);
        }
        if !gfn.returns.is_empty() && gfn.returns != "void" {
            s.push_str(&format!("---@return {}\n", gfn.returns));
        }
        s.push_str(&format!("function {}({}) end\n\n", gfn.name, pnames.join(", ")));
    }

    // 动态声明全部全局模块（新增模块只需写入 config/api.json）
    let mut diag_globals: Vec<String> = Vec::new();
    for m in &reg.modules {
        if !m.is_empty() {
            if m != "ffi" {
                s.push_str(&format!("{} = {{}}\n", m));
            }
            if !diag_globals.iter().any(|g| g == m) {
                diag_globals.push(m.clone());
            }
        }
    }
    for gfn in &reg.globals {
        if !diag_globals.iter().any(|g| g == &gfn.name) {
            diag_globals.push(gfn.name.clone());
        }
    }
    s.push('\n');

    // 动态声明模块只读字段与常量（device.* / motion.KEYCODE_* 等）
    for c in &reg.constants {
        if !c.desc.is_empty() {
            s.push_str(&format!("---{}\n", c.desc.replace('\n', " ")));
        }
        let default_val = if c.ty == "integer" || c.ty == "number" {
            "0"
        } else if c.ty == "boolean" {
            "false"
        } else {
            "nil"
        };
        s.push_str(&format!(
            "---@type {}\n{}.{} = {}\n",
            c.ty, c.module, c.name, default_val
        ));
    }
    s.push('\n');

    // 按 config/api.json 自动生成每一个函数与类方法注解
    let mut emitted: HashSet<String> = HashSet::new();
    for cat in &reg.categories {
        if cat.id == "ffi" {
            continue;
        }
        s.push_str(&format!("-- ==================== {} ====================\n", cat.title));
        for entry in &cat.entries {
            let name = entry.name.as_str();
            if !emitted.insert(name.to_string()) {
                continue;
            }
            if !name.contains('.') && !name.contains(':') {
                continue;
            }
            if name.starts_with("device.") && !entry.signature.contains('(') {
                continue;
            }
            let lua_fn_name = reg
                .resolve_class_method(name)
                .unwrap_or_else(|| name.to_string());

            s.push_str(&format!("---{}\n", entry.summary.replace('\n', " ")));
            let mut param_names: Vec<String> = Vec::new();
            for p in &entry.params {
                let clean = p
                    .name
                    .trim_end_matches('?')
                    .replace("...", "vararg")
                    .replace([' ', ','], "_");
                let lua_ty = map_param_type(&p.ty);
                let opt = if p.name.ends_with('?') { "?" } else { "" };
                s.push_str(&format!(
                    "---@param {}{} {} {}\n",
                    clean,
                    opt,
                    lua_ty,
                    p.desc.replace('\n', " ")
                ));
                param_names.push(clean);
            }
            let ret_ty = infer_emmy_return(name, &entry.returns);
            if !ret_ty.is_empty() {
                s.push_str(&format!("---@return {}\n", ret_ty));
            }
            s.push_str(&format!(
                "function {}({}) end\n\n",
                lua_fn_name,
                param_names.join(", ")
            ));
        }
    }

    std::fs::write(&out_file, s.as_bytes()).map_err(|e| format!("写入 Lua 注解文件失败: {}", e))?;

    // 同时生成 .luarc.json 供 lua-language-server --configpath 启动时直接加载
    let stubs_posix = stubs_dir.to_string_lossy().replace('\\', "/");
    let luarc = json!({
        "runtime.version": "LuaJIT",
        "workspace.library": [stubs_posix],
        "workspace.checkThirdParty": false,
        "workspace.preloadFileSize": 1000,
        "workspace.ignoreDir": [
            "tools", "runtime", "third_party", "build",
            "dist", "target", ".git", "node_modules",
            "libs", "res", "动态库", "资源"
        ],
        "diagnostics.libraryFiles": "Disable",
        "diagnostics.workspaceRate": 25,
        "diagnostics.globals": diag_globals,
        "diagnostics.disable": DISABLED_LUALS_DIAGS,
        "completion.callSnippet": "Disable"
    });
    let luarc_file = stubs_dir.join(".luarc.json");
    let _ = std::fs::write(
        &luarc_file,
        serde_json::to_string_pretty(&luarc).unwrap_or_default(),
    );

    Ok(out_file)
}

fn map_param_type(ty: &str) -> &'static str {
    let t = ty.to_lowercase();
    if t.contains("image") {
        "Image"
    } else if t.contains("textitem") {
        "TextItem[]"
    } else if t.contains("intent") {
        "IntentOptions"
    } else if t.contains("bool") {
        "boolean"
    } else if t.contains("int") {
        "integer"
    } else if t.contains("float") || t.contains("number") {
        "number"
    } else if t.contains("func") {
        "function"
    } else if t.contains("table") || t.contains("array") {
        "table"
    } else if t.contains("string") || t.contains("bytes") {
        "string"
    } else {
        "any"
    }
}

fn infer_emmy_return(name: &str, ret: &str) -> &'static str {
    match name {
        "ppocr.New" => "Ppocr|nil, string?",
        "ocr:Ocr" | "ocr:OcrFromImage" | "ocr:OcrFromBase64" | "ocr:OcrFromPath" => "OcrResult[]",
        "yolo.New" => "Yolo|nil, string?",
        "detector:Detect"
        | "detector:DetectFromImage"
        | "detector:DetectFromBase64"
        | "detector:DetectFromPath" => "YoloResult[]",
        "uiacc.New" => "Uiacc",
        "acc:WaitFor" | "acc:FindOnce" | "obj:GetParent" | "obj:GetChild" => "UiObject|nil",
        "acc:Find" | "obj:GetChildren" => "UiObject[]",
        "obj:GetBounds" | "obj:GetBoundsInParent" => "Rect",
        "hud.New" => "HUD",
        "vdisplay.Create" => "Vdisplay|nil",
        "ui.load" | "ui.loadXml" | "ui.showLayout" => "UiLayout|nil, string?",
        "page:onClick" | "page:onChange" | "page:onClose" | "page:onBack" | "page:bind" => "UiLayout",
        "thread.start" | "thread.startFile" => "Thread",
        "thread.lock" => "Lock",
        "thread.channel" => "Channel",
        "images.CaptureScreen"
        | "images.ReadFromPath"
        | "images.ReadFromBase64"
        | "images.ReadFromBytes"
        | "images.ToNrgba"
        | "images.Clip"
        | "images.Resize"
        | "images.Rotate"
        | "images.Grayscale"
        | "images.ApplyThreshold"
        | "images.ApplyAdaptiveThreshold"
        | "images.ApplyBinarization" => "Image|nil",
        _ if name.starts_with("acc:") => "Uiacc",
        _ if name.starts_with("h:Set") || name == "h:Show" || name == "h:Hide" => "HUD",
        _ if ret.starts_with("bool") => "boolean",
        _ if ret.starts_with("int") => "integer",
        _ if ret.starts_with("string") => "string",
        _ if ret == "void" => "",
        _ => "any",
    }
}

// ==================== 2. 真实 LuaLS JSON-RPC 2.0 后台客户端 ====================

pub fn path_to_file_uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let clean = s.strip_prefix("//?/").unwrap_or(&s);
    if clean.starts_with('/') {
        format!("file://{}", clean)
    } else {
        format!("file:///{}", clean)
    }
}

pub fn file_uri_to_path(uri: &str) -> PathBuf {
    let raw = uri.strip_prefix("file:///").or_else(|| uri.strip_prefix("file://")).unwrap_or(uri);
    // 简易 percent-decode（处理 %3A 和中文路径 UTF-8）
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex_str, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&out).replace('/', "\\");
    PathBuf::from(decoded)
}

pub struct LuaLspClient {
    write_tx: Option<Sender<String>>,
    event_rx: Receiver<LspEvent>,
    child: Arc<Mutex<Option<Child>>>,
    next_id: u64,
    pending_kind: Arc<Mutex<HashMap<u64, &'static str>>>,
    opened_docs: HashMap<PathBuf, i32>,
    pub online: bool,
    pub status_label: String,
    workspace_root: PathBuf,
}

impl LuaLspClient {
    pub fn start(workspace_root: PathBuf, ctx: eframe::egui::Context) -> Self {
        let (event_tx, event_rx) = mpsc::channel::<LspEvent>();
        let pending_kind: Arc<Mutex<HashMap<u64, &'static str>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let child_holder: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

        // 总是先生成最新 AutoPlay EmmyLua 注解与 .luarc.json
        let stubs_dir = std::env::temp_dir().join("autoplay_studio_lua_stubs");
        let _ = generate_autoplay_emmy_stubs(&stubs_dir);
        let luarc_path = stubs_dir.join(".luarc.json");

        let Some(ls_exe) = find_lua_ls_path() else {
            return Self {
                write_tx: None,
                event_rx,
                child: child_holder,
                next_id: 1,
                pending_kind,
                opened_docs: HashMap::new(),
                online: false,
                status_label: "内置 Lua 语义引擎".to_string(),
                workspace_root,
            };
        };

        let mut cmd = hidden_command(&ls_exe);
        cmd.arg("--locale=zh-cn");
        if luarc_path.exists() {
            cmd.arg(format!("--configpath={}", luarc_path.display()));
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => {
                return Self {
                    write_tx: None,
                    event_rx,
                    child: child_holder,
                    next_id: 1,
                    pending_kind,
                    opened_docs: HashMap::new(),
                    online: false,
                    status_label: "内置 Lua 语义引擎".to_string(),
                    workspace_root,
                };
            }
        };

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        if let Ok(mut g) = child_holder.lock() {
            *g = Some(child);
        }

        let (write_tx, write_rx) = mpsc::channel::<String>();

        // 写线程：严格按 Content-Length 头发送 JSON-RPC 2.0 报文
        if let Some(mut sin) = stdin {
            thread::spawn(move || {
                while let Ok(payload) = write_rx.recv() {
                    let header = format!("Content-Length: {}\r\n\r\n", payload.len());
                    if sin.write_all(header.as_bytes()).is_err()
                        || sin.write_all(payload.as_bytes()).is_err()
                        || sin.flush().is_err()
                    {
                        break;
                    }
                }
            });
        }

        // 读线程：解析 LuaLS 推送的 Diagnostics / Completions / Hover
        if let Some(sout) = stdout {
            let ev_tx = event_tx.clone();
            let pending = pending_kind.clone();
            let ctx_r = ctx.clone();
            let w_tx = write_tx.clone();
            let stubs_str = stubs_dir.to_string_lossy().replace('\\', "/");
            let diag_globals = collect_diag_globals();
            thread::spawn(move || {
                let mut reader = BufReader::new(sout);
                loop {
                    let mut content_len: usize = 0;
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) => return,
                            Ok(_) => {
                                let t = line.trim();
                                if t.is_empty() {
                                    break;
                                }
                                if let Some(v) = t.strip_prefix("Content-Length:") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                            Err(_) => return,
                        }
                    }
                    if content_len == 0 || content_len > 32 * 1024 * 1024 {
                        continue;
                    }
                    let mut body = vec![0u8; content_len];
                    if reader.read_exact(&mut body).is_err() {
                        break;
                    }
                    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
                        continue;
                    };

                    let lua_settings = json!({
                        "runtime": { "version": "LuaJIT" },
                        "workspace": {
                            "library": [stubs_str],
                            "checkThirdParty": false,
                            "preloadFileSize": 1000,
                            "ignoreDir": [
                                "tools", "runtime", "third_party", "build",
                                "dist", "target", ".git", "node_modules",
                                "libs", "res", "动态库", "资源"
                            ]
                        },
                        "diagnostics": {
                            "libraryFiles": "Disable",
                            "workspaceRate": 25,
                            "globals": diag_globals,
                            "disable": DISABLED_LUALS_DIAGS
                        },
                        "completion": { "callSnippet": "Disable" }
                    });

                    // 处理服务端发来的请求 (同时包含 id 与 method，如 workspace/configuration)
                    if msg.get("id").is_some() && msg.get("method").is_some() {
                        let req_id = msg.get("id").cloned().unwrap_or(json!(null));
                        let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
                        if method == "workspace/configuration" {
                            let items_len = msg
                                .pointer("/params/items")
                                .and_then(|v| v.as_array())
                                .map(|a| a.len())
                                .unwrap_or(1);
                            let mut results = Vec::with_capacity(items_len);
                            for idx in 0..items_len {
                                let section = msg
                                    .pointer(&format!("/params/items/{}/section", idx))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if section == "Lua" {
                                    results.push(lua_settings.clone());
                                } else if section.is_empty() {
                                    results.push(json!({ "Lua": lua_settings.clone() }));
                                } else {
                                    results.push(json!(null));
                                }
                            }
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": req_id,
                                "result": results
                            });
                            let _ = w_tx.send(resp.to_string());
                        } else {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": req_id,
                                "result": null
                            });
                            let _ = w_tx.send(resp.to_string());
                        }
                        continue;
                    }

                    // 处理响应 (id)
                    if let Some(id) = msg.get("id").and_then(|v| v.as_u64()) {
                        let kind = pending.lock().ok().and_then(|mut m| m.remove(&id));
                        if kind == Some("initialize") {
                            let init_notif = json!({
                                "jsonrpc": "2.0",
                                "method": "initialized",
                                "params": {}
                            });
                            let _ = w_tx.send(init_notif.to_string());

                            let cfg_notif = json!({
                                "jsonrpc": "2.0",
                                "method": "workspace/didChangeConfiguration",
                                "params": {
                                    "settings": {
                                        "Lua": lua_settings
                                    }
                                }
                            });
                            let _ = w_tx.send(cfg_notif.to_string());

                            let _ = ev_tx.send(LspEvent::Status {
                                online: true,
                                label: "LuaLS 3.19 · 就绪".to_string(),
                            });
                            ctx_r.request_repaint();
                        } else if kind == Some("completion") {
                            if let Some(res) = msg.get("result") {
                                let arr = res
                                    .get("items")
                                    .and_then(|v| v.as_array())
                                    .or_else(|| res.as_array());
                                if let Some(items_json) = arr {
                                    let mut out = Vec::new();
                                    for it in items_json.iter().take(60) {
                                        let Some(label) = it.get("label").and_then(|v| v.as_str()) else {
                                            continue;
                                        };
                                        let insert = it
                                            .get("insertText")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or(label)
                                            .to_string();
                                        let detail = it
                                            .get("detail")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_string();
                                        let doc = it
                                            .get("documentation")
                                            .and_then(|d| {
                                                d.as_str()
                                                    .or_else(|| d.get("value").and_then(|v| v.as_str()))
                                            })
                                            .unwrap_or("")
                                            .to_string();
                                        let lkind = match it.get("kind").and_then(|v| v.as_u64()).unwrap_or(1) {
                                            2 => CompletionKind::Method,
                                            3 => CompletionKind::Function,
                                            5 | 10 => CompletionKind::Field,
                                            6 => CompletionKind::Variable,
                                            9 => CompletionKind::Module,
                                            14 => CompletionKind::Keyword,
                                            15 => CompletionKind::Snippet,
                                            _ => CompletionKind::Variable,
                                        };
                                        out.push(CompletionItem {
                                            label: label.to_string(),
                                            insert_text: insert,
                                            detail,
                                            doc,
                                            kind: lkind,
                                            score: 50,
                                        });
                                    }
                                    let _ = ev_tx.send(LspEvent::Completions { req_id: id, items: out });
                                    ctx_r.request_repaint();
                                }
                            }
                        } else if kind == Some("hover") {
                            if let Some(contents) = msg.get("result").and_then(|r| r.get("contents")) {
                                let txt = contents
                                    .as_str()
                                    .or_else(|| contents.get("value").and_then(|v| v.as_str()))
                                    .unwrap_or("")
                                    .trim()
                                    .to_string();
                                if !txt.is_empty() {
                                    let _ = ev_tx.send(LspEvent::Hover { text: txt });
                                    ctx_r.request_repaint();
                                }
                            }
                        }
                        continue;
                    }

                    // 处理服务端通知 (method)
                    if let Some(method) = msg.get("method").and_then(|v| v.as_str()) {
                        if method == "textDocument/publishDiagnostics" {
                            if let Some(params) = msg.get("params") {
                                let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                                let path = file_uri_to_path(uri);
                                let mut diags = Vec::new();
                                if let Some(arr) = params.get("diagnostics").and_then(|v| v.as_array()) {
                                    for d in arr {
                                        let line = d
                                            .pointer("/range/start/line")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(0) as usize
                                            + 1;
                                        let col = d
                                            .pointer("/range/start/character")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(0) as usize
                                            + 1;
                                        let end_col = d
                                            .pointer("/range/end/character")
                                            .and_then(|v| v.as_u64())
                                            .unwrap_or(col as u64)
                                            as usize
                                            + 1;
                                        let sev = match d.get("severity").and_then(|v| v.as_u64()).unwrap_or(2) {
                                            1 => DiagSeverity::Error,
                                            2 => DiagSeverity::Warning,
                                            _ => DiagSeverity::Info,
                                        };
                                        let message = d
                                            .get("message")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_string();
                                        if !message.is_empty() {
                                            diags.push(DiagnosticItem {
                                                line,
                                                col,
                                                end_col: end_col.max(col + 1),
                                                severity: sev,
                                                message,
                                                source: "LuaLS".to_string(),
                                            });
                                        }
                                    }
                                }
                                let _ = ev_tx.send(LspEvent::Diagnostics { path, items: diags });
                                ctx_r.request_repaint();
                            }
                        }
                    }
                }
            });
        }

        let mut client = Self {
            write_tx: Some(write_tx),
            event_rx,
            child: child_holder,
            next_id: 1,
            pending_kind,
            opened_docs: HashMap::new(),
            online: false,
            status_label: "LuaLS 启动中...".to_string(),
            workspace_root,
        };
        client.send_initialize();
        client
    }

    fn send_initialize(&mut self) {
        let id = self.alloc_id("initialize");
        let root_uri = path_to_file_uri(&self.workspace_root);
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "rootUri": root_uri,
                "capabilities": {
                    "workspace": {
                        "configuration": true,
                        "didChangeConfiguration": { "dynamicRegistration": false }
                    },
                    "textDocument": {
                        "completion": { "completionItem": { "snippetSupport": false } },
                        "hover": { "contentFormat": ["plaintext"] },
                        "publishDiagnostics": {}
                    }
                },
                "workspaceFolders": [{ "uri": root_uri, "name": "AutoPlayProject" }]
            }
        });
        self.send_raw(&req);
    }

    fn alloc_id(&mut self, kind: &'static str) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        if let Ok(mut m) = self.pending_kind.lock() {
            m.insert(id, kind);
        }
        id
    }

    fn send_raw(&self, val: &Value) {
        if let Some(tx) = &self.write_tx {
            let _ = tx.send(val.to_string());
        }
    }

    pub fn sync_document(&mut self, path: &Path, text: &str) {
        if self.write_tx.is_none() || path.extension().and_then(|e| e.to_str()) != Some("lua") {
            return;
        }
        let uri = path_to_file_uri(path);
        if let Some(ver) = self.opened_docs.get_mut(path) {
            *ver += 1;
            let notif = json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri, "version": *ver },
                    "contentChanges": [{ "text": text }]
                }
            });
            self.send_raw(&notif);
        } else {
            self.opened_docs.insert(path.to_path_buf(), 1);
            let notif = json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "lua",
                        "version": 1,
                        "text": text
                    }
                }
            });
            self.send_raw(&notif);
        }
    }

    pub fn notify_saved(&self, path: &Path, text: &str) {
        if self.write_tx.is_none() || path.extension().and_then(|e| e.to_str()) != Some("lua") {
            return;
        }
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didSave",
            "params": {
                "textDocument": { "uri": path_to_file_uri(path) },
                "text": text
            }
        });
        self.send_raw(&notif);
    }

    pub fn request_completion(&mut self, path: &Path, line0: usize, col0: usize) -> Option<u64> {
        if !self.online || self.write_tx.is_none() {
            return None;
        }
        let id = self.alloc_id("completion");
        let req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "textDocument/completion",
            "params": {
                "textDocument": { "uri": path_to_file_uri(path) },
                "position": { "line": line0, "character": col0 }
            }
        });
        self.send_raw(&req);
        Some(id)
    }

    pub fn poll_events(&mut self) -> Vec<LspEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            if let LspEvent::Status { online, ref label } = ev {
                self.online = online;
                self.status_label = label.clone();
            }
            out.push(ev);
        }
        out
    }

    pub fn shutdown(&mut self) {
        if self.write_tx.is_some() {
            let notif = json!({ "jsonrpc": "2.0", "method": "exit", "params": {} });
            self.send_raw(&notif);
            self.write_tx = None;
        }
        if let Ok(mut g) = self.child.lock() {
            if let Some(mut ch) = g.take() {
                let _ = ch.kill();
                let _ = ch.wait();
            }
        }
    }

    pub fn restart_for_workspace(&mut self, new_root: PathBuf, ctx: eframe::egui::Context) {
        self.shutdown();
        *self = Self::start(new_root, ctx);
    }
}

impl Drop for LuaLspClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ==================== 3. 零延迟内置 Lua 语义分析、类型推导与补全引擎 ====================

pub fn char_idx_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

pub fn byte_to_char_idx(s: &str, byte_idx: usize) -> usize {
    s[..byte_idx.min(s.len())].chars().count()
}

pub fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// 推导当前文件内所有局部变量与函数的类型（如 local ocr = ppocr.New("v6") -> ocr: "ocr"）
fn infer_local_var_types(text: &str) -> (HashMap<String, &'static str>, Vec<(String, String)>) {
    let mut types: HashMap<String, &'static str> = HashMap::new();
    let mut symbols: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("--") || t.is_empty() {
            continue;
        }
        // function foo(...) / local function foo(...)
        if let Some(rest) = t
            .strip_prefix("local function ")
            .or_else(|| t.strip_prefix("function "))
        {
            if let Some(paren) = rest.find('(') {
                let name = rest[..paren].trim();
                let sig = rest.trim();
                if !name.is_empty() && seen.insert(name.to_string()) {
                    symbols.push((name.to_string(), format!("function {}", sig)));
                }
            }
            continue;
        }
        // local a, b = expr  或  a = expr
        let assign_body = t.strip_prefix("local ").unwrap_or(t);
        if let Some(eq_pos) = assign_body.find('=') {
            // 排除 == / ~= / <= / >=
            let bytes = assign_body.as_bytes();
            let is_cmp = (eq_pos + 1 < bytes.len() && bytes[eq_pos + 1] == b'=')
                || (eq_pos > 0 && matches!(bytes[eq_pos - 1], b'~' | b'<' | b'>' | b'='));
            if !is_cmp {
                let lhs = assign_body[..eq_pos].trim();
                let rhs = assign_body[eq_pos + 1..].trim();
                let first_var = lhs.split(',').next().unwrap_or("").trim();
                if !first_var.is_empty()
                    && first_var.chars().all(is_ident_char)
                    && !first_var.chars().next().unwrap().is_ascii_digit()
                {
                    if seen.insert(first_var.to_string()) {
                        symbols.push((first_var.to_string(), "local".to_string()));
                    }
                    if let Some(inferred) = infer_expr_type(rhs) {
                        types.insert(first_var.to_string(), inferred);
                    }
                }
            }
        }
        // for _, item in ipairs(ocr:Ocr(...)) / detector:Detect(...) / acc:Find()
        if t.starts_with("for ") {
            if let Some(in_pos) = t.find(" in ") {
                let vars = &t[4..in_pos];
                let iter_expr = &t[in_pos + 4..];
                let loop_var = vars
                    .split(',')
                    .last()
                    .map(|v| v.trim())
                    .unwrap_or("");
                if !loop_var.is_empty() && loop_var != "_" && loop_var.chars().all(is_ident_char) {
                    if seen.insert(loop_var.to_string()) {
                        symbols.push((loop_var.to_string(), "loop var".to_string()));
                    }
                    if iter_expr.contains(":Ocr") {
                        types.insert(loop_var.to_string(), "ocr_result");
                    } else if iter_expr.contains(":Detect") {
                        types.insert(loop_var.to_string(), "yolo_result");
                    } else if iter_expr.contains(":Find(") || iter_expr.contains(":GetChildren") {
                        types.insert(loop_var.to_string(), "obj");
                    }
                }
            }
        }
    }

    (types, symbols)
}

fn infer_expr_type(rhs: &str) -> Option<&'static str> {
    if rhs.starts_with("ppocr.New") {
        Some("ocr")
    } else if rhs.starts_with("yolo.New") {
        Some("detector")
    } else if rhs.starts_with("uiacc.New") {
        Some("acc")
    } else if rhs.contains(":FindOnce") || rhs.contains(":WaitFor") || rhs.contains(":GetParent") || rhs.contains(":GetChild(") {
        Some("obj")
    } else if rhs.contains(":GetBounds") {
        Some("rect")
    } else if rhs.starts_with("hud.New") {
        Some("h")
    } else if rhs.starts_with("vdisplay.Create") {
        Some("v")
    } else if rhs.starts_with("ui.load") || rhs.starts_with("ui.showLayout") {
        Some("page")
    } else if rhs.starts_with("images.CaptureScreen")
        || rhs.starts_with("images.ReadFrom")
        || rhs.starts_with("images.Clip")
        || rhs.starts_with("images.Resize")
        || rhs.starts_with("images.Rotate")
        || rhs.starts_with("images.Grayscale")
        || rhs.starts_with("images.ToNrgba")
        || rhs.starts_with("images.Apply")
    {
        Some("img")
    } else {
        None
    }
}

fn fuzzy_score(candidate: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(100);
    }
    let cl = candidate.to_ascii_lowercase();
    let ql = query.to_ascii_lowercase();
    if cl == ql {
        return Some(500);
    }
    if cl.starts_with(&ql) {
        return Some(350 - (cl.len() as i32));
    }
    if let Some(pos) = cl.find(&ql) {
        return Some(220 - pos as i32);
    }
    // 子序列匹配（如 "fmc" 匹配 "FindMultiColors"）
    let mut qi = ql.chars().peekable();
    let mut score = 120;
    for (idx, ch) in cl.chars().enumerate() {
        if qi.peek() == Some(&ch) {
            qi.next();
            if idx == 0 {
                score += 20;
            }
        }
    }
    if qi.peek().is_none() {
        Some(score - (cl.len() as i32 / 2))
    } else {
        None
    }
}

/// 返回 (替换起始 char_idx, 补全候选项列表)
pub fn instant_completions(
    text: &str,
    cursor_char_idx: usize,
    extra_project_symbols: &[(String, String)],
) -> (usize, Vec<CompletionItem>) {
    let byte_pos = char_idx_to_byte(text, cursor_char_idx);
    let prefix_slice = &text[..byte_pos];

    // 向前扫出当前正在输入的标识符 prefix
    let mut start_byte = byte_pos;
    for (idx, ch) in prefix_slice.char_indices().rev() {
        if is_ident_char(ch) {
            start_byte = idx;
        } else {
            break;
        }
    }
    let typed = &text[start_byte..byte_pos];
    let replace_start_char = byte_to_char_idx(text, start_byte);

    // 检查标识符前面是否有 '.' 或 ':'（对象/模块成员访问）
    let before_ident = &text[..start_byte];
    let member_sep = before_ident.chars().next_back();
    let mut items: Vec<CompletionItem> = Vec::new();
    let (var_types, local_syms) = infer_local_var_types(text);

    if matches!(member_sep, Some('.') | Some(':')) {
        let sep_ch = member_sep.unwrap();
        let before_sep = &before_ident[..before_ident.len() - 1];
        let mut owner_start = before_sep.len();
        for (idx, ch) in before_sep.char_indices().rev() {
            if is_ident_char(ch) {
                owner_start = idx;
            } else {
                break;
            }
        }
        let owner = &before_sep[owner_start..];
        let owner_type = var_types.get(owner).copied().unwrap_or(owner);

        // 1. AutoPlay 模块点号 / 冒号成员补全（完全由 config/api.json 驱动！）
        let reg = api_registry();
        for cat in &reg.categories {
            for entry in &cat.entries {
                let (e_owner, e_sep, e_member) = if let Some((l, r)) = entry.name.split_once('.') {
                    (l, '.', r)
                } else if let Some((l, r)) = entry.name.split_once(':') {
                    (l, ':', r)
                } else {
                    continue;
                };

                let owner_match = e_owner == owner
                    || e_owner == owner_type
                    || (owner_type == "obj" && (e_owner == "obj" || e_owner == "uiObject"))
                    || (sep_ch == ':' && e_sep == ':' && (
                        (owner_type == "ocr" && e_owner == "ocr")
                        || (owner_type == "detector" && e_owner == "detector")
                        || (owner_type == "acc" && e_owner == "acc")
                        || (owner_type == "obj" && (e_owner == "obj" || e_owner == "uiObject"))
                        || (owner_type == "h" && e_owner == "h")
                        || (owner_type == "v" && e_owner == "v")
                        || (owner_type == "page" && e_owner == "page")
                        || (owner_type == "win" && e_owner == "win")
                        || (owner_type == "img" && e_owner == "img")
                    ));
                if !owner_match {
                    continue;
                }
                if let Some(sc) = fuzzy_score(e_member, typed) {
                    let is_call = entry.signature.contains('(');
                    let insert = if is_call {
                        format!("{}()", e_member)
                    } else {
                        e_member.to_string()
                    };
                    items.push(CompletionItem {
                        label: e_member.to_string(),
                        insert_text: insert,
                        detail: entry.signature.clone(),
                        doc: entry.summary.clone(),
                        kind: if !is_call {
                            CompletionKind::Field
                        } else if e_sep == ':' {
                            CompletionKind::Method
                        } else {
                            CompletionKind::Function
                        },
                        score: sc + 120,
                    });
                }
            }
        }

        // 1.5 从 config/api.json 补充模块只读常量（如 device.* / motion.KEYCODE_* 或用户自定义常量）
        if sep_ch == '.' {
            for c in &reg.constants {
                if c.module == owner {
                    if let Some(sc) = fuzzy_score(&c.name, typed) {
                        items.push(CompletionItem {
                            label: c.name.clone(),
                            insert_text: c.name.clone(),
                            detail: format!("const {}", c.ty),
                            doc: c.desc.clone(),
                            kind: CompletionKind::Field,
                            score: sc + 105,
                        });
                    }
                }
            }
        }

        // 2. Result / Rect 结构体字段补全 (item.Label / item.CenterX / bounds.Left)
        if sep_ch == '.' && matches!(owner_type, "ocr_result" | "yolo_result") {
            for (fld, ty, desc) in [
                ("Label", "string", "识别文字或目标标签"),
                ("Score", "number", "置信度 (0.0 ~ 1.0)"),
                ("CenterX", "int", "中心点 X 坐标"),
                ("CenterY", "int", "中心点 Y 坐标"),
                ("X", "int", "左上角 X 坐标"),
                ("Y", "int", "左上角 Y 坐标"),
                ("Width", "int", "区域宽度"),
                ("Height", "int", "区域高度"),
            ] {
                if let Some(sc) = fuzzy_score(fld, typed) {
                    items.push(CompletionItem {
                        label: fld.to_string(),
                        insert_text: fld.to_string(),
                        detail: ty.to_string(),
                        doc: desc.to_string(),
                        kind: CompletionKind::Field,
                        score: sc + 160,
                    });
                }
            }
        }
        if sep_ch == '.' && owner_type == "rect" {
            for (fld, desc) in [
                ("Left", "左边界"),
                ("Top", "上边界"),
                ("Right", "右边界"),
                ("Bottom", "下边界"),
                ("CenterX", "中心 X"),
                ("CenterY", "中心 Y"),
                ("Width", "宽度"),
                ("Height", "高度"),
            ] {
                if let Some(sc) = fuzzy_score(fld, typed) {
                    items.push(CompletionItem {
                        label: fld.to_string(),
                        insert_text: fld.to_string(),
                        detail: "int".to_string(),
                        doc: desc.to_string(),
                        kind: CompletionKind::Field,
                        score: sc + 160,
                    });
                }
            }
        }

        // 3. device.* 属性 & motion.KEYCODE_* 常量
        if sep_ch == '.' && owner == "device" {
            for (fld, desc) in [
                ("Model", "设备型号"),
                ("Brand", "品牌"),
                ("SdkInt", "Android API 版本"),
                ("Release", "系统版本号"),
                ("CpuAbi", "CPU 架构"),
                ("Device", "设备名"),
                ("Product", "产品名"),
                ("Hardware", "硬件名"),
                ("Fingerprint", "系统指纹"),
                ("Serial", "序列号"),
            ] {
                if let Some(sc) = fuzzy_score(fld, typed) {
                    items.push(CompletionItem {
                        label: fld.to_string(),
                        insert_text: fld.to_string(),
                        detail: "readonly field".to_string(),
                        doc: desc.to_string(),
                        kind: CompletionKind::Field,
                        score: sc + 100,
                    });
                }
            }
        }
        if sep_ch == '.' && owner == "motion" {
            for kc in [
                "KEYCODE_ENTER",
                "KEYCODE_BACK",
                "KEYCODE_HOME",
                "KEYCODE_DEL",
                "KEYCODE_SPACE",
                "KEYCODE_VOLUME_UP",
                "KEYCODE_VOLUME_DOWN",
                "KEYCODE_POWER",
                "KEYCODE_APP_SWITCH",
            ] {
                if let Some(sc) = fuzzy_score(kc, typed) {
                    items.push(CompletionItem {
                        label: kc.to_string(),
                        insert_text: kc.to_string(),
                        detail: "const int".to_string(),
                        doc: "Android 按键常量".to_string(),
                        kind: CompletionKind::Field,
                        score: sc + 90,
                    });
                }
            }
        }

        // 4. Lua 标准库补全 (string / table / math / os / io)
        if sep_ch == '.' {
            let stdlib: &[(&str, &str, &str)] = match owner {
                "string" => &[
                    ("format", "string.format(fmt, ...)", "格式化字符串"),
                    ("find", "string.find(s, pattern, init?)", "查找子串或模式"),
                    ("match", "string.match(s, pattern, init?)", "模式匹配提取"),
                    ("gmatch", "string.gmatch(s, pattern)", "迭代匹配所有子串"),
                    ("gsub", "string.gsub(s, pattern, repl, n?)", "替换字符串"),
                    ("sub", "string.sub(s, i, j?)", "截取子串"),
                    ("len", "string.len(s)", "返回字节长度"),
                    ("lower", "string.lower(s)", "转小写"),
                    ("upper", "string.upper(s)", "转大写"),
                    ("byte", "string.byte(s, i?, j?)", "获取字节值"),
                    ("char", "string.char(...)", "字节转字符"),
                ],
                "table" => &[
                    ("insert", "table.insert(list, [pos,] value)", "插入元素"),
                    ("remove", "table.remove(list, pos?)", "移除元素"),
                    ("concat", "table.concat(list, sep?, i?, j?)", "拼接数组为字符串"),
                    ("sort", "table.sort(list, comp?)", "原地排序"),
                ],
                "math" => &[
                    ("floor", "math.floor(x)", "向下取整"),
                    ("ceil", "math.ceil(x)", "向上取整"),
                    ("abs", "math.abs(x)", "绝对值"),
                    ("min", "math.min(x, ...)", "最小值"),
                    ("max", "math.max(x, ...)", "最大值"),
                    ("random", "math.random([m [, n]])", "伪随机数"),
                    ("sqrt", "math.sqrt(x)", "平方根"),
                ],
                "os" => &[
                    ("time", "os.time(table?)", "返回 Unix 时间戳（秒）"),
                    ("date", "os.date(format?, time?)", "格式化日期时间"),
                    ("clock", "os.clock()", "CPU 耗时（秒）"),
                    ("exit", "os.exit(code?)", "退出脚本"),
                ],
                "io" => &[
                    ("open", "io.open(filename, mode?)", "打开文件"),
                    ("lines", "io.lines(filename?)", "逐行迭代文件"),
                ],
                _ => &[],
            };
            for &(m, sig, doc) in stdlib {
                if let Some(sc) = fuzzy_score(m, typed) {
                    items.push(CompletionItem {
                        label: m.to_string(),
                        insert_text: format!("{}()", m),
                        detail: sig.to_string(),
                        doc: doc.to_string(),
                        kind: CompletionKind::Function,
                        score: sc + 110,
                    });
                }
            }
        }
    } else {
        // 顶层补全：config/api.json 全部模块 + Lua 标准库 + 局部变量 + 项目符号
        let reg = api_registry();
        let mut seen_mods: HashSet<String> = HashSet::new();
        for mod_name in &reg.modules {
            if !seen_mods.insert(mod_name.clone()) {
                continue;
            }
            if let Some(sc) = fuzzy_score(mod_name, typed) {
                let desc = reg
                    .categories
                    .iter()
                    .find(|c| c.id == *mod_name)
                    .map(|c| c.title.as_str())
                    .unwrap_or("AutoPlay 平台模块");
                items.push(CompletionItem {
                    label: mod_name.clone(),
                    insert_text: mod_name.clone(),
                    detail: "module".to_string(),
                    doc: desc.to_string(),
                    kind: CompletionKind::Module,
                    score: sc + 150,
                });
            }
        }
        for (mod_name, desc) in [
            ("string", "Lua 字符串标准库"),
            ("table", "Lua 表标准库"),
            ("math", "Lua 数学标准库"),
            ("os", "Lua 系统与时间标准库"),
        ] {
            if seen_mods.insert(mod_name.to_string()) {
                if let Some(sc) = fuzzy_score(mod_name, typed) {
                    items.push(CompletionItem {
                        label: mod_name.to_string(),
                        insert_text: mod_name.to_string(),
                        detail: "module".to_string(),
                        doc: desc.to_string(),
                        kind: CompletionKind::Module,
                        score: sc + 150,
                    });
                }
            }
        }
        for gfn in &reg.globals {
            if let Some(sc) = fuzzy_score(&gfn.name, typed) {
                items.push(CompletionItem {
                    label: gfn.name.clone(),
                    insert_text: format!("{}()", gfn.name),
                    detail: format!("{}(...)", gfn.name),
                    doc: gfn.summary.clone(),
                    kind: CompletionKind::Function,
                    score: sc + 145,
                });
            }
        }

        // 当前文件 + 项目内符号
        let mut added_syms: HashSet<String> = HashSet::new();
        for (name, detail) in local_syms.iter().chain(extra_project_symbols.iter()) {
            if !added_syms.insert(name.clone()) {
                continue;
            }
            if let Some(sc) = fuzzy_score(name, typed) {
                items.push(CompletionItem {
                    label: name.clone(),
                    insert_text: name.clone(),
                    detail: detail.clone(),
                    doc: "当前项目符号".to_string(),
                    kind: if detail.starts_with("function") {
                        CompletionKind::Function
                    } else {
                        CompletionKind::Variable
                    },
                    score: sc + 135,
                });
            }
        }

        // 常用全局函数
        for (fn_name, sig, doc) in [
            ("sleep", "sleep(ms)", "休眠指定毫秒数"),
            ("print", "print(...)", "打印调试日志到控制台"),
            ("require", "require(modname)", "引入同项目 scripts/ 下其他 Lua 模块"),
            ("ipairs", "ipairs(t)", "顺序遍历数组表"),
            ("pairs", "pairs(t)", "遍历字典表全部键值对"),
            ("tostring", "tostring(v)", "转为字符串"),
            ("tonumber", "tonumber(e, base?)", "转为数字"),
            ("pcall", "pcall(f, ...)", "受保护调用，捕获异常不崩溃"),
            ("assert", "assert(v, message?)", "断言校验"),
        ] {
            if let Some(sc) = fuzzy_score(fn_name, typed) {
                items.push(CompletionItem {
                    label: fn_name.to_string(),
                    insert_text: format!("{}()", fn_name),
                    detail: sig.to_string(),
                    doc: doc.to_string(),
                    kind: CompletionKind::Function,
                    score: sc + 115,
                });
            }
        }

        // GoLand 轮椅级 Live Templates（输入缩写直接展开完整代码块）
        for (trigger, insert, detail, doc) in [
            (
                "fori",
                "for i, item in ipairs(list) do\n    \nend",
                "snippet · ipairs 遍历",
                "展开数组遍历循环",
            ),
            (
                "forp",
                "for k, v in pairs(tbl) do\n    \nend",
                "snippet · pairs 遍历",
                "展开键值表遍历循环",
            ),
            (
                "lfunc",
                "local function name()\n    \nend",
                "snippet · 局部函数",
                "定义局部 Lua 函数",
            ),
            (
                "ife",
                "if cond then\n    \nelse\n    \nend",
                "snippet · if-else",
                "展开条件分支结构",
            ),
            (
                "ocr_init",
                "local ocr = ppocr.New(\"v6\")\nif ocr ~= nil then\n    for _, item in ipairs(ocr:Ocr(0, 0, 0, 0, \"\")) do\n        print(item.Label, item.Score, item.CenterX, item.CenterY)\n    end\n    ocr:Close()\nend",
                "snippet · PP-OCRv6 模板",
                "完整 PP-OCRv6 初始化、全屏识别与释放模板",
            ),
            (
                "yolo_init",
                "local det = yolo.New(\"v8\", 4, files.Path(\"./res/model.param\"), files.Path(\"./res/model.bin\"), \"person,car\")\nif det ~= nil then\n    for _, item in ipairs(det:Detect(0, 0, 0, 0)) do\n        print(item.Label, item.Score, item.CenterX, item.CenterY)\n    end\n    det:Close()\nend",
                "snippet · YOLOv8 检测模板",
                "完整 YOLOv8 加载、检测与释放模板",
            ),
            (
                "uiacc_click",
                "local obj = uiacc.New(0):Text(\"确定\"):WaitFor(3000)\nif obj then\n    obj:ClickCenter()\nend",
                "snippet · 等待节点并点击",
                "等待目标文本控件出现后点击中心",
            ),
        ] {
            if !typed.is_empty() {
                if let Some(sc) = fuzzy_score(trigger, typed) {
                    items.push(CompletionItem {
                        label: trigger.to_string(),
                        insert_text: insert.to_string(),
                        detail: detail.to_string(),
                        doc: doc.to_string(),
                        kind: CompletionKind::Snippet,
                        score: sc + 140,
                    });
                }
            }
        }

        // Lua 关键字
        for kw in [
            "local", "function", "return", "if", "then", "elseif", "else", "end", "for", "in",
            "do", "while", "repeat", "until", "break", "and", "or", "not", "true", "false", "nil",
        ] {
            if let Some(sc) = fuzzy_score(kw, typed) {
                items.push(CompletionItem {
                    label: kw.to_string(),
                    insert_text: kw.to_string(),
                    detail: "keyword".to_string(),
                    doc: "Lua 语言关键字".to_string(),
                    kind: CompletionKind::Keyword,
                    score: sc + 60,
                });
            }
        }
    }

    // 去重并按匹配分排序
    items.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.label.cmp(&b.label)));
    let mut uniq = HashSet::new();
    items.retain(|it| uniq.insert(it.label.clone()));
    items.truncate(32);

    (replace_start_char, items)
}

/// 扫描项目 scripts/ 下所有 .lua 的顶层函数与模块导出，供跨文件补全与 Go-to-Definition
pub fn collect_project_lua_symbols(project_scripts_dir: &Path) -> Vec<(String, String, PathBuf, usize)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(project_scripts_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("lua") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&p) else {
            continue;
        };
        for (idx, line) in content.lines().enumerate() {
            let t = line.trim();
            if let Some(rest) = t
                .strip_prefix("local function ")
                .or_else(|| t.strip_prefix("function "))
            {
                if let Some(paren) = rest.find('(') {
                    let name = rest[..paren].trim();
                    if !name.is_empty() {
                        out.push((
                            name.to_string(),
                            format!("function {}", rest.trim()),
                            p.clone(),
                            idx + 1,
                        ));
                    }
                }
            }
        }
    }
    out
}

/// 实时参数签名提示（光标在 `motion.Swipe(100, 200, |` 内时自动高亮第 3 个参数）
pub fn signature_help_at(text: &str, cursor_char_idx: usize) -> Option<SignatureHint> {
    let byte_pos = char_idx_to_byte(text, cursor_char_idx);
    let prefix = &text[..byte_pos];
    let bytes = prefix.as_bytes();

    let mut depth = 0i32;
    let mut commas = 0usize;
    let mut in_str: Option<u8> = None;
    let mut open_paren_pos: Option<usize> = None;

    for i in (0..bytes.len()).rev() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == q && (i == 0 || bytes[i - 1] != b'\\') {
                in_str = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => in_str = Some(b),
            b')' => depth += 1,
            b'(' => {
                if depth == 0 {
                    open_paren_pos = Some(i);
                    break;
                } else {
                    depth -= 1;
                }
            }
            b',' if depth == 0 => commas += 1,
            b'\n' if depth == 0 && commas == 0 => {
                // 允许跨行调用，但不跨太远
            }
            _ => {}
        }
    }

    let open_pos = open_paren_pos?;
    let before = prefix[..open_pos].trim_end();
    let mut call_start = before.len();
    for (idx, ch) in before.char_indices().rev() {
        if is_ident_char(ch) || ch == '.' || ch == ':' {
            call_start = idx;
        } else {
            break;
        }
    }
    let call_expr = &before[call_start..];
    if call_expr.is_empty() {
        return None;
    }

    let (var_types, _) = infer_local_var_types(text);
    let entry = lookup_api_entry(call_expr, &var_types)?;
    Some(SignatureHint {
        api: entry,
        active_param: commas,
    })
}

pub fn lookup_api_entry(expr: &str, var_types: &HashMap<String, &'static str>) -> Option<Arc<ApiEntry>> {
    let reg = api_registry();
    // 精确匹配
    for cat in &reg.categories {
        for e in &cat.entries {
            if e.name == expr {
                return Some(e.clone());
            }
        }
    }
    // 实例方法按推导类型匹配（如 myOcr:Ocr -> ocr:Ocr）
    if let Some((lhs, rhs)) = expr.split_once(':') {
        let inferred = var_types.get(lhs).copied().unwrap_or(lhs);
        for cat in &reg.categories {
            for e in &cat.entries {
                if let Some((el, er)) = e.name.split_once(':') {
                    if er == rhs
                        && (el == inferred
                            || (inferred == "obj" && (el == "obj" || el == "uiObject")))
                    {
                        return Some(e.clone());
                    }
                }
            }
        }
        // 回退按方法名匹配
        for cat in &reg.categories {
            for e in &cat.entries {
                if let Some((_, er)) = e.name.split_once(':') {
                    if er == rhs {
                        return Some(e.clone());
                    }
                }
            }
        }
    }
    None
}

/// GoLand `Ctrl+B` / `F12` 跳转到定义（支持当前文件、项目跨文件、内置 AutoPlay API 文档）
pub fn find_definition(
    text: &str,
    cursor_char_idx: usize,
    current_path: &Path,
    project_symbols: &[(String, String, PathBuf, usize)],
) -> Option<DefinitionTarget> {
    let byte_pos = char_idx_to_byte(text, cursor_char_idx);
    let mut start = byte_pos;
    for (idx, ch) in text[..byte_pos].char_indices().rev() {
        if is_ident_char(ch) || ch == '.' || ch == ':' {
            start = idx;
        } else {
            break;
        }
    }
    let mut end = byte_pos;
    for (idx, ch) in text[byte_pos..].char_indices() {
        if is_ident_char(ch) {
            end = byte_pos + idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let expr = text[start..end].trim();
    if expr.is_empty() {
        return None;
    }

    let (var_types, _) = infer_local_var_types(text);
    if let Some(api) = lookup_api_entry(expr, &var_types) {
        return Some(DefinitionTarget::BuiltinApi(api));
    }

    let ident = expr.rsplit(|c| c == '.' || c == ':').next().unwrap_or(expr);
    // 在当前文件内找定义行
    for (idx, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.starts_with(&format!("local function {}", ident))
            || t.starts_with(&format!("function {}", ident))
            || t.starts_with(&format!("local {} ", ident))
            || t.starts_with(&format!("local {}=", ident))
        {
            return Some(DefinitionTarget::FileLocation {
                path: current_path.to_path_buf(),
                line: idx + 1,
            });
        }
    }
    // 跨文件项目符号
    for (name, _, path, line) in project_symbols {
        if name == expr || name == ident {
            return Some(DefinitionTarget::FileLocation {
                path: path.clone(),
                line: *line,
            });
        }
    }
    None
}

/// 零延迟内置 Lua 语法与括号/块匹配诊断（与 LuaLS 诊断合并展示）
pub fn instant_syntax_diagnostics(text: &str) -> Vec<DiagnosticItem> {
    let mut diags = Vec::new();
    let mut paren_stack: Vec<(char, usize, usize)> = Vec::new();
    let mut block_stack: Vec<(&'static str, usize, usize)> = Vec::new();

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx + 1;
        let chars: Vec<char> = raw_line.chars().collect();
        let n = chars.len();
        let mut i = 0;

        while i < n {
            // 行注释
            if i + 1 < n && chars[i] == '-' && chars[i + 1] == '-' {
                break;
            }
            // 字符串字面量
            if chars[i] == '"' || chars[i] == '\'' {
                let q = chars[i];
                let q_col = i + 1;
                i += 1;
                let mut closed = false;
                while i < n {
                    if chars[i] == '\\' && i + 1 < n {
                        i += 2;
                        continue;
                    }
                    if chars[i] == q {
                        closed = true;
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    diags.push(DiagnosticItem {
                        line: line_no,
                        col: q_col,
                        end_col: n + 1,
                        severity: DiagSeverity::Error,
                        message: "未闭合的字符串引号".to_string(),
                        source: "Syntax".to_string(),
                    });
                }
                continue;
            }
            // 括号检查
            match chars[i] {
                '(' | '[' | '{' => paren_stack.push((chars[i], line_no, i + 1)),
                ')' | ']' | '}' => {
                    let expected = match chars[i] {
                        ')' => '(',
                        ']' => '[',
                        _ => '{',
                    };
                    match paren_stack.last().copied() {
                        Some((open, _, _)) if open == expected => {
                            paren_stack.pop();
                        }
                        _ => {
                            diags.push(DiagnosticItem {
                                line: line_no,
                                col: i + 1,
                                end_col: i + 2,
                                severity: DiagSeverity::Error,
                                message: format!("多余或不匹配的闭合括号 '{}'", chars[i]),
                                source: "Syntax".to_string(),
                            });
                        }
                    }
                }
                c if c.is_ascii_alphabetic() || c == '_' => {
                    let start = i;
                    while i < n && is_ident_char(chars[i]) {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    // 忽略 obj.end / t.do 这类字段访问
                    let prev_is_member = start > 0 && matches!(chars[start - 1], '.' | ':');
                    if !prev_is_member {
                        match word.as_str() {
                            "function" => block_stack.push(("function", line_no, start + 1)),
                            "if" => block_stack.push(("if", line_no, start + 1)),
                            "for" => block_stack.push(("for", line_no, start + 1)),
                            "while" => block_stack.push(("while", line_no, start + 1)),
                            "repeat" => block_stack.push(("repeat", line_no, start + 1)),
                            "until" => {
                                if block_stack.last().map(|b| b.0) == Some("repeat") {
                                    block_stack.pop();
                                } else {
                                    diags.push(DiagnosticItem {
                                        line: line_no,
                                        col: start + 1,
                                        end_col: i + 1,
                                        severity: DiagSeverity::Error,
                                        message: "未匹配到对应 repeat 的 until".to_string(),
                                        source: "Syntax".to_string(),
                                    });
                                }
                            }
                            "end" => {
                                if let Some((kw, _, _)) = block_stack.last().copied() {
                                    if kw != "repeat" {
                                        block_stack.pop();
                                    }
                                } else {
                                    diags.push(DiagnosticItem {
                                        line: line_no,
                                        col: start + 1,
                                        end_col: i + 1,
                                        severity: DiagSeverity::Error,
                                        message: "多余的 'end' 关键字".to_string(),
                                        source: "Syntax".to_string(),
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
    }

    for (open, line, col) in paren_stack {
        diags.push(DiagnosticItem {
            line,
            col,
            end_col: col + 1,
            severity: DiagSeverity::Error,
            message: format!("未闭合的 '{}'", open),
            source: "Syntax".to_string(),
        });
    }
    for (kw, line, col) in block_stack {
        diags.push(DiagnosticItem {
            line,
            col,
            end_col: col + kw.len(),
            severity: DiagSeverity::Error,
            message: format!("代码块 '{}' 缺少闭合的 {}", kw, if kw == "repeat" { "until" } else { "end" }),
            source: "Syntax".to_string(),
        });
    }
    diags
}

/// GoLand 风格 `Ctrl+Alt+L` Lua 代码自动格式化（4 空格规范缩进）
pub fn format_lua_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut indent: i32 = 0;

    let strip_strings_and_comment = |line: &str| -> String {
        let mut res = String::with_capacity(line.len());
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
                break;
            }
            if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                res.push(' ');
                continue;
            }
            res.push(bytes[i] as char);
            i += 1;
        }
        res
    };

    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if idx + 1 < lines.len() {
                out.push('\n');
            }
            continue;
        }

        let code = strip_strings_and_comment(trimmed);
        let tokens: Vec<&str> = code
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .collect();

        let first = tokens.first().copied().unwrap_or("");
        let starts_closing = matches!(first, "end" | "else" | "elseif" | "until")
            || trimmed.starts_with('}')
            || trimmed.starts_with(')');

        if starts_closing {
            indent = (indent - 1).max(0);
        }

        for _ in 0..indent {
            out.push_str("    ");
        }
        out.push_str(trimmed);
        if idx + 1 < lines.len() {
            out.push('\n');
        }

        let mut delta: i32 = 0;
        for &tok in &tokens {
            match tok {
                "function" | "then" | "do" | "repeat" => delta += 1,
                "end" | "until" => delta -= 1,
                _ => {}
            }
        }
        for ch in code.chars() {
            if ch == '{' {
                delta += 1;
            } else if ch == '}' {
                delta -= 1;
            }
        }
        if starts_closing {
            // 已提前减过 1，避免重复扣减
            if matches!(first, "else" | "elseif") {
                delta += 1;
            } else if matches!(first, "end" | "until") || trimmed.starts_with('}') {
                delta += 1;
            }
        }
        indent = (indent + delta).max(0);
    }
    out
}
