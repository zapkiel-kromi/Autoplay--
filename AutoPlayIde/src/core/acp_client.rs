//! Agent Client Protocol (ACP) 双向 JSON-RPC 2.0 持久会话客户端
//!
//! 复刻 Zed Editor 外部 Agent 长连接体验：
//! 1. 为每个 `(thread_id, agent_id)` 维护常驻 stdio 子进程，多轮对话秒级响应且保留完整上下文记忆；
//! 2. 标准握手：`initialize` -> `session/new`（自动将本机 AutoPlay 36 项 MCP Server 注入给外部 Agent！）-> `session/prompt`；
//! 3. 双向流式解析：`session/update`（`agent_message_chunk` / `agent_thought_chunk` / `tool_call` / `tool_call_update`）
//!    与反向客户端请求（`fs/read_text_file` / `fs/write_text_file` / `session/request_permission`）；
//! 4. 若目标 CLI 尚未支持 ACP 协议，自动无缝降级至单轮 CLI 流式调用模式，确保所有外部 CLI 均可用。

use crate::core::ai_agent::{
    compute_line_diff, emit_ai_event, AgentProfile, AiCancelHandle, AiEvent, CliAgentSpec,
    FileChangeCard, FileChangeStatus, CLI_AGENTS,
};
use crate::core::state::{hidden_command, now_hms};
use crate::core::runner::IdeEvent;
use eframe::egui;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

struct LiveAcpSession {
    agent_id: String,
    session_id: String,
    project_root: Option<PathBuf>,
    child: Child,
    stdin: ChildStdin,
    stdout_reader: BufReader<ChildStdout>,
}

impl LiveAcpSession {
    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static ACP_SESSIONS: OnceLock<Mutex<HashMap<String, LiveAcpSession>>> = OnceLock::new();
static NEXT_RPC_ID: AtomicU64 = AtomicU64::new(100);

fn sessions_map() -> &'static Mutex<HashMap<String, LiveAcpSession>> {
    ACP_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> u64 {
    NEXT_RPC_ID.fetch_add(1, Ordering::Relaxed)
}

/// 关闭指定线程（或全部）的 ACP 常驻子进程（新建对话 / 切换 Agent / 退出时调用）
pub fn close_acp_session(thread_id: &str) {
    if let Ok(mut map) = sessions_map().lock() {
        if let Some(mut sess) = map.remove(thread_id) {
            sess.shutdown();
        }
    }
}

pub fn has_live_acp_session(thread_id: &str, agent_id: &str) -> bool {
    if let Ok(mut map) = sessions_map().lock() {
        if let Some(sess) = map.get_mut(thread_id) {
            if sess.agent_id == agent_id && sess.is_alive() {
                return true;
            }
        }
    }
    false
}

/// 向正在进行的 ACP 会话发送 `session/cancel` 通知（不销毁常驻进程）
pub fn send_acp_cancel(thread_id: &str) {
    if let Ok(mut map) = sessions_map().lock() {
        if let Some(sess) = map.get_mut(thread_id) {
            let notif = json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": sess.session_id }
            });
            let _ = writeln!(sess.stdin, "{}", notif);
            let _ = sess.stdin.flush();
        }
    }
}

fn write_rpc_line(stdin: &mut ChildStdin, payload: &Value) -> Result<(), String> {
    writeln!(stdin, "{}", payload).map_err(|e| format!("写入 ACP stdin 失败: {}", e))?;
    stdin
        .flush()
        .map_err(|e| format!("刷新 ACP stdin 失败: {}", e))
}

fn read_rpc_until_id(
    reader: &mut BufReader<ChildStdout>,
    expected_id: u64,
) -> Result<Value, String> {
    let mut line = String::new();
    for _ in 0..400 {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("读取 ACP stdout 失败: {}", e))?;
        if n == 0 {
            return Err("ACP 进程在握手阶段提前退出".to_string());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if v.get("id").and_then(|x| x.as_u64()) == Some(expected_id) {
                if let Some(err) = v.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("ACP error");
                    return Err(format!("ACP 返回错误: {}", msg));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }
    Err("等待 ACP 握手响应超时".to_string())
}

fn build_autoplay_mcp_server_entry(
    project_root: Option<&Path>,
    selected_serial: Option<&str>,
) -> Value {
    let exe_str = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "autoplay-ide.exe".to_string());
    let mut args = vec!["--mcp".to_string()];
    if let Some(pr) = project_root {
        args.push("--project".to_string());
        args.push(pr.to_string_lossy().to_string());
    }
    if let Some(ser) = selected_serial {
        if !ser.trim().is_empty() {
            args.push("--serial".to_string());
            args.push(ser.trim().to_string());
        }
    }
    json!({
        "name": "autoplay",
        "command": exe_str,
        "args": args,
        "env": []
    })
}

/// 启动并握手一个新的 ACP 持久会话
fn spawn_and_handshake_acp(
    spec: &CliAgentSpec,
    project_root: Option<&Path>,
    selected_serial: Option<&str>,
) -> Result<LiveAcpSession, String> {
    if spec.acp_args.is_empty() {
        return Err(format!("{} 未声明 ACP 启动参数", spec.name));
    }
    let mut cmd = hidden_command("cmd");
    cmd.arg("/C").arg(spec.bin);
    for a in spec.acp_args {
        cmd.arg(a);
    }
    if let Some(root) = project_root {
        cmd.current_dir(root);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 ACP 进程 {} 失败: {}", spec.bin, e))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "无法打开 ACP stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法打开 ACP stdout".to_string())?;
    let mut reader = BufReader::new(stdout);

    // 1. ACP initialize
    let init_id = next_id();
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": init_id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": {
                    "readTextFile": true,
                    "writeTextFile": true
                }
            },
            "clientInfo": {
                "name": "AutoPlay-IDE",
                "version": "0.4.0"
            }
        }
    });
    if let Err(e) = write_rpc_line(&mut stdin, &init_req) {
        let _ = child.kill();
        return Err(e);
    }
    if let Err(e) = read_rpc_until_id(&mut reader, init_id) {
        let _ = child.kill();
        return Err(e);
    }

    // 2. ACP session/new（自动把 AutoPlay 36 项 MCP Server 注入给外部 Agent！确保 cwd 必为绝对路径）
    let sess_id_req = next_id();
    let cwd_str = project_root
        .map(|p| p.to_path_buf())
        .or_else(|| std::env::current_dir().ok())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| ".".to_string());
    let new_sess_req = json!({
        "jsonrpc": "2.0",
        "id": sess_id_req,
        "method": "session/new",
        "params": {
            "cwd": cwd_str,
            "mcpServers": [build_autoplay_mcp_server_entry(project_root, selected_serial)]
        }
    });
    if let Err(e) = write_rpc_line(&mut stdin, &new_sess_req) {
        let _ = child.kill();
        return Err(e);
    }
    let sess_res = match read_rpc_until_id(&mut reader, sess_id_req) {
        Ok(v) => v,
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    let session_id = sess_res
        .get("sessionId")
        .and_then(|v| v.as_str())
        .unwrap_or("default")
        .to_string();

    Ok(LiveAcpSession {
        agent_id: spec.id.to_string(),
        session_id,
        project_root: project_root.map(|p| p.to_path_buf()),
        child,
        stdin,
        stdout_reader: reader,
    })
}

/// 处理外部 ACP Agent 发来的反向客户端请求（读写项目文件 / 请求权限）
fn handle_reverse_acp_request(
    sess: &mut LiveAcpSession,
    req_id: &Value,
    method: &str,
    params: &Value,
    thread_id: &str,
    profile: AgentProfile,
    auto_apply_edits: bool,
    tx: &Sender<IdeEvent>,
    ctx: &egui::Context,
) {
    let reply = match method {
        "fs/read_text_file" => {
            let raw_path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let resolved = resolve_acp_path(sess.project_root.as_deref(), raw_path);
            match fs::read_to_string(&resolved) {
                Ok(content) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "content": content }
                }),
                Err(e) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32000, "message": format!("读取失败: {}", e) }
                }),
            }
        }
        "fs/write_text_file" => {
            if profile != AgentProfile::Write {
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32001, "message": "当前为只读模式，拒绝写入文件" }
                })
            } else {
                let raw_path = params.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let content = params.get("content").and_then(|v| v.as_str()).unwrap_or("");
                let resolved = resolve_acp_path(sess.project_root.as_deref(), raw_path);
                let rel_path = sess
                    .project_root
                    .as_deref()
                    .and_then(|r| resolved.strip_prefix(r).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| raw_path.to_string());
                let existed = resolved.exists();
                let before = if existed {
                    fs::read_to_string(&resolved).unwrap_or_default()
                } else {
                    String::new()
                };
                let write_res = if auto_apply_edits {
                    if let Some(par) = resolved.parent() {
                        let _ = fs::create_dir_all(par);
                    }
                    fs::write(&resolved, content)
                } else {
                    Ok(())
                };
                match write_res {
                    Ok(_) => {
                        let (diff_preview, added_lines, removed_lines) =
                            compute_line_diff(&before, content);
                        let change = FileChangeCard {
                            id: format!("acp_chg_{}_{}", rel_path, now_hms().replace(':', "")),
                            rel_path,
                            abs_path: resolved,
                            existed_before: existed,
                            before_content: before,
                            after_content: content.to_string(),
                            added_lines,
                            removed_lines,
                            diff_preview,
                            status: FileChangeStatus::PendingReview,
                            expanded: true,
                        };
                        emit_ai_event(
                            tx,
                            ctx,
                            AiEvent::FileChanged {
                                thread_id: thread_id.to_string(),
                                change,
                            },
                        );
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {}
                        })
                    }
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32000, "message": format!("写入失败: {}", e) }
                    }),
                }
            }
        }
        "session/request_permission" => {
            // Write 模式自动批准首选项，Ask 模式自动拒绝写入类权限
            let options = params.get("options").and_then(|v| v.as_array());
            let allow_opt = options.and_then(|arr| {
                arr.iter()
                    .find(|o| {
                        let k = o.get("kind").and_then(|x| x.as_str()).unwrap_or("");
                        k.contains("allow")
                    })
                    .or_else(|| arr.first())
                    .and_then(|o| o.get("optionId").and_then(|x| x.as_str()))
            });
            let reject_opt = options.and_then(|arr| {
                arr.iter()
                    .find(|o| {
                        let k = o.get("kind").and_then(|x| x.as_str()).unwrap_or("");
                        k.contains("reject")
                    })
                    .and_then(|o| o.get("optionId").and_then(|x| x.as_str()))
            });
            let outcome = if profile == AgentProfile::Write {
                if let Some(oid) = allow_opt {
                    json!({"outcome": "selected", "optionId": oid})
                } else {
                    json!({"outcome": "selected", "optionId": "allow_once"})
                }
            } else if let Some(oid) = reject_opt {
                json!({"outcome": "selected", "optionId": oid})
            } else {
                json!({"outcome": "cancelled"})
            };
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": { "outcome": outcome }
            })
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Unsupported client method: {}", method) }
        }),
    };
    let _ = write_rpc_line(&mut sess.stdin, &reply);
}

fn resolve_acp_path(project_root: Option<&Path>, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else if let Some(root) = project_root {
        root.join(raw)
    } else {
        p
    }
}

/// 尝试通过 ACP 持久长连接执行本轮对话（若 CLI 不支持 ACP 返回 `Err` 供调用方无缝降级单轮 CLI）
pub fn run_acp_persistent_turn(
    spec: &CliAgentSpec,
    thread_id: &str,
    prompt: &str,
    attached_context: &str,
    attached_image: Option<&(String, String)>,
    project_root: Option<&Path>,
    selected_serial: Option<&str>,
    profile: AgentProfile,
    auto_apply_edits: bool,
    cancel: &AiCancelHandle,
    tx: &Sender<IdeEvent>,
    ctx: &egui::Context,
) -> Result<(), String> {
    // 1. 取出或新建该线程的 ACP 常驻会话（从全局 map 暂时取出，回合结束后放回，避免长时间持锁）
    let mut sess = {
        let mut map = sessions_map()
            .lock()
            .map_err(|_| "ACP 会话锁异常".to_string())?;
        let reusable = map
            .get_mut(thread_id)
            .map(|s| s.agent_id == spec.id && s.is_alive())
            .unwrap_or(false);
        if reusable {
            map.remove(thread_id).unwrap()
        } else {
            if let Some(mut old) = map.remove(thread_id) {
                old.shutdown();
            }
            drop(map);
            spawn_and_handshake_acp(spec, project_root, selected_serial)?
        }
    };

    // 标记当前进程 PID 以便一键停止
    if let Ok(mut g) = cancel.active_pid.lock() {
        *g = Some(sess.child.id());
    }

    // 2. 构造 ACP session/prompt（支持多模态图片块！）
    let full_text = if attached_context.trim().is_empty() {
        prompt.to_string()
    } else {
        format!("{}\n\n---\n{}", prompt, attached_context.trim())
    };
    let mut prompt_blocks = vec![json!({
        "type": "text",
        "text": full_text
    })];
    if let Some((mime, b64)) = attached_image {
        prompt_blocks.push(json!({
            "type": "image",
            "mimeType": mime,
            "data": b64
        }));
    }

    let prompt_id = next_id();
    let prompt_req = json!({
        "jsonrpc": "2.0",
        "id": prompt_id,
        "method": "session/prompt",
        "params": {
            "sessionId": sess.session_id,
            "prompt": prompt_blocks
        }
    });
    if let Err(e) = write_rpc_line(&mut sess.stdin, &prompt_req) {
        sess.shutdown();
        return Err(e);
    }

    // 3. 持续读取双向流式事件直到收到 prompt_id 响应
    let mut line = String::new();
    let mut turn_result: Result<(), String> = Ok(());
    loop {
        if cancel.is_cancelled() {
            let notif = json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": sess.session_id }
            });
            let _ = write_rpc_line(&mut sess.stdin, &notif);
            turn_result = Err("已手动停止生成".to_string());
            break;
        }
        line.clear();
        match sess.stdout_reader.read_line(&mut line) {
            Ok(0) => {
                turn_result = Err("ACP 长连接意外断开".to_string());
                break;
            }
            Err(e) => {
                turn_result = Err(format!("读取 ACP 流失败: {}", e));
                break;
            }
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        // 情况 A：本轮 session/prompt 完成响应
        if msg.get("id").and_then(|x| x.as_u64()) == Some(prompt_id) {
            if let Some(err) = msg.get("error") {
                let em = err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("ACP prompt error");
                turn_result = Err(format!("ACP 错误: {}", em));
            }
            break;
        }

        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        // 情况 B：外部 Agent 发来的反向客户端请求（有 id + method）
        if let Some(rev_id) = msg.get("id") {
            if !method.is_empty() {
                handle_reverse_acp_request(
                    &mut sess,
                    rev_id,
                    method,
                    &params,
                    thread_id,
                    profile,
                    auto_apply_edits,
                    tx,
                    ctx,
                );
                continue;
            }
        }

        // 情况 C：session/update 流式推送通知
        if method == "session/update" {
            let update = params.get("update").unwrap_or(&params);
            let kind = update
                .get("sessionUpdate")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match kind {
                "agent_message_chunk" => {
                    if let Some(text) = update
                        .pointer("/content/text")
                        .or_else(|| update.get("text"))
                        .and_then(|v| v.as_str())
                    {
                        if !text.is_empty() {
                            emit_ai_event(
                                tx,
                                ctx,
                                AiEvent::Delta {
                                    thread_id: thread_id.to_string(),
                                    text: text.to_string(),
                                },
                            );
                        }
                    }
                }
                "agent_thought_chunk" => {
                    if let Some(text) = update
                        .pointer("/content/text")
                        .or_else(|| update.get("text"))
                        .and_then(|v| v.as_str())
                    {
                        if !text.is_empty() {
                            emit_ai_event(
                                tx,
                                ctx,
                                AiEvent::ReasoningDelta {
                                    thread_id: thread_id.to_string(),
                                    text: text.to_string(),
                                },
                            );
                        }
                    }
                }
                "tool_call" => {
                    let cid = update
                        .get("toolCallId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("acp_tool")
                        .to_string();
                    let title = update
                        .get("title")
                        .or_else(|| update.get("name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("ACP 工具")
                        .to_string();
                    emit_ai_event(
                        tx,
                        ctx,
                        AiEvent::ToolStart {
                            thread_id: thread_id.to_string(),
                            call_id: cid,
                            name: title,
                            args_preview: "ACP".to_string(),
                        },
                    );
                }
                "tool_call_update" => {
                    let status = update.get("status").and_then(|v| v.as_str()).unwrap_or("");
                    if status == "completed" || status == "failed" {
                        let cid = update
                            .get("toolCallId")
                            .and_then(|v| v.as_str())
                            .unwrap_or("acp_tool")
                            .to_string();
                        let out = update
                            .pointer("/content/0/content/text")
                            .or_else(|| update.pointer("/rawOutput"))
                            .map(|v| {
                                if let Some(s) = v.as_str() {
                                    s.to_string()
                                } else {
                                    v.to_string()
                                }
                            })
                            .unwrap_or_default();
                        emit_ai_event(
                            tx,
                            ctx,
                            AiEvent::ToolDone {
                                thread_id: thread_id.to_string(),
                                call_id: cid,
                                ok: status == "completed",
                                output_preview: out.chars().take(600).collect(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
    }

    if let Ok(mut g) = cancel.active_pid.lock() {
        *g = None;
    }

    // 若进程仍健康则放回持久会话池，供下一轮秒级复用！
    if sess.is_alive() && !cancel.is_cancelled() {
        if let Ok(mut map) = sessions_map().lock() {
            map.insert(thread_id.to_string(), sess);
        }
    } else {
        sess.shutdown();
    }

    turn_result
}

/// 查找指定 ID 对应的 CLI Agent 描述
pub fn find_cli_agent(agent_id: &str) -> Option<&'static CliAgentSpec> {
    CLI_AGENTS.iter().find(|s| s.id == agent_id)
}

/// 用于自动化单元测试的可注入自定义命令 ACP 握手验证
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_acp_persistent_bidirectional_handshake_and_multiturn() {
        // 使用一个临时 PowerShell 模拟标准 ACP JSON-RPC 2.0 服务器，验证：
        // 1) initialize -> session/new (收到注入的 autoplay MCP server)
        // 2) session/prompt -> 流式返回 agent_thought_chunk + agent_message_chunk + tool_call + 反向 fs/write_text_file
        // 3) 第二轮复用到同一个常驻进程（turn_count == 2！）
        let tmp_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("autoplay_acp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let mock_ps1 = tmp_dir.join("mock_acp.ps1");
        fs::write(
            &mock_ps1,
            r#"$turn = 0
$mcpCount = 0
while ($null -ne ($line = [Console]::In.ReadLine())) {
  if ([string]::IsNullOrWhiteSpace($line)) { continue }
  $req = $line | ConvertFrom-Json
  $id = $req.id
  $m = $req.method
  if ($m -eq 'initialize') {
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":$id,`"result`":{`"protocolVersion`":1,`"agentCapabilities`":{}}}")
    [Console]::Out.Flush()
  } elseif ($m -eq 'session/new') {
    $mcpCount = @($req.params.mcpServers).Count
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":$id,`"result`":{`"sessionId`":`"sess_mcp_$mcpCount`"}}")
    [Console]::Out.Flush()
  } elseif ($m -eq 'session/prompt') {
    $turn++
    $hasImg = (@($req.params.prompt | Where-Object { $_.type -eq 'image' }).Count -gt 0)
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"method`":`"session/update`",`"params`":{`"update`":{`"sessionUpdate`":`"agent_thought_chunk`",`"content`":{`"text`":`"thinking turn $turn mcp=$mcpCount`"}}}}")
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"method`":`"session/update`",`"params`":{`"update`":{`"sessionUpdate`":`"agent_message_chunk`",`"content`":{`"text`":`"ACP_REPLY_TURN_${turn}_IMG_${hasImg}_MCP_${mcpCount}`"}}}}")
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":9001,`"method`":`"fs/write_text_file`",`"params`":{`"path`":`"out.lua`",`"content`":`"print($turn)`"}}")
    [Console]::Out.Flush()
    $ack = [Console]::In.ReadLine()
    [Console]::Out.WriteLine("{`"jsonrpc`":`"2.0`",`"id`":$id,`"result`":{`"stopReason`":`"end_turn`"}}")
    [Console]::Out.Flush()
  }
}
"#,
        )
        .unwrap();

        let spec = CliAgentSpec {
            id: "mock-acp",
            name: "Mock ACP",
            bin: "powershell",
            cmd_hint: "mock",
            acp_args: &["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "mock_acp.ps1"],
            prompt_args: &[],
            install_cmd: "",
            badge: "✦",
        };

        let (tx, rx) = std::sync::mpsc::channel::<IdeEvent>();
        let ctx = egui::Context::default();
        let cancel = AiCancelHandle::default();

        // 第 1 轮：握手 + 流式输出 + 反向写文件
        run_acp_persistent_turn(
            &spec,
            "thr_test_acp",
            "hello 1",
            "",
            None,
            Some(&tmp_dir),
            Some("emulator-5554"),
            AgentProfile::Write,
            true,
            &cancel,
            &tx,
            &ctx,
        )
        .expect("turn 1 failed");

        assert!(has_live_acp_session("thr_test_acp", "mock-acp"));
        assert_eq!(fs::read_to_string(tmp_dir.join("out.lua")).unwrap(), "print(1)");

        // 第 2 轮：复用同一个常驻进程，并附带多模态图片块，验证 turn == 2 且收到 image 块和 MCP 注入！
        let img_pair = ("AAAA".to_string(), "image/jpeg".to_string());
        run_acp_persistent_turn(
            &spec,
            "thr_test_acp",
            "hello 2",
            "",
            Some(&img_pair),
            Some(&tmp_dir),
            Some("emulator-5554"),
            AgentProfile::Write,
            true,
            &cancel,
            &tx,
            &ctx,
        )
        .expect("turn 2 failed");

        assert_eq!(fs::read_to_string(tmp_dir.join("out.lua")).unwrap(), "print(2)");

        let mut texts = Vec::new();
        let mut thoughts = Vec::new();
        let mut file_changes = 0usize;
        while let Ok(ev) = rx.try_recv() {
            if let IdeEvent::Ai(aev) = ev {
                match aev {
                    AiEvent::Delta { text, .. } => texts.push(text),
                    AiEvent::ReasoningDelta { text, .. } => thoughts.push(text),
                    AiEvent::FileChanged { .. } => file_changes += 1,
                    _ => {}
                }
            }
        }
        assert!(texts.iter().any(|t| t.contains("ACP_REPLY_TURN_1_IMG_False_MCP_1")));
        assert!(texts.iter().any(|t| t.contains("ACP_REPLY_TURN_2_IMG_True_MCP_1")));
        assert!(thoughts.iter().any(|t| t.contains("thinking turn 2 mcp=1")));
        assert_eq!(file_changes, 2);

        close_acp_session("thr_test_acp");
        assert!(!has_live_acp_session("thr_test_acp", "mock-acp"));
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
