use super::*;

impl AutoPlayIde {
    // ==================== 0. 无边框窗口 8 向边缘拖拽缩放 ====================
    pub(super) fn handle_frameless_resize(&self, ctx: &egui::Context, is_maximized: bool) {
        if is_maximized || self.new_project_modal.open || self.build_project_modal.open {
            return;
        }
        let rect = ctx.screen_rect();
        let edge = 5.0;
        let corner = 11.0;

        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };

        let left = pos.x <= rect.left() + edge;
        let right = pos.x >= rect.right() - edge;
        let top = pos.y <= rect.top() + edge;
        let bottom = pos.y >= rect.bottom() - edge;

        let dir = if pos.x <= rect.left() + corner && pos.y <= rect.top() + corner {
            Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe))
        } else if pos.x >= rect.right() - corner && pos.y <= rect.top() + corner {
            Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw))
        } else if pos.x <= rect.left() + corner && pos.y >= rect.bottom() - corner {
            Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw))
        } else if pos.x >= rect.right() - corner && pos.y >= rect.bottom() - corner {
            Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe))
        } else if left {
            Some((ResizeDirection::West, CursorIcon::ResizeHorizontal))
        } else if right {
            Some((ResizeDirection::East, CursorIcon::ResizeHorizontal))
        } else if top {
            Some((ResizeDirection::North, CursorIcon::ResizeVertical))
        } else if bottom {
            Some((ResizeDirection::South, CursorIcon::ResizeVertical))
        } else {
            None
        };

        if let Some((resize_dir, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.button_pressed(PointerButton::Primary)) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
            }
        }
    }

    // ==================== 1. 现代深海无边框标题栏 (46px) ====================
    pub(super) fn show_title_bar(&mut self, ctx: &egui::Context, is_maximized: bool) {
        egui::TopBottomPanel::top("minimal_title_bar")
            .exact_height(46.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(12, 0)))
            .show(ctx, |ui| {
                let full_rect = ui.max_rect();

                let drag_resp = ui.interact(
                    full_rect,
                    ui.id().with("titlebar_drag_zone"),
                    Sense::click_and_drag(),
                );
                if drag_resp.double_clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
                } else if drag_resp.drag_started_by(PointerButton::Primary) {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }

                ui.painter().line_segment(
                    [
                        Pos2::new(full_rect.left() - 12.0, full_rect.bottom() - 0.5),
                        Pos2::new(full_rect.right() + 12.0, full_rect.bottom() - 0.5),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE),
                );

                ui.horizontal_centered(|ui| {
                    // 左侧：品牌图标 + STUDIO 徽标 + 当前项目胶囊 + 新建/打开快捷入口
                    let (logo_rect, _) =
                        ui.allocate_exact_size(Vec2::splat(25.0), Sense::hover());
                    if let Some(tex) = &self.logo_tex {
                        ui.painter().image(
                            tex.id(),
                            logo_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        theme::paint_glass_pill(
                            ui.painter(),
                            logo_rect,
                            rgba(96, 192, 255, 24),
                            GLASS_BORDER_STRONG,
                            7,
                            true,
                        );
                        paint_icon(
                            ui.painter(),
                            logo_rect.shrink(4.5),
                            Icon::Play,
                            ACCENT_ICE,
                        );
                    }

                    ui.add_space(3.0);
                    ui.label(
                        RichText::new("AutoPlay")
                            .strong()
                            .size(13.5)
                            .color(TEXT_BRIGHT),
                    );
                    egui::Frame::NONE
                        .fill(rgba(96, 192, 255, 20))
                        .stroke(Stroke::new(1.0_f32, rgba(96, 192, 255, 55)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(4, 1))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("STUDIO")
                                    .size(8.8)
                                    .strong()
                                    .color(ACCENT_ICE),
                            );
                        });

                    if let Some(proj) = &self.current_project {
                        ui.add_space(2.0);
                        egui::Frame::NONE
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(7, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&proj.manifest.name)
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                            });
                    }

                    ui.add_space(6.0);
                    if quiet_toolbar_button(ui, Icon::PlusFolder, "新建项目", true)
                        .on_hover_text("创建标准结构自动化项目 (Ctrl+N)")
                        .clicked()
                    {
                        self.new_project_modal
                            .open_with_default_dir(&self.workspace.repo_root);
                    }
                    if quiet_toolbar_button(ui, Icon::FolderOpen, "打开", true)
                        .on_hover_text("打开已有项目文件夹")
                        .clicked()
                    {
                        self.open_project_via_dialog();
                    }

                    ui.add_space(10.0);

                    // 中央：Apple Liquid Glass 悬浮命令胶囊
                    let capsule_frame = egui::Frame::NONE
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                let online: Vec<&DeviceInfo> = self
                                    .devices
                                    .iter()
                                    .filter(|d| d.state == "device")
                                    .collect();
                                let current_dev =
                                    online.iter().find(|d| d.serial == self.selected_serial);
                                let dot_color = if current_dev.is_some() {
                                    STATUS_GREEN
                                } else {
                                    TEXT_MUTED
                                };
                                let (dot_r, _) =
                                    ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter().circle_filled(dot_r.center(), 3.2, dot_color);

                                let selected_label = current_dev
                                    .map(|d| format!("{}  ({} · API {})", d.model, d.abi, d.sdk_int))
                                    .unwrap_or_else(|| "未检测到在线设备".to_string());

                                let mut newly_selected: Option<String> = None;
                                egui::ComboBox::from_id_salt("minimal_device_combo")
                                    .width(195.0)
                                    .selected_text(
                                        RichText::new(selected_label)
                                            .size(11.5)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .show_ui(ui, |ui| {
                                        if online.is_empty() {
                                            ui.label(
                                                RichText::new("请启动模拟器或连接 USB 调试")
                                                    .size(11.5)
                                                    .color(TEXT_MUTED),
                                            );
                                        } else {
                                            for d in &online {
                                                let text = format!(
                                                    "{} ({} · API {})",
                                                    d.model, d.abi, d.sdk_int
                                                );
                                                if ui
                                                    .selectable_label(
                                                        self.selected_serial == d.serial,
                                                        RichText::new(text).size(11.5),
                                                    )
                                                    .clicked()
                                                {
                                                    newly_selected = Some(d.serial.clone());
                                                }
                                            }
                                        }
                                        ui.separator();
                                        ui.horizontal(|ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.net_adb_input)
                                                    .desired_width(115.0)
                                                    .font(egui::FontId::monospace(10.5))
                                                    .hint_text("IP:5555"),
                                            );
                                            if ui.small_button("连接").clicked()
                                                && !self.net_adb_input.trim().is_empty()
                                            {
                                                let addr = self.net_adb_input.trim().to_string();
                                                let tx_c = self.tx.clone();
                                                let ctx_c = ctx.clone();
                                                thread::spawn(move || {
                                                    let msg = adb::adb_connect(&addr)
                                                        .unwrap_or_else(|e| e);
                                                    let _ = tx_c.send(IdeEvent::Log(LogEntry {
                                                        ts: now_hms(),
                                                        stream: LogStream::System,
                                                        text: format!("ADB 连接 {}: {}", addr, msg),
                                                    }));
                                                    let _ = tx_c.send(IdeEvent::DevicesUpdated(
                                                        adb::list_devices(),
                                                    ));
                                                    ctx_c.request_repaint();
                                                });
                                            }
                                            if ui.small_button("重启").on_hover_text("重启 ADB 服务").clicked() {
                                                let tx_c = self.tx.clone();
                                                let ctx_c = ctx.clone();
                                                thread::spawn(move || {
                                                    let _ = adb::adb_restart_server();
                                                    let _ = tx_c.send(IdeEvent::DevicesUpdated(
                                                        adb::list_devices(),
                                                    ));
                                                    ctx_c.request_repaint();
                                                });
                                            }
                                        });
                                    });
                                if let Some(s) = newly_selected {
                                    self.selected_serial = s;
                                }

                                if icon_button(
                                    ui,
                                    Icon::Refresh,
                                    22.0,
                                    self.refreshing_devices,
                                    "刷新 ADB 设备",
                                )
                                .clicked()
                                {
                                    self.refresh_devices(ctx);
                                }

                                let (d1, _) =
                                    ui.allocate_exact_size(Vec2::new(6.0, 14.0), Sense::hover());
                                ui.painter().line_segment(
                                    [
                                        Pos2::new(d1.center().x, d1.top()),
                                        Pos2::new(d1.center().x, d1.bottom()),
                                    ],
                                    Stroke::new(1.0_f32, HAIRLINE),
                                );

                                if !self.is_running {
                                    let can_run = !self.selected_serial.is_empty()
                                        && self.current_project.is_some();
                                    if action_pill_button(
                                        ui,
                                        Icon::Play,
                                        "运行项目",
                                        RUN_FILL,
                                        RUN_FILL_HOVER,
                                        can_run,
                                    )
                                    .on_hover_text("仅推送脚本 / 界面 / 资源并立即运行 (F5)；首次调试请先点击「同步资源」")
                                    .clicked()
                                    {
                                        self.run_active_project(ctx);
                                    }
                                } else if action_pill_button(
                                    ui,
                                    Icon::Stop,
                                    if self.running_kind == "build" {
                                        "停止构建"
                                    } else if self.running_kind == "sync" {
                                        "同步中"
                                    } else {
                                        "停止"
                                    },
                                    STOP_FILL,
                                    STOP_FILL_HOVER,
                                    self.running_kind != "sync",
                                )
                                .clicked()
                                {
                                    runner::stop_running_task(&self.running_task, &self.tx, ctx);
                                }

                                if quiet_toolbar_button(
                                    ui,
                                    Icon::Layers,
                                    "同步资源",
                                    !self.is_running && !self.selected_serial.is_empty(),
                                )
                                .on_hover_text("将引擎 autoplay、DEX、UIHost APK、全部 .so 与 OCR 模型一次性推送到当前设备")
                                .clicked()
                                {
                                    self.sync_runtime_resources(ctx);
                                }

                                let is_dirty = self
                                    .active_tab_idx
                                    .and_then(|i| self.open_tabs.get(i))
                                    .map(|t| t.is_dirty())
                                    .unwrap_or(false);
                                if quiet_toolbar_button(ui, Icon::Save, "保存", is_dirty)
                                    .on_hover_text("保存当前文件 (Ctrl+S)")
                                    .clicked()
                                {
                                    self.save_active_tab();
                                }

                                if quiet_toolbar_button(
                                    ui,
                                    Icon::Package,
                                    "打包",
                                    !self.is_running && self.current_project.is_some(),
                                )
                                .on_hover_text("打包为独立二进制（完整/热更新）或自定义 Android APK (Ctrl+Shift+B)")
                                .clicked()
                                {
                                    self.open_pack_modal();
                                }

                                let (d2, _) =
                                    ui.allocate_exact_size(Vec2::new(6.0, 14.0), Sense::hover());
                                ui.painter().line_segment(
                                    [
                                        Pos2::new(d2.center().x, d2.top()),
                                        Pos2::new(d2.center().x, d2.bottom()),
                                    ],
                                    Stroke::new(1.0_f32, HAIRLINE),
                                );

                                let color_active = self.center_view == CenterView::ColorAssistant;
                                if quiet_toolbar_button_state(
                                    ui,
                                    Icon::Crosshair,
                                    "图色调试",
                                    true,
                                    color_active,
                                )
                                .on_hover_text("在中央编辑区打开「图色调试」窗口（取色 / 找色 / 框选找图 / OCR）")
                                .clicked()
                                {
                                    self.color_tab_open = true;
                                    self.center_view = CenterView::ColorAssistant;
                                    if !self.selected_serial.is_empty() {
                                        let s = self.selected_serial.clone();
                                        self.inspector.request_list_displays(&s, &self.tx, ctx);
                                        if self.color_assistant.snapshots.is_empty() {
                                            self.pending_color_capture = true;
                                            let rr = self.workspace.repo_root.clone();
                                            let did = self.color_assistant.display_id;
                                            self.inspector.request_capture(&rr, &s, did, &self.tx, ctx);
                                        }
                                    }
                                }

                                let node_active = self.center_view == CenterView::NodeAssistant;
                                if quiet_toolbar_button_state(
                                    ui,
                                    Icon::Blocks,
                                    "节点调试",
                                    true,
                                    node_active,
                                )
                                .on_hover_text("在中央编辑区打开「节点调试」窗口（抓取 UI 节点树 / 生成 uiacc 代码）")
                                .clicked()
                                {
                                    self.node_tab_open = true;
                                    self.center_view = CenterView::NodeAssistant;
                                    if !self.selected_serial.is_empty() {
                                        let s = self.selected_serial.clone();
                                        self.inspector.request_list_displays(&s, &self.tx, ctx);
                                        if self.node_assistant.nodes.is_empty() {
                                            let rr = self.workspace.repo_root.clone();
                                            self.inspector.request_dump_nodes(&rr, &s, &self.tx, ctx);
                                        }
                                    }
                                }

                                let ui_design_active = self.center_view == CenterView::Editor
                                    && self
                                        .active_tab_idx
                                        .and_then(|i| self.open_tabs.get(i))
                                        .map(|t| t.ui_designer.is_some() && t.ui_mode == UiTabMode::Design)
                                        .unwrap_or(false);
                                if quiet_toolbar_button_state(
                                    ui,
                                    Icon::PanelBottom,
                                    "界面设计",
                                    self.current_project.is_some(),
                                    ui_design_active,
                                )
                                .on_hover_text("打开可视化拖拽界面设计器，直接生成 界面.ui 的 XML")
                                .clicked()
                                {
                                    self.open_visual_ui_designer();
                                }

                                let scrcpy_alive = self.inspector.scrcpy.is_running();
                                let has_dev = !self.selected_serial.is_empty();
                                let scrcpy_clicked = if scrcpy_alive {
                                    action_pill_button(
                                        ui,
                                        Icon::Device,
                                        "停止投屏",
                                        STOP_FILL,
                                        STOP_FILL_HOVER,
                                        true,
                                    )
                                    .on_hover_text("关闭当前正在运行的 scrcpy 投屏窗口")
                                    .clicked()
                                } else {
                                    quiet_toolbar_button(ui, Icon::Device, "scrcpy", has_dev)
                                        .on_hover_text("一键启动内置 scrcpy 60FPS 实时投屏窗口")
                                        .clicked()
                                };
                                if scrcpy_clicked {
                                    let dev_model = self
                                        .devices
                                        .iter()
                                        .find(|d| d.serial == self.selected_serial)
                                        .map(|d| d.model.clone())
                                        .unwrap_or_default();
                                    let s = self.selected_serial.clone();
                                    let tx = self.tx.clone();
                                    self.inspector.toggle_scrcpy(&s, &dev_model, &tx);
                                }
                            });
                        });
                    let cap_r = capsule_frame.response.rect;
                    ui.painter().rect_stroke(
                        cap_r,
                        CornerRadius::same(10),
                        Stroke::new(1.0_f32, GLASS_BORDER),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().line_segment(
                        [
                            Pos2::new(cap_r.left() + 10.0, cap_r.top() + 0.8),
                            Pos2::new(cap_r.right() - 10.0, cap_r.top() + 0.8),
                        ],
                        Stroke::new(1.0_f32, GLASS_SPECULAR),
                    );

                    // 右侧：面板开关 + 自定义窗口控制
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        if window_control_button(ui, Icon::Close, true, "关闭").clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        if window_control_button(
                            ui,
                            if is_maximized {
                                Icon::WinRestore
                            } else {
                                Icon::WinMaximize
                            },
                            false,
                            if is_maximized { "向下还原" } else { "最大化" },
                        )
                        .clicked()
                        {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
                        }
                        if window_control_button(ui, Icon::WinMinimize, false, "最小化").clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }

                        let (div_r, _) =
                            ui.allocate_exact_size(Vec2::new(12.0, 14.0), Sense::hover());
                        ui.painter().line_segment(
                            [
                                Pos2::new(div_r.center().x, div_r.top()),
                                Pos2::new(div_r.center().x, div_r.bottom()),
                            ],
                            Stroke::new(1.0_f32, HAIRLINE),
                        );

                        if icon_button(
                            ui,
                            Icon::SidebarRight,
                            24.0,
                            self.show_ai_panel,
                            "切换右侧 AI 助手面板 (Ctrl+Shift+A)",
                        )
                        .clicked()
                        {
                            self.show_ai_panel = !self.show_ai_panel;
                        }
                        if icon_button(
                            ui,
                            Icon::PanelBottom,
                            24.0,
                            self.show_bottom_panel,
                            "切换底部输出面板",
                        )
                        .clicked()
                        {
                            self.show_bottom_panel = !self.show_bottom_panel;
                        }
                        if icon_button(
                            ui,
                            Icon::SidebarLeft,
                            24.0,
                            self.show_sidebar,
                            "切换左侧边栏",
                        )
                        .clicked()
                        {
                            self.show_sidebar = !self.show_sidebar;
                        }
                    });
                });
            });
    }

    // ==================== 5. 底部现代工作台状态栏 (26px) ====================
    pub(super) fn show_status_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("minimal_status_bar")
            .exact_height(26.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(12, 0)))
            .show(ctx, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() - 12.0, r.top() + 0.5),
                        Pos2::new(r.right() + 12.0, r.top() + 0.5),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE),
                );

                ui.horizontal_centered(|ui| {
                    let dev = self
                        .devices
                        .iter()
                        .find(|d| d.serial == self.selected_serial && d.state == "device");
                    egui::Frame::NONE
                        .fill(if dev.is_some() {
                            rgba(48, 214, 152, 20)
                        } else {
                            GLASS_CARD
                        })
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::symmetric(6, 1))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                let (dr, _) =
                                    ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                                ui.painter().circle_filled(
                                    dr.center(),
                                    3.0,
                                    if dev.is_some() {
                                        STATUS_GREEN
                                    } else {
                                        TEXT_MUTED
                                    },
                                );
                                if let Some(d) = dev {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {} · {}×{} · {}%",
                                            d.model, d.abi, d.width, d.height, d.battery
                                        ))
                                        .size(10.5)
                                        .color(TEXT_PRIMARY),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("未连接设备")
                                            .size(10.5)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                        });

                    ui.add_space(6.0);
                    let lsp_col = if self.lsp.online { STATUS_GREEN } else { ACCENT_ICE };
                    ui.label(
                        RichText::new(format!("● {}", self.lsp.status_label))
                            .size(10.5)
                            .color(lsp_col),
                    );

                    ui.add_space(6.0);
                    let total_diags: usize = self.lsp_diagnostics.values().map(|v| v.len()).sum();
                    let diag_text = if total_diags > 0 {
                        format!("⚠ 问题 {}", total_diags)
                    } else {
                        "✓ 0 问题".to_string()
                    };
                    if ui
                        .add(
                            egui::Label::new(
                                RichText::new(diag_text)
                                    .size(10.5)
                                    .color(if total_diags > 0 {
                                        STATUS_AMBER
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_text("点击打开底部「问题」诊断列表")
                        .clicked()
                    {
                        self.show_bottom_panel = true;
                        self.bottom_tab = BottomTab::Problems;
                    }

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(&self.status_text)
                            .size(10.8)
                            .color(if self.is_running {
                                STATUS_GREEN
                            } else {
                                TEXT_MUTED
                            }),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let lang_label = self
                            .current_project
                            .as_ref()
                            .map(|p| p.manifest.language.label())
                            .unwrap_or("LuaJIT 2.1");
                        egui::Frame::NONE
                            .fill(rgba(96, 192, 255, 18))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(lang_label)
                                        .size(10.2)
                                        .strong()
                                        .color(ACCENT_ICE),
                                );
                            });
                        ui.add_space(8.0);
                        ui.label(RichText::new("UTF-8").size(10.5).color(TEXT_MUTED));
                        ui.add_space(8.0);
                        let zoom_pct = ((self.editor_assist.font_size
                            / editor::DEFAULT_EDITOR_FONT_SIZE)
                            * 100.0)
                            .round() as i32;
                        if ui
                            .add(
                                egui::Label::new(
                                    RichText::new(format!("{}%", zoom_pct))
                                        .monospace()
                                        .size(10.5)
                                        .color(if zoom_pct != 100 {
                                            ACCENT_ICE
                                        } else {
                                            TEXT_MUTED
                                        }),
                                )
                                .sense(Sense::click()),
                            )
                            .on_hover_text("编辑器缩放比例（Ctrl+滚轮调节，点击重置为 100%）")
                            .clicked()
                        {
                            self.editor_assist.font_size = editor::DEFAULT_EDITOR_FONT_SIZE;
                        }
                        if self.active_tab_idx.is_some() {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(format!(
                                    "Ln {}, Col {}",
                                    self.editor_assist.cursor_line.max(1),
                                    self.editor_assist.cursor_col.max(1)
                                ))
                                .monospace()
                                .size(10.8)
                                .color(TEXT_SECONDARY),
                            );
                        }
                    });
                });
            });
    }
}
