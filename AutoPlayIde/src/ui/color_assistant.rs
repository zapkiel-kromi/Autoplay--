use crate::core::adb::{self, DisplayInfoItem, ScreenFrame};
use crate::core::rc_archive::{self, RcArchive};
use crate::core::runner::{IdeEvent, LogEntry, LogStream};
use crate::core::state::now_hms;
use crate::ui::theme::{
    rgba, ACCENT_ICE, BG_EDITOR, BG_SIDEBAR, BG_STAGE, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CARD, HAIRLINE, PRIMARY_FILL, PRIMARY_FILL_HOVER, STATUS_AMBER,
    STATUS_GREEN, STATUS_RED, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, Vec2,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Instant, SystemTime};

const ORANGE_BTN: Color32 = PRIMARY_FILL;
const ORANGE_BTN_HOVER: Color32 = PRIMARY_FILL_HOVER;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleMode {
    Single,
    Matrix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasTool {
    Sample,
    RegionSelect, // 区域选择 -> 更新坐标范围
    CropImage,    // 裁剪图片 -> 框选要保存到资源的模板图
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenKind {
    FindMultiColors,
    DetectsMultiColors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTestTab {
    FindMultiColors,
    DetectsMultiColors,
    FindImage,
    Ocr,
    Yolo,
}

#[derive(Debug, Clone)]
pub struct SamplePoint {
    pub checked: bool,
    pub x: i32,
    pub y: i32,
    pub hex: String,
    pub tol: String,
}

/// 存入 资源.rc 中 `find-colors.txt` / `compare-colors.txt` 的 JSON 结构
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedColorEntry {
    /// 绝对坐标点集串，如 "437,451,E6E6E6-101010,450,447,16C9FF-101010,..."
    pub colors: String,
    /// 多点找色相对偏移串（可选，自动生成方便脚本直接传入 images.FindMultiColors）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub find_colors: String,
    #[serde(default = "default_sim")]
    pub sim: f32,
    #[serde(default)]
    pub dir: i32,
    #[serde(default, skip_serializing_if = "is_zero_roi")]
    pub roi: [i32; 4],
}

fn default_sim() -> f32 {
    0.9
}

fn is_zero_roi(r: &[i32; 4]) -> bool {
    *r == [0, 0, 0, 0]
}

/// 缓存当前项目 `资源.rc` 中的找色、比色和图片列表
#[derive(Debug, Clone, Default)]
struct RcResourceCache {
    rc_path: Option<PathBuf>,
    mtime: Option<SystemTime>,
    file_len: u64,
    find_colors: BTreeMap<String, SavedColorEntry>,
    compare_colors: BTreeMap<String, SavedColorEntry>,
    images: Vec<String>,
}

pub struct SnapshotTab {
    pub title: String,
    pub frame: ScreenFrame,
    pub texture: TextureHandle,
}

pub struct ColorAssistantState {
    pub display_id: i32,
    pub displays: Vec<DisplayInfoItem>,
    pub snapshots: Vec<SnapshotTab>,
    pub active_snap: Option<usize>,
    pub zoom: f32,
    pub canvas_tool: CanvasTool,

    // 采样模式（单点 / 点阵）
    pub sample_mode: SampleMode,
    pub matrix_cols: i32,
    pub matrix_rows: i32,
    pub matrix_step: i32,

    // 区域选择 (坐标范围) 与 裁剪图片选区
    pub roi_rect: Option<[i32; 4]>,
    pub roi_text: String,
    pub crop_rect: Option<[i32; 4]>,
    pub drag_start: Option<[i32; 2]>,
    pub default_tol: String,
    pub batch_tol: String,

    // 保存图片到资源弹窗状态
    pub save_img_modal_open: bool,
    pub save_img_name_input: String,
    pub save_img_err: Option<String>,

    // 生成类型 & 属性
    pub gen_kind: GenKind,
    pub search_in_roi: bool, // true=当前区域, false=全屏
    pub sim: f32,
    pub dir: i32,
    pub var_name: String,

    // 颜色采样列表
    pub points: Vec<SamplePoint>,

    // 本地测试区 + 资源下拉选择（None 表示「默认」，即使用当前选取内容）
    pub test_tab: LocalTestTab,
    pub selected_find_color_var: Option<String>,
    pub selected_cmp_color_var: Option<String>,
    pub selected_rc_image: Option<String>,
    pub selected_tpl_path: Option<PathBuf>,
    rc_cache: RcResourceCache,

    pub test_hits: Vec<[i32; 2]>,
    pub test_box: Option<[i32; 4]>,
    pub test_result_text: String,
    pub ocr_color_filter: String,
    pub yolo_labels_hint: String,
}

impl Default for ColorAssistantState {
    fn default() -> Self {
        Self {
            display_id: 0,
            displays: vec![DisplayInfoItem {
                id: 0,
                name: "内置屏幕".to_string(),
                width: 0,
                height: 0,
                is_virtual: false,
            }],
            snapshots: Vec::new(),
            active_snap: None,
            zoom: 1.0,
            canvas_tool: CanvasTool::Sample,
            sample_mode: SampleMode::Matrix,
            matrix_cols: 4,
            matrix_rows: 4,
            matrix_step: 7,
            roi_rect: None,
            roi_text: "0,0,0,0".to_string(),
            crop_rect: None,
            drag_start: None,
            default_tol: "101010".to_string(),
            batch_tol: "101010".to_string(),
            save_img_modal_open: false,
            save_img_name_input: String::new(),
            save_img_err: None,
            gen_kind: GenKind::FindMultiColors,
            search_in_roi: true,
            sim: 0.9,
            dir: 0,
            var_name: "target_btn".to_string(),
            points: Vec::new(),
            test_tab: LocalTestTab::FindMultiColors,
            selected_find_color_var: None,
            selected_cmp_color_var: None,
            selected_rc_image: None,
            selected_tpl_path: None,
            rc_cache: RcResourceCache::default(),
            test_hits: Vec::new(),
            test_box: None,
            test_result_text: "选择点阵、资源变量或模板图后点击「运行测试」验证匹配效果。".to_string(),
            ocr_color_filter: String::new(),
            yolo_labels_hint: "person,car".to_string(),
        }
    }
}

pub enum ColorAssistantAction {
    None,
    CaptureScreen,
    RefreshDisplays,
    InsertCode(String),
    RefreshProjectFiles,
}

/// 解析 JSON 格式的 `find-colors.txt` / `compare-colors.txt`
fn parse_color_store_json(raw: &[u8]) -> BTreeMap<String, SavedColorEntry> {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return BTreeMap::new();
    }
    if let Ok(map) = serde_json::from_str::<BTreeMap<String, SavedColorEntry>>(trimmed) {
        return map;
    }
    BTreeMap::new()
}

/// 将绝对坐标串 `"x0,y0,HEX0-TOL0,x1,y1,HEX1-TOL1,..."` 解析为点列表
fn parse_abs_color_string(s: &str) -> Vec<(i32, i32, String, String)> {
    let parts: Vec<&str> = s.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < parts.len() {
        if let (Ok(x), Ok(y)) = (parts[i].parse::<i32>(), parts[i + 1].parse::<i32>()) {
            let (hex, tol) = split_hex_tol(parts[i + 2]);
            out.push((x, y, hex, tol));
            i += 3;
        } else {
            break;
        }
    }
    out
}

/// 将多点找色串解析为 `(anchor_hex, anchor_tol, [(dx, dy, hex, tol), ...])`
/// 同时兼容绝对坐标串 `"x0,y0,HEX0-TOL0,x1,y1,HEX1-TOL1,..."` 与相对偏移串 `"HEX0-TOL0,dx1,dy1,HEX1-TOL1,..."`
fn parse_find_color_spec(entry: &SavedColorEntry) -> Option<(String, String, Vec<(i32, i32, String, String)>)> {
    // 1. 优先尝试解析绝对坐标串 `colors`
    let abs_pts = parse_abs_color_string(&entry.colors);
    if !abs_pts.is_empty() {
        let (ax, ay, ahex, atol) = abs_pts[0].clone();
        let offs = abs_pts[1..]
            .iter()
            .map(|(x, y, h, t)| (x - ax, y - ay, h.clone(), t.clone()))
            .collect();
        return Some((ahex, atol, offs));
    }
    // 2. 兼容相对偏移串 `find_colors` 或 `colors`
    let src = if !entry.find_colors.trim().is_empty() {
        entry.find_colors.trim()
    } else {
        entry.colors.trim()
    };
    let parts: Vec<&str> = src.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    let (ahex, atol) = split_hex_tol(parts[0]);
    let mut offs = Vec::new();
    let mut i = 1;
    while i + 2 < parts.len() {
        if let (Ok(dx), Ok(dy)) = (parts[i].parse::<i32>(), parts[i + 1].parse::<i32>()) {
            let (h, t) = split_hex_tol(parts[i + 2]);
            offs.push((dx, dy, h, t));
            i += 3;
        } else {
            break;
        }
    }
    Some((ahex, atol, offs))
}

fn split_hex_tol(token: &str) -> (String, String) {
    if let Some((h, t)) = token.split_once('-') {
        (h.trim().trim_start_matches('#').to_string(), t.trim().to_string())
    } else {
        (token.trim().trim_start_matches('#').to_string(), "101010".to_string())
    }
}

impl ColorAssistantState {
    pub fn push_snapshot(&mut self, ctx: &egui::Context, title: String, frame: ScreenFrame) {
        let color_img =
            ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        let tex_id = format!("color_snap_{}_{}", title, self.snapshots.len());
        let texture = ctx.load_texture(tex_id, color_img, egui::TextureOptions::LINEAR);
        self.snapshots.push(SnapshotTab {
            title,
            frame,
            texture,
        });
        if self.snapshots.len() > 8 {
            self.snapshots.remove(0);
        }
        self.active_snap = Some(self.snapshots.len() - 1);
    }

    fn current_frame(&self) -> Option<&ScreenFrame> {
        self.active_snap
            .and_then(|i| self.snapshots.get(i))
            .map(|s| &s.frame)
    }

    fn sync_rc_cache(&mut self, project_res_dir: Option<&Path>, force: bool) {
        let Some(res_dir) = project_res_dir else {
            if self.rc_cache.rc_path.is_some() {
                self.rc_cache = RcResourceCache::default();
            }
            return;
        };
        let rc_path = res_dir.join("资源.rc");
        let meta = std::fs::metadata(&rc_path).ok();
        let mtime = meta.as_ref().and_then(|m| m.modified().ok());
        let flen = meta.as_ref().map(|m| m.len()).unwrap_or(0);

        if !force
            && self.rc_cache.rc_path.as_deref() == Some(rc_path.as_path())
            && self.rc_cache.mtime == mtime
            && self.rc_cache.file_len == flen
        {
            return;
        }

        self.rc_cache.rc_path = Some(rc_path.clone());
        self.rc_cache.mtime = mtime;
        self.rc_cache.file_len = flen;
        self.rc_cache.find_colors.clear();
        self.rc_cache.compare_colors.clear();
        self.rc_cache.images.clear();

        if let Ok(arc) = RcArchive::load(&rc_path) {
            for ent in &arc.entries {
                if ent.name.eq_ignore_ascii_case("find-colors.txt") {
                    self.rc_cache.find_colors = parse_color_store_json(&ent.data);
                } else if ent.name.eq_ignore_ascii_case("compare-colors.txt") {
                    self.rc_cache.compare_colors = parse_color_store_json(&ent.data);
                } else if rc_archive::is_image_name(&ent.name) {
                    self.rc_cache.images.push(ent.name.clone());
                }
            }
        }

        // 若选中的资源变量已被删除，自动回退到「默认」
        if let Some(ref k) = self.selected_find_color_var {
            if !self.rc_cache.find_colors.contains_key(k) {
                self.selected_find_color_var = None;
            }
        }
        if let Some(ref k) = self.selected_cmp_color_var {
            if !self.rc_cache.compare_colors.contains_key(k) {
                self.selected_cmp_color_var = None;
            }
        }
        if let Some(ref img) = self.selected_rc_image {
            if !self.rc_cache.images.contains(img) {
                self.selected_rc_image = None;
            }
        }
    }

    fn effective_roi(&self) -> [i32; 4] {
        if self.search_in_roi {
            let nums: Vec<i32> = self
                .roi_text
                .split(',')
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .collect();
            if nums.len() == 4 {
                return [nums[0], nums[1], nums[2], nums[3]];
            }
            if let Some(r) = self.roi_rect {
                return r;
            }
        }
        [0, 0, 0, 0]
    }

    fn checked_points(&self) -> Vec<&SamplePoint> {
        self.points.iter().filter(|p| p.checked).collect()
    }

    fn format_abs_color_string(&self) -> String {
        self.checked_points()
            .iter()
            .map(|p| format!("{},{},{}-{}", p.x, p.y, p.hex, p.tol))
            .collect::<Vec<_>>()
            .join(",")
    }

    fn format_rel_find_color_string(&self) -> String {
        let checked = self.checked_points();
        if checked.is_empty() {
            return String::new();
        }
        let anchor = checked[0];
        let mut parts = vec![format!("{}-{}", anchor.hex, anchor.tol)];
        for p in &checked[1..] {
            parts.push(format!(
                "{},{},{}-{}",
                p.x - anchor.x,
                p.y - anchor.y,
                p.hex,
                p.tol
            ));
        }
        parts.join(",")
    }

    fn build_code(&self) -> String {
        let roi = self.effective_roi();
        let checked = self.checked_points();
        let var = if self.var_name.trim().is_empty() {
            "target_btn".to_string()
        } else {
            self.var_name.trim().to_string()
        };

        match self.test_tab {
            LocalTestTab::FindMultiColors => {
                if let Some(ref sel_var) = self.selected_find_color_var {
                    if let Some(ent) = self.rc_cache.find_colors.get(sel_var) {
                        let r = if ent.roi != [0, 0, 0, 0] { ent.roi } else { roi };
                        let rel = if !ent.find_colors.is_empty() {
                            ent.find_colors.clone()
                        } else if let Some((ah, at, offs)) = parse_find_color_spec(ent) {
                            let mut parts = vec![format!("{}-{}", ah, at)];
                            for (dx, dy, h, t) in offs {
                                parts.push(format!("{},{},{}-{}", dx, dy, h, t));
                            }
                            parts.join(",")
                        } else {
                            ent.colors.clone()
                        };
                        return format!(
                            "-- {}\nlocal x, y = images.FindMultiColors({}, {}, {}, {}, \"{}\", {:.2}, {}, {})\nif x ~= -1 then\n    motion.Click(x, y, 0, {})\nend",
                            sel_var, r[0], r[1], r[2], r[3], rel, ent.sim, ent.dir, self.display_id, self.display_id
                        );
                    }
                }
                if checked.is_empty() {
                    return "-- 请先在中间画面点击取色".to_string();
                }
                let anchor = checked[0];
                if checked.len() == 1 {
                    return format!(
                        "local x, y = images.FindColor({}, {}, {}, {}, \"{}-{}\", {:.2}, {}, {})\nif x ~= -1 then\n    motion.Click(x, y, 0, {})\nend",
                        roi[0], roi[1], roi[2], roi[3], anchor.hex, anchor.tol, self.sim, self.dir, self.display_id, self.display_id
                    );
                }
                format!(
                    "-- {}\nlocal x, y = images.FindMultiColors({}, {}, {}, {}, \"{}\", {:.2}, {}, {})\nif x ~= -1 then\n    motion.Click(x, y, 0, {})\nend",
                    var,
                    roi[0],
                    roi[1],
                    roi[2],
                    roi[3],
                    self.format_rel_find_color_string(),
                    self.sim,
                    self.dir,
                    self.display_id,
                    self.display_id
                )
            }
            LocalTestTab::DetectsMultiColors => {
                if let Some(ref sel_var) = self.selected_cmp_color_var {
                    if let Some(ent) = self.rc_cache.compare_colors.get(sel_var) {
                        return format!(
                            "-- {}\nif images.DetectsMultiColors(\"{}\", {:.2}, {}) then\n    print(\"多点比色命中\")\nend",
                            sel_var, ent.colors, ent.sim, self.display_id
                        );
                    }
                }
                if checked.is_empty() {
                    return "-- 请先在中间画面点击取色".to_string();
                }
                format!(
                    "-- {}\nif images.DetectsMultiColors(\"{}\", {:.2}, {}) then\n    print(\"多点比色命中\")\nend",
                    var,
                    self.format_abs_color_string(),
                    self.sim,
                    self.display_id
                )
            }
            LocalTestTab::FindImage => {
                let tpl_name = self
                    .selected_rc_image
                    .clone()
                    .or_else(|| {
                        self.selected_tpl_path
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|s| s.to_string_lossy().to_string())
                    })
                    .unwrap_or_else(|| format!("{}.png", var));
                format!(
                    "local tpl = files.ReadBytes(\"./res/{}\")\nlocal x, y = images.FindImage({}, {}, {}, {}, tpl, false, false, {:.2}, {})\nif x ~= -1 then\n    motion.Click(x, y, 0, {})\nend",
                    tpl_name, roi[0], roi[1], roi[2], roi[3], self.sim, self.display_id, self.display_id
                )
            }
            LocalTestTab::Ocr => {
                format!(
                    "local ocr = ppocr.New(\"v6\")\nif ocr ~= nil then\n    local list = ocr:Ocr({}, {}, {}, {}, \"{}\", {})\n    for _, item in ipairs(list) do\n        print(item.Label, item.Score, item.CenterX, item.CenterY)\n    end\n    ocr:Close()\nend",
                    roi[0], roi[1], roi[2], roi[3], self.ocr_color_filter.trim(), self.display_id
                )
            }
            LocalTestTab::Yolo => {
                format!(
                    "local det = yolo.New(\"v8\", 4, files.Path(\"./res/model.param\"), files.Path(\"./res/model.bin\"), \"{}\")\nif det ~= nil then\n    for _, item in ipairs(det:Detect({}, {}, {}, {}, {})) do\n        print(item.Label, item.Score, item.CenterX, item.CenterY)\n    end\n    det:Close()\nend",
                    self.yolo_labels_hint.trim(), roi[0], roi[1], roi[2], roi[3], self.display_id
                )
            }
        }
    }

    fn run_local_test(&mut self, project_res_dir: Option<&Path>) {
        self.test_hits.clear();
        self.test_box = None;
        let Some(frame) = self.current_frame().cloned() else {
            self.test_result_text = "请先点击左侧「截屏」或「载入图片」。".to_string();
            return;
        };
        let roi = self.effective_roi();
        let t0 = Instant::now();

        match self.test_tab {
            LocalTestTab::FindMultiColors => {
                // 若下拉框选择了 find-colors.txt 中的已保存变量，则以该变量参数执行测试；否则用当前选取内容（默认）
                let (label, use_roi, a_hex, a_tol, offs, use_sim) =
                    if let Some(ref sel_var) = self.selected_find_color_var {
                        let Some(ent) = self.rc_cache.find_colors.get(sel_var).cloned() else {
                            self.test_result_text = format!("✗ 资源中未找到变量: {}", sel_var);
                            return;
                        };
                        let Some((ah, at, ofs)) = parse_find_color_spec(&ent) else {
                            self.test_result_text =
                                format!("✗ 变量「{}」的色串格式无效，无法解析。", sel_var);
                            return;
                        };
                        let r = if self.search_in_roi && roi != [0, 0, 0, 0] {
                            roi
                        } else if ent.roi != [0, 0, 0, 0] {
                            ent.roi
                        } else {
                            [0, 0, 0, 0]
                        };
                        (format!("[{}] ", sel_var), r, ah, at, ofs, ent.sim)
                    } else {
                        let checked: Vec<SamplePoint> =
                            self.checked_points().into_iter().cloned().collect();
                        if checked.is_empty() {
                            self.test_result_text = "请至少勾选 1 个采样点，或从上方下拉框选择已保存资源。".to_string();
                            return;
                        }
                        let a = &checked[0];
                        let ofs: Vec<(i32, i32, String, String)> = checked[1..]
                            .iter()
                            .map(|p| (p.x - a.x, p.y - a.y, p.hex.clone(), p.tol.clone()))
                            .collect();
                        (String::new(), roi, a.hex.clone(), a.tol.clone(), ofs, self.sim)
                    };

                let hits = adb::test_find_multi_colors(&frame, use_roi, &a_hex, &a_tol, &offs, use_sim);
                let ms = t0.elapsed().as_millis();
                if let Some(first) = hits.first() {
                    self.test_result_text = format!(
                        "✓ {}多点找色命中 {} 处 · 首坐标: ({}, {}) · sim={:.2} · 耗时 {}ms",
                        label,
                        hits.len(),
                        first[0],
                        first[1],
                        use_sim,
                        ms
                    );
                } else {
                    self.test_result_text = format!(
                        "✗ {}未找到匹配点（sim={:.2} · 耗时 {}ms，可适当放宽偏色或相似度）",
                        label, use_sim, ms
                    );
                }
                self.test_hits = hits;
            }
            LocalTestTab::DetectsMultiColors => {
                let (label, pts, use_sim) =
                    if let Some(ref sel_var) = self.selected_cmp_color_var {
                        let Some(ent) = self.rc_cache.compare_colors.get(sel_var).cloned() else {
                            self.test_result_text = format!("✗ 资源中未找到变量: {}", sel_var);
                            return;
                        };
                        let parsed = parse_abs_color_string(&ent.colors);
                        if parsed.is_empty() {
                            self.test_result_text =
                                format!("✗ 变量「{}」的多点比色数据为空或格式无效。", sel_var);
                            return;
                        }
                        (format!("[{}] ", sel_var), parsed, ent.sim)
                    } else {
                        let pts: Vec<(i32, i32, String, String)> = self
                            .checked_points()
                            .into_iter()
                            .map(|p| (p.x, p.y, p.hex.clone(), p.tol.clone()))
                            .collect();
                        if pts.is_empty() {
                            self.test_result_text = "请至少勾选 1 个采样点，或从上方下拉框选择已保存资源。".to_string();
                            return;
                        }
                        (String::new(), pts, self.sim)
                    };

                let (ok, matched) = adb::test_detect_multi_colors(&frame, &pts, use_sim);
                let ms = t0.elapsed().as_millis();
                if ok {
                    self.test_hits = pts.iter().map(|p| [p.0, p.1]).collect();
                    self.test_result_text = format!(
                        "✓ {}多点比色全部命中 ({}/{}) · sim={:.2} · 耗时 {}ms",
                        label,
                        matched,
                        pts.len(),
                        use_sim,
                        ms
                    );
                } else {
                    self.test_result_text = format!(
                        "✗ {}多点比色未通过 (仅 {}/{} 点匹配 · sim={:.2} · 耗时 {}ms)",
                        label,
                        matched,
                        pts.len(),
                        use_sim,
                        ms
                    );
                }
            }
            LocalTestTab::FindImage => {
                // 优先使用下拉框中选中的 资源.rc 图片，其次为当前裁剪区 / 外选文件
                let (label, tpl_frame, search_roi) = if let Some(ref rc_img) = self.selected_rc_image {
                    let loaded = project_res_dir.and_then(|res_dir| {
                        let arc = RcArchive::load(&res_dir.join("资源.rc")).ok()?;
                        let ent = arc.entries.iter().find(|e| &e.name == rc_img)?;
                        ScreenFrame::load_from_bytes(&ent.data).ok()
                    });
                    (format!("[{}] ", rc_img), loaded, roi)
                } else if let Some([x1, y1, x2, y2]) = self.crop_rect {
                    (String::new(), frame.crop_frame(x1, y1, x2, y2).ok(), roi)
                } else if let Some(p) = &self.selected_tpl_path {
                    (String::new(), ScreenFrame::load_from_path(p).ok(), roi)
                } else if let Some([x1, y1, x2, y2]) = self.roi_rect {
                    (String::new(), frame.crop_frame(x1, y1, x2, y2).ok(), [0, 0, 0, 0])
                } else {
                    (String::new(), None, [0, 0, 0, 0])
                };

                let Some(tpl) = tpl_frame else {
                    self.test_result_text =
                        "请从上方下拉框选择 资源.rc 中的图片，或使用左侧「裁剪图片」框选模板。".to_string();
                    return;
                };
                if let Some((bx, score)) = adb::test_find_template(&frame, &tpl, search_roi, self.sim) {
                    let ms = t0.elapsed().as_millis();
                    let cx = (bx[0] + bx[2]) / 2;
                    let cy = (bx[1] + bx[3]) / 2;
                    self.test_box = Some(bx);
                    self.test_hits = vec![[cx, cy]];
                    self.test_result_text = format!(
                        "✓ {}模板匹配成功 · 框=({},{},{},{}) 中心=({},{}) 相似度={:.3} · {}ms",
                        label, bx[0], bx[1], bx[2], bx[3], cx, cy, score, ms
                    );
                } else {
                    self.test_result_text = format!(
                        "✗ {}未找到匹配模板（sim={:.2} · 耗时 {}ms）",
                        label,
                        self.sim,
                        t0.elapsed().as_millis()
                    );
                }
            }
            LocalTestTab::Ocr | LocalTestTab::Yolo => {
                self.test_result_text =
                    "已按当前区域生成设备端 OCR / YOLO 调用代码，点击「复制代码」或「插入脚本」后按 F5 真机运行。".to_string();
            }
        }
    }

    fn save_current_points_to_rc(
        &mut self,
        res_dir: &Path,
        tx: &Sender<IdeEvent>,
    ) -> Option<ColorAssistantAction> {
        let var = self.var_name.trim().to_string();
        if var.is_empty() {
            let _ = tx.send(IdeEvent::Log(LogEntry {
                ts: now_hms(),
                stream: LogStream::Stderr,
                text: "请先填写「变量名称」再保存到资源".to_string(),
            }));
            return None;
        }
        if self.checked_points().is_empty() {
            return None;
        }

        let target_txt = match self.gen_kind {
            GenKind::FindMultiColors => "find-colors.txt",
            GenKind::DetectsMultiColors => "compare-colors.txt",
        };
        let rc_path = res_dir.join("资源.rc");
        let Ok(mut arc) = RcArchive::load(&rc_path) else {
            return None;
        };

        let existing_bytes = arc
            .entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(target_txt))
            .map(|e| e.data.as_slice())
            .unwrap_or(&[]);
        let mut store = parse_color_store_json(existing_bytes);
        let replaced = store.contains_key(&var);

        let entry = SavedColorEntry {
            colors: self.format_abs_color_string(),
            find_colors: if self.gen_kind == GenKind::FindMultiColors {
                self.format_rel_find_color_string()
            } else {
                String::new()
            },
            sim: (self.sim * 100.0).round() / 100.0,
            dir: self.dir,
            roi: if self.gen_kind == GenKind::FindMultiColors {
                self.effective_roi()
            } else {
                [0, 0, 0, 0]
            },
        };
        store.insert(var.clone(), entry);

        if let Ok(json_str) = serde_json::to_string_pretty(&store) {
            arc.upsert_entry(target_txt.to_string(), json_str.into_bytes());
            if arc.save(&rc_path).is_ok() {
                self.sync_rc_cache(Some(res_dir), true);
                match self.gen_kind {
                    GenKind::FindMultiColors => {
                        self.selected_find_color_var = Some(var.clone());
                    }
                    GenKind::DetectsMultiColors => {
                        self.selected_cmp_color_var = Some(var.clone());
                    }
                }
                let _ = tx.send(IdeEvent::Log(LogEntry {
                    ts: now_hms(),
                    stream: LogStream::System,
                    text: format!(
                        "已{}变量「{}」到 资源/资源.rc -> {}（JSON 格式）",
                        if replaced { "替换" } else { "保存" },
                        var,
                        target_txt
                    ),
                }));
                return Some(ColorAssistantAction::RefreshProjectFiles);
            }
        }
        None
    }

    fn draw_15x15_magnifier(
        &self,
        painter: &egui::Painter,
        stage_rect: Rect,
        cursor_pos: Pos2,
        dev_coord: [i32; 2],
    ) {
        let Some(frame) = self.current_frame() else {
            return;
        };
        let grid_n: i32 = 15;
        let half = grid_n / 2;
        let cell = 10.0;
        let grid_px = grid_n as f32 * cell;
        let footer_h = 24.0;
        let box_w = grid_px + 2.0;
        let box_h = grid_px + footer_h + 2.0;

        let x = (cursor_pos.x - box_w * 0.5)
            .clamp(stage_rect.left() + 8.0, stage_rect.right() - box_w - 8.0);
        let y = if cursor_pos.y + box_h + 22.0 <= stage_rect.bottom() {
            cursor_pos.y + 18.0
        } else {
            (cursor_pos.y - box_h - 18.0).max(stage_rect.top() + 8.0)
        };

        let bg_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(box_w, box_h));
        painter.rect_filled(bg_rect, CornerRadius::same(4), Color32::from_rgb(20, 22, 26));

        let origin = Pos2::new(bg_rect.left() + 1.0, bg_rect.top() + 1.0);
        for dy in -half..=half {
            for dx in -half..=half {
                let col = frame
                    .pixel_rgb(dev_coord[0] + dx, dev_coord[1] + dy)
                    .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                    .unwrap_or(Color32::from_rgb(16, 18, 22));
                let cr = Rect::from_min_size(
                    Pos2::new(
                        origin.x + (dx + half) as f32 * cell,
                        origin.y + (dy + half) as f32 * cell,
                    ),
                    Vec2::splat(cell),
                );
                painter.rect_filled(cr, 0.0, col);
                painter.rect_stroke(
                    cr,
                    0.0,
                    Stroke::new(0.4_f32, rgba(255, 255, 255, 24)),
                    egui::StrokeKind::Inside,
                );
            }
        }
        // 中心像素白框准星
        let center_cr = Rect::from_min_size(
            Pos2::new(origin.x + half as f32 * cell, origin.y + half as f32 * cell),
            Vec2::splat(cell),
        );
        painter.rect_stroke(
            center_cr,
            0.0,
            Stroke::new(1.5_f32, Color32::WHITE),
            egui::StrokeKind::Outside,
        );

        let hex = frame
            .pixel_hex(dev_coord[0], dev_coord[1])
            .unwrap_or_else(|| "000000".to_string());
        let foot_rect = Rect::from_min_size(
            Pos2::new(origin.x, origin.y + grid_px),
            Vec2::new(grid_px, footer_h),
        );
        painter.rect_filled(foot_rect, 0.0, Color32::from_rgb(28, 31, 36));
        painter.text(
            foot_rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("X:{} Y:{} RGB:#{}", dev_coord[0], dev_coord[1], hex),
            egui::FontId::monospace(10.5),
            TEXT_BRIGHT,
        );
        painter.rect_stroke(
            bg_rect,
            CornerRadius::same(4),
            Stroke::new(1.2_f32, rgba(255, 255, 255, 110)),
            egui::StrokeKind::Outside,
        );
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        project_res_dir: Option<&Path>,
        has_device: bool,
        tx: &Sender<IdeEvent>,
    ) -> ColorAssistantAction {
        let mut action = ColorAssistantAction::None;
        let ctx = ui.ctx().clone();

        // 自动同步项目 资源.rc 缓存（文件修改时毫秒级刷新）
        self.sync_rc_cache(project_res_dir, false);

        // ==================== 左侧工具操作栏 (176px) ====================
        egui::SidePanel::left("color_assist_left_rail")
            .exact_width(176.0)
            .resizable(false)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("color_left_rail_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(10, 10))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                let w = ui.available_width();

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("目标屏幕").size(11.0).color(TEXT_SECONDARY));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                has_device,
                                                egui::Button::new(
                                                    RichText::new("🔍 扫描").size(10.5).color(ACCENT_ICE),
                                                )
                                                .fill(GLASS_CARD)
                                                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                                .corner_radius(CornerRadius::same(4)),
                                            )
                                            .on_hover_text("扫描设备上当前活跃的主屏与虚拟屏")
                                            .clicked()
                                        {
                                            action = ColorAssistantAction::RefreshDisplays;
                                        }
                                    });
                                });

                                let cur_disp_label = self
                                    .displays
                                    .iter()
                                    .find(|d| d.id == self.display_id)
                                    .map(|d| d.label())
                                    .unwrap_or_else(|| {
                                        if self.display_id == 0 {
                                            "0 · 内置屏幕 [主屏]".to_string()
                                        } else {
                                            format!("{} · 虚拟屏", self.display_id)
                                        }
                                    });
                                egui::ComboBox::from_id_salt("color_assist_display_combo")
                                    .width(w)
                                    .selected_text(RichText::new(cur_disp_label).size(10.5))
                                    .show_ui(ui, |ui| {
                                        for d in &self.displays {
                                            ui.selectable_value(&mut self.display_id, d.id, d.label());
                                        }
                                    });

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("屏幕 ID").size(10.5).color(TEXT_MUTED));
                                    ui.add(
                                        egui::DragValue::new(&mut self.display_id)
                                            .range(0..=999),
                                    );
                                });

                                let rail_btn = |ui: &mut egui::Ui, label: &str, active: bool, enabled: bool| -> bool {
                                    ui.add_enabled(
                                        enabled,
                                        egui::Button::new(
                                            RichText::new(label)
                                                .size(11.5)
                                                .color(if active { TEXT_BRIGHT } else { TEXT_PRIMARY }),
                                        )
                                        .fill(if active { GLASS_ACTIVE } else { GLASS_CARD })
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if active { ACCENT_ICE } else { HAIRLINE },
                                        ))
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(w, 26.0)),
                                    )
                                    .clicked()
                                };

                                if rail_btn(ui, "📷  截屏", false, has_device) {
                                    action = ColorAssistantAction::CaptureScreen;
                                }
                                if rail_btn(ui, "🖼  载入图片", false, true) {
                                    if let Some(p) = rfd::FileDialog::new()
                                        .add_filter("图片", &["png", "jpg", "jpeg", "bmp"])
                                        .pick_file()
                                    {
                                        match adb::ScreenFrame::load_from_path(&p) {
                                            Ok(frame) => {
                                                let name = p
                                                    .file_name()
                                                    .map(|s| s.to_string_lossy().to_string())
                                                    .unwrap_or_else(|| "载入图片".to_string());
                                                self.push_snapshot(&ctx, name, frame);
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
                                }
                                if rail_btn(ui, "💾  保存图片", false, self.current_frame().is_some()) {
                                    if let Some(frame) = self.current_frame().cloned() {
                                        if let Some(out) = rfd::FileDialog::new()
                                            .set_file_name("screenshot.png")
                                            .add_filter("PNG", &["png"])
                                            .save_file()
                                        {
                                            let _ = if let Some([x1, y1, x2, y2]) = self.crop_rect {
                                                frame.crop_to_png(x1, y1, x2, y2, &out).map(|_| ())
                                            } else {
                                                frame.save_full_png(&out)
                                            };
                                        }
                                    }
                                }
                                if rail_btn(
                                    ui,
                                    "📁  保存图片到资源",
                                    false,
                                    self.current_frame().is_some() && project_res_dir.is_some(),
                                ) {
                                    let default_stem = self.var_name.trim();
                                    self.save_img_name_input = if default_stem.is_empty() {
                                        "img_res.png".to_string()
                                    } else if rc_archive::is_image_name(default_stem) {
                                        default_stem.to_string()
                                    } else {
                                        format!("{}.png", default_stem)
                                    };
                                    self.save_img_err = None;
                                    self.save_img_modal_open = true;
                                }
                                if rail_btn(ui, "🔄  旋转 90°", false, self.current_frame().is_some()) {
                                    if let Some(idx) = self.active_snap {
                                        if let Some(snap) = self.snapshots.get_mut(idx) {
                                            let rot = snap.frame.rotate_90_cw();
                                            let cimg = ColorImage::from_rgba_unmultiplied(
                                                [rot.width, rot.height],
                                                &rot.rgba,
                                            );
                                            snap.texture = ctx.load_texture(
                                                format!("color_rot_{}", idx),
                                                cimg,
                                                egui::TextureOptions::LINEAR,
                                            );
                                            snap.frame = rot;
                                            self.roi_rect = None;
                                            self.crop_rect = None;
                                        }
                                    }
                                }
                                if rail_btn(
                                    ui,
                                    "⬜  区域选择",
                                    self.canvas_tool == CanvasTool::RegionSelect,
                                    self.current_frame().is_some(),
                                ) {
                                    self.canvas_tool = if self.canvas_tool == CanvasTool::RegionSelect {
                                        CanvasTool::Sample
                                    } else {
                                        CanvasTool::RegionSelect
                                    };
                                }
                                if rail_btn(
                                    ui,
                                    "✂  裁剪图片",
                                    self.canvas_tool == CanvasTool::CropImage,
                                    self.current_frame().is_some(),
                                ) {
                                    self.canvas_tool = if self.canvas_tool == CanvasTool::CropImage {
                                        CanvasTool::Sample
                                    } else {
                                        CanvasTool::CropImage
                                    };
                                    if self.canvas_tool == CanvasTool::CropImage {
                                        self.test_tab = LocalTestTab::FindImage;
                                    }
                                }

                                ui.separator();

                                // 单点 / 点阵 分段切换
                                ui.horizontal(|ui| {
                                    let hw = (w - 6.0) * 0.5;
                                    for (m, lbl) in [
                                        (SampleMode::Single, "单点"),
                                        (SampleMode::Matrix, "点阵"),
                                    ] {
                                        let act = self.sample_mode == m && self.canvas_tool == CanvasTool::Sample;
                                        if ui
                                            .add(
                                                egui::Button::new(RichText::new(lbl).size(11.0).color(
                                                    if act { Color32::WHITE } else { TEXT_SECONDARY },
                                                ))
                                                .fill(if act { ACCENT_ICE } else { GLASS_CARD })
                                                .corner_radius(CornerRadius::same(5))
                                                .min_size(Vec2::new(hw, 24.0)),
                                            )
                                            .clicked()
                                        {
                                            self.sample_mode = m;
                                            self.canvas_tool = CanvasTool::Sample;
                                        }
                                    }
                                });

                                if self.sample_mode == SampleMode::Matrix {
                                    egui::Grid::new("matrix_cfg_grid")
                                        .num_columns(3)
                                        .spacing([4.0, 2.0])
                                        .show(ui, |ui| {
                                            ui.label(RichText::new("列数").size(10.0).color(TEXT_MUTED));
                                            ui.label(RichText::new("行数").size(10.0).color(TEXT_MUTED));
                                            ui.label(RichText::new("间距").size(10.0).color(TEXT_MUTED));
                                            ui.end_row();
                                            ui.add(egui::DragValue::new(&mut self.matrix_cols).range(1..=12));
                                            ui.add(egui::DragValue::new(&mut self.matrix_rows).range(1..=12));
                                            ui.add(egui::DragValue::new(&mut self.matrix_step).range(1..=60));
                                            ui.end_row();
                                        });
                                }

                                ui.label(RichText::new("坐标范围").size(10.5).color(TEXT_MUTED));
                                let roi_resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.roi_text)
                                        .desired_width(w)
                                        .font(egui::FontId::monospace(11.0)),
                                );
                                if roi_resp.changed() {
                                    let nums: Vec<i32> = self
                                        .roi_text
                                        .split(',')
                                        .filter_map(|s| s.trim().parse::<i32>().ok())
                                        .collect();
                                    if nums.len() == 4 {
                                        self.roi_rect = if nums == [0, 0, 0, 0] {
                                            None
                                        } else {
                                            Some([nums[0], nums[1], nums[2], nums[3]])
                                        };
                                    }
                                }

                                ui.label(RichText::new("默认偏色").size(10.5).color(TEXT_MUTED));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.default_tol)
                                        .desired_width(w)
                                        .font(egui::FontId::monospace(11.0)),
                                );

                                ui.separator();
                                ui.label(RichText::new("生成类型").size(10.5).color(TEXT_MUTED));
                                ui.horizontal(|ui| {
                                    let hw = (w - 6.0) * 0.5;
                                    for (gk, lbl, tt) in [
                                        (GenKind::FindMultiColors, "多点找色", LocalTestTab::FindMultiColors),
                                        (GenKind::DetectsMultiColors, "多点比色", LocalTestTab::DetectsMultiColors),
                                    ] {
                                        let act = self.gen_kind == gk;
                                        if ui
                                            .add(
                                                egui::Button::new(RichText::new(lbl).size(10.5).color(
                                                    if act { Color32::WHITE } else { TEXT_SECONDARY },
                                                ))
                                                .fill(if act { ACCENT_ICE } else { GLASS_CARD })
                                                .corner_radius(CornerRadius::same(5))
                                                .min_size(Vec2::new(hw, 24.0)),
                                            )
                                            .clicked()
                                        {
                                            self.gen_kind = gk;
                                            self.test_tab = tt;
                                        }
                                    }
                                });

                                ui.label(RichText::new("查找范围").size(10.5).color(TEXT_MUTED));
                                egui::ComboBox::from_id_salt("color_left_scope")
                                    .width(w)
                                    .selected_text(if self.search_in_roi { "当前区域" } else { "全屏 0,0,0,0" })
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(&mut self.search_in_roi, true, "当前区域");
                                        ui.selectable_value(&mut self.search_in_roi, false, "全屏 0,0,0,0");
                                    });

                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("相似度").size(10.0).color(TEXT_MUTED));
                                        ui.add(
                                            egui::DragValue::new(&mut self.sim)
                                                .speed(0.01)
                                                .range(0.1..=1.0)
                                                .fixed_decimals(2),
                                        );
                                    });
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("方向").size(10.0).color(TEXT_MUTED));
                                        let dir_lbl = match self.dir {
                                            1 => "1 · 右上",
                                            2 => "2 · 左下",
                                            3 => "3 · 右下",
                                            _ => "0 · 左上",
                                        };
                                        egui::ComboBox::from_id_salt("color_left_dir")
                                            .width(86.0)
                                            .selected_text(dir_lbl)
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(&mut self.dir, 0, "0 · 左上");
                                                ui.selectable_value(&mut self.dir, 1, "1 · 右上");
                                                ui.selectable_value(&mut self.dir, 2, "2 · 左下");
                                                ui.selectable_value(&mut self.dir, 3, "3 · 右下");
                                            });
                                    });
                                });

                                ui.label(RichText::new("变量名称").size(10.5).color(TEXT_MUTED));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.var_name)
                                        .desired_width(w)
                                        .font(egui::FontId::monospace(11.0)),
                                );

                                if rail_btn(
                                    ui,
                                    "💾 保存点阵到资源",
                                    false,
                                    !self.checked_points().is_empty() && project_res_dir.is_some(),
                                ) {
                                    if let Some(res_dir) = project_res_dir {
                                        if let Some(act) = self.save_current_points_to_rc(res_dir, tx) {
                                            action = act;
                                        }
                                    }
                                }
                            });
                    });
            });

        // ==================== 右侧颜色采样表 + 本地测试栏 (340px) ====================
        egui::SidePanel::right("color_assist_right_panel")
            .exact_width(340.0)
            .resizable(true)
            .min_width(290.0)
            .max_width(480.0)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show_inside(ui, |ui| {
                let avail_h = ui.available_height();
                let top_h = (avail_h * 0.50).max(190.0);

                // --- 上半：颜色采样表 ---
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_height(top_h);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("颜色采样").size(11.5).strong().color(TEXT_BRIGHT));
                            let checked_n = self.checked_points().len();
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("清空").clicked() {
                                    self.points.clear();
                                    self.test_hits.clear();
                                }
                                ui.label(
                                    RichText::new(format!("{}/{}", checked_n, self.points.len()))
                                        .monospace()
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );
                            });
                        });
                        ui.add_space(4.0);

                        // 表头
                        egui::Frame::NONE
                            .fill(BG_EDITOR)
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(6, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_sized([22.0, 14.0], egui::Label::new(RichText::new("#").size(10.0).color(TEXT_MUTED)));
                                    ui.add_sized([26.0, 14.0], egui::Label::new(RichText::new("勾选").size(10.0).color(TEXT_MUTED)));
                                    ui.add_sized([68.0, 14.0], egui::Label::new(RichText::new("坐标").size(10.0).color(TEXT_MUTED)));
                                    ui.add_sized([34.0, 14.0], egui::Label::new(RichText::new("颜色").size(10.0).color(TEXT_MUTED)));
                                    ui.add_sized([66.0, 14.0], egui::Label::new(RichText::new("RGB").size(10.0).color(TEXT_MUTED)));
                                    ui.label(RichText::new("偏色").size(10.0).color(TEXT_MUTED));
                                });
                            });
                        ui.add_space(3.0);

                        let table_h = (top_h - 86.0).max(80.0);
                        let mut del_idx: Option<usize> = None;
                        egui::ScrollArea::vertical()
                            .id_salt("color_sample_table_scroll")
                            .max_height(table_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for (i, pt) in self.points.iter_mut().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [22.0, 20.0],
                                            egui::Label::new(
                                                RichText::new(format!("{}", i + 1))
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(TEXT_MUTED),
                                            ),
                                        );
                                        ui.checkbox(&mut pt.checked, "");
                                        ui.add_sized(
                                            [66.0, 20.0],
                                            egui::Label::new(
                                                RichText::new(format!("{},{}", pt.x, pt.y))
                                                    .monospace()
                                                    .size(10.5)
                                                    .color(TEXT_PRIMARY),
                                            ),
                                        );
                                        let rgb = adb::parse_hex_rgb(&pt.hex).unwrap_or([0, 0, 0]);
                                        let (sr, _) = ui.allocate_exact_size(Vec2::new(30.0, 16.0), Sense::hover());
                                        ui.painter().rect_filled(
                                            sr,
                                            CornerRadius::same(3),
                                            Color32::from_rgb(rgb[0] as u8, rgb[1] as u8, rgb[2] as u8),
                                        );
                                        ui.painter().rect_stroke(
                                            sr,
                                            CornerRadius::same(3),
                                            Stroke::new(1.0_f32, GLASS_BORDER_STRONG),
                                            egui::StrokeKind::Inside,
                                        );
                                        ui.add(
                                            egui::TextEdit::singleline(&mut pt.hex)
                                                .desired_width(60.0)
                                                .font(egui::FontId::monospace(10.5)),
                                        );
                                        ui.add(
                                            egui::TextEdit::singleline(&mut pt.tol)
                                                .desired_width(54.0)
                                                .font(egui::FontId::monospace(10.5)),
                                        );
                                        if ui.small_button("×").clicked() {
                                            del_idx = Some(i);
                                        }
                                    });
                                }
                            });
                        if let Some(di) = del_idx {
                            self.points.remove(di);
                        }

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.batch_tol)
                                    .desired_width(ui.available_width() - 82.0)
                                    .font(egui::FontId::monospace(11.0)),
                            );
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("统一偏色").size(11.0).color(TEXT_BRIGHT))
                                        .fill(GLASS_CARD)
                                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                        .corner_radius(CornerRadius::same(5)),
                                )
                                .clicked()
                            {
                                let v = self.batch_tol.trim().to_string();
                                for p in &mut self.points {
                                    p.tol = v.clone();
                                }
                                self.default_tol = v;
                            }
                        });
                    });

                let sep = ui
                    .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
                    .0;
                ui.painter().rect_filled(sep, 0.0, HAIRLINE);

                // --- 下半：本地测试面板（5 栏目 + 资源下拉框 + 橙色运行测试 + 复制/插入代码） ---
                egui::ScrollArea::vertical()
                    .id_salt("color_local_test_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                ui.label(RichText::new("● 本地测试").size(11.5).strong().color(TEXT_BRIGHT));

                                // 5 标签切换：多点找色 | 多点比色 | 模板找图 | 识字 | 识别
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    for (tab, lbl) in [
                                        (LocalTestTab::FindMultiColors, "多点找色"),
                                        (LocalTestTab::DetectsMultiColors, "多点比色"),
                                        (LocalTestTab::FindImage, "模板找图"),
                                        (LocalTestTab::Ocr, "识字"),
                                        (LocalTestTab::Yolo, "识别"),
                                    ] {
                                        let act = self.test_tab == tab;
                                        if ui
                                            .add(
                                                egui::Button::new(RichText::new(lbl).size(10.5).color(
                                                    if act { Color32::WHITE } else { TEXT_SECONDARY },
                                                ))
                                                .fill(if act { ACCENT_ICE } else { GLASS_CARD })
                                                .corner_radius(CornerRadius::same(5)),
                                            )
                                            .clicked()
                                        {
                                            self.test_tab = tab;
                                            self.sync_rc_cache(project_res_dir, true);
                                        }
                                    }
                                });

                                match self.test_tab {
                                    LocalTestTab::FindMultiColors | LocalTestTab::DetectsMultiColors => {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("查找范围").size(10.5).color(TEXT_MUTED));
                                            egui::ComboBox::from_id_salt("test_scope_cb")
                                                .width(108.0)
                                                .selected_text(if self.search_in_roi { "当前区域" } else { "全屏" })
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(&mut self.search_in_roi, true, "当前区域");
                                                    ui.selectable_value(&mut self.search_in_roi, false, "全屏");
                                                });
                                            ui.label(RichText::new("相似度").size(10.5).color(TEXT_MUTED));
                                            ui.add(
                                                egui::DragValue::new(&mut self.sim)
                                                    .speed(0.01)
                                                    .range(0.1..=1.0)
                                                    .fixed_decimals(2),
                                            );
                                        });
                                    }
                                    LocalTestTab::FindImage => {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("查找范围").size(10.5).color(TEXT_MUTED));
                                            egui::ComboBox::from_id_salt("test_img_scope_cb")
                                                .width(108.0)
                                                .selected_text(if self.search_in_roi { "当前区域" } else { "全屏" })
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(&mut self.search_in_roi, true, "当前区域");
                                                    ui.selectable_value(&mut self.search_in_roi, false, "全屏");
                                                });
                                            ui.label(RichText::new("相似度").size(10.5).color(TEXT_MUTED));
                                            ui.add(
                                                egui::DragValue::new(&mut self.sim)
                                                    .speed(0.01)
                                                    .range(0.1..=1.0)
                                                    .fixed_decimals(2),
                                            );
                                        });
                                    }
                                    LocalTestTab::Ocr => {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("颜色过滤:").size(10.5).color(TEXT_MUTED));
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.ocr_color_filter)
                                                    .desired_width(170.0)
                                                    .hint_text("如 000000-101010，空则全识"),
                                            );
                                        });
                                    }
                                    LocalTestTab::Yolo => {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("标签列表:").size(10.5).color(TEXT_MUTED));
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.yolo_labels_hint)
                                                    .desired_width(170.0),
                                            );
                                        });
                                    }
                                }

                                // 测试结果回显卡片
                                egui::Frame::NONE
                                    .fill(BG_EDITOR)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        let col = if self.test_result_text.starts_with('✓') {
                                            STATUS_GREEN
                                        } else if self.test_result_text.starts_with('✗') {
                                            STATUS_RED
                                        } else {
                                            TEXT_SECONDARY
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&self.test_result_text)
                                                    .size(10.5)
                                                    .color(col),
                                            )
                                            .wrap(),
                                        );
                                    });

                                // 运行测试按钮上方的「资源选择下拉框」（默认 = 当前选取内容）
                                match self.test_tab {
                                    LocalTestTab::FindMultiColors => {
                                        let keys: Vec<String> =
                                            self.rc_cache.find_colors.keys().cloned().collect();
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("测试数据").size(10.5).color(TEXT_MUTED));
                                            let cur_txt = self
                                                .selected_find_color_var
                                                .as_deref()
                                                .unwrap_or("默认（当前选取）");
                                            egui::ComboBox::from_id_salt("test_rc_find_color_cb")
                                                .width((ui.available_width() - 32.0).max(140.0))
                                                .selected_text(cur_txt)
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(
                                                        &mut self.selected_find_color_var,
                                                        None,
                                                        "默认（当前选取）",
                                                    );
                                                    for k in &keys {
                                                        ui.selectable_value(
                                                            &mut self.selected_find_color_var,
                                                            Some(k.clone()),
                                                            k,
                                                        );
                                                    }
                                                });
                                            if ui.small_button("↻").on_hover_text("刷新资源列表").clicked() {
                                                self.sync_rc_cache(project_res_dir, true);
                                            }
                                        });
                                    }
                                    LocalTestTab::DetectsMultiColors => {
                                        let keys: Vec<String> =
                                            self.rc_cache.compare_colors.keys().cloned().collect();
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("测试数据").size(10.5).color(TEXT_MUTED));
                                            let cur_txt = self
                                                .selected_cmp_color_var
                                                .as_deref()
                                                .unwrap_or("默认（当前选取）");
                                            egui::ComboBox::from_id_salt("test_rc_cmp_color_cb")
                                                .width((ui.available_width() - 32.0).max(140.0))
                                                .selected_text(cur_txt)
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(
                                                        &mut self.selected_cmp_color_var,
                                                        None,
                                                        "默认（当前选取）",
                                                    );
                                                    for k in &keys {
                                                        ui.selectable_value(
                                                            &mut self.selected_cmp_color_var,
                                                            Some(k.clone()),
                                                            k,
                                                        );
                                                    }
                                                });
                                            if ui.small_button("↻").on_hover_text("刷新资源列表").clicked() {
                                                self.sync_rc_cache(project_res_dir, true);
                                            }
                                        });
                                    }
                                    LocalTestTab::FindImage => {
                                        let imgs = self.rc_cache.images.clone();
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new("模板图片").size(10.5).color(TEXT_MUTED));
                                            let cur_txt = self
                                                .selected_rc_image
                                                .as_deref()
                                                .unwrap_or("默认（当前裁剪区）");
                                            egui::ComboBox::from_id_salt("test_rc_image_cb")
                                                .width((ui.available_width() - 32.0).max(140.0))
                                                .selected_text(cur_txt)
                                                .show_ui(ui, |ui| {
                                                    ui.selectable_value(
                                                        &mut self.selected_rc_image,
                                                        None,
                                                        "默认（当前裁剪区）",
                                                    );
                                                    for img in &imgs {
                                                        ui.selectable_value(
                                                            &mut self.selected_rc_image,
                                                            Some(img.clone()),
                                                            img,
                                                        );
                                                    }
                                                });
                                            if ui.small_button("↻").on_hover_text("刷新资源图片").clicked() {
                                                self.sync_rc_cache(project_res_dir, true);
                                            }
                                        });
                                    }
                                    LocalTestTab::Ocr | LocalTestTab::Yolo => {}
                                }

                                // 底部主操作栏：橙色「运行测试」 + 「复制代码」 + 「插入脚本」
                                ui.horizontal(|ui| {
                                    let run_btn = ui.add(
                                        egui::Button::new(
                                            RichText::new("运行测试")
                                                .size(11.5)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(ORANGE_BTN)
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(112.0, 28.0)),
                                    );
                                    if run_btn.hovered() {
                                        ui.painter().rect_filled(
                                            run_btn.rect,
                                            CornerRadius::same(6),
                                            ORANGE_BTN_HOVER,
                                        );
                                        ui.painter().text(
                                            run_btn.rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "运行测试",
                                            egui::FontId::proportional(11.5),
                                            Color32::WHITE,
                                        );
                                    }
                                    if run_btn.clicked() {
                                        self.run_local_test(project_res_dir);
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("复制代码").size(11.0).color(TEXT_PRIMARY),
                                            )
                                            .fill(GLASS_CARD)
                                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                            .corner_radius(CornerRadius::same(6))
                                            .min_size(Vec2::new(82.0, 28.0)),
                                        )
                                        .clicked()
                                    {
                                        let code = self.build_code();
                                        ctx.copy_text(code);
                                        let _ = tx.send(IdeEvent::Log(LogEntry {
                                            ts: now_hms(),
                                            stream: LogStream::System,
                                            text: "已复制图色代码到剪贴板".to_string(),
                                        }));
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("插入脚本").size(11.0).color(ACCENT_ICE),
                                            )
                                            .fill(GLASS_CARD)
                                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                            .corner_radius(CornerRadius::same(6))
                                            .min_size(Vec2::new(82.0, 28.0)),
                                        )
                                        .clicked()
                                    {
                                        action = ColorAssistantAction::InsertCode(self.build_code());
                                    }
                                });
                            });
                    });
            });

        // ==================== 中央高清画布区（快照标签 + 缩放 + 区域选择/裁剪图片 + 单点/向左向下点阵 + 15x15放大镜） ====================
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_STAGE))
            .show_inside(ui, |ui| {
                // 顶部快照标签 + 当前模式提示 + 分辨率与缩放
                let mut close_snap: Option<usize> = None;
                egui::Frame::NONE
                    .fill(BG_SIDEBAR)
                    .inner_margin(Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.set_height(26.0);
                        ui.horizontal_centered(|ui| {
                            for (idx, snap) in self.snapshots.iter().enumerate() {
                                let act = self.active_snap == Some(idx);
                                let resp = ui.selectable_label(
                                    act,
                                    RichText::new(&snap.title)
                                        .monospace()
                                        .size(11.0)
                                        .color(if act { TEXT_BRIGHT } else { TEXT_SECONDARY }),
                                );
                                if resp.clicked() {
                                    self.active_snap = Some(idx);
                                }
                                if ui.small_button("×").clicked() {
                                    close_snap = Some(idx);
                                }
                            }
                            let mode_hint = match self.canvas_tool {
                                CanvasTool::RegionSelect => "⬜ 区域选择模式（拖拽框选坐标范围）",
                                CanvasTool::CropImage => "✂ 裁剪图片模式（拖拽框选模板区域）",
                                CanvasTool::Sample => match self.sample_mode {
                                    SampleMode::Single => "单点取色",
                                    SampleMode::Matrix => "点阵取色（点击处向左/向下展开）",
                                },
                            };
                            ui.label(RichText::new(mode_hint).size(10.5).color(ACCENT_ICE));

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("适配").clicked() {
                                    self.zoom = 1.0;
                                }
                                if ui.small_button("+").clicked() {
                                    self.zoom = (self.zoom + 0.25).min(8.0);
                                }
                                ui.label(
                                    RichText::new(format!("{}%", (self.zoom * 100.0).round() as i32))
                                        .monospace()
                                        .size(10.5)
                                        .color(TEXT_SECONDARY),
                                )
                                .on_hover_text("支持 Ctrl + 滚轮缩放画布（25% ~ 800%），Ctrl + 0 重置");
                                if ui.small_button("-").clicked() {
                                    self.zoom = (self.zoom - 0.25).max(0.25);
                                }
                                if let Some(f) = self.current_frame() {
                                    ui.label(
                                        RichText::new(format!("{} × {}", f.width, f.height))
                                            .monospace()
                                            .size(10.5)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            });
                        });
                    });
                if let Some(ci) = close_snap {
                    self.snapshots.remove(ci);
                    self.active_snap = if self.snapshots.is_empty() {
                        None
                    } else {
                        Some(ci.min(self.snapshots.len() - 1))
                    };
                }

                let stage_rect = ui.available_rect_before_wrap();
                if self.active_snap.is_none() {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("点击左侧「📷 截屏」或「🖼 载入图片」开始专业图色调试")
                                .size(13.0)
                                .color(TEXT_MUTED),
                        );
                    });
                    return;
                }

                // 支持 Ctrl + 鼠标滚轮 / 触控板捏合 / Ctrl+0 缩放画布图片（25% ~ 800%）
                let pointer_in_stage = !self.save_img_modal_open
                    && ui
                        .ctx()
                        .pointer_hover_pos()
                        .map(|p| stage_rect.contains(p))
                        .unwrap_or(false);
                if pointer_in_stage {
                    let mut wheel_steps: f32 = 0.0;
                    let mut pinch_factor: f32 = 1.0;
                    let mut reset_zoom = false;
                    ui.input(|i| {
                        if (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(egui::Key::Num0) {
                            reset_zoom = true;
                        }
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
                    if reset_zoom {
                        self.zoom = 1.0;
                    } else if wheel_steps.abs() > 0.001 {
                        let factor = 1.15_f32.powf(wheel_steps);
                        self.zoom = (self.zoom * factor).clamp(0.25, 8.0);
                    } else if (pinch_factor - 1.0).abs() > 0.001 {
                        self.zoom = (self.zoom * pinch_factor).clamp(0.25, 8.0);
                    }
                }

                let Some(snap_idx) = self.active_snap else { return };
                let Some(snap) = self.snapshots.get(snap_idx) else { return };
                let img_w = snap.frame.width.max(1) as f32;
                let img_h = snap.frame.height.max(1) as f32;
                let fit_scale = ((stage_rect.width() - 24.0) / img_w)
                    .min((stage_rect.height() - 24.0) / img_h)
                    .max(0.1);
                let draw_size = Vec2::new(img_w * fit_scale * self.zoom, img_h * fit_scale * self.zoom);
                let tex_id = snap.texture.id();

                egui::ScrollArea::both()
                    .id_salt("color_assist_canvas_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_size();
                        let pad_x = ((avail.x - draw_size.x) * 0.5).max(12.0);
                        let pad_y = ((avail.y - draw_size.y) * 0.5).max(12.0);
                        let total_size = Vec2::new(draw_size.x + pad_x * 2.0, draw_size.y + pad_y * 2.0);
                        let (alloc_rect, _) = ui.allocate_exact_size(total_size, Sense::hover());
                        let img_rect = Rect::from_min_size(
                            Pos2::new(alloc_rect.left() + pad_x, alloc_rect.top() + pad_y),
                            draw_size,
                        );
                        let resp = ui.interact(
                            img_rect,
                            ui.id().with("color_canvas_interact"),
                            Sense::click_and_drag(),
                        );

                        let painter = ui.painter();
                        painter.image(
                            tex_id,
                            img_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );

                        let to_dev = |p: Pos2| -> [i32; 2] {
                            let rx = ((p.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0);
                            let ry = ((p.y - img_rect.top()) / img_rect.height()).clamp(0.0, 1.0);
                            [
                                (rx * (img_w - 1.0)).round() as i32,
                                (ry * (img_h - 1.0)).round() as i32,
                            ]
                        };
                        let to_scr = |dx: i32, dy: i32| -> Pos2 {
                            Pos2::new(
                                img_rect.left() + (dx as f32 / img_w) * img_rect.width(),
                                img_rect.top() + (dy as f32 / img_h) * img_rect.height(),
                            )
                        };

                        // 对着图像区域右键：一键取消并清空当前所有对图像的操作（选区/裁剪/点集/测试标记/工具模式）
                        let right_clicked_canvas = resp.secondary_clicked()
                            || (!self.save_img_modal_open
                                && ui.input(|i| {
                                    i.pointer.secondary_clicked()
                                        && i.pointer
                                            .interact_pos()
                                            .map(|p| stage_rect.contains(p))
                                            .unwrap_or(false)
                                }));
                        if right_clicked_canvas {
                            self.canvas_tool = CanvasTool::Sample;
                            self.drag_start = None;
                            self.roi_rect = None;
                            self.roi_text = "0,0,0,0".to_string();
                            self.crop_rect = None;
                            self.points.clear();
                            self.test_hits.clear();
                            self.test_box = None;
                        }

                        // 区域选择 / 裁剪图片 拖拽（仅响应左键拖拽）
                        let is_region_drag = self.canvas_tool == CanvasTool::RegionSelect;
                        let is_crop_drag = self.canvas_tool == CanvasTool::CropImage;

                        if !right_clicked_canvas && (is_region_drag || is_crop_drag) {
                            if resp.drag_started_by(egui::PointerButton::Primary) {
                                if let Some(p) = resp.interact_pointer_pos() {
                                    self.drag_start = Some(to_dev(p));
                                }
                            }
                            if resp.dragged_by(egui::PointerButton::Primary) {
                                if let (Some(st), Some(p)) =
                                    (self.drag_start, resp.interact_pointer_pos())
                                {
                                    let ed = to_dev(p);
                                    let r = [
                                        st[0].min(ed[0]),
                                        st[1].min(ed[1]),
                                        st[0].max(ed[0]),
                                        st[1].max(ed[1]),
                                    ];
                                    if is_region_drag {
                                        self.roi_rect = Some(r);
                                        self.roi_text = format!("{},{},{},{}", r[0], r[1], r[2], r[3]);
                                        self.search_in_roi = true;
                                    } else {
                                        self.crop_rect = Some(r);
                                    }
                                }
                            }
                            if resp.drag_stopped() {
                                self.drag_start = None;
                            }
                        } else if !right_clicked_canvas && resp.clicked() {
                            // 单点 / 点阵 采样取色
                            if let Some(p) = resp.interact_pointer_pos() {
                                let c = to_dev(p);
                                if let Some(frame) = self.current_frame().cloned() {
                                    match self.sample_mode {
                                        SampleMode::Single => {
                                            if let Some(hex) = frame.pixel_hex(c[0], c[1]) {
                                                self.points.push(SamplePoint {
                                                    checked: true,
                                                    x: c[0],
                                                    y: c[1],
                                                    hex,
                                                    tol: self.default_tol.clone(),
                                                });
                                            }
                                        }
                                        SampleMode::Matrix => {
                                            // 点击位置为起点，按配置的列数/行数/间距，向左和向下选择点集
                                            self.points.clear();
                                            let cols = self.matrix_cols.max(1);
                                            let rows = self.matrix_rows.max(1);
                                            let step = self.matrix_step.max(1);
                                            let max_x = frame.width as i32;
                                            let max_y = frame.height as i32;
                                            for r in 0..rows {
                                                for col in 0..cols {
                                                    let px = c[0] - col * step;
                                                    let py = c[1] + r * step;
                                                    if px < 0 || px >= max_x || py < 0 || py >= max_y {
                                                        continue;
                                                    }
                                                    if let Some(hex) = frame.pixel_hex(px, py) {
                                                        self.points.push(SamplePoint {
                                                            checked: true,
                                                            x: px,
                                                            y: py,
                                                            hex,
                                                            tol: self.default_tol.clone(),
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // 绘制 区域选择 (ROI) 琥珀色选框
                        if let Some([x1, y1, x2, y2]) = self.roi_rect {
                            let rr = Rect::from_min_max(to_scr(x1, y1), to_scr(x2, y2));
                            painter.rect(
                                rr,
                                CornerRadius::same(2),
                                rgba(250, 200, 80, 22),
                                Stroke::new(1.5_f32, STATUS_AMBER),
                                egui::StrokeKind::Inside,
                            );
                        }

                        // 绘制 裁剪图片 冰蓝色选框 + 尺寸标签
                        if let Some([x1, y1, x2, y2]) = self.crop_rect {
                            let cr = Rect::from_min_max(to_scr(x1, y1), to_scr(x2, y2));
                            painter.rect(
                                cr,
                                CornerRadius::same(2),
                                rgba(136, 192, 248, 28),
                                Stroke::new(1.8_f32, ACCENT_ICE),
                                egui::StrokeKind::Inside,
                            );
                            let tag = format!("裁剪 {}×{}", (x2 - x1).abs(), (y2 - y1).abs());
                            painter.text(
                                Pos2::new(cr.left() + 4.0, (cr.top() - 14.0).max(img_rect.top() + 2.0)),
                                egui::Align2::LEFT_TOP,
                                tag,
                                egui::FontId::monospace(10.5),
                                ACCENT_ICE,
                            );
                        }

                        // 绘制已采样点
                        for (i, pt) in self.points.iter().enumerate() {
                            if !pt.checked {
                                continue;
                            }
                            let sp = to_scr(pt.x, pt.y);
                            let c = if i == 0 { ORANGE_BTN } else { ACCENT_ICE };
                            painter.circle_filled(sp, 2.5, c);
                        }

                        // 绘制本地测试命中框与绿准星
                        if let Some([x1, y1, x2, y2]) = self.test_box {
                            let br = Rect::from_min_max(to_scr(x1, y1), to_scr(x2, y2));
                            painter.rect(
                                br,
                                CornerRadius::same(2),
                                rgba(80, 220, 120, 35),
                                Stroke::new(2.0_f32, STATUS_GREEN),
                                egui::StrokeKind::Inside,
                            );
                        }
                        for hit in &self.test_hits {
                            let sp = to_scr(hit[0], hit[1]);
                            painter.circle_stroke(sp, 7.0, Stroke::new(2.0_f32, STATUS_GREEN));
                            painter.line_segment(
                                [sp - Vec2::new(10.0, 0.0), sp + Vec2::new(10.0, 0.0)],
                                Stroke::new(1.2_f32, STATUS_GREEN),
                            );
                            painter.line_segment(
                                [sp - Vec2::new(0.0, 10.0), sp + Vec2::new(0.0, 10.0)],
                                Stroke::new(1.2_f32, STATUS_GREEN),
                            );
                        }

                        // 悬停时仅显示 15x15 高清像素放大镜（不再显示鼠标前 4x4 点阵预览）
                        if let Some(hp) = resp.hover_pos() {
                            if img_rect.contains(hp) {
                                let dev_c = to_dev(hp);
                                self.draw_15x15_magnifier(painter, stage_rect, hp, dev_c);
                            }
                        }
                    });
            });

        // ==================== 弹窗：保存图片到资源 (资源.rc) ====================
        if self.save_img_modal_open {
            let mut open = true;
            let mut do_save = false;
            egui::Window::new("保存图片到 资源.rc")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size(Vec2::new(340.0, 130.0))
                .show(&ctx, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let src_hint = if let Some([x1, y1, x2, y2]) = self.crop_rect {
                        format!(
                            "将保存当前「裁剪图片」选区 ({}×{}) 到 资源/资源.rc",
                            (x2 - x1).abs(),
                            (y2 - y1).abs()
                        )
                    } else if let Some([x1, y1, x2, y2]) = self.roi_rect {
                        format!(
                            "将保存当前「区域选择」范围 ({}×{}) 到 资源/资源.rc",
                            (x2 - x1).abs(),
                            (y2 - y1).abs()
                        )
                    } else {
                        "将保存当前整张截图到 资源/资源.rc".to_string()
                    };
                    ui.label(RichText::new(src_hint).size(11.0).color(TEXT_SECONDARY));

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("图片名称:").size(11.5).color(TEXT_PRIMARY));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.save_img_name_input)
                                .desired_width(220.0)
                                .font(egui::FontId::monospace(12.0))
                                .hint_text("例如 btn_login.png"),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            do_save = true;
                        }
                    });

                    if let Some(ref err) = self.save_img_err {
                        ui.label(RichText::new(err).size(10.8).color(STATUS_RED));
                    }

                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("保存到 .rc").size(11.5).color(Color32::WHITE))
                                        .fill(ORANGE_BTN)
                                        .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                do_save = true;
                            }
                            if ui.button("取消").clicked() {
                                self.save_img_modal_open = false;
                            }
                        });
                    });
                });

            if !open {
                self.save_img_modal_open = false;
            }

            if do_save {
                let raw_name = self.save_img_name_input.trim();
                if raw_name.is_empty() {
                    self.save_img_err = Some("请输入图片名称".to_string());
                } else if let (Some(frame), Some(res_dir)) =
                    (self.current_frame().cloned(), project_res_dir)
                {
                    let final_name = if rc_archive::is_image_name(raw_name) {
                        raw_name.to_string()
                    } else {
                        format!("{}.png", raw_name)
                    };
                    let encode_res = if let Some([x1, y1, x2, y2]) = self.crop_rect {
                        frame.crop_to_png_bytes(x1, y1, x2, y2)
                    } else if let Some([x1, y1, x2, y2]) = self.roi_rect {
                        frame.crop_to_png_bytes(x1, y1, x2, y2)
                    } else {
                        frame.crop_to_png_bytes(0, 0, frame.width as i32, frame.height as i32)
                    };
                    match encode_res {
                        Ok((png_bytes, pw, ph)) => {
                            let rc_path = res_dir.join("资源.rc");
                            match RcArchive::load(&rc_path).and_then(|mut arc| {
                                let existed = arc.entries.iter().any(|e| e.name == final_name);
                                arc.upsert_entry(final_name.clone(), png_bytes);
                                arc.save(&rc_path).map(|_| existed)
                            }) {
                                Ok(existed) => {
                                    self.sync_rc_cache(Some(res_dir), true);
                                    self.selected_rc_image = Some(final_name.clone());
                                    self.save_img_modal_open = false;
                                    self.save_img_err = None;
                                    let _ = tx.send(IdeEvent::Log(LogEntry {
                                        ts: now_hms(),
                                        stream: LogStream::System,
                                        text: format!(
                                            "已{}图片到 资源/资源.rc -> {} ({}×{})",
                                            if existed { "替换" } else { "保存" },
                                            final_name,
                                            pw,
                                            ph
                                        ),
                                    }));
                                    action = ColorAssistantAction::RefreshProjectFiles;
                                }
                                Err(e) => self.save_img_err = Some(e),
                            }
                        }
                        Err(e) => self.save_img_err = Some(e),
                    }
                }
            }
        }

        action
    }
}
