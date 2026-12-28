use crate::core::adb;
use crate::core::ai_agent::{compute_line_diff, FileChangeCard, FileChangeStatus};
use crate::core::lua_lsp;
use crate::core::packager::{self, ApkPackConfig, CompileMode, PackConfig};
use crate::core::project::{self, ProjectLanguage};
use crate::core::rc_archive::{self, RcArchive};
use crate::core::snippets;
use crate::core::state::{
    detect_repo_root, find_adb_path, hidden_command, now_hms, resolve_abi_dist_dir,
    resolve_dex_path, resolve_runtime_root,
};
use image::imageops::FilterType;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

// ==================== MCP 工具分组开关 & 外部 MCP Server 配置 ====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolGroups {
    #[serde(default = "default_true")]
    pub project_tools: bool,
    #[serde(default = "default_true")]
    pub device_tools: bool,
    #[serde(default = "default_true")]
    pub node_tools: bool,
    #[serde(default = "default_true")]
    pub color_tools: bool,
    #[serde(default = "default_true")]
    pub run_tools: bool,
    #[serde(default = "default_true")]
    pub pack_tools: bool,
}

fn default_true() -> bool {
    true
}

impl Default for McpToolGroups {
    fn default() -> Self {
        Self {
            project_tools: true,
            device_tools: true,
            node_tools: true,
            color_tools: true,
            run_tools: true,
            pack_tools: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalMcpServerConfig {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default)]
    pub group: String,
    /// 若来自外部 MCP Server，则记录对应服务器 ID 与原始工具名
    #[serde(default)]
    pub external_server_id: Option<String>,
    #[serde(default)]
    pub external_tool_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExternalServerProbeResult {
    pub server_id: String,
    pub ok: bool,
    pub message: String,
    pub tools: Vec<McpToolSpec>,
}

#[derive(Debug, Clone)]
pub struct McpExecContext {
    pub project_root: Option<PathBuf>,
    pub repo_root: PathBuf,
    pub selected_serial: Option<String>,
    pub active_display_id: i32,
    pub allow_writes: bool,
    pub auto_apply_edits: bool,
}

#[derive(Debug, Clone)]
pub struct McpToolOutcome {
    pub ok: bool,
    pub text: String,
    pub file_change: Option<FileChangeCard>,
    /// 可选多模态图片数据 (mime_type, base64)，供 MCP 客户端（Claude / GPT-4o / Gemini）直接看图
    pub image_base64: Option<(String, String)>,
}

// ==================== 36 个内置 AutoPlay MCP 工具定义 ====================

pub fn builtin_tool_specs(groups: &McpToolGroups, allow_writes: bool) -> Vec<McpToolSpec> {
    let mut tools = Vec::new();

    if groups.project_tools {
        tools.push(McpToolSpec {
            name: "list_files".to_string(),
            description: "列出当前 AutoPlay 项目中的所有文件（脚本/界面/资源/动态库）".to_string(),
            input_schema: json!({"type": "object", "properties": {}, "required": []}),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "read_file".to_string(),
            description: "读取当前项目内指定相对路径文件（如 脚本/main.lua、界面/界面.ui）".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "相对于项目根目录的路径，例如 脚本/main.lua"},
                    "start_line": {"type": "integer", "description": "可选起始行号（从1起）"},
                    "end_line": {"type": "integer", "description": "可选结束行号（含）"}
                },
                "required": ["path"]
            }),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "search_api".to_string(),
            description: "检索 AutoPlay 官方 api.json 函数签名、参数说明与示例代码，写脚本前不确定用法时必调".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "关键词，如 FindMultiColors、uiacc、vdisplay、ppocr、ui.load、thread"}
                },
                "required": ["query"]
            }),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "get_rc_resources".to_string(),
            description: "查看当前项目 资源/资源.rc 中所有模板图片名、多点找色(find-colors.txt)与多点比色(compare-colors.txt)配置".to_string(),
            input_schema: json!({"type": "object", "properties": {}, "required": []}),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "search_in_files".to_string(),
            description: "在当前项目全部脚本/界面/配置文件中按关键词全局搜索代码，返回文件路径与匹配行号".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "要搜索的文本关键词"},
                    "case_sensitive": {"type": "boolean", "description": "是否区分大小写，默认 false"}
                },
                "required": ["query"]
            }),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "get_static_ui_guide".to_string(),
            description: "获取 AutoPlay 静态 XML 界面（.ui 文件）的完整语法规范：根标签 <Layout>、<Row> 宽度规则、全部 14 种控件属性及 Lua ui.load/page:bind 生命周期写法".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "topic": {"type": "string", "description": "可选过滤主题，如 layout / controls / events / all（默认 all）"}
                },
                "required": []
            }),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        if allow_writes {
            tools.push(McpToolSpec {
                name: "write_file".to_string(),
                description: "在当前项目中新建或完整覆写文件（如 脚本/main.lua、界面/界面.ui）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "相对于项目根目录的文件路径"},
                        "content": {"type": "string", "description": "完整 UTF-8 内容"}
                    },
                    "required": ["path", "content"]
                }),
                group: "project".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "edit_file".to_string(),
                description: "对项目内已有文件执行精准局部替换（old_text 必须匹配文件中现有代码）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "相对于项目根目录的文件路径"},
                        "old_text": {"type": "string", "description": "原文件中待替换的代码片段"},
                        "new_text": {"type": "string", "description": "替换后的新代码片段"}
                    },
                    "required": ["path", "old_text", "new_text"]
                }),
                group: "project".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "delete_file".to_string(),
                description: "安全删除当前项目内的指定文件（不可越界，不可删除 autoplay.project.json）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "相对于项目根目录的文件路径"}
                    },
                    "required": ["path"]
                }),
                group: "project".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "delete_rc_resource".to_string(),
                description: "删除 资源/资源.rc 中的图片模板文件，或删除 find-colors.txt / compare-colors.txt 中的指定变量".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "entry_name": {"type": "string", "description": "要删除的资源文件名（如 btn_old.png）；若删除色点变量则填 find-colors.txt 或 compare-colors.txt"},
                        "var_name": {"type": "string", "description": "可选：仅删除 find-colors.txt / compare-colors.txt 中的该变量名"}
                    },
                    "required": ["entry_name"]
                }),
                group: "project".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
        }
        tools.push(McpToolSpec {
            name: "manage_project".to_string(),
            description: "查询当前项目状态、列出最近项目、动态切换打开已有项目、新建标准 AutoPlay 项目，或在会话内切换默认设备序列号与屏幕 display_id".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["status", "list_recent", "open", "create", "set_device"],
                        "description": "status=查看当前项目与设备上下文；list_recent=列出最近项目；open=切换到指定项目目录；create=新建标准项目并激活；set_device=切换默认 serial/display_id"
                    },
                    "path": {"type": "string", "description": "open 时填项目根目录路径；create 时可选填父目录路径（默认工作区 projects/）"},
                    "name": {"type": "string", "description": "create 时必填新项目名称"},
                    "serial": {"type": "string", "description": "set_device 时设置默认 ADB 设备序列号"},
                    "display_id": {"type": "integer", "description": "set_device 时设置默认屏幕 ID（0 为主屏）"}
                },
                "required": ["action"]
            }),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "check_project".to_string(),
            description: "毫秒级离线静态体检：校验全部 脚本/*.lua 语法、解析校验全部 界面/*.ui XML 布局与重复控件 ID 清单，并汇报打包所需的原生 .so 与 OCR 模型依赖".to_string(),
            input_schema: json!({"type": "object", "properties": {}, "required": []}),
            group: "project".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
    }

    if groups.device_tools {
        tools.push(McpToolSpec {
            name: "list_devices".to_string(),
            description: "列出所有通过 ADB 连接的安卓设备（序列号、型号、ABI、Android API、分辨率、电量）".to_string(),
            input_schema: json!({"type": "object", "properties": {}, "required": []}),
            group: "device".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "get_device_info".to_string(),
            description: "读取当前安卓设备的完整硬件与运行环境诊断：型号、品牌、Android 版本/API、ABI、分辨率/DPI、电量、总内存/可用内存、前台应用、UIHost 悬浮窗权限及 /data/local/tmp/autoplay 引擎同步就绪状态".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "serial": {"type": "string", "description": "可选设备序列号，省略则使用当前选中设备"}
                },
                "required": []
            }),
            group: "device".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "connect_adb".to_string(),
            description: "通过网络 ADB 连接安卓设备或模拟器（如 127.0.0.1:5555）".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "address": {"type": "string", "description": "IP:端口，例如 127.0.0.1:5555"}
                },
                "required": ["address"]
            }),
            group: "device".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "list_displays".to_string(),
            description: "扫描设备上所有屏幕，包含主屏(0)和当前活跃的虚拟屏(AutoPlayVD) ID 与分辨率".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "serial": {"type": "string", "description": "可选设备序列号，省略则使用当前选中设备"}
                },
                "required": []
            }),
            group: "device".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        if allow_writes {
            tools.push(McpToolSpec {
                name: "device_tap".to_string(),
                description: "直接点击安卓设备（或指定虚拟屏 display_id）上的坐标 (x, y)".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "x": {"type": "integer", "description": "X 坐标"},
                        "y": {"type": "integer", "description": "Y 坐标"},
                        "display_id": {"type": "integer", "description": "可选屏幕 ID，0 为主屏"},
                        "serial": {"type": "string", "description": "可选设备序列号"}
                    },
                    "required": ["x", "y"]
                }),
                group: "device".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "device_swipe".to_string(),
                description: "在安卓设备（或虚拟屏）上从 (x1,y1) 滑动到 (x2,y2)".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "x1": {"type": "integer"},
                        "y1": {"type": "integer"},
                        "x2": {"type": "integer"},
                        "y2": {"type": "integer"},
                        "duration_ms": {"type": "integer", "description": "滑动时长(毫秒)，默认 300"},
                        "display_id": {"type": "integer", "description": "可选屏幕 ID，0 为主屏"},
                        "serial": {"type": "string"}
                    },
                    "required": ["x1", "y1", "x2", "y2"]
                }),
                group: "device".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "device_key".to_string(),
                description: "向安卓设备发送按键事件（常用 keycode：3=Home, 4=返回, 26=电源, 66=回车, 67=退格）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "keycode": {"type": "integer", "description": "Android KeyEvent 键值"},
                        "display_id": {"type": "integer", "description": "可选屏幕 ID"},
                        "serial": {"type": "string"}
                    },
                    "required": ["keycode"]
                }),
                group: "device".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "device_input_text".to_string(),
                description: "向安卓设备输入框输入文本（完整支持中文/Unicode 与 ASCII！纯 ASCII 走极速 input，含中文或指定 target_id/target_text 时自动通过 AutoPlay uiacc SetText 精准写入）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "text": {"type": "string", "description": "待输入文本（支持中文、英文、符号）"},
                        "target_id": {"type": "string", "description": "可选：目标输入框 resource-id 包含匹配"},
                        "target_text": {"type": "string", "description": "可选：目标输入框现有文字或 hint 包含匹配"},
                        "display_id": {"type": "integer"},
                        "serial": {"type": "string"}
                    },
                    "required": ["text"]
                }),
                group: "device".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "adb_shell".to_string(),
                description: "在已连接的安卓设备上执行 adb shell 命令（如查看前台包名、启动 App、检查日志）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": {"type": "string", "description": "要执行的 shell 命令"},
                        "serial": {"type": "string"}
                    },
                    "required": ["command"]
                }),
                group: "device".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "launch_app".to_string(),
                description: "在主屏(0)或指定虚拟屏(display_id)上启动指定包名或 包名/Activity 的安卓应用".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "package_name": {"type": "string", "description": "应用包名或 包名/Activity，例如 com.android.settings"},
                        "display_id": {"type": "integer", "description": "目标屏幕 ID，0 为主屏，虚拟屏填对应 ID"},
                        "serial": {"type": "string"}
                    },
                    "required": ["package_name"]
                }),
                group: "device".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
        }
        tools.push(McpToolSpec {
            name: "get_foreground_app".to_string(),
            description: "查询设备当前前台包名、焦点 Activity 以及各虚拟屏当前运行的顶层页面".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "device".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "read_logcat".to_string(),
            description: "读取设备最近的 logcat 日志（默认过滤 AutoPlay / Lua / AndroidRuntime / FATAL 崩溃栈，方便排查脚本或闪退问题）".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "filter": {"type": "string", "description": "grep 过滤正则，默认 AutoPlay|AndroidRuntime|FATAL|Lua|Exception"},
                    "lines": {"type": "integer", "description": "返回最大行数，默认 80"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "device".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
    }

    if groups.node_tools {
        tools.push(McpToolSpec {
            name: "dump_ui_nodes".to_string(),
            description: "抓取安卓设备主屏或指定虚拟屏 (display_id) 的实时 UI 节点树（含 id/text/desc/class/clickable/bounds/center）".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "display_id": {"type": "integer", "description": "屏幕 ID，0 为主屏，虚拟屏填对应 ID"},
                    "only_clickable": {"type": "boolean", "description": "是否仅返回可点击节点，默认 false"},
                    "limit": {"type": "integer", "description": "最大返回节点数，默认 80"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "node".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "find_ui_nodes".to_string(),
            description: "按节点助手的「找节点测试」条件筛选实时 UI 节点，并返回命中节点详情及可直接运行的 uiacc Lua 代码".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "display_id": {"type": "integer"},
                    "id": {"type": "string", "description": "resource-id 匹配"},
                    "id_contains": {"type": "boolean", "description": "true 为包含匹配，false 为精确匹配"},
                    "text": {"type": "string", "description": "文本匹配"},
                    "text_contains": {"type": "boolean", "description": "默认 true"},
                    "desc": {"type": "string", "description": "content-desc 匹配"},
                    "class_name": {"type": "string", "description": "类名包含匹配"},
                    "package_name": {"type": "string", "description": "包名精确匹配"},
                    "clickable": {"type": "boolean"},
                    "enabled": {"type": "boolean"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "node".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        if allow_writes {
            tools.push(McpToolSpec {
                name: "tap_by_text".to_string(),
                description: "一步语义定位并点击屏幕上的目标文字：优先在免无障碍 UI 节点树 (text/desc) 中匹配点击，若节点树未命中（如游戏/自绘界面）可自动降级调用 PP-OCRv6 识字并点击".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "text": {"type": "string", "description": "要查找并点击的目标文字"},
                        "exact": {"type": "boolean", "description": "是否要求完全相等（默认 false 为包含匹配）"},
                        "index": {"type": "integer", "description": "命中多个时点击第几个（从 1 起，默认 1）"},
                        "fallback_ocr": {"type": "boolean", "description": "节点未找到时是否自动回退到 PP-OCRv6 识字点击，默认 true"},
                        "display_id": {"type": "integer", "description": "屏幕 ID，0 为主屏"},
                        "serial": {"type": "string"}
                    },
                    "required": ["text"]
                }),
                group: "node".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
        }
    }

    if groups.color_tools {
        tools.push(McpToolSpec {
            name: "capture_screen".to_string(),
            description: "截取主屏或指定虚拟屏 (display_id) 的当前真实画面并保存为 PNG，同时附带 Base64 图像供多模态 AI 直接视觉看屏".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "display_id": {"type": "integer", "description": "屏幕 ID，0 为主屏"},
                    "save_path": {"type": "string", "description": "可选保存路径，省略则存到系统临时目录"},
                    "include_image": {"type": "boolean", "description": "是否在 MCP 响应中附带 Base64 图片（默认 true）"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "color".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "ocr_screen".to_string(),
            description: "调用设备端内置 PP-OCRv6/v5 引擎识别主屏或虚拟屏指定区域内的文字、置信度与中心坐标".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "roi": {"type": "array", "items": {"type": "integer"}, "description": "识别范围 [x1,y1,x2,y2]，默认全屏 [0,0,0,0]"},
                    "version": {"type": "string", "enum": ["v6", "v5"], "description": "OCR 模型版本，默认 v6"},
                    "color_filter": {"type": "string", "description": "可选偏色过滤字符串"},
                    "display_id": {"type": "integer", "description": "屏幕 ID，0 为主屏"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "color".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "sample_pixel".to_string(),
            description: "截取屏幕并在 (x, y) 采样单点或向左向下 cols×rows 点阵（间距 step），返回色串与多点找色参数".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "x": {"type": "integer"},
                    "y": {"type": "integer"},
                    "cols": {"type": "integer", "description": "点阵列数，默认 1（单点）；如填 4 则向左取 4 列"},
                    "rows": {"type": "integer", "description": "点阵行数，默认 1；如填 4 则向下取 4 行"},
                    "step": {"type": "integer", "description": "点阵间距像素，默认 7"},
                    "tol": {"type": "string", "description": "偏色，默认 101010"},
                    "display_id": {"type": "integer"},
                    "serial": {"type": "string"}
                },
                "required": ["x", "y"]
            }),
            group: "color".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "find_multi_colors".to_string(),
            description: "在当前设备/虚拟屏画面上执行图色助手「多点找色测试」，支持直接传 资源.rc 中 find-colors.txt 的变量名或自定义绝对/相对色串".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "var_name": {"type": "string", "description": "可选：资源.rc 中 find-colors.txt 已保存的变量名"},
                    "colors": {"type": "string", "description": "可选：绝对坐标色串 x0,y0,HEX-TOL,x1,y1,HEX-TOL,... 或相对色串"},
                    "roi": {"type": "array", "items": {"type": "integer"}, "description": "可选查找范围 [x1,y1,x2,y2]"},
                    "sim": {"type": "number", "description": "相似度 0.1~1.0，默认 0.9"},
                    "display_id": {"type": "integer"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "color".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "detect_multi_colors".to_string(),
            description: "在当前设备/虚拟屏画面上执行图色助手「多点比色测试」，支持传 资源.rc 中 compare-colors.txt 变量名或绝对坐标色串".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "var_name": {"type": "string", "description": "可选：compare-colors.txt 已保存的变量名"},
                    "colors": {"type": "string", "description": "可选：绝对坐标色串 x0,y0,HEX-TOL,..."},
                    "sim": {"type": "number", "description": "默认 0.9"},
                    "display_id": {"type": "integer"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "color".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "find_image_template".to_string(),
            description: "使用 资源.rc 中保存的图片模板在当前设备/虚拟屏画面上执行「模板找图测试」，返回命中坐标与相似度".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "template_name": {"type": "string", "description": "资源.rc 内的图片文件名，如 btn_ok.png"},
                    "roi": {"type": "array", "items": {"type": "integer"}, "description": "可选查找范围 [x1,y1,x2,y2]"},
                    "sim": {"type": "number", "description": "相似度，默认 0.85"},
                    "display_id": {"type": "integer"},
                    "serial": {"type": "string"}
                },
                "required": ["template_name"]
            }),
            group: "color".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        if allow_writes {
            tools.push(McpToolSpec {
                name: "save_color_to_rc".to_string(),
                description: "将多点找色或比色规则写入当前项目 资源/资源.rc 的 find-colors.txt 或 compare-colors.txt（同名变量自动覆盖）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "kind": {"type": "string", "enum": ["find", "compare"], "description": "find 写入 find-colors.txt，compare 写入 compare-colors.txt"},
                        "var_name": {"type": "string", "description": "变量名"},
                        "colors": {"type": "string", "description": "绝对坐标点集串 x0,y0,HEX-TOL,..."},
                        "sim": {"type": "number", "description": "默认 0.9"},
                        "dir": {"type": "integer", "description": "查找方向 0~7，默认 0"},
                        "roi": {"type": "array", "items": {"type": "integer"}, "description": "可选 [x1,y1,x2,y2]"}
                    },
                    "required": ["kind", "var_name", "colors"]
                }),
                group: "color".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "crop_screen_to_rc".to_string(),
                description: "从设备/虚拟屏当前画面裁剪 [x1,y1,x2,y2] 区域为 PNG 模板图并直接写入当前项目 资源/资源.rc".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "description": "保存的图片名，如 btn_start.png"},
                        "x1": {"type": "integer"},
                        "y1": {"type": "integer"},
                        "x2": {"type": "integer"},
                        "y2": {"type": "integer"},
                        "display_id": {"type": "integer"},
                        "serial": {"type": "string"}
                    },
                    "required": ["name", "x1", "y1", "x2", "y2"]
                }),
                group: "color".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
        }
    }

    if groups.run_tools {
        tools.push(McpToolSpec {
            name: "read_run_log".to_string(),
            description: "读取设备上后台或最近一次运行项目 (run_project) 的实时输出日志与进程存活状态，方便悬浮窗交互后免翻 logcat 直接查看脚本打印与报错".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "lines": {"type": "integer", "description": "读取末尾行数，默认 80"},
                    "clear": {"type": "boolean", "description": "读取后是否清空该日志文件，默认 false"},
                    "serial": {"type": "string"}
                },
                "required": []
            }),
            group: "run".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        if allow_writes {
            tools.push(McpToolSpec {
                name: "sync_runtime_resources".to_string(),
                description: "将 AutoPlay 底层运行环境（autoplay 外壳、autoplay.dex、libautoplay.so、libc++_shared.so 等）同步推送到设备".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "serial": {"type": "string"}
                    },
                    "required": []
                }),
                group: "run".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "run_project".to_string(),
                description: "同步当前项目脚本/界面/资源/动态库并在安卓设备上真实运行（stop_after_timeout=false 时采用守护进程无挂断常驻运行，适合长驻悬浮窗交互测试）".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "timeout_secs": {"type": "integer", "description": "最长采集启动日志秒数（1~30），默认 8 秒"},
                        "stop_after_timeout": {"type": "boolean", "description": "超时后是否自动停止脚本（普通脚本默认 true；悬浮窗交互测试设 false 可后台常驻不挂断）"},
                        "serial": {"type": "string"}
                    },
                    "required": []
                }),
                group: "run".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "stop_project".to_string(),
                description: "停止设备上正在运行的调试脚本并清理残留虚拟屏与快照".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "serial": {"type": "string"}
                    },
                    "required": []
                }),
                group: "run".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
            tools.push(McpToolSpec {
                name: "eval_lua".to_string(),
                description: "在不改动项目源码的前提下，直接在已连接安卓设备上即时执行一段 AutoPlay Lua 代码或表达式（支持全量原生 API 与当前项目 require 模块），返回打印与求值结果".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "code": {"type": "string", "description": "要执行的 Lua 代码段或单行表达式，如 return device.GetBattery(), app.CurrentPackage()"},
                        "timeout_secs": {"type": "integer", "description": "超时秒数（1~20），默认 6"},
                        "serial": {"type": "string"}
                    },
                    "required": ["code"]
                }),
                group: "run".to_string(),
                external_server_id: None,
                external_tool_name: None,
            });
        }
    }

    if groups.pack_tools && allow_writes {
        tools.push(McpToolSpec {
            name: "pack_binary".to_string(),
            description: "将当前项目编译打包为 Android 原生单文件二进制（默认零虚拟机 AOT/VMP 混淆，自动检测所需 .so 与 OCR 模型并输出至项目 build/ 目录）".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "abis": {"type": "array", "items": {"type": "string"}, "description": "目标架构列表，如 [\"arm64-v8a\", \"x86_64\"]，默认 [\"arm64-v8a\"]"},
                    "embed_deps": {"type": "boolean", "description": "true=完整自解压包（嵌入 DEX/UIHost/so/项目资源），false=精简热更新薄包（~220KB）"},
                    "compile_mode": {"type": "string", "enum": ["aot", "luajit"], "description": "aot=零虚拟机原生 AOT/VMP（默认），luajit=传统字节码外壳"},
                    "ollvm_obfuscate": {"type": "boolean", "description": "是否启用多层 VMP/控制流混淆，默认 true"},
                    "binary_prefix": {"type": "string", "description": "可选输出文件名前缀，默认取项目名"}
                },
                "required": []
            }),
            group: "pack".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
        tools.push(McpToolSpec {
            name: "pack_apk".to_string(),
            description: "将当前项目打包并正式签名为独立可安装的 Android APK（输出至项目 build/<app_name>.apk）".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "app_name": {"type": "string", "description": "应用显示名称，默认取项目名"},
                    "package_name": {"type": "string", "description": "应用包名，如 com.autoplay.myapp"},
                    "icon_path": {"type": "string", "description": "可选图标图片路径"},
                    "abis": {"type": "array", "items": {"type": "string"}, "description": "目标架构列表，默认 [\"arm64-v8a\", \"x86_64\"]"},
                    "auto_run": {"type": "boolean", "description": "打开 App 后自动运行脚本，默认 false"},
                    "record_log": {"type": "boolean", "description": "默认开启日志记录模式，默认 true"},
                    "show_floating_ball": {"type": "boolean", "description": "显示悬浮球，默认 true"},
                    "activation_waiting_text": {"type": "string", "description": "等待激活提示文本，默认「等待激活」"},
                    "compile_mode": {"type": "string", "enum": ["aot", "luajit"], "description": "默认 aot"}
                },
                "required": []
            }),
            group: "pack".to_string(),
            external_server_id: None,
            external_tool_name: None,
        });
    }

    tools
}

// ==================== 工具执行分发器 ====================

fn resolve_serial(args: &Value, ctx: &McpExecContext) -> Result<String, String> {
    if let Some(s) = args.get("serial").and_then(|v| v.as_str()) {
        if !s.trim().is_empty() {
            return Ok(s.trim().to_string());
        }
    }
    if let Some(s) = &ctx.selected_serial {
        if !s.trim().is_empty() {
            return Ok(s.trim().to_string());
        }
    }
    let devs = adb::list_devices()?;
    devs.into_iter()
        .find(|d| d.state == "device")
        .map(|d| d.serial)
        .ok_or_else(|| "当前没有在线的 ADB 设备，请先连接模拟器/手机或调用 connect_adb".to_string())
}

fn resolve_safe_project_path(root: &Path, rel: &str) -> Result<(String, PathBuf), String> {
    let norm = rel
        .trim()
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string();
    if norm.is_empty() || norm.contains("..") {
        return Err(format!("非法路径（禁止越界访问）: {}", rel));
    }
    Ok((norm.clone(), root.join(norm)))
}

fn collect_project_files(dir: &Path, root: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > 4 || out.len() >= 180 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut items: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "build" || name == "target" {
            continue;
        }
        if p.is_dir() {
            collect_project_files(&p, root, out, depth + 1);
        } else if let Ok(rel) = p.strip_prefix(root) {
            let sz = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            out.push(format!("{} ({} B)", rel.to_string_lossy().replace('\\', "/"), sz));
        }
    }
}

fn split_hex_tol(token: &str) -> (String, String) {
    if let Some((h, t)) = token.split_once('-') {
        (h.trim().trim_start_matches('#').to_string(), t.trim().to_string())
    } else {
        (token.trim().trim_start_matches('#').to_string(), "101010".to_string())
    }
}

fn parse_abs_color_string(s: &str) -> Vec<(i32, i32, String, String)> {
    let parts: Vec<&str> = s.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < parts.len() {
        if let (Ok(x), Ok(y)) = (parts[i].parse::<i32>(), parts[i + 1].parse::<i32>()) {
            let (h, t) = split_hex_tol(parts[i + 2]);
            out.push((x, y, h, t));
            i += 3;
        } else {
            break;
        }
    }
    out
}

fn parse_find_color_spec_str(s: &str) -> Option<(String, String, Vec<(i32, i32, String, String)>)> {
    let abs = parse_abs_color_string(s);
    if !abs.is_empty() {
        let (ax, ay, ah, at) = abs[0].clone();
        let offs = abs[1..]
            .iter()
            .map(|(x, y, h, t)| (x - ax, y - ay, h.clone(), t.clone()))
            .collect();
        return Some((ah, at, offs));
    }
    let parts: Vec<&str> = s.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let (ah, at) = split_hex_tol(parts[0]);
    let mut offs = Vec::new();
    let mut i = 1;
    while i + 2 < parts.len() {
        if let (Ok(dx), Ok(dy)) = (parts[i].parse::<i32>(), parts[i + 1].parse::<i32>()) {
            let (h, t) = split_hex_tol(parts[i + 2]);
            offs.push((dx, dy, h, t));
            i += 3;
        } else {
            break;
        }
    }
    Some((ah, at, offs))
}

fn parse_roi_arg(args: &Value) -> [i32; 4] {
    if let Some(arr) = args.get("roi").and_then(|v| v.as_array()) {
        if arr.len() == 4 {
            return [
                arr[0].as_i64().unwrap_or(0) as i32,
                arr[1].as_i64().unwrap_or(0) as i32,
                arr[2].as_i64().unwrap_or(0) as i32,
                arr[3].as_i64().unwrap_or(0) as i32,
            ];
        }
    }
    [0, 0, 0, 0]
}

fn cleanup_debug_on_device(adb_path: &Path, serial: &str) {
    let script = r#"pkill -TERM -x autoplay 2>/dev/null || true
pkill -TERM -f '/data/local/tmp/autoplay/debug/autoplay' 2>/dev/null || true
i=0
while [ $i -lt 10 ]; do
  pgrep -x autoplay >/dev/null 2>&1 || break
  sleep 0.05
  i=$((i+1))
done
pkill -KILL -x autoplay 2>/dev/null || true
pkill -KILL -f '/data/local/tmp/autoplay/debug/autoplay' 2>/dev/null || true"#;
    let _ = hidden_command(adb_path)
        .args(["-s", serial, "shell", script])
        .output();
}

pub fn execute_builtin_tool(name: &str, args: &Value, ctx: &mut McpExecContext) -> McpToolOutcome {
    let ok_msg = |t: String| McpToolOutcome {
        ok: true,
        text: t,
        file_change: None,
        image_base64: None,
    };
    let err_msg = |t: String| McpToolOutcome {
        ok: false,
        text: t,
        file_change: None,
        image_base64: None,
    };

    match name {
        // ---------- 1. 项目与 API ----------
        "manage_project" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("status")
                .trim();
            match action {
                "status" => {
                    let dev_str = ctx
                        .selected_serial
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("(自动选择首台在线设备)");
                    if let Some(root) = &ctx.project_root {
                        let mut files = Vec::new();
                        collect_project_files(root, root, &mut files, 0);
                        let rc_cnt = RcArchive::load(&root.join("资源").join("资源.rc"))
                            .map(|a| a.entries.len())
                            .unwrap_or(0);
                        match project::open_project(root) {
                            Ok(p) => ok_msg(format!(
                                "当前项目: {} (v{})\n项目路径: {}\n入口脚本: {} ({})\n项目文件: {} 个 | 资源.rc 条目: {} 个\n默认设备: {} (displayId={})",
                                p.manifest.name,
                                p.manifest.version,
                                p.root.display(),
                                p.manifest.entry,
                                p.manifest.language.label(),
                                files.len(),
                                rc_cnt,
                                dev_str,
                                ctx.active_display_id
                            )),
                            Err(e) => ok_msg(format!(
                                "项目路径: {} (manifest 读取异常: {})\n默认设备: {} (displayId={})",
                                root.display(),
                                e,
                                dev_str,
                                ctx.active_display_id
                            )),
                        }
                    } else {
                        ok_msg(format!(
                            "当前尚未激活项目（可调用 manage_project action=\"list_recent\" / \"open\" / \"create\"）\n默认设备: {} (displayId={})",
                            dev_str, ctx.active_display_id
                        ))
                    }
                }
                "list_recent" => {
                    let rec = project::load_recent_projects();
                    if rec.is_empty() {
                        ok_msg("最近打开项目列表为空".to_string())
                    } else {
                        let lines: Vec<String> = rec
                            .iter()
                            .enumerate()
                            .map(|(i, p)| {
                                let cur = ctx
                                    .project_root
                                    .as_ref()
                                    .map(|c| c == p)
                                    .unwrap_or(false);
                                format!(
                                    "#{} {}{}",
                                    i + 1,
                                    p.display(),
                                    if cur { "  [当前激活]" } else { "" }
                                )
                            })
                            .collect();
                        ok_msg(format!("最近项目 ({} 个)：\n{}", lines.len(), lines.join("\n")))
                    }
                }
                "open" => {
                    let raw = args.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();
                    if raw.is_empty() {
                        return err_msg("action=open 时 path 不能为空".to_string());
                    }
                    let target = PathBuf::from(raw);
                    match project::open_project(&target) {
                        Ok(p) => {
                            project::record_recent_project(&p.root);
                            ctx.project_root = Some(p.root.clone());
                            ok_msg(format!(
                                "已切换到项目 `{}` ({})",
                                p.manifest.name,
                                p.root.display()
                            ))
                        }
                        Err(e) => err_msg(format!("打开项目失败: {}", e)),
                    }
                }
                "create" => {
                    if !ctx.allow_writes {
                        return err_msg("当前为只读模式，禁止创建项目".to_string());
                    }
                    let proj_name = args.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
                    if proj_name.is_empty() {
                        return err_msg("action=create 时 name 不能为空".to_string());
                    }
                    let parent = args
                        .get("path")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(PathBuf::from)
                        .unwrap_or_else(|| project::default_projects_parent(&ctx.repo_root));
                    match project::create_project(&parent, proj_name, ProjectLanguage::Lua) {
                        Ok(p) => {
                            project::record_recent_project(&p.root);
                            ctx.project_root = Some(p.root.clone());
                            ok_msg(format!(
                                "已新建并激活标准 AutoPlay 项目 `{}`\n路径: {}\n已生成目录: 脚本/main.lua、界面/界面.ui、资源/资源.rc、动态库/(4架构)",
                                p.manifest.name,
                                p.root.display()
                            ))
                        }
                        Err(e) => err_msg(e),
                    }
                }
                "set_device" => {
                    if let Some(s) = args.get("serial").and_then(|v| v.as_str()) {
                        let t = s.trim();
                        ctx.selected_serial = if t.is_empty() {
                            None
                        } else {
                            Some(t.to_string())
                        };
                    }
                    if let Some(d) = args.get("display_id").and_then(|v| v.as_i64()) {
                        ctx.active_display_id = (d as i32).max(0);
                    }
                    ok_msg(format!(
                        "已更新会话默认设备上下文: serial={:?}, displayId={}",
                        ctx.selected_serial, ctx.active_display_id
                    ))
                }
                other => err_msg(format!("未知 manage_project action: {}", other)),
            }
        }
        "check_project" => {
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            ok_msg(run_static_project_check(root))
        }
        "list_files" => {
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目，请先在 IDE 打开项目或启动 --mcp 时传入 --project".to_string());
            };
            let mut files = Vec::new();
            collect_project_files(root, root, &mut files, 0);
            if files.is_empty() {
                ok_msg("(项目目录为空)".to_string())
            } else {
                ok_msg(files.join("\n"))
            }
        }
        "read_file" => {
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let (_, abs) = match resolve_safe_project_path(root, rel) {
                Ok(v) => v,
                Err(e) => return err_msg(e),
            };
            match fs::read_to_string(&abs) {
                Ok(text) => {
                    let lines: Vec<&str> = text.lines().collect();
                    let start = args
                        .get("start_line")
                        .and_then(|v| v.as_u64())
                        .map(|n| n.saturating_sub(1) as usize)
                        .unwrap_or(0)
                        .min(lines.len());
                    let end = args
                        .get("end_line")
                        .and_then(|v| v.as_u64())
                        .map(|n| (n as usize).min(lines.len()))
                        .unwrap_or(lines.len());
                    let mut out = String::new();
                    for (idx, line) in lines[start..end].iter().enumerate() {
                        out.push_str(&format!("{:>4} | {}\n", start + idx + 1, line));
                        if out.len() > 14_000 {
                            out.push_str("... (内容已截断，可用 start_line/end_line 分段读取)\n");
                            break;
                        }
                    }
                    ok_msg(out)
                }
                Err(e) => err_msg(format!("读取 {} 失败: {}", rel, e)),
            }
        }
        "write_file" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止修改文件".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目，无法写入文件".to_string());
            };
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
            let (norm, abs) = match resolve_safe_project_path(root, rel) {
                Ok(v) => v,
                Err(e) => return err_msg(e),
            };
            let existed = abs.exists();
            let before = if existed {
                fs::read_to_string(&abs).unwrap_or_default()
            } else {
                String::new()
            };
            if ctx.auto_apply_edits {
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Err(e) = fs::write(&abs, content) {
                    return err_msg(format!("写入 {} 失败: {}", norm, e));
                }
            }
            let (diff_preview, added_lines, removed_lines) = compute_line_diff(&before, content);
            let change = FileChangeCard {
                id: format!("chg_{}_{}", norm, now_hms().replace(':', "")),
                rel_path: norm.clone(),
                abs_path: abs,
                existed_before: existed,
                before_content: before,
                after_content: content.to_string(),
                added_lines,
                removed_lines,
                diff_preview,
                status: FileChangeStatus::PendingReview,
                expanded: true,
            };
            McpToolOutcome {
                ok: true,
                text: format!("已写入 {} (+{} / -{} 行)", norm, added_lines, removed_lines),
                file_change: Some(change),
                image_base64: None,
            }
        }
        "edit_file" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止修改文件".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let old_text = args.get("old_text").and_then(|v| v.as_str()).unwrap_or("");
            let new_text = args.get("new_text").and_then(|v| v.as_str()).unwrap_or("");
            if old_text.is_empty() {
                return err_msg("old_text 不能为空".to_string());
            }
            let (norm, abs) = match resolve_safe_project_path(root, rel) {
                Ok(v) => v,
                Err(e) => return err_msg(e),
            };
            let before = match fs::read_to_string(&abs) {
                Ok(t) => t,
                Err(e) => return err_msg(format!("读取 {} 失败: {}", norm, e)),
            };
            let after = if before.contains(old_text) {
                before.replacen(old_text, new_text, 1)
            } else {
                let b_lf = before.replace("\r\n", "\n");
                let o_lf = old_text.replace("\r\n", "\n");
                let n_lf = new_text.replace("\r\n", "\n");
                if b_lf.contains(&o_lf) {
                    b_lf.replacen(&o_lf, &n_lf, 1)
                } else {
                    return err_msg(format!(
                        "在 {} 中未找到匹配的 old_text，请先调用 read_file 查看准确内容",
                        norm
                    ));
                }
            };
            if ctx.auto_apply_edits {
                if let Err(e) = fs::write(&abs, &after) {
                    return err_msg(format!("保存 {} 失败: {}", norm, e));
                }
            }
            let (diff_preview, added_lines, removed_lines) = compute_line_diff(&before, &after);
            let change = FileChangeCard {
                id: format!("chg_{}_{}", norm, now_hms().replace(':', "")),
                rel_path: norm.clone(),
                abs_path: abs,
                existed_before: true,
                before_content: before,
                after_content: after,
                added_lines,
                removed_lines,
                diff_preview,
                status: FileChangeStatus::PendingReview,
                expanded: true,
            };
            McpToolOutcome {
                ok: true,
                text: format!("已局部修改 {} (+{} / -{} 行)", norm, added_lines, removed_lines),
                file_change: Some(change),
                image_base64: None,
            }
        }
        "search_api" => {
            let query = args
                .get("query")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let reg = snippets::api_registry();
            let mut hits = Vec::new();
            for g in &reg.globals {
                if query.is_empty()
                    || g.name.to_lowercase().contains(&query)
                    || g.summary.to_lowercase().contains(&query)
                {
                    let ps: Vec<String> = g
                        .params
                        .iter()
                        .map(|p| format!("{}: {}", p.name, p.ty))
                        .collect();
                    hits.push(format!(
                        "[Global] {}({}) -> {} | {}",
                        g.name,
                        ps.join(", "),
                        g.returns,
                        g.summary
                    ));
                }
            }
            for cat in &reg.categories {
                for ent in &cat.entries {
                    let hay = format!(
                        "{} {} {} {} {}",
                        ent.module, ent.name, ent.signature, ent.summary, cat.title
                    )
                    .to_lowercase();
                    if query.is_empty() || hay.contains(&query) {
                        let sig = if !ent.signature.is_empty() {
                            ent.signature.clone()
                        } else {
                            format!("{}.{}", ent.module, ent.name)
                        };
                        let ex = if !ent.example.is_empty() {
                            format!(" | 示例: {}", ent.example.lines().next().unwrap_or(""))
                        } else {
                            String::new()
                        };
                        hits.push(format!("[{}] {} — {}{}", ent.module, sig, ent.summary, ex));
                        if hits.len() >= 22 {
                            break;
                        }
                    }
                }
                if hits.len() >= 22 {
                    break;
                }
            }
            if hits.is_empty() {
                ok_msg(format!("未在 api.json 中找到包含 `{}` 的接口", query))
            } else {
                ok_msg(hits.join("\n"))
            }
        }
        "get_rc_resources" => {
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let rc_path = root.join("资源").join("资源.rc");
            match RcArchive::load(&rc_path) {
                Ok(arc) => {
                    let mut out = Vec::new();
                    for ent in &arc.entries {
                        if ent.name.eq_ignore_ascii_case("find-colors.txt")
                            || ent.name.eq_ignore_ascii_case("compare-colors.txt")
                        {
                            let body = String::from_utf8_lossy(&ent.data);
                            out.push(format!(
                                "=== {} ===\n{}",
                                ent.name,
                                body.chars().take(2000).collect::<String>()
                            ));
                        } else if rc_archive::is_image_name(&ent.name) {
                            out.push(format!("[图片模板] ./res/{} ({} B)", ent.name, ent.data.len()));
                        } else {
                            out.push(format!("[资源] ./res/{} ({} B)", ent.name, ent.data.len()));
                        }
                    }
                    if out.is_empty() {
                        ok_msg("资源.rc 目前为空".to_string())
                    } else {
                        ok_msg(out.join("\n"))
                    }
                }
                Err(e) => err_msg(format!("读取 资源/资源.rc 失败: {}", e)),
            }
        }

        // ---------- 2. 设备与操控 ----------
        "list_devices" => match adb::list_devices() {
            Ok(devs) => {
                if devs.is_empty() {
                    ok_msg("未检测到任何 ADB 设备".to_string())
                } else {
                    let lines: Vec<String> = devs
                        .iter()
                        .map(|d| {
                            format!(
                                "{} | state={} | model={} | abi={} | API={} | {}x{} | bat={}%",
                                d.serial, d.state, d.model, d.abi, d.sdk_int, d.width, d.height, d.battery
                            )
                        })
                        .collect();
                    ok_msg(lines.join("\n"))
                }
            }
            Err(e) => err_msg(e),
        },
        "connect_adb" => {
            let addr = args.get("address").and_then(|v| v.as_str()).unwrap_or("");
            if addr.trim().is_empty() {
                return err_msg("address 不能为空，例如 127.0.0.1:5555".to_string());
            }
            match adb::adb_connect(addr) {
                Ok(s) => ok_msg(s),
                Err(e) => err_msg(e),
            }
        }
        "list_displays" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            match adb::list_displays(&serial) {
                Ok(ds) => {
                    let lines: Vec<String> = ds.iter().map(|d| d.label()).collect();
                    ok_msg(format!("设备 {} 屏幕列表：\n{}", serial, lines.join("\n")))
                }
                Err(e) => err_msg(e),
            }
        }
        "device_tap" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止操控设备".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let x = args.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y = args.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let cmd = if did > 0 {
                format!("input -d {} tap {} {}", did, x, y)
            } else {
                format!("input tap {} {}", x, y)
            };
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &cmd])
                .output()
            {
                Ok(o) if o.status.success() => {
                    ok_msg(format!("已在 {} (displayId={}) 点击 ({}, {})", serial, did, x, y))
                }
                Ok(o) => err_msg(format!(
                    "点击失败: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                )),
                Err(e) => err_msg(e.to_string()),
            }
        }
        "device_swipe" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止操控设备".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let x1 = args.get("x1").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y1 = args.get("y1").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let x2 = args.get("x2").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y2 = args.get("y2").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let ms = args
                .get("duration_ms")
                .and_then(|v| v.as_i64())
                .unwrap_or(300)
                .clamp(50, 5000) as i32;
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let cmd = if did > 0 {
                format!("input -d {} swipe {} {} {} {} {}", did, x1, y1, x2, y2, ms)
            } else {
                format!("input swipe {} {} {} {} {}", x1, y1, x2, y2, ms)
            };
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &cmd])
                .output()
            {
                Ok(o) if o.status.success() => ok_msg(format!(
                    "已在 {} (displayId={}) 滑动 ({},{}) -> ({},{}) {}ms",
                    serial, did, x1, y1, x2, y2, ms
                )),
                Ok(o) => err_msg(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => err_msg(e.to_string()),
            }
        }
        "device_key" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止操控设备".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let keycode = args.get("keycode").and_then(|v| v.as_i64()).unwrap_or(4) as i32;
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let cmd = if did > 0 {
                format!("input -d {} keyevent {}", did, keycode)
            } else {
                format!("input keyevent {}", keycode)
            };
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &cmd])
                .output()
            {
                Ok(o) if o.status.success() => {
                    ok_msg(format!("已发送按键 keycode={} 到 {} (displayId={})", keycode, serial, did))
                }
                Ok(o) => err_msg(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                Err(e) => err_msg(e.to_string()),
            }
        }
        "device_input_text" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止操控设备".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let target_id = args
                .get("target_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let target_text = args
                .get("target_text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };

            // 若包含中文/Unicode 或显式指定了目标输入框 selector，则走 AutoPlay uiacc SetText 原生写入
            let pure_ascii = text.is_ascii()
                && !text.contains('\n')
                && target_id.is_empty()
                && target_text.is_empty();
            if pure_ascii {
                let esc = text.replace('\'', "'\\''").replace(' ', "%s");
                let cmd = if did > 0 {
                    format!("input -d {} text '{}'", did, esc)
                } else {
                    format!("input text '{}'", esc)
                };
                match hidden_command(&adb_path)
                    .args(["-s", &serial, "shell", &cmd])
                    .output()
                {
                    Ok(o) if o.status.success() => ok_msg(format!("已输入文本: {}", text)),
                    Ok(o) => err_msg(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                    Err(e) => err_msg(e.to_string()),
                }
            } else {
                let esc_lua = |s: &str| {
                    s.replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\r', "")
                        .replace('\n', "\\n")
                };
                let sel_code = if !target_id.is_empty() {
                    format!(
                        "uiacc.New({}):IdContains(\"{}\"):FindOnce()",
                        did,
                        esc_lua(target_id)
                    )
                } else if !target_text.is_empty() {
                    format!(
                        "uiacc.New({}):TextContains(\"{}\"):FindOnce()",
                        did,
                        esc_lua(target_text)
                    )
                } else {
                    format!("uiacc.New({}):Editable(true):FindOnce()", did)
                };
                let lua_code = format!(
                    r#"local obj = {sel}
if not obj then
    obj = uiacc.New({did}):ClassNameContains("EditText"):FindOnce()
end
if not obj then
    print("INPUT_ERR:未找到可编辑输入框控件，请先点击激活输入框或指定 target_id")
    return
end
local ok = obj:SetText("{txt}")
print("INPUT_OK:" .. tostring(ok))
"#,
                    sel = sel_code,
                    did = did,
                    txt = esc_lua(text)
                );
                match run_ephemeral_lua_on_device(&adb_path, &serial, &lua_code, 6) {
                    Ok(out) => {
                        if out.contains("INPUT_ERR:") {
                            let msg = out
                                .lines()
                                .find_map(|l| l.strip_prefix("INPUT_ERR:"))
                                .unwrap_or("未找到输入框");
                            err_msg(msg.to_string())
                        } else {
                            ok_msg(format!("已通过 uiacc 原生写入 Unicode 文本: {}", text))
                        }
                    }
                    Err(e) => err_msg(format!("Unicode 文本输入失败: {}", e)),
                }
            }
        }
        "get_device_info" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let probe_sh = r#"echo "BRAND=$(getprop ro.product.brand)"
echo "MODEL=$(getprop ro.product.model)"
echo "ABI=$(getprop ro.product.cpu.abi)"
echo "REL=$(getprop ro.build.version.release)"
echo "SDK=$(getprop ro.build.version.sdk)"
echo "SIZE=$(wm size 2>/dev/null | tr '\n' ' ')"
echo "DENSITY=$(wm density 2>/dev/null | tr '\n' ' ')"
echo "BAT=$(dumpsys battery 2>/dev/null | grep -E 'level:|status:' | tr '\n' ' ')"
echo "MEM=$(grep -E 'MemTotal:|MemAvailable:' /proc/meminfo 2>/dev/null | tr '\n' ' ')"
echo "FG=$(dumpsys activity activities 2>/dev/null | grep -E 'topResumedActivity|mResumedActivity' | head -n 2 | tr '\n' ' ')"
echo "UIHOST_PKG=$(pm path com.autoplay.uihost 2>/dev/null | head -n 1)"
echo "UIHOST_OVERLAY=$(appops get com.autoplay.uihost SYSTEM_ALERT_WINDOW 2>/dev/null | head -n 1)"
if [ -x /data/local/tmp/autoplay/debug/autoplay ] && [ -f /data/local/tmp/autoplay/autoplay.dex ] && [ -f /data/local/tmp/autoplay/libautoplay.so ]; then
  echo "RUNTIME=READY"
else
  echo "RUNTIME=NOT_SYNCED"
fi
if [ -f /data/local/tmp/autoplay/ppocr/v6_rec.ncnn.bin ] || [ -d /data/local/tmp/autoplay/ppocr ]; then
  echo "PPOCR=$(ls /data/local/tmp/autoplay/ppocr 2>/dev/null | wc -l)"
fi
echo "RUNNING_PID=$(pgrep -f '/data/local/tmp/autoplay/debug/autoplay' 2>/dev/null | tr '\n' ' ')"
"#;
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", probe_sh])
                .output()
            {
                Ok(o) => {
                    let text = String::from_utf8_lossy(&o.stdout);
                    let mut kv = HashMap::new();
                    for line in text.lines() {
                        if let Some((k, v)) = line.split_once('=') {
                            kv.insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                    let rt_ready = kv.get("RUNTIME").map(|s| s == "READY").unwrap_or(false);
                    let uihost_ok = !kv
                        .get("UIHOST_PKG")
                        .cloned()
                        .unwrap_or_default()
                        .is_empty();
                    let pid_s = kv.get("RUNNING_PID").cloned().unwrap_or_default();
                    ok_msg(format!(
                        "设备序列号: {}\n品牌/型号: {} {}\n系统/架构: Android {} (API {}) | ABI={}\n屏幕信息: {} | {}\n电池状态: {}\n内存状态: {}\n前台页面: {}\nUIHost浮窗宿主: {} | 悬浮窗权限: {}\n底层引擎同步: {} (PP-OCR模型文件数: {})\n当前运行脚本PID: {}",
                        serial,
                        kv.get("BRAND").cloned().unwrap_or_default(),
                        kv.get("MODEL").cloned().unwrap_or_default(),
                        kv.get("REL").cloned().unwrap_or_default(),
                        kv.get("SDK").cloned().unwrap_or_default(),
                        kv.get("ABI").cloned().unwrap_or_default(),
                        kv.get("SIZE").cloned().unwrap_or_default(),
                        kv.get("DENSITY").cloned().unwrap_or_default(),
                        kv.get("BAT").cloned().unwrap_or_default(),
                        kv.get("MEM").cloned().unwrap_or_default(),
                        kv.get("FG").cloned().unwrap_or_default(),
                        if uihost_ok { "已安装" } else { "未安装" },
                        kv.get("UIHOST_OVERLAY").cloned().unwrap_or_else(|| "未知".to_string()),
                        if rt_ready { "已就绪 (/data/local/tmp/autoplay)" } else { "未同步（请先调用 sync_runtime_resources）" },
                        kv.get("PPOCR").cloned().unwrap_or_else(|| "0".to_string()),
                        if pid_s.is_empty() { "无".to_string() } else { pid_s }
                    ))
                }
                Err(e) => err_msg(e.to_string()),
            }
        }
        "tap_by_text" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止操控设备".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let target = args
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if target.is_empty() {
                return err_msg("text 不能为空".to_string());
            }
            let exact = args.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
            let index = args
                .get("index")
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .max(1) as usize;
            let fallback_ocr = args
                .get("fallback_ocr")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };

            // 1. 优先在 UI 节点树中匹配 text 或 content_desc
            if let Ok(nodes) = adb::dump_ui_nodes(&ctx.repo_root, &serial, did) {
                let matched: Vec<&adb::UiNode> = nodes
                    .iter()
                    .filter(|n| {
                        if exact {
                            n.text == target || n.content_desc == target
                        } else {
                            n.text.contains(target) || n.content_desc.contains(target)
                        }
                    })
                    .collect();
                if let Some(hit) = matched.get(index - 1) {
                    let tap_cmd = if did > 0 {
                        format!("input -d {} tap {} {}", did, hit.center_x, hit.center_y)
                    } else {
                        format!("input tap {} {}", hit.center_x, hit.center_y)
                    };
                    let _ = hidden_command(&adb_path)
                        .args(["-s", &serial, "shell", &tap_cmd])
                        .output();
                    return ok_msg(format!(
                        "[节点命中] 已点击 `{}` (#{}/{}) -> ({}, {}) | class={}",
                        if !hit.text.is_empty() {
                            &hit.text
                        } else {
                            &hit.content_desc
                        },
                        index,
                        matched.len(),
                        hit.center_x,
                        hit.center_y,
                        hit.class_name
                    ));
                }
            }

            // 2. 节点树未找到时可选自动降级到 PP-OCRv6 屏幕文字识别
            if fallback_ocr {
                let ocr_out = execute_builtin_tool(
                    "ocr_screen",
                    &json!({"display_id": did, "serial": serial}),
                    ctx,
                );
                if ocr_out.ok {
                    let mut ocr_hits: Vec<(String, i32, i32, String)> = Vec::new();
                    for line in ocr_out.text.lines() {
                        // 格式: #1 "文字" | score=0.998 | center=(123,456) | rect=(...)
                        if let (Some(q1), Some(c_pos)) = (line.find('"'), line.find("center=(")) {
                            if let Some(q2) = line[q1 + 1..].find('"') {
                                let label = &line[q1 + 1..q1 + 1 + q2];
                                let ok_m = if exact {
                                    label == target
                                } else {
                                    label.contains(target)
                                };
                                if ok_m {
                                    let rest = &line[c_pos + 8..];
                                    if let Some(rp) = rest.find(')') {
                                        let xy: Vec<i32> = rest[..rp]
                                            .split(',')
                                            .filter_map(|s| s.trim().parse().ok())
                                            .collect();
                                        if xy.len() == 2 {
                                            let sc = line
                                                .split("score=")
                                                .nth(1)
                                                .and_then(|s| s.split('|').next())
                                                .unwrap_or("")
                                                .trim()
                                                .to_string();
                                            ocr_hits.push((label.to_string(), xy[0], xy[1], sc));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some((lbl, cx, cy, sc)) = ocr_hits.get(index - 1) {
                        let tap_cmd = if did > 0 {
                            format!("input -d {} tap {} {}", did, cx, cy)
                        } else {
                            format!("input tap {} {}", cx, cy)
                        };
                        let _ = hidden_command(&adb_path)
                            .args(["-s", &serial, "shell", &tap_cmd])
                            .output();
                        return ok_msg(format!(
                            "[OCR命中] 已点击 `{}` (#{}/{}, score={}) -> ({}, {})",
                            lbl,
                            index,
                            ocr_hits.len(),
                            sc,
                            cx,
                            cy
                        ));
                    }
                }
            }

            err_msg(format!(
                "在屏幕 (displayId={}) 的节点树{}中均未找到包含 `{}` 的第 {} 项",
                did,
                if fallback_ocr { "与 PP-OCRv6 " } else { "" },
                target,
                index
            ))
        }
        "adb_shell" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止执行 adb shell".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
            if command.trim().is_empty() {
                return err_msg("command 不能为空".to_string());
            }
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", command])
                .output()
            {
                Ok(o) => {
                    let mut out = String::from_utf8_lossy(&o.stdout).to_string();
                    let err = String::from_utf8_lossy(&o.stderr);
                    if !err.trim().is_empty() {
                        out.push_str("\n[stderr]\n");
                        out.push_str(&err);
                    }
                    let trimmed: String = out.chars().take(6000).collect();
                    McpToolOutcome {
                        ok: o.status.success(),
                        text: if trimmed.trim().is_empty() {
                            "(无输出)".to_string()
                        } else {
                            trimmed
                        },
                        file_change: None,
                        image_base64: None,
                    }
                }
                Err(e) => err_msg(e.to_string()),
            }
        }

        // ---------- 3. 节点调试 ----------
        "dump_ui_nodes" | "inspect_device" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let only_click = args
                .get("only_clickable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(80)
                .clamp(10, 200) as usize;
            match adb::dump_ui_nodes(&ctx.repo_root, &serial, did) {
                Ok(nodes) => {
                    let mut lines = vec![format!(
                        "设备 {} (displayId={}) 共抓取 {} 个可见节点：",
                        serial,
                        did,
                        nodes.len()
                    )];
                    let mut shown = 0usize;
                    for n in &nodes {
                        if only_click && !n.clickable {
                            continue;
                        }
                        if !n.clickable
                            && n.text.is_empty()
                            && n.content_desc.is_empty()
                            && n.resource_id.is_empty()
                        {
                            continue;
                        }
                        let cls = n.class_name.rsplit('.').next().unwrap_or(&n.class_name);
                        let mut parts = vec![format!("<{}>", cls)];
                        if !n.resource_id.is_empty() {
                            parts.push(format!("id=\"{}\"", n.resource_id));
                        }
                        if !n.text.is_empty() {
                            parts.push(format!("text=\"{}\"", n.text.replace('\n', " ")));
                        }
                        if !n.content_desc.is_empty() {
                            parts.push(format!("desc=\"{}\"", n.content_desc.replace('\n', " ")));
                        }
                        if n.clickable {
                            parts.push("clickable=true".to_string());
                        }
                        parts.push(format!(
                            "bounds=[{},{},{},{}] center=({},{})",
                            n.bounds[0], n.bounds[1], n.bounds[2], n.bounds[3], n.center_x, n.center_y
                        ));
                        lines.push(parts.join(" "));
                        shown += 1;
                        if shown >= limit {
                            lines.push("... (更多节点已省略)".to_string());
                            break;
                        }
                    }
                    ok_msg(lines.join("\n"))
                }
                Err(e) => err_msg(e),
            }
        }
        "find_ui_nodes" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let f_id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let id_contains = args
                .get("id_contains")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let f_text = args.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
            let text_contains = args
                .get("text_contains")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let f_desc = args.get("desc").and_then(|v| v.as_str()).unwrap_or("").trim();
            let f_cls = args
                .get("class_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let f_pkg = args
                .get("package_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let f_click = args.get("clickable").and_then(|v| v.as_bool());
            let f_enabled = args.get("enabled").and_then(|v| v.as_bool());

            let nodes = match adb::dump_ui_nodes(&ctx.repo_root, &serial, did) {
                Ok(n) => n,
                Err(e) => return err_msg(e),
            };
            let hits: Vec<&adb::UiNode> = nodes
                .iter()
                .filter(|n| {
                    if !f_id.is_empty() {
                        let ok = if id_contains {
                            n.resource_id.contains(f_id)
                        } else {
                            n.resource_id == f_id
                        };
                        if !ok {
                            return false;
                        }
                    }
                    if !f_text.is_empty() {
                        let ok = if text_contains {
                            n.text.contains(f_text)
                        } else {
                            n.text == f_text
                        };
                        if !ok {
                            return false;
                        }
                    }
                    if !f_desc.is_empty() && !n.content_desc.contains(f_desc) {
                        return false;
                    }
                    if !f_cls.is_empty() && !n.class_name.contains(f_cls) {
                        return false;
                    }
                    if !f_pkg.is_empty() && n.package_name != f_pkg {
                        return false;
                    }
                    if let Some(c) = f_click {
                        if n.clickable != c {
                            return false;
                        }
                    }
                    if let Some(e) = f_enabled {
                        if n.enabled != e {
                            return false;
                        }
                    }
                    true
                })
                .collect();

            let mut chain = vec![format!("uiacc.New({})", did)];
            if !f_id.is_empty() {
                chain.push(format!(
                    "{}(\"{}\")",
                    if id_contains { "IdContains" } else { "Id" },
                    f_id
                ));
            }
            if !f_text.is_empty() {
                chain.push(format!(
                    "{}(\"{}\")",
                    if text_contains { "TextContains" } else { "Text" },
                    f_text
                ));
            }
            if !f_desc.is_empty() {
                chain.push(format!("DescContains(\"{}\")", f_desc));
            }
            if !f_cls.is_empty() {
                chain.push(format!("ClassNameContains(\"{}\")", f_cls));
            }
            if !f_pkg.is_empty() {
                chain.push(format!("PackageName(\"{}\")", f_pkg));
            }
            if let Some(c) = f_click {
                chain.push(format!("Clickable({})", c));
            }
            let lua_code = format!(
                "local obj = {}:WaitFor(3000)\nif obj then obj:ClickCenter() end",
                chain.join(":")
            );

            let mut lines = vec![format!(
                "命中 {} / {} 个节点 (displayId={})\n推荐 Lua 代码：\n{}",
                hits.len(),
                nodes.len(),
                did,
                lua_code
            )];
            for (i, n) in hits.iter().take(25).enumerate() {
                lines.push(format!(
                    "#{} <{}> id=\"{}\" text=\"{}\" desc=\"{}\" clickable={} center=({},{}) bounds=[{},{},{},{}]",
                    i + 1,
                    n.class_name.rsplit('.').next().unwrap_or(&n.class_name),
                    n.resource_id,
                    n.text.replace('\n', " "),
                    n.content_desc.replace('\n', " "),
                    n.clickable,
                    n.center_x,
                    n.center_y,
                    n.bounds[0],
                    n.bounds[1],
                    n.bounds[2],
                    n.bounds[3]
                ));
            }
            ok_msg(lines.join("\n"))
        }

        // ---------- 4. 图色调试 ----------
        "capture_screen" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let frame = match adb::capture_screen_for_display(&ctx.repo_root, &serial, did) {
                Ok(f) => f,
                Err(e) => return err_msg(e),
            };
            let out_path = if let Some(sp) = args.get("save_path").and_then(|v| v.as_str()) {
                PathBuf::from(sp)
            } else {
                std::env::temp_dir().join(format!(
                    "autoplay_mcp_cap_d{}_{}.png",
                    did,
                    now_hms().replace(':', "")
                ))
            };
            if let Err(e) = frame.save_full_png(&out_path) {
                return err_msg(e);
            }
            let include_img = args
                .get("include_image")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let img_b64 = if include_img {
                encode_frame_preview_jpeg_base64(&frame)
            } else {
                None
            };
            let img_note = if img_b64.is_some() {
                " | 已附带 Base64 预览图"
            } else {
                ""
            };
            McpToolOutcome {
                ok: true,
                text: format!(
                    "截屏成功 | 设备={} | displayId={} | 分辨率={}×{} | 耗时={}ms | 路径={}{}",
                    serial,
                    did,
                    frame.width,
                    frame.height,
                    frame.elapsed_ms,
                    out_path.display(),
                    img_note
                ),
                file_change: None,
                image_base64: img_b64,
            }
        }
        "ocr_screen" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let roi = parse_roi_arg(args);
            let ver = args
                .get("version")
                .and_then(|v| v.as_str())
                .filter(|&v| v == "v5" || v == "v6")
                .unwrap_or("v6");
            let filter = args
                .get("color_filter")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .replace('\\', "\\\\")
                .replace('"', "\\\"");

            let lua_code = format!(
                r#"local ocr = ppocr.New("{ver}")
if not ocr then
    print("OCR_ERR:无法初始化 ppocr ({ver})，请先执行 sync_runtime_resources 同步 OCR 模型与 libncnn.so")
    return
end
local list = ocr:Ocr({x1}, {y1}, {x2}, {y2}, "{flt}", {did})
print("OCR_COUNT:" .. tostring(list and #list or 0))
if list then
    for i, it in ipairs(list) do
        print(string.format("OCR_ITEM:%d|%.3f|%d,%d|%d,%d,%d,%d|%s",
            i, tonumber(it.Score or 0),
            tonumber(it.CenterX or 0), tonumber(it.CenterY or 0),
            tonumber(it.X or 0), tonumber(it.Y or 0),
            tonumber(it.Width or 0), tonumber(it.Height or 0),
            tostring(it.Label or ""):gsub("\n", " ")))
    end
end
ocr:Close()
"#,
                ver = ver,
                x1 = roi[0],
                y1 = roi[1],
                x2 = roi[2],
                y2 = roi[3],
                flt = filter,
                did = did
            );
            let tmp_lua = std::env::temp_dir().join(format!("autoplay_mcp_ocr_{}.lua", std::process::id()));
            if let Err(e) = fs::write(&tmp_lua, lua_code) {
                return err_msg(format!("写入临时 OCR 脚本失败: {}", e));
            }
            let push = hidden_command(&adb_path)
                .args(["-s", &serial, "push"])
                .arg(&tmp_lua)
                .arg("/data/local/tmp/autoplay_mcp_ocr.lua")
                .output();
            let _ = fs::remove_file(&tmp_lua);
            if !push.map(|o| o.status.success()).unwrap_or(false) {
                return err_msg("推送临时 OCR 脚本到设备失败".to_string());
            }
            let cmd = "AUTOPLAY_RUNTIME_DIR='/data/local/tmp/autoplay' LD_LIBRARY_PATH='/data/local/tmp/autoplay:/data/local/tmp' '/data/local/tmp/autoplay/debug/autoplay' --script '/data/local/tmp/autoplay_mcp_ocr.lua'; rm -f '/data/local/tmp/autoplay_mcp_ocr.lua'";
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", cmd])
                .output()
            {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout);
                    let mut items = Vec::new();
                    let mut err_line = None;
                    for line in stdout.lines() {
                        if let Some(e) = line.strip_prefix("OCR_ERR:") {
                            err_line = Some(e.to_string());
                        } else if let Some(rest) = line.strip_prefix("OCR_ITEM:") {
                            let parts: Vec<&str> = rest.splitn(5, '|').collect();
                            if parts.len() == 5 {
                                items.push(format!(
                                    "#{} \"{}\" | score={} | center=({}) | rect=({})",
                                    parts[0], parts[4], parts[1], parts[2], parts[3]
                                ));
                            }
                        }
                    }
                    if let Some(e) = err_line {
                        return err_msg(e);
                    }
                    if items.is_empty() {
                        ok_msg(format!(
                            "PP-OCR({}) 未识别到文字 (displayId={}, roi={:?})\n原始输出: {}",
                            ver,
                            did,
                            roi,
                            stdout.lines().take(6).collect::<Vec<_>>().join(" | ")
                        ))
                    } else {
                        ok_msg(format!(
                            "PP-OCR({}) 识别到 {} 条文字 (displayId={}):\n{}",
                            ver,
                            items.len(),
                            did,
                            items.join("\n")
                        ))
                    }
                }
                Err(e) => err_msg(format!("执行 OCR 失败: {}", e)),
            }
        }
        "sample_pixel" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let cx = args.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let cy = args.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let cols = args.get("cols").and_then(|v| v.as_i64()).unwrap_or(1).clamp(1, 10) as i32;
            let rows = args.get("rows").and_then(|v| v.as_i64()).unwrap_or(1).clamp(1, 10) as i32;
            let step = args.get("step").and_then(|v| v.as_i64()).unwrap_or(7).clamp(1, 100) as i32;
            let tol = args.get("tol").and_then(|v| v.as_str()).unwrap_or("101010");

            let frame = match adb::capture_screen_for_display(&ctx.repo_root, &serial, did) {
                Ok(f) => f,
                Err(e) => return err_msg(e),
            };
            let mut abs_parts = Vec::new();
            let mut rel_parts = Vec::new();
            let mut first_xy = None;
            for r in 0..rows {
                for c in 0..cols {
                    let px = cx - c * step;
                    let py = cy + r * step;
                    if let Some(hex) = frame.pixel_hex(px, py) {
                        abs_parts.push(format!("{},{},{}-{}", px, py, hex, tol));
                        if let Some((ax, ay)) = first_xy {
                            rel_parts.push(format!("{},{},{}-{}", px - ax, py - ay, hex, tol));
                        } else {
                            first_xy = Some((px, py));
                            rel_parts.push(format!("{}-{}", hex, tol));
                        }
                    }
                }
            }
            if abs_parts.is_empty() {
                return err_msg(format!(
                    "坐标 ({},{}) 超出屏幕分辨率 {}×{}",
                    cx, cy, frame.width, frame.height
                ));
            }
            ok_msg(format!(
                "采样完成 ({} 点, displayId={})\n绝对色串 (比色/保存点阵): {}\n相对色串 (FindMultiColors): {}",
                abs_parts.len(),
                did,
                abs_parts.join(","),
                rel_parts.join(",")
            ))
        }
        "find_multi_colors" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let mut sim = args.get("sim").and_then(|v| v.as_f64()).unwrap_or(0.9) as f32;
            let mut roi = parse_roi_arg(args);
            let mut color_str = args
                .get("colors")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            if color_str.trim().is_empty() {
                let var_name = args.get("var_name").and_then(|v| v.as_str()).unwrap_or("");
                let Some(root) = &ctx.project_root else {
                    return err_msg("请传入 colors 或在已打开项目中传入 var_name".to_string());
                };
                let rc = match RcArchive::load(&root.join("资源").join("资源.rc")) {
                    Ok(a) => a,
                    Err(e) => return err_msg(e),
                };
                let Some(ent) = rc
                    .entries
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case("find-colors.txt"))
                else {
                    return err_msg("资源.rc 中不存在 find-colors.txt".to_string());
                };
                let map: BTreeMap<String, Value> =
                    serde_json::from_slice(&ent.data).unwrap_or_default();
                let Some(item) = map.get(var_name) else {
                    return err_msg(format!("find-colors.txt 中未找到变量: {}", var_name));
                };
                color_str = item
                    .get("colors")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(s) = item.get("sim").and_then(|v| v.as_f64()) {
                    sim = s as f32;
                }
                if roi == [0, 0, 0, 0] {
                    if let Some(arr) = item.get("roi").and_then(|v| v.as_array()) {
                        if arr.len() == 4 {
                            roi = [
                                arr[0].as_i64().unwrap_or(0) as i32,
                                arr[1].as_i64().unwrap_or(0) as i32,
                                arr[2].as_i64().unwrap_or(0) as i32,
                                arr[3].as_i64().unwrap_or(0) as i32,
                            ];
                        }
                    }
                }
            }

            let Some((ah, at, offs)) = parse_find_color_spec_str(&color_str) else {
                return err_msg("无法解析多点找色色串".to_string());
            };
            let frame = match adb::capture_screen_for_display(&ctx.repo_root, &serial, did) {
                Ok(f) => f,
                Err(e) => return err_msg(e),
            };
            let hits = adb::test_find_multi_colors(&frame, roi, &ah, &at, &offs, sim);
            if hits.is_empty() {
                ok_msg(format!("未命中 (displayId={}, sim={:.2})", did, sim))
            } else {
                let coords: Vec<String> = hits
                    .iter()
                    .take(10)
                    .map(|p| format!("({},{})", p[0], p[1]))
                    .collect();
                ok_msg(format!(
                    "命中 {} 处 (displayId={}, sim={:.2}) | 坐标: {}",
                    hits.len(),
                    did,
                    sim,
                    coords.join(", ")
                ))
            }
        }
        "detect_multi_colors" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let mut sim = args.get("sim").and_then(|v| v.as_f64()).unwrap_or(0.9) as f32;
            let mut color_str = args
                .get("colors")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            if color_str.trim().is_empty() {
                let var_name = args.get("var_name").and_then(|v| v.as_str()).unwrap_or("");
                let Some(root) = &ctx.project_root else {
                    return err_msg("请传入 colors 或 var_name".to_string());
                };
                let rc = match RcArchive::load(&root.join("资源").join("资源.rc")) {
                    Ok(a) => a,
                    Err(e) => return err_msg(e),
                };
                let Some(ent) = rc
                    .entries
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case("compare-colors.txt"))
                else {
                    return err_msg("资源.rc 中不存在 compare-colors.txt".to_string());
                };
                let map: BTreeMap<String, Value> =
                    serde_json::from_slice(&ent.data).unwrap_or_default();
                let Some(item) = map.get(var_name) else {
                    return err_msg(format!("compare-colors.txt 中未找到变量: {}", var_name));
                };
                color_str = item
                    .get("colors")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(s) = item.get("sim").and_then(|v| v.as_f64()) {
                    sim = s as f32;
                }
            }

            let pts = parse_abs_color_string(&color_str);
            if pts.is_empty() {
                return err_msg("多点比色色串格式无效".to_string());
            }
            let frame = match adb::capture_screen_for_display(&ctx.repo_root, &serial, did) {
                Ok(f) => f,
                Err(e) => return err_msg(e),
            };
            let (ok, matched) = adb::test_detect_multi_colors(&frame, &pts, sim);
            ok_msg(format!(
                "多点比色结果: {} ({}/{} 点匹配, displayId={}, sim={:.2})",
                if ok { "全部命中 (true)" } else { "未匹配 (false)" },
                matched,
                pts.len(),
                did,
                sim
            ))
        }
        "find_image_template" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let tpl_name = args
                .get("template_name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let sim = args.get("sim").and_then(|v| v.as_f64()).unwrap_or(0.85) as f32;
            let roi = parse_roi_arg(args);

            let rc = match RcArchive::load(&root.join("资源").join("资源.rc")) {
                Ok(a) => a,
                Err(e) => return err_msg(e),
            };
            let Some(ent) = rc
                .entries
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(tpl_name))
            else {
                return err_msg(format!("资源.rc 中未找到图片模板: {}", tpl_name));
            };
            let tpl = match adb::ScreenFrame::load_from_bytes(&ent.data) {
                Ok(t) => t,
                Err(e) => return err_msg(e),
            };
            let frame = match adb::capture_screen_for_display(&ctx.repo_root, &serial, did) {
                Ok(f) => f,
                Err(e) => return err_msg(e),
            };
            if let Some((b, score)) = adb::test_find_template(&frame, &tpl, roi, sim) {
                let cx = (b[0] + b[2]) / 2;
                let cy = (b[1] + b[3]) / 2;
                ok_msg(format!(
                    "模板找图命中 `{}` | 中心=({},{}) | 区域=[{},{},{},{}] | 相似度={:.3} | displayId={}",
                    tpl_name, cx, cy, b[0], b[1], b[2], b[3], score, did
                ))
            } else {
                ok_msg(format!(
                    "未找到模板 `{}` (displayId={}, sim={:.2})",
                    tpl_name, did, sim
                ))
            }
        }
        "save_color_to_rc" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止写入 资源.rc".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("find");
            let var_name = args
                .get("var_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let colors = args
                .get("colors")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if var_name.is_empty() || colors.is_empty() {
                return err_msg("var_name 与 colors 均不能为空".to_string());
            }
            let sim = args.get("sim").and_then(|v| v.as_f64()).unwrap_or(0.9);
            let dir = args.get("dir").and_then(|v| v.as_i64()).unwrap_or(0);
            let roi = parse_roi_arg(args);
            let target_file = if kind == "compare" {
                "compare-colors.txt"
            } else {
                "find-colors.txt"
            };
            let rc_path = root.join("资源").join("资源.rc");
            let mut rc = RcArchive::load(&rc_path).unwrap_or_default();
            let mut map: BTreeMap<String, Value> = rc
                .entries
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(target_file))
                .and_then(|e| serde_json::from_slice(&e.data).ok())
                .unwrap_or_default();

            let mut obj = json!({
                "colors": colors,
                "sim": sim,
                "dir": dir
            });
            if let Some((ah, at, offs)) = parse_find_color_spec_str(colors) {
                let mut rel = vec![format!("{}-{}", ah, at)];
                for (dx, dy, h, t) in offs {
                    rel.push(format!("{},{},{}-{}", dx, dy, h, t));
                }
                obj["find_colors"] = json!(rel.join(","));
            }
            if roi != [0, 0, 0, 0] {
                obj["roi"] = json!(roi);
            }
            map.insert(var_name.to_string(), obj);
            let json_bytes = serde_json::to_vec_pretty(&map).unwrap_or_default();
            rc.upsert_entry(target_file.to_string(), json_bytes);
            match rc.save(&rc_path) {
                Ok(_) => ok_msg(format!(
                    "已保存变量 `{}` 到 资源.rc/{}",
                    var_name, target_file
                )),
                Err(e) => err_msg(e),
            }
        }
        "crop_screen_to_rc" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止写入 资源.rc".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let mut name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                return err_msg("name 不能为空".to_string());
            }
            if !name.to_lowercase().ends_with(".png") {
                name.push_str(".png");
            }
            let x1 = args.get("x1").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y1 = args.get("y1").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let x2 = args.get("x2").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let y2 = args.get("y2").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);

            let frame = match adb::capture_screen_for_display(&ctx.repo_root, &serial, did) {
                Ok(f) => f,
                Err(e) => return err_msg(e),
            };
            let (png_bytes, w, h) = match frame.crop_to_png_bytes(x1, y1, x2, y2) {
                Ok(v) => v,
                Err(e) => return err_msg(e),
            };
            let rc_path = root.join("资源").join("资源.rc");
            let mut rc = RcArchive::load(&rc_path).unwrap_or_default();
            rc.upsert_entry(name.clone(), png_bytes);
            match rc.save(&rc_path) {
                Ok(_) => ok_msg(format!(
                    "已裁剪 [{},{},{},{}] ({}×{}) 并保存到 资源.rc/{}",
                    x1, y1, x2, y2, w, h, name
                )),
                Err(e) => err_msg(e),
            }
        }

        // ---------- 5. 运行与同步 ----------
        "sync_runtime_resources" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let abi = hidden_command(&adb_path)
                .args(["-s", &serial, "shell", "getprop ro.product.cpu.abi"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|_| "arm64-v8a".to_string());
            let dist_dir = resolve_abi_dist_dir(&ctx.repo_root, &abi);
            let dex_path = resolve_dex_path(&ctx.repo_root);
            let apk_path = resolve_runtime_root(&ctx.repo_root).join("apk").join("autoplay-uihost.apk");
            let rt = "/data/local/tmp/autoplay";
            let _ = hidden_command(&adb_path)
                .args([
                    "-s",
                    &serial,
                    "shell",
                    &format!("mkdir -p '{rt}/debug/proj/libs' '{rt}/ppocr' && rm -f '{rt}/autoplay.dex'"),
                ])
                .output();

            let mut pushed = 0usize;
            for (local, remote) in [
                (dist_dir.join("autoplay"), format!("{}/debug/autoplay", rt)),
                (dex_path, format!("{}/autoplay.dex", rt)),
                (apk_path, format!("{}/autoplay-uihost.apk", rt)),
                (dist_dir.join("libautoplay.so"), format!("{}/libautoplay.so", rt)),
                (dist_dir.join("libluajit.so"), format!("{}/libluajit.so", rt)),
                (dist_dir.join("libc++_shared.so"), format!("{}/libc++_shared.so", rt)),
                (dist_dir.join("libautoplay_touch.so"), format!("{}/libautoplay_touch.so", rt)),
                (dist_dir.join("libautoplay_files.so"), format!("{}/libautoplay_files.so", rt)),
                (dist_dir.join("libautoplay_images.so"), format!("{}/libautoplay_images.so", rt)),
                (dist_dir.join("libautoplay_https.so"), format!("{}/libautoplay_https.so", rt)),
                (dist_dir.join("libautoplay_sys.so"), format!("{}/libautoplay_sys.so", rt)),
                (dist_dir.join("libautoplay_ppocr.so"), format!("{}/libautoplay_ppocr.so", rt)),
                (dist_dir.join("libautoplay_yolo.so"), format!("{}/libautoplay_yolo.so", rt)),
            ] {
                if local.exists() {
                    if let Ok(o) = hidden_command(&adb_path)
                        .args(["-s", &serial, "push"])
                        .arg(&local)
                        .arg(&remote)
                        .output()
                    {
                        if o.status.success() {
                            pushed += 1;
                        }
                    }
                }
            }
            let _ = hidden_command(&adb_path)
                .args([
                    "-s",
                    &serial,
                    "shell",
                    &format!("chmod 755 '{rt}/debug/autoplay' '{rt}/libautoplay.so' '{rt}/libc++_shared.so' 2>/dev/null; chmod 444 '{rt}/autoplay.dex' 2>/dev/null"),
                ])
                .output();
            ok_msg(format!("已同步 {} 项底层运行文件到设备 {} ({})", pushed, serial, abi))
        }
        "run_project" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止运行项目".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(8)
                .clamp(1, 30);
            let stop_after = args
                .get("stop_after_timeout")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            cleanup_debug_on_device(&adb_path, &serial);

            let remote_root = "/data/local/tmp/autoplay/debug/proj";
            let remote_log = "/data/local/tmp/autoplay/debug/last_run.log";
            let abi = hidden_command(&adb_path)
                .args(["-s", &serial, "shell", "getprop ro.product.cpu.abi"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|_| "arm64-v8a".to_string());
            let _ = hidden_command(&adb_path)
                .args([
                    "-s",
                    &serial,
                    "shell",
                    &format!(
                        "rm -rf '{r}/scripts' '{r}/res' '{r}/ui' '{r}/libs' '{log}' && mkdir -p '{r}/scripts' '{r}/res' '{r}/ui' '{r}/libs'",
                        r = remote_root,
                        log = remote_log
                    ),
                ])
                .output();

            // 推送 脚本/、界面/、资源/、动态库/<abi>/ 及 .rc 解包内容
            let push_dir = |local: &Path, remote: &str| {
                if !local.exists() {
                    return;
                }
                if let Ok(rd) = fs::read_dir(local) {
                    for ent in rd.flatten() {
                        let p = ent.path();
                        if p.is_file() {
                            let fname = p.file_name().unwrap_or_default().to_string_lossy();
                            let _ = hidden_command(&adb_path)
                                .args(["-s", &serial, "push"])
                                .arg(&p)
                                .arg(format!("{}/{}", remote, fname))
                                .output();
                        }
                    }
                }
            };
            push_dir(&root.join("脚本"), &format!("{}/scripts", remote_root));
            push_dir(&root.join("界面"), &format!("{}/ui", remote_root));
            push_dir(&root.join("资源"), &format!("{}/res", remote_root));
            push_dir(&root.join("动态库").join(&abi), &format!("{}/libs", remote_root));

            // 解包 资源.rc 推送到 ./res/
            let rc_path = root.join("资源").join("资源.rc");
            if let Ok(arc) = RcArchive::load(&rc_path) {
                let stage =
                    std::env::temp_dir().join(format!("autoplay_mcp_rc_{}", std::process::id()));
                let _ = fs::remove_dir_all(&stage);
                let _ = fs::create_dir_all(&stage);
                for item in arc.entries {
                    let dst = stage.join(&item.name);
                    if let Some(par) = dst.parent() {
                        let _ = fs::create_dir_all(par);
                    }
                    let _ = fs::write(&dst, &item.data);
                }
                push_dir(&stage, &format!("{}/res", remote_root));
                let _ = fs::remove_dir_all(&stage);
            }

            if !stop_after {
                // 守护常驻模式（专供悬浮窗 UI 交互测试）：使用 Stdio::null() + Android Toybox `setsid` 创建独立会话，零句柄泄漏且零 SIGHUP！
                let daemon_cmd = format!(
                    "cd '{r}' && AUTOPLAY_RUNTIME_DIR='/data/local/tmp/autoplay' LUA_PATH='{r}/scripts/?.lua;{r}/scripts/?/init.lua;{r}/ui/?.lua;{r}/ui/?/init.lua;;' LD_LIBRARY_PATH='{r}/libs:/data/local/tmp/autoplay:/data/local/tmp' exec setsid '/data/local/tmp/autoplay/debug/autoplay' --script '{r}/scripts/main.lua' > '{log}' 2>&1 < /dev/null",
                    r = remote_root,
                    log = remote_log
                );
                let mut launcher = match hidden_command(&adb_path)
                    .args(["-s", &serial, "shell", &daemon_cmd])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(c) => c,
                    Err(e) => return err_msg(format!("启动守护脚本失败: {}", e)),
                };

                let t0 = Instant::now();
                let mut still_alive = false;
                let mut bg_pid = String::new();
                while t0.elapsed() < Duration::from_secs(timeout_secs) {
                    thread::sleep(Duration::from_millis(300));
                    let pid_out = hidden_command(&adb_path)
                        .args(["-s", &serial, "shell", "pgrep -x autoplay 2>/dev/null | tr '\\n' ' '"])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                        .unwrap_or_default();
                    if !pid_out.is_empty() {
                        still_alive = true;
                        bg_pid = pid_out;
                    } else if t0.elapsed() >= Duration::from_millis(900) {
                        still_alive = false;
                        break;
                    }
                }
                // 断开本地 adb 启动器（setsid 已使设备端 autoplay 独立挂载到 init，不受任何影响）
                let _ = launcher.kill();
                let _ = launcher.wait();

                let captured = hidden_command(&adb_path)
                    .args(["-s", &serial, "shell", &format!("cat '{}' 2>/dev/null | head -n 200", remote_log)])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_default();
                let status_note = if still_alive {
                    format!("脚本已在后台独立会话常驻运行 (PID={}，后续可随时调用 read_run_log 查看最新输出，或 stop_project 停止)", bg_pid)
                } else {
                    format!("脚本在 {:.2}s 内已自行结束", t0.elapsed().as_secs_f32())
                };
                return ok_msg(format!(
                    "{}\n--- 运行日志 ---\n{}",
                    status_note,
                    if captured.is_empty() { "(暂无输出)" } else { &captured }
                ));
            }

            let shell_cmd = format!(
                "cd '{r}' && AUTOPLAY_RUNTIME_DIR='/data/local/tmp/autoplay' LUA_PATH='{r}/scripts/?.lua;{r}/scripts/?/init.lua;{r}/ui/?.lua;{r}/ui/?/init.lua;;' LD_LIBRARY_PATH='{r}/libs:/data/local/tmp/autoplay:/data/local/tmp' '/data/local/tmp/autoplay/debug/autoplay' --script '{r}/scripts/main.lua' 2>&1 | tee '{log}'",
                r = remote_root,
                log = remote_log
            );
            let mut child = match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &shell_cmd])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => return err_msg(format!("启动脚本失败: {}", e)),
            };

            let logs = Arc::new(Mutex::new(Vec::<String>::new()));
            let out_logs = logs.clone();
            let err_logs = logs.clone();
            let t_out = child.stdout.take().map(|out| {
                thread::spawn(move || {
                    for line in BufReader::new(out).lines().map_while(Result::ok) {
                        if let Ok(mut g) = out_logs.lock() {
                            if g.len() < 300 {
                                g.push(line);
                            }
                        }
                    }
                })
            });
            let t_err = child.stderr.take().map(|err| {
                thread::spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        if let Ok(mut g) = err_logs.lock() {
                            if g.len() < 300 {
                                g.push(format!("[stderr] {}", line));
                            }
                        }
                    }
                })
            });

            let t0 = Instant::now();
            let mut exit_code: Option<i32> = None;
            let mut timed_out = false;
            loop {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        exit_code = st.code();
                        break;
                    }
                    Ok(None) => {
                        if t0.elapsed() >= Duration::from_secs(timeout_secs) {
                            timed_out = true;
                            if stop_after {
                                cleanup_debug_on_device(&adb_path, &serial);
                                let _ = child.kill();
                            }
                            break;
                        }
                        thread::sleep(Duration::from_millis(80));
                    }
                    Err(_) => break,
                }
            }
            if !timed_out || stop_after {
                let _ = child.wait();
                if let Some(t) = t_out {
                    let _ = t.join();
                }
                if let Some(t) = t_err {
                    let _ = t.join();
                }
            }

            let captured = logs.lock().map(|g| g.join("\n")).unwrap_or_default();
            let summary = if timed_out {
                format!(
                    "脚本已运行 {} 秒（{}）\n--- 运行日志 ---\n{}",
                    timeout_secs,
                    if stop_after {
                        "已按超时设置自动停止"
                    } else {
                        "脚本仍在后台继续运行"
                    },
                    if captured.is_empty() { "(无输出)" } else { &captured }
                )
            } else {
                format!(
                    "脚本运行结束 (exit={:?}, 耗时 {:.2}s)\n--- 运行日志 ---\n{}",
                    exit_code,
                    t0.elapsed().as_secs_f32(),
                    if captured.is_empty() { "(无输出)" } else { &captured }
                )
            };
            ok_msg(summary)
        }
        "stop_project" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            cleanup_debug_on_device(&adb_path, &serial);
            ok_msg(format!("已停止设备 {} 上正在运行的调试脚本", serial))
        }
        "read_run_log" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let lines = args
                .get("lines")
                .and_then(|v| v.as_u64())
                .unwrap_or(80)
                .clamp(5, 500);
            let clear = args.get("clear").and_then(|v| v.as_bool()).unwrap_or(false);
            let remote_log = "/data/local/tmp/autoplay/debug/last_run.log";
            let sh = format!(
                "echo \"ALIVE_PID=$(pgrep -x autoplay 2>/dev/null | tr '\\n' ' ')\"; tail -n {} '{}' 2>/dev/null{}",
                lines,
                remote_log,
                if clear {
                    format!("; : > '{}'", remote_log)
                } else {
                    String::new()
                }
            );
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &sh])
                .output()
            {
                Ok(o) => {
                    let raw = String::from_utf8_lossy(&o.stdout);
                    let mut lines_it = raw.lines();
                    let first = lines_it.next().unwrap_or("");
                    let pid = first.strip_prefix("ALIVE_PID=").unwrap_or("").trim();
                    let body: Vec<&str> = lines_it.collect();
                    ok_msg(format!(
                        "进程状态: {}\n--- 最近运行输出 (最多 {} 行) ---\n{}",
                        if pid.is_empty() {
                            "已退出".to_string()
                        } else {
                            format!("运行中 (PID={})", pid)
                        },
                        lines,
                        if body.is_empty() {
                            "(日志为空)".to_string()
                        } else {
                            body.join("\n")
                        }
                    ))
                }
                Err(e) => err_msg(e.to_string()),
            }
        }
        "eval_lua" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止在设备上执行代码".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let raw_code = args
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if raw_code.is_empty() {
                return err_msg("code 不能为空".to_string());
            }
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(6)
                .clamp(1, 20);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };

            // 智能包装单行表达式（如 `device.GetBattery(), app.CurrentPackage()` -> 自动打印求值结果）
            let as_expr = format!("return {}", raw_code);
            let wrapped = if !raw_code.starts_with("return ")
                && lua_lsp::instant_syntax_diagnostics(&as_expr).is_empty()
            {
                format!(
                    r#"local function __ap_eval()
    return {expr}
end
local __res = {{ __ap_eval() }}
if #__res > 0 then
    local __parts = {{}}
    for i = 1, #__res do
        local v = __res[i]
        if type(v) == "table" then
            local ok, s = pcall(jsonLib.encode, v)
            __parts[i] = ok and s or tostring(v)
        else
            __parts[i] = tostring(v)
        end
    end
    print("=> " .. table.concat(__parts, " , "))
end
"#,
                    expr = raw_code
                )
            } else {
                raw_code.to_string()
            };

            match run_ephemeral_lua_on_device(&adb_path, &serial, &wrapped, timeout_secs) {
                Ok(out) => ok_msg(if out.trim().is_empty() {
                    "(执行完毕，无打印输出)".to_string()
                } else {
                    out
                }),
                Err(e) => err_msg(e),
            }
        }

        // ---------- 6. 新增：搜索 / 删除 / 静态 UI 规范 / App / 日志 / 打包 ----------
        "search_in_files" => {
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            if query.is_empty() {
                return err_msg("query 不能为空".to_string());
            }
            let case_sensitive = args
                .get("case_sensitive")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let needle = if case_sensitive {
                query.to_string()
            } else {
                query.to_lowercase()
            };
            let mut hits = Vec::new();
            search_text_recursive(root, root, &needle, case_sensitive, &mut hits, 0);
            if hits.is_empty() {
                ok_msg(format!("项目中未找到匹配 `{}` 的内容", query))
            } else {
                ok_msg(format!("找到 {} 处匹配：\n{}", hits.len(), hits.join("\n")))
            }
        }
        "delete_file" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止删除文件".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let rel = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let (norm, abs) = match resolve_safe_project_path(root, rel) {
                Ok(v) => v,
                Err(e) => return err_msg(e),
            };
            if norm.eq_ignore_ascii_case("autoplay.project.json") {
                return err_msg("安全保护：禁止删除 autoplay.project.json".to_string());
            }
            if !abs.exists() || !abs.is_file() {
                return err_msg(format!("文件不存在: {}", norm));
            }
            match fs::remove_file(&abs) {
                Ok(_) => ok_msg(format!("已删除文件: {}", norm)),
                Err(e) => err_msg(format!("删除 {} 失败: {}", norm, e)),
            }
        }
        "delete_rc_resource" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止修改 资源.rc".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目".to_string());
            };
            let entry_name = args
                .get("entry_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let var_name = args
                .get("var_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if entry_name.is_empty() {
                return err_msg("entry_name 不能为空".to_string());
            }
            let rc_path = root.join("资源").join("资源.rc");
            let mut rc = match RcArchive::load(&rc_path) {
                Ok(a) => a,
                Err(e) => return err_msg(e),
            };
            if !var_name.is_empty() {
                let Some(ent) = rc
                    .entries
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case(entry_name))
                else {
                    return err_msg(format!("资源.rc 中不存在 {}", entry_name));
                };
                let mut map: BTreeMap<String, Value> =
                    serde_json::from_slice(&ent.data).unwrap_or_default();
                if map.remove(var_name).is_none() {
                    return err_msg(format!("{} 中不存在变量: {}", entry_name, var_name));
                }
                let json_bytes = serde_json::to_vec_pretty(&map).unwrap_or_default();
                rc.upsert_entry(entry_name.to_string(), json_bytes);
                match rc.save(&rc_path) {
                    Ok(_) => ok_msg(format!("已从 资源.rc/{} 删除变量 `{}`", entry_name, var_name)),
                    Err(e) => err_msg(e),
                }
            } else {
                if !rc.remove_entry(entry_name) {
                    return err_msg(format!("资源.rc 中未找到条目: {}", entry_name));
                }
                match rc.save(&rc_path) {
                    Ok(_) => ok_msg(format!("已从 资源.rc 删除条目 `{}`", entry_name)),
                    Err(e) => err_msg(e),
                }
            }
        }
        "get_static_ui_guide" => {
            ok_msg(STATIC_UI_XML_REFERENCE.to_string())
        }
        "launch_app" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式".to_string());
            }
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let pkg = args
                .get("package_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if pkg.is_empty() {
                return err_msg("package_name 不能为空".to_string());
            }
            let did = args
                .get("display_id")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
                .unwrap_or(ctx.active_display_id);
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };

            let comp = if pkg.contains('/') {
                pkg.to_string()
            } else {
                let res = hidden_command(&adb_path)
                    .args([
                        "-s",
                        &serial,
                        "shell",
                        &format!("cmd package resolve-activity --brief '{}' | tail -n 1", pkg),
                    ])
                    .output();
                let line = res
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_default();
                if line.contains('/') && !line.contains(' ') {
                    line
                } else {
                    String::new()
                }
            };

            let launch_cmd = if !comp.is_empty() {
                format!(
                    "am start --user 0 --display {} -n '{}' -f 0x10200000",
                    did, comp
                )
            } else {
                format!("monkey -p '{}' -c android.intent.category.LAUNCHER 1", pkg)
            };
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &launch_cmd])
                .output()
            {
                Ok(o) => {
                    let out = format!(
                        "{}{}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    );
                    if o.status.success() && !out.contains("Error:") {
                        ok_msg(format!(
                            "已在设备 {} (displayId={}) 启动 {} -> {}",
                            serial,
                            did,
                            if comp.is_empty() { pkg } else { &comp },
                            out.trim()
                        ))
                    } else {
                        err_msg(format!("启动 {} 失败: {}", pkg, out.trim()))
                    }
                }
                Err(e) => err_msg(e.to_string()),
            }
        }
        "get_foreground_app" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let cmd = "dumpsys activity activities 2>/dev/null | grep -E 'mResumedActivity|topResumedActivity|ResumedActivity' | head -n 10; echo '---'; dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp' | head -n 6";
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", cmd])
                .output()
            {
                Ok(o) => ok_msg(String::from_utf8_lossy(&o.stdout).trim().to_string()),
                Err(e) => err_msg(e.to_string()),
            }
        }
        "read_logcat" => {
            let serial = match resolve_serial(args, ctx) {
                Ok(s) => s,
                Err(e) => return err_msg(e),
            };
            let adb_path = match find_adb_path() {
                Ok(p) => p,
                Err(e) => return err_msg(e),
            };
            let filter = args
                .get("filter")
                .and_then(|v| v.as_str())
                .unwrap_or("AutoPlay|AndroidRuntime|FATAL|Lua|Exception");
            let lines = args
                .get("lines")
                .and_then(|v| v.as_u64())
                .unwrap_or(80)
                .clamp(10, 300);
            let safe_flt = filter.replace('\'', "");
            let cmd = format!(
                "logcat -d -t 600 2>/dev/null | grep -iE '{}' | tail -n {}",
                safe_flt, lines
            );
            match hidden_command(&adb_path)
                .args(["-s", &serial, "shell", &cmd])
                .output()
            {
                Ok(o) => {
                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if s.is_empty() {
                        ok_msg(format!("最近 600 行 logcat 中未匹配 `{}`", safe_flt))
                    } else {
                        ok_msg(s)
                    }
                }
                Err(e) => err_msg(e.to_string()),
            }
        }
        "pack_binary" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止执行打包".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目，无法打包".to_string());
            };
            let proj = match project::open_project(root) {
                Ok(p) => p,
                Err(e) => return err_msg(format!("加载项目配置失败: {}", e)),
            };
            let det = packager::detect_used_modules(Some(&proj));
            let abis: Vec<String> = args
                .get("abis")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .filter(|v: &Vec<String>| !v.is_empty())
                .unwrap_or_else(|| vec!["arm64-v8a".to_string()]);
            let embed_deps = args
                .get("embed_deps")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let compile_mode = match args.get("compile_mode").and_then(|v| v.as_str()) {
                Some("luajit") => CompileMode::LuaJitBytecode,
                _ => CompileMode::AotNative,
            };
            let ollvm_obfuscate = args
                .get("ollvm_obfuscate")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let prefix = args
                .get("binary_prefix")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&proj.manifest.name)
                .to_string();

            let mut selected_sos: BTreeSet<String> = det.sos;
            if !embed_deps {
                selected_sos.clear();
            }
            let cfg = PackConfig {
                abis,
                embed_deps,
                selected_sos,
                include_ppocr_v5: embed_deps && det.ppocr_v5,
                include_ppocr_v6: embed_deps && det.ppocr_v6,
                compile_bytecode: true,
                compile_mode,
                ollvm_obfuscate,
                custom_clang_path: None,
                output_dir: root.join("build"),
                binary_prefix: prefix,
            };
            match packager::pack_binary_sync(&ctx.repo_root, &proj, &cfg) {
                Ok(summary) => ok_msg(summary),
                Err(e) => err_msg(e),
            }
        }
        "pack_apk" => {
            if !ctx.allow_writes {
                return err_msg("当前为只读模式，禁止执行 APK 打包".to_string());
            }
            let Some(root) = &ctx.project_root else {
                return err_msg("当前未打开项目，无法打包 APK".to_string());
            };
            let proj = match project::open_project(root) {
                Ok(p) => p,
                Err(e) => return err_msg(format!("加载项目配置失败: {}", e)),
            };
            let det = packager::detect_used_modules(Some(&proj));
            let app_name = args
                .get("app_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&proj.manifest.name)
                .to_string();
            let default_pkg = format!(
                "com.autoplay.{}",
                packager::sanitize_binary_prefix(&proj.manifest.name).to_lowercase()
            );
            let package_name = args
                .get("package_name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&default_pkg)
                .to_string();
            let icon_path = args
                .get("icon_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from);
            let abis: Vec<String> = args
                .get("abis")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .filter(|v: &Vec<String>| !v.is_empty())
                .unwrap_or_else(|| vec!["arm64-v8a".to_string(), "x86_64".to_string()]);
            let compile_mode = match args.get("compile_mode").and_then(|v| v.as_str()) {
                Some("luajit") => CompileMode::LuaJitBytecode,
                _ => CompileMode::AotNative,
            };

            let cfg = ApkPackConfig {
                app_name,
                package_name,
                icon_path,
                auto_run: args.get("auto_run").and_then(|v| v.as_bool()).unwrap_or(false),
                record_log: args.get("record_log").and_then(|v| v.as_bool()).unwrap_or(true),
                show_floating_ball: args
                    .get("show_floating_ball")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                activation_waiting_text: args
                    .get("activation_waiting_text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("等待激活")
                    .to_string(),
                abis,
                selected_sos: det.sos,
                include_ppocr_v5: det.ppocr_v5,
                include_ppocr_v6: det.ppocr_v6,
                compile_bytecode: true,
                compile_mode,
                ollvm_obfuscate: true,
                custom_clang_path: None,
                output_dir: root.join("build"),
            };
            match packager::pack_apk_sync(&ctx.repo_root, &proj, &cfg) {
                Ok(summary) => ok_msg(summary),
                Err(e) => err_msg(e),
            }
        }
        _ => err_msg(format!("未知内置 MCP 工具: {}", name)),
    }
}

// ==================== 辅助：Base64 视觉预览编码 & 全局代码搜索 & 静态 UI 规范 ====================

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i] as u32;
        let b1 = if i + 1 < bytes.len() { bytes[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < bytes.len() { bytes[i + 2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if i + 1 < bytes.len() {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < bytes.len() {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

pub fn encode_frame_preview_jpeg_bytes(frame: &adb::ScreenFrame) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.rgba.clone())?;
    let dyn_img = image::DynamicImage::ImageRgba8(img);
    let max_side = frame.width.max(frame.height) as u32;
    let rgb = if max_side > 960 {
        let scale = 960.0 / max_side as f32;
        let nw = ((frame.width as f32 * scale) as u32).max(1);
        let nh = ((frame.height as f32 * scale) as u32).max(1);
        dyn_img.resize_exact(nw, nh, FilterType::Triangle).to_rgb8()
    } else {
        dyn_img.to_rgb8()
    };
    let mut buf = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 78);
    enc.encode_image(&rgb).ok()?;
    Some(buf)
}

pub fn encode_frame_preview_jpeg_base64(frame: &adb::ScreenFrame) -> Option<(String, String)> {
    let buf = encode_frame_preview_jpeg_bytes(frame)?;
    Some(("image/jpeg".to_string(), encode_base64(&buf)))
}

fn search_text_recursive(
    dir: &Path,
    root: &Path,
    needle: &str,
    case_sensitive: bool,
    out: &mut Vec<String>,
    depth: usize,
) {
    if depth > 4 || out.len() >= 100 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "build" || name == "target" {
            continue;
        }
        if p.is_dir() {
            search_text_recursive(&p, root, needle, case_sensitive, out, depth + 1);
        } else {
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            if !matches!(ext.as_str(), "lua" | "ui" | "xml" | "json" | "txt" | "md") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p) {
                let rel = p
                    .strip_prefix(root)
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                for (i, line) in text.lines().enumerate() {
                    let matched = if case_sensitive {
                        line.contains(needle)
                    } else {
                        line.to_lowercase().contains(needle)
                    };
                    if matched {
                        out.push(format!("{}:{}: {}", rel, i + 1, line.trim()));
                        if out.len() >= 100 {
                            return;
                        }
                    }
                }
            }
        }
    }
}

const STATIC_UI_XML_REFERENCE: &str = r##"# AutoPlay 静态 XML 界面（界面/*.ui）完整规范

## 1. 根标签 <Layout>
属性：
- `id` / `name`：布局唯一名
- `title`：标题栏文字
- `w` / `h`：`-1`（宽94% / 高88%）、`-2`（自适应内容）、正整数像素如 `w="600"`
- `x` / `y`：左上角像素（省略则自动居中）
- `showTitle`：默认 `true`；`showBottom`：是否显示自带底部「退出/继续」栏（自定义按钮时设 `false`）
- `bg` / `titleBg`：背景色（`#RRGGBB` / `#AARRGGBB`）
- `fullscreen`：默认 `false`；`onClose` / `onBack`：全局 Lua 回调

## 2. 行布局 <Row>
- 每个 `<Row>` 横向排列控件；可设 `gid="分组名"`，配合 `page:setRowVisibleByGid("分组名", 8)` 整组显隐。
- `w="-2"`：按内容自适应宽度；`w="-1"`：按 weight=1 占满本行剩余空间（两个 `w="-1"` 按钮精确 50%/50% 均分）。

## 3. 全 14 种控件与 getData() 返回类型
1. `<TextView id="..." text="..." textColor="#E2E8F0" textSize="14" gravity="left|center_v" w="-2" />`
2. `<Button id="..." text="启动" bg="#2F80ED" textColor="#FFFFFF" w="-1" />`（触发 onClick）
3. `<EditText id="..." text="" hint="请输入" inputType="text|number|phone|password" w="-1" />` -> getData() 返回 string
4. `<CheckBox id="..." text="选项" checked="true" />` -> getData() 返回 boolean
5. `<Switch id="..." text="自动循环" checked="false" />` -> getData() 返回 boolean
6. `<RadioGroup id="..." items="标准|极速|省电" select="0" orientation="horizontal|vertical" />` -> getData() 返回 0-based 整数索引
7. `<Spinner id="..." items="方案一|方案二" select="0" />` -> getData() 返回 0-based 整数索引
8. `<SeekBar id="..." max="100" progress="50" w="-1" />` -> getData() 返回整数
9. `<ProgressBar id="..." max="100" progress="40" h="18" w="-1" />`
10. `<ImageView id="..." src="./res/logo.png" w="120" h="120" />`
11. `<Line w="-1" h="2" bg="#334155" />`
12. `<TabView id="tabs" w="-1" h="260"><Tab id="t1" title="基础"><Row>...</Row></Tab></TabView>`
13. `<WebView id="web" url="https://..." w="-1" h="360" />`
14. `<TableView id="tbl" headers="列1|列2" rows="a,b;c,d" w="-1" h="200" />`

通用属性：`id`、`w`、`h`、`bg`、`textColor`、`textSize`、`gravity`、`padding`、`visible`(0显示/2占位隐藏/8不占位隐藏)、`enable`(true/false)、`onClick`、`onChange`。

## 4. Lua 标准用法（脚本/main.lua）
```lua
local page, err = ui.load("界面.ui")
if not page then print("UI加载失败:", err); return end

page:bind({
    btn_start = function(_, _, p)
        local data = p:getData()
        p:setText("tv_status", "运行中: " .. tostring(data.et_keyword))
        utils.Toast("已启动", -1, -1, 1500)
    end,
    btn_close = function(_, _, p) p:destroy() end,
    onClose = function() print("窗口已关闭") end,
})

page:show()
while page:isShown() do
    sleep(100) -- 必须保持主循环，sleep 内部会自动分发所有 UI 事件
end
```
"##;

// ==================== 静态项目检查器 + 设备临时 Lua 执行器 ====================

fn run_ephemeral_lua_on_device(
    adb_path: &Path,
    serial: &str,
    lua_code: &str,
    timeout_secs: u64,
) -> Result<String, String> {
    let pid = std::process::id();
    let ts = now_hms().replace(':', "");
    let local_tmp = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("ap_mcp_eval_{}_{}.lua", pid, ts));
    let local_path = if fs::create_dir_all(local_tmp.parent().unwrap()).is_ok()
        && fs::write(&local_tmp, lua_code).is_ok()
    {
        local_tmp
    } else {
        let fallback = std::env::temp_dir().join(format!("ap_mcp_eval_{}_{}.lua", pid, ts));
        fs::write(&fallback, lua_code).map_err(|e| format!("写入临时脚本失败: {}", e))?;
        fallback
    };

    let remote_tmp = format!("/data/local/tmp/autoplay_mcp_eval_{}.lua", pid);
    let push_ok = hidden_command(adb_path)
        .args(["-s", serial, "push"])
        .arg(&local_path)
        .arg(&remote_tmp)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&local_path);
    if !push_ok {
        return Err("推送临时 Lua 脚本到设备失败".to_string());
    }

    let r = "/data/local/tmp/autoplay/debug/proj";
    let cmd = format!(
        "AUTOPLAY_RUNTIME_DIR='/data/local/tmp/autoplay' LUA_PATH='{r}/scripts/?.lua;{r}/scripts/?/init.lua;;' LD_LIBRARY_PATH='{r}/libs:/data/local/tmp/autoplay:/data/local/tmp' '/data/local/tmp/autoplay/debug/autoplay' --script '{tmp}' 2>&1; rm -f '{tmp}'",
        r = r,
        tmp = remote_tmp
    );
    let mut child = hidden_command(adb_path)
        .args(["-s", serial, "shell", &cmd])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 eval 进程失败: {}", e))?;

    let out_buf = Arc::new(Mutex::new(Vec::<String>::new()));
    let ob = out_buf.clone();
    let t_out = child.stdout.take().map(|out| {
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                // 过滤轻量外壳固定启动横幅，让 REPL 输出更干净
                if line.starts_with("[Shell] AutoPlay ") || line.starts_with("[Shell] 后端就绪 ") || line.starts_with("[Shell] 加载脚本:") {
                    continue;
                }
                if let Ok(mut g) = ob.lock() {
                    if g.len() < 200 {
                        g.push(line);
                    }
                }
            }
        })
    });

    let t0 = Instant::now();
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if t0.elapsed() >= Duration::from_secs(timeout_secs) {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = hidden_command(adb_path)
                        .args([
                            "-s",
                            serial,
                            "shell",
                            &format!("pkill -KILL -f '{}' 2>/dev/null; rm -f '{}'", remote_tmp, remote_tmp),
                        ])
                        .output();
                    break;
                }
                thread::sleep(Duration::from_millis(60));
            }
            Err(_) => break,
        }
    }
    let _ = child.wait();
    if let Some(t) = t_out {
        let _ = t.join();
    }
    let text = out_buf.lock().map(|g| g.join("\n")).unwrap_or_default();
    if timed_out {
        Err(format!("eval_lua 执行超过 {}s 已自动终止\n{}", timeout_secs, text))
    } else {
        Ok(text)
    }
}

pub fn validate_ui_xml_text(xml: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut issues = Vec::new();
    let mut widgets = Vec::new();
    let trimmed = xml.trim();
    if trimmed.is_empty() {
        issues.push("XML 内容为空".to_string());
        return (issues, widgets);
    }
    if !trimmed.contains("<Layout") {
        issues.push("缺少根标签 <Layout ...>".to_string());
    }
    if !trimmed.contains("</Layout>") && !trimmed.ends_with("/>") {
        issues.push("缺少闭合根标签 </Layout>".to_string());
    }

    let mut seen_ids: HashMap<String, String> = HashMap::new();
    let mut pos = 0usize;
    let bytes = trimmed.as_bytes();
    while pos < bytes.len() {
        let Some(rel_lt) = trimmed[pos..].find('<') else { break };
        let lt = pos + rel_lt;
        if trimmed[lt..].starts_with("<!--") {
            if let Some(end_c) = trimmed[lt + 4..].find("-->") {
                pos = lt + 4 + end_c + 3;
                continue;
            } else {
                issues.push("存在未闭合的 XML 注释 <!--".to_string());
                break;
            }
        }
        if trimmed[lt..].starts_with("<?") {
            if let Some(end_pi) = trimmed[lt + 2..].find("?>") {
                pos = lt + 2 + end_pi + 2;
                continue;
            } else {
                break;
            }
        }
        let Some(rel_gt) = trimmed[lt + 1..].find('>') else {
            issues.push("存在未闭合的 `<` 尖括号".to_string());
            break;
        };
        let inside = trimmed[lt + 1..lt + 1 + rel_gt].trim();
        pos = lt + 1 + rel_gt + 1;
        if inside.is_empty() || inside.starts_with('/') {
            continue;
        }
        let tag_body = inside.trim_end_matches('/').trim();
        let tag_name = tag_body
            .split(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        if tag_name.is_empty() {
            continue;
        }
        let known = matches!(
            tag_name,
            "Layout"
                | "Row"
                | "Tab"
                | "TextView"
                | "Button"
                | "EditText"
                | "CheckBox"
                | "Switch"
                | "RadioGroup"
                | "Spinner"
                | "SeekBar"
                | "ProgressBar"
                | "ImageView"
                | "Line"
                | "TabView"
                | "WebView"
                | "TableView"
                | "tr"
                | "td"
        );
        if !known {
            issues.push(format!("发现未识别的 XML 标签 `<{}>`", tag_name));
        }

        // 提取 id="..." 或 name="..."
        for attr_key in ["id=\"", "name=\""] {
            if let Some(idx) = tag_body.find(attr_key) {
                let start = idx + attr_key.len();
                if let Some(end_q) = tag_body[start..].find('"') {
                    let wid = tag_body[start..start + end_q].trim().to_string();
                    if !wid.is_empty() {
                        if !matches!(tag_name, "Layout" | "Row" | "tr" | "td") {
                            if let Some(prev_tag) = seen_ids.insert(wid.clone(), tag_name.to_string()) {
                                issues.push(format!(
                                    "重复的控件 ID `{}`（同时出现在 <{}> 与 <{}>）",
                                    wid, prev_tag, tag_name
                                ));
                            }
                            widgets.push((tag_name.to_string(), wid));
                        }
                    }
                    break;
                }
            }
        }
    }
    (issues, widgets)
}

pub fn run_static_project_check(root: &Path) -> String {
    let mut report = Vec::new();
    let mut err_count = 0usize;

    // 1. 检查所有 Lua 脚本语法
    let scripts_dir = root.join("脚本");
    let mut lua_files = Vec::new();
    if let Ok(rd) = fs::read_dir(&scripts_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension()
                .and_then(|s| s.to_str())
                .map(|e| e.eq_ignore_ascii_case("lua"))
                .unwrap_or(false)
            {
                lua_files.push(p);
            }
        }
    }
    lua_files.sort();
    report.push(format!("=== 1. Lua 脚本语法检查 ({} 个文件) ===", lua_files.len()));
    for lp in &lua_files {
        let fname = lp.file_name().unwrap_or_default().to_string_lossy();
        match fs::read_to_string(lp) {
            Ok(code) => {
                let diags = lua_lsp::instant_syntax_diagnostics(&code);
                if diags.is_empty() {
                    report.push(format!("  ✓ 脚本/{} — 语法通过 ({} 行)", fname, code.lines().count()));
                } else {
                    for d in diags {
                        err_count += 1;
                        report.push(format!("  ✕ 脚本/{}:{} — {}", fname, d.line, d.message));
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                report.push(format!("  ✕ 读取 脚本/{} 失败: {}", fname, e));
            }
        }
    }

    // 2. 检查所有 .ui 静态界面 XML 与可绑定控件 ID
    let ui_dir = root.join("界面");
    let mut ui_files = Vec::new();
    if let Ok(rd) = fs::read_dir(&ui_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.extension()
                .and_then(|s| s.to_str())
                .map(|e| e.eq_ignore_ascii_case("ui") || e.eq_ignore_ascii_case("xml"))
                .unwrap_or(false)
            {
                ui_files.push(p);
            }
        }
    }
    ui_files.sort();
    report.push(format!("\n=== 2. 静态界面 XML 校验 ({} 个文件) ===", ui_files.len()));
    for up in &ui_files {
        let fname = up.file_name().unwrap_or_default().to_string_lossy();
        match fs::read_to_string(up) {
            Ok(xml) => {
                let (issues, widgets) = validate_ui_xml_text(&xml);
                if issues.is_empty() {
                    let wid_summary: Vec<String> = widgets
                        .iter()
                        .map(|(t, id)| format!("{}:{}", t, id))
                        .collect();
                    report.push(format!(
                        "  ✓ 界面/{} — 结构有效（共 {} 个具名控件: {}）",
                        fname,
                        widgets.len(),
                        if wid_summary.is_empty() {
                            "无".to_string()
                        } else {
                            wid_summary.join(", ")
                        }
                    ));
                } else {
                    for iss in issues {
                        err_count += 1;
                        report.push(format!("  ✕ 界面/{} — {}", fname, iss));
                    }
                }
            }
            Err(e) => {
                err_count += 1;
                report.push(format!("  ✕ 读取 界面/{} 失败: {}", fname, e));
            }
        }
    }

    // 3. 检测原生动态库与 OCR 依赖
    if let Ok(proj) = project::open_project(root) {
        let det = packager::detect_used_modules(Some(&proj));
        let sos: Vec<String> = det.sos.into_iter().collect();
        report.push(format!(
            "\n=== 3. 自动检测打包依赖 ===\n  所需平台 .so: {}\n  PP-OCR 模型: v5={} | v6={}",
            if sos.is_empty() {
                "仅基础核心 (libautoplay.so)".to_string()
            } else {
                sos.join(", ")
            },
            det.ppocr_v5,
            det.ppocr_v6
        ));
    }

    report.push(format!(
        "\n结论: {}",
        if err_count == 0 {
            "✓ 全部静态检查通过 (0 错误)".to_string()
        } else {
            format!("✕ 发现 {} 处需要修复的问题", err_count)
        }
    ));
    report.join("\n")
}

// ==================== 外部 stdio MCP Server 常驻连接池客户端 ====================

struct LiveExtMcpClient {
    signature: String,
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: i64,
}

impl LiveExtMcpClient {
    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static EXT_MCP_POOL: OnceLock<Mutex<HashMap<String, LiveExtMcpClient>>> = OnceLock::new();

fn ext_mcp_pool() -> &'static Mutex<HashMap<String, LiveExtMcpClient>> {
    EXT_MCP_POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn close_external_mcp_server(server_id: &str) {
    if let Ok(mut pool) = ext_mcp_pool().lock() {
        if let Some(mut sess) = pool.remove(server_id) {
            sess.shutdown();
        }
    }
}

/// 支持带引号路径（如 `"C:\Program Files\foo"`）的命令行参数切分器
pub fn split_cli_args(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && chars.peek() == Some(&q) {
                    cur.push(chars.next().unwrap());
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    quote = Some(c);
                } else if c.is_whitespace() {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(c);
                }
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn build_external_mcp_command(cfg: &ExternalMcpServerConfig) -> std::process::Command {
    let raw_bin = cfg.command.trim();
    #[cfg(windows)]
    {
        let lower = raw_bin.to_ascii_lowercase();
        // Windows 下 npx / uvx / npm / *.cmd / *.bat 等脚本包装器需走 cmd /C 解析，而 .exe 直接拉起避免转义损耗
        let is_direct_exe = lower.ends_with(".exe") && Path::new(raw_bin).exists()
            || hidden_command("where.exe")
                .arg(raw_bin)
                .output()
                .ok()
                .map(|o| {
                    let s = String::from_utf8_lossy(&o.stdout);
                    s.lines()
                        .next()
                        .map(|l| l.trim().to_ascii_lowercase().ends_with(".exe"))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
        if is_direct_exe {
            let mut c = hidden_command(raw_bin);
            c.args(&cfg.args);
            c
        } else {
            let mut c = hidden_command("cmd");
            c.arg("/C").arg(raw_bin).args(&cfg.args);
            c
        }
    }
    #[cfg(not(windows))]
    {
        let mut c = hidden_command(raw_bin);
        c.args(&cfg.args);
        c
    }
}

fn read_mcp_response_by_id(
    reader: &mut BufReader<ChildStdout>,
    target_id: i64,
) -> Result<Value, String> {
    let mut line = String::new();
    for _ in 0..500 {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取 MCP stdout 失败: {}", e))?;
        if n == 0 {
            return Err("MCP Server 进程已退出或关闭了 stdout".to_string());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if v.get("id").and_then(|x| x.as_i64()) == Some(target_id) {
                if let Some(err) = v.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("MCP error");
                    return Err(format!("MCP 错误: {}", msg));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }
    Err("等待 MCP Server JSON-RPC 响应超过行数上限".to_string())
}

fn spawn_and_init_external_mcp(
    cfg: &ExternalMcpServerConfig,
    sig: String,
) -> Result<LiveExtMcpClient, String> {
    if cfg.command.trim().is_empty() {
        return Err("MCP Server 启动命令不能为空".to_string());
    }
    let mut cmd = build_external_mcp_command(cfg);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in &cfg.env {
        if !k.trim().is_empty() {
            cmd.env(k.trim(), v);
        }
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 MCP Server `{}` ({}) 失败: {}", cfg.name, cfg.command, e))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "无法打开 MCP Server stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法打开 MCP Server stdout".to_string())?;
    let mut reader = BufReader::new(stdout);

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": {"name": "AutoPlay-IDE", "version": "0.4.0"}
        }
    });
    if let Err(e) = writeln!(stdin, "{}", init_req).and_then(|_| stdin.flush()) {
        let _ = child.kill();
        return Err(format!("写入 initialize 失败: {}", e));
    }
    if let Err(e) = read_mcp_response_by_id(&mut reader, 1) {
        let _ = child.kill();
        return Err(format!("MCP Server `{}` 握手失败: {}", cfg.name, e));
    }
    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let _ = writeln!(stdin, "{}", notif);
    let _ = stdin.flush();

    Ok(LiveExtMcpClient {
        signature: sig,
        child,
        stdin,
        reader,
        next_id: 2,
    })
}

fn mcp_stdio_rpc(
    cfg: &ExternalMcpServerConfig,
    call_method: Option<(&str, Value)>,
) -> Result<Value, String> {
    let sig = format!("{}|{}|{:?}", cfg.command.trim(), cfg.args.join("\u{1f}"), cfg.env);
    let (method, params) = match call_method {
        Some((m, p)) => (m, p),
        None => ("tools/list", json!({})),
    };

    for attempt in 0..2 {
        let mut client = {
            let mut pool = ext_mcp_pool()
                .lock()
                .map_err(|_| "MCP 连接池锁异常".to_string())?;
            let reusable = pool
                .get_mut(&cfg.id)
                .map(|c| c.signature == sig && c.is_alive())
                .unwrap_or(false);
            if reusable {
                pool.remove(&cfg.id).unwrap()
            } else {
                if let Some(mut stale) = pool.remove(&cfg.id) {
                    stale.shutdown();
                }
                drop(pool);
                spawn_and_init_external_mcp(cfg, sig.clone())?
            }
        };

        let req_id = client.next_id;
        client.next_id += 1;
        let req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params
        });
        let send_res = writeln!(client.stdin, "{}", req)
            .and_then(|_| client.stdin.flush())
            .map_err(|e| format!("写入 MCP 请求失败: {}", e))
            .and_then(|_| read_mcp_response_by_id(&mut client.reader, req_id));

        match send_res {
            Ok(val) => {
                if let Ok(mut pool) = ext_mcp_pool().lock() {
                    pool.insert(cfg.id.clone(), client);
                } else {
                    client.shutdown();
                }
                return Ok(val);
            }
            Err(e) => {
                client.shutdown();
                if attempt == 1 {
                    return Err(e);
                }
            }
        }
    }
    Err("调用外部 MCP Server 失败".to_string())
}

pub fn probe_external_server(cfg: &ExternalMcpServerConfig) -> ExternalServerProbeResult {
    match mcp_stdio_rpc(cfg, None) {
        Ok(res) => {
            let mut tools = Vec::new();
            if let Some(arr) = res.get("tools").and_then(|t| t.as_array()) {
                for item in arr {
                    let raw_name = item.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    if raw_name.is_empty() {
                        continue;
                    }
                    let safe_srv: String = cfg
                        .id
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                        .collect();
                    let safe_tool: String = raw_name
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                        .collect();
                    let desc = item
                        .get("description")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let schema = item
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                    tools.push(McpToolSpec {
                        name: format!("mcp__{}__{}", safe_srv, safe_tool),
                        description: format!("[MCP:{}] {}", cfg.name, desc),
                        input_schema: schema,
                        group: format!("mcp:{}", cfg.name),
                        external_server_id: Some(cfg.id.clone()),
                        external_tool_name: Some(raw_name.to_string()),
                    });
                }
            }
            ExternalServerProbeResult {
                server_id: cfg.id.clone(),
                ok: true,
                message: format!("已连接并发现 {} 个 MCP 工具（常驻复用）", tools.len()),
                tools,
            }
        }
        Err(e) => ExternalServerProbeResult {
            server_id: cfg.id.clone(),
            ok: false,
            message: e,
            tools: Vec::new(),
        },
    }
}

pub fn call_external_server_tool(
    cfg: &ExternalMcpServerConfig,
    raw_tool_name: &str,
    args: &Value,
) -> McpToolOutcome {
    match mcp_stdio_rpc(
        cfg,
        Some((
            "tools/call",
            json!({
                "name": raw_tool_name,
                "arguments": args
            }),
        )),
    ) {
        Ok(res) => {
            let is_err = res.get("isError").and_then(|x| x.as_bool()).unwrap_or(false);
            let mut texts = Vec::new();
            let mut image_base64: Option<(String, String)> = None;
            if let Some(arr) = res.get("content").and_then(|c| c.as_array()) {
                for item in arr {
                    let kind = item.get("type").and_then(|x| x.as_str()).unwrap_or("text");
                    match kind {
                        "image" => {
                            if image_base64.is_none() {
                                if let Some(b64) = item.get("data").and_then(|x| x.as_str()) {
                                    let mime = item
                                        .get("mimeType")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("image/png")
                                        .to_string();
                                    image_base64 = Some((mime, b64.to_string()));
                                }
                            }
                        }
                        "resource" => {
                            if let Some(r) = item.get("resource") {
                                if let Some(t) = r.get("text").and_then(|x| x.as_str()) {
                                    texts.push(t.to_string());
                                }
                            }
                        }
                        _ => {
                            if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                                texts.push(t.to_string());
                            }
                        }
                    }
                }
            }
            let text = if texts.is_empty() {
                if image_base64.is_some() {
                    "[外部 MCP 工具已返回图像]".to_string()
                } else {
                    res.to_string()
                }
            } else {
                texts.join("\n")
            };
            McpToolOutcome {
                ok: !is_err,
                text,
                file_change: None,
                image_base64,
            }
        }
        Err(e) => McpToolOutcome {
            ok: false,
            text: e,
            file_change: None,
            image_base64: None,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpExportFormat {
    CursorClaude,
    Zed,
    ClaudeCli,
}

/// 按目标外部客户端格式生成一键接入配置（支持 Cursor/Claude/Windsurf、Zed settings.json、Claude Code CLI）
pub fn build_external_client_snippet_for(
    format: McpExportFormat,
    project_root: Option<&Path>,
    selected_serial: Option<&str>,
) -> String {
    let exe_str = std::env::current_exe()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| "autoplay-ide.exe".to_string());
    let mut args = vec!["--mcp".to_string()];
    if let Some(pr) = project_root {
        args.push("--project".to_string());
        args.push(pr.to_string_lossy().replace('\\', "/"));
    }
    if let Some(ser) = selected_serial {
        if !ser.trim().is_empty() {
            args.push("--serial".to_string());
            args.push(ser.trim().to_string());
        }
    }
    match format {
        McpExportFormat::CursorClaude => {
            let obj = json!({
                "mcpServers": {
                    "autoplay": {
                        "command": exe_str,
                        "args": args
                    }
                }
            });
            serde_json::to_string_pretty(&obj).unwrap_or_default()
        }
        McpExportFormat::Zed => {
            let obj = json!({
                "context_servers": {
                    "autoplay": {
                        "command": {
                            "path": exe_str,
                            "args": args
                        }
                    }
                }
            });
            serde_json::to_string_pretty(&obj).unwrap_or_default()
        }
        McpExportFormat::ClaudeCli => {
            let quoted_args: Vec<String> = args
                .iter()
                .map(|a| {
                    if a.contains(' ') {
                        format!("\"{}\"", a)
                    } else {
                        a.clone()
                    }
                })
                .collect();
            format!(
                "claude mcp add autoplay -- \"{}\" {}",
                exe_str,
                quoted_args.join(" ")
            )
        }
    }
}

// ==================== MCP Resources & Prompts 构建器 ====================

fn build_api_index_markdown() -> String {
    let reg = snippets::api_registry();
    let mut out = String::from("# AutoPlay 原生 API 全量索引 (`api.json`)\n\n");
    if !reg.globals.is_empty() {
        out.push_str("## 全局函数\n");
        for g in &reg.globals {
            let ps: Vec<String> = g
                .params
                .iter()
                .map(|p| format!("{}: {}", p.name, p.ty))
                .collect();
            out.push_str(&format!(
                "- `{}({}) -> {}` — {}\n",
                g.name,
                ps.join(", "),
                g.returns,
                g.summary
            ));
        }
        out.push('\n');
    }
    for cat in &reg.categories {
        out.push_str(&format!("## {}\n", cat.title));
        for ent in &cat.entries {
            let sig = if !ent.signature.is_empty() {
                ent.signature.as_str()
            } else {
                ent.name.as_str()
            };
            out.push_str(&format!("- `{}` — {}\n", sig, ent.summary));
        }
        out.push('\n');
    }
    out
}

fn build_mcp_resources_list(ctx: &McpExecContext) -> Value {
    let mut list = vec![
        json!({
            "uri": "autoplay://docs/static-ui",
            "name": "AutoPlay 静态 XML 界面 (.ui) 完整规范",
            "description": "根标签 <Layout>、<Row> 布局法则、全 14 种原生控件属性及 Lua ui.load / page:bind 生命周期规范",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "autoplay://docs/api-index",
            "name": "AutoPlay 原生 API 全量函数索引",
            "description": "所有内置模块（motion/uiacc/images/ppocr/yolo/ui/hud/vdisplay/thread/app/device/files/https/system/utils）签名速查",
            "mimeType": "text/markdown"
        }),
    ];
    if let Some(root) = &ctx.project_root {
        list.push(json!({
            "uri": "autoplay://project/overview",
            "name": "当前激活项目概览与静态体检",
            "description": format!("项目目录: {}", root.display()),
            "mimeType": "text/plain"
        }));
        let mut files = Vec::new();
        collect_project_files(root, root, &mut files, 0);
        for item in files.into_iter().take(40) {
            if let Some(rel) = item.split(" (").next() {
                if rel.ends_with(".rc") || rel.ends_with(".so") {
                    continue;
                }
                let mime = if rel.ends_with(".json") {
                    "application/json"
                } else if rel.ends_with(".ui") || rel.ends_with(".xml") {
                    "application/xml"
                } else {
                    "text/plain"
                };
                list.push(json!({
                    "uri": format!("autoplay://project/file/{}", rel),
                    "name": rel,
                    "description": format!("当前项目源码/界面文件: {}", rel),
                    "mimeType": mime
                }));
            }
        }
    }
    json!({ "resources": list })
}

fn read_mcp_resource(uri: &str, ctx: &McpExecContext) -> Result<Value, String> {
    match uri {
        "autoplay://docs/static-ui" => Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/markdown",
                "text": STATIC_UI_XML_REFERENCE
            }]
        })),
        "autoplay://docs/api-index" => Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/markdown",
                "text": build_api_index_markdown()
            }]
        })),
        "autoplay://project/overview" => {
            let Some(root) = &ctx.project_root else {
                return Err("当前未激活项目".to_string());
            };
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "text/plain",
                    "text": run_static_project_check(root)
                }]
            }))
        }
        other if other.starts_with("autoplay://project/file/") => {
            let Some(root) = &ctx.project_root else {
                return Err("当前未激活项目".to_string());
            };
            let rel = &other["autoplay://project/file/".len()..];
            let (norm, abs) = resolve_safe_project_path(root, rel)?;
            let text = fs::read_to_string(&abs)
                .map_err(|e| format!("读取项目资源 {} 失败: {}", norm, e))?;
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "text/plain",
                    "text": text
                }]
            }))
        }
        _ => Err(format!("未找到 MCP Resource: {}", uri)),
    }
}

fn build_mcp_prompts_list() -> Value {
    json!({
        "prompts": [
            {
                "name": "write-ui-script",
                "description": "编写带静态 .ui 原生悬浮窗、配置持久化与后台多线程执行的完整 AutoPlay 脚本并真机验证",
                "arguments": [
                    {"name": "goal", "description": "自动化脚本业务目标描述", "required": true}
                ]
            },
            {
                "name": "write-vdisplay-script",
                "description": "编写基于 vdisplay 虚拟屏的后台免打扰自动化脚本（主屏正常使用，虚拟屏独立挂机）",
                "arguments": [
                    {"name": "package_name", "description": "目标 App 包名", "required": true},
                    {"name": "goal", "description": "自动化流程需求", "required": true}
                ]
            },
            {
                "name": "diagnose-screen",
                "description": "联合调用截屏看图、UI 节点树、PP-OCRv6 与运行日志，一键诊断当前设备画面并生成点击/匹配代码",
                "arguments": [
                    {"name": "issue", "description": "当前卡住的页面或想定位的目标元素", "required": false}
                ]
            },
            {
                "name": "pack-release",
                "description": "执行项目静态语法与 XML 体检，随后打包为防逆向 AOT 单文件二进制或签名 Android APK",
                "arguments": [
                    {"name": "target", "description": "apk 或 binary（默认 apk）", "required": false}
                ]
            }
        ]
    })
}

fn get_mcp_prompt(name: &str, args: &Value) -> Result<Value, String> {
    let str_arg = |k: &str, def: &str| -> String {
        args.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(def)
            .to_string()
    };
    let (desc, prompt_text) = match name {
        "write-ui-script" => {
            let goal = str_arg("goal", "实现一个带参数配置与进度展示的自动化脚本");
            (
                "AutoPlay 静态 UI + 多线程脚本开发工作流",
                format!(
                    "请为当前 AutoPlay 项目实现以下目标：{}\n\n严格执行以下最佳实践步骤：\n1. 先调用 `manage_project` (action=\"status\") 和 `get_static_ui_guide` 确认目录结构与 XML 控件规范；不确定函数签名时必调 `search_api`。\n2. 编写 `界面/界面.ui`（使用 `<Layout>` + `<Row>`，耗时业务用 `thread.start` 在独立 LuaJIT VM 线程运行，切勿在 `onClick` 中直接写死循环阻塞 UI；子线程内按需自行 `require` 模块）。\n3. 编写 `脚本/main.lua`（配合 `page:loadProfile` / `page:saveProfile` 及 `while page:isShown() do sleep(100) end`）。\n4. 调用 `check_project` 确认 0 语法错误且无重复控件 ID，再调用 `run_project` (`stop_after_timeout: false`) 与 `capture_screen` 在真机/模拟器完成闭环验证。",
                    goal
                ),
            )
        }
        "write-vdisplay-script" => {
            let pkg = str_arg("package_name", "com.android.settings");
            let goal = str_arg("goal", "在虚拟屏后台启动应用并完成自动化操作");
            (
                "AutoPlay 虚拟屏后台自动化开发工作流",
                format!(
                    "请基于 AutoPlay `vdisplay` 模块编写虚拟屏后台脚本：目标包名 `{}`，任务 `{}`。\n\n请先调用 `search_api` 查询 `vdisplay`、`uiacc`、`motion`、`images` 的 `displayId` 参数用法，确保脚本退出或异常时销毁虚拟屏防止累积，并用 `run_project` + `list_displays` + `capture_screen` 验证虚拟屏画面。",
                    pkg, goal
                ),
            )
        }
        "diagnose-screen" => {
            let issue = str_arg("issue", "分析当前屏幕结构并给出最稳健的定位点击代码");
            (
                "AutoPlay 真机画面多维诊断",
                format!(
                    "诊断需求：{}\n\n请依次调用 `get_device_info`、`capture_screen`、`dump_ui_nodes`（若节点为空或为游戏画面再调 `ocr_screen`）及 `read_run_log`，综合视觉截图与节点坐标给出可直接放进 `脚本/` 的高鲁棒性 AutoPlay Lua 代码。",
                    issue
                ),
            )
        }
        "pack-release" => {
            let target = str_arg("target", "apk");
            (
                "AutoPlay 发布前体检与打包流程",
                format!(
                    "请先调用 `check_project` 对当前项目执行全量 Lua 语法、`.ui` XML 结构与原生 `.so`/OCR 依赖检查；确认 0 错误后，调用 `{}` 完成正式构建并汇报产物路径与体积。",
                    if target.eq_ignore_ascii_case("binary") {
                        "pack_binary"
                    } else {
                        "pack_apk"
                    }
                ),
            )
        }
        other => return Err(format!("未知 MCP Prompt: {}", other)),
    };
    Ok(json!({
        "description": desc,
        "messages": [
            {
                "role": "user",
                "content": {
                    "type": "text",
                    "text": prompt_text
                }
            }
        ]
    }))
}

// ==================== 标准 MCP stdio 服务器主循环 (`autoplay-ide.exe --mcp`) ====================

pub fn run_stdio_server(project_root: Option<PathBuf>, serial: Option<String>) {
    // 若外部客户端（如全局 Cursor / Claude Desktop 配置）未传 --project，自动挂载最近打开的有效项目！
    let initial_project = project_root.or_else(|| project::load_recent_projects().into_iter().next());
    let mut ctx = McpExecContext {
        project_root: initial_project,
        repo_root: detect_repo_root(),
        selected_serial: serial,
        active_display_id: 0,
        allow_writes: true,
        auto_apply_edits: true,
    };
    let groups = McpToolGroups::default();
    let specs = builtin_tool_specs(&groups, true);

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notification 无 id，不回复
        let Some(req_id) = id else {
            continue;
        };

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false },
                        "prompts": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "autoplay-ide-mcp",
                        "version": "0.4.0"
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => {
                let list: Vec<Value> = specs
                    .iter()
                    .map(|t| {
                        json!({
                            "name": t.name,
                            "description": t.description,
                            "inputSchema": t.input_schema
                        })
                    })
                    .collect();
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "tools": list }
                })
            }
            "tools/call" => {
                let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let outcome = execute_builtin_tool(tool_name, &arguments, &mut ctx);
                let mut content_blocks = vec![json!({
                    "type": "text",
                    "text": outcome.text
                })];
                if let Some((mime, b64)) = outcome.image_base64 {
                    content_blocks.push(json!({
                        "type": "image",
                        "data": b64,
                        "mimeType": mime
                    }));
                }
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": content_blocks,
                        "isError": !outcome.ok
                    }
                })
            }
            "resources/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": build_mcp_resources_list(&ctx)
            }),
            "resources/templates/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "resourceTemplates": [
                        {
                            "uriTemplate": "autoplay://project/file/{path}",
                            "name": "读取当前激活项目内任意文件",
                            "description": "相对项目根目录路径，如 脚本/main.lua 或 界面/界面.ui",
                            "mimeType": "text/plain"
                        }
                    ]
                }
            }),
            "resources/read" => {
                let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                match read_mcp_resource(uri, &ctx) {
                    Ok(val) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": val
                    }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32602, "message": e }
                    }),
                }
            }
            "prompts/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": build_mcp_prompts_list()
            }),
            "prompts/get" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let p_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match get_mcp_prompt(name, &p_args) {
                    Ok(val) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": val
                    }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32602, "message": e }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {}", method)
                }
            }),
        };

        let _ = writeln!(stdout, "{}", resp);
        let _ = stdout.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mcp_42_tools_xml_validator_and_cli_arg_splitter() {
        let specs = builtin_tool_specs(&McpToolGroups::default(), true);
        assert_eq!(specs.len(), 42);

        let args = split_cli_args(r#"-y @modelcontextprotocol/server-filesystem "C:\My Projects\AutoPlay""#);
        assert_eq!(
            args,
            vec![
                "-y",
                "@modelcontextprotocol/server-filesystem",
                r"C:\My Projects\AutoPlay"
            ]
        );

        let good_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Layout id="main" title="测试">
    <Row><Button id="btn_1" text="A" /><Button id="btn_2" text="B" /></Row>
</Layout>"#;
        let (issues, widgets) = validate_ui_xml_text(good_xml);
        assert!(issues.is_empty(), "unexpected issues: {:?}", issues);
        assert_eq!(widgets.len(), 2);

        let dup_xml = r#"<Layout id="m"><Row><Button id="dup" /><EditText id="dup" /></Row></Layout>"#;
        let (dup_issues, _) = validate_ui_xml_text(dup_xml);
        assert!(dup_issues.iter().any(|i| i.contains("重复的控件 ID `dup`")));
    }

    #[test]
    fn test_external_mcp_persistent_pool_and_multimodal_forwarding() {
        let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("ext_mcp_pool_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let mock_ps1 = tmp_dir.join("mock_ext_mcp.ps1");
        fs::write(
            &mock_ps1,
            r#"$calls = 0
$myPid = $PID
while ($null -ne ($line = [Console]::In.ReadLine())) {
  if ([string]::IsNullOrWhiteSpace($line)) { continue }
  $req = $line | ConvertFrom-Json
  if ($null -eq $req.id) { continue }
  $id = $req.id
  if ($req.method -eq 'initialize') {
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":$id,`"result`":{`"protocolVersion`":`"2024-11-05`",`"capabilities`":{}}}")
    [Console]::Out.Flush()
  } elseif ($req.method -eq 'tools/list') {
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":$id,`"result`":{`"tools`":[{`"name`":`"snap`",`"description`":`"mock snap`"}]}}")
    [Console]::Out.Flush()
  } elseif ($req.method -eq 'tools/call') {
    $calls++
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":$id,`"result`":{`"content`":[{`"type`":`"text`",`"text`":`"CALL_${calls}_PID_${myPid}`"},{`"type`":`"image`",`"mimeType`":`"image/jpeg`",`"data`":`"BBBB`"}],`"isError`":false}}")
    [Console]::Out.Flush()
  }
}
"#,
        )
        .unwrap();

        let cfg = ExternalMcpServerConfig {
            id: "test_pool_srv".to_string(),
            name: "MockPool".to_string(),
            command: "powershell".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                mock_ps1.to_string_lossy().to_string(),
            ],
            env: BTreeMap::new(),
            enabled: true,
        };

        let probe = probe_external_server(&cfg);
        assert!(probe.ok, "probe failed: {}", probe.message);
        assert_eq!(probe.tools.len(), 1);

        let r1 = call_external_server_tool(&cfg, "snap", &json!({}));
        let r2 = call_external_server_tool(&cfg, "snap", &json!({}));
        assert!(r1.ok && r2.ok);
        assert!(r1.text.starts_with("CALL_1_PID_"));
        assert!(r2.text.starts_with("CALL_2_PID_"));
        // 验证两次调用命中同一个常驻进程 PID，且多模态图片块被完整提取！
        assert_eq!(
            r1.text.split("_PID_").nth(1),
            r2.text.split("_PID_").nth(1)
        );
        assert_eq!(
            r2.image_base64,
            Some(("image/jpeg".to_string(), "BBBB".to_string()))
        );

        close_external_mcp_server(&cfg.id);
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
