use crate::core::acp_client;
use crate::core::ai_agent::{
    self, AgentProfile, AiCancelHandle, AiConfig, AiEvent, AiModelEntry, AiProtocol, AiThread,
    ChatMessage, ChatRole, DiffLineKind, FileChangeCard, FileChangeStatus, ToolCallRecord,
    ToolRunStatus, CLI_AGENTS, PROVIDER_PRESETS,
};
use crate::core::mcp::{
    self, ExternalMcpServerConfig, ExternalServerProbeResult, McpExportFormat, McpToolSpec,
};
use crate::core::state::now_hms;
use crate::ui::icons::{icon_button, paint_icon, Icon};
use crate::ui::lua_highlight::{highlight_lua_with_line_height, highlight_xml_with_line_height};
use crate::ui::theme::{
    rgba, ACCENT_ICE, ACCENT_LILAC, BG_ELEVATED, BG_SIDEBAR, BG_STAGE, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_CARD, GLASS_HOVER, HAIRLINE, STATUS_AMBER, STATUS_GREEN, STATUS_RED, TEXT_BRIGHT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontId, Key, Margin, Order, Pos2, Rect, RichText,
    Sense, Shadow, Stroke, TextureHandle, Vec2,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

// Zed 现代深海岩板微光色阶（与全局 Ocean-Slate 主题无缝统一）
const COMPOSER_BG: Color32 = BG_ELEVATED;
const POPOVER_BG: Color32 = Color32::from_rgb(18, 27, 38);
const POPOVER_SEL: Color32 = Color32::from_rgb(28, 72, 108);
const POPOVER_BORDER: Color32 = rgba(150, 208, 255, 42);
const COMPOSER_BORDER: Color32 = rgba(160, 210, 255, 30);
const COMPOSER_BORDER_FOCUS: Color32 = rgba(96, 192, 255, 130);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiSubView {
    Chat,
    History,
    Mcp,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerPopover {
    None,
    AgentPicker,
    ModePicker,
    AddContext,
}

#[derive(Debug, Clone)]
pub enum AiPanelAction {
    None,
    ClosePanel,
    SendPrompt {
        prompt: String,
        attach_active_file: bool,
        attach_project_tree: bool,
        attach_rc_resources: bool,
        attach_device_nodes: bool,
        attach_screen_image: bool,
    },
    StopGeneration,
    TestConnection(AiModelEntry),
    ProbeMcpServer(ExternalMcpServerConfig),
    RefreshCliAgents,
    InsertCode(String),
    ReplaceActiveFile(String),
    OpenFile(PathBuf),
    KeepFileChange {
        msg_idx: usize,
        chg_idx: usize,
    },
    RejectFileChange {
        msg_idx: usize,
        chg_idx: usize,
    },
    KeepAllChanges,
    RejectAllChanges,
}

pub struct AiAssistantState {
    pub config: AiConfig,
    pub threads: Vec<AiThread>,
    pub active_thread_idx: usize,
    pub sub_view: AiSubView,

    // 现代 Zed Composer 状态
    pub input_text: String,
    pub attach_active_file: bool,
    pub attach_project_tree: bool,
    pub attach_rc_resources: bool,
    pub attach_device_nodes: bool,
    pub attach_screen_image: bool,
    /// 运行期消息视觉缩略图缓存: (thread_id, msg_idx) -> [(caption, texture)]
    msg_thumbnails: HashMap<(String, usize), Vec<(String, TextureHandle)>>,
    popover: ComposerPopover,
    agent_btn_rect: Option<Rect>,
    mode_btn_rect: Option<Rect>,
    plus_btn_rect: Option<Rect>,
    composer_rect: Option<Rect>,
    inline_notice: Option<String>,

    // 本机已检测到的外部 CLI Agent ID 集合
    pub installed_cli_agents: HashSet<String>,

    // 流式生成状态
    pub streaming: bool,
    pub cancel_handle: AiCancelHandle,
    pub last_error: Option<String>,
    pub auto_scroll_bottom: bool,

    // 设置页状态
    pub show_api_key_plain: bool,
    pub test_status: Option<Result<String, String>>,
    pub testing_connection: bool,
    pub editing_model_idx: usize,

    // MCP 客户端状态
    pub mcp_probe_cache: HashMap<String, ExternalServerProbeResult>,
    pub mcp_probing_id: Option<String>,
    pub new_mcp_name: String,
    pub new_mcp_cmd: String,
    pub new_mcp_args: String,
    pub mcp_copied_tip: Option<String>,
    pub mcp_export_format: McpExportFormat,
    pub mcp_show_tool_catalog: bool,
    pub mcp_tool_filter: String,
}

impl Default for AiAssistantState {
    fn default() -> Self {
        let config = ai_agent::load_ai_config();
        let mut threads = ai_agent::load_ai_threads();
        if threads.is_empty() {
            threads.push(AiThread::new(config.default_profile));
        }
        let editing_model_idx = config
            .models
            .iter()
            .position(|m| m.id == config.active_model_id)
            .unwrap_or(0);
        Self {
            config,
            threads,
            active_thread_idx: 0,
            sub_view: AiSubView::Chat,
            input_text: String::new(),
            attach_active_file: false,
            attach_project_tree: false,
            attach_rc_resources: false,
            attach_device_nodes: false,
            attach_screen_image: false,
            msg_thumbnails: HashMap::new(),
            popover: ComposerPopover::None,
            agent_btn_rect: None,
            mode_btn_rect: None,
            plus_btn_rect: None,
            composer_rect: None,
            inline_notice: None,
            installed_cli_agents: HashSet::new(),
            streaming: false,
            cancel_handle: AiCancelHandle::default(),
            last_error: None,
            auto_scroll_bottom: false,
            show_api_key_plain: false,
            test_status: None,
            testing_connection: false,
            editing_model_idx,
            mcp_probe_cache: HashMap::new(),
            mcp_probing_id: None,
            new_mcp_name: String::new(),
            new_mcp_cmd: "npx".to_string(),
            new_mcp_args: "-y @modelcontextprotocol/server-filesystem .".to_string(),
            mcp_copied_tip: None,
            mcp_export_format: McpExportFormat::CursorClaude,
            mcp_show_tool_catalog: false,
            mcp_tool_filter: String::new(),
        }
    }
}

impl AiAssistantState {
    pub fn active_thread(&self) -> &AiThread {
        self.threads
            .get(self.active_thread_idx)
            .unwrap_or(&self.threads[0])
    }

    pub fn active_thread_mut(&mut self) -> &mut AiThread {
        if self.active_thread_idx >= self.threads.len() {
            self.active_thread_idx = 0;
        }
        &mut self.threads[self.active_thread_idx]
    }

    pub fn new_thread(&mut self) {
        let old_id = self.active_thread().id.clone();
        acp_client::close_acp_session(&old_id);
        if self.streaming {
            self.cancel_handle.cancel();
            self.streaming = false;
        }
        let t = AiThread::new(self.config.default_profile);
        self.threads.insert(0, t);
        self.active_thread_idx = 0;
        self.sub_view = AiSubView::Chat;
        self.popover = ComposerPopover::None;
        self.last_error = None;
        ai_agent::save_ai_threads(&self.threads);
    }

    pub fn new_thread_from_summary(&mut self) {
        let old = self.active_thread().clone();
        let mut summary = format!("（继承自上一对话「{}」的上下文摘要）\n", old.title);
        for m in old.messages.iter().rev().take(6).rev() {
            let role = match m.role {
                ChatRole::User => "用户",
                ChatRole::Assistant => "助手",
            };
            let snippet: String = m.text.trim().chars().take(180).collect();
            if !snippet.is_empty() {
                summary.push_str(&format!("- {}: {}\n", role, snippet.replace('\n', " ")));
            }
            for ch in &m.file_changes {
                summary.push_str(&format!(
                    "  [文件变更] {} (+{} / -{})\n",
                    ch.rel_path, ch.added_lines, ch.removed_lines
                ));
            }
        }
        self.new_thread();
        let thr = self.active_thread_mut();
        thr.title = format!("续·{}", old.title.chars().take(14).collect::<String>());
        thr.messages.push(ChatMessage {
            role: ChatRole::Assistant,
            text: summary,
            reasoning: String::new(),
            reasoning_expanded: false,
            context_tags: vec!["摘要继承".to_string()],
            tool_calls: Vec::new(),
            file_changes: Vec::new(),
            timestamp: now_hms(),
        });
        ai_agent::save_ai_threads(&self.threads);
    }

    pub fn handle_event(&mut self, ctx: &egui::Context, ev: AiEvent) -> Option<PathBuf> {
        let mut touched_file_to_reload: Option<PathBuf> = None;
        match ev {
            AiEvent::ConnectionTestResult(res) => {
                self.testing_connection = false;
                self.test_status = Some(res);
            }
            AiEvent::McpProbeResult(res) => {
                if self.mcp_probing_id.as_deref() == Some(res.server_id.as_str()) {
                    self.mcp_probing_id = None;
                }
                self.mcp_probe_cache.insert(res.server_id.clone(), res);
            }
            AiEvent::CliAgentsDetected(list) => {
                self.installed_cli_agents = list.into_iter().collect();
            }
            AiEvent::ImagePreview {
                thread_id,
                jpeg_bytes,
                caption,
            } => {
                if let Some(thr) = self.threads.iter().find(|t| t.id == thread_id) {
                    if !thr.messages.is_empty() {
                        let msg_idx = thr.messages.len() - 1;
                        if let Ok(img) = image::load_from_memory(&jpeg_bytes) {
                            let rgba = img.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            let color_img =
                                ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                            let entry = self
                                .msg_thumbnails
                                .entry((thread_id.clone(), msg_idx))
                                .or_default();
                            let tex_name =
                                format!("ai_vis_{}_{}_{}", thread_id, msg_idx, entry.len());
                            let tex = ctx.load_texture(
                                tex_name,
                                color_img,
                                egui::TextureOptions::LINEAR,
                            );
                            entry.push((caption, tex));
                            self.auto_scroll_bottom = true;
                        }
                    }
                }
            }
            AiEvent::Delta { thread_id, text } => {
                if let Some(thr) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    if let Some(last) = thr.messages.last_mut() {
                        if last.role == ChatRole::Assistant {
                            last.text.push_str(&text);
                        }
                    }
                    self.auto_scroll_bottom = true;
                }
            }
            AiEvent::ReasoningDelta { thread_id, text } => {
                if let Some(thr) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    if let Some(last) = thr.messages.last_mut() {
                        if last.role == ChatRole::Assistant {
                            last.reasoning.push_str(&text);
                        }
                    }
                    self.auto_scroll_bottom = true;
                }
            }
            AiEvent::ToolStart {
                thread_id,
                call_id,
                name,
                args_preview,
            } => {
                if let Some(thr) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    if let Some(last) = thr.messages.last_mut() {
                        if last.role == ChatRole::Assistant {
                            last.tool_calls.push(ToolCallRecord {
                                id: call_id,
                                name,
                                args_preview,
                                status: ToolRunStatus::Running,
                                output_preview: String::new(),
                                expanded: false,
                            });
                        }
                    }
                    self.auto_scroll_bottom = true;
                }
            }
            AiEvent::ToolDone {
                thread_id,
                call_id,
                ok,
                output_preview,
            } => {
                if let Some(thr) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    if let Some(last) = thr.messages.last_mut() {
                        if let Some(tc) = last.tool_calls.iter_mut().rev().find(|c| c.id == call_id)
                        {
                            tc.status = if ok {
                                ToolRunStatus::Success
                            } else {
                                ToolRunStatus::Error
                            };
                            tc.output_preview = output_preview;
                        }
                    }
                }
            }
            AiEvent::FileChanged { thread_id, change } => {
                if self.config.auto_apply_edits {
                    touched_file_to_reload = Some(change.abs_path.clone());
                }
                if let Some(thr) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    if let Some(last) = thr.messages.last_mut() {
                        if last.role == ChatRole::Assistant {
                            last.file_changes.push(change);
                        }
                    }
                    self.auto_scroll_bottom = true;
                }
            }
            AiEvent::Finished { thread_id, error } => {
                self.streaming = false;
                if let Some(err) = error {
                    self.last_error = Some(err);
                } else {
                    self.last_error = None;
                }
                if let Some(thr) = self.threads.iter_mut().find(|t| t.id == thread_id) {
                    thr.updated_at = now_hms();
                }
                ai_agent::save_ai_threads(&self.threads);
            }
        }
        touched_file_to_reload
    }

    pub fn pending_changes_count(&self) -> usize {
        self.active_thread()
            .messages
            .iter()
            .flat_map(|m| m.file_changes.iter())
            .filter(|c| c.status == FileChangeStatus::PendingReview)
            .count()
    }

    pub fn active_external_tools(&self) -> Vec<McpToolSpec> {
        let mut out = Vec::new();
        for srv in &self.config.mcp_servers {
            if !srv.enabled {
                continue;
            }
            if let Some(probe) = self.mcp_probe_cache.get(&srv.id) {
                if probe.ok {
                    out.extend(probe.tools.iter().cloned());
                }
            }
        }
        out
    }

    pub fn active_mcp_tool_count(&self) -> usize {
        let allow_writes = self.active_thread().profile == AgentProfile::Write;
        let builtin = mcp::builtin_tool_specs(&self.config.mcp_groups, allow_writes).len();
        builtin + self.active_external_tools().len()
    }

    fn active_agent_display(&self) -> (&'static str, String) {
        if self.config.active_agent_id == "autoplay-builtin" {
            let model = self
                .config
                .active_model()
                .map(|m| m.label.clone())
                .unwrap_or_else(|| "AutoPlay".to_string());
            ("✦", model)
        } else if let Some(spec) = CLI_AGENTS
            .iter()
            .find(|s| s.id == self.config.active_agent_id)
        {
            (spec.badge, spec.name.to_string())
        } else {
            ("✦", "AutoPlay".to_string())
        }
    }

    fn profile_short_zh(p: AgentProfile) -> &'static str {
        match p {
            AgentProfile::Write => "默认",
            AgentProfile::Ask => "只读",
            AgentProfile::Minimal => "纯对话",
        }
    }

    // ==================== 顶层面板入口（现代 Zed Agent Panel） ====================

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        active_file_name: Option<&str>,
        project_root: Option<&Path>,
        has_project: bool,
        has_device: bool,
    ) -> AiPanelAction {
        let mut action = AiPanelAction::None;

        // 按 Esc 关闭所有浮层菜单
        if self.popover != ComposerPopover::None && ui.input(|i| i.key_pressed(Key::Escape)) {
            self.popover = ComposerPopover::None;
        }

        // 1. 极简顶部 Header (36px)
        self.show_header(ui, &mut action);

        let sep = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        // 2. 子视图分发：Settings / Mcp / History / Chat
        match self.sub_view {
            AiSubView::Settings => {
                self.popover = ComposerPopover::None;
                self.show_settings_view(ui, &mut action);
                return action;
            }
            AiSubView::Mcp => {
                self.popover = ComposerPopover::None;
                self.show_mcp_view(ui, project_root, &mut action);
                return action;
            }
            AiSubView::History => {
                self.popover = ComposerPopover::None;
                self.show_history_view(ui);
                return action;
            }
            AiSubView::Chat => {}
        }

        let is_empty = self.active_thread().messages.is_empty();

        if is_empty {
            // ===== 仿 Zed 现代空态：居中的「让 agent 做点什么？」+ 悬浮极简输入框 =====
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
                .show_inside(ui, |ui| {
                    let avail = ui.available_size();
                    let top_pad = (avail.y * 0.25).clamp(42.0, 175.0);
                    ui.add_space(top_pad);

                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("让 agent 做点什么？")
                                .size(19.0)
                                .color(Color32::from_rgb(176, 184, 194)),
                        );
                    });

                    ui.add_space(18.0);

                    let side_pad = ((avail.x - 460.0).max(24.0) * 0.5).min(36.0);
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(side_pad as i8, 0))
                        .show(ui, |ui| {
                            self.show_modern_composer(
                                ui,
                                active_file_name,
                                has_project,
                                has_device,
                                &mut action,
                            );

                            // 极克制的单行状态提示（仅在未配 Key / 有提示 / 报错时安静呈现）
                            ui.add_space(10.0);
                            self.show_subtle_empty_footer(ui);
                        });
                });
        } else {
            // ===== 正常对话态：顶部流式消息 + 底部贴底极简 Composer =====
            egui::TopBottomPanel::bottom("zed_ai_composer_bottom")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
                .show_inside(ui, |ui| {
                    self.show_pending_review_bar(ui, &mut action);
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            self.show_modern_composer(
                                ui,
                                active_file_name,
                                has_project,
                                has_device,
                                &mut action,
                            );
                        });
                });

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
                .show_inside(ui, |ui| {
                    self.show_chat_feed(ui, &mut action);
                });
        }

        // 3. 悬浮弹出层（Agent 选择器 / 模式选择器 / + 上下文菜单 / @ 和 / 自动补全）
        self.show_floating_popovers(
            ui.ctx(),
            active_file_name,
            has_project,
            has_device,
            is_empty,
            &mut action,
        );

        action
    }

    // ==================== 极简顶部 Header ====================

    fn show_header(&mut self, ui: &mut egui::Ui, action: &mut AiPanelAction) {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(12, 0))
            .show(ui, |ui| {
                ui.set_height(36.0);
                ui.horizontal_centered(|ui| {
                    let (icon_r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    paint_icon(ui.painter(), icon_r, Icon::Sparkles, TEXT_SECONDARY);
                    ui.add_space(4.0);

                    let title = match self.sub_view {
                        AiSubView::Chat => {
                            if self.active_thread().messages.is_empty() {
                                "Agent".to_string()
                            } else {
                                self.active_thread().title.clone()
                            }
                        }
                        AiSubView::History => "历史对话".to_string(),
                        AiSubView::Mcp => "MCP 工具与服务".to_string(),
                        AiSubView::Settings => "模型与规则".to_string(),
                    };
                    let short_title: String = if title.chars().count() > 14 {
                        format!("{}…", title.chars().take(13).collect::<String>())
                    } else {
                        title
                    };
                    ui.label(
                        RichText::new(short_title)
                            .size(11.5)
                            .color(TEXT_PRIMARY),
                    );

                    if self.streaming {
                        ui.add_space(4.0);
                        let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot_r.center(), 2.8, STATUS_AMBER);
                    } else if self.config.active_agent_id != "autoplay-builtin"
                        && acp_client::has_live_acp_session(
                            &self.active_thread().id,
                            &self.config.active_agent_id,
                        )
                    {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("● ACP")
                                .size(9.5)
                                .color(STATUS_GREEN),
                        )
                        .on_hover_text("ACP 双向长连接活跃中（保留多轮上下文 + 已注入 AutoPlay 36 项 MCP 工具）");
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;

                        if icon_button(ui, Icon::Close, 24.0, false, "隐藏 AI 面板 (Ctrl+Shift+A)")
                            .clicked()
                        {
                            *action = AiPanelAction::ClosePanel;
                        }
                        if icon_button(
                            ui,
                            Icon::Settings,
                            24.0,
                            self.sub_view == AiSubView::Settings,
                            "模型与 API Key 设置",
                        )
                        .clicked()
                        {
                            self.sub_view = if self.sub_view == AiSubView::Settings {
                                AiSubView::Chat
                            } else {
                                AiSubView::Settings
                            };
                        }

                        // 克制的 MCP 小徽章（仅绿点 + 简洁文字）
                        let mcp_cnt = self.active_mcp_tool_count();
                        let mcp_active = self.sub_view == AiSubView::Mcp;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("● MCP {}", mcp_cnt))
                                        .size(9.8)
                                        .color(if mcp_active {
                                            TEXT_BRIGHT
                                        } else {
                                            TEXT_SECONDARY
                                        }),
                                )
                                .fill(if mcp_active {
                                    GLASS_ACTIVE
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(if mcp_active {
                                    Stroke::new(1.0_f32, GLASS_BORDER)
                                } else {
                                    Stroke::NONE
                                })
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .on_hover_text("管理 36 项 AutoPlay MCP 工具与外部 MCP Server")
                            .clicked()
                        {
                            self.sub_view = if mcp_active {
                                AiSubView::Chat
                            } else {
                                AiSubView::Mcp
                            };
                        }

                        if icon_button(
                            ui,
                            Icon::History,
                            24.0,
                            self.sub_view == AiSubView::History,
                            "历史会话记录",
                        )
                        .clicked()
                        {
                            self.sub_view = if self.sub_view == AiSubView::History {
                                AiSubView::Chat
                            } else {
                                AiSubView::History
                            };
                        }
                        if icon_button(ui, Icon::PlusFile, 24.0, false, "新建对话").clicked() {
                            self.new_thread();
                        }
                    });
                });
            });
    }

    // ==================== 空态底部极简轻提示 ====================

    fn show_subtle_empty_footer(&mut self, ui: &mut egui::Ui) {
        if let Some(err) = self.last_error.clone() {
            egui::Frame::NONE
                .fill(rgba(229, 88, 94, 20))
                .stroke(Stroke::new(1.0_f32, rgba(229, 88, 94, 80)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(err).size(11.0).color(STATUS_RED));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::new(RichText::new("✕").size(10.0).color(TEXT_MUTED)).frame(false)).clicked() {
                                self.last_error = None;
                            }
                        });
                    });
                });
            return;
        }

        if let Some(notice) = self.inline_notice.clone() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(notice).size(10.8).color(ACCENT_ICE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("✕").size(10.0).color(TEXT_MUTED))
                                .frame(false),
                        )
                        .clicked()
                    {
                        self.inline_notice = None;
                    }
                });
            });
            return;
        }

        let needs_key = self.config.active_agent_id == "autoplay-builtin"
            && self
                .config
                .active_model()
                .map(|m| {
                    m.api_key.trim().is_empty()
                        && !m.base_url.contains("127.0.0.1")
                        && !m.base_url.contains("localhost")
                })
                .unwrap_or(true);

        if needs_key {
            ui.vertical_centered(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("未配置 API Key · 点击配置模型，或左下角切换本地 CLI Agent ↗")
                                .size(10.8)
                                .color(TEXT_MUTED),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    self.sub_view = AiSubView::Settings;
                }
            });
        }
    }

    // ==================== 现代 Zed 悬浮 Composer 输入框 ====================

    fn show_modern_composer(
        &mut self,
        ui: &mut egui::Ui,
        active_file_name: Option<&str>,
        has_project: bool,
        has_device: bool,
        action: &mut AiPanelAction,
    ) {
        let input_id = ui.id().with("zed_modern_prompt_edit");
        let is_focused = ui.memory(|m| m.has_focus(input_id));
        let border_col = if is_focused {
            COMPOSER_BORDER_FOCUS
        } else {
            COMPOSER_BORDER
        };

        let box_resp = egui::Frame::NONE
            .fill(COMPOSER_BG)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                // 1. 仅当已附加了上下文时，在顶部显示精致小芯片（默认留白极简！）
                let any_ctx = (self.attach_active_file && active_file_name.is_some())
                    || (self.attach_project_tree && has_project)
                    || (self.attach_rc_resources && has_project)
                    || (self.attach_device_nodes && has_device)
                    || (self.attach_screen_image && has_device);
                if any_ctx {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                        if self.attach_active_file {
                            if let Some(fname) = active_file_name {
                                if removable_chip(ui, &format!("@{}", fname)) {
                                    self.attach_active_file = false;
                                }
                            }
                        }
                        if self.attach_project_tree && has_project && removable_chip(ui, "@项目目录")
                        {
                            self.attach_project_tree = false;
                        }
                        if self.attach_rc_resources && has_project && removable_chip(ui, "@资源.rc")
                        {
                            self.attach_rc_resources = false;
                        }
                        if self.attach_device_nodes && has_device && removable_chip(ui, "@设备节点")
                        {
                            self.attach_device_nodes = false;
                        }
                        if self.attach_screen_image && has_device && removable_chip(ui, "📷 @实时画面")
                        {
                            self.attach_screen_image = false;
                        }
                    });
                    ui.add_space(6.0);
                }

                // 2. 无框多行输入框（Enter 发送，Shift+Enter 换行）
                let enter_send = ui.input(|i| {
                    i.key_pressed(Key::Enter) && !i.modifiers.shift && !i.modifiers.ctrl
                });
                let te = ui.add(
                    egui::TextEdit::multiline(&mut self.input_text)
                        .id(input_id)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .frame(false)
                        .font(FontId::proportional(12.5))
                        .hint_text(
                            RichText::new("描述一个任务。@ 引用文件，/ 运行命令")
                                .size(12.2)
                                .color(Color32::from_rgb(108, 118, 128)),
                        ),
                );
                let trigger_send = te.has_focus()
                    && enter_send
                    && !self.streaming
                    && self.popover == ComposerPopover::None;
                if trigger_send {
                    if self.input_text.ends_with('\n') {
                        self.input_text.pop();
                    }
                    if self.input_text.ends_with('\r') {
                        self.input_text.pop();
                    }
                }

                ui.add_space(10.0);

                // 3. 底部极简控制栏（严格复刻 Zed：左侧 Agent 选择胶囊 + 模式下拉，右侧 + 与 ↑ 方块）
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // 左侧 1：Agent 选择胶囊（图标 + 名称 + ▾）
                    let (badge, agent_label) = self.active_agent_display();
                    let short_agent: String = if agent_label.chars().count() > 12 {
                        format!("{}…", agent_label.chars().take(11).collect::<String>())
                    } else {
                        agent_label
                    };
                    let agent_open = self.popover == ComposerPopover::AgentPicker;
                    let agent_btn = ui.add(
                        egui::Button::new(
                            RichText::new(format!("{}  {} ▾", badge, short_agent))
                                .size(11.0)
                                .color(TEXT_BRIGHT),
                        )
                        .fill(if agent_open {
                            rgba(255, 255, 255, 18)
                        } else {
                            rgba(255, 255, 255, 9)
                        })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if agent_open {
                                ACCENT_ICE
                            } else {
                                rgba(255, 255, 255, 20)
                            },
                        ))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(46.0, 24.0)),
                    );
                    self.agent_btn_rect = Some(agent_btn.rect);
                    if agent_btn.clicked() {
                        self.popover = if agent_open {
                            ComposerPopover::None
                        } else {
                            ComposerPopover::AgentPicker
                        };
                    }

                    // 左侧 2：无框模式下拉（默认 ▾ / 只读 ▾ / 纯对话 ▾）
                    let cur_prof = self.active_thread().profile;
                    let mode_open = self.popover == ComposerPopover::ModePicker;
                    let mode_btn = ui.add(
                        egui::Button::new(
                            RichText::new(format!("{} ▾", Self::profile_short_zh(cur_prof)))
                                .size(11.2)
                                .color(if mode_open { TEXT_BRIGHT } else { TEXT_SECONDARY }),
                        )
                        .fill(if mode_open {
                            rgba(255, 255, 255, 10)
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(5))
                        .min_size(Vec2::new(42.0, 24.0)),
                    );
                    self.mode_btn_rect = Some(mode_btn.rect);
                    if mode_btn.clicked() {
                        self.popover = if mode_open {
                            ComposerPopover::None
                        } else {
                            ComposerPopover::ModePicker
                        };
                    }

                    // 右侧：+（附加引用/快捷任务）与 ↑（发送 / ■ 停止）
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        if self.streaming {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("■").size(11.0).color(Color32::WHITE),
                                    )
                                    .fill(rgba(210, 64, 70, 225))
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new(26.0, 24.0)),
                                )
                                .on_hover_text("停止生成")
                                .clicked()
                            {
                                *action = AiPanelAction::StopGeneration;
                            }
                        } else {
                            let can_send = !self.input_text.trim().is_empty();
                            let send_btn = ui
                                .add_enabled(
                                    can_send,
                                    egui::Button::new(
                                        RichText::new("↑").size(12.5).strong().color(if can_send {
                                            Color32::from_rgb(14, 18, 24)
                                        } else {
                                            TEXT_MUTED
                                        }),
                                    )
                                    .fill(if can_send {
                                        ACCENT_ICE
                                    } else {
                                        rgba(255, 255, 255, 6)
                                    })
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if can_send {
                                            ACCENT_ICE
                                        } else {
                                            rgba(255, 255, 255, 18)
                                        },
                                    ))
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(Vec2::new(26.0, 24.0)),
                                )
                                .on_hover_text("发送 (Enter)");

                            if (send_btn.clicked() || trigger_send) && can_send {
                                let raw = std::mem::take(&mut self.input_text);
                                let trimmed = raw.trim();
                                // 支持内置斜杠命令
                                if !self.try_handle_slash_command(trimmed, action) {
                                    *action = AiPanelAction::SendPrompt {
                                        prompt: trimmed.to_string(),
                                        attach_active_file: self.attach_active_file,
                                        attach_project_tree: self.attach_project_tree,
                                        attach_rc_resources: self.attach_rc_resources,
                                        attach_device_nodes: self.attach_device_nodes,
                                        attach_screen_image: self.attach_screen_image,
                                    };
                                }
                            }
                        }

                        let plus_open = self.popover == ComposerPopover::AddContext;
                        let plus_btn = ui
                            .add(
                                egui::Button::new(
                                    RichText::new("+").size(14.5).color(if plus_open {
                                        TEXT_BRIGHT
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                                )
                                .fill(if plus_open {
                                    rgba(255, 255, 255, 14)
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(24.0, 24.0)),
                            )
                            .on_hover_text("引用文件 / 设备节点 / 快捷指令");
                        self.plus_btn_rect = Some(plus_btn.rect);
                        if plus_btn.clicked() {
                            self.popover = if plus_open {
                                ComposerPopover::None
                            } else {
                                ComposerPopover::AddContext
                            };
                        }
                    });
                });
            });
        self.composer_rect = Some(box_resp.response.rect);
    }

    fn try_handle_slash_command(&mut self, cmd: &str, _action: &mut AiPanelAction) -> bool {
        match cmd {
            "/mcp" => {
                self.sub_view = AiSubView::Mcp;
                true
            }
            "/设置" | "/settings" => {
                self.sub_view = AiSubView::Settings;
                true
            }
            "/历史" | "/history" => {
                self.sub_view = AiSubView::History;
                true
            }
            "/清空" | "/new" => {
                self.new_thread();
                true
            }
            "/摘要" | "/summary" => {
                if !self.active_thread().messages.is_empty() {
                    self.new_thread_from_summary();
                }
                true
            }
            _ => false,
        }
    }

    // ==================== 仿 Zed 悬浮弹出菜单（Agent 选择器 / 模式 / + / @ / /） ====================

    fn show_floating_popovers(
        &mut self,
        ctx: &egui::Context,
        active_file_name: Option<&str>,
        has_project: bool,
        has_device: bool,
        is_empty: bool,
        action: &mut AiPanelAction,
    ) {
        // 自动检测输入末尾的 `@` 或开头 `/` 提示菜单（仅在没有手动打开其他弹窗时出现）
        if self.popover == ComposerPopover::None {
            if let Some(comp_r) = self.composer_rect {
                let show_at = self.input_text.ends_with('@');
                let show_slash = self.input_text.starts_with('/') && !self.input_text.contains(' ') && self.input_text.len() <= 10;
                if show_at || show_slash {
                    let pop_w = comp_r.width().min(280.0);
                    let pop_h = 158.0;
                    let y = if is_empty {
                        comp_r.bottom() + 6.0
                    } else {
                        (comp_r.top() - pop_h - 6.0).max(40.0)
                    };
                    egui::Area::new(egui::Id::new("zed_inline_trigger_popup"))
                        .order(Order::Foreground)
                        .fixed_pos(Pos2::new(comp_r.left(), y))
                        .show(ctx, |ui| {
                            popover_frame().show(ui, |ui| {
                                ui.set_width(pop_w);
                                if show_at {
                                    ui.label(
                                        RichText::new("引用上下文 (@)")
                                            .size(10.0)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(3.0);
                                    if let Some(fname) = active_file_name {
                                        if popover_row(
                                            ui,
                                            false,
                                            "📄",
                                            ACCENT_ICE,
                                            fname,
                                            "当前打开文件",
                                        ) {
                                            self.attach_active_file = true;
                                            self.input_text.pop();
                                        }
                                    }
                                    if has_project
                                        && popover_row(ui, false, "📁", TEXT_SECONDARY, "项目目录", "全部脚本/界面结构")
                                    {
                                        self.attach_project_tree = true;
                                        self.input_text.pop();
                                    }
                                    if has_project
                                        && popover_row(ui, false, "🎨", STATUS_AMBER, "资源.rc", "找色配置与模板图")
                                    {
                                        self.attach_rc_resources = true;
                                        self.input_text.pop();
                                    }
                                    if has_device
                                        && popover_row(ui, false, "📱", STATUS_GREEN, "设备节点", "真机/虚拟屏 UI 树")
                                    {
                                        self.attach_device_nodes = true;
                                        self.input_text.pop();
                                    }
                                    if has_device
                                        && popover_row(ui, false, "📷", ACCENT_LILAC, "实时画面", "视觉看屏 (Vision)")
                                    {
                                        self.attach_screen_image = true;
                                        self.input_text.pop();
                                    }
                                } else {
                                    ui.label(
                                        RichText::new("快捷命令 (/)")
                                            .size(10.0)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(3.0);
                                    for (cmd, desc, prompt_opt) in [
                                        ("/抓节点", "抓取真机/虚拟屏节点并写 uiacc 脚本", Some("请先调用 dump_ui_nodes 抓取当前设备实时 UI 节点树，然后帮我写出精确的 uiacc 自动化脚本。")),
                                        ("/找色", "读取 资源.rc 色点写多点找色脚本", Some("请读取当前项目 资源.rc 的找色配置，编写带循环找色和点击逻辑的脚本。")),
                                        ("/界面", "生成 界面.ui 静态 XML 与 Lua 回调", Some("帮我在 界面/界面.ui 设计一个现代配置界面，并在 脚本/main.lua 用 ui.load 绑定按钮回调。")),
                                        ("/排错", "真机运行当前脚本并读取日志修复错误", Some("请调用 run_project 在设备上试跑当前脚本，查看真实输出日志并修复所有报错。")),
                                        ("/mcp", "打开 MCP 工具与外部服务器面板", None),
                                        ("/设置", "打开模型与 API Key 设置", None),
                                    ] {
                                        if popover_row(ui, false, "/", ACCENT_ICE, cmd, desc) {
                                            if let Some(p) = prompt_opt {
                                                self.input_text = p.to_string();
                                            } else {
                                                self.input_text.clear();
                                                self.try_handle_slash_command(cmd, action);
                                            }
                                        }
                                    }
                                }
                            });
                        });
                }
            }
            return;
        }

        let screen_h = ctx.screen_rect().height();
        let screen_w = ctx.screen_rect().width();

        match self.popover {
            ComposerPopover::None => {}
            ComposerPopover::AgentPicker => {
                let Some(anchor) = self.agent_btn_rect else { return };
                let pop_w = 292.0;
                let pop_h = 336.0;
                let x = anchor.left().min(screen_w - pop_w - 10.0).max(8.0);
                let y = if anchor.bottom() + pop_h + 12.0 <= screen_h {
                    anchor.bottom() + 6.0
                } else {
                    (anchor.top() - pop_h - 6.0).max(40.0)
                };

                let area_resp = egui::Area::new(egui::Id::new("zed_agent_picker_popover"))
                    .order(Order::Foreground)
                    .fixed_pos(Pos2::new(x, y))
                    .show(ctx, |ui| {
                        popover_frame().show(ui, |ui| {
                            ui.set_width(pop_w);
                            egui::ScrollArea::vertical()
                                .id_salt("zed_agent_picker_scroll")
                                .max_height(pop_h)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;

                                    // 1. 已就绪 / 已安装（内置 AutoPlay Agent + 已安装 CLI Agent）
                                    let builtin_sel =
                                        self.config.active_agent_id == "autoplay-builtin";
                                    let cur_model = self
                                        .config
                                        .active_model()
                                        .map(|m| m.label.as_str())
                                        .unwrap_or("未配置");
                                    if popover_row(
                                        ui,
                                        builtin_sel,
                                        "✦",
                                        ACCENT_ICE,
                                        "AutoPlay Agent",
                                        cur_model,
                                    ) {
                                        self.config.active_agent_id =
                                            "autoplay-builtin".to_string();
                                        let _ = ai_agent::save_ai_config(&self.config);
                                        self.popover = ComposerPopover::None;
                                    }

                                    for spec in CLI_AGENTS {
                                        if self.installed_cli_agents.contains(spec.id) {
                                            let sel = self.config.active_agent_id == spec.id;
                                            if popover_row(
                                                ui,
                                                sel,
                                                spec.badge,
                                                cli_badge_color(spec.id),
                                                spec.name,
                                                "已安装",
                                            ) {
                                                self.config.active_agent_id = spec.id.to_string();
                                                let _ = ai_agent::save_ai_config(&self.config);
                                                self.inline_notice = None;
                                                self.popover = ComposerPopover::None;
                                            }
                                        }
                                    }

                                    // 2. 内置 API 模型快切
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new("API 模型")
                                                .size(10.0)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("配置 ⚙")
                                                                .size(9.8)
                                                                .color(ACCENT_ICE),
                                                        )
                                                        .frame(false),
                                                    )
                                                    .clicked()
                                                {
                                                    self.sub_view = AiSubView::Settings;
                                                    self.popover = ComposerPopover::None;
                                                }
                                            },
                                        );
                                    });
                                    let mut picked_model: Option<(String, usize)> = None;
                                    for (idx, m) in self.config.models.iter().enumerate() {
                                        let has_key = !m.api_key.trim().is_empty()
                                            || m.base_url.contains("127.0.0.1")
                                            || m.base_url.contains("localhost");
                                        let sel = builtin_sel
                                            && self.config.active_model_id == m.id;
                                        let dot_col = if has_key {
                                            STATUS_GREEN
                                        } else {
                                            TEXT_MUTED
                                        };
                                        if popover_row(
                                            ui,
                                            sel,
                                            "●",
                                            dot_col,
                                            &m.label,
                                            &m.model,
                                        ) {
                                            picked_model = Some((m.id.clone(), idx));
                                        }
                                    }
                                    if let Some((mid, idx)) = picked_model {
                                        self.config.active_agent_id =
                                            "autoplay-builtin".to_string();
                                        self.config.active_model_id = mid;
                                        self.editing_model_idx = idx;
                                        let _ = ai_agent::save_ai_config(&self.config);
                                        self.popover = ComposerPopover::None;
                                    }

                                    // 3. 未安装（完全对齐 Zed 截图分组与右侧命令提示！）
                                    let has_uninstalled = CLI_AGENTS
                                        .iter()
                                        .any(|s| !self.installed_cli_agents.contains(s.id));
                                    if has_uninstalled {
                                        ui.add_space(5.0);
                                        ui.horizontal(|ui| {
                                            ui.add_space(6.0);
                                            ui.label(
                                                RichText::new("未安装")
                                                    .size(10.0)
                                                    .color(TEXT_MUTED),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new("刷新")
                                                                    .size(9.8)
                                                                    .color(TEXT_MUTED),
                                                            )
                                                            .frame(false),
                                                        )
                                                        .clicked()
                                                    {
                                                        *action = AiPanelAction::RefreshCliAgents;
                                                    }
                                                },
                                            );
                                        });
                                        for spec in CLI_AGENTS {
                                            if !self.installed_cli_agents.contains(spec.id) {
                                                if popover_row(
                                                    ui,
                                                    false,
                                                    spec.badge,
                                                    cli_badge_color(spec.id),
                                                    spec.name,
                                                    spec.cmd_hint,
                                                ) {
                                                    ctx.copy_text(spec.install_cmd.to_string());
                                                    self.inline_notice = Some(format!(
                                                        "未安装 {} — 已复制安装命令: {}",
                                                        spec.name, spec.install_cmd
                                                    ));
                                                    self.popover = ComposerPopover::None;
                                                }
                                            }
                                        }
                                    }
                                });
                        });
                    });

                if ctx.input(|i| i.pointer.any_click()) {
                    if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                        if !area_resp.response.rect.contains(pos) && !anchor.contains(pos) {
                            self.popover = ComposerPopover::None;
                        }
                    }
                }
            }
            ComposerPopover::ModePicker => {
                let Some(anchor) = self.mode_btn_rect else { return };
                let pop_w = 230.0;
                let pop_h = 122.0;
                let x = anchor.left().min(screen_w - pop_w - 10.0).max(8.0);
                let y = if anchor.bottom() + pop_h + 10.0 <= screen_h {
                    anchor.bottom() + 6.0
                } else {
                    (anchor.top() - pop_h - 6.0).max(40.0)
                };
                let area_resp = egui::Area::new(egui::Id::new("zed_mode_picker_popover"))
                    .order(Order::Foreground)
                    .fixed_pos(Pos2::new(x, y))
                    .show(ctx, |ui| {
                        popover_frame().show(ui, |ui| {
                            ui.set_width(pop_w);
                            let cur = self.active_thread().profile;
                            for (p, badge, name, hint) in [
                                (AgentProfile::Write, "✎", "默认 (Write)", "自主读写脚本与操控工具"),
                                (AgentProfile::Ask, "◎", "只读 (Ask)", "仅分析与检索，不改文件"),
                                (AgentProfile::Minimal, "○", "纯对话 (Minimal)", "不调用工具，最快响应"),
                            ] {
                                if popover_row(ui, cur == p, badge, ACCENT_ICE, name, hint) {
                                    self.active_thread_mut().profile = p;
                                    self.config.default_profile = p;
                                    let _ = ai_agent::save_ai_config(&self.config);
                                    self.popover = ComposerPopover::None;
                                }
                            }
                        });
                    });
                if ctx.input(|i| i.pointer.any_click()) {
                    if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                        if !area_resp.response.rect.contains(pos) && !anchor.contains(pos) {
                            self.popover = ComposerPopover::None;
                        }
                    }
                }
            }
            ComposerPopover::AddContext => {
                let Some(anchor) = self.plus_btn_rect else { return };
                let pop_w = 248.0;
                let pop_h = 228.0;
                let x = (anchor.right() - pop_w).max(8.0).min(screen_w - pop_w - 10.0);
                let y = if anchor.bottom() + pop_h + 10.0 <= screen_h {
                    anchor.bottom() + 6.0
                } else {
                    (anchor.top() - pop_h - 6.0).max(40.0)
                };
                let area_resp = egui::Area::new(egui::Id::new("zed_add_ctx_popover"))
                    .order(Order::Foreground)
                    .fixed_pos(Pos2::new(x, y))
                    .show(ctx, |ui| {
                        popover_frame().show(ui, |ui| {
                            ui.set_width(pop_w);
                            ui.label(RichText::new("附加引用 (@)").size(10.0).color(TEXT_MUTED));
                            ui.add_space(2.0);
                            if let Some(fname) = active_file_name {
                                if popover_row(
                                    ui,
                                    self.attach_active_file,
                                    "📄",
                                    ACCENT_ICE,
                                    fname,
                                    "当前文件",
                                ) {
                                    self.attach_active_file = !self.attach_active_file;
                                    self.popover = ComposerPopover::None;
                                }
                            }
                            if has_project
                                && popover_row(
                                    ui,
                                    self.attach_project_tree,
                                    "📁",
                                    TEXT_SECONDARY,
                                    "项目目录",
                                    "文件树",
                                )
                            {
                                self.attach_project_tree = !self.attach_project_tree;
                                self.popover = ComposerPopover::None;
                            }
                            if has_project
                                && popover_row(
                                    ui,
                                    self.attach_rc_resources,
                                    "🎨",
                                    STATUS_AMBER,
                                    "资源.rc",
                                    "色点与模板图",
                                )
                            {
                                self.attach_rc_resources = !self.attach_rc_resources;
                                self.popover = ComposerPopover::None;
                            }
                            if has_device
                                && popover_row(
                                    ui,
                                    self.attach_device_nodes,
                                    "📱",
                                    STATUS_GREEN,
                                    "设备节点",
                                    "实时 UI 树",
                                )
                            {
                                self.attach_device_nodes = !self.attach_device_nodes;
                                self.popover = ComposerPopover::None;
                            }
                            if has_device
                                && popover_row(
                                    ui,
                                    self.attach_screen_image,
                                    "📷",
                                    ACCENT_LILAC,
                                    "实时画面",
                                    "AI 视觉看屏",
                                )
                            {
                                self.attach_screen_image = !self.attach_screen_image;
                                self.popover = ComposerPopover::None;
                            }

                            ui.add_space(5.0);
                            ui.label(RichText::new("快捷任务 (/)").size(10.0).color(TEXT_MUTED));
                            ui.add_space(2.0);
                            for (title, prompt) in [
                                ("抓真机节点写 uiacc 脚本", "请抓取当前设备实时 UI 节点树，分析控件后帮我编写精准的 uiacc 自动化脚本。"),
                                ("读取 资源.rc 写找色脚本", "请读取当前项目 资源.rc 的找色配置，帮我编写完整的循环找色点击脚本。"),
                                ("设计静态 XML 界面与回调", "帮我在 界面/界面.ui 生成一个美观的脚本配置界面，并在 脚本/main.lua 用 ui.load 绑定按钮事件。"),
                                ("运行当前脚本并自动排错", "请用 run_project 在设备上运行当前脚本，查看实时日志并修复其中的报错。"),
                            ] {
                                if popover_row(ui, false, "✦", ACCENT_LILAC, title, "") {
                                    self.input_text = prompt.to_string();
                                    self.popover = ComposerPopover::None;
                                }
                            }
                        });
                    });
                if ctx.input(|i| i.pointer.any_click()) {
                    if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                        if !area_resp.response.rect.contains(pos) && !anchor.contains(pos) {
                            self.popover = ComposerPopover::None;
                        }
                    }
                }
            }
        }
    }

    // ==================== 对话消息流 ====================

    fn show_chat_feed(&mut self, ui: &mut egui::Ui, action: &mut AiPanelAction) {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("zed_ai_feed", &self.active_thread().id))
            .auto_shrink([false, false]);
        if self.auto_scroll_bottom {
            scroll = scroll.stick_to_bottom(true);
            self.auto_scroll_bottom = false;
        }

        scroll.show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;

                    let msg_count = self.active_thread().messages.len();
                    for m_idx in 0..msg_count {
                        self.show_single_message(ui, m_idx, action);
                    }

                    if let Some(err) = self.last_error.clone() {
                        egui::Frame::NONE
                            .fill(rgba(229, 88, 94, 22))
                            .stroke(Stroke::new(1.0_f32, rgba(229, 88, 94, 90)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("⚠ 请求异常")
                                            .size(11.0)
                                            .strong()
                                            .color(STATUS_RED),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("关闭").clicked() {
                                                self.last_error = None;
                                            }
                                        },
                                    );
                                });
                                ui.label(RichText::new(err).size(11.0).color(TEXT_PRIMARY));
                            });
                    }
                    ui.add_space(6.0);
                });
        });
    }

    fn show_single_message(
        &mut self,
        ui: &mut egui::Ui,
        msg_idx: usize,
        action: &mut AiPanelAction,
    ) {
        let role = self.active_thread().messages[msg_idx].role;
        match role {
            ChatRole::User => {
                let text = self.active_thread().messages[msg_idx].text.clone();
                let tags = self.active_thread().messages[msg_idx].context_tags.clone();
                let ts = self.active_thread().messages[msg_idx].timestamp.clone();

                egui::Frame::NONE
                    .fill(COMPOSER_BG)
                    .stroke(Stroke::new(1.0_f32, COMPOSER_BORDER))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(11, 9))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(120.0));
                        if !tags.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for tag in &tags {
                                    egui::Frame::NONE
                                        .fill(rgba(146, 198, 255, 18))
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(tag).size(9.5).color(ACCENT_ICE),
                                            );
                                        });
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(RichText::new(&ts).size(9.5).color(TEXT_MUTED));
                                    },
                                );
                            });
                            ui.add_space(4.0);
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(text).size(12.2).color(TEXT_BRIGHT),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    });
            }
            ChatRole::Assistant => {
                // 1. 思考过程折叠区
                let reasoning_len = self.active_thread().messages[msg_idx].reasoning.chars().count();
                if reasoning_len > 0 {
                    let expanded = self.active_thread().messages[msg_idx].reasoning_expanded;
                    let reasoning_text = self.active_thread().messages[msg_idx].reasoning.clone();
                    egui::Frame::NONE
                        .fill(rgba(255, 255, 255, 5))
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(9, 6))
                        .show(ui, |ui| {
                            let hdr = ui
                                .horizontal(|ui| {
                                    let arrow = if expanded { "▾" } else { "▸" };
                                    ui.label(
                                        RichText::new(format!(
                                            "{} 思考过程 ({} 字)",
                                            arrow, reasoning_len
                                        ))
                                        .size(10.5)
                                        .color(TEXT_MUTED),
                                    );
                                })
                                .response
                                .interact(Sense::click());
                            if hdr.clicked() {
                                self.active_thread_mut().messages[msg_idx].reasoning_expanded =
                                    !expanded;
                            }
                            if expanded {
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(reasoning_text)
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            }
                        });
                }

                // 2. Zed 极简工具调用步进条
                let tc_count = self.active_thread().messages[msg_idx].tool_calls.len();
                for t_idx in 0..tc_count {
                    let tc = self.active_thread().messages[msg_idx].tool_calls[t_idx].clone();
                    self.show_tool_card(ui, msg_idx, t_idx, &tc);
                }

                // 2.5 实时画面视觉缩略图（@实时画面 或 capture_screen 触发）
                let tid_key = self.active_thread().id.clone();
                if let Some(thumbs) = self.msg_thumbnails.get(&(tid_key, msg_idx)) {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        for (caption, tex) in thumbs {
                            let sz = tex.size_vec2();
                            let max_h = 165.0_f32;
                            let scale = (max_h / sz.y.max(1.0)).min(1.0);
                            let draw_sz = Vec2::new(sz.x * scale, sz.y * scale);
                            egui::Frame::NONE
                                .fill(BG_STAGE)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::same(5))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.add(
                                            egui::Image::new((tex.id(), draw_sz))
                                                .corner_radius(CornerRadius::same(4)),
                                        );
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new(caption)
                                                .size(9.5)
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                });
                        }
                    });
                }

                // 3. 正文 Markdown + 高亮代码块
                let text = self.active_thread().messages[msg_idx].text.clone();
                if !text.is_empty() {
                    self.show_markdown_body(ui, &text, action);
                } else if self.streaming && msg_idx + 1 == self.active_thread().messages.len() {
                    ui.label(
                        RichText::new("● 正在生成中…")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                }

                // 4. Zed Diff 审阅卡片
                let chg_count = self.active_thread().messages[msg_idx].file_changes.len();
                for c_idx in 0..chg_count {
                    let chg = self.active_thread().messages[msg_idx].file_changes[c_idx].clone();
                    self.show_file_change_card(ui, msg_idx, c_idx, &chg, action);
                }
            }
        }
    }

    fn show_tool_card(
        &mut self,
        ui: &mut egui::Ui,
        msg_idx: usize,
        tc_idx: usize,
        tc: &ToolCallRecord,
    ) {
        let (badge, badge_col) = match tc.status {
            ToolRunStatus::Running => ("◐", STATUS_AMBER),
            ToolRunStatus::Success => ("✓", STATUS_GREEN),
            ToolRunStatus::Error => ("✕", STATUS_RED),
        };
        let zh_name = match tc.name.as_str() {
            "list_files" => "扫描项目目录",
            "read_file" => "读取文件",
            "write_file" => "写入文件",
            "edit_file" => "修改文件",
            "delete_file" => "删除文件",
            "search_in_files" => "全局代码搜索",
            "search_api" => "检索 AutoPlay API",
            "get_static_ui_guide" => "查阅静态 UI XML 规范",
            "get_rc_resources" => "读取 资源.rc",
            "delete_rc_resource" => "删除 资源.rc 条目",
            "list_devices" => "枚举 ADB 设备",
            "connect_adb" => "连接网络 ADB",
            "list_displays" => "扫描屏幕/虚拟屏",
            "launch_app" => "启动目标应用",
            "get_foreground_app" => "查询前台应用",
            "read_logcat" => "读取设备崩溃日志",
            "device_tap" => "真机点击",
            "device_swipe" => "真机滑动",
            "device_key" => "发送按键",
            "device_input_text" => "真机输入文本",
            "adb_shell" => "执行 ADB Shell",
            "dump_ui_nodes" | "inspect_device" => "抓取实时 UI 节点",
            "find_ui_nodes" => "找节点测试",
            "capture_screen" => "截取设备画面",
            "ocr_screen" => "PP-OCR 屏幕文字识别",
            "sample_pixel" => "取色/点阵采样",
            "find_multi_colors" => "多点找色测试",
            "detect_multi_colors" => "多点比色测试",
            "find_image_template" => "模板找图测试",
            "save_color_to_rc" => "保存色点到 资源.rc",
            "crop_screen_to_rc" => "裁剪模板图到 资源.rc",
            "sync_runtime_resources" => "同步底层运行资源",
            "run_project" => "真机运行并采集日志",
            "stop_project" => "停止设备调试脚本",
            "pack_binary" => "打包原生 AOT/VMP 二进制",
            "pack_apk" => "打包签名独立 APK",
            other => other,
        };

        egui::Frame::NONE
            .fill(rgba(255, 255, 255, 5))
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(9, 5))
            .show(ui, |ui| {
                let hdr = ui
                    .horizontal(|ui| {
                        ui.label(RichText::new(badge).size(11.0).color(badge_col));
                        ui.label(RichText::new(zh_name).size(11.0).color(TEXT_PRIMARY));
                        if !tc.args_preview.is_empty() {
                            ui.label(
                                RichText::new(&tc.args_preview)
                                    .size(10.5)
                                    .monospace()
                                    .color(TEXT_MUTED),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !tc.output_preview.is_empty() {
                                ui.label(
                                    RichText::new(if tc.expanded { "▾" } else { "▸" })
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                );
                            }
                        });
                    })
                    .response
                    .interact(Sense::click());
                if hdr.clicked() && !tc.output_preview.is_empty() {
                    self.active_thread_mut().messages[msg_idx].tool_calls[tc_idx].expanded =
                        !tc.expanded;
                }
                if tc.expanded && !tc.output_preview.is_empty() {
                    ui.add_space(4.0);
                    egui::Frame::NONE
                        .fill(BG_STAGE)
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(7, 5))
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&tc.output_preview)
                                        .size(10.0)
                                        .monospace()
                                        .color(TEXT_SECONDARY),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                }
            });
    }

    fn show_file_change_card(
        &mut self,
        ui: &mut egui::Ui,
        msg_idx: usize,
        chg_idx: usize,
        chg: &FileChangeCard,
        action: &mut AiPanelAction,
    ) {
        let border_col = match chg.status {
            FileChangeStatus::PendingReview => rgba(146, 198, 255, 80),
            FileChangeStatus::Kept => rgba(72, 196, 134, 70),
            FileChangeStatus::Rejected => HAIRLINE,
        };
        egui::Frame::NONE
            .fill(COMPOSER_BG)
            .stroke(Stroke::new(1.0_f32, border_col))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(9, 7))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let toggle_txt = if chg.expanded { "▾" } else { "▸" };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("{} {}", toggle_txt, chg.rel_path))
                                    .size(11.0)
                                    .monospace()
                                    .color(TEXT_BRIGHT),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        self.active_thread_mut().messages[msg_idx].file_changes[chg_idx].expanded =
                            !chg.expanded;
                    }

                    ui.label(
                        RichText::new(format!("+{}", chg.added_lines))
                            .size(10.5)
                            .monospace()
                            .color(STATUS_GREEN),
                    );
                    ui.label(
                        RichText::new(format!("-{}", chg.removed_lines))
                            .size(10.5)
                            .monospace()
                            .color(STATUS_RED),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        match chg.status {
                            FileChangeStatus::PendingReview => {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("撤销").size(10.0).color(STATUS_RED),
                                        )
                                        .fill(rgba(229, 88, 94, 20))
                                        .stroke(Stroke::new(1.0_f32, rgba(229, 88, 94, 70)))
                                        .corner_radius(CornerRadius::same(5)),
                                    )
                                    .clicked()
                                {
                                    *action = AiPanelAction::RejectFileChange { msg_idx, chg_idx };
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("接受").size(10.0).color(STATUS_GREEN),
                                        )
                                        .fill(rgba(72, 196, 134, 20))
                                        .stroke(Stroke::new(1.0_f32, rgba(72, 196, 134, 70)))
                                        .corner_radius(CornerRadius::same(5)),
                                    )
                                    .clicked()
                                {
                                    *action = AiPanelAction::KeepFileChange { msg_idx, chg_idx };
                                }
                            }
                            FileChangeStatus::Kept => {
                                ui.label(RichText::new("✓ 已保留").size(10.0).color(STATUS_GREEN));
                            }
                            FileChangeStatus::Rejected => {
                                ui.label(RichText::new("已撤销").size(10.0).color(TEXT_MUTED));
                            }
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("打开").size(10.0).color(TEXT_SECONDARY),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            *action = AiPanelAction::OpenFile(chg.abs_path.clone());
                        }
                    });
                });

                if chg.expanded && !chg.diff_preview.is_empty() {
                    ui.add_space(5.0);
                    egui::ScrollArea::horizontal()
                        .id_salt(("diff_h", &chg.id, msg_idx, chg_idx))
                        .max_height(210.0)
                        .show(ui, |ui| {
                            egui::Frame::NONE
                                .fill(BG_STAGE)
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(7, 5))
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for dl in &chg.diff_preview {
                                        let (prefix, bg, fg) = match dl.kind {
                                            DiffLineKind::Add => (
                                                "+ ",
                                                rgba(72, 196, 134, 24),
                                                Color32::from_rgb(142, 232, 180),
                                            ),
                                            DiffLineKind::Del => (
                                                "- ",
                                                rgba(229, 88, 94, 24),
                                                Color32::from_rgb(245, 148, 152),
                                            ),
                                            DiffLineKind::Context => {
                                                ("  ", Color32::TRANSPARENT, TEXT_MUTED)
                                            }
                                        };
                                        egui::Frame::NONE.fill(bg).show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!("{}{}", prefix, dl.text))
                                                    .size(10.5)
                                                    .monospace()
                                                    .color(fg),
                                            );
                                        });
                                    }
                                });
                        });
                }
            });
    }

    fn show_markdown_body(&self, ui: &mut egui::Ui, text: &str, action: &mut AiPanelAction) {
        enum Block {
            Prose(String),
            Code { lang: String, code: String },
        }

        let mut blocks = Vec::new();
        let mut in_code = false;
        let mut cur_lang = String::new();
        let mut cur_buf = String::new();

        for line in text.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix("```") {
                if !in_code {
                    if !cur_buf.trim().is_empty() {
                        blocks.push(Block::Prose(cur_buf.trim_end().to_string()));
                    }
                    cur_buf.clear();
                    cur_lang = rest.trim().to_lowercase();
                    in_code = true;
                } else {
                    blocks.push(Block::Code {
                        lang: cur_lang.clone(),
                        code: cur_buf.trim_end_matches('\n').to_string(),
                    });
                    cur_buf.clear();
                    cur_lang.clear();
                    in_code = false;
                }
            } else {
                cur_buf.push_str(line);
                cur_buf.push('\n');
            }
        }
        if !cur_buf.trim().is_empty() {
            if in_code {
                blocks.push(Block::Code {
                    lang: cur_lang,
                    code: cur_buf.trim_end_matches('\n').to_string(),
                });
            } else {
                blocks.push(Block::Prose(cur_buf.trim_end().to_string()));
            }
        }

        for block in blocks {
            match block {
                Block::Prose(prose) => {
                    for line in prose.lines() {
                        let t = line.trim_start();
                        if let Some(h) = t.strip_prefix("### ") {
                            ui.add_space(3.0);
                            ui.label(RichText::new(h).size(12.5).strong().color(TEXT_BRIGHT));
                        } else if let Some(h) = t.strip_prefix("## ") {
                            ui.add_space(4.0);
                            ui.label(RichText::new(h).size(13.0).strong().color(TEXT_BRIGHT));
                        } else if let Some(h) = t.strip_prefix("# ") {
                            ui.add_space(4.0);
                            ui.label(RichText::new(h).size(13.5).strong().color(TEXT_BRIGHT));
                        } else if !t.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line).size(12.0).color(TEXT_PRIMARY),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        }
                    }
                }
                Block::Code { lang, code } => {
                    let badge = if lang.is_empty() {
                        "CODE".to_string()
                    } else {
                        lang.to_uppercase()
                    };
                    egui::Frame::NONE
                        .fill(BG_STAGE)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(9, 7))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&badge).size(9.5).color(TEXT_MUTED));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("复制")
                                                        .size(10.0)
                                                        .color(TEXT_SECONDARY),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(code.clone());
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("替换当前文件")
                                                        .size(10.0)
                                                        .color(TEXT_SECONDARY),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            *action =
                                                AiPanelAction::ReplaceActiveFile(code.clone());
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("插入")
                                                        .size(10.0)
                                                        .color(ACCENT_ICE),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            *action = AiPanelAction::InsertCode(code.clone());
                                        }
                                    },
                                );
                            });

                            ui.add_space(4.0);
                            let job = if lang == "xml" || lang == "ui" {
                                highlight_xml_with_line_height(&code, 11.2, Some(16.5))
                            } else {
                                highlight_lua_with_line_height(&code, 11.2, Some(16.5))
                            };
                            egui::ScrollArea::horizontal()
                                .id_salt(("ai_code", code.len(), code.as_ptr() as usize))
                                .show(ui, |ui| {
                                    ui.add(egui::Label::new(job).selectable(true));
                                });
                        });
                }
            }
        }
    }

    // ==================== 待审核文件摘要条 ====================

    fn show_pending_review_bar(&mut self, ui: &mut egui::Ui, action: &mut AiPanelAction) {
        let pending = self.pending_changes_count();
        if pending == 0 {
            return;
        }
        egui::Frame::NONE
            .fill(rgba(146, 198, 255, 14))
            .stroke(Stroke::new(1.0_f32, rgba(146, 198, 255, 45)))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} 个文件修改待审阅", pending))
                            .size(11.0)
                            .color(ACCENT_ICE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("全部撤销").size(10.5).color(STATUS_RED),
                                )
                                .fill(rgba(229, 88, 94, 20))
                                .stroke(Stroke::new(1.0_f32, rgba(229, 88, 94, 70)))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            *action = AiPanelAction::RejectAllChanges;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("✓ 全部接受").size(10.5).color(STATUS_GREEN),
                                )
                                .fill(rgba(72, 196, 134, 20))
                                .stroke(Stroke::new(1.0_f32, rgba(72, 196, 134, 70)))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            *action = AiPanelAction::KeepAllChanges;
                        }
                    });
                });
            });
    }

    // ==================== 历史会话视图 ====================

    fn show_history_view(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("zed_ai_history_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+ 新建对话").size(11.0).color(TEXT_BRIGHT),
                                    )
                                    .fill(GLASS_ACTIVE)
                                    .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                self.new_thread();
                            }
                            if !self.active_thread().messages.is_empty()
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("✦ 摘要新建")
                                                .size(11.0)
                                                .color(ACCENT_LILAC),
                                        )
                                        .fill(rgba(182, 166, 255, 16))
                                        .stroke(Stroke::new(1.0_f32, rgba(182, 166, 255, 60)))
                                        .corner_radius(CornerRadius::same(6)),
                                    )
                                    .clicked()
                            {
                                self.new_thread_from_summary();
                            }
                        });

                        ui.add_space(10.0);

                        let mut select_idx: Option<usize> = None;
                        let mut delete_idx: Option<usize> = None;

                        for (idx, thr) in self.threads.iter().enumerate() {
                            let active = idx == self.active_thread_idx;
                            let avail_w = ui.available_width();
                            let card = egui::Frame::NONE
                                .fill(if active { GLASS_ACTIVE } else { COMPOSER_BG })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active { ACCENT_ICE } else { HAIRLINE },
                                ))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_width(avail_w - 20.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&thr.title)
                                                .size(11.5)
                                                .color(TEXT_BRIGHT),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if self.threads.len() > 1
                                                    && ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new("删")
                                                                    .size(10.0)
                                                                    .color(TEXT_MUTED),
                                                            )
                                                            .frame(false),
                                                        )
                                                        .clicked()
                                                {
                                                    delete_idx = Some(idx);
                                                }
                                                ui.label(
                                                    RichText::new(&thr.updated_at)
                                                        .size(9.5)
                                                        .color(TEXT_MUTED),
                                                );
                                            },
                                        );
                                    });
                                    ui.label(
                                        RichText::new(format!(
                                            "{} 条消息 · {} · ~{} tok",
                                            thr.messages.len(),
                                            Self::profile_short_zh(thr.profile),
                                            thr.estimated_tokens()
                                        ))
                                        .size(10.0)
                                        .color(TEXT_MUTED),
                                    );
                                });
                            if card.response.interact(Sense::click()).clicked() {
                                select_idx = Some(idx);
                            }
                            ui.add_space(5.0);
                        }

                        if let Some(d) = delete_idx {
                            self.threads.remove(d);
                            if self.threads.is_empty() {
                                self.threads.push(AiThread::new(self.config.default_profile));
                            }
                            if self.active_thread_idx >= self.threads.len() {
                                self.active_thread_idx = 0;
                            }
                            ai_agent::save_ai_threads(&self.threads);
                        } else if let Some(s) = select_idx {
                            self.active_thread_idx = s;
                            self.sub_view = AiSubView::Chat;
                        }
                    });
            });
    }

    // ==================== 模型与规则设置视图 ====================

    fn show_settings_view(&mut self, ui: &mut egui::Ui, action: &mut AiPanelAction) {
        egui::ScrollArea::vertical()
            .id_salt("zed_ai_settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;

                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("← 返回").size(11.0).color(ACCENT_ICE),
                                    )
                                    .fill(GLASS_CARD)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                let _ = ai_agent::save_ai_config(&self.config);
                                self.sub_view = AiSubView::Chat;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("+ 新增自定义模型")
                                                .size(10.5)
                                                .color(TEXT_BRIGHT),
                                        )
                                        .fill(GLASS_ACTIVE)
                                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                        .corner_radius(CornerRadius::same(6)),
                                    )
                                    .clicked()
                                {
                                    let idx = self.config.models.len() + 1;
                                    let id = format!("custom_{}", idx);
                                    self.config.models.push(AiModelEntry {
                                        id: id.clone(),
                                        label: format!("自定义模型 {}", idx),
                                        protocol: AiProtocol::OpenAiCompat,
                                        base_url: "https://api.openai.com/v1".to_string(),
                                        api_key: String::new(),
                                        model: "gpt-4o".to_string(),
                                        max_tokens: 4096,
                                        temperature: 0.2,
                                        supports_vision: true,
                                    });
                                    self.editing_model_idx = self.config.models.len() - 1;
                                    self.config.active_model_id = id;
                                    let _ = ai_agent::save_ai_config(&self.config);
                                }
                            });
                        });

                        if self.editing_model_idx >= self.config.models.len() {
                            self.editing_model_idx = 0;
                        }
                        let cur_name = self.config.models[self.editing_model_idx].label.clone();
                        egui::ComboBox::from_id_salt("ai_settings_model_pick")
                            .width(ui.available_width() - 4.0)
                            .selected_text(RichText::new(cur_name).size(11.5).color(TEXT_BRIGHT))
                            .show_ui(ui, |ui| {
                                for (i, m) in self.config.models.iter().enumerate() {
                                    let ok = !m.api_key.trim().is_empty()
                                        || m.base_url.contains("127.0.0.1");
                                    let tag = if ok { " ●" } else { "" };
                                    if ui
                                        .selectable_label(
                                            i == self.editing_model_idx,
                                            format!("{} ({}){}", m.label, m.model, tag),
                                        )
                                        .clicked()
                                    {
                                        self.editing_model_idx = i;
                                        self.config.active_model_id = m.id.clone();
                                        self.test_status = None;
                                    }
                                }
                            });

                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                            for preset in PROVIDER_PRESETS {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(preset.name)
                                                .size(10.0)
                                                .color(TEXT_SECONDARY),
                                        )
                                        .fill(COMPOSER_BG)
                                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                        .corner_radius(CornerRadius::same(5)),
                                    )
                                    .clicked()
                                {
                                    let m = &mut self.config.models[self.editing_model_idx];
                                    m.protocol = preset.protocol;
                                    m.base_url = preset.base_url.to_string();
                                    m.model = preset.default_model.to_string();
                                    if preset.base_url.contains("127.0.0.1") && m.api_key.is_empty()
                                    {
                                        m.api_key = "ollama".to_string();
                                    }
                                    m.supports_vision = matches!(
                                        preset.name,
                                        "OpenAI" | "Claude" | "Gemini"
                                    );
                                    let _ = ai_agent::save_ai_config(&self.config);
                                }
                            }
                        });

                        let mut changed = false;
                        egui::Frame::NONE
                            .fill(COMPOSER_BG)
                            .stroke(Stroke::new(1.0_f32, COMPOSER_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                let m = &mut self.config.models[self.editing_model_idx];

                                ui.label(RichText::new("显示名称").size(10.5).color(TEXT_SECONDARY));
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut m.label)
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }

                                ui.label(RichText::new("接口协议").size(10.5).color(TEXT_SECONDARY));
                                let prev_proto = m.protocol;
                                egui::ComboBox::from_id_salt("ai_settings_proto")
                                    .width(ui.available_width())
                                    .selected_text(m.protocol.label())
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut m.protocol,
                                            AiProtocol::OpenAiCompat,
                                            AiProtocol::OpenAiCompat.label(),
                                        );
                                        ui.selectable_value(
                                            &mut m.protocol,
                                            AiProtocol::Anthropic,
                                            AiProtocol::Anthropic.label(),
                                        );
                                    });
                                if m.protocol != prev_proto {
                                    changed = true;
                                }

                                ui.label(
                                    RichText::new("Base URL（支持中转站/代理）")
                                        .size(10.5)
                                        .color(TEXT_SECONDARY),
                                );
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut m.base_url)
                                            .desired_width(f32::INFINITY)
                                            .hint_text("https://api.deepseek.com/v1"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("API Key").size(10.5).color(TEXT_SECONDARY),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(if self.show_api_key_plain {
                                                            "隐藏"
                                                        } else {
                                                            "显示"
                                                        })
                                                        .size(10.0)
                                                        .color(ACCENT_ICE),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                            {
                                                self.show_api_key_plain = !self.show_api_key_plain;
                                            }
                                        },
                                    );
                                });
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut m.api_key)
                                            .password(!self.show_api_key_plain)
                                            .desired_width(f32::INFINITY)
                                            .hint_text("sk-..."),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }

                                ui.label(
                                    RichText::new("模型 ID (Model)")
                                        .size(10.5)
                                        .color(TEXT_SECONDARY),
                                );
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut m.model)
                                            .desired_width(f32::INFINITY),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Max Tokens")
                                            .size(10.5)
                                            .color(TEXT_SECONDARY),
                                    );
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut m.max_tokens)
                                                .range(256..=32768)
                                                .speed(128),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.add_space(10.0);
                                    ui.label(RichText::new("温度").size(10.5).color(TEXT_SECONDARY));
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut m.temperature)
                                                .range(0.0..=1.5)
                                                .speed(0.05)
                                                .fixed_decimals(2),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                });

                                if ui
                                    .checkbox(
                                        &mut m.supports_vision,
                                        RichText::new("👁 支持视觉看屏 (Vision · 截屏与 @实时画面直传多模态图像)")
                                            .size(10.5)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                            });

                        ui.horizontal(|ui| {
                            let model_snap = self.config.models[self.editing_model_idx].clone();
                            if ui
                                .add_enabled(
                                    !self.testing_connection,
                                    egui::Button::new(
                                        RichText::new(if self.testing_connection {
                                            "测试中…"
                                        } else {
                                            "⚡ 测试连接"
                                        })
                                        .size(11.0)
                                        .color(TEXT_BRIGHT),
                                    )
                                    .fill(rgba(146, 198, 255, 24))
                                    .stroke(Stroke::new(1.0_f32, ACCENT_ICE))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                let _ = ai_agent::save_ai_config(&self.config);
                                self.testing_connection = true;
                                self.test_status = None;
                                *action = AiPanelAction::TestConnection(model_snap);
                            }

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("保存")
                                            .size(11.0)
                                            .color(STATUS_GREEN),
                                    )
                                    .fill(rgba(72, 196, 134, 20))
                                    .stroke(Stroke::new(1.0_f32, rgba(72, 196, 134, 70)))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                let _ = ai_agent::save_ai_config(&self.config);
                                self.test_status = Some(Ok("配置已保存".to_string()));
                            }

                            if self.config.models.len() > 1 {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("删除")
                                                        .size(10.5)
                                                        .color(STATUS_RED),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            self.config.models.remove(self.editing_model_idx);
                                            self.editing_model_idx = 0;
                                            self.config.active_model_id =
                                                self.config.models[0].id.clone();
                                            let _ = ai_agent::save_ai_config(&self.config);
                                        }
                                    },
                                );
                            }
                        });

                        if let Some(res) = &self.test_status {
                            let (col, txt) = match res {
                                Ok(s) => (STATUS_GREEN, format!("✓ {}", s)),
                                Err(e) => (STATUS_RED, format!("✕ {}", e)),
                            };
                            ui.label(RichText::new(txt).size(10.5).color(col));
                        }

                        ui.add_space(4.0);
                        ui.separator();

                        if ui
                            .checkbox(
                                &mut self.config.auto_apply_edits,
                                RichText::new("默认模式下自动写入文件（保留 Diff 一键撤销）")
                                    .size(11.0)
                                    .color(TEXT_PRIMARY),
                            )
                            .changed()
                        {
                            changed = true;
                        }

                        ui.label(
                            RichText::new("项目规则 (Rules)")
                                .size(10.5)
                                .color(TEXT_SECONDARY),
                        );
                        if ui
                            .add(
                                egui::TextEdit::multiline(&mut self.config.custom_rules)
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("例如：所有点击前随机延时 100~300ms；优先使用虚拟屏 displayId…"),
                            )
                            .changed()
                        {
                            changed = true;
                        }

                        if changed {
                            let _ = ai_agent::save_ai_config(&self.config);
                        }
                    });
            });
    }

    // ==================== MCP 管理面板 ====================

    fn show_mcp_view(
        &mut self,
        ui: &mut egui::Ui,
        project_root: Option<&Path>,
        action: &mut AiPanelAction,
    ) {
        egui::ScrollArea::vertical()
            .id_salt("zed_ai_mcp_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;

                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("← 返回").size(11.0).color(ACCENT_ICE),
                                    )
                                    .fill(GLASS_CARD)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                self.sub_view = AiSubView::Chat;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "● {} 个工具就绪",
                                        self.active_mcp_tool_count()
                                    ))
                                    .size(10.5)
                                    .color(STATUS_GREEN),
                                );
                            });
                        });

                        let mut cfg_changed = false;
                        egui::Frame::NONE
                            .fill(COMPOSER_BG)
                            .stroke(Stroke::new(1.0_f32, COMPOSER_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 5.0;
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("内置 AutoPlay MCP 工具 (42 项 + Resources + Prompts)")
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_BRIGHT),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let btn_lbl = if self.mcp_show_tool_catalog {
                                                "收起清单 ▴"
                                            } else {
                                                "浏览工具 ▾"
                                            };
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(btn_lbl)
                                                            .size(10.0)
                                                            .color(ACCENT_ICE),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                            {
                                                self.mcp_show_tool_catalog =
                                                    !self.mcp_show_tool_catalog;
                                            }
                                        },
                                    );
                                });
                                let g = &mut self.config.mcp_groups;
                                if ui.checkbox(&mut g.project_tools, RichText::new("项目与静态体检 (12) — 项目创建切换、语法/XML校验、读写删搜、api.json、资源.rc").size(10.6).color(TEXT_PRIMARY)).changed() {
                                    cfg_changed = true;
                                }
                                if ui.checkbox(&mut g.device_tools, RichText::new("设备与环境诊断 (12) — 全量硬件体检、中文输入、ADB/虚拟屏/启动App/Logcat").size(10.6).color(TEXT_PRIMARY)).changed() {
                                    cfg_changed = true;
                                }
                                if ui.checkbox(&mut g.node_tools, RichText::new("节点与语义点击 (3) — 抓节点树、找节点生成 uiacc、文字+OCR一步点击").size(10.6).color(TEXT_PRIMARY)).changed() {
                                    cfg_changed = true;
                                }
                                if ui.checkbox(&mut g.color_tools, RichText::new("图色与 OCR (8) — 视觉截屏/PP-OCR/取色/找色/比色/找图/存.rc").size(10.6).color(TEXT_PRIMARY)).changed() {
                                    cfg_changed = true;
                                }
                                if ui.checkbox(&mut g.run_tools, RichText::new("运行、守护与 REPL (5) — 守护运行悬浮窗、读取运行日志、eval_lua 即时求值").size(10.6).color(TEXT_PRIMARY)).changed() {
                                    cfg_changed = true;
                                }
                                if ui.checkbox(&mut g.pack_tools, RichText::new("编译打包 (2) — 原生 AOT/VMP 防逆向二进制、签名独立 APK").size(10.6).color(TEXT_PRIMARY)).changed() {
                                    cfg_changed = true;
                                }

                                if self.mcp_show_tool_catalog {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.mcp_tool_filter)
                                            .desired_width(f32::INFINITY)
                                            .hint_text("过滤工具名或描述，如 eval_lua / tap_by_text / check_project…"),
                                    );
                                    let allow_w = self.active_thread().profile == AgentProfile::Write;
                                    let mut all_specs = mcp::builtin_tool_specs(
                                        &self.config.mcp_groups,
                                        allow_w,
                                    );
                                    for srv in &self.config.mcp_servers {
                                        if srv.enabled {
                                            if let Some(p) = self.mcp_probe_cache.get(&srv.id) {
                                                all_specs.extend(p.tools.iter().cloned());
                                            }
                                        }
                                    }
                                    let flt = self.mcp_tool_filter.trim().to_lowercase();
                                    egui::ScrollArea::vertical()
                                        .id_salt("mcp_catalog_inner_scroll")
                                        .max_height(190.0)
                                        .show(ui, |ui| {
                                            for sp in all_specs {
                                                if !flt.is_empty()
                                                    && !sp.name.to_lowercase().contains(&flt)
                                                    && !sp.description.to_lowercase().contains(&flt)
                                                {
                                                    continue;
                                                }
                                                egui::Frame::NONE
                                                    .fill(BG_STAGE)
                                                    .corner_radius(CornerRadius::same(5))
                                                    .inner_margin(Margin::symmetric(7, 4))
                                                    .show(ui, |ui| {
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.label(
                                                                RichText::new(&sp.name)
                                                                    .monospace()
                                                                    .size(10.2)
                                                                    .strong()
                                                                    .color(ACCENT_ICE),
                                                            );
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "[{}]",
                                                                    sp.group
                                                                ))
                                                                .size(9.5)
                                                                .color(TEXT_MUTED),
                                                            );
                                                        });
                                                        ui.label(
                                                            RichText::new(&sp.description)
                                                                .size(9.8)
                                                                .color(TEXT_SECONDARY),
                                                        );
                                                    });
                                                ui.add_space(2.0);
                                            }
                                        });
                                }
                            });

                        egui::Frame::NONE
                            .fill(COMPOSER_BG)
                            .stroke(Stroke::new(1.0_f32, COMPOSER_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 5.0;
                                ui.label(
                                    RichText::new("供外部 AI 客户端一键接入（含 Tools + Resources + Prompts）")
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_BRIGHT),
                                );
                                ui.horizontal(|ui| {
                                    for (fmt, lbl) in [
                                        (McpExportFormat::CursorClaude, "Cursor / Claude"),
                                        (McpExportFormat::Zed, "Zed (settings.json)"),
                                        (McpExportFormat::ClaudeCli, "Claude CLI"),
                                    ] {
                                        let sel = self.mcp_export_format == fmt;
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(lbl).size(10.0).color(if sel {
                                                        TEXT_BRIGHT
                                                    } else {
                                                        TEXT_SECONDARY
                                                    }),
                                                )
                                                .fill(if sel { GLASS_ACTIVE } else { GLASS_CARD })
                                                .stroke(Stroke::new(
                                                    1.0_f32,
                                                    if sel { ACCENT_ICE } else { HAIRLINE },
                                                ))
                                                .corner_radius(CornerRadius::same(5)),
                                            )
                                            .clicked()
                                        {
                                            self.mcp_export_format = fmt;
                                            self.mcp_copied_tip = None;
                                        }
                                    }
                                });
                                let snippet = mcp::build_external_client_snippet_for(
                                    self.mcp_export_format,
                                    project_root,
                                    None,
                                );
                                egui::Frame::NONE
                                    .fill(BG_STAGE)
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        egui::ScrollArea::horizontal()
                                            .id_salt("mcp_export_snippet")
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&snippet)
                                                            .size(10.0)
                                                            .monospace()
                                                            .color(ACCENT_ICE),
                                                    )
                                                    .selectable(true),
                                                );
                                            });
                                    });
                                ui.horizontal(|ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("📋 复制当前格式配置")
                                                    .size(10.5)
                                                    .color(TEXT_BRIGHT),
                                            )
                                            .fill(rgba(96, 192, 255, 24))
                                            .stroke(Stroke::new(1.0_f32, ACCENT_ICE))
                                            .corner_radius(CornerRadius::same(6)),
                                        )
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(snippet);
                                        self.mcp_copied_tip = Some("已复制".to_string());
                                    }
                                    if let Some(tip) = &self.mcp_copied_tip {
                                        ui.label(RichText::new(tip).size(10.0).color(STATUS_GREEN));
                                    }
                                });
                            });

                        egui::Frame::NONE
                            .fill(COMPOSER_BG)
                            .stroke(Stroke::new(1.0_f32, COMPOSER_BORDER))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                ui.label(
                                    RichText::new("外部 MCP Server（常驻连接池 · 原生支持 Windows npx）")
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_BRIGHT),
                                );

                                let mut remove_idx: Option<usize> = None;
                                for idx in 0..self.config.mcp_servers.len() {
                                    let srv_id = self.config.mcp_servers[idx].id.clone();
                                    let probing = self.mcp_probing_id.as_deref() == Some(srv_id.as_str());
                                    let probe_info = self.mcp_probe_cache.get(&srv_id).cloned();

                                    egui::Frame::NONE
                                        .fill(BG_STAGE)
                                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(Margin::symmetric(8, 6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let srv = &mut self.config.mcp_servers[idx];
                                                if ui.checkbox(&mut srv.enabled, "").changed() {
                                                    if !srv.enabled {
                                                        mcp::close_external_mcp_server(&srv.id);
                                                    }
                                                    cfg_changed = true;
                                                }
                                                ui.label(RichText::new(&srv.name).size(11.0).color(TEXT_BRIGHT));
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.add(egui::Button::new(RichText::new("删").size(10.0).color(STATUS_RED)).frame(false)).clicked() {
                                                        remove_idx = Some(idx);
                                                    }
                                                    let srv_snap = srv.clone();
                                                    if ui.add_enabled(
                                                        !probing,
                                                        egui::Button::new(RichText::new(if probing { "连接中…" } else { "重连探测" }).size(10.0).color(ACCENT_ICE))
                                                            .frame(false),
                                                    ).clicked() {
                                                        mcp::close_external_mcp_server(&srv_snap.id);
                                                        self.mcp_probing_id = Some(srv_snap.id.clone());
                                                        *action = AiPanelAction::ProbeMcpServer(srv_snap);
                                                    }
                                                });
                                            });
                                            if let Some(p) = probe_info {
                                                let col = if p.ok { STATUS_GREEN } else { STATUS_RED };
                                                ui.label(RichText::new(format!("{} {}", if p.ok { "✓" } else { "✕" }, p.message)).size(10.0).color(col));
                                            }
                                        });
                                }
                                if let Some(ri) = remove_idx {
                                    let removed = self.config.mcp_servers.remove(ri);
                                    mcp::close_external_mcp_server(&removed.id);
                                    self.mcp_probe_cache.remove(&removed.id);
                                    cfg_changed = true;
                                }

                                // 常用外部 MCP 快捷模板条
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("模板:").size(10.0).color(TEXT_MUTED));
                                    let proj_arg = project_root
                                        .map(|p| format!("\"{}\"", p.to_string_lossy()))
                                        .unwrap_or_else(|| ".".to_string());
                                    for (tpl_name, tpl_cmd, tpl_args) in [
                                        ("Filesystem", "npx", format!("-y @modelcontextprotocol/server-filesystem {}", proj_arg)),
                                        ("Fetch", "npx", "-y @modelcontextprotocol/server-fetch".to_string()),
                                        ("Playwright", "npx", "-y @playwright/mcp@latest".to_string()),
                                        ("Context7", "npx", "-y @upstash/context7-mcp".to_string()),
                                    ] {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(tpl_name)
                                                        .size(9.8)
                                                        .color(TEXT_SECONDARY),
                                                )
                                                .fill(GLASS_CARD)
                                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                                .corner_radius(CornerRadius::same(4)),
                                            )
                                            .clicked()
                                        {
                                            self.new_mcp_name = tpl_name.to_lowercase();
                                            self.new_mcp_cmd = tpl_cmd.to_string();
                                            self.new_mcp_args = tpl_args;
                                        }
                                    }
                                });

                                ui.add(egui::TextEdit::singleline(&mut self.new_mcp_name).desired_width(f32::INFINITY).hint_text("名称，如 filesystem / playwright / context7"));
                                ui.add(egui::TextEdit::singleline(&mut self.new_mcp_cmd).desired_width(f32::INFINITY).hint_text("命令，如 npx / node / python / uvx"));
                                ui.add(egui::TextEdit::singleline(&mut self.new_mcp_args).desired_width(f32::INFINITY).hint_text("参数（支持双引号包裹带空格路径）"));
                                if ui.add(
                                    egui::Button::new(RichText::new("+ 添加并连接").size(10.5).color(TEXT_BRIGHT))
                                        .fill(GLASS_ACTIVE)
                                        .stroke(Stroke::new(1.0_f32, ACCENT_ICE))
                                        .corner_radius(CornerRadius::same(6)),
                                ).clicked() {
                                    let name = self.new_mcp_name.trim().to_string();
                                    let cmd = self.new_mcp_cmd.trim().to_string();
                                    if !name.is_empty() && !cmd.is_empty() {
                                        let args_vec = mcp::split_cli_args(&self.new_mcp_args);
                                        let id = format!(
                                            "mcp_{}_{}",
                                            name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>(),
                                            self.config.mcp_servers.len() + 1
                                        );
                                        let srv = ExternalMcpServerConfig {
                                            id: id.clone(),
                                            name,
                                            command: cmd,
                                            args: args_vec,
                                            env: BTreeMap::new(),
                                            enabled: true,
                                        };
                                        self.config.mcp_servers.push(srv.clone());
                                        self.new_mcp_name.clear();
                                        self.mcp_probing_id = Some(id);
                                        cfg_changed = true;
                                        *action = AiPanelAction::ProbeMcpServer(srv);
                                    }
                                }
                            });

                        if cfg_changed {
                            let _ = ai_agent::save_ai_config(&self.config);
                        }
                    });
            });
    }
}

// ==================== 现代 Zed 风格基础原子组件 ====================

fn popover_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(POPOVER_BG)
        .stroke(Stroke::new(1.0_f32, POPOVER_BORDER))
        .corner_radius(CornerRadius::same(10))
        .shadow(Shadow {
            offset: [0, 8],
            blur: 22,
            spread: 0,
            color: rgba(0, 0, 0, 145),
        })
        .inner_margin(Margin::symmetric(6, 6))
}

fn popover_row(
    ui: &mut egui::Ui,
    selected: bool,
    icon: &str,
    icon_color: Color32,
    label: &str,
    right_hint: &str,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 27.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), POPOVER_SEL);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), GLASS_HOVER);
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let mut x = rect.left() + 8.0;
        if selected {
            ui.painter().text(
                Pos2::new(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                "✓",
                FontId::proportional(11.0),
                ACCENT_ICE,
            );
        }
        x += 15.0;

        ui.painter().text(
            Pos2::new(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            icon,
            FontId::proportional(12.0),
            icon_color,
        );
        x += 18.0;

        ui.painter().text(
            Pos2::new(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.5),
            if selected { TEXT_BRIGHT } else { TEXT_PRIMARY },
        );

        if !right_hint.is_empty() {
            let max_hint: String = if right_hint.chars().count() > 22 {
                format!("{}…", right_hint.chars().take(21).collect::<String>())
            } else {
                right_hint.to_string()
            };
            ui.painter().text(
                Pos2::new(rect.right() - 8.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                max_hint,
                FontId::monospace(10.0),
                Color32::from_rgb(122, 134, 146),
            );
        }
    }
    resp.clicked()
}

fn removable_chip(ui: &mut egui::Ui, label: &str) -> bool {
    ui.add(
        egui::Button::new(
            RichText::new(format!("{} ×", label))
                .size(10.0)
                .color(ACCENT_ICE),
        )
        .fill(rgba(146, 198, 255, 18))
        .stroke(Stroke::new(1.0_f32, rgba(146, 198, 255, 55)))
        .corner_radius(CornerRadius::same(5)),
    )
    .clicked()
}

fn cli_badge_color(id: &str) -> Color32 {
    match id {
        "claude-code" => Color32::from_rgb(232, 128, 92),
        "codex" => Color32::from_rgb(180, 212, 238),
        "deepseek-harness" => Color32::from_rgb(106, 178, 255),
        "gemini-cli" => Color32::from_rgb(178, 148, 255),
        "cursor-agent" => Color32::from_rgb(220, 226, 232),
        "opencode" => Color32::from_rgb(165, 178, 192),
        "qwen-code" => Color32::from_rgb(148, 138, 255),
        "qoder" => Color32::from_rgb(120, 214, 196),
        "kimi-cli" => Color32::from_rgb(142, 206, 255),
        "goose" => Color32::from_rgb(238, 188, 96),
        _ => ACCENT_ICE,
    }
}
