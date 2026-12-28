use super::*;

impl AutoPlayIde {
    // ==================== 6. 中央区域：编辑器 / 欢迎页 + 底部输出面板 ====================
    pub(super) fn show_center_workbench(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_EDITOR))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;

                if self.show_bottom_panel {
                    let max_h = (ui.available_height() * 0.75).max(200.0);
                    self.bottom_panel_height = self.bottom_panel_height.clamp(120.0, max_h);

                    egui::TopBottomPanel::bottom("minimal_output_panel")
                        .exact_height(self.bottom_panel_height)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
                        .show_inside(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;

                            // 顶部 6px 平滑拖拽调高句柄（彻底解决拉上去自动弹回底部的问题！）
                            let (drag_rect, drag_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 6.0),
                                Sense::drag().union(Sense::click()),
                            );
                            if drag_resp.hovered() || drag_resp.dragged() {
                                ctx.set_cursor_icon(CursorIcon::ResizeVertical);
                            }
                            if drag_resp.dragged() {
                                let dy = drag_resp.drag_delta().y;
                                self.bottom_panel_height =
                                    (self.bottom_panel_height - dy).clamp(120.0, max_h);
                            }
                            if drag_resp.double_clicked() {
                                self.bottom_panel_height = if self.bottom_panel_height > 320.0 {
                                    230.0
                                } else {
                                    (max_h * 0.85).max(360.0)
                                };
                            }
                            let handle_col = if drag_resp.dragged() {
                                ACCENT_ICE
                            } else if drag_resp.hovered() {
                                GLASS_BORDER_STRONG
                            } else {
                                HAIRLINE
                            };
                            ui.painter().line_segment(
                                [
                                    Pos2::new(drag_rect.left(), drag_rect.top() + 1.0),
                                    Pos2::new(drag_rect.right(), drag_rect.top() + 1.0),
                                ],
                                Stroke::new(
                                    if drag_resp.hovered() || drag_resp.dragged() {
                                        2.0_f32
                                    } else {
                                        1.0_f32
                                    },
                                    handle_col,
                                ),
                            );

                            // 底部面板四栏目切换栏：输出 / 终端 / 问题 / 函数功能
                            egui::Frame::NONE
                                .inner_margin(Margin::symmetric(14, 0))
                                .show(ui, |ui| {
                                    ui.set_height(32.0);
                                    ui.horizontal_centered(|ui| {
                                        ui.spacing_mut().item_spacing.x = 14.0;
                                        let diag_total: usize =
                                            self.lsp_diagnostics.values().map(|v| v.len()).sum();
                                        for (tab, base_label) in [
                                            (BottomTab::Output, "输出"),
                                            (BottomTab::Terminal, "终端"),
                                            (BottomTab::Problems, "问题"),
                                            (BottomTab::ApiDoc, "函数功能"),
                                        ] {
                                            let label_s = if tab == BottomTab::Problems
                                                && diag_total > 0
                                            {
                                                format!("问题 ({})", diag_total)
                                            } else {
                                                base_label.to_string()
                                            };
                                            let active = self.bottom_tab == tab;
                                            let col = if active {
                                                TEXT_BRIGHT
                                            } else {
                                                TEXT_SECONDARY
                                            };
                                            let g = ui.painter().layout_no_wrap(
                                                label_s.clone(),
                                                egui::FontId::proportional(11.5),
                                                col,
                                            );
                                            let (tr, tresp) = ui.allocate_exact_size(
                                                Vec2::new(g.size().x + 8.0, 32.0),
                                                Sense::click(),
                                            );
                                            let draw_col = if active || tresp.hovered() {
                                                TEXT_BRIGHT
                                            } else {
                                                TEXT_SECONDARY
                                            };
                                            let g2 = ui.painter().layout_no_wrap(
                                                label_s,
                                                egui::FontId::proportional(11.5),
                                                draw_col,
                                            );
                                            ui.painter().galley(
                                                Pos2::new(
                                                    tr.center().x - g2.size().x * 0.5,
                                                    tr.center().y - g2.size().y * 0.5,
                                                ),
                                                g2,
                                                draw_col,
                                            );
                                            if active {
                                                ui.painter().line_segment(
                                                    [
                                                        Pos2::new(tr.left() + 1.0, tr.bottom() - 1.5),
                                                        Pos2::new(tr.right() - 1.0, tr.bottom() - 1.5),
                                                    ],
                                                    Stroke::new(2.0_f32, ACCENT_ICE),
                                                );
                                            }
                                            if tresp.clicked() {
                                                self.bottom_tab = tab;
                                            }
                                        }

                                        if self.bottom_tab == BottomTab::Output {
                                            let pill_col = if self.is_running {
                                                STATUS_GREEN
                                            } else {
                                                TEXT_MUTED
                                            };
                                            let (dr, _) = ui.allocate_exact_size(
                                                Vec2::splat(8.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().circle_filled(dr.center(), 2.8, pill_col);
                                            ui.label(
                                                RichText::new(&self.status_text)
                                                    .size(11.0)
                                                    .color(pill_col),
                                            );
                                        } else if self.bottom_tab == BottomTab::Terminal {
                                            let col = if self.term_running {
                                                STATUS_AMBER
                                            } else {
                                                TEXT_MUTED
                                            };
                                            ui.label(
                                                RichText::new(if self.term_running {
                                                    "命令执行中..."
                                                } else {
                                                    "PowerShell"
                                                })
                                                .size(10.5)
                                                .color(col),
                                            );
                                        } else if let Some(api) = &self.selected_api {
                                            ui.label(
                                                RichText::new(&api.name)
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(ACCENT_ICE),
                                            );
                                        }

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if icon_button(
                                                    ui,
                                                    Icon::Close,
                                                    22.0,
                                                    false,
                                                    "关闭底部面板",
                                                )
                                                .clicked()
                                                {
                                                    self.show_bottom_panel = false;
                                                }
                                                match self.bottom_tab {
                                                    BottomTab::Output => {
                                                        if icon_button(
                                                            ui,
                                                            Icon::Trash,
                                                            22.0,
                                                            false,
                                                            "清空日志",
                                                        )
                                                        .clicked()
                                                        {
                                                            self.logs.clear();
                                                        }
                                                        ui.add_space(4.0);
                                                        for (flag, label) in [
                                                            (&mut self.auto_scroll, "自动滚底"),
                                                            (&mut self.only_errors, "仅错误"),
                                                        ] {
                                                            let on = *flag;
                                                            let col = if on {
                                                                TEXT_BRIGHT
                                                            } else {
                                                                TEXT_MUTED
                                                            };
                                                            let g = ui.painter().layout_no_wrap(
                                                                label.to_string(),
                                                                egui::FontId::proportional(11.0),
                                                                col,
                                                            );
                                                            let (pr, presp) = ui.allocate_exact_size(
                                                                Vec2::new(g.size().x + 14.0, 21.0),
                                                                Sense::click(),
                                                            );
                                                            if on {
                                                                theme::paint_glass_pill(
                                                                    ui.painter(),
                                                                    pr,
                                                                    GLASS_ACTIVE,
                                                                    GLASS_BORDER,
                                                                    6,
                                                                    false,
                                                                );
                                                            } else if presp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    pr,
                                                                    CornerRadius::same(6),
                                                                    GLASS_HOVER,
                                                                );
                                                            }
                                                            ui.painter().galley(
                                                                Pos2::new(
                                                                    pr.center().x - g.size().x * 0.5,
                                                                    pr.center().y - g.size().y * 0.5,
                                                                ),
                                                                g,
                                                                col,
                                                            );
                                                            if presp.clicked() {
                                                                *flag = !*flag;
                                                            }
                                                        }
                                                    }
                                                    BottomTab::Terminal => {
                                                        if icon_button(
                                                            ui,
                                                            Icon::Trash,
                                                            22.0,
                                                            false,
                                                            "清空终端",
                                                        )
                                                        .clicked()
                                                        {
                                                            self.term_logs.clear();
                                                        }
                                                        if self.term_running
                                                            && icon_button(
                                                                ui,
                                                                Icon::Stop,
                                                                22.0,
                                                                false,
                                                                "终止当前命令 (Ctrl+C)",
                                                            )
                                                            .clicked()
                                                        {
                                                            runner::stop_terminal_command(
                                                                &self.term_pid,
                                                                &self.tx,
                                                                ctx,
                                                            );
                                                            self.term_running = false;
                                                        }
                                                    }
                                                    BottomTab::Problems => {
                                                        let cnt: usize = self
                                                            .lsp_diagnostics
                                                            .values()
                                                            .map(|v| v.len())
                                                            .sum();
                                                        ui.label(
                                                            RichText::new(format!("共 {} 条诊断", cnt))
                                                                .size(10.5)
                                                                .color(TEXT_MUTED),
                                                        );
                                                    }
                                                    BottomTab::ApiDoc => {
                                                        if let Some(api) = self.selected_api.clone() {
                                                            let g = ui.painter().layout_no_wrap(
                                                                "插入代码".to_string(),
                                                                egui::FontId::proportional(11.0),
                                                                TEXT_BRIGHT,
                                                            );
                                                            let (br, bresp) = ui.allocate_exact_size(
                                                                Vec2::new(g.size().x + 16.0, 22.0),
                                                                Sense::click(),
                                                            );
                                                            theme::paint_glass_pill(
                                                                ui.painter(),
                                                                br,
                                                                if bresp.hovered() {
                                                                    GLASS_ACTIVE
                                                                } else {
                                                                    GLASS_CARD
                                                                },
                                                                GLASS_BORDER_STRONG,
                                                                6,
                                                                bresp.hovered(),
                                                            );
                                                            ui.painter().galley(
                                                                br.center() - g.size() * 0.5,
                                                                g,
                                                                TEXT_BRIGHT,
                                                            );
                                                            if bresp.clicked() {
                                                                self.insert_code_into_editor(
                                                                    api.insert_code.to_string(),
                                                                );
                                                            }

                                                            let cg = ui.painter().layout_no_wrap(
                                                                "复制示例".to_string(),
                                                                egui::FontId::proportional(11.0),
                                                                TEXT_SECONDARY,
                                                            );
                                                            let (cr, cresp) = ui.allocate_exact_size(
                                                                Vec2::new(cg.size().x + 16.0, 22.0),
                                                                Sense::click(),
                                                            );
                                                            if cresp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    cr,
                                                                    CornerRadius::same(6),
                                                                    GLASS_HOVER,
                                                                );
                                                            }
                                                            ui.painter().galley(
                                                                cr.center() - cg.size() * 0.5,
                                                                cg,
                                                                TEXT_SECONDARY,
                                                            );
                                                            if cresp.clicked() {
                                                                ctx.copy_text(
                                                                    api.example.to_string(),
                                                                );
                                                                self.push_log(
                                                                    LogStream::System,
                                                                    format!(
                                                                        "已复制 {} 使用示例到剪贴板",
                                                                        api.name
                                                                    ),
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                            },
                                        );
                                    });
                                });

                            let sep = ui
                                .allocate_exact_size(
                                    Vec2::new(ui.available_width(), 1.0),
                                    Sense::hover(),
                                )
                                .0;
                            ui.painter().rect_filled(sep, 0.0, HAIRLINE);

                            match self.bottom_tab {
                                BottomTab::Output => {
                                    egui::ScrollArea::vertical()
                                        .id_salt("minimal_console_scroll")
                                        .auto_shrink([false, false])
                                        .stick_to_bottom(self.auto_scroll)
                                        .show(ui, |ui| {
                                            egui::Frame::NONE
                                                .inner_margin(Margin::symmetric(14, 9))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(ui.available_width());
                                                    for entry in &self.logs {
                                                        if self.only_errors
                                                            && entry.stream != LogStream::Stderr
                                                        {
                                                            continue;
                                                        }
                                                        let col = match entry.stream {
                                                            LogStream::Stdout => TEXT_PRIMARY,
                                                            LogStream::Stderr => STATUS_RED,
                                                            LogStream::System => TEXT_SECONDARY,
                                                        };
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.label(
                                                                RichText::new(&entry.ts)
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(TEXT_MUTED),
                                                            );
                                                            ui.label(
                                                                RichText::new(&entry.text)
                                                                    .monospace()
                                                                    .size(12.0)
                                                                    .color(col),
                                                            );
                                                        });
                                                    }
                                                });
                                        });
                                }
                                BottomTab::Terminal => {
                                    let avail_h = ui.available_height();
                                    let input_bar_h = 34.0;
                                    egui::ScrollArea::vertical()
                                        .id_salt("interactive_term_scroll")
                                        .auto_shrink([false, false])
                                        .max_height((avail_h - input_bar_h - 1.0).max(40.0))
                                        .stick_to_bottom(true)
                                        .show(ui, |ui| {
                                            egui::Frame::NONE
                                                .inner_margin(Margin::symmetric(14, 8))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(ui.available_width());
                                                    for entry in &self.term_logs {
                                                        let col = match entry.stream {
                                                            LogStream::Stdout => TEXT_PRIMARY,
                                                            LogStream::Stderr => STATUS_RED,
                                                            LogStream::System => ACCENT_ICE,
                                                        };
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&entry.text)
                                                                    .monospace()
                                                                    .size(12.0)
                                                                    .color(col),
                                                            )
                                                            .wrap()
                                                            .selectable(true),
                                                        );
                                                    }
                                                });
                                        });

                                    let tsep = ui
                                        .allocate_exact_size(
                                            Vec2::new(ui.available_width(), 1.0),
                                            Sense::hover(),
                                        )
                                        .0;
                                    ui.painter().rect_filled(tsep, 0.0, HAIRLINE);

                                    // 底部真实 Windows PowerShell 交互命令输入栏（完整路径 PS C:\... >）
                                    let mut run_cmd_now = false;
                                    egui::Frame::NONE
                                        .fill(BG_EDITOR)
                                        .inner_margin(Margin::symmetric(12, 6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let prompt_str =
                                                    format!("PS {}>", self.term_cwd.display());
                                                ui.label(
                                                    RichText::new(&prompt_str)
                                                        .monospace()
                                                        .size(12.0)
                                                        .color(TEXT_PRIMARY),
                                                );
                                                let te_resp = ui.add(
                                                    egui::TextEdit::singleline(&mut self.term_input)
                                                        .font(egui::FontId::monospace(12.0))
                                                        .frame(false)
                                                        .desired_width((ui.available_width() - 58.0).max(120.0))
                                                        .hint_text("输入 PowerShell / adb / scrcpy 命令，回车执行"),
                                                );
                                                if te_resp.has_focus() {
                                                    if ui.input(|i| i.key_pressed(egui::Key::ArrowUp))
                                                        && !self.term_history.is_empty()
                                                    {
                                                        let next = match self.term_history_idx {
                                                            None => self.term_history.len() - 1,
                                                            Some(idx) => idx.saturating_sub(1),
                                                        };
                                                        self.term_history_idx = Some(next);
                                                        self.term_input =
                                                            self.term_history[next].clone();
                                                    } else if ui
                                                        .input(|i| i.key_pressed(egui::Key::ArrowDown))
                                                    {
                                                        if let Some(idx) = self.term_history_idx {
                                                            if idx + 1 < self.term_history.len() {
                                                                self.term_history_idx = Some(idx + 1);
                                                                self.term_input =
                                                                    self.term_history[idx + 1]
                                                                        .clone();
                                                            } else {
                                                                self.term_history_idx = None;
                                                                self.term_input.clear();
                                                            }
                                                        }
                                                    } else if ui.input(|i| {
                                                        i.modifiers.ctrl && i.key_pressed(egui::Key::C)
                                                    }) && self.term_running
                                                    {
                                                        runner::stop_terminal_command(
                                                            &self.term_pid,
                                                            &self.tx,
                                                            ctx,
                                                        );
                                                        self.term_running = false;
                                                    }
                                                }
                                                if te_resp.lost_focus()
                                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                                {
                                                    run_cmd_now = true;
                                                    te_resp.request_focus();
                                                }
                                                let rg = ui.painter().layout_no_wrap(
                                                    "执行".to_string(),
                                                    egui::FontId::proportional(11.0),
                                                    TEXT_BRIGHT,
                                                );
                                                let (rr, rresp) = ui.allocate_exact_size(
                                                    Vec2::new(48.0, 22.0),
                                                    Sense::click(),
                                                );
                                                theme::paint_glass_pill(
                                                    ui.painter(),
                                                    rr,
                                                    if rresp.hovered() {
                                                        GLASS_ACTIVE
                                                    } else {
                                                        GLASS_CARD
                                                    },
                                                    GLASS_BORDER,
                                                    6,
                                                    false,
                                                );
                                                ui.painter().galley(
                                                    rr.center() - rg.size() * 0.5,
                                                    rg,
                                                    TEXT_BRIGHT,
                                                );
                                                if rresp.clicked() {
                                                    run_cmd_now = true;
                                                }
                                            });
                                        });
                                    if run_cmd_now {
                                        self.execute_terminal_input(ctx);
                                    }
                                }
                                BottomTab::Problems => {
                                    let mut jump_target: Option<(PathBuf, usize)> = None;
                                    egui::ScrollArea::vertical()
                                        .id_salt("lsp_problems_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            egui::Frame::NONE
                                                .inner_margin(Margin::symmetric(14, 9))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(ui.available_width());
                                                    let mut rows: Vec<(PathBuf, DiagnosticItem)> = Vec::new();
                                                    if let Some(tab) = self.active_tab_idx.and_then(|i| self.open_tabs.get(i)) {
                                                        if tab.name.ends_with(".lua") {
                                                            for d in lua_lsp::instant_syntax_diagnostics(&tab.content) {
                                                                rows.push((tab.path.clone(), d));
                                                            }
                                                        }
                                                    }
                                                    for (p, list) in &self.lsp_diagnostics {
                                                        for d in list {
                                                            rows.push((p.clone(), d.clone()));
                                                        }
                                                    }
                                                    if rows.is_empty() {
                                                        ui.label(
                                                            RichText::new("✓ 当前工作区无 Lua 语法或语义错误")
                                                                .size(12.0)
                                                                .color(STATUS_GREEN),
                                                        );
                                                    } else {
                                                        for (p, d) in rows {
                                                            let fname = p
                                                                .file_name()
                                                                .map(|s| s.to_string_lossy().to_string())
                                                                .unwrap_or_default();
                                                            let col = match d.severity {
                                                                DiagSeverity::Error => STATUS_RED,
                                                                DiagSeverity::Warning => STATUS_AMBER,
                                                                DiagSeverity::Info => ACCENT_ICE,
                                                            };
                                                            let label = format!(
                                                                "[{}] {}:{}  {}",
                                                                d.source, fname, d.line, d.message
                                                            );
                                                            if ui
                                                                .selectable_label(
                                                                    false,
                                                                    RichText::new(label)
                                                                        .monospace()
                                                                        .size(11.5)
                                                                        .color(col),
                                                                )
                                                                .clicked()
                                                            {
                                                                jump_target = Some((p, d.line));
                                                            }
                                                        }
                                                    }
                                                });
                                        });
                                    if let Some((p, line)) = jump_target {
                                        self.open_file(&p);
                                        if let Some(tab) = self.active_tab_idx.and_then(|i| self.open_tabs.get(i)) {
                                            self.editor_assist.pending_cursor_char =
                                                Some(editor::char_idx_of_line(&tab.content, line));
                                        }
                                    }
                                }
                                BottomTab::ApiDoc => {
                                    egui::ScrollArea::vertical()
                                        .id_salt("api_doc_scroll")
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            egui::Frame::NONE
                                                .inner_margin(Margin::symmetric(16, 12))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(ui.available_width());
                                                    if let Some(api) = self.selected_api.clone() {
                                                        ui.spacing_mut().item_spacing.y = 8.0;

                                                        // 标题行 + 模块标签 + 签名
                                                        ui.horizontal_wrapped(|ui| {
                                                            egui::Frame::NONE
                                                                .fill(GLASS_ACTIVE)
                                                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                                                                .corner_radius(CornerRadius::same(5))
                                                                .inner_margin(Margin::symmetric(7, 2))
                                                                .show(ui, |ui| {
                                                                    ui.label(
                                                                        RichText::new(&api.module)
                                                                            .monospace()
                                                                            .size(10.5)
                                                                            .strong()
                                                                            .color(ACCENT_ICE),
                                                                    );
                                                                });
                                                            ui.label(
                                                                RichText::new(&api.name)
                                                                    .monospace()
                                                                    .size(13.0)
                                                                    .strong()
                                                                    .color(TEXT_BRIGHT),
                                                            );
                                                            ui.label(
                                                                RichText::new(format!("— {}", api.summary))
                                                                    .size(11.5)
                                                                    .color(TEXT_SECONDARY),
                                                            );
                                                        });

                                                        // 函数签名卡片
                                                        egui::Frame::NONE
                                                            .fill(BG_EDITOR)
                                                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                                            .corner_radius(CornerRadius::same(7))
                                                            .inner_margin(Margin::symmetric(10, 7))
                                                            .show(ui, |ui| {
                                                                ui.set_min_width(ui.available_width());
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(&api.signature)
                                                                            .monospace()
                                                                            .size(11.5)
                                                                            .color(ACCENT_ICE),
                                                                    )
                                                                    .wrap()
                                                                    .selectable(true),
                                                                );
                                                            });

                                                        // 参数说明表
                                                        if !api.params.is_empty() {
                                                            ui.label(
                                                                RichText::new("参数说明")
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(TEXT_PRIMARY),
                                                            );
                                                            egui::Frame::NONE
                                                                .fill(GLASS_CARD)
                                                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                                                .corner_radius(CornerRadius::same(7))
                                                                .inner_margin(Margin::symmetric(10, 7))
                                                                .show(ui, |ui| {
                                                                    ui.set_min_width(ui.available_width());
                                                                    egui::Grid::new("api_doc_params_grid")
                                                                        .num_columns(3)
                                                                        .spacing([16.0, 5.0])
                                                                        .show(ui, |ui| {
                                                                            for p in &api.params {
                                                                                ui.label(
                                                                                    RichText::new(&p.name)
                                                                                        .monospace()
                                                                                        .size(11.5)
                                                                                        .strong()
                                                                                        .color(STATUS_GREEN),
                                                                                );
                                                                                ui.label(
                                                                                    RichText::new(&p.ty)
                                                                                        .monospace()
                                                                                        .size(11.0)
                                                                                        .color(ACCENT_LILAC),
                                                                                );
                                                                                ui.add(
                                                                                    egui::Label::new(
                                                                                        RichText::new(&p.desc)
                                                                                            .size(11.5)
                                                                                            .color(TEXT_PRIMARY),
                                                                                    )
                                                                                    .wrap(),
                                                                                );
                                                                                ui.end_row();
                                                                            }
                                                                        });
                                                                });
                                                        }

                                                        // 返回值
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.label(
                                                                RichText::new("返回值:")
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(TEXT_PRIMARY),
                                                            );
                                                            ui.label(
                                                                RichText::new(&api.returns)
                                                                    .monospace()
                                                                    .size(11.5)
                                                                    .color(STATUS_AMBER),
                                                            );
                                                        });

                                                        // 使用示例（带 Lua 语法高亮）
                                                        ui.label(
                                                            RichText::new("使用示例")
                                                                .size(11.0)
                                                                .strong()
                                                                .color(TEXT_PRIMARY),
                                                        );
                                                        egui::Frame::NONE
                                                            .fill(BG_EDITOR)
                                                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                                            .corner_radius(CornerRadius::same(7))
                                                            .inner_margin(Margin::symmetric(10, 8))
                                                            .show(ui, |ui| {
                                                                ui.set_min_width(ui.available_width());
                                                                let job = highlight_lua(
                                                                    &api.example,
                                                                    12.0,
                                                                );
                                                                ui.add(
                                                                    egui::Label::new(job)
                                                                        .selectable(true),
                                                                );
                                                            });
                                                    } else {
                                                        ui.add_space(28.0);
                                                        ui.vertical_centered(|ui| {
                                                            ui.label(
                                                                RichText::new("在左侧「API」分类列表中双击任意函数")
                                                                    .size(12.5)
                                                                    .strong()
                                                                    .color(TEXT_PRIMARY),
                                                            );
                                                            ui.add_space(4.0);
                                                            ui.label(
                                                                RichText::new("即可在此处查看完整函数签名、详细参数表与可直接运行的 Lua 使用示例")
                                                                    .size(11.5)
                                                                    .color(TEXT_MUTED),
                                                            );
                                                        });
                                                    }
                                                });
                                        });
                                }
                            }
                        });
                }

                self.show_editor_area(ui);
            });
    }
}
