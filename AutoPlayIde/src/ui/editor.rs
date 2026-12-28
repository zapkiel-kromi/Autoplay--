use crate::core::lua_lsp::{
    self, byte_to_char_idx, char_idx_to_byte, is_ident_char, CompletionItem, CompletionKind,
    DefinitionTarget, DiagSeverity, DiagnosticItem, SignatureHint,
};
use crate::core::snippets::ApiEntry;
use crate::ui::lua_highlight::{
    highlight_lua_with_line_height, highlight_xml_with_line_height,
};
use crate::ui::theme::{
    self, rgba, ACCENT_ICE, ACCENT_LILAC, BG_SIDEBAR, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CARD, GLASS_HOVER, HAIRLINE, STATUS_AMBER, STATUS_GREEN, STATUS_RED,
    TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Color32, CornerRadius, Key, Margin, Modifiers, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct EditorAction {
    pub jump_to_file: Option<(PathBuf, usize)>,
    pub open_api_doc: Option<Arc<ApiEntry>>,
    pub toast_msg: Option<String>,
    pub content_changed: bool,
    pub request_lsp_completion: Option<(usize, usize)>,
}

impl Default for EditorAction {
    fn default() -> Self {
        Self {
            jump_to_file: None,
            open_api_doc: None,
            toast_msg: None,
            content_changed: false,
            request_lsp_completion: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SearchHit {
    pub path: PathBuf,
    pub file_name: String,
    pub line: usize,
    pub preview: String,
}

pub const DEFAULT_EDITOR_FONT_SIZE: f32 = 14.0;
pub const MIN_EDITOR_FONT_SIZE: f32 = 9.0;
pub const MAX_EDITOR_FONT_SIZE: f32 = 32.0;

#[derive(Debug)]
pub struct EditorAssistState {
    // 编辑器字体大小（支持 Ctrl+滚轮缩放，默认 14.0px）
    pub font_size: f32,

    // 自动补全弹窗状态
    pub comp_open: bool,
    pub comp_items: Vec<CompletionItem>,
    pub comp_selected: usize,
    pub comp_replace_start: usize,
    pub comp_caret_pos: Pos2,
    pub last_cursor_char: usize,
    pub last_selection: Option<(usize, usize)>,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub pending_cursor_char: Option<usize>,
    pub force_sig_hint: bool,

    // 查找 / 替换 / 跳转行 / 重命名 / 全局搜索
    pub find_open: bool,
    pub replace_open: bool,
    pub find_query: String,
    pub replace_text: String,
    pub find_case_sensitive: bool,
    pub find_match_idx: usize,

    pub goto_open: bool,
    pub goto_input: String,

    pub rename_open: bool,
    pub rename_old: String,
    pub rename_new: String,

    pub global_search_open: bool,
    pub global_query: String,
    pub global_hits: Vec<SearchHit>,
}

impl Default for EditorAssistState {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_EDITOR_FONT_SIZE,
            comp_open: false,
            comp_items: Vec::new(),
            comp_selected: 0,
            comp_replace_start: 0,
            comp_caret_pos: Pos2::ZERO,
            last_cursor_char: 0,
            last_selection: None,
            cursor_line: 1,
            cursor_col: 1,
            pending_cursor_char: None,
            force_sig_hint: false,
            find_open: false,
            replace_open: false,
            find_query: String::new(),
            replace_text: String::new(),
            find_case_sensitive: false,
            find_match_idx: 0,
            goto_open: false,
            goto_input: String::new(),
            rename_open: false,
            rename_old: String::new(),
            rename_new: String::new(),
            global_search_open: false,
            global_query: String::new(),
            global_hits: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TabUndoState {
    pub undo_stack: Vec<String>,
    pub redo_stack: Vec<String>,
}

impl TabUndoState {
    pub fn record(&mut self, prev: String) {
        if self.undo_stack.last().map(|s| s.as_str()) == Some(prev.as_str()) {
            return;
        }
        self.undo_stack.push(prev);
        if self.undo_stack.len() > 120 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, current: &mut String) -> bool {
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack.push(current.clone());
            *current = prev;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self, current: &mut String) -> bool {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(current.clone());
            *current = next;
            true
        } else {
            false
        }
    }
}

pub fn line_col_from_char(text: &str, char_idx: usize) -> (usize, usize) {
    let b = char_idx_to_byte(text, char_idx);
    let prefix = &text[..b];
    let line = prefix.bytes().filter(|&c| c == b'\n').count() + 1;
    let col = prefix
        .rsplit('\n')
        .next()
        .map(|l| l.chars().count() + 1)
        .unwrap_or(1);
    (line, col)
}

pub fn char_idx_of_line(text: &str, target_line_1based: usize) -> usize {
    if target_line_1based <= 1 {
        return 0;
    }
    let mut cur_line = 1usize;
    for (ci, ch) in text.chars().enumerate() {
        if ch == '\n' {
            cur_line += 1;
            if cur_line == target_line_1based {
                return ci + 1;
            }
        }
    }
    text.chars().count()
}

fn line_byte_bounds(text: &str, byte_pos: usize) -> (usize, usize) {
    let clamped = byte_pos.min(text.len());
    let start = text[..clamped].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = text[clamped..]
        .find('\n')
        .map(|i| clamped + i)
        .unwrap_or(text.len());
    (start, end)
}

fn ident_under_cursor(text: &str, cursor_char: usize) -> Option<String> {
    let b = char_idx_to_byte(text, cursor_char);
    let mut s = b;
    for (idx, ch) in text[..b].char_indices().rev() {
        if is_ident_char(ch) {
            s = idx;
        } else {
            break;
        }
    }
    let mut e = b;
    for (idx, ch) in text[b..].char_indices() {
        if is_ident_char(ch) {
            e = b + idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let word = &text[s..e];
    if word.is_empty() {
        None
    } else {
        Some(word.to_string())
    }
}

fn rename_identifier_in_text(text: &str, old_ident: &str, new_ident: &str) -> (String, usize) {
    if old_ident.is_empty() || new_ident.is_empty() || old_ident == new_ident {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // 保留字符串与注释外/内的边界，精确按标识符切分
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            if word == old_ident {
                out.push_str(new_ident);
                count += 1;
            } else {
                out.push_str(word);
            }
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, count)
}

fn find_all_occurrences(text: &str, query: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if case_sensitive {
        let mut off = 0;
        while let Some(pos) = text[off..].find(query) {
            let b = off + pos;
            let c_start = byte_to_char_idx(text, b);
            let c_end = byte_to_char_idx(text, b + query.len());
            out.push((c_start, c_end));
            off = b + query.len().max(1);
        }
    } else {
        let hay = text.to_lowercase();
        let needle = query.to_lowercase();
        if needle.is_empty() {
            return out;
        }
        let mut off = 0;
        while let Some(pos) = hay[off..].find(&needle) {
            let b = off + pos;
            let c_start = hay[..b].chars().count();
            let c_end = c_start + needle.chars().count();
            out.push((c_start, c_end));
            off = b + needle.len().max(1);
        }
    }
    out
}

pub fn run_global_project_search(project_root: &Path, query: &str) -> Vec<SearchHit> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let ql = q.to_lowercase();
    let mut hits = Vec::new();

    fn walk(dir: &Path, ql: &str, hits: &mut Vec<SearchHit>) {
        if hits.len() >= 200 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with('.') && name != "libs" && name != "动态库" {
                    walk(&p, ql, hits);
                }
            } else {
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !matches!(ext.as_str(), "lua" | "ui" | "xml" | "txt" | "json" | "md") {
                    continue;
                }
                let Ok(content) = std::fs::read_to_string(&p) else {
                    continue;
                };
                let fname = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                for (idx, line) in content.lines().enumerate() {
                    if line.to_lowercase().contains(ql) {
                        hits.push(SearchHit {
                            path: p.clone(),
                            file_name: fname.clone(),
                            line: idx + 1,
                            preview: line.trim().chars().take(90).collect(),
                        });
                        if hits.len() >= 200 {
                            return;
                        }
                    }
                }
            }
        }
    }

    walk(project_root, &ql, &mut hits);
    hits
}

fn kind_color(kind: CompletionKind) -> Color32 {
    match kind {
        CompletionKind::Module => ACCENT_ICE,
        CompletionKind::Function => Color32::from_rgb(130, 170, 255),
        CompletionKind::Method => ACCENT_LILAC,
        CompletionKind::Field => STATUS_AMBER,
        CompletionKind::Variable => STATUS_GREEN,
        CompletionKind::Snippet => Color32::from_rgb(240, 140, 195),
        CompletionKind::Keyword => TEXT_SECONDARY,
    }
}

pub fn show_code_editor(
    ui: &mut egui::Ui,
    path: &Path,
    rel_display: &str,
    content: &mut String,
    undo: &mut TabUndoState,
    diagnostics: &[DiagnosticItem],
    project_root: Option<&Path>,
    project_symbols: &[(String, String, PathBuf, usize)],
    assist: &mut EditorAssistState,
) -> EditorAction {
    let mut action = EditorAction::default();
    let is_lua = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("lua"))
        .unwrap_or(false);
    let te_id = ui.id().with(("autoplay_code_te", path));
    let before_snapshot = content.clone();

    // 1. 面包屑 + GoLand 快捷工具条
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(14, 0))
        .show(ui, |ui| {
            ui.set_height(28.0);
            ui.horizontal_centered(|ui| {
                ui.label(RichText::new(rel_display).size(11.0).color(TEXT_MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if assist.font_size < MIN_EDITOR_FONT_SIZE {
                        assist.font_size = DEFAULT_EDITOR_FONT_SIZE;
                    }
                    let zoom_pct = (assist.font_size / DEFAULT_EDITOR_FONT_SIZE * 100.0).round() as i32;
                    let zoom_btn = ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("{}px ({}%)", assist.font_size.round() as i32, zoom_pct))
                                    .monospace()
                                    .size(10.5)
                                    .color(if (assist.font_size - DEFAULT_EDITOR_FONT_SIZE).abs() > 0.1 {
                                        ACCENT_ICE
                                    } else {
                                        TEXT_SECONDARY
                                    }),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .on_hover_text("Ctrl + 滚轮缩放编辑器字体 (9~32px)\nCtrl + +/- 缩放，点击或 Ctrl+0 重置为 14px");
                    if zoom_btn.clicked() {
                        assist.font_size = DEFAULT_EDITOR_FONT_SIZE;
                    }
                    if is_lua {
                        let fmt_btn = ui
                            .add(
                                egui::Button::new(
                                    RichText::new("格式化 Ctrl+Alt+L")
                                        .size(10.5)
                                        .color(TEXT_SECONDARY),
                                )
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .on_hover_text("按 4 空格规范缩进自动格式化当前 Lua 文件");
                        if fmt_btn.clicked() {
                            undo.record(content.clone());
                            *content = lua_lsp::format_lua_code(content);
                            action.content_changed = true;
                            action.toast_msg = Some("已自动格式化当前 Lua 文件".to_string());
                        }
                    }
                    let find_btn = ui.add(
                        egui::Button::new(
                            RichText::new("查找 Ctrl+F")
                                .size(10.5)
                                .color(TEXT_SECONDARY),
                        )
                        .fill(if assist.find_open { GLASS_ACTIVE } else { GLASS_CARD })
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(5)),
                    );
                    if find_btn.clicked() {
                        assist.find_open = !assist.find_open;
                    }
                    let gsearch_btn = ui.add(
                        egui::Button::new(
                            RichText::new("全局搜索 Ctrl+Shift+F")
                                .size(10.5)
                                .color(TEXT_SECONDARY),
                        )
                        .fill(if assist.global_search_open { GLASS_ACTIVE } else { GLASS_CARD })
                        .stroke(Stroke::new(1.0_f32, HAIRLINE))
                        .corner_radius(CornerRadius::same(5)),
                    );
                    if gsearch_btn.clicked() {
                        assist.global_search_open = !assist.global_search_open;
                    }
                    let err_cnt = diagnostics
                        .iter()
                        .filter(|d| d.severity == DiagSeverity::Error)
                        .count();
                    let warn_cnt = diagnostics
                        .iter()
                        .filter(|d| d.severity == DiagSeverity::Warning)
                        .count();
                    if err_cnt > 0 || warn_cnt > 0 {
                        ui.label(
                            RichText::new(format!("{} 错误 · {} 警告", err_cnt, warn_cnt))
                                .size(10.5)
                                .color(if err_cnt > 0 { STATUS_RED } else { STATUS_AMBER }),
                        );
                    } else if is_lua {
                        ui.label(RichText::new("✓ 语法正常").size(10.5).color(STATUS_GREEN));
                    }
                });
            });
        });

    let sep2 = ui
        .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
        .0;
    ui.painter().rect_filled(sep2, 0.0, rgba(255, 255, 255, 10));

    // 2. 顶部悬浮工具栏：查找/替换 (Ctrl+F / Ctrl+H)、跳转行 (Ctrl+G)、重命名 (Shift+F6)、全局搜索 (Ctrl+Shift+F)
    if assist.find_open {
        let matches = find_all_occurrences(content, &assist.find_query, assist.find_case_sensitive);
        if assist.find_match_idx >= matches.len() {
            assist.find_match_idx = 0;
        }
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("查找:").size(11.0).color(TEXT_SECONDARY));
                    let f_resp = ui.add(
                        egui::TextEdit::singleline(&mut assist.find_query)
                            .desired_width(180.0)
                            .font(egui::FontId::monospace(12.0))
                            .hint_text("输入关键词..."),
                    );
                    let cnt_text = if matches.is_empty() {
                        "0/0".to_string()
                    } else {
                        format!("{}/{}", assist.find_match_idx + 1, matches.len())
                    };
                    ui.label(RichText::new(cnt_text).size(11.0).color(TEXT_MUTED));
                    let go_next = ui.small_button("下一个").clicked()
                        || (f_resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
                    let go_prev = ui.small_button("上一个").clicked();
                    if go_next && !matches.is_empty() {
                        assist.find_match_idx = (assist.find_match_idx + 1) % matches.len();
                        assist.pending_cursor_char = Some(matches[assist.find_match_idx].0);
                    }
                    if go_prev && !matches.is_empty() {
                        assist.find_match_idx = if assist.find_match_idx == 0 {
                            matches.len() - 1
                        } else {
                            assist.find_match_idx - 1
                        };
                        assist.pending_cursor_char = Some(matches[assist.find_match_idx].0);
                    }
                    ui.checkbox(&mut assist.find_case_sensitive, "区分大小写");
                    if ui.small_button(if assist.replace_open { "收起替换" } else { "替换" }).clicked() {
                        assist.replace_open = !assist.replace_open;
                    }
                    if ui.small_button("×").clicked() {
                        assist.find_open = false;
                        assist.replace_open = false;
                    }
                });
                if assist.replace_open {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("替换:").size(11.0).color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut assist.replace_text)
                                .desired_width(180.0)
                                .font(egui::FontId::monospace(12.0))
                                .hint_text("替换为..."),
                        );
                        if ui.small_button("替换当前").clicked() && !matches.is_empty() {
                            let (cs, ce) = matches[assist.find_match_idx];
                            let bs = char_idx_to_byte(content, cs);
                            let be = char_idx_to_byte(content, ce);
                            undo.record(content.clone());
                            content.replace_range(bs..be, &assist.replace_text);
                            action.content_changed = true;
                        }
                        if ui.small_button("全部替换").clicked() && !assist.find_query.is_empty() {
                            undo.record(content.clone());
                            let mut replaced = 0usize;
                            for &(cs, ce) in matches.iter().rev() {
                                let bs = char_idx_to_byte(content, cs);
                                let be = char_idx_to_byte(content, ce);
                                content.replace_range(bs..be, &assist.replace_text);
                                replaced += 1;
                            }
                            if replaced > 0 {
                                action.content_changed = true;
                                action.toast_msg = Some(format!("已替换 {} 处匹配", replaced));
                            }
                        }
                    });
                }
            });
    }

    if assist.goto_open {
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("跳转到行 (Ctrl+G):").size(11.0).color(TEXT_SECONDARY));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut assist.goto_input)
                            .desired_width(90.0)
                            .font(egui::FontId::monospace(12.0)),
                    );
                    if ui.small_button("跳转").clicked()
                        || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        if let Ok(line_num) = assist.goto_input.trim().parse::<usize>() {
                            assist.pending_cursor_char = Some(char_idx_of_line(content, line_num));
                            assist.goto_open = false;
                        }
                    }
                    if ui.small_button("×").clicked() {
                        assist.goto_open = false;
                    }
                });
            });
    }

    if assist.rename_open {
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .stroke(Stroke::new(1.0_f32, ACCENT_ICE))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("重命名符号 '{}' ->", assist.rename_old))
                            .size(11.0)
                            .color(ACCENT_ICE),
                    );
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut assist.rename_new)
                            .desired_width(160.0)
                            .font(egui::FontId::monospace(12.0)),
                    );
                    if ui.small_button("应用重命名").clicked()
                        || (resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                    {
                        let (new_txt, cnt) = rename_identifier_in_text(
                            content,
                            &assist.rename_old,
                            assist.rename_new.trim(),
                        );
                        if cnt > 0 {
                            undo.record(content.clone());
                            *content = new_txt;
                            action.content_changed = true;
                            action.toast_msg = Some(format!(
                                "已将 '{}' 重命名为 '{}' ({} 处)",
                                assist.rename_old,
                                assist.rename_new.trim(),
                                cnt
                            ));
                        }
                        assist.rename_open = false;
                    }
                    if ui.small_button("取消").clicked() {
                        assist.rename_open = false;
                    }
                });
            });
    }

    if assist.global_search_open {
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("全局搜索:").size(11.0).color(ACCENT_ICE));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut assist.global_query)
                            .desired_width(220.0)
                            .font(egui::FontId::monospace(12.0))
                            .hint_text("跨文件搜索全部 .lua / .rc ..."),
                    );
                    if resp.changed() || ui.small_button("搜索").clicked() {
                        if let Some(root) = project_root {
                            assist.global_hits = run_global_project_search(root, &assist.global_query);
                        }
                    }
                    ui.label(
                        RichText::new(format!("{} 处结果", assist.global_hits.len()))
                            .size(10.5)
                            .color(TEXT_MUTED),
                    );
                    if ui.small_button("×").clicked() {
                        assist.global_search_open = false;
                    }
                });
                if !assist.global_hits.is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("global_search_hits")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            for hit in &assist.global_hits {
                                let row_text = format!(
                                    "{}:{}   {}",
                                    hit.file_name, hit.line, hit.preview
                                );
                                if ui
                                    .selectable_label(
                                        false,
                                        RichText::new(row_text)
                                            .monospace()
                                            .size(11.0)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .clicked()
                                {
                                    action.jump_to_file = Some((hit.path.clone(), hit.line));
                                }
                            }
                        });
                }
            });
    }

    // 3. 拦截 GoLand 快捷键（在 TextEdit 处理键盘事件前先处理补全弹窗与专用快捷键）
    let editor_focused = ui.memory(|m| m.has_focus(te_id));
    let mut accept_comp_idx: Option<usize> = None;

    if editor_focused && assist.comp_open && !assist.comp_items.is_empty() {
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                assist.comp_selected = (assist.comp_selected + 1) % assist.comp_items.len();
            } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                assist.comp_selected = if assist.comp_selected == 0 {
                    assist.comp_items.len() - 1
                } else {
                    assist.comp_selected - 1
                };
            } else if i.consume_key(Modifiers::NONE, Key::Tab)
                || i.consume_key(Modifiers::NONE, Key::Enter)
            {
                accept_comp_idx = Some(assist.comp_selected);
            } else if i.consume_key(Modifiers::NONE, Key::Escape) {
                assist.comp_open = false;
            }
        });
    }

    // 处理 GoLand 轮椅快捷键
    if editor_focused {
        let mut cur_char = assist.last_cursor_char.min(content.chars().count());
        let mut cur_sel = assist.last_selection;
        let mut did_shortcut_edit = false;

        ui.input_mut(|i| {
            // Ctrl+F / Ctrl+H / Ctrl+G / Ctrl+Shift+F
            if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::F) {
                assist.global_search_open = true;
                if let Some(w) = ident_under_cursor(content, cur_char) {
                    assist.global_query = w;
                    if let Some(root) = project_root {
                        assist.global_hits = run_global_project_search(root, &assist.global_query);
                    }
                }
            } else if i.consume_key(Modifiers::COMMAND, Key::F) {
                assist.find_open = true;
                if let Some(w) = ident_under_cursor(content, cur_char) {
                    assist.find_query = w;
                }
            } else if i.consume_key(Modifiers::COMMAND, Key::H) {
                assist.find_open = true;
                assist.replace_open = true;
            } else if i.consume_key(Modifiers::COMMAND, Key::G) {
                assist.goto_open = true;
                assist.goto_input = assist.cursor_line.to_string();
            } else if i.consume_key(Modifiers::COMMAND | Modifiers::ALT, Key::L) && is_lua {
                undo.record(content.clone());
                *content = lua_lsp::format_lua_code(content);
                did_shortcut_edit = true;
                action.toast_msg = Some("已按 GoLand 规范格式化 Lua 代码".to_string());
            } else if i.consume_key(Modifiers::COMMAND, Key::Z) {
                if undo.undo(content) {
                    did_shortcut_edit = true;
                    assist.comp_open = false;
                }
            } else if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || i.consume_key(Modifiers::COMMAND, Key::Y)
            {
                if undo.redo(content) {
                    did_shortcut_edit = true;
                    assist.comp_open = false;
                }
            } else if i.consume_key(Modifiers::COMMAND, Key::D) {
                // GoLand 标志性快捷键：复制当前行（或选区）到下一行
                undo.record(content.clone());
                if let Some((s, e)) = cur_sel {
                    if s != e {
                        let (lo, hi) = (s.min(e), s.max(e));
                        let bs = char_idx_to_byte(content, lo);
                        let be = char_idx_to_byte(content, hi);
                        let dup = content[bs..be].to_string();
                        content.insert_str(be, &dup);
                        cur_char = hi + dup.chars().count();
                        cur_sel = None;
                        did_shortcut_edit = true;
                    }
                }
                if !did_shortcut_edit {
                    let b = char_idx_to_byte(content, cur_char);
                    let (ls, le) = line_byte_bounds(content, b);
                    let line_txt = content[ls..le].to_string();
                    let ins = format!("\n{}", line_txt);
                    content.insert_str(le, &ins);
                    cur_char = byte_to_char_idx(content, le + ins.len());
                    did_shortcut_edit = true;
                }
            } else if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::K) {
                // 删除当前行
                undo.record(content.clone());
                let b = char_idx_to_byte(content, cur_char);
                let (ls, le) = line_byte_bounds(content, b);
                let del_end = if le < content.len() { le + 1 } else { le };
                let del_start = if del_end == content.len() && ls > 0 {
                    ls - 1
                } else {
                    ls
                };
                content.replace_range(del_start..del_end, "");
                cur_char = byte_to_char_idx(content, del_start.min(content.len()));
                did_shortcut_edit = true;
            } else if i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                // Alt+Up 当前行上移
                let b = char_idx_to_byte(content, cur_char);
                let (ls, le) = line_byte_bounds(content, b);
                if ls > 0 {
                    undo.record(content.clone());
                    let prev_end = ls - 1;
                    let prev_start = content[..prev_end].rfind('\n').map(|p| p + 1).unwrap_or(0);
                    let cur_line_s = content[ls..le].to_string();
                    let prev_line_s = content[prev_start..prev_end].to_string();
                    let col_off = b - ls;
                    let swapped = format!("{}\n{}", cur_line_s, prev_line_s);
                    content.replace_range(prev_start..le, &swapped);
                    cur_char = byte_to_char_idx(content, prev_start + col_off.min(cur_line_s.len()));
                    did_shortcut_edit = true;
                }
            } else if i.consume_key(Modifiers::ALT, Key::ArrowDown) {
                // Alt+Down 当前行下移
                let b = char_idx_to_byte(content, cur_char);
                let (ls, le) = line_byte_bounds(content, b);
                if le < content.len() {
                    undo.record(content.clone());
                    let next_start = le + 1;
                    let next_end = content[next_start..]
                        .find('\n')
                        .map(|p| next_start + p)
                        .unwrap_or(content.len());
                    let cur_line_s = content[ls..le].to_string();
                    let next_line_s = content[next_start..next_end].to_string();
                    let col_off = b - ls;
                    let swapped = format!("{}\n{}", next_line_s, cur_line_s);
                    content.replace_range(ls..next_end, &swapped);
                    let new_line_start = ls + next_line_s.len() + 1;
                    cur_char = byte_to_char_idx(
                        content,
                        new_line_start + col_off.min(cur_line_s.len()),
                    );
                    did_shortcut_edit = true;
                }
            } else if i.consume_key(Modifiers::COMMAND, Key::Slash) {
                // Ctrl+/ 切换行注释 `-- `
                undo.record(content.clone());
                let (sel_lo, sel_hi) = match cur_sel {
                    Some((a, b)) if a != b => (a.min(b), a.max(b)),
                    _ => (cur_char, cur_char),
                };
                let b_lo = char_idx_to_byte(content, sel_lo);
                let b_hi = char_idx_to_byte(content, sel_hi);
                let (block_start, _) = line_byte_bounds(content, b_lo);
                let (_, block_end) = line_byte_bounds(content, b_hi);
                let slice = content[block_start..block_end].to_string();
                let lines: Vec<&str> = slice.split('\n').collect();
                let all_commented = lines
                    .iter()
                    .all(|l| l.trim().is_empty() || l.trim_start().starts_with("--"));
                let mut new_lines = Vec::with_capacity(lines.len());
                for l in lines {
                    if all_commented {
                        if let Some(pos) = l.find("-- ") {
                            let mut s = l.to_string();
                            s.replace_range(pos..pos + 3, "");
                            new_lines.push(s);
                        } else if let Some(pos) = l.find("--") {
                            let mut s = l.to_string();
                            s.replace_range(pos..pos + 2, "");
                            new_lines.push(s);
                        } else {
                            new_lines.push(l.to_string());
                        }
                    } else if l.trim().is_empty() {
                        new_lines.push(l.to_string());
                    } else {
                        let indent_len = l.len() - l.trim_start().len();
                        let mut s = String::with_capacity(l.len() + 3);
                        s.push_str(&l[..indent_len]);
                        s.push_str("-- ");
                        s.push_str(&l[indent_len..]);
                        new_lines.push(s);
                    }
                }
                let joined = new_lines.join("\n");
                content.replace_range(block_start..block_end, &joined);
                cur_char = byte_to_char_idx(content, block_start + joined.len());
                did_shortcut_edit = true;
            } else if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                // Shift+Tab 减少 4 空格缩进
                let b = char_idx_to_byte(content, cur_char);
                let (ls, le) = line_byte_bounds(content, b);
                let line_s = &content[ls..le];
                let spaces = line_s.bytes().take(4).take_while(|&c| c == b' ').count();
                if spaces > 0 {
                    undo.record(content.clone());
                    content.replace_range(ls..ls + spaces, "");
                    cur_char = cur_char.saturating_sub(spaces);
                    did_shortcut_edit = true;
                }
            } else if !assist.comp_open && i.consume_key(Modifiers::NONE, Key::Tab) {
                // Tab 插入 4 空格
                undo.record(content.clone());
                let b = char_idx_to_byte(content, cur_char);
                content.insert_str(b, "    ");
                cur_char += 4;
                did_shortcut_edit = true;
            } else if i.consume_key(Modifiers::COMMAND, Key::Space) && is_lua {
                let extra: Vec<(String, String)> = project_symbols
                    .iter()
                    .map(|(n, d, _, _)| (n.clone(), d.clone()))
                    .collect();
                let (rstart, items) = lua_lsp::instant_completions(content, cur_char, &extra);
                assist.comp_replace_start = rstart;
                assist.comp_items = items;
                assist.comp_selected = 0;
                assist.comp_open = !assist.comp_items.is_empty();
                let (ln, cl) = line_col_from_char(content, cur_char);
                action.request_lsp_completion = Some((ln.saturating_sub(1), cl.saturating_sub(1)));
            } else if i.consume_key(Modifiers::COMMAND, Key::Num0) {
                assist.font_size = DEFAULT_EDITOR_FONT_SIZE;
            } else if i.consume_key(Modifiers::COMMAND, Key::Plus)
                || i.consume_key(Modifiers::COMMAND, Key::Equals)
            {
                assist.font_size = (assist.font_size + 1.0)
                    .round()
                    .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
            } else if i.consume_key(Modifiers::COMMAND, Key::Minus) {
                assist.font_size = (assist.font_size - 1.0)
                    .round()
                    .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
            } else if i.consume_key(Modifiers::COMMAND, Key::P) {
                assist.force_sig_hint = !assist.force_sig_hint;
            } else if i.consume_key(Modifiers::COMMAND, Key::B)
                || i.consume_key(Modifiers::NONE, Key::F12)
            {
                if let Some(target) =
                    lua_lsp::find_definition(content, cur_char, path, project_symbols)
                {
                    match target {
                        DefinitionTarget::FileLocation { path: p, line } => {
                            action.jump_to_file = Some((p, line));
                        }
                        DefinitionTarget::BuiltinApi(api) => {
                            action.open_api_doc = Some(api);
                        }
                    }
                }
            } else if i.consume_key(Modifiers::SHIFT, Key::F6) {
                if let Some(w) = ident_under_cursor(content, cur_char) {
                    assist.rename_open = true;
                    assist.rename_old = w.clone();
                    assist.rename_new = w;
                }
            } else if !assist.comp_open && is_lua && i.consume_key(Modifiers::NONE, Key::Enter) {
                // GoLand 智能回车：自动继承缩进 + 块结构自动增缩进
                undo.record(content.clone());
                let b = char_idx_to_byte(content, cur_char);
                let (ls, _le) = line_byte_bounds(content, b);
                let before_cur = &content[ls..b];
                let base_indent: String = before_cur
                    .chars()
                    .take_while(|&c| c == ' ' || c == '\t')
                    .collect();
                let trimmed = before_cur.trim_end();
                let opens_block = trimmed.ends_with(" then")
                    || trimmed.ends_with(" do")
                    || trimmed.ends_with(" else")
                    || trimmed == "else"
                    || trimmed == "repeat"
                    || trimmed.ends_with('{')
                    || (trimmed.contains("function") && trimmed.ends_with(')'));
                let insert_str = if opens_block {
                    format!("\n{}    ", base_indent)
                } else {
                    format!("\n{}", base_indent)
                };
                content.insert_str(b, &insert_str);
                cur_char += insert_str.chars().count();
                did_shortcut_edit = true;
            }
        });

        if did_shortcut_edit {
            assist.pending_cursor_char = Some(cur_char);
            action.content_changed = true;
        }
    }

    // 应用自动补全选中项
    if let Some(idx) = accept_comp_idx {
        if let Some(item) = assist.comp_items.get(idx).cloned() {
            undo.record(content.clone());
            let r_start = assist.comp_replace_start.min(content.chars().count());
            let r_end = assist.last_cursor_char.min(content.chars().count()).max(r_start);
            let bs = char_idx_to_byte(content, r_start);
            let be = char_idx_to_byte(content, r_end);
            content.replace_range(bs..be, &item.insert_text);
            let mut next_cur = r_start + item.insert_text.chars().count();
            // 函数补全自动把光标落到括号内 func(|)
            if item.insert_text.ends_with("()") {
                next_cur = next_cur.saturating_sub(1);
            }
            assist.pending_cursor_char = Some(next_cur);
            assist.comp_open = false;
            action.content_changed = true;
        }
    }

    // 4. 代码滚动主视图（支持 Ctrl+滚轮缩放；行号/高亮/诊断严格按 Galley 实际行坐标 1:1 对齐）
    let editor_viewport = ui.available_rect_before_wrap();
    let pointer_in_editor = ui
        .ctx()
        .pointer_hover_pos()
        .map(|p| editor_viewport.contains(p))
        .unwrap_or(false);
    if pointer_in_editor {
        let mut wheel_steps: f32 = 0.0;
        let mut pinch_factor: f32 = 1.0;
        ui.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                    } if modifiers.ctrl || modifiers.command => {
                        let step = match unit {
                            egui::MouseWheelUnit::Point => {
                                if delta.y.abs() >= 12.0 {
                                    delta.y.signum()
                                } else {
                                    delta.y / 24.0
                                }
                            }
                            egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                                if delta.y > 0.0 {
                                    1.0
                                } else if delta.y < 0.0 {
                                    -1.0
                                } else {
                                    0.0
                                }
                            }
                        };
                        wheel_steps += step;
                    }
                    egui::Event::Zoom(f) if (*f - 1.0).abs() > f32::EPSILON => {
                        pinch_factor *= *f;
                    }
                    _ => {}
                }
            }
        });
        if wheel_steps.abs() > 0.001 {
            assist.font_size = (assist.font_size + wheel_steps)
                .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
            if wheel_steps.abs() >= 0.5 {
                assist.font_size = assist.font_size.round();
            }
        } else if (pinch_factor - 1.0).abs() > 0.001 {
            assist.font_size = (assist.font_size * pinch_factor)
                .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
        }
    }

    let font_size = assist
        .font_size
        .clamp(MIN_EDITOR_FONT_SIZE, MAX_EDITOR_FONT_SIZE);
    let ppp = ui.ctx().pixels_per_point();
    // 像素对齐的统一行高：保证中英文/空行每行高度完全一致且不随行号累积偏移
    let line_h = ((font_size * 1.42) * ppp).round().max(1.0) / ppp;

    let is_xml_file = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("ui") || ext.eq_ignore_ascii_case("xml"))
        .unwrap_or(false);
    let mut layouter = |ui: &egui::Ui, string: &str, _wrap_width: f32| {
        let mut job = if is_xml_file {
            highlight_xml_with_line_height(string, font_size, Some(line_h))
        } else {
            highlight_lua_with_line_height(string, font_size, Some(line_h))
        };
        job.wrap.max_width = f32::INFINITY;
        ui.fonts(|f| f.layout_job(job))
    };

    let mut diag_by_line: std::collections::HashMap<usize, Vec<&DiagnosticItem>> =
        std::collections::HashMap::new();
    for d in diagnostics {
        diag_by_line.entry(d.line).or_default().push(d);
    }

    let mut active_sig_hint: Option<SignatureHint> = None;

    egui::ScrollArea::both()
        .id_salt(("minimal_editor_scroll", path))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let min_editor_h = (editor_viewport.height() - 24.0).max(400.0);
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let line_count = content.split('\n').count().max(1);
                        let digits = line_count.to_string().len().max(3);
                        let digit_w =
                            ui.fonts(|f| f.glyph_width(&egui::FontId::monospace(font_size), '0'));
                        let gutter_w = (digits as f32 * digit_w + 26.0).max(48.0);

                        // 先为左侧行号槽占位，待 TextEdit 完成排版后再用真实 Galley 行坐标精确绘制
                        let (gutter_rect, gutter_resp) = ui.allocate_exact_size(
                            Vec2::new(gutter_w, (line_count as f32 * line_h).max(min_editor_h)),
                            Sense::click(),
                        );

                        ui.add_space(8.0);

                        // 如需程序化移动光标（补全/跳转/快捷键），在 show 前预写入 TextEditState
                        if let Some(target_c) = assist.pending_cursor_char.take() {
                            if let Some(mut state) =
                                egui::TextEdit::load_state(ui.ctx(), te_id)
                            {
                                let cc = egui::text::CCursor::new(
                                    target_c.min(content.chars().count()),
                                );
                                state
                                    .cursor
                                    .set_char_range(Some(egui::text::CCursorRange::one(cc)));
                                state.store(ui.ctx(), te_id);
                            }
                            ui.memory_mut(|m| m.request_focus(te_id));
                        }

                        // 预留当前行底色图层槽（绘制在代码文字下方）
                        let cur_line_hl_slot = ui.painter().add(egui::Shape::Noop);

                        // 注意：.code_editor() 会重置 font_selection，必须在其后调用 .font(...)；
                        // .margin(Margin::ZERO) 确保 TextEdit 顶部无隐式偏移，galley_pos 与行号槽完全对齐
                        let output = egui::TextEdit::multiline(content)
                            .id(te_id)
                            .code_editor()
                            .font(egui::FontId::monospace(font_size))
                            .margin(Margin::ZERO)
                            .desired_rows(34)
                            .desired_width(f32::INFINITY)
                            .min_size(Vec2::new(300.0, min_editor_h))
                            .lock_focus(true)
                            .frame(false)
                            .layouter(&mut layouter)
                            .show(ui);

                        // 优先同步最新光标位置，避免当前行高亮滞后 1 帧
                        if let Some(cr) = output.cursor_range {
                            let c_idx = cr.primary.ccursor.index;
                            assist.last_cursor_char = c_idx;
                            assist.last_selection = if cr.primary.ccursor.index
                                != cr.secondary.ccursor.index
                            {
                                Some((cr.primary.ccursor.index, cr.secondary.ccursor.index))
                            } else {
                                None
                            };
                            let (ln, cl) = line_col_from_char(content, c_idx);
                            assist.cursor_line = ln;
                            assist.cursor_col = cl;

                            let caret_local = output.galley.pos_from_cursor(&cr.primary);
                            assist.comp_caret_pos = Pos2::new(
                                output.galley_pos.x + caret_local.min.x,
                                output.galley_pos.y + caret_local.max.y,
                            );

                            if is_lua {
                                active_sig_hint = lua_lsp::signature_help_at(content, c_idx);
                            }

                            if output.response.changed() {
                                if before_snapshot != *content {
                                    undo.record(before_snapshot);
                                }
                                action.content_changed = true;
                                if is_lua {
                                    // 判断是否刚输入了触发字符（字母 / _ / . / :）
                                    let b = char_idx_to_byte(content, c_idx);
                                    let last_ch = content[..b].chars().next_back();
                                    let should_trigger = matches!(last_ch, Some('.' | ':'))
                                        || last_ch.map(is_ident_char).unwrap_or(false);
                                    if should_trigger {
                                        let extra: Vec<(String, String)> = project_symbols
                                            .iter()
                                            .map(|(n, d, _, _)| (n.clone(), d.clone()))
                                            .collect();
                                        let (rstart, items) =
                                            lua_lsp::instant_completions(content, c_idx, &extra);
                                        assist.comp_replace_start = rstart;
                                        assist.comp_items = items;
                                        assist.comp_selected = 0;
                                        assist.comp_open = !assist.comp_items.is_empty();
                                        action.request_lsp_completion =
                                            Some((ln.saturating_sub(1), cl.saturating_sub(1)));
                                    } else {
                                        assist.comp_open = false;
                                    }
                                }
                            } else if output.response.clicked() {
                                assist.comp_open = false;
                            }
                        }

                        // 严格依据 TextEdit 实际渲染的 output.galley.rows 坐标绘制行号、当前行高亮与诊断标记
                        // （因为禁用自动折行，galley.rows[idx] 与第 idx+1 行源码 1:1 精确对应，零累积偏移）
                        let clip_rect = ui.clip_rect().expand(48.0);
                        let gutter_click_y = if gutter_resp.clicked() {
                            gutter_resp.interact_pointer_pos().map(|p| p.y)
                        } else {
                            None
                        };
                        let gutter_font = egui::FontId::monospace(font_size);

                        // 行号槽右侧极细分隔线
                        let sep_bottom = output
                            .response
                            .rect
                            .bottom()
                            .max(gutter_rect.bottom());
                        ui.painter().line_segment(
                            [
                                Pos2::new(gutter_rect.right() + 2.0, gutter_rect.top()),
                                Pos2::new(gutter_rect.right() + 2.0, sep_bottom),
                            ],
                            Stroke::new(1.0_f32, rgba(255, 255, 255, 10)),
                        );

                        for (idx, row) in output.galley.rows.iter().enumerate() {
                            let n = idx + 1;
                            let row_top = output.galley_pos.y + row.rect.min.y;
                            let row_bottom = output.galley_pos.y + row.rect.max.y;
                            let row_height = (row_bottom - row_top).max(line_h);

                            if let Some(cy) = gutter_click_y {
                                if cy >= row_top && cy < row_bottom {
                                    assist.pending_cursor_char = Some(char_idx_of_line(content, n));
                                }
                            }

                            if row_bottom < clip_rect.top() || row_top > clip_rect.bottom() {
                                continue;
                            }

                            let is_cur = n == assist.cursor_line;
                            if is_cur {
                                let hl_rect = Rect::from_min_max(
                                    Pos2::new(output.response.rect.left() - 6.0, row_top),
                                    Pos2::new(output.response.rect.right() + 8.0, row_bottom),
                                );
                                ui.painter().set(
                                    cur_line_hl_slot,
                                    egui::Shape::rect_filled(
                                        hl_rect,
                                        CornerRadius::same(3),
                                        rgba(88, 180, 255, 16),
                                    ),
                                );
                                // 行号槽右侧 2px 冰蓝焦点游标线
                                ui.painter().line_segment(
                                    [
                                        Pos2::new(gutter_rect.right() + 2.0, row_top + 1.0),
                                        Pos2::new(gutter_rect.right() + 2.0, row_bottom - 1.0),
                                    ],
                                    Stroke::new(2.0_f32, ACCENT_ICE),
                                );
                            }

                            // 行号使用与正文完全相同的字号并在 row_top 顶对齐，基线与代码文字 0.00px 误差
                            let col = if is_cur { ACCENT_ICE } else { TEXT_MUTED };
                            ui.painter().text(
                                Pos2::new(gutter_rect.right() - 8.0, row_top),
                                egui::Align2::RIGHT_TOP,
                                format!("{}", n),
                                gutter_font.clone(),
                                col,
                            );

                            if let Some(line_diags) = diag_by_line.get(&n) {
                                let has_err = line_diags
                                    .iter()
                                    .any(|d| d.severity == DiagSeverity::Error);
                                let dot_col = if has_err { STATUS_RED } else { STATUS_AMBER };
                                let dot_pos = Pos2::new(
                                    gutter_rect.left() + 8.0,
                                    row_top + row_height * 0.5,
                                );
                                ui.painter().circle_filled(dot_pos, 3.3, dot_col);
                                let tip_rect = Rect::from_center_size(dot_pos, Vec2::splat(12.0));
                                let tip_resp = ui.interact(
                                    tip_rect,
                                    ui.id().with(("diag_dot", path, n)),
                                    Sense::hover(),
                                );
                                if tip_resp.hovered() {
                                    let tip_msg: String = line_diags
                                        .iter()
                                        .map(|d| format!("[{}] {}", d.source, d.message))
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    egui::show_tooltip_at_pointer(
                                        ui.ctx(),
                                        ui.layer_id(),
                                        ui.id().with(("diag_tip", n)),
                                        |ui| {
                                            ui.label(
                                                RichText::new(tip_msg)
                                                    .size(11.5)
                                                    .color(dot_col),
                                            );
                                        },
                                    );
                                }

                                // 诊断下划线紧贴该行非空白代码底部
                                let first_non_ws_x = row
                                    .glyphs
                                    .iter()
                                    .find(|g| !g.chr.is_whitespace())
                                    .map(|g| g.pos.x)
                                    .unwrap_or(0.0);
                                let x0 = output.galley_pos.x + first_non_ws_x;
                                let x1 = (output.galley_pos.x + row.rect.max.x)
                                    .max(x0 + 36.0)
                                    .min(output.response.rect.right());
                                let uy = row_bottom - 2.0;
                                ui.painter().line_segment(
                                    [Pos2::new(x0, uy), Pos2::new(x1, uy)],
                                    Stroke::new(1.4_f32, dot_col),
                                );
                            }
                        }
                    });
                    ui.add_space(16.0);
                });
        });

    // 5. GoLand 风格参数签名浮动提示（光标位于函数括号内时自动悬停于上方）
    if editor_focused {
        if let Some(sig) = active_sig_hint {
            let popup_pos = Pos2::new(
                assist.comp_caret_pos.x.min(ui.ctx().screen_rect().right() - 420.0).max(20.0),
                (assist.comp_caret_pos.y - 68.0).max(56.0),
            );
            egui::Area::new(ui.id().with("lua_sig_hint"))
                .order(egui::Order::Foreground)
                .fixed_pos(popup_pos)
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::NONE
                        .fill(rgba(18, 20, 27, 246))
                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_max_width(430.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.label(
                                    RichText::new(format!("{}(", sig.api.name))
                                        .monospace()
                                        .size(11.5)
                                        .color(TEXT_PRIMARY),
                                );
                                for (idx, p) in sig.api.params.iter().enumerate() {
                                    if idx > 0 {
                                        ui.label(
                                            RichText::new(", ")
                                                .monospace()
                                                .size(11.5)
                                                .color(TEXT_MUTED),
                                        );
                                    }
                                    let is_act = idx == sig.active_param;
                                    let mut rt = RichText::new(format!("{}: {}", p.name, p.ty))
                                        .monospace()
                                        .size(11.5)
                                        .color(if is_act { ACCENT_ICE } else { TEXT_SECONDARY });
                                    if is_act {
                                        rt = rt.strong();
                                    }
                                    ui.label(rt);
                                }
                                ui.label(
                                    RichText::new(format!(") -> {}", sig.api.returns))
                                        .monospace()
                                        .size(11.5)
                                        .color(STATUS_AMBER),
                                );
                            });
                            if let Some(p) = sig.api.params.get(sig.active_param) {
                                ui.label(
                                    RichText::new(format!("参数 {}: {}", p.name, p.desc))
                                        .size(10.5)
                                        .color(TEXT_SECONDARY),
                                );
                            }
                        });
                });
        }
    }

    // 6. GoLand 风格智能自动补全浮窗（支持键盘上下选择 + Tab/Enter 确认 + 鼠标点击 + 右侧文档预览）
    if editor_focused && assist.comp_open && !assist.comp_items.is_empty() {
        let screen = ui.ctx().screen_rect();
        let pop_w = 500.0;
        let pop_h = 228.0;
        let x = assist.comp_caret_pos.x.min(screen.right() - pop_w - 14.0).max(14.0);
        let y = if assist.comp_caret_pos.y + pop_h + 12.0 > screen.bottom() {
            (assist.comp_caret_pos.y - pop_h - 24.0).max(52.0)
        } else {
            assist.comp_caret_pos.y + 4.0
        };

        let mut clicked_idx: Option<usize> = None;
        egui::Area::new(ui.id().with("lua_completion_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(x, y))
            .show(ui.ctx(), |ui| {
                egui::Frame::NONE
                    .fill(rgba(16, 18, 24, 248))
                    .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(pop_w);
                        ui.horizontal_top(|ui| {
                            // 左侧候选项列表
                            ui.vertical(|ui| {
                                ui.set_width(275.0);
                                egui::ScrollArea::vertical()
                                    .id_salt("lua_comp_list")
                                    .max_height(206.0)
                                    .show(ui, |ui| {
                                        for (i, item) in assist.comp_items.iter().enumerate() {
                                            let is_sel = i == assist.comp_selected;
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(268.0, 23.0),
                                                Sense::click(),
                                            );
                                            if is_sel {
                                                theme::paint_glass_pill(
                                                    ui.painter(),
                                                    rect,
                                                    GLASS_ACTIVE,
                                                    GLASS_BORDER,
                                                    6,
                                                    false,
                                                );
                                            } else if resp.hovered() {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    CornerRadius::same(6),
                                                    GLASS_HOVER,
                                                );
                                            }
                                            let kc = kind_color(item.kind);
                                            let badge_r = Rect::from_center_size(
                                                Pos2::new(rect.left() + 12.0, rect.center().y),
                                                Vec2::splat(15.0),
                                            );
                                            ui.painter().rect_filled(
                                                badge_r,
                                                CornerRadius::same(4),
                                                Color32::from_rgba_unmultiplied(
                                                    kc.r(),
                                                    kc.g(),
                                                    kc.b(),
                                                    36,
                                                ),
                                            );
                                            ui.painter().text(
                                                badge_r.center(),
                                                egui::Align2::CENTER_CENTER,
                                                item.kind.badge(),
                                                egui::FontId::monospace(10.0),
                                                kc,
                                            );
                                            ui.painter().text(
                                                Pos2::new(rect.left() + 25.0, rect.center().y),
                                                egui::Align2::LEFT_CENTER,
                                                &item.label,
                                                egui::FontId::monospace(11.5),
                                                if is_sel { TEXT_BRIGHT } else { TEXT_PRIMARY },
                                            );
                                            if resp.clicked() {
                                                clicked_idx = Some(i);
                                            }
                                            if resp.hovered() {
                                                assist.comp_selected = i;
                                            }
                                        }
                                    });
                            });

                            let sep = ui
                                .allocate_exact_size(Vec2::new(1.0, 206.0), Sense::hover())
                                .0;
                            ui.painter().rect_filled(sep, 0.0, HAIRLINE);

                            // 右侧选中项签名与中文说明预览
                            ui.vertical(|ui| {
                                ui.set_width(208.0);
                                if let Some(sel) = assist.comp_items.get(assist.comp_selected) {
                                    ui.add_space(3.0);
                                    ui.label(
                                        RichText::new(&sel.label)
                                            .monospace()
                                            .size(12.0)
                                            .strong()
                                            .color(TEXT_BRIGHT),
                                    );
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&sel.detail)
                                                .monospace()
                                                .size(10.5)
                                                .color(ACCENT_ICE),
                                        )
                                        .wrap(),
                                    );
                                    ui.add_space(6.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&sel.doc)
                                                .size(11.0)
                                                .color(TEXT_SECONDARY),
                                        )
                                        .wrap(),
                                    );
                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new("Tab / Enter 补全 · Esc 关闭")
                                            .size(9.5)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                        });
                    });
            });

        if let Some(ci) = clicked_idx {
            if let Some(item) = assist.comp_items.get(ci).cloned() {
                undo.record(content.clone());
                let r_start = assist.comp_replace_start.min(content.chars().count());
                let r_end = assist.last_cursor_char.min(content.chars().count()).max(r_start);
                let bs = char_idx_to_byte(content, r_start);
                let be = char_idx_to_byte(content, r_end);
                content.replace_range(bs..be, &item.insert_text);
                let mut next_cur = r_start + item.insert_text.chars().count();
                if item.insert_text.ends_with("()") {
                    next_cur = next_cur.saturating_sub(1);
                }
                assist.pending_cursor_char = Some(next_cur);
                assist.comp_open = false;
                action.content_changed = true;
            }
        }
    }

    action
}
