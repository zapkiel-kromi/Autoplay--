use crate::core::acp_client;
use crate::core::adb;
use crate::core::mcp::{
    self, ExternalMcpServerConfig, ExternalServerProbeResult, McpExecContext, McpToolGroups,
    McpToolOutcome, McpToolSpec,
};
use crate::core::runner::IdeEvent;
use crate::core::state::{exe_dir, hidden_command, now_hms};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

// ==================== 协议 / 模型配置 / 预设 ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiProtocol {
    OpenAiCompat,
    Anthropic,
}

impl AiProtocol {
    pub fn label(self) -> &'static str {
        match self {
            AiProtocol::OpenAiCompat => "OpenAI 兼容 (/chat/completions)",
            AiProtocol::Anthropic => "Anthropic Claude (/messages)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentProfile {
    Write,
    Ask,
    Minimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiModelEntry {
    pub id: String,
    pub label: String,
    pub protocol: AiProtocol,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_false")]
    pub supports_vision: bool,
}

fn default_false() -> bool {
    false
}

fn default_max_tokens() -> u32 {
    4096
}

fn default_temperature() -> f32 {
    0.2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "default_agent_id")]
    pub active_agent_id: String,
    pub active_model_id: String,
    pub models: Vec<AiModelEntry>,
    #[serde(default = "default_profile")]
    pub default_profile: AgentProfile,
    #[serde(default = "default_true")]
    pub auto_apply_edits: bool,
    #[serde(default)]
    pub custom_rules: String,
    #[serde(default)]
    pub mcp_groups: McpToolGroups,
    #[serde(default)]
    pub mcp_servers: Vec<ExternalMcpServerConfig>,
}

fn default_agent_id() -> String {
    "autoplay-builtin".to_string()
}

pub struct CliAgentSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub bin: &'static str,
    pub cmd_hint: &'static str,
    /// ACP 持久长连接启动参数（为空则直接使用单轮 CLI）
    pub acp_args: &'static [&'static str],
    pub prompt_args: &'static [&'static str],
    pub install_cmd: &'static str,
    pub badge: &'static str,
}

pub const CLI_AGENTS: &[CliAgentSpec] = &[
    CliAgentSpec {
        id: "claude-code",
        name: "Claude Code",
        bin: "claude",
        cmd_hint: "claude",
        acp_args: &[],
        prompt_args: &["-p"],
        install_cmd: "npm i -g @anthropic-ai/claude-code",
        badge: "✳",
    },
    CliAgentSpec {
        id: "codex",
        name: "Codex",
        bin: "codex",
        cmd_hint: "codex app-server",
        acp_args: &["app-server"],
        prompt_args: &["exec"],
        install_cmd: "npm i -g @openai/codex",
        badge: "◎",
    },
    CliAgentSpec {
        id: "deepseek-harness",
        name: "DeepSeek Harness",
        bin: "dsh",
        cmd_hint: "dsh --profile auto",
        acp_args: &["--profile", "auto", "--acp"],
        prompt_args: &["--profile", "auto", "-p"],
        install_cmd: "pip install deepseek-harness",
        badge: "◈",
    },
    CliAgentSpec {
        id: "gemini-cli",
        name: "Gemini CLI",
        bin: "gemini",
        cmd_hint: "gemini --experimental-acp",
        acp_args: &["--experimental-acp"],
        prompt_args: &["-p"],
        install_cmd: "npm i -g @google/gemini-cli",
        badge: "✦",
    },
    CliAgentSpec {
        id: "cursor-agent",
        name: "Cursor",
        bin: "cursor-agent",
        cmd_hint: "cursor-agent acp",
        acp_args: &["acp"],
        prompt_args: &["-p"],
        install_cmd: "curl https://cursor.com/install -fsS | bash",
        badge: "⬢",
    },
    CliAgentSpec {
        id: "opencode",
        name: "OpenCode",
        bin: "opencode",
        cmd_hint: "opencode acp",
        acp_args: &["acp"],
        prompt_args: &["run"],
        install_cmd: "npm i -g opencode-ai",
        badge: "▣",
    },
    CliAgentSpec {
        id: "qwen-code",
        name: "Qwen Code",
        bin: "qwen",
        cmd_hint: "qwen --experimental-acp",
        acp_args: &["--experimental-acp"],
        prompt_args: &["-p"],
        install_cmd: "npm i -g @qwen-code/qwen-code",
        badge: "❖",
    },
    CliAgentSpec {
        id: "qoder",
        name: "Qoder",
        bin: "qodercli",
        cmd_hint: "qodercli --acp",
        acp_args: &["--acp"],
        prompt_args: &["-p"],
        install_cmd: "npm i -g @qoder-ai/qodercli",
        badge: "◉",
    },
    CliAgentSpec {
        id: "kimi-cli",
        name: "Kimi CLI",
        bin: "kimi",
        cmd_hint: "kimi acp",
        acp_args: &["acp"],
        prompt_args: &["--print", "-p"],
        install_cmd: "uv tool install kimi-cli",
        badge: "◐",
    },
    CliAgentSpec {
        id: "goose",
        name: "Goose",
        bin: "goose",
        cmd_hint: "goose acp",
        acp_args: &["acp"],
        prompt_args: &["run", "-t"],
        install_cmd: "pip install goose-ai",
        badge: "⚡",
    },
];

fn default_profile() -> AgentProfile {
    AgentProfile::Write
}

fn default_true() -> bool {
    true
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            active_agent_id: default_agent_id(),
            active_model_id: "deepseek-chat".to_string(),
            models: vec![
                AiModelEntry {
                    id: "deepseek-chat".to_string(),
                    label: "DeepSeek V3".to_string(),
                    protocol: AiProtocol::OpenAiCompat,
                    base_url: "https://api.deepseek.com/v1".to_string(),
                    api_key: String::new(),
                    model: "deepseek-chat".to_string(),
                    max_tokens: 4096,
                    temperature: 0.2,
                    supports_vision: false,
                },
                AiModelEntry {
                    id: "deepseek-reasoner".to_string(),
                    label: "DeepSeek R1".to_string(),
                    protocol: AiProtocol::OpenAiCompat,
                    base_url: "https://api.deepseek.com/v1".to_string(),
                    api_key: String::new(),
                    model: "deepseek-reasoner".to_string(),
                    max_tokens: 8192,
                    temperature: 0.2,
                    supports_vision: false,
                },
                AiModelEntry {
                    id: "openai-gpt4o".to_string(),
                    label: "GPT-4o".to_string(),
                    protocol: AiProtocol::OpenAiCompat,
                    base_url: "https://api.openai.com/v1".to_string(),
                    api_key: String::new(),
                    model: "gpt-4o".to_string(),
                    max_tokens: 4096,
                    temperature: 0.2,
                    supports_vision: true,
                },
                AiModelEntry {
                    id: "claude-sonnet".to_string(),
                    label: "Claude Sonnet 4".to_string(),
                    protocol: AiProtocol::Anthropic,
                    base_url: "https://api.anthropic.com/v1".to_string(),
                    api_key: String::new(),
                    model: "claude-sonnet-4-20250514".to_string(),
                    max_tokens: 4096,
                    temperature: 0.2,
                    supports_vision: true,
                },
                AiModelEntry {
                    id: "gemini-25-flash".to_string(),
                    label: "Gemini 2.5 Flash".to_string(),
                    protocol: AiProtocol::OpenAiCompat,
                    base_url: "https://generativelanguage.googleapis.com/v1beta/openai".to_string(),
                    api_key: String::new(),
                    model: "gemini-2.5-flash".to_string(),
                    max_tokens: 8192,
                    temperature: 0.2,
                    supports_vision: true,
                },
                AiModelEntry {
                    id: "qwen-coder".to_string(),
                    label: "Qwen Coder Plus".to_string(),
                    protocol: AiProtocol::OpenAiCompat,
                    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".to_string(),
                    api_key: String::new(),
                    model: "qwen-coder-plus".to_string(),
                    max_tokens: 4096,
                    temperature: 0.2,
                    supports_vision: false,
                },
                AiModelEntry {
                    id: "ollama-local".to_string(),
                    label: "Ollama 本地".to_string(),
                    protocol: AiProtocol::OpenAiCompat,
                    base_url: "http://127.0.0.1:11434/v1".to_string(),
                    api_key: "ollama".to_string(),
                    model: "qwen2.5-coder:14b".to_string(),
                    max_tokens: 4096,
                    temperature: 0.2,
                    supports_vision: false,
                },
            ],
            default_profile: AgentProfile::Write,
            auto_apply_edits: true,
            custom_rules: String::new(),
            mcp_groups: McpToolGroups::default(),
            mcp_servers: Vec::new(),
        }
    }
}

impl AiConfig {
    pub fn active_model(&self) -> Option<&AiModelEntry> {
        self.models
            .iter()
            .find(|m| m.id == self.active_model_id)
            .or_else(|| self.models.first())
    }
}

pub struct ProviderQuickPreset {
    pub name: &'static str,
    pub protocol: AiProtocol,
    pub base_url: &'static str,
    pub default_model: &'static str,
}

pub const PROVIDER_PRESETS: &[ProviderQuickPreset] = &[
    ProviderQuickPreset {
        name: "DeepSeek",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "https://api.deepseek.com/v1",
        default_model: "deepseek-chat",
    },
    ProviderQuickPreset {
        name: "OpenAI",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "https://api.openai.com/v1",
        default_model: "gpt-4o",
    },
    ProviderQuickPreset {
        name: "Claude",
        protocol: AiProtocol::Anthropic,
        base_url: "https://api.anthropic.com/v1",
        default_model: "claude-sonnet-4-20250514",
    },
    ProviderQuickPreset {
        name: "Gemini",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        default_model: "gemini-2.5-flash",
    },
    ProviderQuickPreset {
        name: "硅基流动",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "https://api.siliconflow.cn/v1",
        default_model: "deepseek-ai/DeepSeek-V3",
    },
    ProviderQuickPreset {
        name: "通义千问",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        default_model: "qwen-coder-plus",
    },
    ProviderQuickPreset {
        name: "智谱 GLM",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        default_model: "glm-4-plus",
    },
    ProviderQuickPreset {
        name: "Ollama 本地",
        protocol: AiProtocol::OpenAiCompat,
        base_url: "http://127.0.0.1:11434/v1",
        default_model: "qwen2.5-coder:14b",
    },
];

// ==================== 持久化路径 ====================

fn ai_storage_dir() -> PathBuf {
    if let Some(ed) = exe_dir() {
        let cfg = ed.join("config");
        if fs::create_dir_all(&cfg).is_ok() {
            // 探测目录可写（便携版优先跟 exe 一起存放）
            let probe = cfg.join(".ai_write_probe");
            if fs::write(&probe, b"ok").is_ok() {
                let _ = fs::remove_file(&probe);
                return cfg;
            }
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let dir = PathBuf::from(appdata).join("AutoPlayIde");
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    std::env::temp_dir().join("AutoPlayIde")
}

pub fn load_ai_config() -> AiConfig {
    let path = ai_storage_dir().join("ai_config.json");
    if let Ok(text) = fs::read_to_string(&path) {
        if let Ok(mut cfg) = serde_json::from_str::<AiConfig>(&text) {
            if cfg.models.is_empty() {
                cfg.models = AiConfig::default().models;
            }
            return cfg;
        }
    }
    AiConfig::default()
}

pub fn save_ai_config(cfg: &AiConfig) -> Result<(), String> {
    let path = ai_storage_dir().join("ai_config.json");
    let data = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(&path, data).map_err(|e| format!("保存 AI 配置失败: {}", e))
}

pub fn load_ai_threads() -> Vec<AiThread> {
    let path = ai_storage_dir().join("ai_threads.json");
    if let Ok(text) = fs::read_to_string(&path) {
        if let Ok(threads) = serde_json::from_str::<Vec<AiThread>>(&text) {
            return threads;
        }
    }
    Vec::new()
}

pub fn save_ai_threads(threads: &[AiThread]) {
    let path = ai_storage_dir().join("ai_threads.json");
    // 最多保留最近 40 个会话，防止历史文件无限增长
    let keep = if threads.len() > 40 {
        &threads[..40]
    } else {
        threads
    };
    if let Ok(data) = serde_json::to_string_pretty(keep) {
        let _ = fs::write(&path, data);
    }
}

// ==================== 对话线程 / 工具调用 / Diff 数据结构 ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolRunStatus {
    Running,
    Success,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    pub args_preview: String,
    pub status: ToolRunStatus,
    pub output_preview: String,
    #[serde(default)]
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLineKind {
    Context,
    Add,
    Del,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileChangeStatus {
    PendingReview,
    Kept,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileChangeCard {
    pub id: String,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub existed_before: bool,
    pub before_content: String,
    pub after_content: String,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub diff_preview: Vec<DiffLine>,
    pub status: FileChangeStatus,
    #[serde(default = "default_true")]
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub text: String,
    #[serde(default)]
    pub reasoning: String,
    #[serde(default)]
    pub reasoning_expanded: bool,
    #[serde(default)]
    pub context_tags: Vec<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallRecord>,
    #[serde(default)]
    pub file_changes: Vec<FileChangeCard>,
    #[serde(default)]
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiThread {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    pub profile: AgentProfile,
    pub messages: Vec<ChatMessage>,
}

impl AiThread {
    pub fn new(profile: AgentProfile) -> Self {
        let ts = now_hms();
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        Self {
            id: format!("thr_{}", millis),
            title: "新建对话".to_string(),
            updated_at: ts,
            profile,
            messages: Vec::new(),
        }
    }

    pub fn estimated_tokens(&self) -> usize {
        let mut chars = 1800usize; // 系统提示词估算
        for m in &self.messages {
            chars += m.text.chars().count();
            for t in &m.tool_calls {
                chars += t.output_preview.chars().count().min(1200);
            }
        }
        // 中英混合约 2.2 字符 / token
        chars / 2
    }
}

// ==================== 流式事件与取消句柄 ====================

#[derive(Debug, Clone)]
pub enum AiEvent {
    Delta {
        thread_id: String,
        text: String,
    },
    ReasoningDelta {
        thread_id: String,
        text: String,
    },
    ToolStart {
        thread_id: String,
        call_id: String,
        name: String,
        args_preview: String,
    },
    ToolDone {
        thread_id: String,
        call_id: String,
        ok: bool,
        output_preview: String,
    },
    FileChanged {
        thread_id: String,
        change: FileChangeCard,
    },
    ImagePreview {
        thread_id: String,
        jpeg_bytes: Vec<u8>,
        caption: String,
    },
    Finished {
        thread_id: String,
        error: Option<String>,
    },
    ConnectionTestResult(Result<String, String>),
    McpProbeResult(ExternalServerProbeResult),
    CliAgentsDetected(Vec<String>),
}

#[derive(Clone, Default)]
pub struct AiCancelHandle {
    pub cancelled: Arc<AtomicBool>,
    pub active_pid: Arc<Mutex<Option<u32>>>,
}

impl AiCancelHandle {
    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::SeqCst);
        if let Ok(mut g) = self.active_pid.lock() {
            *g = None;
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(mut g) = self.active_pid.lock() {
            if let Some(pid) = g.take() {
                #[cfg(target_os = "windows")]
                {
                    let _ = hidden_command("taskkill")
                        .args(["/F", "/PID", &pid.to_string()])
                        .output();
                }
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

// ==================== 行级 Diff 计算 ====================

pub fn compute_line_diff(before: &str, after: &str) -> (Vec<DiffLine>, usize, usize) {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let mut raw: Vec<DiffLine> = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;

    // 文件特别大时走快速首尾锚定 Diff，保证 UI 流畅
    if a.len() * b.len() > 250_000 {
        let mut prefix = 0;
        while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix + prefix < a.len()
            && suffix + prefix < b.len()
            && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
        {
            suffix += 1;
        }
        for l in &a[prefix.saturating_sub(2)..prefix] {
            raw.push(DiffLine {
                kind: DiffLineKind::Context,
                text: (*l).to_string(),
            });
        }
        for l in &a[prefix..a.len() - suffix] {
            removed += 1;
            raw.push(DiffLine {
                kind: DiffLineKind::Del,
                text: (*l).to_string(),
            });
        }
        for l in &b[prefix..b.len() - suffix] {
            added += 1;
            raw.push(DiffLine {
                kind: DiffLineKind::Add,
                text: (*l).to_string(),
            });
        }
        let suf_start = a.len() - suffix;
        for l in &a[suf_start..(suf_start + 2).min(a.len())] {
            raw.push(DiffLine {
                kind: DiffLineKind::Context,
                text: (*l).to_string(),
            });
        }
        if raw.len() > 80 {
            raw.truncate(80);
        }
        return (raw, added, removed);
    }

    // 标准 LCS 动态规划
    let m = a.len();
    let n = b.len();
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut i = 0;
    let mut j = 0;
    while i < m && j < n {
        if a[i] == b[j] {
            raw.push(DiffLine {
                kind: DiffLineKind::Context,
                text: a[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            removed += 1;
            raw.push(DiffLine {
                kind: DiffLineKind::Del,
                text: a[i].to_string(),
            });
            i += 1;
        } else {
            added += 1;
            raw.push(DiffLine {
                kind: DiffLineKind::Add,
                text: b[j].to_string(),
            });
            j += 1;
        }
    }
    while i < m {
        removed += 1;
        raw.push(DiffLine {
            kind: DiffLineKind::Del,
            text: a[i].to_string(),
        });
        i += 1;
    }
    while j < n {
        added += 1;
        raw.push(DiffLine {
            kind: DiffLineKind::Add,
            text: b[j].to_string(),
        });
        j += 1;
    }

    // 仅保留变更行前后 2 行上下文，让卡片紧凑清晰
    let mut keep = vec![false; raw.len()];
    for (idx, line) in raw.iter().enumerate() {
        if line.kind != DiffLineKind::Context {
            let lo = idx.saturating_sub(2);
            let hi = (idx + 2).min(raw.len().saturating_sub(1));
            for k in lo..=hi {
                keep[k] = true;
            }
        }
    }
    let mut compact = Vec::new();
    let mut prev_kept = true;
    for (idx, line) in raw.into_iter().enumerate() {
        if keep[idx] {
            if !prev_kept && !compact.is_empty() {
                compact.push(DiffLine {
                    kind: DiffLineKind::Context,
                    text: "···".to_string(),
                });
            }
            compact.push(line);
            prev_kept = true;
            if compact.len() >= 90 {
                compact.push(DiffLine {
                    kind: DiffLineKind::Context,
                    text: "··· (差异已截断，完整内容请查看文件)".to_string(),
                });
                break;
            }
        } else {
            prev_kept = false;
        }
    }

    (compact, added, removed)
}

// ==================== 运行时上下文快照 ====================

#[derive(Debug, Clone)]
pub struct AiRunRequest {
    pub thread_id: String,
    pub model: AiModelEntry,
    pub profile: AgentProfile,
    pub auto_apply_edits: bool,
    pub custom_rules: String,
    pub history: Vec<ChatMessage>,
    pub user_prompt: String,
    pub attached_context: String,
    pub project_root: Option<PathBuf>,
    pub repo_root: PathBuf,
    pub selected_serial: Option<String>,
    pub active_display_id: i32,
    pub attach_screen_image: bool,
    pub mcp_groups: McpToolGroups,
    pub external_servers: Vec<ExternalMcpServerConfig>,
    pub external_tools: Vec<McpToolSpec>,
}

// ==================== 系统提示词 & 工具定义 ====================

fn build_system_prompt(req: &AiRunRequest) -> String {
    let mut s = String::from(
        r#"你是 **AutoPlay IDE 内置 AI 脚本助手**（Zed Agent 模式），专门帮助用户编写、调试和优化 **AutoPlay Android 自动化框架** 的 LuaJIT 2.1 脚本与 XML 静态界面（.ui）。

### 核心框架规范（务必严格遵守，切勿编造 Auto.js / 按键精灵 API）
1. **运行环境与目录结构**：
   - 脚本入口：`脚本/main.lua`（支持 `require("模块名")` 引入同目录其他 `.lua`）
   - 静态 UI 布局：`界面/界面.ui`（XML 语法，Lua 通过 `local page = ui.load("界面.ui")` 加载）
   - 资源包：`资源/资源.rc`（打包或调试时内部文件会自动解包到运行目录 `./res/`，含图片、`find-colors.txt`、`compare-colors.txt` 等）
   - 动态库：`动态库/<abi>/`
2. **常用内置模块（免前缀全局对象）**：
   - `sleep(ms)`：延时（毫秒）
   - `motion`：`motion.Click(x, y, fingerId, displayId)`、`motion.Swipe(x1, y1, x2, y2, durationMs, displayId)`、`motion.KeyAction(keycode)`
   - `uiacc`：`uiacc.New(displayId):Text("确定"):Clickable(true):WaitFor(3000)` / `:FindOnce()` / `:Find()`，返回对象支持 `:Click()`、`:ClickCenter()`、`:SetText(str)`、`:GetText()`、`:GetBounds()`
   - `images`：`images.FindMultiColors(x1, y1, x2, y2, colors, sim, dir, displayId)`、`images.DetectsMultiColors(colors, sim, displayId)`、`images.FindImage(x1, y1, x2, y2, tplBytes, isGray, isAlpha, sim, displayId)`、`images.CaptureScreen(x1, y1, x2, y2, displayId)`
   - `vdisplay`：`local v = vdisplay.Create(w, h, dpi)`、`v:LaunchApp(pkg)`、`v:SetTitle(title)`、`v:ShowPreviewWindow()`、`v:Destroy()`（`v.DisplayId` 可传给 `uiacc/images/motion` 实现后台虚拟屏独立操作）
   - `ui`：静态 XML 界面 `local page = ui.load("界面.ui")`，支持 `page:onClick(id, fn)`、`page:getData()`、`page:setText(id, text)`、`page:show()`、`page:destroy()`；也支持 `ui.NewWindow(...)` 动态原生界面
   - `app`：`app.Launch(pkg)`、`app.CurrentPackage()`、`app.ForceStop(pkg)`
   - `device`：`device.Width`、`device.Height`、`device.Dpi`、`device.SdkInt`、`device.Model`
   - `files`：`files.Read(path)`、`files.ReadBytes(path)`、`files.Write(path, content)`、`files.Exists(path)`
   - `utils`：`utils.Toast(msg, x, y, durationMs)`、`utils.Log(msg)`、`utils.SetClipText(s)`、`utils.GetClipText()`
   - `https`：`https.Get(url, headers)`、`https.Post(url, body, headers)`
   - `ppocr`：`local ocr = ppocr.New("v6"); ocr:Ocr(x1, y1, x2, y2, colorFilter, displayId)`
   - `thread`：`thread.Start(fn)`、`thread.Channel()`（注意 channel 使用 `ch:Send(v)` / `ch:Recv()`，首字母大写）
3. **MCP 工具能力（全平台 36 项闭环）**：
   - 你已接入完整的 **AutoPlay MCP 工具集**，可直接控制平台全部工具：
     - 项目与 API：`list_files` / `read_file` / `write_file` / `edit_file` / `delete_file` / `search_in_files` / `search_api` / `get_static_ui_guide` / `get_rc_resources` / `delete_rc_resource`
     - 设备与真机操控：`list_devices` / `connect_adb` / `list_displays` / `launch_app` / `get_foreground_app` / `read_logcat` / `device_tap` / `device_swipe` / `device_key` / `device_input_text` / `adb_shell`
     - 节点调试：`dump_ui_nodes` / `find_ui_nodes`（自动返回推荐 `uiacc` 代码）
     - 图色与 OCR 调试：`capture_screen`（附带视觉预览图）/ `ocr_screen`（PP-OCRv6/v5）/ `sample_pixel` / `find_multi_colors` / `detect_multi_colors` / `find_image_template` / `save_color_to_rc` / `crop_screen_to_rc`
     - 运行与同步：`sync_runtime_resources` / `run_project`（可直接在真机运行并拿回实时日志自动排错）/ `stop_project`
     - 编译打包：`pack_binary`（AOT/VMP 原生二进制或热更新薄包）/ `pack_apk`（签名独立 APK 到 `build/`）
   - 不确定的 API 或 `.ui` XML 控件属性，**先调用 `search_api` 或 `get_static_ui_guide`**，绝不猜测。
4. **代码修改与闭环验证习惯**：
   - 在 Write 模式下，优先使用工具读写项目、抓真机节点/色点，并在写完脚本后可根据需要调用 `run_project` 实测日志再反馈结果；
   - 在 Ask / Minimal 模式下，输出完整清晰的 ```lua 或 ```xml 代码块，方便用户一键插入或替换。"#,
    );

    if let Some(root) = &req.project_root {
        s.push_str(&format!("\n\n当前已打开项目根目录：`{}`", root.display()));
    } else {
        s.push_str("\n\n当前尚未打开本地项目（仍可直接生成 Lua / XML 代码块供用户复制或插入）。");
    }

    if let Some(serial) = &req.selected_serial {
        s.push_str(&format!(
            "\n当前已连接安卓设备：`{}`（默认调试屏幕 ID = {}）。",
            serial, req.active_display_id
        ));
    }

    if !req.custom_rules.trim().is_empty() {
        s.push_str("\n\n### 用户自定义规则\n");
        s.push_str(req.custom_rules.trim());
    }

    s
}

fn collect_active_tool_specs(req: &AiRunRequest) -> Vec<McpToolSpec> {
    let allow_writes = req.profile == AgentProfile::Write;
    let mut specs = mcp::builtin_tool_specs(&req.mcp_groups, allow_writes);
    specs.extend(req.external_tools.iter().cloned());
    specs
}

fn openai_tools_schema(req: &AiRunRequest) -> Value {
    let tools: Vec<Value> = collect_active_tool_specs(req)
        .into_iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input_schema
                }
            })
        })
        .collect();
    Value::Array(tools)
}

fn anthropic_tools_schema(req: &AiRunRequest) -> Value {
    let tools: Vec<Value> = collect_active_tool_specs(req)
        .into_iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.input_schema
            })
        })
        .collect();
    Value::Array(tools)
}

// ==================== 统一 MCP 工具执行器（内置 26 项 + 外部 MCP Server） ====================

fn execute_agent_tool(name: &str, args: &Value, req: &AiRunRequest) -> McpToolOutcome {
    // 1. 优先检查是否为已发现的外部 MCP Server 工具 (mcp__<srv>__<tool>)
    if let Some(ext_spec) = req.external_tools.iter().find(|t| t.name == name) {
        if let (Some(srv_id), Some(raw_tool)) = (
            ext_spec.external_server_id.as_deref(),
            ext_spec.external_tool_name.as_deref(),
        ) {
            if let Some(srv_cfg) = req.external_servers.iter().find(|s| s.id == srv_id) {
                return mcp::call_external_server_tool(srv_cfg, raw_tool, args);
            }
        }
        return McpToolOutcome {
            ok: false,
            text: format!("未找到外部 MCP 工具 `{}` 对应的服务器配置", name),
            file_change: None,
            image_base64: None,
        };
    }

    // 2. 分发到 AutoPlay 内置 MCP 工具引擎
    let mut exec_ctx = McpExecContext {
        project_root: req.project_root.clone(),
        repo_root: req.repo_root.clone(),
        selected_serial: req.selected_serial.clone(),
        active_display_id: req.active_display_id,
        allow_writes: req.profile == AgentProfile::Write,
        auto_apply_edits: req.auto_apply_edits,
    };
    mcp::execute_builtin_tool(name, args, &mut exec_ctx)
}

// ==================== 流式 HTTP 调用（curl.exe + Schannel） ====================

#[derive(Debug, Default)]
struct PendingToolCall {
    id: String,
    name: String,
    arguments: String,
}

struct TurnStreamResult {
    assistant_text: String,
    tool_calls: Vec<PendingToolCall>,
}

pub(crate) fn emit_ai_event(tx: &Sender<IdeEvent>, ctx: &egui::Context, ev: AiEvent) {
    let _ = tx.send(IdeEvent::Ai(ev));
    ctx.request_repaint();
}

fn emit_ai(tx: &Sender<IdeEvent>, ctx: &egui::Context, ev: AiEvent) {
    emit_ai_event(tx, ctx, ev);
}

/// 构造 OpenAI 兼容协议的用户消息（自动适配纯文本或多模态 `image_url`）
pub(crate) fn build_openai_user_message(text: &str, image: Option<&(String, String)>) -> Value {
    if let Some((mime, b64)) = image {
        json!({
            "role": "user",
            "content": [
                {"type": "text", "text": text},
                {"type": "image_url", "image_url": {"url": format!("data:{};base64,{}", mime, b64)}}
            ]
        })
    } else {
        json!({
            "role": "user",
            "content": text
        })
    }
}

/// 构造 Anthropic Claude 协议的用户消息（原生 base64 `image` block）
pub(crate) fn build_anthropic_user_message(text: &str, image: Option<&(String, String)>) -> Value {
    if let Some((mime, b64)) = image {
        json!({
            "role": "user",
            "content": [
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": mime,
                        "data": b64
                    }
                },
                {"type": "text", "text": text}
            ]
        })
    } else {
        json!({
            "role": "user",
            "content": text
        })
    }
}

/// 构造 Anthropic `tool_result` 块（原生支持把截图直接塞入工具返回，让 Claude 亲眼看屏！）
pub(crate) fn build_anthropic_tool_result(
    tool_use_id: &str,
    text: &str,
    ok: bool,
    image: Option<&(String, String)>,
) -> Value {
    if let Some((mime, b64)) = image {
        json!({
            "type": "tool_result",
            "tool_use_id": tool_use_id,
            "is_error": !ok,
            "content": [
                {"type": "text", "text": text},
                {
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": mime,
                        "data": b64
                    }
                }
            ]
        })
    } else {
        json!({
            "type": "tool_result",
            "tool_use_id": tool_use_id,
            "content": text,
            "is_error": !ok
        })
    }
}

fn capture_live_screen_attachment(
    repo_root: &PathBuf,
    serial: Option<&str>,
    display_id: i32,
) -> Option<(Vec<u8>, String, String, String)> {
    let serial = serial?;
    let frame = adb::capture_screen_for_display(repo_root, serial, display_id).ok()?;
    let jpeg = mcp::encode_frame_preview_jpeg_bytes(&frame)?;
    let b64 = mcp::encode_base64(&jpeg);
    let caption = format!(
        "实时画面 ({}×{} · displayId={})",
        frame.width, frame.height, display_id
    );
    Some((jpeg, "image/jpeg".to_string(), b64, caption))
}

fn normalize_openai_endpoint(base_url: &str) -> String {
    let b = base_url.trim().trim_end_matches('/');
    if b.ends_with("/chat/completions") {
        b.to_string()
    } else {
        format!("{}/chat/completions", b)
    }
}

fn normalize_anthropic_endpoint(base_url: &str) -> String {
    let b = base_url.trim().trim_end_matches('/');
    if b.ends_with("/messages") {
        b.to_string()
    } else {
        format!("{}/messages", b)
    }
}

fn run_single_llm_turn_openai(
    req: &AiRunRequest,
    messages: &[Value],
    tools: Option<&Value>,
    cancel: &AiCancelHandle,
    tx: &Sender<IdeEvent>,
    ctx: &egui::Context,
) -> Result<TurnStreamResult, String> {
    let endpoint = normalize_openai_endpoint(&req.model.base_url);
    let mut payload = json!({
        "model": req.model.model.trim(),
        "messages": messages,
        "stream": true,
        "max_tokens": req.model.max_tokens.max(256),
    });
    // DeepSeek-R1 / o1/o3 系列推理模型对 temperature 有兼容限制，跳过 temperature 字段更稳妥
    let lower_model = req.model.model.to_lowercase();
    if !lower_model.contains("reasoner") && !lower_model.starts_with("o1") && !lower_model.starts_with("o3") {
        payload["temperature"] = json!(req.model.temperature);
    }
    if let Some(t) = tools {
        if t.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            payload["tools"] = t.clone();
            payload["tool_choice"] = json!("auto");
        }
    }

    let tmp_path = std::env::temp_dir().join(format!(
        "autoplay_ai_req_{}_{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::write(&tmp_path, payload.to_string()).map_err(|e| format!("写入临时请求文件失败: {}", e))?;

    let mut cmd = hidden_command("curl.exe");
    cmd.args([
        "-sS",
        "-N",
        "--no-buffer",
        "--connect-timeout",
        "20",
        "--max-time",
        "240",
        "-X",
        "POST",
        &endpoint,
        "-H",
        "Content-Type: application/json",
    ]);
    if !req.model.api_key.trim().is_empty() {
        cmd.args(["-H", &format!("Authorization: Bearer {}", req.model.api_key.trim())]);
    }
    cmd.args([
        "--data-binary",
        &format!("@{}", tmp_path.display()),
        "-w",
        "\n__HTTP_STATUS__:%{http_code}\n",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("启动 curl.exe 失败: {}", e)
    })?;
    if let Ok(mut g) = cancel.active_pid.lock() {
        *g = Some(child.id());
    }

    let stdout = child.stdout.take().ok_or_else(|| "无法读取响应流".to_string())?;
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut er) = stderr {
            use std::io::Read;
            let _ = er.read_to_string(&mut s);
        }
        s
    });

    let mut result = TurnStreamResult {
        assistant_text: String::new(),
        tool_calls: Vec::new(),
    };
    let mut tc_map: BTreeMap<usize, PendingToolCall> = BTreeMap::new();
    let mut raw_non_sse = String::new();
    let mut saw_sse = false;
    let mut http_status: u16 = 0;

    let reader = BufReader::new(stdout);
    for line_res in reader.lines() {
        if cancel.is_cancelled() {
            let _ = child.kill();
            break;
        }
        let Ok(line) = line_res else { break };
        if let Some(code_str) = line.strip_prefix("__HTTP_STATUS__:") {
            http_status = code_str.trim().parse().unwrap_or(0);
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        if let Some(data) = trimmed.strip_prefix("data:") {
            saw_sse = true;
            let data = data.trim();
            if data == "[DONE]" {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(err_obj) = v.get("error") {
                    let msg = err_obj
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or(&data);
                    let _ = fs::remove_file(&tmp_path);
                    return Err(format!("接口返回错误: {}", msg));
                }
                if let Some(choice) = v.get("choices").and_then(|c| c.get(0)) {
                    if let Some(delta) = choice.get("delta") {
                        if let Some(rc) = delta.get("reasoning_content").and_then(|x| x.as_str()) {
                            if !rc.is_empty() {
                                emit_ai(
                                    tx,
                                    ctx,
                                    AiEvent::ReasoningDelta {
                                        thread_id: req.thread_id.clone(),
                                        text: rc.to_string(),
                                    },
                                );
                            }
                        }
                        if let Some(ct) = delta.get("content").and_then(|x| x.as_str()) {
                            if !ct.is_empty() {
                                result.assistant_text.push_str(ct);
                                emit_ai(
                                    tx,
                                    ctx,
                                    AiEvent::Delta {
                                        thread_id: req.thread_id.clone(),
                                        text: ct.to_string(),
                                    },
                                );
                            }
                        }
                        if let Some(tcs) = delta.get("tool_calls").and_then(|x| x.as_array()) {
                            for tc in tcs {
                                let idx = tc.get("index").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
                                let entry = tc_map.entry(idx).or_default();
                                if let Some(id) = tc.get("id").and_then(|x| x.as_str()) {
                                    if !id.is_empty() {
                                        entry.id = id.to_string();
                                    }
                                }
                                if let Some(func) = tc.get("function") {
                                    if let Some(n) = func.get("name").and_then(|x| x.as_str()) {
                                        entry.name.push_str(n);
                                    }
                                    if let Some(a) = func.get("arguments").and_then(|x| x.as_str()) {
                                        entry.arguments.push_str(a);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        } else {
            raw_non_sse.push_str(trimmed);
            raw_non_sse.push('\n');
        }
    }

    let _ = child.wait();
    if let Ok(mut g) = cancel.active_pid.lock() {
        *g = None;
    }
    let _ = fs::remove_file(&tmp_path);
    let stderr_str = stderr_handle.join().unwrap_or_default();

    if cancel.is_cancelled() {
        return Err("已手动停止生成".to_string());
    }

    // 兼容非流式 JSON 响应或 HTTP 报错体
    if !saw_sse && !raw_non_sse.trim().is_empty() {
        if let Ok(v) = serde_json::from_str::<Value>(raw_non_sse.trim()) {
            if let Some(err_obj) = v.get("error") {
                let msg = err_obj
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or(raw_non_sse.trim());
                return Err(format!("HTTP {} | {}", http_status, msg));
            }
            if let Some(msg) = v.pointer("/choices/0/message") {
                if let Some(rc) = msg.get("reasoning_content").and_then(|x| x.as_str()) {
                    emit_ai(
                        tx,
                        ctx,
                        AiEvent::ReasoningDelta {
                            thread_id: req.thread_id.clone(),
                            text: rc.to_string(),
                        },
                    );
                }
                if let Some(ct) = msg.get("content").and_then(|x| x.as_str()) {
                    result.assistant_text.push_str(ct);
                    emit_ai(
                        tx,
                        ctx,
                        AiEvent::Delta {
                            thread_id: req.thread_id.clone(),
                            text: ct.to_string(),
                        },
                    );
                }
                if let Some(tcs) = msg.get("tool_calls").and_then(|x| x.as_array()) {
                    for (idx, tc) in tcs.iter().enumerate() {
                        tc_map.insert(
                            idx,
                            PendingToolCall {
                                id: tc.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                name: tc
                                    .pointer("/function/name")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .to_string(),
                                arguments: tc
                                    .pointer("/function/arguments")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("{}")
                                    .to_string(),
                            },
                        );
                    }
                }
            }
        } else if http_status >= 400 || http_status == 0 {
            let preview: String = raw_non_sse.chars().take(320).collect();
            return Err(format!("HTTP {} 请求失败: {} {}", http_status, preview.trim(), stderr_str.trim()));
        }
    } else if http_status >= 400 || (http_status == 0 && result.assistant_text.is_empty() && tc_map.is_empty()) {
        return Err(format!(
            "请求失败 (HTTP {}): {}",
            http_status,
            if stderr_str.trim().is_empty() {
                "请检查 Base URL、API Key 与网络代理"
            } else {
                stderr_str.trim()
            }
        ));
    }

    for (idx, mut tc) in tc_map {
        if tc.id.is_empty() {
            tc.id = format!("call_{}", idx);
        }
        if !tc.name.is_empty() {
            result.tool_calls.push(tc);
        }
    }
    Ok(result)
}

fn run_single_llm_turn_anthropic(
    req: &AiRunRequest,
    system_prompt: &str,
    messages: &[Value],
    tools: Option<&Value>,
    cancel: &AiCancelHandle,
    tx: &Sender<IdeEvent>,
    ctx: &egui::Context,
) -> Result<TurnStreamResult, String> {
    let endpoint = normalize_anthropic_endpoint(&req.model.base_url);
    let mut payload = json!({
        "model": req.model.model.trim(),
        "system": system_prompt,
        "messages": messages,
        "stream": true,
        "max_tokens": req.model.max_tokens.max(512),
    });
    if let Some(t) = tools {
        if t.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            payload["tools"] = t.clone();
        }
    }

    let tmp_path = std::env::temp_dir().join(format!(
        "autoplay_ai_anth_{}_{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::write(&tmp_path, payload.to_string()).map_err(|e| format!("写入临时请求文件失败: {}", e))?;

    let mut cmd = hidden_command("curl.exe");
    cmd.args([
        "-sS",
        "-N",
        "--no-buffer",
        "--connect-timeout",
        "20",
        "--max-time",
        "240",
        "-X",
        "POST",
        &endpoint,
        "-H",
        "Content-Type: application/json",
        "-H",
        "anthropic-version: 2023-06-01",
        "-H",
        &format!("x-api-key: {}", req.model.api_key.trim()),
        "--data-binary",
        &format!("@{}", tmp_path.display()),
        "-w",
        "\n__HTTP_STATUS__:%{http_code}\n",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("启动 curl.exe 失败: {}", e)
    })?;
    if let Ok(mut g) = cancel.active_pid.lock() {
        *g = Some(child.id());
    }

    let stdout = child.stdout.take().ok_or_else(|| "无法读取响应流".to_string())?;
    let stderr = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut er) = stderr {
            use std::io::Read;
            let _ = er.read_to_string(&mut s);
        }
        s
    });

    let mut result = TurnStreamResult {
        assistant_text: String::new(),
        tool_calls: Vec::new(),
    };
    let mut tc_map: BTreeMap<usize, PendingToolCall> = BTreeMap::new();
    let mut raw_non_sse = String::new();
    let mut saw_sse = false;
    let mut http_status: u16 = 0;

    let reader = BufReader::new(stdout);
    for line_res in reader.lines() {
        if cancel.is_cancelled() {
            let _ = child.kill();
            break;
        }
        let Ok(line) = line_res else { break };
        if let Some(code_str) = line.strip_prefix("__HTTP_STATUS__:") {
            http_status = code_str.trim().parse().unwrap_or(0);
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("event:") {
            continue;
        }
        if let Some(data) = trimmed.strip_prefix("data:") {
            saw_sse = true;
            if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                let ev_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
                match ev_type {
                    "content_block_start" => {
                        let idx = v.get("index").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
                        if let Some(cb) = v.get("content_block") {
                            if cb.get("type").and_then(|x| x.as_str()) == Some("tool_use") {
                                tc_map.insert(
                                    idx,
                                    PendingToolCall {
                                        id: cb.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                        name: cb.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                        arguments: String::new(),
                                    },
                                );
                            }
                        }
                    }
                    "content_block_delta" => {
                        let idx = v.get("index").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
                        if let Some(delta) = v.get("delta") {
                            let dtype = delta.get("type").and_then(|x| x.as_str()).unwrap_or("");
                            if dtype == "text_delta" {
                                if let Some(t) = delta.get("text").and_then(|x| x.as_str()) {
                                    result.assistant_text.push_str(t);
                                    emit_ai(
                                        tx,
                                        ctx,
                                        AiEvent::Delta {
                                            thread_id: req.thread_id.clone(),
                                            text: t.to_string(),
                                        },
                                    );
                                }
                            } else if dtype == "thinking_delta" {
                                if let Some(t) = delta.get("thinking").and_then(|x| x.as_str()) {
                                    emit_ai(
                                        tx,
                                        ctx,
                                        AiEvent::ReasoningDelta {
                                            thread_id: req.thread_id.clone(),
                                            text: t.to_string(),
                                        },
                                    );
                                }
                            } else if dtype == "input_json_delta" {
                                if let Some(pj) = delta.get("partial_json").and_then(|x| x.as_str()) {
                                    if let Some(tc) = tc_map.get_mut(&idx) {
                                        tc.arguments.push_str(pj);
                                    }
                                }
                            }
                        }
                    }
                    "error" => {
                        let msg = v
                            .pointer("/error/message")
                            .and_then(|x| x.as_str())
                            .unwrap_or(data.trim());
                        let _ = fs::remove_file(&tmp_path);
                        return Err(format!("Anthropic 返回错误: {}", msg));
                    }
                    _ => {}
                }
            }
        } else {
            raw_non_sse.push_str(trimmed);
        }
    }

    let _ = child.wait();
    if let Ok(mut g) = cancel.active_pid.lock() {
        *g = None;
    }
    let _ = fs::remove_file(&tmp_path);
    let stderr_str = stderr_handle.join().unwrap_or_default();

    if cancel.is_cancelled() {
        return Err("已手动停止生成".to_string());
    }
    if !saw_sse && (http_status >= 400 || http_status == 0) {
        let preview: String = raw_non_sse.chars().take(320).collect();
        return Err(format!("HTTP {} 请求失败: {} {}", http_status, preview.trim(), stderr_str.trim()));
    }
    for (idx, mut tc) in tc_map {
        if tc.id.is_empty() {
            tc.id = format!("toolu_{}", idx);
        }
        if tc.arguments.trim().is_empty() {
            tc.arguments = "{}".to_string();
        }
        if !tc.name.is_empty() {
            result.tool_calls.push(tc);
        }
    }
    Ok(result)
}

// ==================== 后台 Agent 多轮工具调用循环 ====================

pub fn spawn_ai_agent_turn(
    req: AiRunRequest,
    cancel: AiCancelHandle,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    cancel.reset();
    thread::spawn(move || {
        if req.model.base_url.trim().is_empty() || req.model.model.trim().is_empty() {
            emit_ai(
                &tx,
                &ctx,
                AiEvent::Finished {
                    thread_id: req.thread_id,
                    error: Some("请先点击右上角「⚙ 设置」配置 API 地址、API Key 和模型名称".to_string()),
                },
            );
            return;
        }
        let is_local = req.model.base_url.contains("127.0.0.1") || req.model.base_url.contains("localhost");
        if req.model.api_key.trim().is_empty() && !is_local {
            emit_ai(
                &tx,
                &ctx,
                AiEvent::Finished {
                    thread_id: req.thread_id,
                    error: Some("API Key 为空，请先点击右上角「⚙ 设置」填写 API Key".to_string()),
                },
            );
            return;
        }

        let system_prompt = build_system_prompt(&req);
        let full_user_content = if req.attached_context.trim().is_empty() {
            req.user_prompt.clone()
        } else {
            format!(
                "{}\n\n---\n### 附加上下文\n{}",
                req.user_prompt,
                req.attached_context.trim()
            )
        };

        // 若用户勾选了 `@实时画面`，在后台线程抓取真机/虚拟屏画面并实时推送缩略图与视觉附件
        let initial_image: Option<(String, String)> = if req.attach_screen_image {
            if let Some((jpeg, mime, b64, caption)) = capture_live_screen_attachment(
                &req.repo_root,
                req.selected_serial.as_deref(),
                req.active_display_id,
            ) {
                emit_ai(
                    &tx,
                    &ctx,
                    AiEvent::ImagePreview {
                        thread_id: req.thread_id.clone(),
                        jpeg_bytes: jpeg,
                        caption,
                    },
                );
                if req.model.supports_vision {
                    Some((mime, b64))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let max_rounds = if req.profile == AgentProfile::Minimal { 1 } else { 10 };

        match req.model.protocol {
            AiProtocol::OpenAiCompat => {
                let mut api_msgs: Vec<Value> = vec![json!({
                    "role": "system",
                    "content": system_prompt
                })];
                // 历史消息（最近 20 条）
                let skip = req.history.len().saturating_sub(20);
                for m in &req.history[skip..] {
                    if m.text.trim().is_empty() {
                        continue;
                    }
                    api_msgs.push(json!({
                        "role": match m.role {
                            ChatRole::User => "user",
                            ChatRole::Assistant => "assistant",
                        },
                        "content": m.text
                    }));
                }
                api_msgs.push(build_openai_user_message(
                    &full_user_content,
                    initial_image.as_ref(),
                ));

                let tools = if req.profile == AgentProfile::Minimal {
                    None
                } else {
                    Some(openai_tools_schema(&req))
                };

                for round in 0..max_rounds {
                    if cancel.is_cancelled() {
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::Finished {
                                thread_id: req.thread_id,
                                error: Some("已停止生成".to_string()),
                            },
                        );
                        return;
                    }
                    let turn_res = match run_single_llm_turn_openai(
                        &req,
                        &api_msgs,
                        tools.as_ref(),
                        &cancel,
                        &tx,
                        &ctx,
                    ) {
                        Ok(r) => r,
                        Err(e) => {
                            emit_ai(
                                &tx,
                                &ctx,
                                AiEvent::Finished {
                                    thread_id: req.thread_id,
                                    error: Some(e),
                                },
                            );
                            return;
                        }
                    };

                    if turn_res.tool_calls.is_empty() || round + 1 >= max_rounds {
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::Finished {
                                thread_id: req.thread_id,
                                error: None,
                            },
                        );
                        return;
                    }

                    // 将本轮 assistant + tool_calls 加入对话，并逐一执行本地工具
                    let tc_json: Vec<Value> = turn_res
                        .tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": if tc.arguments.trim().is_empty() { "{}" } else { &tc.arguments }
                                }
                            })
                        })
                        .collect();
                    api_msgs.push(json!({
                        "role": "assistant",
                        "content": if turn_res.assistant_text.is_empty() { Value::Null } else { json!(turn_res.assistant_text) },
                        "tool_calls": tc_json
                    }));

                    let mut vision_attachments: Vec<(String, String)> = Vec::new();
                    for tc in &turn_res.tool_calls {
                        let parsed_args =
                            serde_json::from_str::<Value>(&tc.arguments).unwrap_or_else(|_| json!({}));
                        let args_preview = format_tool_args_preview(&tc.name, &parsed_args);
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::ToolStart {
                                thread_id: req.thread_id.clone(),
                                call_id: tc.id.clone(),
                                name: tc.name.clone(),
                                args_preview,
                            },
                        );

                        let outcome = execute_agent_tool(&tc.name, &parsed_args, &req);
                        if let Some(change) = outcome.file_change {
                            emit_ai(
                                &tx,
                                &ctx,
                                AiEvent::FileChanged {
                                    thread_id: req.thread_id.clone(),
                                    change,
                                },
                            );
                        }
                        if let Some((mime, b64)) = outcome.image_base64 {
                            if let Some(raw_jpeg) = decode_base64_bytes(&b64) {
                                emit_ai(
                                    &tx,
                                    &ctx,
                                    AiEvent::ImagePreview {
                                        thread_id: req.thread_id.clone(),
                                        jpeg_bytes: raw_jpeg,
                                        caption: format!("工具截屏 ({})", tc.name),
                                    },
                                );
                            }
                            if req.model.supports_vision {
                                vision_attachments.push((mime, b64));
                            }
                        }
                        let preview: String = outcome.text.chars().take(600).collect();
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::ToolDone {
                                thread_id: req.thread_id.clone(),
                                call_id: tc.id.clone(),
                                ok: outcome.ok,
                                output_preview: preview,
                            },
                        );

                        api_msgs.push(json!({
                            "role": "tool",
                            "tool_call_id": tc.id,
                            "content": outcome.text
                        }));
                    }
                    // 若工具返回了截图且模型开启视觉能力，紧跟一条多模态图像消息让模型亲眼看屏！
                    for img in &vision_attachments {
                        api_msgs.push(build_openai_user_message(
                            "[AutoPlay 实时画面附件] 以上是刚才 capture_screen 截取的真实设备/虚拟屏画面，请结合图像内容继续完成任务。",
                            Some(img),
                        ));
                    }
                    // 分隔下一轮输出文本
                    if !turn_res.assistant_text.is_empty() && !turn_res.assistant_text.ends_with('\n') {
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::Delta {
                                thread_id: req.thread_id.clone(),
                                text: "\n\n".to_string(),
                            },
                        );
                    }
                }
            }
            AiProtocol::Anthropic => {
                let mut api_msgs: Vec<Value> = Vec::new();
                let skip = req.history.len().saturating_sub(20);
                for m in &req.history[skip..] {
                    if m.text.trim().is_empty() {
                        continue;
                    }
                    api_msgs.push(json!({
                        "role": match m.role {
                            ChatRole::User => "user",
                            ChatRole::Assistant => "assistant",
                        },
                        "content": m.text
                    }));
                }
                api_msgs.push(build_anthropic_user_message(
                    &full_user_content,
                    initial_image.as_ref(),
                ));

                let tools = if req.profile == AgentProfile::Minimal {
                    None
                } else {
                    Some(anthropic_tools_schema(&req))
                };

                for round in 0..max_rounds {
                    if cancel.is_cancelled() {
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::Finished {
                                thread_id: req.thread_id,
                                error: Some("已停止生成".to_string()),
                            },
                        );
                        return;
                    }
                    let turn_res = match run_single_llm_turn_anthropic(
                        &req,
                        &system_prompt,
                        &api_msgs,
                        tools.as_ref(),
                        &cancel,
                        &tx,
                        &ctx,
                    ) {
                        Ok(r) => r,
                        Err(e) => {
                            emit_ai(
                                &tx,
                                &ctx,
                                AiEvent::Finished {
                                    thread_id: req.thread_id,
                                    error: Some(e),
                                },
                            );
                            return;
                        }
                    };

                    if turn_res.tool_calls.is_empty() || round + 1 >= max_rounds {
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::Finished {
                                thread_id: req.thread_id,
                                error: None,
                            },
                        );
                        return;
                    }

                    let mut assistant_blocks = Vec::new();
                    if !turn_res.assistant_text.is_empty() {
                        assistant_blocks.push(json!({"type": "text", "text": turn_res.assistant_text}));
                    }
                    let mut tool_result_blocks = Vec::new();
                    for tc in &turn_res.tool_calls {
                        let parsed_args =
                            serde_json::from_str::<Value>(&tc.arguments).unwrap_or_else(|_| json!({}));
                        assistant_blocks.push(json!({
                            "type": "tool_use",
                            "id": tc.id,
                            "name": tc.name,
                            "input": parsed_args
                        }));
                        let args_preview = format_tool_args_preview(&tc.name, &parsed_args);
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::ToolStart {
                                thread_id: req.thread_id.clone(),
                                call_id: tc.id.clone(),
                                name: tc.name.clone(),
                                args_preview,
                            },
                        );
                        let outcome = execute_agent_tool(&tc.name, &parsed_args, &req);
                        if let Some(change) = outcome.file_change {
                            emit_ai(
                                &tx,
                                &ctx,
                                AiEvent::FileChanged {
                                    thread_id: req.thread_id.clone(),
                                    change,
                                },
                            );
                        }
                        let vision_img = if let Some((mime, b64)) = outcome.image_base64 {
                            if let Some(raw_jpeg) = decode_base64_bytes(&b64) {
                                emit_ai(
                                    &tx,
                                    &ctx,
                                    AiEvent::ImagePreview {
                                        thread_id: req.thread_id.clone(),
                                        jpeg_bytes: raw_jpeg,
                                        caption: format!("工具截屏 ({})", tc.name),
                                    },
                                );
                            }
                            if req.model.supports_vision {
                                Some((mime, b64))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        let preview: String = outcome.text.chars().take(600).collect();
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::ToolDone {
                                thread_id: req.thread_id.clone(),
                                call_id: tc.id.clone(),
                                ok: outcome.ok,
                                output_preview: preview,
                            },
                        );
                        tool_result_blocks.push(build_anthropic_tool_result(
                            &tc.id,
                            &outcome.text,
                            outcome.ok,
                            vision_img.as_ref(),
                        ));
                    }
                    api_msgs.push(json!({"role": "assistant", "content": assistant_blocks}));
                    api_msgs.push(json!({"role": "user", "content": tool_result_blocks}));
                }
            }
        }
    });
}

fn format_tool_args_preview(name: &str, args: &Value) -> String {
    match name {
        "read_file" | "write_file" | "edit_file" | "delete_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "search_api" | "search_in_files" => args
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "delete_rc_resource" => args
            .get("var_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| args.get("entry_name").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string(),
        "launch_app" => format!(
            "{} (d={})",
            args.get("package_name").and_then(|v| v.as_str()).unwrap_or(""),
            args.get("display_id").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "ocr_screen" => format!(
            "{} d={}",
            args.get("version").and_then(|v| v.as_str()).unwrap_or("v6"),
            args.get("display_id").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "pack_binary" => format!(
            "embed={}",
            args.get("embed_deps").and_then(|v| v.as_bool()).unwrap_or(true)
        ),
        "pack_apk" => args
            .get("app_name")
            .and_then(|v| v.as_str())
            .unwrap_or("APK")
            .to_string(),
        "connect_adb" => args
            .get("address")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "device_tap" => format!(
            "({}, {}) d={}",
            args.get("x").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("y").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("display_id").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "device_swipe" => format!(
            "({},{})->({},{})",
            args.get("x1").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("y1").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("x2").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("y2").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "device_key" => format!(
            "key={}",
            args.get("keycode").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "device_input_text" => args
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "adb_shell" => args
            .get("command")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(40)
            .collect(),
        "dump_ui_nodes" | "inspect_device" | "capture_screen" => format!(
            "displayId={}",
            args.get("display_id").and_then(|v| v.as_i64()).unwrap_or(0)
        ),
        "find_ui_nodes" => {
            let mut p = Vec::new();
            if let Some(t) = args.get("text").and_then(|v| v.as_str()) {
                if !t.is_empty() { p.push(format!("text={}", t)); }
            }
            if let Some(i) = args.get("id").and_then(|v| v.as_str()) {
                if !i.is_empty() { p.push(format!("id={}", i)); }
            }
            p.join(" ")
        }
        "sample_pixel" => format!(
            "({},{}) {}x{}",
            args.get("x").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("y").and_then(|v| v.as_i64()).unwrap_or(0),
            args.get("cols").and_then(|v| v.as_i64()).unwrap_or(1),
            args.get("rows").and_then(|v| v.as_i64()).unwrap_or(1)
        ),
        "find_multi_colors" | "detect_multi_colors" | "save_color_to_rc" => args
            .get("var_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "find_image_template" => args
            .get("template_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "crop_screen_to_rc" => args
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "run_project" => format!(
            "timeout={}s",
            args.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(8)
        ),
        "manage_project" => args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("status")
            .to_string(),
        "tap_by_text" => args
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        "eval_lua" => args
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .chars()
            .take(36)
            .collect(),
        "read_run_log" => format!(
            "lines={}",
            args.get("lines").and_then(|v| v.as_u64()).unwrap_or(80)
        ),
        _ => String::new(),
    }
}

/// 后台快速检测本机已安装的外部 CLI Agent（Claude Code / Codex / Gemini CLI / Qwen Code / Kimi CLI 等）
pub fn spawn_detect_cli_agents(tx: Sender<IdeEvent>, ctx: egui::Context) {
    thread::spawn(move || {
        let mut installed = Vec::new();
        for spec in CLI_AGENTS {
            let ok = hidden_command("where.exe")
                .arg(spec.bin)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if ok {
                installed.push(spec.id.to_string());
            }
        }
        emit_ai(&tx, &ctx, AiEvent::CliAgentsDetected(installed));
    });
}

/// 调用本机已安装的外部 CLI Agent（优先建立 ACP 双向长连接并注入 AutoPlay 36 项 MCP，失败时自动降级单轮 CLI）
pub fn spawn_cli_agent_turn(
    agent_id: String,
    thread_id: String,
    prompt: String,
    attached_context: String,
    attach_screen_image: bool,
    project_root: Option<PathBuf>,
    repo_root: PathBuf,
    selected_serial: Option<String>,
    active_display_id: i32,
    profile: AgentProfile,
    auto_apply_edits: bool,
    cancel: AiCancelHandle,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    cancel.reset();
    thread::spawn(move || {
        let Some(spec) = acp_client::find_cli_agent(&agent_id) else {
            emit_ai(
                &tx,
                &ctx,
                AiEvent::Finished {
                    thread_id,
                    error: Some(format!("未知的外部 Agent: {}", agent_id)),
                },
            );
            return;
        };

        let attached_img = if attach_screen_image {
            capture_live_screen_attachment(&repo_root, selected_serial.as_deref(), active_display_id)
                .map(|(jpeg, mime, b64, caption)| {
                    emit_ai(
                        &tx,
                        &ctx,
                        AiEvent::ImagePreview {
                            thread_id: thread_id.clone(),
                            jpeg_bytes: jpeg,
                            caption,
                        },
                    );
                    (mime, b64)
                })
        } else {
            None
        };

        // 1. 优先尝试 ACP 双向持久长连接（保留多轮记忆 + 自动注入 AutoPlay 36 项 MCP 工具！）
        if !spec.acp_args.is_empty() {
            match acp_client::run_acp_persistent_turn(
                spec,
                &thread_id,
                &prompt,
                &attached_context,
                attached_img.as_ref(),
                project_root.as_deref(),
                selected_serial.as_deref(),
                profile,
                auto_apply_edits,
                &cancel,
                &tx,
                &ctx,
            ) {
                Ok(()) => {
                    emit_ai(
                        &tx,
                        &ctx,
                        AiEvent::Finished {
                            thread_id,
                            error: None,
                        },
                    );
                    return;
                }
                Err(acp_err) => {
                    if cancel.is_cancelled() {
                        emit_ai(
                            &tx,
                            &ctx,
                            AiEvent::Finished {
                                thread_id,
                                error: Some(acp_err),
                            },
                        );
                        return;
                    }
                    // 若 CLI 版本暂不支持 ACP，无缝回退到非交互 CLI 流式执行
                }
            }
        }

        // 2. 降级方案：单轮 CLI 流式执行
        let full_prompt = if attached_context.trim().is_empty() {
            prompt
        } else {
            format!("{}\n\n---\n{}", prompt, attached_context.trim())
        };

        let mut cmd = hidden_command("cmd");
        cmd.arg("/C").arg(spec.bin);
        for a in spec.prompt_args {
            cmd.arg(a);
        }
        cmd.arg(&full_prompt);
        if let Some(root) = project_root {
            cmd.current_dir(root);
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                emit_ai(
                    &tx,
                    &ctx,
                    AiEvent::Finished {
                        thread_id,
                        error: Some(format!(
                            "启动 {} ({}) 失败: {}\n安装命令: {}",
                            spec.name, spec.bin, e, spec.install_cmd
                        )),
                    },
                );
                return;
            }
        };

        if let Ok(mut g) = cancel.active_pid.lock() {
            *g = Some(child.id());
        }

        let stderr_handle = child.stderr.take().map(|err| {
            thread::spawn(move || {
                let mut err_buf = String::new();
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    if !line.trim().is_empty() {
                        err_buf.push_str(&line);
                        err_buf.push('\n');
                    }
                }
                err_buf
            })
        });

        let mut had_output = false;
        if let Some(stdout) = child.stdout.take() {
            let reader = BufReader::new(stdout);
            for line_res in reader.lines() {
                if cancel.is_cancelled() {
                    let _ = child.kill();
                    break;
                }
                if let Ok(line) = line_res {
                    had_output = true;
                    emit_ai(
                        &tx,
                        &ctx,
                        AiEvent::Delta {
                            thread_id: thread_id.clone(),
                            text: format!("{}\n", line),
                        },
                    );
                }
            }
        }

        let status = child.wait().ok();
        if let Ok(mut g) = cancel.active_pid.lock() {
            *g = None;
        }
        let err_out = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();

        if cancel.is_cancelled() {
            emit_ai(
                &tx,
                &ctx,
                AiEvent::Finished {
                    thread_id,
                    error: Some("已手动停止生成".to_string()),
                },
            );
            return;
        }

        let ok = status.map(|s| s.success()).unwrap_or(false);
        if !ok && !had_output {
            emit_ai(
                &tx,
                &ctx,
                AiEvent::Finished {
                    thread_id,
                    error: Some(format!(
                        "{} 执行退出异常：{}",
                        spec.name,
                        if err_out.trim().is_empty() {
                            "请确认该 CLI 已完成登录授权"
                        } else {
                            err_out.trim()
                        }
                    )),
                },
            );
        } else {
            emit_ai(
                &tx,
                &ctx,
                AiEvent::Finished {
                    thread_id,
                    error: None,
                },
            );
        }
    });
}

fn decode_base64_bytes(input: &str) -> Option<Vec<u8>> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input
        .bytes()
        .filter(|&b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks_exact(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

/// 异步探测外部 MCP Server 的可用工具列表
pub fn spawn_probe_mcp_server(
    cfg: ExternalMcpServerConfig,
    tx: Sender<IdeEvent>,
    ctx: egui::Context,
) {
    thread::spawn(move || {
        let res = mcp::probe_external_server(&cfg);
        emit_ai(&tx, &ctx, AiEvent::McpProbeResult(res));
    });
}

/// 一键连通性测试（设置面板使用）
pub fn spawn_test_connection(model: AiModelEntry, tx: Sender<IdeEvent>, ctx: egui::Context) {
    thread::spawn(move || {
        let cancel = AiCancelHandle::default();
        let req = AiRunRequest {
            thread_id: "__test__".to_string(),
            model: model.clone(),
            profile: AgentProfile::Minimal,
            auto_apply_edits: false,
            custom_rules: String::new(),
            history: Vec::new(),
            user_prompt: "Reply with OK".to_string(),
            attached_context: String::new(),
            project_root: None,
            repo_root: PathBuf::new(),
            selected_serial: None,
            active_display_id: 0,
            attach_screen_image: false,
            mcp_groups: McpToolGroups::default(),
            external_servers: Vec::new(),
            external_tools: Vec::new(),
        };
        let t0 = std::time::Instant::now();
        let res = match model.protocol {
            AiProtocol::OpenAiCompat => {
                let msgs = vec![json!({"role": "user", "content": "Reply with OK only."})];
                run_single_llm_turn_openai(&req, &msgs, None, &cancel, &tx, &ctx)
            }
            AiProtocol::Anthropic => {
                let msgs = vec![json!({"role": "user", "content": "Reply with OK only."})];
                run_single_llm_turn_anthropic(&req, "Be brief.", &msgs, None, &cancel, &tx, &ctx)
            }
        };
        let final_res = match res {
            Ok(r) => Ok(format!(
                "连接成功 ({} ms) | 响应: {}",
                t0.elapsed().as_millis(),
                r.assistant_text.trim().chars().take(48).collect::<String>()
            )),
            Err(e) => Err(e),
        };
        emit_ai(&tx, &ctx, AiEvent::ConnectionTestResult(final_res));
    });
}

#[cfg(test)]
mod vision_tests {
    use super::*;

    #[test]
    fn test_multimodal_payload_builders_and_base64_roundtrip() {
        let sample = b"hello_jpeg_bytes_123456";
        let b64 = mcp::encode_base64(sample);
        assert_eq!(decode_base64_bytes(&b64).unwrap(), sample);

        let img = ("image/jpeg".to_string(), b64.clone());
        let oai = build_openai_user_message("看看这个界面", Some(&img));
        assert_eq!(oai["role"], "user");
        assert_eq!(oai["content"][1]["type"], "image_url");
        assert!(oai["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));

        let anth_u = build_anthropic_user_message("看看这个界面", Some(&img));
        assert_eq!(anth_u["content"][0]["type"], "image");
        assert_eq!(anth_u["content"][0]["source"]["media_type"], "image/jpeg");

        let anth_t = build_anthropic_tool_result("toolu_1", "截屏成功", true, Some(&img));
        assert_eq!(anth_t["type"], "tool_result");
        assert_eq!(anth_t["content"][1]["type"], "image");
        assert_eq!(anth_t["content"][1]["source"]["data"], b64);
    }
}
