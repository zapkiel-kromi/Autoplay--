use super::*;

impl AutoPlayIde {
    pub(super) fn show_editor_area(&mut self, ui: &mut egui::Ui) {
        let mut close_idx: Option<usize> = None;
        let mut select_idx: Option<usize> = None;

        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_height(26.0);
                ui.set_min_width(ui.available_width());
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (idx, tab) in self.open_tabs.iter().enumerate() {
                        let is_active = self.center_view == CenterView::Editor
                            && self.active_tab_idx == Some(idx);
                        let is_dirty = tab.is_dirty();

                        let galley = ui.painter().layout_no_wrap(
                            tab.name.clone(),
                            egui::FontId::proportional(12.0),
                            if is_active {
                                TEXT_BRIGHT
                            } else {
                                TEXT_SECONDARY
                            },
                        );
                        let tab_w = (galley.size().x + 54.0).max(106.0);
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(tab_w, 26.0), Sense::click());

                        let tab_hovered = resp.hovered()
                            || ui
                                .ctx()
                                .pointer_hover_pos()
                                .map(|p| rect.contains(p))
                                .unwrap_or(false);

                        if ui.is_rect_visible(rect) {
                            let (tab_icon, icon_col) = if tab.name.ends_with(".rc") {
                                (Icon::Package, STATUS_AMBER)
                            } else if tab.name.ends_with(".ui") || tab.name.ends_with(".xml") {
                                (Icon::CodeFile, ACCENT_LILAC)
                            } else {
                                (Icon::CodeFile, ACCENT_ICE)
                            };
                            if is_active {
                                theme::paint_glass_pill(
                                    ui.painter(),
                                    rect,
                                    GLASS_ACTIVE,
                                    GLASS_BORDER_STRONG,
                                    8,
                                    true,
                                );
                                ui.painter().line_segment(
                                    [
                                        Pos2::new(rect.left() + 8.0, rect.bottom() - 1.0),
                                        Pos2::new(rect.right() - 8.0, rect.bottom() - 1.0),
                                    ],
                                    Stroke::new(2.0_f32, icon_col),
                                );
                            } else if tab_hovered {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(8),
                                    GLASS_HOVER,
                                );
                            }

                            let icon_r = Rect::from_center_size(
                                Pos2::new(rect.left() + 14.0, rect.center().y),
                                Vec2::splat(13.0),
                            );
                            paint_icon(ui.painter(), icon_r, tab_icon, icon_col);

                            ui.painter().galley(
                                Pos2::new(
                                    rect.left() + 26.0,
                                    rect.center().y - galley.size().y * 0.5,
                                ),
                                galley,
                                if is_active {
                                    TEXT_BRIGHT
                                } else {
                                    TEXT_SECONDARY
                                },
                            );
                        }

                        let close_rect = Rect::from_center_size(
                            Pos2::new(rect.right() - 13.0, rect.center().y),
                            Vec2::splat(16.0),
                        );
                        let close_resp = ui.interact(
                            close_rect,
                            ui.id().with(("close_tab", &tab.path)),
                            Sense::click(),
                        );
                        if close_resp.hovered() {
                            ui.painter()
                                .rect_filled(close_rect, CornerRadius::same(5), GLASS_CAPSULE);
                        }
                        if is_dirty && !tab_hovered && !close_resp.hovered() {
                            ui.painter()
                                .circle_filled(close_rect.center(), 3.0, STATUS_AMBER);
                        } else if is_active || tab_hovered || close_resp.hovered() {
                            paint_icon(
                                ui.painter(),
                                close_rect.shrink(4.0),
                                Icon::Close,
                                if close_resp.hovered() {
                                    Color32::WHITE
                                } else {
                                    TEXT_SECONDARY
                                },
                            );
                        }

                        if close_resp.clicked() {
                            close_idx = Some(idx);
                        } else if resp.clicked() {
                            select_idx = Some(idx);
                        }
                    }

                    // 中央大屏工具标签页：「图色调试」与「节点调试」（点击顶部按钮后动态新建，可随时关闭）
                    if self.color_tab_open {
                        let act = self.center_view == CenterView::ColorAssistant;
                        let g = ui.painter().layout_no_wrap(
                            "图色调试".to_string(),
                            egui::FontId::proportional(11.5),
                            if act { TEXT_BRIGHT } else { TEXT_SECONDARY },
                        );
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 44.0, 26.0), Sense::click());
                        if act {
                            theme::paint_glass_pill(ui.painter(), r, GLASS_ACTIVE, ACCENT_ICE, 8, true);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, CornerRadius::same(8), GLASS_HOVER);
                        }
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(Pos2::new(r.left() + 13.0, r.center().y), Vec2::splat(12.0)),
                            Icon::Crosshair,
                            if act { ACCENT_ICE } else { TEXT_SECONDARY },
                        );
                        ui.painter().galley(
                            Pos2::new(r.left() + 24.0, r.center().y - g.size().y * 0.5),
                            g,
                            if act { TEXT_BRIGHT } else { TEXT_SECONDARY },
                        );
                        let cr = Rect::from_center_size(Pos2::new(r.right() - 11.0, r.center().y), Vec2::splat(14.0));
                        let cresp = ui.interact(cr, ui.id().with("close_color_tab"), Sense::click());
                        if act || resp.hovered() || cresp.hovered() {
                            paint_icon(ui.painter(), cr.shrink(3.5), Icon::Close, TEXT_SECONDARY);
                        }
                        if cresp.clicked() {
                            self.color_tab_open = false;
                            if act {
                                self.center_view = CenterView::Editor;
                            }
                        } else if resp.clicked() {
                            self.center_view = CenterView::ColorAssistant;
                            if !self.selected_serial.is_empty() {
                                let s = self.selected_serial.clone();
                                let ctx_c = ui.ctx().clone();
                                self.inspector.request_list_displays(&s, &self.tx, &ctx_c);
                            }
                        }
                    }

                    if self.node_tab_open {
                        let act = self.center_view == CenterView::NodeAssistant;
                        let g = ui.painter().layout_no_wrap(
                            "节点调试".to_string(),
                            egui::FontId::proportional(11.5),
                            if act { TEXT_BRIGHT } else { TEXT_SECONDARY },
                        );
                        let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 44.0, 26.0), Sense::click());
                        if act {
                            theme::paint_glass_pill(ui.painter(), r, GLASS_ACTIVE, ACCENT_ICE, 8, true);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(r, CornerRadius::same(8), GLASS_HOVER);
                        }
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(Pos2::new(r.left() + 13.0, r.center().y), Vec2::splat(12.0)),
                            Icon::Blocks,
                            if act { ACCENT_LILAC } else { TEXT_SECONDARY },
                        );
                        ui.painter().galley(
                            Pos2::new(r.left() + 24.0, r.center().y - g.size().y * 0.5),
                            g,
                            if act { TEXT_BRIGHT } else { TEXT_SECONDARY },
                        );
                        let cr = Rect::from_center_size(Pos2::new(r.right() - 11.0, r.center().y), Vec2::splat(14.0));
                        let cresp = ui.interact(cr, ui.id().with("close_node_tab"), Sense::click());
                        if act || resp.hovered() || cresp.hovered() {
                            paint_icon(ui.painter(), cr.shrink(3.5), Icon::Close, TEXT_SECONDARY);
                        }
                        if cresp.clicked() {
                            self.node_tab_open = false;
                            if act {
                                self.center_view = CenterView::Editor;
                            }
                        } else if resp.clicked() {
                            self.center_view = CenterView::NodeAssistant;
                            if !self.selected_serial.is_empty() {
                                let s = self.selected_serial.clone();
                                let ctx_c = ui.ctx().clone();
                                self.inspector.request_list_displays(&s, &self.tx, &ctx_c);
                            }
                        }
                    }
                });
            });

        let sep = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        if let Some(i) = select_idx {
            self.active_tab_idx = Some(i);
            self.center_view = CenterView::Editor;
        }
        if let Some(i) = close_idx {
            self.open_tabs.remove(i);
            self.active_tab_idx = if self.open_tabs.is_empty() {
                None
            } else {
                Some(i.min(self.open_tabs.len() - 1))
            };
        }

        // 分发全屏「图色助手」与「节点助手」视图
        if self.center_view == CenterView::ColorAssistant {
            let proj_res = self.current_project.as_ref().map(|p| p.resources_dir());
            let has_dev = !self.selected_serial.is_empty();
            let tx = self.tx.clone();
            match self.color_assistant.show(ui, proj_res.as_deref(), has_dev, &tx) {
                ColorAssistantAction::None => {}
                ColorAssistantAction::CaptureScreen => {
                    self.pending_color_capture = true;
                    let rr = self.workspace.repo_root.clone();
                    let s = self.selected_serial.clone();
                    let did = self.color_assistant.display_id;
                    let ctx_c = ui.ctx().clone();
                    self.inspector.request_capture(&rr, &s, did, &self.tx, &ctx_c);
                }
                ColorAssistantAction::RefreshDisplays => {
                    let s = self.selected_serial.clone();
                    let ctx_c = ui.ctx().clone();
                    self.inspector.request_list_displays(&s, &self.tx, &ctx_c);
                }
                ColorAssistantAction::InsertCode(code) => {
                    self.insert_code_into_editor(code);
                    self.center_view = CenterView::Editor;
                }
                ColorAssistantAction::RefreshProjectFiles => {
                    self.refresh_workspace();
                }
            }
            return;
        }

        if self.center_view == CenterView::NodeAssistant {
            let dev_model = self
                .devices
                .iter()
                .find(|d| d.serial == self.selected_serial)
                .map(|d| d.model.clone())
                .unwrap_or_default();
            let has_dev = !self.selected_serial.is_empty();
            let loading = self.inspector.loading_nodes;
            let tx = self.tx.clone();
            match self.node_assistant.show(ui, &dev_model, has_dev, loading, &tx) {
                NodeAssistantAction::None => {}
                NodeAssistantAction::RefreshSnapshot => {
                    self.inspector.display_id = self.node_assistant.display_id;
                    let rr = self.workspace.repo_root.clone();
                    let s = self.selected_serial.clone();
                    let ctx_c = ui.ctx().clone();
                    self.inspector.request_dump_nodes(&rr, &s, &self.tx, &ctx_c);
                }
                NodeAssistantAction::RefreshDisplays => {
                    let s = self.selected_serial.clone();
                    let ctx_c = ui.ctx().clone();
                    self.inspector.request_list_displays(&s, &self.tx, &ctx_c);
                }
                NodeAssistantAction::InsertCode(code) => {
                    self.insert_code_into_editor(code);
                    self.center_view = CenterView::Editor;
                }
            }
            return;
        }

        if let Some(idx) = self.active_tab_idx {
            if idx < self.open_tabs.len() {
                // 若当前标签是 .rc 资源包容器，渲染可视化资源管理器（类文件夹网格 + 预览）
                if self.open_tabs[idx].rc_viewer.is_some() {
                    let tx = self.tx.clone();
                    let rc_act = {
                        let rv = self.open_tabs[idx].rc_viewer.as_mut().unwrap();
                        rv.show(ui, &tx)
                    };
                    if let RcViewerAction::InsertCode(code) = rc_act {
                        // 自动切到已打开的 Lua 编辑器标签并插入代码
                        if let Some(lua_idx) = self
                            .open_tabs
                            .iter()
                            .position(|t| t.rc_viewer.is_none() && t.name.ends_with(".lua"))
                        {
                            self.active_tab_idx = Some(lua_idx);
                        }
                        self.insert_code_into_editor(code);
                    }
                    return;
                }

                // 若当前标签是 .ui 界面文件，顶部提供「可视化设计 / XML 源码 / 静态 UI 使用方法」三模式切换条
                if self.open_tabs[idx].ui_designer.is_some() {
                    let mut switch_mode: Option<UiTabMode> = None;
                    egui::Frame::NONE
                        .fill(BG_SIDEBAR)
                        .inner_margin(Margin::symmetric(12, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let cur_mode = self.open_tabs[idx].ui_mode;
                                for (target_mode, lbl) in [
                                    (UiTabMode::Design, "🎨 可视化拖拽设计"),
                                    (UiTabMode::Xml, "</> XML 源码"),
                                    (UiTabMode::Guide, "📖 静态 UI 使用方法"),
                                ] {
                                    let act = cur_mode == target_mode;
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(lbl).size(11.0).color(if act {
                                                    TEXT_BRIGHT
                                                } else {
                                                    TEXT_SECONDARY
                                                }),
                                            )
                                            .fill(if act { GLASS_ACTIVE } else { Color32::TRANSPARENT })
                                            .stroke(if act {
                                                Stroke::new(1.0_f32, ACCENT_LILAC)
                                            } else {
                                                Stroke::NONE
                                            })
                                            .corner_radius(CornerRadius::same(6)),
                                        )
                                        .clicked()
                                        && !act
                                    {
                                        switch_mode = Some(target_mode);
                                    }
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(&self.open_tabs[idx].rel_display)
                                                .monospace()
                                                .size(10.5)
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            });
                        });
                    let msep = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
                        .0;
                    ui.painter().rect_filled(msep, 0.0, HAIRLINE);

                    let active_dev_res = self.active_device_resolution();
                    if let Some(new_mode) = switch_mode {
                        let tab = &mut self.open_tabs[idx];
                        // 离开可视化设计器前先同步最新 XML
                        if tab.ui_mode == UiTabMode::Design {
                            if let Some(d) = tab.ui_designer.as_mut() {
                                if d.dirty {
                                    tab.content = d.doc.to_xml();
                                    d.dirty = false;
                                }
                            }
                        }
                        // 从 XML 源码进入可视化设计器时重新解析最新源码
                        if new_mode == UiTabMode::Design && tab.ui_mode == UiTabMode::Xml {
                            let stem = tab
                                .path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("界面");
                            tab.ui_designer = Some(UiDesignerState::from_xml_text(
                                &tab.content,
                                stem,
                                active_dev_res,
                            ));
                        }
                        tab.ui_mode = new_mode;
                    }

                    if self.open_tabs[idx].ui_mode == UiTabMode::Guide {
                        let fname = self.open_tabs[idx].name.clone();
                        let g_act = self.open_tabs[idx].ui_guide.show(ui, &fname);
                        if let StaticUiGuideAction::InsertLuaCode(code) = g_act {
                            if let Some(lua_idx) = self
                                .open_tabs
                                .iter()
                                .position(|t| t.rc_viewer.is_none() && t.name.ends_with(".lua"))
                            {
                                self.active_tab_idx = Some(lua_idx);
                            }
                            self.insert_code_into_editor(code);
                        }
                        return;
                    }

                    if self.open_tabs[idx].ui_mode == UiTabMode::Design {
                        let fname = self.open_tabs[idx].name.clone();
                        let tx = self.tx.clone();
                        let ui_act = {
                            let d = self.open_tabs[idx].ui_designer.as_mut().unwrap();
                            d.show(ui, &fname, active_dev_res, &tx)
                        };
                        match ui_act {
                            UiDesignerAction::None => {}
                            UiDesignerAction::SyncXml { xml, save_disk } => {
                                let tab = &mut self.open_tabs[idx];
                                tab.content = xml;
                                if save_disk {
                                    if let Ok(()) = workspace::write_file(&tab.path, &tab.content) {
                                        tab.saved_content = tab.content.clone();
                                        let name = tab.name.clone();
                                        self.push_log(
                                            LogStream::System,
                                            format!("已生成并保存可视化界面 XML -> {}", name),
                                        );
                                    }
                                }
                            }
                            UiDesignerAction::InsertLuaCode(code) => {
                                if let Some(lua_idx) = self
                                    .open_tabs
                                    .iter()
                                    .position(|t| t.rc_viewer.is_none() && t.name.ends_with(".lua"))
                                {
                                    self.active_tab_idx = Some(lua_idx);
                                }
                                self.insert_code_into_editor(code);
                            }
                        }
                        return;
                    }
                }

                let tab_path = self.open_tabs[idx].path.clone();
                let tab_rel = self.open_tabs[idx].rel_display.clone();
                let is_lua = tab_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.eq_ignore_ascii_case("lua"))
                    .unwrap_or(false);

                // 合并内置零延迟语法诊断 + 后台 LuaLS 语义诊断
                let mut diags: Vec<DiagnosticItem> = if is_lua {
                    lua_lsp::instant_syntax_diagnostics(&self.open_tabs[idx].content)
                } else {
                    Vec::new()
                };
                if let Some(lsp_list) = self.lsp_diagnostics.get(&tab_path) {
                    diags.extend(lsp_list.iter().cloned());
                }

                let proj_root = self.current_project.as_ref().map(|p| p.root.clone());
                let action = {
                    let tab = &mut self.open_tabs[idx];
                    editor::show_code_editor(
                        ui,
                        &tab_path,
                        &tab_rel,
                        &mut tab.content,
                        &mut tab.undo,
                        &diags,
                        proj_root.as_deref(),
                        &self.project_symbols,
                        &mut self.editor_assist,
                    )
                };

                if action.content_changed {
                    self.lsp
                        .sync_document(&tab_path, &self.open_tabs[idx].content);
                }
                if let Some((ln0, cl0)) = action.request_lsp_completion {
                    self.pending_lsp_comp_req =
                        self.lsp.request_completion(&tab_path, ln0, cl0);
                }
                if let Some(msg) = action.toast_msg {
                    self.push_log(LogStream::System, msg);
                }
                if let Some(api) = action.open_api_doc {
                    self.selected_api = Some(api);
                    self.show_bottom_panel = true;
                    self.bottom_tab = BottomTab::ApiDoc;
                }
                if let Some((jump_path, line)) = action.jump_to_file {
                    self.open_file(&jump_path);
                    if let Some(t) = self.active_tab_idx.and_then(|i| self.open_tabs.get(i)) {
                        self.editor_assist.pending_cursor_char =
                            Some(editor::char_idx_of_line(&t.content, line));
                    }
                }
                return;
            }
        }

        // 现代旗舰工作台欢迎页（无打开标签或无项目时）
        let mut open_recent: Option<PathBuf> = None;
        let mut trigger_new = false;
        let mut trigger_open = false;
        let mut trigger_color = false;
        let mut trigger_node = false;
        let mut trigger_ai = false;

        ui.centered_and_justified(|ui| {
            ui.allocate_ui(Vec2::new(430.0, 420.0), |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(tex) = &self.logo_tex {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(74.0), Sense::hover());
                        ui.painter().circle_filled(
                            r.center(),
                            42.0,
                            rgba(96, 192, 255, 16),
                        );
                        ui.painter().image(
                            tex.id(),
                            r,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        ui.add_space(10.0);
                    }
                    ui.label(
                        RichText::new("AutoPlay Studio")
                            .size(23.0)
                            .strong()
                            .color(TEXT_BRIGHT),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("原生多模态 AI 助手 · 静态可视化 UI · 图色节点调试 · 四架构 AOT 编译")
                            .size(11.5)
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(20.0);

                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 10.0) * 0.5;
                        if text_glass_button(ui, "+ 新建自动化项目", true, w).clicked() {
                            trigger_new = true;
                        }
                        ui.add_space(10.0);
                        if text_glass_button(ui, "打开项目...", false, w).clicked() {
                            trigger_open = true;
                        }
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let qw = (ui.available_width() - 12.0) / 3.0;
                        for (idx, (ic, title, col)) in [
                            (Icon::Crosshair, "图色调试", ACCENT_ICE),
                            (Icon::Blocks, "节点调试", ACCENT_LILAC),
                            (Icon::Sparkles, "AI 脚本助手", STATUS_GREEN),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            if idx > 0 {
                                ui.add_space(6.0);
                            }
                            let (qr, qresp) =
                                ui.allocate_exact_size(Vec2::new(qw, 32.0), Sense::click());
                            theme::paint_glass_pill(
                                ui.painter(),
                                qr,
                                if qresp.hovered() {
                                    GLASS_ACTIVE
                                } else {
                                    GLASS_CARD
                                },
                                if qresp.hovered() {
                                    GLASS_BORDER_STRONG
                                } else {
                                    HAIRLINE
                                },
                                8,
                                qresp.hovered(),
                            );
                            let tg = ui.painter().layout_no_wrap(
                                title.to_string(),
                                egui::FontId::proportional(11.2),
                                if qresp.hovered() {
                                    TEXT_BRIGHT
                                } else {
                                    TEXT_PRIMARY
                                },
                            );
                            let total_w = 15.0 + tg.size().x;
                            let sx = qr.center().x - total_w * 0.5;
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(sx + 5.5, qr.center().y),
                                    Vec2::splat(12.5),
                                ),
                                ic,
                                col,
                            );
                            ui.painter().galley(
                                Pos2::new(sx + 15.5, qr.center().y - tg.size().y * 0.5),
                                tg,
                                TEXT_BRIGHT,
                            );
                            if qresp.clicked() {
                                match idx {
                                    0 => trigger_color = true,
                                    1 => trigger_node = true,
                                    _ => trigger_ai = true,
                                }
                            }
                        }
                    });

                    if !self.recent_projects.is_empty() {
                        ui.add_space(20.0);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                            ui.label(
                                RichText::new("最近打开的项目")
                                    .size(10.8)
                                    .strong()
                                    .color(TEXT_SECONDARY),
                            );
                        });
                        ui.add_space(6.0);
                        for p in self.recent_projects.iter().take(4) {
                            let name = p
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| p.display().to_string());
                            let (r, resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 36.0),
                                Sense::click(),
                            );
                            theme::paint_glass_pill(
                                ui.painter(),
                                r,
                                if resp.hovered() {
                                    GLASS_ACTIVE
                                } else {
                                    GLASS_CARD
                                },
                                if resp.hovered() {
                                    GLASS_BORDER_STRONG
                                } else {
                                    HAIRLINE
                                },
                                8,
                                resp.hovered(),
                            );
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(r.left() + 15.0, r.center().y),
                                    Vec2::splat(13.5),
                                ),
                                Icon::Folder,
                                ACCENT_ICE,
                            );
                            let ng = ui.painter().layout_no_wrap(
                                name,
                                egui::FontId::proportional(12.0),
                                TEXT_BRIGHT,
                            );
                            let pg = ui.painter().layout_no_wrap(
                                p.to_string_lossy().to_string(),
                                egui::FontId::monospace(9.8),
                                TEXT_MUTED,
                            );
                            ui.painter().galley(
                                Pos2::new(r.left() + 29.0, r.top() + 5.0),
                                ng,
                                TEXT_BRIGHT,
                            );
                            ui.painter().galley(
                                Pos2::new(r.left() + 29.0, r.top() + 20.0),
                                pg,
                                TEXT_MUTED,
                            );
                            if resp.clicked() {
                                open_recent = Some(p.clone());
                            }
                            ui.add_space(4.0);
                        }
                    }
                });
            });
        });

        if trigger_new {
            self.new_project_modal
                .open_with_default_dir(&self.workspace.repo_root);
        }
        if trigger_open {
            self.open_project_via_dialog();
        }
        if trigger_color {
            self.color_tab_open = true;
            self.center_view = CenterView::ColorAssistant;
        }
        if trigger_node {
            self.node_tab_open = true;
            self.center_view = CenterView::NodeAssistant;
        }
        if trigger_ai {
            self.show_ai_panel = true;
        }
        if let Some(p) = open_recent {
            match project::open_project(&p) {
                Ok(proj) => self.activate_project(proj),
                Err(e) => self.push_log(LogStream::Stderr, e),
            }
        }
    }
}
