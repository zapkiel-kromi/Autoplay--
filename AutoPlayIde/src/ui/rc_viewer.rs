use crate::core::rc_archive::{
    format_rc_size, is_image_name, is_text_name, RcArchive,
};
use crate::core::runner::{IdeEvent, LogEntry, LogStream};
use crate::core::state::now_hms;
use crate::ui::icons::{icon_button, Icon};
use crate::ui::theme::{
    ACCENT_ICE, BG_EDITOR, BG_SIDEBAR, BG_STAGE, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CARD, GLASS_HOVER, HAIRLINE, RUN_FILL, RUN_FILL_HOVER,
    STATUS_AMBER, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, Vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

pub enum RcViewerAction {
    None,
    InsertCode(String),
}

struct DecodedThumb {
    tex: TextureHandle,
    size: [usize; 2],
}

/// 单个打开的 .rc 资源包可视化管理器状态
pub struct RcViewerState {
    pub path: PathBuf,
    pub archive: RcArchive,
    pub search_query: String,
    pub selected_name: Option<String>,

    // 内联文本编辑缓冲
    edit_target: Option<String>,
    edit_text: String,
    edit_dirty: bool,

    // 重命名 / 新建文本小弹窗状态
    renaming: bool,
    rename_buf: String,
    creating_new: bool,
    new_name_buf: String,

    // 图片缩略图与大图缓存（按条目名索引）
    thumbs: HashMap<String, Option<DecodedThumb>>,
    load_error: Option<String>,
}

impl RcViewerState {
    pub fn open(path: PathBuf) -> Self {
        let (archive, load_error) = match RcArchive::load(&path) {
            Ok(a) => (a, None),
            Err(e) => (RcArchive::default(), Some(e)),
        };
        Self {
            path,
            archive,
            search_query: String::new(),
            selected_name: None,
            edit_target: None,
            edit_text: String::new(),
            edit_dirty: false,
            renaming: false,
            rename_buf: String::new(),
            creating_new: false,
            new_name_buf: String::new(),
            thumbs: HashMap::new(),
            load_error,
        }
    }

    pub fn reload(&mut self) {
        match RcArchive::load(&self.path) {
            Ok(a) => {
                self.archive = a;
                self.load_error = None;
                self.thumbs.clear();
                if let Some(sel) = &self.selected_name {
                    if !self.archive.entries.iter().any(|e| &e.name == sel) {
                        self.selected_name = None;
                        self.edit_target = None;
                        self.edit_dirty = false;
                    } else {
                        self.sync_edit_buffer();
                    }
                }
            }
            Err(e) => {
                self.load_error = Some(e);
            }
        }
    }

    fn save_archive(&mut self, tx: &Sender<IdeEvent>, ok_msg: Option<&str>) {
        match self.archive.save(&self.path) {
            Ok(_) => {
                if let Some(msg) = ok_msg {
                    let _ = tx.send(IdeEvent::Log(LogEntry {
                        ts: now_hms(),
                        stream: LogStream::System,
                        text: msg.to_string(),
                    }));
                }
            }
            Err(e) => {
                let _ = tx.send(IdeEvent::Log(LogEntry {
                    ts: now_hms(),
                    stream: LogStream::Stderr,
                    text: e,
                }));
            }
        }
    }

    fn sync_edit_buffer(&mut self) {
        let Some(sel) = self.selected_name.clone() else {
            self.edit_target = None;
            self.edit_text.clear();
            self.edit_dirty = false;
            return;
        };
        if let Some(ent) = self.archive.entries.iter().find(|e| e.name == sel) {
            if is_text_name(&ent.name)
                || (!is_image_name(&ent.name)
                    && ent.data.len() <= 512 * 1024
                    && std::str::from_utf8(&ent.data).is_ok())
            {
                self.edit_text = String::from_utf8_lossy(&ent.data).to_string();
                self.edit_target = Some(sel);
                self.edit_dirty = false;
            } else {
                self.edit_target = None;
                self.edit_text.clear();
                self.edit_dirty = false;
            }
        }
    }

    fn ensure_thumb(&mut self, ctx: &egui::Context, name: &str) {
        if self.thumbs.contains_key(name) || !is_image_name(name) {
            return;
        }
        let decoded = self
            .archive
            .entries
            .iter()
            .find(|e| e.name == name)
            .and_then(|ent| image::load_from_memory(&ent.data).ok())
            .map(|img| {
                let rgba = img.to_rgba8();
                let (w, h) = (rgba.width() as usize, rgba.height() as usize);
                let ci = ColorImage::from_rgba_unmultiplied([w, h], rgba.as_raw());
                let tex = ctx.load_texture(
                    format!("rc_thumb_{}_{}", self.path.display(), name),
                    ci,
                    egui::TextureOptions::LINEAR,
                );
                DecodedThumb { tex, size: [w, h] }
            });
        self.thumbs.insert(name.to_string(), decoded);
    }

    fn import_files(&mut self, tx: &Sender<IdeEvent>) {
        if let Some(files) = rfd::FileDialog::new()
            .set_title("选择要导入到 .rc 资源包的文件")
            .pick_files()
        {
            let mut imported = 0usize;
            let mut last_name: Option<String> = None;
            for f in files {
                let Some(fname) = f.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Ok(bytes) = std::fs::read(&f) {
                    self.archive.upsert_entry(fname.to_string(), bytes);
                    self.thumbs.remove(fname);
                    last_name = Some(fname.to_string());
                    imported += 1;
                }
            }
            if imported > 0 {
                if let Some(ln) = last_name {
                    self.selected_name = Some(ln);
                    self.sync_edit_buffer();
                }
                self.save_archive(
                    tx,
                    Some(&format!(
                        "已导入 {} 个资源到 {}",
                        imported,
                        self.path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("资源.rc")
                    )),
                );
            }
        }
    }

    fn export_selected(&self, tx: &Sender<IdeEvent>) {
        let Some(sel) = &self.selected_name else {
            return;
        };
        let Some(ent) = self.archive.entries.iter().find(|e| &e.name == sel) else {
            return;
        };
        let default_name = Path::new(&ent.name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&ent.name);
        if let Some(out) = rfd::FileDialog::new()
            .set_title("导出资源文件")
            .set_file_name(default_name)
            .save_file()
        {
            match std::fs::write(&out, &ent.data) {
                Ok(_) => {
                    let _ = tx.send(IdeEvent::Log(LogEntry {
                        ts: now_hms(),
                        stream: LogStream::System,
                        text: format!("已导出资源到: {}", out.display()),
                    }));
                }
                Err(e) => {
                    let _ = tx.send(IdeEvent::Log(LogEntry {
                        ts: now_hms(),
                        stream: LogStream::Stderr,
                        text: format!("导出失败: {}", e),
                    }));
                }
            }
        }
    }

    fn delete_selected(&mut self, tx: &Sender<IdeEvent>) {
        let Some(sel) = self.selected_name.take() else {
            return;
        };
        if self.archive.remove_entry(&sel) {
            self.thumbs.remove(&sel);
            self.edit_target = None;
            self.edit_text.clear();
            self.edit_dirty = false;
            self.renaming = false;
            self.save_archive(tx, Some(&format!("已从资源包移除: {}", sel)));
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, tx: &Sender<IdeEvent>) -> RcViewerAction {
        let mut action = RcViewerAction::None;
        let ctx = ui.ctx().clone();
        let has_sel = self.selected_name.is_some();

        // ==================== 1. 顶部操作工具栏 ====================
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // 「+ 导入资源」按钮
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ 导入资源").size(11.5).color(TEXT_BRIGHT),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(84.0, 26.0)),
                        )
                        .clicked()
                    {
                        self.import_files(tx);
                    }

                    // 「+ 新建文本」按钮
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ 新建").size(11.5).color(TEXT_SECONDARY),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(58.0, 26.0)),
                        )
                        .on_hover_text("在 .rc 资源包内新建空白文本资源（如 config.txt）")
                        .clicked()
                    {
                        self.creating_new = !self.creating_new;
                        self.renaming = false;
                        self.new_name_buf = "new-resource.txt".to_string();
                    }

                    ui.add_enabled_ui(has_sel, |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("导出").size(11.0).color(if has_sel {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_MUTED
                                    }),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(38.0, 24.0)),
                            )
                            .on_hover_text("导出选中资源到本地磁盘")
                            .clicked()
                        {
                            self.export_selected(tx);
                        }

                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("重命名").size(11.0).color(if has_sel {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_MUTED
                                    }),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .min_size(Vec2::new(46.0, 24.0)),
                            )
                            .on_hover_text("重命名选中资源")
                            .clicked()
                        {
                            if let Some(sel) = &self.selected_name {
                                self.renaming = true;
                                self.creating_new = false;
                                self.rename_buf = sel.clone();
                            }
                        }

                        if icon_button(ui, Icon::Trash, 24.0, false, "删除选中资源").clicked() {
                            self.delete_selected(tx);
                        }
                    });

                    let (div, _) = ui.allocate_exact_size(Vec2::new(6.0, 16.0), Sense::hover());
                    ui.painter().line_segment(
                        [
                            Pos2::new(div.center().x, div.top()),
                            Pos2::new(div.center().x, div.bottom()),
                        ],
                        Stroke::new(1.0_f32, HAIRLINE),
                    );

                    if icon_button(ui, Icon::Refresh, 24.0, false, "刷新 .rc 资源包").clicked() {
                        self.reload();
                    }

                    // 右侧：搜索框
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::Frame::NONE
                            .fill(BG_EDITOR)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.search_query)
                                            .desired_width(185.0)
                                            .frame(false)
                                            .font(egui::FontId::proportional(11.5))
                                            .hint_text("搜索资源名称"),
                                    );
                                    if !self.search_query.is_empty()
                                        && ui.small_button("×").clicked()
                                    {
                                        self.search_query.clear();
                                    }
                                });
                            });
                    });
                });

                // 行内新建资源输入框
                if self.creating_new {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("新建资源名:").size(11.0).color(ACCENT_ICE));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.new_name_buf)
                                .desired_width(220.0)
                                .font(egui::FontId::monospace(11.5)),
                        );
                        let confirm = ui.small_button("创建").clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if confirm {
                            let nm = self.new_name_buf.trim().to_string();
                            if !nm.is_empty() {
                                self.archive.upsert_entry(nm.clone(), Vec::new());
                                self.selected_name = Some(nm.clone());
                                self.sync_edit_buffer();
                                self.save_archive(tx, Some(&format!("已在资源包内新建: {}", nm)));
                            }
                            self.creating_new = false;
                        }
                        if ui.small_button("取消").clicked() {
                            self.creating_new = false;
                        }
                    });
                }

                // 行内重命名输入框
                if self.renaming {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("重命名为:").size(11.0).color(STATUS_AMBER));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.rename_buf)
                                .desired_width(220.0)
                                .font(egui::FontId::monospace(11.5)),
                        );
                        let confirm = ui.small_button("确定").clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                        if confirm {
                            if let Some(old_name) = self.selected_name.clone() {
                                match self.archive.rename_entry(&old_name, &self.rename_buf) {
                                    Ok(new_name) => {
                                        if let Some(t) = self.thumbs.remove(&old_name) {
                                            self.thumbs.insert(new_name.clone(), t);
                                        }
                                        self.selected_name = Some(new_name.clone());
                                        self.sync_edit_buffer();
                                        self.save_archive(
                                            tx,
                                            Some(&format!("已重命名: {} -> {}", old_name, new_name)),
                                        );
                                    }
                                    Err(e) => {
                                        let _ = tx.send(IdeEvent::Log(LogEntry {
                                            ts: now_hms(),
                                            stream: LogStream::Stderr,
                                            text: e,
                                        }));
                                    }
                                }
                            }
                            self.renaming = false;
                        }
                        if ui.small_button("取消").clicked() {
                            self.renaming = false;
                        }
                    });
                }
            });

        let sep_top = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep_top, 0.0, HAIRLINE);

        if let Some(err) = &self.load_error {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new(err).color(Color32::from_rgb(255, 110, 110)));
                });
        }

        // 过滤后的条目列表
        let q = self.search_query.trim().to_lowercase();
        let filtered_names: Vec<(String, usize)> = self
            .archive
            .entries
            .iter()
            .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
            .map(|e| (e.name.clone(), e.data.len()))
            .collect();
        let total_cnt = self.archive.entries.len();
        let filtered_cnt = filtered_names.len();

        // 预解码可见图片缩略图
        for (name, _) in &filtered_names {
            if is_image_name(name) {
                self.ensure_thumb(&ctx, name);
            }
        }

        // ==================== 2. 底部状态栏（保留最底部 24px） ====================
        let total_rect = ui.available_rect_before_wrap();
        let footer_h = 24.0;
        let body_h = (total_rect.height() - footer_h - 1.0).max(120.0);

        // ==================== 3. 中间左右双栏（左 62% 卡片网格 | 右 38% 预览与编辑） ====================
        let mut newly_selected: Option<String> = None;
        let mut ctx_delete: Option<String> = None;
        let mut ctx_rename: Option<String> = None;
        let mut ctx_export: Option<String> = None;

        ui.allocate_ui(Vec2::new(total_rect.width(), body_h), |ui| {
            let right_w = (total_rect.width() * 0.38).clamp(280.0, 500.0);

            // 右侧预览区
            egui::SidePanel::right(ui.id().with("rc_preview_panel"))
                .exact_width(right_w)
                .resizable(true)
                .min_width(240.0)
                .max_width((total_rect.width() * 0.58).max(320.0))
                .frame(egui::Frame::NONE.fill(BG_STAGE))
                .show_inside(ui, |ui| {
                    // 右侧标题栏
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("预览")
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_SECONDARY),
                                );
                                if let Some(sel) = &self.selected_name {
                                    ui.label(
                                        RichText::new(sel)
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_BRIGHT),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if self.edit_target.is_some() && self.edit_dirty {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("保存修改")
                                                            .size(10.5)
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(RUN_FILL)
                                                    .corner_radius(CornerRadius::same(5)),
                                                )
                                                .clicked()
                                            {
                                                if let Some(target) = self.edit_target.clone() {
                                                    self.archive.upsert_entry(
                                                        target.clone(),
                                                        self.edit_text.as_bytes().to_vec(),
                                                    );
                                                    self.edit_dirty = false;
                                                    self.save_archive(
                                                        tx,
                                                        Some(&format!("已保存资源修改: {}", target)),
                                                    );
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                        });

                    let psep = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
                        .0;
                    ui.painter().rect_filled(psep, 0.0, HAIRLINE);

                    // 右侧预览主体
                    if let Some(sel) = self.selected_name.clone() {
                        if let Some(ent) = self.archive.entries.iter().find(|e| e.name == sel).cloned() {
                            if is_image_name(&sel) {
                                self.ensure_thumb(&ctx, &sel);
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(12, 10))
                                    .show(ui, |ui| {
                                        if let Some(Some(thumb)) = self.thumbs.get(&sel) {
                                            let avail = Vec2::new(
                                                ui.available_width(),
                                                (ui.available_height() - 96.0).max(140.0),
                                            );
                                            let (stage, _) =
                                                ui.allocate_exact_size(avail, Sense::hover());
                                            ui.painter().rect(
                                                stage,
                                                CornerRadius::same(8),
                                                BG_EDITOR,
                                                Stroke::new(1.0_f32, HAIRLINE),
                                                egui::StrokeKind::Inside,
                                            );
                                            let iw = thumb.size[0].max(1) as f32;
                                            let ih = thumb.size[1].max(1) as f32;
                                            let scale = ((stage.width() - 20.0) / iw)
                                                .min((stage.height() - 20.0) / ih)
                                                .min(4.0)
                                                .max(0.05);
                                            let draw_r = Rect::from_center_size(
                                                stage.center(),
                                                Vec2::new(iw * scale, ih * scale),
                                            );
                                            ui.painter().image(
                                                thumb.tex.id(),
                                                draw_r,
                                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                Color32::WHITE,
                                            );
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} × {} px  ·  {}",
                                                    thumb.size[0],
                                                    thumb.size[1],
                                                    format_rc_size(ent.data.len())
                                                ))
                                                .monospace()
                                                .size(11.0)
                                                .color(TEXT_SECONDARY),
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new("无法解码该图片文件")
                                                    .color(TEXT_MUTED),
                                            );
                                        }

                                        ui.add_space(6.0);
                                        ui.horizontal_wrapped(|ui| {
                                            if ui.small_button("插入找图代码").clicked() {
                                                let code = format!(
                                                    "local tpl = files.ReadBytes(\"./res/{}\")\nlocal x, y = images.FindImage(0, 0, 0, 0, tpl, false, false, 0.85, 0)\nif x ~= -1 then\n    motion.Click(x, y)\nend",
                                                    sel
                                                );
                                                action = RcViewerAction::InsertCode(code);
                                            }
                                            if ui.small_button("复制路径").clicked() {
                                                ui.ctx().copy_text(format!("./res/{}", sel));
                                            }
                                        });
                                    });
                            } else if self.edit_target.as_deref() == Some(sel.as_str()) {
                                // 文本资源在线编辑
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        let ed_h = (ui.available_height() - 34.0).max(100.0);
                                        egui::ScrollArea::vertical()
                                            .id_salt(("rc_text_editor", &sel))
                                            .max_height(ed_h)
                                            .show(ui, |ui| {
                                                let resp = ui.add_sized(
                                                    Vec2::new(ui.available_width(), ed_h),
                                                    egui::TextEdit::multiline(&mut self.edit_text)
                                                        .font(egui::FontId::monospace(12.0))
                                                        .code_editor(),
                                                );
                                                if resp.changed() {
                                                    self.edit_dirty = true;
                                                }
                                            });
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format_rc_size(self.edit_text.len()))
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(TEXT_MUTED),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("插入读取代码").clicked() {
                                                        action = RcViewerAction::InsertCode(format!(
                                                            "local txt = files.Read(\"./res/{}\")",
                                                            sel
                                                        ));
                                                    }
                                                    if ui.small_button("复制路径").clicked() {
                                                        ui.ctx().copy_text(format!("./res/{}", sel));
                                                    }
                                                },
                                            );
                                        });
                                    });
                            } else {
                                // 其他二进制文件摘要
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(14, 14))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("二进制资源文件")
                                                .size(12.0)
                                                .strong()
                                                .color(TEXT_BRIGHT),
                                        );
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "名称: {}\n大小: {}\nCRC32: {:08x}",
                                                sel,
                                                format_rc_size(ent.data.len()),
                                                crc32fast::hash(&ent.data)
                                            ))
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                        );
                                        ui.add_space(10.0);
                                        if ui.small_button("插入读取代码").clicked() {
                                            action = RcViewerAction::InsertCode(format!(
                                                "local data = files.ReadBytes(\"./res/{}\")",
                                                sel
                                            ));
                                        }
                                    });
                            }
                        }
                    } else {
                        // 空预览占位（与参考图完全一致）
                        ui.centered_and_justified(|ui| {
                            ui.vertical_centered(|ui| {
                                ui.add_space(60.0);
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                                paint_image_placeholder_icon(ui.painter(), ir, ACCENT_ICE);
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new("选择资源进行预览")
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                );
                            });
                        });
                    }
                });

            // 左侧主卡片网格区
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(BG_EDITOR))
                .show_inside(ui, |ui| {
                    // 左上角标题 + 数量
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("资源")
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_SECONDARY),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(filtered_cnt.to_string())
                                                .monospace()
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            });
                        });

                    egui::ScrollArea::vertical()
                        .id_salt(("rc_grid_scroll", &self.path))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            egui::Frame::NONE
                                .inner_margin(Margin::symmetric(14, 6))
                                .show(ui, |ui| {
                                    if filtered_names.is_empty() {
                                        ui.add_space(40.0);
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new(if total_cnt == 0 {
                                                    "资源包为空，点击左上角「+ 导入资源」添加图片或文本"
                                                } else {
                                                    "未找到匹配的资源"
                                                })
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                            );
                                        });
                                        return;
                                    }

                                    let card_w = 114.0_f32;
                                    let card_gap = 12.0_f32;
                                    let cols = (((ui.available_width() + card_gap)
                                        / (card_w + card_gap))
                                        .floor() as usize)
                                        .max(1);

                                    for chunk in filtered_names.chunks(cols) {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = card_gap;
                                            for (name, byte_len) in chunk {
                                                let is_sel =
                                                    self.selected_name.as_deref() == Some(name.as_str());
                                                let (card_rect, resp) = ui.allocate_exact_size(
                                                    Vec2::new(card_w, 126.0),
                                                    Sense::click(),
                                                );

                                                let thumb_rect = Rect::from_min_size(
                                                    card_rect.min,
                                                    Vec2::new(card_w, 84.0),
                                                );

                                                let fill = if is_sel {
                                                    GLASS_ACTIVE
                                                } else if resp.hovered() {
                                                    GLASS_HOVER
                                                } else {
                                                    GLASS_CARD
                                                };
                                                let stroke = if is_sel {
                                                    Stroke::new(1.5_f32, ACCENT_ICE)
                                                } else if resp.hovered() {
                                                    Stroke::new(1.0_f32, GLASS_BORDER_STRONG)
                                                } else {
                                                    Stroke::new(1.0_f32, HAIRLINE)
                                                };
                                                ui.painter().rect(
                                                    thumb_rect,
                                                    CornerRadius::same(7),
                                                    fill,
                                                    stroke,
                                                    egui::StrokeKind::Inside,
                                                );

                                                // 缩略图或文件类型卡片徽章
                                                if let Some(Some(thumb)) = self.thumbs.get(name) {
                                                    let iw = thumb.size[0].max(1) as f32;
                                                    let ih = thumb.size[1].max(1) as f32;
                                                    let sc = ((thumb_rect.width() - 12.0) / iw)
                                                        .min((thumb_rect.height() - 12.0) / ih)
                                                        .min(2.0)
                                                        .max(0.05);
                                                    let dr = Rect::from_center_size(
                                                        thumb_rect.center(),
                                                        Vec2::new(iw * sc, ih * sc),
                                                    );
                                                    ui.painter().image(
                                                        thumb.tex.id(),
                                                        dr,
                                                        Rect::from_min_max(
                                                            Pos2::ZERO,
                                                            Pos2::new(1.0, 1.0),
                                                        ),
                                                        Color32::WHITE,
                                                    );
                                                } else {
                                                    let ext = Path::new(name)
                                                        .extension()
                                                        .and_then(|s| s.to_str())
                                                        .unwrap_or("FILE")
                                                        .to_uppercase();
                                                    paint_doc_lines_icon(
                                                        ui.painter(),
                                                        Pos2::new(
                                                            thumb_rect.center().x,
                                                            thumb_rect.center().y - 10.0,
                                                        ),
                                                        TEXT_SECONDARY,
                                                    );
                                                    ui.painter().text(
                                                        Pos2::new(
                                                            thumb_rect.center().x,
                                                            thumb_rect.center().y + 15.0,
                                                        ),
                                                        egui::Align2::CENTER_CENTER,
                                                        ext,
                                                        egui::FontId::monospace(10.0),
                                                        TEXT_MUTED,
                                                    );
                                                }

                                                // 底部文件名 + 大小
                                                let disp = truncate_chars(name, 16);
                                                ui.painter().text(
                                                    Pos2::new(card_rect.left() + 2.0, thumb_rect.bottom() + 6.0),
                                                    egui::Align2::LEFT_TOP,
                                                    disp,
                                                    egui::FontId::proportional(11.0),
                                                    if is_sel { TEXT_BRIGHT } else { TEXT_PRIMARY },
                                                );
                                                ui.painter().text(
                                                    Pos2::new(card_rect.left() + 2.0, thumb_rect.bottom() + 23.0),
                                                    egui::Align2::LEFT_TOP,
                                                    format_rc_size(*byte_len),
                                                    egui::FontId::monospace(10.0),
                                                    TEXT_MUTED,
                                                );

                                                if resp.clicked() {
                                                    newly_selected = Some(name.clone());
                                                }
                                                resp.clone().on_hover_text(format!(
                                                    "{}\n大小: {}",
                                                    name,
                                                    format_rc_size(*byte_len)
                                                ));
                                                resp.context_menu(|ui| {
                                                    if ui.button("导出到本地...").clicked() {
                                                        ctx_export = Some(name.clone());
                                                        ui.close_menu();
                                                    }
                                                    if ui.button("重命名").clicked() {
                                                        ctx_rename = Some(name.clone());
                                                        ui.close_menu();
                                                    }
                                                    if ui.button("复制 Lua 路径").clicked() {
                                                        ui.ctx().copy_text(format!("./res/{}", name));
                                                        ui.close_menu();
                                                    }
                                                    ui.separator();
                                                    if ui.button("删除").clicked() {
                                                        ctx_delete = Some(name.clone());
                                                        ui.close_menu();
                                                    }
                                                });
                                            }
                                        });
                                        ui.add_space(10.0);
                                    }
                                });
                        });
                });
        });

        // 延迟应用选中 / 右键操作
        if let Some(name) = newly_selected {
            self.selected_name = Some(name);
            self.sync_edit_buffer();
        }
        if let Some(name) = ctx_export {
            self.selected_name = Some(name);
            self.export_selected(tx);
        }
        if let Some(name) = ctx_rename {
            self.selected_name = Some(name.clone());
            self.renaming = true;
            self.creating_new = false;
            self.rename_buf = name;
        }
        if let Some(name) = ctx_delete {
            self.selected_name = Some(name);
            self.delete_selected(tx);
        }

        // ==================== 4. 底部信息条（左：资源数量 | 右：.rc 路径） ====================
        let sep_bot = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep_bot, 0.0, HAIRLINE);

        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .inner_margin(Margin::symmetric(12, 0))
            .show(ui, |ui| {
                ui.set_height(footer_h);
                ui.horizontal_centered(|ui| {
                    let count_str = if q.is_empty() {
                        format!("{} 个资源", total_cnt)
                    } else {
                        format!("{} / {} 个资源", filtered_cnt, total_cnt)
                    };
                    ui.label(RichText::new(count_str).size(10.5).color(TEXT_MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let path_str = self.path.to_string_lossy().replace('\\', "/");
                        ui.label(
                            RichText::new(path_str)
                                .monospace()
                                .size(10.0)
                                .color(TEXT_MUTED),
                        );
                    });
                });
            });

        let _ = RUN_FILL_HOVER;
        action
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let cnt = s.chars().count();
    if cnt <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn paint_doc_lines_icon(painter: &egui::Painter, center: Pos2, col: Color32) {
    let st = Stroke::new(1.5_f32, col);
    painter.line_segment(
        [Pos2::new(center.x - 10.0, center.y - 6.0), Pos2::new(center.x + 10.0, center.y - 6.0)],
        st,
    );
    painter.line_segment(
        [Pos2::new(center.x - 10.0, center.y), Pos2::new(center.x + 10.0, center.y)],
        st,
    );
    painter.line_segment(
        [Pos2::new(center.x - 10.0, center.y + 6.0), Pos2::new(center.x + 4.0, center.y + 6.0)],
        st,
    );
}

fn paint_image_placeholder_icon(painter: &egui::Painter, r: Rect, col: Color32) {
    let st = Stroke::new(1.6_f32, col);
    painter.rect_stroke(r.shrink(2.0), CornerRadius::same(5), st, egui::StrokeKind::Inside);
    painter.circle_stroke(Pos2::new(r.left() + r.width() * 0.34, r.top() + r.height() * 0.36), 3.0, st);
    painter.line_segment(
        [
            Pos2::new(r.left() + 6.0, r.bottom() - 7.0),
            Pos2::new(r.center().x - 2.0, r.center().y + 1.0),
        ],
        st,
    );
    painter.line_segment(
        [
            Pos2::new(r.center().x - 2.0, r.center().y + 1.0),
            Pos2::new(r.center().x + 4.0, r.center().y + 5.0),
        ],
        st,
    );
    painter.line_segment(
        [
            Pos2::new(r.center().x + 4.0, r.center().y + 5.0),
            Pos2::new(r.right() - 6.0, r.center().y - 3.0),
        ],
        st,
    );
}
