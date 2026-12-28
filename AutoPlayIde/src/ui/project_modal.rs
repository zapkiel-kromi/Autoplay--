use crate::core::project::{
    self, ProjectContext, ProjectLanguage, DIR_LIBS, DIR_RESOURCES, DIR_SCRIPTS, DIR_UI,
};
use crate::ui::icons::{icon_button, Icon};
use crate::ui::theme::{
    self, rgba, ACCENT_ICE, BG_ELEVATED, GLASS_ACTIVE, GLASS_BORDER, GLASS_BORDER_STRONG,
    GLASS_CARD, GLASS_HOVER, GLASS_INPUT, HAIRLINE, RUN_FILL, RUN_FILL_HOVER, STATUS_RED,
    TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Margin, Order, Pos2, RichText, Sense, Shadow, Stroke,
    Vec2,
};
use std::path::{Path, PathBuf};

pub struct NewProjectModal {
    pub open: bool,
    pub project_name: String,
    pub parent_path: String,
    pub language: ProjectLanguage,
    pub error_msg: Option<String>,
}

impl Default for NewProjectModal {
    fn default() -> Self {
        Self {
            open: false,
            project_name: "MyAutoProject".to_string(),
            parent_path: String::new(),
            language: ProjectLanguage::Lua,
            error_msg: None,
        }
    }
}

impl NewProjectModal {
    pub fn open_with_default_dir(&mut self, repo_root: &Path) {
        self.open = true;
        self.error_msg = None;
        if self.parent_path.trim().is_empty() {
            self.parent_path = project::default_projects_parent(repo_root)
                .to_string_lossy()
                .to_string();
        }
        // 自动避免重名（MyAutoProject, MyAutoProject2 ...）
        let base_dir = PathBuf::from(&self.parent_path);
        let mut candidate = "MyAutoProject".to_string();
        let mut n = 2;
        while base_dir.join(&candidate).exists() {
            candidate = format!("MyAutoProject{}", n);
            n += 1;
        }
        self.project_name = candidate;
        self.language = ProjectLanguage::Lua;
    }

    /// 渲染液态玻璃新建项目模态窗；创建成功时返回 `Some(ProjectContext)`
    pub fn show(&mut self, ctx: &egui::Context) -> Option<ProjectContext> {
        if !self.open {
            return None;
        }

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = false;
            return None;
        }

        let mut created: Option<ProjectContext> = None;
        let screen = ctx.screen_rect();

        // 1. 全屏半透明深色遮罩层（拦截底层点击）
        egui::Area::new(egui::Id::new("new_project_backdrop"))
            .order(Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(r, 0.0, rgba(0, 0, 0, 150));
            });

        // 2. 居中液态玻璃模态卡片
        let modal_w = 520.0;
        egui::Area::new(egui::Id::new("new_project_dialog"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                let frame_resp = egui::Frame::NONE
                    .fill(BG_ELEVATED)
                    .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                    .corner_radius(CornerRadius::same(14))
                    .shadow(Shadow {
                        offset: [0, 14],
                        blur: 36,
                        spread: 0,
                        color: rgba(0, 0, 0, 140),
                    })
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_width(modal_w);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        // 标题头
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(18, 14))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new("新建自动化项目")
                                                .size(15.0)
                                                .strong()
                                                .color(TEXT_BRIGHT),
                                        );
                                        ui.add_space(2.0);
                                        ui.label(
                                            RichText::new("自动初始化标准目录：脚本 / 资源(.rc) / 界面 / 四架构动态库")
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::TOP),
                                        |ui| {
                                            if icon_button(ui, Icon::Close, 24.0, false, "关闭")
                                                .clicked()
                                            {
                                                self.open = false;
                                            }
                                        },
                                    );
                                });
                            });

                        let sep = ui
                            .allocate_exact_size(Vec2::new(modal_w, 1.0), Sense::hover())
                            .0;
                        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

                        // 表单主体
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(18, 16))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 12.0;

                                // A. 项目名称
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 5.0;
                                    ui.label(
                                        RichText::new("项目名称")
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    egui::Frame::NONE
                                        .fill(GLASS_INPUT)
                                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.project_name)
                                                    .frame(false)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("输入项目名称，如 GameBot"),
                                            );
                                        });
                                });

                                // B. 保存路径 + 原生文件夹选择按钮
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 5.0;
                                    ui.label(
                                        RichText::new("保存路径")
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.horizontal(|ui| {
                                        let browse_w = 88.0;
                                        egui::Frame::NONE
                                            .fill(GLASS_INPUT)
                                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(10, 7))
                                            .show(ui, |ui| {
                                                ui.set_width(
                                                    (ui.available_width() - browse_w - 8.0)
                                                        .max(180.0),
                                                );
                                                ui.add(
                                                    egui::TextEdit::singleline(
                                                        &mut self.parent_path,
                                                    )
                                                    .frame(false)
                                                    .desired_width(f32::INFINITY)
                                                    .hint_text("选择存放项目的父目录"),
                                                );
                                            });

                                        let (btn_r, btn_resp) = ui.allocate_exact_size(
                                            Vec2::new(browse_w, 30.0),
                                            Sense::click(),
                                        );
                                        theme::paint_glass_pill(
                                            ui.painter(),
                                            btn_r,
                                            if btn_resp.hovered() {
                                                GLASS_ACTIVE
                                            } else {
                                                GLASS_CARD
                                            },
                                            GLASS_BORDER_STRONG,
                                            8,
                                            btn_resp.hovered(),
                                        );
                                        let g = ui.painter().layout_no_wrap(
                                            "选择路径...".to_string(),
                                            egui::FontId::proportional(11.5),
                                            TEXT_PRIMARY,
                                        );
                                        ui.painter().galley(
                                            btn_r.center() - g.size() * 0.5,
                                            g,
                                            TEXT_PRIMARY,
                                        );
                                        if btn_resp.clicked() {
                                            let mut dialog = rfd::FileDialog::new()
                                                .set_title("选择项目保存目录");
                                            let cur = project::normalize_parent_dir(&self.parent_path)
                                                .unwrap_or_else(|_| PathBuf::from(&self.parent_path));
                                            if cur.exists() {
                                                dialog = dialog.set_directory(&cur);
                                            }
                                            if let Some(folder) = dialog.pick_folder() {
                                                let raw = folder.to_string_lossy().to_string();
                                                self.parent_path = project::normalize_parent_dir(&raw)
                                                    .map(|p| p.to_string_lossy().to_string())
                                                    .unwrap_or(raw);
                                                self.error_msg = None;
                                            }
                                        }
                                    });

                                    let preview_parent =
                                        project::normalize_parent_dir(&self.parent_path)
                                            .unwrap_or_else(|_| PathBuf::from(self.parent_path.trim()));
                                    let preview_path =
                                        preview_parent.join(self.project_name.trim());
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "完整路径: {}",
                                                preview_path.display()
                                            ))
                                            .monospace()
                                            .size(10.5)
                                            .color(TEXT_MUTED),
                                        )
                                        .wrap(),
                                    );
                                });

                                // C. 开发语言选择（可扩展多语言卡片）
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    ui.label(
                                        RichText::new("脚本语言")
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                        for lang in ProjectLanguage::ALL {
                                            let selected = self.language == lang;
                                            let supported = lang.is_supported_now();
                                            let label = if supported {
                                                lang.label().to_string()
                                            } else {
                                                format!("{} · 敬请期待", lang.label())
                                            };
                                            let fg = if selected {
                                                TEXT_BRIGHT
                                            } else if supported {
                                                TEXT_PRIMARY
                                            } else {
                                                TEXT_MUTED
                                            };
                                            let g = ui.painter().layout_no_wrap(
                                                label,
                                                egui::FontId::proportional(11.5),
                                                fg,
                                            );
                                            let (r, resp) = ui.allocate_exact_size(
                                                Vec2::new(g.size().x + 20.0, 28.0),
                                                if supported {
                                                    Sense::click()
                                                } else {
                                                    Sense::hover()
                                                },
                                            );
                                            let fill = if selected {
                                                GLASS_ACTIVE
                                            } else if supported && resp.hovered() {
                                                GLASS_HOVER
                                            } else {
                                                GLASS_CARD
                                            };
                                            let border = if selected {
                                                GLASS_BORDER_STRONG
                                            } else {
                                                HAIRLINE
                                            };
                                            theme::paint_glass_pill(
                                                ui.painter(),
                                                r,
                                                fill,
                                                border,
                                                8,
                                                selected,
                                            );
                                            ui.painter().galley(r.center() - g.size() * 0.5, g, fg);
                                            if supported && resp.clicked() {
                                                self.language = lang;
                                                self.error_msg = None;
                                            }
                                        }
                                    });
                                });

                                // D. 自动生成的目录结构预览
                                egui::Frame::NONE
                                    .fill(rgba(255, 255, 255, 5))
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(9))
                                    .inner_margin(Margin::symmetric(12, 9))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        ui.label(
                                            RichText::new("将自动生成以下项目结构")
                                                .size(10.5)
                                                .strong()
                                                .color(TEXT_SECONDARY),
                                        );
                                        ui.add_space(4.0);
                                        let tree = format!(
                                            "{}/{}        # 主入口与多文件拆分脚本\n\
                                             {}/资源.rc        # 找图 / 找色 / 文本资源（支持新建分文件 .rc）\n\
                                             {}/界面.ui        # XML 声明式界面布局（支持新建多个 .ui 布局）\n\
                                             {}/             # 用户自定义 .so (arm64-v8a / armeabi-v7a / x86_64 / x86)",
                                            DIR_SCRIPTS,
                                            self.language.entry_file(),
                                            DIR_RESOURCES,
                                            DIR_UI,
                                            DIR_LIBS
                                        );
                                        ui.label(
                                            RichText::new(tree)
                                                .monospace()
                                                .size(11.0)
                                                .color(ACCENT_ICE),
                                        );
                                    });

                                if let Some(err) = &self.error_msg {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(err).size(11.5).color(STATUS_RED),
                                        )
                                        .wrap(),
                                    );
                                }
                            });

                        let sep2 = ui
                            .allocate_exact_size(Vec2::new(modal_w, 1.0), Sense::hover())
                            .0;
                        ui.painter().rect_filled(sep2, 0.0, HAIRLINE);

                        // 底部按钮栏
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(18, 12))
                            .show(ui, |ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        // 确定创建按钮
                                        let (ok_r, ok_resp) = ui.allocate_exact_size(
                                            Vec2::new(92.0, 28.0),
                                            Sense::click(),
                                        );
                                        let ok_fill = if ok_resp.hovered() {
                                            RUN_FILL_HOVER
                                        } else {
                                            RUN_FILL
                                        };
                                        ui.painter().rect_filled(
                                            ok_r,
                                            CornerRadius::same(8),
                                            ok_fill,
                                        );
                                        ui.painter().line_segment(
                                            [
                                                Pos2::new(ok_r.left() + 8.0, ok_r.top() + 0.8),
                                                Pos2::new(ok_r.right() - 8.0, ok_r.top() + 0.8),
                                            ],
                                            Stroke::new(1.0_f32, rgba(255, 255, 255, 70)),
                                        );
                                        let ok_g = ui.painter().layout_no_wrap(
                                            "确定创建".to_string(),
                                            egui::FontId::proportional(12.0),
                                            Color32::WHITE,
                                        );
                                        ui.painter().galley(
                                            ok_r.center() - ok_g.size() * 0.5,
                                            ok_g,
                                            Color32::WHITE,
                                        );

                                        ui.add_space(6.0);

                                        // 取消按钮
                                        let (cancel_r, cancel_resp) = ui.allocate_exact_size(
                                            Vec2::new(72.0, 28.0),
                                            Sense::click(),
                                        );
                                        theme::paint_glass_pill(
                                            ui.painter(),
                                            cancel_r,
                                            if cancel_resp.hovered() {
                                                GLASS_HOVER
                                            } else {
                                                GLASS_CARD
                                            },
                                            GLASS_BORDER,
                                            8,
                                            false,
                                        );
                                        let c_g = ui.painter().layout_no_wrap(
                                            "取消".to_string(),
                                            egui::FontId::proportional(12.0),
                                            TEXT_PRIMARY,
                                        );
                                        ui.painter().galley(
                                            cancel_r.center() - c_g.size() * 0.5,
                                            c_g,
                                            TEXT_PRIMARY,
                                        );

                                        if cancel_resp.clicked() {
                                            self.open = false;
                                        }

                                        let enter_pressed =
                                            ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        if ok_resp.clicked() || enter_pressed {
                                            let parent = PathBuf::from(self.parent_path.trim());
                                            match project::create_project(
                                                &parent,
                                                &self.project_name,
                                                self.language,
                                            ) {
                                                Ok(proj) => {
                                                    self.open = false;
                                                    self.error_msg = None;
                                                    created = Some(proj);
                                                }
                                                Err(e) => {
                                                    self.error_msg = Some(e);
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                    });

                // 顶部 1px 液态折射高光线
                let r = frame_resp.response.rect;
                ui.painter().line_segment(
                    [
                        Pos2::new(r.left() + 18.0, r.top() + 0.8),
                        Pos2::new(r.right() - 18.0, r.top() + 0.8),
                    ],
                    Stroke::new(1.0_f32, rgba(255, 255, 255, 72)),
                );
            });

        created
    }
}
