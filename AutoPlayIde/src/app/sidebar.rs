use super::*;

impl AutoPlayIde {
    // ==================== 2. 最左侧极简 Activity Rail (46px) ====================
    pub(super) fn show_activity_bar(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("minimal_activity_bar")
            .exact_width(46.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let r = ui.max_rect();
                ui.painter().line_segment(
                    [
                        Pos2::new(r.right() - 0.5, r.top()),
                        Pos2::new(r.right() - 0.5, r.bottom()),
                    ],
                    Stroke::new(1.0_f32, HAIRLINE),
                );

                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(6.0);

                for (mode, icon, tip) in [
                    (SidebarMode::Explorer, Icon::Files, "项目资源管理器"),
                    (SidebarMode::Api, Icon::Blocks, "API"),
                    (SidebarMode::Build, Icon::Package, "编译与产物"),
                    (SidebarMode::Guide, Icon::Book, "使用教程与快捷键"),
                ] {
                    let active = self.show_sidebar && self.sidebar_mode == mode;
                    if activity_bar_button(ui, icon, active, tip).clicked() {
                        if active {
                            self.show_sidebar = false;
                        } else {
                            self.sidebar_mode = mode;
                            self.show_sidebar = true;
                        }
                    }
                }

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                    ui.add_space(6.0);
                    if activity_bar_button(
                        ui,
                        Icon::Terminal,
                        self.show_bottom_panel,
                        "输出控制台",
                    )
                    .clicked()
                    {
                        self.show_bottom_panel = !self.show_bottom_panel;
                    }
                    if activity_bar_button(
                        ui,
                        Icon::Sparkles,
                        self.show_ai_panel,
                        "AI 脚本助手 (Zed Agent · 右侧面板)",
                    )
                    .clicked()
                    {
                        self.show_ai_panel = !self.show_ai_panel;
                    }
                });
            });
    }

    // ==================== 3. 左侧项目资源管理器 / 片段 / 构建 ====================
    pub(super) fn show_sidebar(&mut self, ctx: &egui::Context) {
        if !self.show_sidebar {
            return;
        }
        egui::SidePanel::left("minimal_sidebar")
            .default_width(256.0)
            .min_width(195.0)
            .max_width(520.0)
            .resizable(true)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                match self.sidebar_mode {
                    SidebarMode::Explorer => self.show_explorer_view(ui),
                    SidebarMode::Api => self.show_api_view(ui),
                    SidebarMode::Build => self.show_build_view(ui, ctx),
                    SidebarMode::Guide => self.show_guide_view(ui),
                }
            });
    }

    fn show_guide_view(&mut self, ui: &mut egui::Ui) {
        match guide::show_guide_sidebar(ui, &mut self.guide_state) {
            GuideAction::None => {}
            GuideAction::InsertCode(code) => {
                self.insert_code_into_editor(code);
            }
            GuideAction::OpenUsageDoc => {
                let mut candidates = Vec::new();
                if let Some(ed) = crate::core::state::exe_dir() {
                    candidates.push(ed.join("docs").join("USAGE.md"));
                }
                candidates.push(
                    crate::core::state::ide_root(&self.workspace.repo_root)
                        .join("docs")
                        .join("USAGE.md"),
                );
                candidates.push(self.workspace.repo_root.join("docs").join("USAGE.md"));
                if let Some(doc_path) = candidates.into_iter().find(|p| p.exists()) {
                    self.open_file(&doc_path);
                } else {
                    self.push_log(LogStream::Stderr, "未找到 docs/USAGE.md 文档文件");
                }
            }
        }
    }

    fn show_explorer_view(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(14, 0))
            .show(ui, |ui| {
                ui.set_height(38.0);
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("项目资源管理器")
                            .size(11.5)
                            .strong()
                            .color(TEXT_BRIGHT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Icon::Refresh, 22.0, false, "刷新项目目录").clicked() {
                            self.refresh_workspace();
                        }
                        if self.current_project.is_some() {
                            if icon_button(ui, Icon::PlusFolder, 22.0, false, "在项目中新建文件夹")
                                .clicked()
                            {
                                if let Some(proj) = &self.current_project {
                                    self.expanded_dirs.insert(proj.scripts_dir());
                                    self.creating_entry =
                                        Some((proj.scripts_dir(), CreateKind::Folder));
                                    self.new_entry_name.clear();
                                }
                            }
                            if icon_button(ui, Icon::PlusFile, 22.0, false, "在「脚本」新建 Lua")
                                .clicked()
                            {
                                if let Some(proj) = &self.current_project {
                                    self.expanded_dirs.insert(proj.scripts_dir());
                                    self.creating_entry =
                                        Some((proj.scripts_dir(), CreateKind::Script));
                                    self.new_entry_name.clear();
                                }
                            }
                        }
                    });
                });
            });

        let sep = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        let Some(proj) = self.current_project.clone() else {
            // 未打开项目时的侧边栏引导
            egui::Frame::NONE
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.label(
                        RichText::new("尚未打开自动化项目")
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.label(
                        RichText::new("创建项目后将自动生成 脚本 / 资源(.rc) / 界面 / 四架构动态库 目录结构。")
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    let w = ui.available_width();
                    if text_glass_button(ui, "+ 新建项目", true, w).clicked() {
                        self.new_project_modal
                            .open_with_default_dir(&self.workspace.repo_root);
                    }
                    if text_glass_button(ui, "打开已有项目", false, w).clicked() {
                        self.open_project_via_dialog();
                    }
                });
            return;
        };

        // 当前项目头信息卡片
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(GLASS_CARD)
                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&proj.manifest.name)
                                    .size(11.5)
                                    .strong()
                                    .color(TEXT_BRIGHT),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    egui::Frame::NONE
                                        .fill(rgba(96, 192, 255, 20))
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(proj.manifest.language.short_badge())
                                                    .monospace()
                                                    .size(9.5)
                                                    .strong()
                                                    .color(ACCENT_ICE),
                                            );
                                        });
                                },
                            );
                        });
                    });
            });

        // 内联新建文件/资源输入框
        if let Some((parent_dir, kind)) = self.creating_entry.clone() {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    let hint = match kind {
                        CreateKind::Script => "新脚本名 (如 login.lua)",
                        CreateKind::ResourceRc => "新资源名 (如 首页.rc)",
                        CreateKind::UiXml => "新界面名 (如 设置.ui)",
                        CreateKind::Folder => "新文件夹名称",
                        CreateKind::GenericFile => "新文件名称",
                    };
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.new_entry_name)
                                .desired_width(ui.available_width() - 32.0)
                                .hint_text(hint),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            let mut name = self.new_entry_name.trim().to_string();
                            self.creating_entry = None;
                            self.new_entry_name.clear();
                            if !name.is_empty() {
                                // 自动补全后缀，方便用户直接输模块名或资源名
                                if kind == CreateKind::Script && !name.contains('.') {
                                    name.push('.');
                                    name.push_str(proj.manifest.language.default_ext());
                                } else if kind == CreateKind::ResourceRc && !name.contains('.') {
                                    name.push_str(".rc");
                                } else if kind == CreateKind::UiXml && !name.contains('.') {
                                    name.push_str(".ui");
                                }
                                let is_dir = kind == CreateKind::Folder;
                                match workspace::create_entry(&parent_dir, &name, is_dir) {
                                    Ok(created) => {
                                        self.expanded_dirs.insert(parent_dir);
                                        self.refresh_workspace();
                                        if !is_dir {
                                            self.open_file(&created);
                                        }
                                        self.push_log(
                                            LogStream::System,
                                            format!("已创建: {}", name),
                                        );
                                    }
                                    Err(e) => self.push_log(LogStream::Stderr, e),
                                }
                            }
                        } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.creating_entry = None;
                            self.new_entry_name.clear();
                        }
                        if icon_button(ui, Icon::Close, 20.0, false, "取消").clicked() {
                            self.creating_entry = None;
                            self.new_entry_name.clear();
                        }
                    });
                });
        }

        let active_path = self
            .active_tab_idx
            .and_then(|i| self.open_tabs.get(i))
            .map(|t| t.path.clone());
        let dirty_paths: HashSet<PathBuf> = self
            .open_tabs
            .iter()
            .filter(|t| t.is_dirty())
            .map(|t| t.path.clone())
            .collect();

        let mut to_open: Option<PathBuf> = None;
        let mut to_delete: Option<PathBuf> = None;
        let mut to_toggle_dir: Option<PathBuf> = None;
        let mut to_create: Option<(PathBuf, CreateKind)> = None;
        let mut to_import_so_abi: Option<String> = None;

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    self.render_file_tree_rows(
                        ui,
                        &proj,
                        &self.files,
                        0,
                        active_path.as_ref(),
                        &dirty_paths,
                        &mut to_open,
                        &mut to_delete,
                        &mut to_toggle_dir,
                        &mut to_create,
                        &mut to_import_so_abi,
                    );
                });
        });

        if let Some(dir) = to_toggle_dir {
            if !self.expanded_dirs.remove(&dir) {
                self.expanded_dirs.insert(dir);
            }
        }
        if let Some(p) = to_open {
            self.open_file(&p);
        }
        if let Some((dir, kind)) = to_create {
            self.expanded_dirs.insert(dir.clone());
            self.creating_entry = Some((dir, kind));
            self.new_entry_name.clear();
        }
        if let Some(abi) = to_import_so_abi {
            if let Some(files) = rfd::FileDialog::new()
                .set_title(format!("导入 {} 架构 .so 动态库", abi))
                .add_filter("Android Shared Library", &["so"])
                .pick_files()
            {
                let mut ok_cnt = 0;
                for f in files {
                    match project::copy_so_into_abi(&proj, &abi, &f) {
                        Ok(dst) => {
                            ok_cnt += 1;
                            self.push_log(
                                LogStream::System,
                                format!("已导入 .so -> {}", dst.display()),
                            );
                        }
                        Err(e) => self.push_log(LogStream::Stderr, e),
                    }
                }
                if ok_cnt > 0 {
                    self.expanded_dirs.insert(proj.libs_dir());
                    self.expanded_dirs.insert(proj.libs_dir().join(&abi));
                    self.refresh_workspace();
                }
            }
        }
        if let Some(p) = to_delete {
            match workspace::delete_entry(&p) {
                Ok(()) => {
                    self.open_tabs.retain(|t| t.path != p);
                    if self
                        .active_tab_idx
                        .map(|i| i >= self.open_tabs.len())
                        .unwrap_or(false)
                    {
                        self.active_tab_idx = self.open_tabs.len().checked_sub(1);
                    }
                    self.refresh_workspace();
                    self.push_log(LogStream::System, format!("已删除: {}", p.display()));
                }
                Err(e) => self.push_log(LogStream::Stderr, e),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_file_tree_rows(
        &self,
        ui: &mut egui::Ui,
        proj: &ProjectContext,
        nodes: &[FileNode],
        depth: usize,
        active_path: Option<&PathBuf>,
        dirty_paths: &HashSet<PathBuf>,
        to_open: &mut Option<PathBuf>,
        to_delete: &mut Option<PathBuf>,
        to_toggle_dir: &mut Option<PathBuf>,
        to_create: &mut Option<(PathBuf, CreateKind)>,
        to_import_so_abi: &mut Option<String>,
    ) {
        for node in nodes {
            // 跳过内部 manifest 噪音（或放最底显示）
            let is_expanded = self.expanded_dirs.contains(&node.path);
            let is_active = active_path == Some(&node.path);
            let is_dirty = dirty_paths.contains(&node.path);

            let is_core_dir = depth == 0
                && node.is_dir
                && matches!(
                    node.name.as_str(),
                    DIR_SCRIPTS | DIR_RESOURCES | DIR_UI | DIR_LIBS
                );
            let is_abi_dir = node.is_dir
                && node.path.parent() == Some(proj.libs_dir().as_path())
                && TARGET_ABIS.contains(&node.name.as_str());

            let row_w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(row_w, 26.0), Sense::click());

            let row_hovered = resp.hovered()
                || ui
                    .ctx()
                    .pointer_hover_pos()
                    .map(|p| rect.contains(p))
                    .unwrap_or(false);

            if ui.is_rect_visible(rect) {
                if is_active {
                    theme::paint_glass_pill(
                        ui.painter(),
                        rect,
                        GLASS_ACTIVE,
                        GLASS_BORDER,
                        7,
                        false,
                    );
                    let ind = Rect::from_min_size(
                        Pos2::new(rect.left() + 1.5, rect.center().y - 6.5),
                        Vec2::new(2.2, 13.0),
                    );
                    ui.painter()
                        .rect_filled(ind, CornerRadius::same(1), ACCENT_ICE);
                } else if row_hovered {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(7), GLASS_HOVER);
                }

                for d in 0..depth {
                    let gx = rect.left() + 14.0 + d as f32 * 14.0;
                    ui.painter().line_segment(
                        [Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())],
                        Stroke::new(1.0_f32, HAIRLINE),
                    );
                }

                let indent = 8.0 + depth as f32 * 14.0;
                let cy = rect.center().y;

                if node.is_dir {
                    let chev = Rect::from_center_size(
                        Pos2::new(rect.left() + indent + 5.0, cy),
                        Vec2::splat(11.0),
                    );
                    paint_icon(
                        ui.painter(),
                        chev,
                        if is_expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        TEXT_SECONDARY,
                    );
                    let f_icon = Rect::from_center_size(
                        Pos2::new(rect.left() + indent + 21.0, cy),
                        Vec2::splat(13.0),
                    );
                    let folder_col = match node.name.as_str() {
                        DIR_SCRIPTS => ACCENT_ICE,
                        DIR_RESOURCES => STATUS_AMBER,
                        DIR_UI => ACCENT_LILAC,
                        DIR_LIBS => STATUS_GREEN,
                        _ if is_abi_dir => STATUS_GREEN,
                        _ => TEXT_SECONDARY,
                    };
                    paint_icon(
                        ui.painter(),
                        f_icon,
                        if is_expanded {
                            Icon::FolderOpen
                        } else {
                            Icon::Folder
                        },
                        folder_col,
                    );
                } else {
                    let f_icon = Rect::from_center_size(
                        Pos2::new(rect.left() + indent + 12.0, cy),
                        Vec2::splat(13.0),
                    );
                    let col = if node.name.ends_with(".lua") {
                        ACCENT_ICE
                    } else if node.name.ends_with(".ui") || node.name.ends_with(".xml") {
                        ACCENT_LILAC
                    } else if node.name.ends_with(".rc") {
                        STATUS_AMBER
                    } else if node.name.ends_with(".so") {
                        STATUS_GREEN
                    } else {
                        TEXT_SECONDARY
                    };
                    paint_icon(ui.painter(), f_icon, Icon::CodeFile, col);
                }

                let text_x = rect.left() + indent + if node.is_dir { 32.0 } else { 24.0 };
                let text_col = if is_dirty {
                    STATUS_AMBER
                } else if is_active || row_hovered {
                    TEXT_BRIGHT
                } else if node.name == PROJECT_MANIFEST {
                    TEXT_MUTED
                } else {
                    TEXT_PRIMARY
                };
                let galley = ui.painter().layout_no_wrap(
                    node.name.clone(),
                    egui::FontId::proportional(12.0),
                    text_col,
                );
                ui.painter().galley(
                    Pos2::new(text_x, cy - galley.size().y * 0.5),
                    galley,
                    text_col,
                );

                // 目录轻提示标签
                if !row_hovered && is_core_dir {
                    let tag = match node.name.as_str() {
                        DIR_SCRIPTS => "lua",
                        DIR_RESOURCES => ".rc",
                        DIR_UI => "ui",
                        DIR_LIBS => "4 ABI",
                        _ => "",
                    };
                    if !tag.is_empty() {
                        let tg = ui.painter().layout_no_wrap(
                            tag.to_string(),
                            egui::FontId::monospace(9.5),
                            TEXT_MUTED,
                        );
                        ui.painter().galley(
                            Pos2::new(rect.right() - tg.size().x - 8.0, cy - tg.size().y * 0.5),
                            tg,
                            TEXT_MUTED,
                        );
                    }
                }

                if is_dirty && !row_hovered {
                    ui.painter()
                        .circle_filled(Pos2::new(rect.right() - 12.0, cy), 3.0, STATUS_AMBER);
                }
            }

            // 悬停上下文快捷操作
            let mut action_clicked = false;
            if row_hovered {
                // 禁止误删四大根结构目录、ABI 架构目录和项目清单
                let can_delete = !is_core_dir && !is_abi_dir && node.name != PROJECT_MANIFEST;
                let mut right_cursor = rect.right() - 14.0;

                if can_delete {
                    let del_rect = Rect::from_center_size(
                        Pos2::new(right_cursor, rect.center().y),
                        Vec2::splat(18.0),
                    );
                    let del_resp =
                        ui.interact(del_rect, ui.id().with(("del", &node.path)), Sense::click());
                    if del_resp.hovered() {
                        ui.painter().rect_filled(
                            del_rect,
                            CornerRadius::same(5),
                            rgba(239, 107, 115, 45),
                        );
                    }
                    paint_icon(
                        ui.painter(),
                        del_rect.shrink(3.0),
                        Icon::Trash,
                        if del_resp.hovered() {
                            STATUS_RED
                        } else {
                            TEXT_SECONDARY
                        },
                    );
                    if del_resp.on_hover_text("删除").clicked() {
                        *to_delete = Some(node.path.clone());
                        action_clicked = true;
                    }
                    right_cursor -= 20.0;
                }

                if is_abi_dir {
                    // ABI 目录下：一键导入 .so 文件
                    let add_rect = Rect::from_center_size(
                        Pos2::new(right_cursor, rect.center().y),
                        Vec2::splat(18.0),
                    );
                    let add_resp = ui
                        .interact(
                            add_rect,
                            ui.id().with(("import_so", &node.path)),
                            Sense::click(),
                        )
                        .on_hover_text(format!("导入 {} 架构 .so 动态库", node.name));
                    if add_resp.hovered() {
                        ui.painter()
                            .rect_filled(add_rect, CornerRadius::same(5), GLASS_HOVER);
                    }
                    paint_icon(
                        ui.painter(),
                        add_rect.shrink(3.0),
                        Icon::PlusFile,
                        if add_resp.hovered() {
                            STATUS_GREEN
                        } else {
                            TEXT_SECONDARY
                        },
                    );
                    if add_resp.clicked() {
                        *to_import_so_abi = Some(node.name.clone());
                        action_clicked = true;
                    }
                } else if node.is_dir && node.name != DIR_LIBS {
                    // 脚本 / 资源 / 界面目录：按上下文新建 .lua / .rc / .ui 或普通文件
                    let (kind, tip) = if node.path.starts_with(proj.scripts_dir()) {
                        (CreateKind::Script, "新建 .lua 脚本")
                    } else if node.path.starts_with(proj.resources_dir()) {
                        (CreateKind::ResourceRc, "新建 .rc 资源文件")
                    } else if node.path.starts_with(proj.ui_dir()) {
                        (CreateKind::UiXml, "新建 .ui XML 布局文件")
                    } else {
                        (CreateKind::GenericFile, "新建文件")
                    };
                    let add_rect = Rect::from_center_size(
                        Pos2::new(right_cursor, rect.center().y),
                        Vec2::splat(18.0),
                    );
                    let add_resp = ui
                        .interact(add_rect, ui.id().with(("add", &node.path)), Sense::click())
                        .on_hover_text(tip);
                    if add_resp.hovered() {
                        ui.painter()
                            .rect_filled(add_rect, CornerRadius::same(5), GLASS_HOVER);
                    }
                    paint_icon(
                        ui.painter(),
                        add_rect.shrink(3.0),
                        Icon::PlusFile,
                        if add_resp.hovered() {
                            TEXT_BRIGHT
                        } else {
                            TEXT_SECONDARY
                        },
                    );
                    if add_resp.clicked() {
                        *to_create = Some((node.path.clone(), kind));
                        action_clicked = true;
                    }
                }
            }

            if !action_clicked && resp.clicked() {
                if node.is_dir {
                    *to_toggle_dir = Some(node.path.clone());
                } else {
                    *to_open = Some(node.path.clone());
                }
            }

            ui.add_space(1.5);
            if node.is_dir && is_expanded {
                self.render_file_tree_rows(
                    ui,
                    proj,
                    &node.children,
                    depth + 1,
                    active_path,
                    dirty_paths,
                    to_open,
                    to_delete,
                    to_toggle_dir,
                    to_create,
                    to_import_so_abi,
                );
            }
        }
    }

    fn show_api_view(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(14, 0))
            .show(ui, |ui| {
                let reg = snippets::api_registry();
                let mut open_api_cfg = false;
                let mut reload_api_cfg = false;
                ui.set_height(38.0);
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("API")
                            .size(11.5)
                            .strong()
                            .color(TEXT_BRIGHT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let all_expanded = self.expanded_api_cats.len() == reg.categories.len();
                        let toggle_txt = if all_expanded { "折叠" } else { "展开" };
                        let g = ui.painter().layout_no_wrap(
                            toggle_txt.to_string(),
                            egui::FontId::proportional(10.0),
                            TEXT_SECONDARY,
                        );
                        let (r, resp) = ui.allocate_exact_size(
                            Vec2::new(g.size().x + 8.0, 20.0),
                            Sense::click(),
                        );
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(r, CornerRadius::same(5), GLASS_HOVER);
                        }
                        ui.painter()
                            .galley(r.center() - g.size() * 0.5, g, TEXT_SECONDARY);
                        if resp.clicked() {
                            if all_expanded {
                                self.expanded_api_cats.clear();
                            } else {
                                for c in &reg.categories {
                                    self.expanded_api_cats.insert(c.id.clone());
                                }
                            }
                        }

                        if icon_button(
                            ui,
                            Icon::Refresh,
                            20.0,
                            false,
                            "热重载 config/api.json 并刷新 LuaLS 语法检查",
                        )
                        .clicked()
                        {
                            reload_api_cfg = true;
                        }

                        let cfg_g = ui.painter().layout_no_wrap(
                            "api.json".to_string(),
                            egui::FontId::monospace(10.0),
                            ACCENT_ICE,
                        );
                        let (cr, cresp) = ui.allocate_exact_size(
                            Vec2::new(cfg_g.size().x + 10.0, 20.0),
                            Sense::click(),
                        );
                        if cresp.hovered() {
                            ui.painter()
                                .rect_filled(cr, CornerRadius::same(5), GLASS_ACTIVE);
                        }
                        ui.painter()
                            .galley(cr.center() - cfg_g.size() * 0.5, cfg_g, ACCENT_ICE);
                        if cresp
                            .on_hover_text("打开外部 config/api.json 新增函数（保存即自动生效，告别波浪线）")
                            .clicked()
                        {
                            open_api_cfg = true;
                        }
                    });
                });
                if open_api_cfg {
                    let p = snippets::resolve_api_config_path();
                    self.open_file(&p);
                }
                if reload_api_cfg {
                    self.reload_api_config_and_lsp();
                }
            });

        let sep = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        egui::Frame::NONE
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(GLASS_INPUT)
                    .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                            paint_icon(ui.painter(), ir, Icon::Search, TEXT_MUTED);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.api_query)
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("搜索 API 函数 / 模块 / 说明..."),
                            );
                        });
                    });
            });

        let reg = snippets::api_registry();
        let q = self.api_query.trim().to_lowercase();
        let mut insert_code: Option<String> = None;
        let mut open_doc_entry: Option<Arc<ApiEntry>> = None;
        let mut toggle_cat: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("api_tree_scroll")
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(10, 0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;

                        for cat in &reg.categories {
                            let matched: Vec<Arc<ApiEntry>> = cat
                                .entries
                                .iter()
                                .filter(|e| {
                                    if q.is_empty() {
                                        return true;
                                    }
                                    e.name.to_lowercase().contains(&q)
                                        || e.module.to_lowercase().contains(&q)
                                        || e.summary.to_lowercase().contains(&q)
                                        || e.signature.to_lowercase().contains(&q)
                                        || cat.title.to_lowercase().contains(&q)
                                })
                                .cloned()
                                .collect();

                            if matched.is_empty() {
                                continue;
                            }

                            let is_expanded = !q.is_empty() || self.expanded_api_cats.contains(&cat.id);

                            // 可折叠分类标题行
                            let (hdr_rect, hdr_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 26.0),
                                Sense::click(),
                            );
                            if hdr_resp.hovered() {
                                ui.painter().rect_filled(
                                    hdr_rect,
                                    CornerRadius::same(7),
                                    GLASS_HOVER,
                                );
                            }
                            let chev_r = Rect::from_center_size(
                                Pos2::new(hdr_rect.left() + 11.0, hdr_rect.center().y),
                                Vec2::splat(11.0),
                            );
                            paint_icon(
                                ui.painter(),
                                chev_r,
                                if is_expanded {
                                    Icon::ChevronDown
                                } else {
                                    Icon::ChevronRight
                                },
                                TEXT_MUTED,
                            );

                            let title_g = ui.painter().layout_no_wrap(
                                cat.title.to_string(),
                                egui::FontId::proportional(11.5),
                                TEXT_BRIGHT,
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    hdr_rect.left() + 22.0,
                                    hdr_rect.center().y - title_g.size().y * 0.5,
                                ),
                                title_g,
                                TEXT_BRIGHT,
                            );

                            let cnt_g = ui.painter().layout_no_wrap(
                                format!("{}", matched.len()),
                                egui::FontId::monospace(10.0),
                                TEXT_MUTED,
                            );
                            let cnt_pill = Rect::from_min_size(
                                Pos2::new(
                                    hdr_rect.right() - cnt_g.size().x - 14.0,
                                    hdr_rect.center().y - 8.0,
                                ),
                                Vec2::new(cnt_g.size().x + 10.0, 16.0),
                            );
                            ui.painter().rect_filled(
                                cnt_pill,
                                CornerRadius::same(5),
                                rgba(255, 255, 255, 10),
                            );
                            ui.painter().galley(
                                cnt_pill.center() - cnt_g.size() * 0.5,
                                cnt_g,
                                TEXT_MUTED,
                            );

                            if hdr_resp.clicked() && q.is_empty() {
                                toggle_cat = Some(cat.id.clone());
                            }

                            if is_expanded {
                                for entry in matched {
                                    let is_selected = self
                                        .selected_api
                                        .as_ref()
                                        .map(|s| s.name == entry.name)
                                        .unwrap_or(false);

                                    let (row_rect, row_resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 38.0),
                                        Sense::click(),
                                    );
                                    let inner_rect = Rect::from_min_max(
                                        Pos2::new(row_rect.left() + 12.0, row_rect.top()),
                                        row_rect.max,
                                    );
                                    let hovered = ui.rect_contains_pointer(inner_rect);
                                    if is_selected {
                                        theme::paint_glass_pill(
                                            ui.painter(),
                                            inner_rect,
                                            GLASS_ACTIVE,
                                            GLASS_BORDER_STRONG,
                                            7,
                                            false,
                                        );
                                    } else if hovered {
                                        ui.painter().rect_filled(
                                            inner_rect,
                                            CornerRadius::same(7),
                                            GLASS_HOVER,
                                        );
                                    }

                                    let text_max_w = (inner_rect.width() - 32.0).max(60.0);
                                    let name_g = ui.painter().layout(
                                        entry.name.to_string(),
                                        egui::FontId::monospace(11.0),
                                        if is_selected { ACCENT_ICE } else { TEXT_PRIMARY },
                                        text_max_w,
                                    );
                                    ui.painter().galley(
                                        Pos2::new(inner_rect.left() + 8.0, inner_rect.top() + 5.0),
                                        name_g,
                                        if is_selected { ACCENT_ICE } else { TEXT_PRIMARY },
                                    );

                                    let sum_g = ui.painter().layout_no_wrap(
                                        entry.summary.to_string(),
                                        egui::FontId::proportional(10.0),
                                        TEXT_MUTED,
                                    );
                                    let clip_painter = ui.painter().with_clip_rect(Rect::from_min_max(
                                        Pos2::new(inner_rect.left() + 8.0, inner_rect.top() + 20.0),
                                        Pos2::new(inner_rect.right() - 26.0, inner_rect.bottom()),
                                    ));
                                    clip_painter.galley(
                                        Pos2::new(inner_rect.left() + 8.0, inner_rect.top() + 21.0),
                                        sum_g,
                                        TEXT_MUTED,
                                    );

                                    // 右侧悬浮快捷插入按钮 (+)
                                    let mut plus_clicked = false;
                                    if hovered || is_selected {
                                        let plus_rect = Rect::from_center_size(
                                            Pos2::new(inner_rect.right() - 14.0, inner_rect.center().y),
                                            Vec2::splat(18.0),
                                        );
                                        let plus_resp = ui
                                            .interact(
                                                plus_rect,
                                                ui.id().with(("api_ins", &entry.name)),
                                                Sense::click(),
                                            )
                                            .on_hover_text("插入代码到当前脚本");
                                        if plus_resp.hovered() {
                                            ui.painter().rect_filled(
                                                plus_rect,
                                                CornerRadius::same(5),
                                                GLASS_ACTIVE,
                                            );
                                        }
                                        paint_icon(
                                            ui.painter(),
                                            plus_rect.shrink(3.5),
                                            Icon::PlusFile,
                                            if plus_resp.hovered() {
                                                STATUS_GREEN
                                            } else {
                                                TEXT_SECONDARY
                                            },
                                        );
                                        if plus_resp.clicked() {
                                            insert_code = Some(entry.insert_code.to_string());
                                            plus_clicked = true;
                                        }
                                    }

                                    let row_resp = row_resp.on_hover_text(
                                        "双击在底部「函数功能」查看详细参数与示例 · 点击右侧 + 插入代码",
                                    );
                                    if !plus_clicked && row_resp.double_clicked() {
                                        open_doc_entry = Some(entry.clone());
                                    } else if !plus_clicked && row_resp.clicked() {
                                        self.selected_api = Some(entry);
                                    }
                                }
                                ui.add_space(4.0);
                            }
                        }
                    });
            });

        if let Some(cid) = toggle_cat {
            if !self.expanded_api_cats.remove(&cid) {
                self.expanded_api_cats.insert(cid);
            }
        }
        if let Some(entry) = open_doc_entry {
            self.selected_api = Some(entry);
            self.show_bottom_panel = true;
            self.bottom_tab = BottomTab::ApiDoc;
        }
        if let Some(code) = insert_code {
            self.insert_code_into_editor(code);
        }
    }

    fn show_build_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(14, 0))
            .show(ui, |ui| {
                ui.set_height(38.0);
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("编译与产物")
                            .size(11.5)
                            .strong()
                            .color(TEXT_BRIGHT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Icon::Refresh, 22.0, false, "刷新产物").clicked() {
                            self.refresh_workspace();
                        }
                    });
                });
            });

        let sep = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let w = ui.available_width();
                    if ui
                        .add_enabled(
                            !self.is_running,
                            egui::Button::new(
                                RichText::new("打包项目（二进制 / APK）...")
                                    .size(11.5)
                                    .color(TEXT_BRIGHT),
                            )
                            .fill(GLASS_ACTIVE)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(w, 29.0)),
                        )
                        .clicked()
                    {
                        self.open_pack_modal();
                    }
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(
                            !self.is_running,
                            egui::Button::new(
                                RichText::new("重编底层引擎 (DEX + 4 ABI)")
                                    .size(11.5)
                                    .color(TEXT_SECONDARY),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(w, 27.0)),
                        )
                        .clicked()
                    {
                        self.build_project(false, ctx);
                    }

                    ui.add_space(14.0);
                    ui.label(RichText::new("ENGINE").size(10.0).strong().color(TEXT_MUTED));
                    ui.add_space(5.0);

                    egui::Frame::NONE
                        .fill(GLASS_CARD)
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(9.0)
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (dr, _) =
                                    ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                ui.painter().circle_filled(
                                    dr.center(),
                                    3.2,
                                    if self.workspace.dex_exists {
                                        STATUS_GREEN
                                    } else {
                                        STATUS_RED
                                    },
                                );
                                ui.label(RichText::new("autoplay.dex").monospace().size(11.5));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(workspace::format_bytes(
                                                self.workspace.dex_bytes,
                                            ))
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                        );
                                    },
                                );
                            });
                        });

                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("ARTIFACTS")
                            .size(10.0)
                            .strong()
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(5.0);

                    for art in &self.workspace.artifacts {
                        egui::Frame::NONE
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(9.0)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (dr, _) =
                                        ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dr.center(),
                                        3.2,
                                        if art.ready { STATUS_GREEN } else { TEXT_MUTED },
                                    );
                                    ui.label(
                                        RichText::new(&art.abi)
                                            .monospace()
                                            .strong()
                                            .size(11.5)
                                            .color(TEXT_BRIGHT),
                                    );
                                });
                                ui.add_space(3.0);
                                for (k, bytes) in [
                                    ("autoplay", art.autoplay_bytes),
                                    ("touch.so", art.touch_so_bytes),
                                    ("files.so", art.files_so_bytes),
                                ] {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(k)
                                                .monospace()
                                                .size(10.5)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(workspace::format_bytes(bytes))
                                                        .monospace()
                                                        .size(10.5)
                                                        .color(TEXT_SECONDARY),
                                                );
                                            },
                                        );
                                    });
                                }
                            });
                        ui.add_space(5.0);
                    }
                });
        });
    }
}
