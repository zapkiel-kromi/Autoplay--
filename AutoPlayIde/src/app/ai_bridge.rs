use super::*;

impl AutoPlayIde {
    // ==================== 右侧 Zed 风格 AI 脚本助手面板 ====================

    pub(super) fn reload_open_tab_from_disk(&mut self, path: &std::path::Path) {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(tab) = self.open_tabs.iter_mut().find(|t| t.path == path) {
                tab.content = text.clone();
                tab.saved_content = text;
            }
        }
    }

    fn apply_file_change_keep(&mut self, msg_idx: usize, chg_idx: usize) {
        let info = {
            let thr = self.ai_assistant.active_thread_mut();
            let Some(msg) = thr.messages.get_mut(msg_idx) else { return };
            let Some(chg) = msg.file_changes.get_mut(chg_idx) else { return };
            if chg.status == FileChangeStatus::Kept {
                return;
            }
            chg.status = FileChangeStatus::Kept;
            (chg.abs_path.clone(), chg.after_content.clone(), chg.rel_path.clone())
        };
        if let Some(parent) = info.0.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(&info.0, &info.1) {
            self.push_log(LogStream::Stderr, format!("保存 AI 修改 {} 失败: {}", info.2, e));
            return;
        }
        self.reload_open_tab_from_disk(&info.0);
        self.refresh_workspace();
        ai_agent::save_ai_threads(&self.ai_assistant.threads);
        self.push_log(LogStream::System, format!("已接受 AI 对 {} 的修改", info.2));
    }

    fn apply_file_change_reject(&mut self, msg_idx: usize, chg_idx: usize) {
        let info = {
            let thr = self.ai_assistant.active_thread_mut();
            let Some(msg) = thr.messages.get_mut(msg_idx) else { return };
            let Some(chg) = msg.file_changes.get_mut(chg_idx) else { return };
            if chg.status == FileChangeStatus::Rejected {
                return;
            }
            chg.status = FileChangeStatus::Rejected;
            (
                chg.abs_path.clone(),
                chg.existed_before,
                chg.before_content.clone(),
                chg.rel_path.clone(),
            )
        };
        if info.1 {
            if let Err(e) = std::fs::write(&info.0, &info.2) {
                self.push_log(LogStream::Stderr, format!("回滚 {} 失败: {}", info.3, e));
                return;
            }
            self.reload_open_tab_from_disk(&info.0);
        } else {
            let _ = std::fs::remove_file(&info.0);
            if let Some(pos) = self.open_tabs.iter().position(|t| t.path == info.0) {
                self.open_tabs.remove(pos);
                if self.open_tabs.is_empty() {
                    self.active_tab_idx = None;
                } else {
                    self.active_tab_idx = Some(pos.min(self.open_tabs.len() - 1));
                }
            }
        }
        self.refresh_workspace();
        ai_agent::save_ai_threads(&self.ai_assistant.threads);
        self.push_log(LogStream::System, format!("已撤销 AI 对 {} 的修改", info.3));
    }

    fn collect_ai_context(
        &self,
        attach_active_file: bool,
        attach_project_tree: bool,
        attach_rc_resources: bool,
        attach_device_nodes: bool,
    ) -> (String, Vec<String>) {
        let mut ctx_buf = String::new();
        let mut tags = Vec::new();

        if attach_active_file {
            if let Some(tab) = self.active_tab_idx.and_then(|i| self.open_tabs.get(i)) {
                if tab.rc_viewer.is_none() {
                    let rel = self
                        .current_project
                        .as_ref()
                        .and_then(|p| tab.path.strip_prefix(&p.root).ok())
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|| tab.name.clone());
                    tags.push(format!("@{}", tab.name));
                    let preview: String = tab.content.chars().take(12_000).collect();
                    ctx_buf.push_str(&format!(
                        "#### 当前打开文件：`{}`\n```\n{}\n```\n\n",
                        rel, preview
                    ));
                }
            }
        }

        if attach_project_tree {
            if let Some(proj) = &self.current_project {
                tags.push("@项目目录".to_string());
                let mut list = Vec::new();
                fn walk(nodes: &[FileNode], root: &std::path::Path, out: &mut Vec<String>) {
                    for n in nodes {
                        if n.name == "build" || n.name.starts_with('.') {
                            continue;
                        }
                        if n.is_dir {
                            walk(&n.children, root, out);
                        } else if let Ok(rel) = n.path.strip_prefix(root) {
                            out.push(rel.to_string_lossy().replace('\\', "/"));
                        }
                    }
                }
                walk(&self.files, &proj.root, &mut list);
                ctx_buf.push_str(&format!(
                    "#### 项目文件列表 ({})\n{}\n\n",
                    proj.manifest.name,
                    list.join("\n")
                ));
            }
        }

        if attach_rc_resources {
            if let Some(proj) = &self.current_project {
                let rc_path = proj.resources_dir().join("资源.rc");
                if let Ok(arc) = RcArchive::load(&rc_path) {
                    tags.push("@资源.rc".to_string());
                    let mut items = Vec::new();
                    for ent in &arc.entries {
                        if ent.name.eq_ignore_ascii_case("find-colors.txt")
                            || ent.name.eq_ignore_ascii_case("compare-colors.txt")
                        {
                            let body = String::from_utf8_lossy(&ent.data);
                            items.push(format!(
                                "=== {} ===\n{}",
                                ent.name,
                                body.chars().take(1600).collect::<String>()
                            ));
                        } else if rc_archive::is_image_name(&ent.name) {
                            items.push(format!("[图片] ./res/{} ({} B)", ent.name, ent.data.len()));
                        } else {
                            items.push(format!("[资源] ./res/{} ({} B)", ent.name, ent.data.len()));
                        }
                    }
                    if !items.is_empty() {
                        ctx_buf.push_str(&format!("#### 资源.rc 清单\n{}\n\n", items.join("\n")));
                    }
                }
            }
        }

        if attach_device_nodes && !self.selected_serial.is_empty() {
            tags.push("@设备节点".to_string());
            if !self.node_assistant.nodes.is_empty() {
                let mut lines = vec![format!(
                    "最近抓取的设备节点 (displayId={}, 共 {} 个)：",
                    self.node_assistant.display_id,
                    self.node_assistant.nodes.len()
                )];
                let mut shown = 0usize;
                for n in &self.node_assistant.nodes {
                    if !n.clickable
                        && n.text.is_empty()
                        && n.content_desc.is_empty()
                        && n.resource_id.is_empty()
                    {
                        continue;
                    }
                    let cls = n.class_name.rsplit('.').next().unwrap_or(&n.class_name);
                    lines.push(format!(
                        "<{}> id=\"{}\" text=\"{}\" desc=\"{}\" clickable={} center=({},{})",
                        cls, n.resource_id, n.text, n.content_desc, n.clickable, n.center_x, n.center_y
                    ));
                    shown += 1;
                    if shown >= 60 {
                        break;
                    }
                }
                ctx_buf.push_str(&format!("#### 设备 UI 节点\n{}\n\n", lines.join("\n")));
            } else {
                ctx_buf.push_str(&format!(
                    "#### 设备 UI 节点请求\n用户已连接设备 `{}` (displayId={})，请主动调用 `inspect_device` 工具抓取最新实时 UI 节点树。\n\n",
                    self.selected_serial, self.node_assistant.display_id
                ));
            }
        }

        (ctx_buf, tags)
    }

    pub(super) fn show_ai_panel(&mut self, ctx: &egui::Context) {
        if !self.show_ai_panel {
            return;
        }
        let active_file_name = self
            .active_tab_idx
            .and_then(|i| self.open_tabs.get(i))
            .filter(|t| t.rc_viewer.is_none())
            .map(|t| t.name.clone());
        let project_root_ref = self.current_project.as_ref().map(|p| p.root.clone());
        let has_project = project_root_ref.is_some();
        let has_device = !self.selected_serial.is_empty();

        let mut action = AiPanelAction::None;
        egui::SidePanel::right("zed_ai_assistant_panel")
            .default_width(404.0)
            .min_width(300.0)
            .max_width(700.0)
            .resizable(true)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + 0.5, r.top()),
                        Pos2::new(r.left() + 0.5, r.bottom()),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE),
                );
                action = self.ai_assistant.show(
                    ui,
                    active_file_name.as_deref(),
                    project_root_ref.as_deref(),
                    has_project,
                    has_device,
                );
            });

        match action {
            AiPanelAction::None => {}
            AiPanelAction::ClosePanel => {
                self.show_ai_panel = false;
            }
            AiPanelAction::StopGeneration => {
                let tid = self.ai_assistant.active_thread().id.clone();
                crate::core::acp_client::send_acp_cancel(&tid);
                self.ai_assistant.cancel_handle.cancel();
                self.ai_assistant.streaming = false;
            }
            AiPanelAction::TestConnection(model) => {
                ai_agent::spawn_test_connection(model, self.tx.clone(), ctx.clone());
            }
            AiPanelAction::ProbeMcpServer(srv) => {
                ai_agent::spawn_probe_mcp_server(srv, self.tx.clone(), ctx.clone());
            }
            AiPanelAction::RefreshCliAgents => {
                ai_agent::spawn_detect_cli_agents(self.tx.clone(), ctx.clone());
            }
            AiPanelAction::InsertCode(code) => {
                self.insert_code_into_editor(code);
                self.center_view = CenterView::Editor;
            }
            AiPanelAction::ReplaceActiveFile(code) => {
                if self.active_tab_idx.is_none() {
                    if let Some(proj) = &self.current_project {
                        let entry = proj.scripts_dir().join(proj.manifest.language.entry_file());
                        self.open_file(&entry);
                    }
                }
                if let Some(idx) = self.active_tab_idx {
                    let mut replaced_name = None;
                    if let Some(tab) = self.open_tabs.get_mut(idx) {
                        if tab.rc_viewer.is_none() {
                            tab.content = code;
                            replaced_name = Some(tab.name.clone());
                        }
                    }
                    if let Some(tname) = replaced_name {
                        self.center_view = CenterView::Editor;
                        self.push_log(
                            LogStream::System,
                            format!("已将 AI 代码替换至 {}（按 Ctrl+S 保存）", tname),
                        );
                    }
                }
            }
            AiPanelAction::OpenFile(path) => {
                if path.exists() {
                    self.open_file(&path);
                    self.center_view = CenterView::Editor;
                }
            }
            AiPanelAction::KeepFileChange { msg_idx, chg_idx } => {
                self.apply_file_change_keep(msg_idx, chg_idx);
            }
            AiPanelAction::RejectFileChange { msg_idx, chg_idx } => {
                self.apply_file_change_reject(msg_idx, chg_idx);
            }
            AiPanelAction::KeepAllChanges => {
                let pairs: Vec<(usize, usize)> = self
                    .ai_assistant
                    .active_thread()
                    .messages
                    .iter()
                    .enumerate()
                    .flat_map(|(mi, m)| {
                        m.file_changes
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.status == FileChangeStatus::PendingReview)
                            .map(move |(ci, _)| (mi, ci))
                    })
                    .collect();
                for (mi, ci) in pairs {
                    self.apply_file_change_keep(mi, ci);
                }
            }
            AiPanelAction::RejectAllChanges => {
                let pairs: Vec<(usize, usize)> = self
                    .ai_assistant
                    .active_thread()
                    .messages
                    .iter()
                    .enumerate()
                    .flat_map(|(mi, m)| {
                        m.file_changes
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.status == FileChangeStatus::PendingReview)
                            .map(move |(ci, _)| (mi, ci))
                    })
                    .collect();
                for (mi, ci) in pairs.into_iter().rev() {
                    self.apply_file_change_reject(mi, ci);
                }
            }
            AiPanelAction::SendPrompt {
                prompt,
                attach_active_file,
                attach_project_tree,
                attach_rc_resources,
                attach_device_nodes,
                attach_screen_image,
            } => {
                let Some(model) = self.ai_assistant.config.active_model().cloned() else {
                    self.ai_assistant.last_error = Some("未找到可用模型配置".to_string());
                    return;
                };
                let (attached_context, mut tags) = self.collect_ai_context(
                    attach_active_file,
                    attach_project_tree,
                    attach_rc_resources,
                    attach_device_nodes,
                );
                if attach_screen_image && !self.selected_serial.is_empty() {
                    tags.push("@实时画面".to_string());
                }

                let history_snapshot = self.ai_assistant.active_thread().messages.clone();
                let profile = self.ai_assistant.active_thread().profile;
                let thread_id = self.ai_assistant.active_thread().id.clone();

                {
                    let thr = self.ai_assistant.active_thread_mut();
                    if thr.title == "新建对话" || thr.messages.is_empty() {
                        let clean: String = prompt
                            .lines()
                            .next()
                            .unwrap_or(&prompt)
                            .chars()
                            .take(18)
                            .collect();
                        if !clean.trim().is_empty() {
                            thr.title = clean;
                        }
                    }
                    thr.updated_at = now_hms();
                    thr.messages.push(ChatMessage {
                        role: ChatRole::User,
                        text: prompt.clone(),
                        reasoning: String::new(),
                        reasoning_expanded: false,
                        context_tags: tags,
                        tool_calls: Vec::new(),
                        file_changes: Vec::new(),
                        timestamp: now_hms(),
                    });
                    thr.messages.push(ChatMessage {
                        role: ChatRole::Assistant,
                        text: String::new(),
                        reasoning: String::new(),
                        reasoning_expanded: false,
                        context_tags: Vec::new(),
                        tool_calls: Vec::new(),
                        file_changes: Vec::new(),
                        timestamp: now_hms(),
                    });
                }

                self.ai_assistant.streaming = true;
                self.ai_assistant.last_error = None;
                self.ai_assistant.auto_scroll_bottom = true;
                ai_agent::save_ai_threads(&self.ai_assistant.threads);

                let serial_opt = if self.selected_serial.is_empty() {
                    None
                } else {
                    Some(self.selected_serial.clone())
                };

                if self.ai_assistant.config.active_agent_id != "autoplay-builtin" {
                    ai_agent::spawn_cli_agent_turn(
                        self.ai_assistant.config.active_agent_id.clone(),
                        thread_id,
                        prompt,
                        attached_context,
                        attach_screen_image,
                        self.current_project.as_ref().map(|p| p.root.clone()),
                        self.workspace.repo_root.clone(),
                        serial_opt,
                        self.node_assistant.display_id,
                        profile,
                        self.ai_assistant.config.auto_apply_edits,
                        self.ai_assistant.cancel_handle.clone(),
                        self.tx.clone(),
                        ctx.clone(),
                    );
                } else {
                    let req = AiRunRequest {
                        thread_id,
                        model,
                        profile,
                        auto_apply_edits: self.ai_assistant.config.auto_apply_edits,
                        custom_rules: self.ai_assistant.config.custom_rules.clone(),
                        history: history_snapshot,
                        user_prompt: prompt,
                        attached_context,
                        project_root: self.current_project.as_ref().map(|p| p.root.clone()),
                        repo_root: self.workspace.repo_root.clone(),
                        selected_serial: serial_opt,
                        active_display_id: self.node_assistant.display_id,
                        attach_screen_image,
                        mcp_groups: self.ai_assistant.config.mcp_groups.clone(),
                        external_servers: self.ai_assistant.config.mcp_servers.clone(),
                        external_tools: self.ai_assistant.active_external_tools(),
                    };
                    ai_agent::spawn_ai_agent_turn(
                        req,
                        self.ai_assistant.cancel_handle.clone(),
                        self.tx.clone(),
                        ctx.clone(),
                    );
                }
            }
        }
    }
}
