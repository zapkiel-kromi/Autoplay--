use crate::core::adb::{self, DisplayInfoItem, ScreenFrame, SelectorOptions, UiNode};
use crate::core::runner::{IdeEvent, LogEntry, LogStream};
use crate::core::state::now_hms;
use crate::ui::theme::{
    rgba, ACCENT_ICE, ACCENT_LILAC, BG_EDITOR, BG_SIDEBAR, BG_STAGE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CARD, GLASS_INPUT, HAIRLINE, PRIMARY_FILL, PRIMARY_FILL_HOVER,
    STATUS_AMBER, STATUS_GREEN, STATUS_RED, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, Vec2,
};
use std::sync::mpsc::Sender;
use std::time::Instant;

const ORANGE_PILL: Color32 = PRIMARY_FILL;
const ORANGE_PILL_HOVER: Color32 = PRIMARY_FILL_HOVER;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    Exact,
    Contains,
}

impl MatchMode {
    fn label(self) -> &'static str {
        match self {
            MatchMode::Exact => "精确",
            MatchMode::Contains => "包含",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriFilter {
    Any,
    True,
    False,
}

impl TriFilter {
    fn label(self) -> &'static str {
        match self {
            TriFilter::Any => "不限",
            TriFilter::True => "true",
            TriFilter::False => "false",
        }
    }
}

#[derive(Debug, Clone)]
pub struct NodeFinderQuery {
    pub id: String,
    pub id_mode: MatchMode,
    pub text: String,
    pub text_mode: MatchMode,
    pub desc: String,
    pub desc_mode: MatchMode,
    pub class_name: String,
    pub class_mode: MatchMode,
    pub package_name: String,
    pub clickable: TriFilter,
    pub enabled: TriFilter,
    pub bounds_text: String,
    pub action: String,
}

impl Default for NodeFinderQuery {
    fn default() -> Self {
        Self {
            id: String::new(),
            id_mode: MatchMode::Exact,
            text: String::new(),
            text_mode: MatchMode::Contains,
            desc: String::new(),
            desc_mode: MatchMode::Contains,
            class_name: String::new(),
            class_mode: MatchMode::Contains,
            package_name: String::new(),
            clickable: TriFilter::Any,
            enabled: TriFilter::Any,
            bounds_text: String::new(),
            action: "ClickCenter".to_string(),
        }
    }
}

impl NodeFinderQuery {
    fn is_empty(&self) -> bool {
        self.id.trim().is_empty()
            && self.text.trim().is_empty()
            && self.desc.trim().is_empty()
            && self.class_name.trim().is_empty()
            && self.package_name.trim().is_empty()
            && self.clickable == TriFilter::Any
            && self.enabled == TriFilter::Any
            && self.bounds_text.trim().is_empty()
    }

    fn matches(&self, n: &UiNode) -> bool {
        let chk_str = |pat: &str, val: &str, mode: MatchMode| -> bool {
            let p = pat.trim();
            if p.is_empty() {
                return true;
            }
            match mode {
                MatchMode::Exact => val == p,
                MatchMode::Contains => val.contains(p),
            }
        };
        if !chk_str(&self.id, &n.resource_id, self.id_mode) {
            return false;
        }
        if !chk_str(&self.text, &n.text, self.text_mode) {
            return false;
        }
        if !chk_str(&self.desc, &n.content_desc, self.desc_mode) {
            return false;
        }
        if !chk_str(&self.class_name, &n.class_name, self.class_mode) {
            return false;
        }
        let pkg = self.package_name.trim();
        if !pkg.is_empty() && n.package_name != pkg {
            return false;
        }
        match self.clickable {
            TriFilter::Any => {}
            TriFilter::True => {
                if !n.clickable {
                    return false;
                }
            }
            TriFilter::False => {
                if n.clickable {
                    return false;
                }
            }
        }
        match self.enabled {
            TriFilter::Any => {}
            TriFilter::True => {
                if !n.enabled {
                    return false;
                }
            }
            TriFilter::False => {
                if n.enabled {
                    return false;
                }
            }
        }
        let bt = self.bounds_text.trim();
        if !bt.is_empty() {
            let nums: Vec<i32> = bt
                .split(',')
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .collect();
            if nums.len() == 4 {
                let [x1, y1, x2, y2] = [nums[0], nums[1], nums[2], nums[3]];
                if n.bounds[0] < x1 || n.bounds[1] < y1 || n.bounds[2] > x2 || n.bounds[3] > y2 {
                    return false;
                }
            }
        }
        true
    }

    fn build_lua_code(&self, display_id: i32) -> String {
        let esc = |s: &str| {
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
        };
        let mut parts = vec![format!("uiacc.New({})", display_id)];
        let id = self.id.trim();
        if !id.is_empty() {
            let m = if self.id_mode == MatchMode::Exact { "Id" } else { "IdContains" };
            parts.push(format!("{}(\"{}\")", m, esc(id)));
        }
        let text = self.text.trim();
        if !text.is_empty() {
            let m = if self.text_mode == MatchMode::Exact { "Text" } else { "TextContains" };
            parts.push(format!("{}(\"{}\")", m, esc(text)));
        }
        let desc = self.desc.trim();
        if !desc.is_empty() {
            let m = if self.desc_mode == MatchMode::Exact { "Desc" } else { "DescContains" };
            parts.push(format!("{}(\"{}\")", m, esc(desc)));
        }
        let cls = self.class_name.trim();
        if !cls.is_empty() {
            let m = if self.class_mode == MatchMode::Exact { "ClassName" } else { "ClassNameContains" };
            parts.push(format!("{}(\"{}\")", m, esc(cls)));
        }
        let pkg = self.package_name.trim();
        if !pkg.is_empty() {
            parts.push(format!("PackageName(\"{}\")", esc(pkg)));
        }
        match self.clickable {
            TriFilter::Any => {}
            TriFilter::True => parts.push("Clickable(true)".to_string()),
            TriFilter::False => parts.push("Clickable(false)".to_string()),
        }
        match self.enabled {
            TriFilter::Any => {}
            TriFilter::True => parts.push("Enabled(true)".to_string()),
            TriFilter::False => parts.push("Enabled(false)".to_string()),
        }
        let bt = self.bounds_text.trim();
        if !bt.is_empty() {
            let nums: Vec<i32> = bt
                .split(',')
                .filter_map(|s| s.trim().parse::<i32>().ok())
                .collect();
            if nums.len() == 4 {
                parts.push(format!(
                    "Bounds({}, {}, {}, {})",
                    nums[0], nums[1], nums[2], nums[3]
                ));
            }
        }
        let chain = parts.join(":");
        match self.action.as_str() {
            "Click" => format!("local obj = {}:WaitFor(3000)\nif obj then\n    obj:Click()\nend", chain),
            "FindOnce" => format!("local obj = {}:FindOnce()\nif obj then\n    print(obj:GetText(), obj:GetBounds().CenterX, obj:GetBounds().CenterY)\nend", chain),
            "Find" => format!("local list = {}:Find()\nfor i, obj in ipairs(list) do\n    print(i, obj:GetText(), obj:GetBounds().CenterX, obj:GetBounds().CenterY)\nend", chain),
            "WaitFor" => format!("local obj = {}:WaitFor(5000)\nif obj then\n    print(\"找到节点:\", obj:ToString())\nend", chain),
            "SetText" => format!("local obj = {}:WaitFor(3000)\nif obj then\n    obj:SetText(\"输入内容\")\nend", chain),
            _ => format!("local obj = {}:WaitFor(3000)\nif obj then\n    obj:ClickCenter()\nend", chain),
        }
    }
}

pub struct NodeAssistantState {
    pub display_id: i32,
    pub displays: Vec<DisplayInfoItem>,
    pub frame: Option<ScreenFrame>,
    pub texture: Option<TextureHandle>,
    pub dump_ms: u64,
    pub nodes: Vec<UiNode>,
    pub selected_node_id: Option<usize>,
    pub hover_node_id: Option<usize>,
    pub pending_scroll_to_node: Option<usize>,
    pub detail_open: bool,
    pub search_query: String,
    pub only_clickable: bool,
    pub zoom: f32,
    pub selector_opt: SelectorOptions,

    // 右侧：找节点测试状态
    pub finder_query: NodeFinderQuery,
    pub finder_hits: Vec<usize>,
    pub finder_result_text: String,
}

impl Default for NodeAssistantState {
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
            frame: None,
            texture: None,
            dump_ms: 0,
            nodes: Vec::new(),
            selected_node_id: None,
            hover_node_id: None,
            pending_scroll_to_node: None,
            detail_open: false,
            search_query: String::new(),
            only_clickable: false,
            zoom: 1.0,
            selector_opt: SelectorOptions::default(),
            finder_query: NodeFinderQuery::default(),
            finder_hits: Vec::new(),
            finder_result_text: "输入查找条件或点击「从选中填充」后，点击「运行测试」验证节点匹配。".to_string(),
        }
    }
}

pub enum NodeAssistantAction {
    None,
    RefreshSnapshot,
    RefreshDisplays,
    InsertCode(String),
}

impl NodeAssistantState {
    pub fn apply_snapshot(&mut self, ctx: &egui::Context, frame: ScreenFrame, nodes: Vec<UiNode>) {
        self.dump_ms = frame.elapsed_ms;
        let cimg = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        self.texture = Some(ctx.load_texture(
            "node_assistant_screen",
            cimg,
            egui::TextureOptions::LINEAR,
        ));
        self.frame = Some(frame);
        self.nodes = nodes;
        // 不再默认选中全屏根节点，避免整个画面覆盖一个大红框
        self.selected_node_id = None;
        self.hover_node_id = None;
        self.finder_hits.clear();
    }

    fn find_smallest_node_at(&self, x: i32, y: i32) -> Option<usize> {
        let mut best: Option<(usize, i64, usize)> = None;
        for n in &self.nodes {
            let [l, t, r, b] = n.bounds;
            if x >= l && x <= r && y >= t && y <= b {
                let area = ((r - l).max(1) as i64) * ((b - t).max(1) as i64);
                let replace = match best {
                    None => true,
                    Some((_, ba, bd)) => area < ba || (area == ba && n.depth >= bd),
                };
                if replace {
                    best = Some((n.id, area, n.depth));
                }
            }
        }
        best.map(|(id, _, _)| id)
    }

    fn is_fullscreen_root(&self, node: &UiNode) -> bool {
        let Some(f) = &self.frame else {
            return false;
        };
        let fw = f.width as i32;
        let fh = f.height as i32;
        node.depth == 0
            && node.bounds[0] <= 2
            && node.bounds[1] <= 2
            && node.bounds[2] >= fw - 2
            && node.bounds[3] >= fh - 2
    }

    fn run_finder_test(&mut self) {
        self.finder_hits.clear();
        if self.nodes.is_empty() {
            self.finder_result_text = "请先点击右上角「🔄 刷新快照」抓取节点树。".to_string();
            return;
        }
        if self.finder_query.is_empty() {
            self.finder_result_text = "请至少填写 1 项查找条件（如 Text / Id / Desc / ClassName）。".to_string();
            return;
        }
        let t0 = Instant::now();
        let mut hits = Vec::new();
        for n in &self.nodes {
            if self.finder_query.matches(n) {
                hits.push(n.id);
            }
        }
        let us = t0.elapsed().as_micros();
        if let Some(&first_id) = hits.first() {
            self.selected_node_id = Some(first_id);
            self.pending_scroll_to_node = Some(first_id);
            let first_center = self
                .nodes
                .iter()
                .find(|n| n.id == first_id)
                .map(|n| format!("({}, {})", n.center_x, n.center_y))
                .unwrap_or_default();
            self.finder_result_text = format!(
                "✓ 命中 {} 个节点 · 首节点中心: {} · 耗时 {:.2}ms",
                hits.len(),
                first_center,
                us as f64 / 1000.0
            );
        } else {
            self.finder_result_text = format!(
                "✗ 未找到匹配节点（共扫描 {} 个节点 · {:.2}ms）",
                self.nodes.len(),
                us as f64 / 1000.0
            );
        }
        self.finder_hits = hits;
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        device_model: &str,
        has_device: bool,
        loading: bool,
        tx: &Sender<IdeEvent>,
    ) -> NodeAssistantAction {
        let mut action = NodeAssistantAction::None;
        let ctx = ui.ctx().clone();

        // ==================== 顶部工具栏（节点查看器 · 节点数 · 耗时 · 刷新快照） ====================
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .inner_margin(Margin::symmetric(14, 0))
            .show(ui, |ui| {
                ui.set_height(36.0);
                ui.horizontal_centered(|ui| {
                    let title = if device_model.is_empty() {
                        "🌳  节点查看器".to_string()
                    } else {
                        format!("🌳  节点查看器   {}", device_model)
                    };
                    ui.label(RichText::new(title).size(12.0).strong().color(TEXT_BRIGHT));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let ref_btn = ui.add_enabled(
                            has_device && !loading,
                            egui::Button::new(
                                RichText::new(if loading { "抓取中..." } else { "🔄 刷新快照" })
                                    .size(11.0)
                                    .color(TEXT_BRIGHT),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                            .corner_radius(CornerRadius::same(6)),
                        );
                        if ref_btn.clicked() {
                            action = NodeAssistantAction::RefreshSnapshot;
                        }
                        if ui
                            .add_enabled(
                                has_device && !loading,
                                egui::Button::new(RichText::new("🔍 扫描虚拟屏").size(10.5).color(ACCENT_ICE))
                                    .fill(GLASS_CARD)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(5)),
                            )
                            .on_hover_text("扫描设备上所有活跃的物理屏与虚拟屏 (vdisplay)")
                            .clicked()
                        {
                            action = NodeAssistantAction::RefreshDisplays;
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("屏幕").size(10.5).color(TEXT_MUTED));
                            let cur_label = self
                                .displays
                                .iter()
                                .find(|d| d.id == self.display_id)
                                .map(|d| d.label())
                                .unwrap_or_else(|| {
                                    if self.display_id == 0 {
                                        "0 · 主屏".to_string()
                                    } else {
                                        format!("{} · 虚拟屏 #{}", self.display_id, self.display_id)
                                    }
                                });
                            let prev_did = self.display_id;
                            egui::ComboBox::from_id_salt("node_display_select_cb")
                                .width(190.0)
                                .selected_text(cur_label)
                                .show_ui(ui, |ui| {
                                    for d in &self.displays {
                                        ui.selectable_value(&mut self.display_id, d.id, d.label());
                                    }
                                });
                            if self.display_id != prev_did && has_device && !loading {
                                action = NodeAssistantAction::RefreshSnapshot;
                            }
                            ui.add(
                                egui::DragValue::new(&mut self.display_id)
                                    .range(0..=64)
                                    .prefix("ID:"),
                            )
                            .on_hover_text("也可直接输入任意虚拟屏 displayId");
                        });
                        ui.label(
                            RichText::new(format!(
                                "{} 节点 · {} ms",
                                self.nodes.len(),
                                self.dump_ms
                            ))
                            .monospace()
                            .size(11.0)
                            .color(TEXT_SECONDARY),
                        );
                    });
                });
            });

        let sep = ui
            .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
            .0;
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        // ==================== 左侧：真机截屏 + 清晰节点高亮（无全屏红框） + 缩放 ====================
        egui::SidePanel::left("node_assist_left_screen")
            .default_width(305.0)
            .min_width(230.0)
            .max_width(480.0)
            .resizable(true)
            .frame(egui::Frame::NONE.fill(BG_STAGE))
            .show_inside(ui, |ui| {
                let selected_node = self
                    .selected_node_id
                    .and_then(|id| self.nodes.iter().find(|n| n.id == id))
                    .cloned();

                // 底部坐标栏与 [+][重置][-] 按钮
                egui::TopBottomPanel::bottom("node_screen_footer")
                    .exact_height(64.0)
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(egui::Frame::NONE.fill(BG_SIDEBAR).inner_margin(Margin::symmetric(12, 8)))
                    .show_inside(ui, |ui| {
                        let range_txt = if let Some(n) = &selected_node {
                            format!(
                                "屏幕范围: [{}, {}] [{}, {}]",
                                n.bounds[0], n.bounds[1], n.bounds[2], n.bounds[3]
                            )
                        } else {
                            "屏幕范围: 未选中节点（右键清除）".to_string()
                        };
                        ui.label(RichText::new(range_txt).monospace().size(10.5).color(TEXT_SECONDARY));
                        ui.add_space(6.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("-").size(12.0).color(TEXT_PRIMARY))
                                        .fill(GLASS_CARD)
                                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                        .corner_radius(CornerRadius::same(5))
                                        .min_size(Vec2::new(28.0, 22.0)),
                                )
                                .clicked()
                            {
                                self.zoom = (self.zoom - 0.2).max(0.4);
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("重置").size(11.0).color(Color32::WHITE))
                                        .fill(ORANGE_PILL)
                                        .corner_radius(CornerRadius::same(5))
                                        .min_size(Vec2::new(42.0, 22.0)),
                                )
                                .clicked()
                            {
                                self.zoom = 1.0;
                            }
                            if ui
                                .add(
                                    egui::Button::new(RichText::new("+").size(12.0).color(Color32::WHITE))
                                        .fill(ORANGE_PILL)
                                        .corner_radius(CornerRadius::same(5))
                                        .min_size(Vec2::new(28.0, 22.0)),
                                )
                                .clicked()
                            {
                                self.zoom = (self.zoom + 0.2).min(4.0);
                            }
                        });
                    });

                // 截屏画布
                let Some(tex) = &self.texture else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new("点击右上角「🔄 刷新快照」\n抓取当前页面画面与完整节点树")
                                .size(12.0)
                                .color(TEXT_MUTED),
                        );
                    });
                    return;
                };
                let Some(frame) = &self.frame else { return };
                let img_w = frame.width.max(1) as f32;
                let img_h = frame.height.max(1) as f32;
                let tex_id = tex.id();
                let screen_stage = ui.available_rect_before_wrap();

                // 支持 Ctrl + 滚轮缩放截图
                if ui
                    .ctx()
                    .pointer_hover_pos()
                    .map(|p| screen_stage.contains(p))
                    .unwrap_or(false)
                {
                    let mut steps = 0.0_f32;
                    ui.input(|i| {
                        for ev in &i.events {
                            if let egui::Event::MouseWheel { delta, modifiers, .. } = ev {
                                if modifiers.ctrl || modifiers.command {
                                    if delta.y > 0.0 {
                                        steps += 1.0;
                                    } else if delta.y < 0.0 {
                                        steps -= 1.0;
                                    }
                                }
                            }
                        }
                    });
                    if steps != 0.0 {
                        self.zoom = (self.zoom * 1.15_f32.powf(steps)).clamp(0.4, 4.0);
                    }
                }

                egui::ScrollArea::both()
                    .id_salt("node_screen_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_size();
                        let fit = ((avail.x - 16.0) / img_w)
                            .min((avail.y - 16.0) / img_h)
                            .max(0.1);
                        let draw_sz = Vec2::new(img_w * fit * self.zoom, img_h * fit * self.zoom);
                        let pad_x = ((avail.x - draw_sz.x) * 0.5).max(8.0);
                        let pad_y = ((avail.y - draw_sz.y) * 0.5).max(8.0);
                        let (alloc, _) = ui.allocate_exact_size(
                            Vec2::new(draw_sz.x + pad_x * 2.0, draw_sz.y + pad_y * 2.0),
                            Sense::hover(),
                        );
                        let img_rect = Rect::from_min_size(
                            Pos2::new(alloc.left() + pad_x, alloc.top() + pad_y),
                            draw_sz,
                        );
                        let resp = ui.interact(
                            img_rect,
                            ui.id().with("node_screen_interact"),
                            Sense::click(),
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
                            [(rx * img_w).round() as i32, (ry * img_h).round() as i32]
                        };
                        let to_scr = |dx: i32, dy: i32| -> Pos2 {
                            Pos2::new(
                                img_rect.left() + (dx as f32 / img_w) * img_rect.width(),
                                img_rect.top() + (dy as f32 / img_h) * img_rect.height(),
                            )
                        };

                        if resp.secondary_clicked() {
                            self.selected_node_id = None;
                            self.finder_hits.clear();
                        }

                        if let Some(hp) = resp.hover_pos() {
                            if img_rect.contains(hp) {
                                let c = to_dev(hp);
                                self.hover_node_id = self.find_smallest_node_at(c[0], c[1]);
                            } else {
                                self.hover_node_id = None;
                            }
                        } else {
                            self.hover_node_id = None;
                        }

                        if resp.clicked() {
                            if let Some(p) = resp.interact_pointer_pos() {
                                let c = to_dev(p);
                                let hit = self.find_smallest_node_at(c[0], c[1]);
                                self.selected_node_id = hit;
                                self.pending_scroll_to_node = hit;
                                // 若当前勾选了过滤导致目标节点不可见，自动放开过滤以便节点树立即滚动定位
                                if let Some(hid) = hit {
                                    if let Some(hn) = self.nodes.iter().find(|n| n.id == hid) {
                                        if self.only_clickable && !hn.clickable {
                                            self.only_clickable = false;
                                        }
                                        let q = self.search_query.trim().to_lowercase();
                                        if !q.is_empty()
                                            && !hn.text.to_lowercase().contains(&q)
                                            && !hn.resource_id.to_lowercase().contains(&q)
                                            && !hn.content_desc.to_lowercase().contains(&q)
                                            && !hn.class_name.to_lowercase().contains(&q)
                                        {
                                            self.search_query.clear();
                                        }
                                    }
                                }
                            }
                        }

                        // 悬停提示框（仅非全屏根节点时绘制柔和浅蓝框）
                        if let Some(hid) = self.hover_node_id {
                            if Some(hid) != self.selected_node_id {
                                if let Some(hn) = self.nodes.iter().find(|n| n.id == hid) {
                                    if !self.is_fullscreen_root(hn) {
                                        let r = Rect::from_min_max(
                                            to_scr(hn.bounds[0], hn.bounds[1]),
                                            to_scr(hn.bounds[2], hn.bounds[3]),
                                        );
                                        painter.rect(
                                            r,
                                            CornerRadius::same(1),
                                            rgba(136, 192, 248, 22),
                                            Stroke::new(1.2_f32, ACCENT_ICE),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                }
                            }
                        }

                        // 找节点测试命中的全部节点（亮绿框 + 编号徽章 + 中心准星）
                        for (idx, &hit_id) in self.finder_hits.iter().enumerate() {
                            if let Some(hn) = self.nodes.iter().find(|n| n.id == hit_id) {
                                if self.is_fullscreen_root(hn) {
                                    continue;
                                }
                                let r = Rect::from_min_max(
                                    to_scr(hn.bounds[0], hn.bounds[1]),
                                    to_scr(hn.bounds[2], hn.bounds[3]),
                                );
                                painter.rect(
                                    r,
                                    CornerRadius::same(2),
                                    rgba(62, 207, 142, 34),
                                    Stroke::new(1.8_f32, STATUS_GREEN),
                                    egui::StrokeKind::Inside,
                                );
                                let cp = to_scr(hn.center_x, hn.center_y);
                                painter.circle_stroke(cp, 4.5, Stroke::new(1.5_f32, STATUS_GREEN));
                                painter.text(
                                    Pos2::new(r.left() + 3.0, r.top() + 2.0),
                                    egui::Align2::LEFT_TOP,
                                    format!("#{}", idx + 1),
                                    egui::FontId::monospace(10.0),
                                    STATUS_GREEN,
                                );
                            }
                        }

                        // 当前选中节点（去掉大红框，改为清爽冰蓝线框；全屏根节点不绘制遮挡框）
                        if let Some(sn) = &selected_node {
                            if !self.is_fullscreen_root(sn) {
                                let r = Rect::from_min_max(
                                    to_scr(sn.bounds[0], sn.bounds[1]),
                                    to_scr(sn.bounds[2], sn.bounds[3]),
                                );
                                painter.rect(
                                    r,
                                    CornerRadius::same(2),
                                    rgba(136, 192, 248, 28),
                                    Stroke::new(1.8_f32, ACCENT_ICE),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                    });
            });

        // ==================== 右侧：🔎 找节点测试面板 (310px) ====================
        egui::SidePanel::right("node_assist_finder_panel")
            .exact_width(310.0)
            .resizable(true)
            .min_width(260.0)
            .max_width(440.0)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show_inside(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("node_finder_test_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 7.0;
                                let w = ui.available_width();

                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("● 找节点测试")
                                            .size(12.0)
                                            .strong()
                                            .color(TEXT_BRIGHT),
                                    );
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("清空").clicked() {
                                            self.finder_query = NodeFinderQuery::default();
                                            self.finder_hits.clear();
                                            self.finder_result_text =
                                                "已清空条件，输入条件或从选中节点填充后测试。".to_string();
                                        }
                                        let has_sel = self.selected_node_id.is_some();
                                        if ui
                                            .add_enabled(has_sel, egui::Button::new(RichText::new("从选中填充").size(10.5)))
                                            .on_hover_text("将当前选中节点的 Id/Text/Desc/Class 填入查找条件")
                                            .clicked()
                                        {
                                            if let Some(n) = self
                                                .selected_node_id
                                                .and_then(|id| self.nodes.iter().find(|x| x.id == id))
                                                .cloned()
                                            {
                                                self.finder_query.id = n.resource_id;
                                                self.finder_query.id_mode = MatchMode::Exact;
                                                self.finder_query.text = n.text;
                                                self.finder_query.text_mode = MatchMode::Exact;
                                                self.finder_query.desc = n.content_desc;
                                                self.finder_query.desc_mode = MatchMode::Exact;
                                                self.finder_query.class_name = n.class_name;
                                                self.finder_query.class_mode = MatchMode::Exact;
                                                self.finder_query.package_name = n.package_name;
                                                self.finder_query.clickable = if n.clickable {
                                                    TriFilter::True
                                                } else {
                                                    TriFilter::Any
                                                };
                                                self.finder_query.bounds_text.clear();
                                            }
                                        }
                                    });
                                });

                                // 辅助行：标签 + 输入框 + 精确/包含切换
                                let field_with_mode = |ui: &mut egui::Ui,
                                                       salt: &str,
                                                       lbl: &str,
                                                       val: &mut String,
                                                       mode: &mut MatchMode,
                                                       hint: &str| {
                                    ui.horizontal(|ui| {
                                        ui.add_sized(
                                            [42.0, 20.0],
                                            egui::Label::new(
                                                RichText::new(lbl).size(10.5).color(TEXT_SECONDARY),
                                            ),
                                        );
                                        ui.add(
                                            egui::TextEdit::singleline(val)
                                                .desired_width((w - 114.0).max(100.0))
                                                .font(egui::FontId::monospace(11.0))
                                                .hint_text(hint),
                                        );
                                        egui::ComboBox::from_id_salt(salt)
                                            .width(56.0)
                                            .selected_text(mode.label())
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(mode, MatchMode::Exact, "精确");
                                                ui.selectable_value(mode, MatchMode::Contains, "包含");
                                            });
                                    });
                                };

                                field_with_mode(
                                    ui,
                                    "nf_id_mode",
                                    "Id",
                                    &mut self.finder_query.id,
                                    &mut self.finder_query.id_mode,
                                    "资源 ID，如 com.app:id/btn",
                                );
                                field_with_mode(
                                    ui,
                                    "nf_text_mode",
                                    "Text",
                                    &mut self.finder_query.text,
                                    &mut self.finder_query.text_mode,
                                    "节点文本，如 登录",
                                );
                                field_with_mode(
                                    ui,
                                    "nf_desc_mode",
                                    "Desc",
                                    &mut self.finder_query.desc,
                                    &mut self.finder_query.desc_mode,
                                    "content-desc 描述",
                                );
                                field_with_mode(
                                    ui,
                                    "nf_cls_mode",
                                    "Class",
                                    &mut self.finder_query.class_name,
                                    &mut self.finder_query.class_mode,
                                    "类名，如 Button / TextView",
                                );

                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [42.0, 20.0],
                                        egui::Label::new(RichText::new("Pkg").size(10.5).color(TEXT_SECONDARY)),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.finder_query.package_name)
                                            .desired_width((w - 50.0).max(120.0))
                                            .font(egui::FontId::monospace(11.0))
                                            .hint_text("包名（可选）"),
                                    );
                                });

                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [42.0, 20.0],
                                        egui::Label::new(RichText::new("范围").size(10.5).color(TEXT_SECONDARY)),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.finder_query.bounds_text)
                                            .desired_width((w - 50.0).max(120.0))
                                            .font(egui::FontId::monospace(11.0))
                                            .hint_text("x1,y1,x2,y2（留空不限）"),
                                    );
                                });

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("可点击").size(10.5).color(TEXT_SECONDARY));
                                    egui::ComboBox::from_id_salt("nf_click_cb")
                                        .width(64.0)
                                        .selected_text(self.finder_query.clickable.label())
                                        .show_ui(ui, |ui| {
                                            for v in [TriFilter::Any, TriFilter::True, TriFilter::False] {
                                                ui.selectable_value(&mut self.finder_query.clickable, v, v.label());
                                            }
                                        });
                                    ui.label(RichText::new("可用").size(10.5).color(TEXT_SECONDARY));
                                    egui::ComboBox::from_id_salt("nf_en_cb")
                                        .width(64.0)
                                        .selected_text(self.finder_query.enabled.label())
                                        .show_ui(ui, |ui| {
                                            for v in [TriFilter::Any, TriFilter::True, TriFilter::False] {
                                                ui.selectable_value(&mut self.finder_query.enabled, v, v.label());
                                            }
                                        });
                                });

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("生成动作").size(10.5).color(TEXT_SECONDARY));
                                    egui::ComboBox::from_id_salt("nf_action_cb")
                                        .width(120.0)
                                        .selected_text(&self.finder_query.action)
                                        .show_ui(ui, |ui| {
                                            for act in [
                                                "ClickCenter",
                                                "Click",
                                                "WaitFor",
                                                "FindOnce",
                                                "Find",
                                                "SetText",
                                            ] {
                                                ui.selectable_value(
                                                    &mut self.finder_query.action,
                                                    act.to_string(),
                                                    act,
                                                );
                                            }
                                        });
                                });

                                // 测试结果卡片
                                egui::Frame::NONE
                                    .fill(BG_EDITOR)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        let col = if self.finder_result_text.starts_with('✓') {
                                            STATUS_GREEN
                                        } else if self.finder_result_text.starts_with('✗') {
                                            STATUS_RED
                                        } else {
                                            TEXT_SECONDARY
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&self.finder_result_text)
                                                    .size(10.5)
                                                    .color(col),
                                            )
                                            .wrap(),
                                        );
                                    });

                                // 主按钮栏：运行测试 + 复制代码 + 插入脚本
                                ui.horizontal(|ui| {
                                    let run_btn = ui.add(
                                        egui::Button::new(
                                            RichText::new("运行测试")
                                                .size(11.5)
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(ORANGE_PILL)
                                        .corner_radius(CornerRadius::same(6))
                                        .min_size(Vec2::new(102.0, 28.0)),
                                    );
                                    if run_btn.hovered() {
                                        ui.painter().rect_filled(
                                            run_btn.rect,
                                            CornerRadius::same(6),
                                            ORANGE_PILL_HOVER,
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
                                        self.run_finder_test();
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("复制代码").size(11.0).color(TEXT_PRIMARY),
                                            )
                                            .fill(GLASS_CARD)
                                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                            .corner_radius(CornerRadius::same(6))
                                            .min_size(Vec2::new(76.0, 28.0)),
                                        )
                                        .clicked()
                                    {
                                        let code = self.finder_query.build_lua_code(self.display_id);
                                        ctx.copy_text(code);
                                        let _ = tx.send(IdeEvent::Log(LogEntry {
                                            ts: now_hms(),
                                            stream: LogStream::System,
                                            text: "已复制找节点测试代码到剪贴板".to_string(),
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
                                            .min_size(Vec2::new(76.0, 28.0)),
                                        )
                                        .clicked()
                                    {
                                        action = NodeAssistantAction::InsertCode(
                                            self.finder_query.build_lua_code(self.display_id),
                                        );
                                    }
                                });

                                // 命中节点列表（点击任意项立刻选中并定位）
                                if !self.finder_hits.is_empty() {
                                    ui.separator();
                                    ui.label(
                                        RichText::new(format!("命中节点 ({})", self.finder_hits.len()))
                                            .size(11.0)
                                            .strong()
                                            .color(STATUS_GREEN),
                                    );
                                    let hits_snapshot = self.finder_hits.clone();
                                    for (idx, hid) in hits_snapshot.iter().enumerate() {
                                        if let Some(hn) = self.nodes.iter().find(|n| n.id == *hid).cloned() {
                                            let is_cur = self.selected_node_id == Some(hn.id);
                                            let short_cls = hn
                                                .class_name
                                                .rsplit('.')
                                                .next()
                                                .unwrap_or(&hn.class_name);
                                            let title = if !hn.text.is_empty() {
                                                format!("#{} {} 「{}」", idx + 1, short_cls, hn.text.chars().take(18).collect::<String>())
                                            } else if !hn.resource_id.is_empty() {
                                                let sid = hn.resource_id.rsplit('/').next().unwrap_or(&hn.resource_id);
                                                format!("#{} {} #{}", idx + 1, short_cls, sid)
                                            } else {
                                                format!("#{} {}", idx + 1, short_cls)
                                            };
                                            let sub = format!(
                                                "中心({},{}) [{},{},{},{}]",
                                                hn.center_x, hn.center_y,
                                                hn.bounds[0], hn.bounds[1], hn.bounds[2], hn.bounds[3]
                                            );
                                            let resp = ui.add(
                                                egui::Button::new(
                                                    RichText::new(format!("{}\n{}", title, sub))
                                                        .monospace()
                                                        .size(10.0)
                                                        .color(if is_cur { TEXT_BRIGHT } else { TEXT_PRIMARY }),
                                                )
                                                .fill(if is_cur { rgba(62, 207, 142, 42) } else { GLASS_CARD })
                                                .stroke(Stroke::new(
                                                    1.0_f32,
                                                    if is_cur { STATUS_GREEN } else { HAIRLINE },
                                                ))
                                                .corner_radius(CornerRadius::same(5))
                                                .min_size(Vec2::new(w, 34.0)),
                                            );
                                            if resp.clicked() {
                                                self.selected_node_id = Some(hn.id);
                                                self.pending_scroll_to_node = Some(hn.id);
                                            }
                                            if resp.double_clicked() {
                                                self.selected_node_id = Some(hn.id);
                                                self.pending_scroll_to_node = Some(hn.id);
                                                self.detail_open = true;
                                            }
                                        }
                                    }
                                }
                            });
                    });
            });

        // ==================== 中央：缩进层级节点树 + 每行右侧橙色「详情」按钮 + 底部详情抽屉 ====================
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_EDITOR))
            .show_inside(ui, |ui| {
                // 底部节点详情与代码生成抽屉（点击任意行的「详情」按钮打开）
                let detail_node = if self.detail_open {
                    self.selected_node_id
                        .and_then(|id| self.nodes.iter().find(|n| n.id == id))
                        .cloned()
                } else {
                    None
                };

                if let Some(node) = detail_node {
                    egui::TopBottomPanel::bottom("node_detail_drawer")
                        .exact_height(225.0)
                        .resizable(false)
                        .frame(
                            egui::Frame::NONE
                                .fill(BG_SIDEBAR)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                                .inner_margin(Margin::symmetric(14, 10)),
                        )
                        .show_inside(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("节点详情与 uiacc 选择器生成")
                                        .size(11.5)
                                        .strong()
                                        .color(TEXT_BRIGHT),
                                );
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("关闭 ×").clicked() {
                                        self.detail_open = false;
                                    }
                                });
                            });
                            ui.add_space(4.0);

                            egui::ScrollArea::vertical()
                                .id_salt("node_detail_props_scroll")
                                .max_height(115.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    egui::Grid::new("node_full_detail_grid")
                                        .num_columns(4)
                                        .spacing([12.0, 3.0])
                                        .show(ui, |ui| {
                                            let pair = |ui: &mut egui::Ui, k: &str, v: &str, c: Color32| {
                                                ui.label(RichText::new(k).monospace().size(10.5).color(TEXT_MUTED));
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(if v.is_empty() { "-" } else { v })
                                                            .monospace()
                                                            .size(10.5)
                                                            .color(c),
                                                    )
                                                    .selectable(true),
                                                );
                                            };
                                            pair(ui, "text", &node.text, STATUS_GREEN);
                                            pair(ui, "id", &node.resource_id, ACCENT_ICE);
                                            ui.end_row();
                                            pair(ui, "desc", &node.content_desc, TEXT_PRIMARY);
                                            pair(ui, "class", &node.class_name, ACCENT_LILAC);
                                            ui.end_row();
                                            pair(ui, "package", &node.package_name, TEXT_SECONDARY);
                                            let bstr = format!(
                                                "[{},{},{},{}] 中心({},{})",
                                                node.bounds[0], node.bounds[1], node.bounds[2], node.bounds[3],
                                                node.center_x, node.center_y
                                            );
                                            pair(ui, "bounds", &bstr, STATUS_AMBER);
                                            ui.end_row();
                                            let f1 = format!(
                                                "click={} long={} scroll={} enable={}",
                                                node.clickable, node.long_clickable, node.scrollable, node.enabled
                                            );
                                            let f2 = format!(
                                                "check={}/{} focus={} edit={} idx={}",
                                                node.checkable, node.checked, node.focusable, node.editable, node.index
                                            );
                                            pair(ui, "状态1", &f1, TEXT_SECONDARY);
                                            pair(ui, "状态2", &f2, TEXT_SECONDARY);
                                            ui.end_row();
                                        });
                                });

                            ui.add_space(6.0);
                            self.selector_opt.display_id = self.display_id;
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut self.selector_opt.use_id, "Id");
                                ui.checkbox(&mut self.selector_opt.use_text, "Text");
                                ui.checkbox(&mut self.selector_opt.use_desc, "Desc");
                                ui.checkbox(&mut self.selector_opt.use_class, "Class");
                                ui.checkbox(&mut self.selector_opt.use_package, "Pkg");
                                ui.checkbox(&mut self.selector_opt.use_clickable, "Clickable");
                                ui.checkbox(&mut self.selector_opt.use_bounds, "Bounds");
                                egui::ComboBox::from_id_salt("node_drawer_act")
                                    .width(96.0)
                                    .selected_text(&self.selector_opt.action)
                                    .show_ui(ui, |ui| {
                                        for act in ["ClickCenter", "Click", "WaitFor", "FindOnce", "SetText"] {
                                            ui.selectable_value(&mut self.selector_opt.action, act.to_string(), act);
                                        }
                                    });
                            });
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("插入 uiacc 代码").size(11.0).color(Color32::WHITE))
                                            .fill(ORANGE_PILL)
                                            .corner_radius(CornerRadius::same(5)),
                                    )
                                    .clicked()
                                {
                                    action = NodeAssistantAction::InsertCode(
                                        adb::build_custom_selector_snippet(&node, &self.selector_opt),
                                    );
                                }
                                if ui.small_button("复制 uiacc").clicked() {
                                    ctx.copy_text(adb::build_custom_selector_snippet(&node, &self.selector_opt));
                                    let _ = tx.send(IdeEvent::Log(LogEntry {
                                        ts: now_hms(),
                                        stream: LogStream::System,
                                        text: "已复制 uiacc 选择器代码到剪贴板".to_string(),
                                    }));
                                }
                                if ui.small_button("插入 Click").clicked() {
                                    action = NodeAssistantAction::InsertCode(format!(
                                        "motion.Click({}, {}, 0, {})",
                                        node.center_x, node.center_y, self.display_id
                                    ));
                                }
                                if ui.small_button("插入 uinput").clicked() {
                                    action = NodeAssistantAction::InsertCode(format!(
                                        "motion.Click_uinput({}, {}, 0, {})",
                                        node.center_x, node.center_y, self.display_id
                                    ));
                                }
                                if ui.small_button("插入 uhid").clicked() {
                                    action = NodeAssistantAction::InsertCode(format!(
                                        "motion.Click_uhid({}, {}, 0, {})",
                                        node.center_x, node.center_y, self.display_id
                                    ));
                                }
                            });
                        });
                }

                // 节点树标题 + 宽搜索栏
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("节点树   {}", self.nodes.len()))
                                    .size(11.5)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.checkbox(&mut self.only_clickable, "仅显示可点击");
                            });
                        });
                        ui.add_space(6.0);
                        egui::Frame::NONE
                            .fill(GLASS_INPUT)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.search_query)
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .font(egui::FontId::proportional(11.5))
                                        .hint_text("🔍 按文本、ID 或类名查找..."),
                                );
                            });
                    });

                // 缩进树形行列表（每行右侧带醒目橙色「详情」按钮！）
                let q = self.search_query.trim().to_lowercase();
                egui::ScrollArea::vertical()
                    .id_salt("node_full_tree_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(14, 2))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let full_w = ui.available_width();

                                for n in &self.nodes {
                                    if self.only_clickable && !n.clickable {
                                        continue;
                                    }
                                    if !q.is_empty()
                                        && !n.text.to_lowercase().contains(&q)
                                        && !n.resource_id.to_lowercase().contains(&q)
                                        && !n.content_desc.to_lowercase().contains(&q)
                                        && !n.class_name.to_lowercase().contains(&q)
                                    {
                                        continue;
                                    }

                                    let indent = if q.is_empty() {
                                        (n.depth as f32 * 14.0).min(180.0)
                                    } else {
                                        0.0
                                    };
                                    let is_sel = self.selected_node_id == Some(n.id);
                                    let is_hov = self.hover_node_id == Some(n.id);
                                    let is_hit = self.finder_hits.contains(&n.id);

                                    let short_cls = n
                                        .class_name
                                        .rsplit('.')
                                        .next()
                                        .unwrap_or(&n.class_name);
                                    let extra = if !n.text.is_empty() {
                                        format!("  {}", n.text.chars().take(40).collect::<String>())
                                    } else if !n.content_desc.is_empty() {
                                        format!("  [{}]", n.content_desc.chars().take(36).collect::<String>())
                                    } else if !n.resource_id.is_empty() {
                                        let sid = n.resource_id.rsplit('/').next().unwrap_or(&n.resource_id);
                                        format!("  #{}", sid)
                                    } else {
                                        String::new()
                                    };

                                    let (row_rect, _) = ui.allocate_exact_size(
                                        Vec2::new(full_w, 27.0),
                                        Sense::hover(),
                                    );
                                    if self.pending_scroll_to_node == Some(n.id) {
                                        ui.scroll_to_rect(row_rect, Some(egui::Align::Center));
                                        self.pending_scroll_to_node = None;
                                    }
                                    let card_rect = Rect::from_min_max(
                                        Pos2::new(row_rect.left() + indent, row_rect.top()),
                                        row_rect.max,
                                    );

                                    // 缩进短横线
                                    if indent > 0.0 {
                                        ui.painter().line_segment(
                                            [
                                                Pos2::new(card_rect.left() - 9.0, card_rect.center().y),
                                                Pos2::new(card_rect.left() - 2.0, card_rect.center().y),
                                            ],
                                            Stroke::new(1.0_f32, TEXT_MUTED),
                                        );
                                    }

                                    // 右侧橙色「详情」按钮区域
                                    let detail_rect = Rect::from_min_size(
                                        Pos2::new(card_rect.right() - 48.0, card_rect.top() + 3.0),
                                        Vec2::new(42.0, 21.0),
                                    );
                                    let body_rect = Rect::from_min_max(
                                        card_rect.min,
                                        Pos2::new(detail_rect.left() - 4.0, card_rect.max.y),
                                    );
                                    let body_resp = ui.interact(
                                        body_rect,
                                        ui.id().with(("node_row_body", n.id)),
                                        Sense::click(),
                                    );
                                    let detail_resp = ui.interact(
                                        detail_rect,
                                        ui.id().with(("node_row_detail", n.id)),
                                        Sense::click(),
                                    );

                                    let row_fill = if is_sel {
                                        rgba(136, 192, 248, 42)
                                    } else if is_hit {
                                        rgba(62, 207, 142, 48)
                                    } else if is_hov || body_resp.hovered() {
                                        rgba(136, 192, 248, 28)
                                    } else if n.clickable {
                                        rgba(56, 108, 72, 38)
                                    } else {
                                        GLASS_CARD
                                    };
                                    let row_stroke = if is_sel {
                                        ACCENT_ICE
                                    } else if is_hit || is_hov || body_resp.hovered() {
                                        STATUS_GREEN
                                    } else {
                                        HAIRLINE
                                    };
                                    ui.painter().rect(
                                        card_rect,
                                        CornerRadius::same(5),
                                        row_fill,
                                        Stroke::new(1.0_f32, row_stroke),
                                        egui::StrokeKind::Inside,
                                    );

                                    // 类名 + 文本/ID
                                    let label_text = format!("{}{}", short_cls, extra);
                                    ui.painter().text(
                                        Pos2::new(card_rect.left() + 10.0, card_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        &label_text,
                                        egui::FontId::monospace(11.0),
                                        if is_sel || is_hit { TEXT_BRIGHT } else { TEXT_PRIMARY },
                                    );

                                    // 绘制橙色「详情」按钮
                                    ui.painter().rect_filled(
                                        detail_rect,
                                        CornerRadius::same(4),
                                        if detail_resp.hovered() {
                                            ORANGE_PILL_HOVER
                                        } else {
                                            ORANGE_PILL
                                        },
                                    );
                                    ui.painter().text(
                                        detail_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "详情",
                                        egui::FontId::proportional(10.5),
                                        Color32::WHITE,
                                    );

                                    if body_resp.hovered() {
                                        self.hover_node_id = Some(n.id);
                                    }
                                    if body_resp.clicked() {
                                        self.selected_node_id = Some(n.id);
                                    }
                                    if body_resp.double_clicked() || detail_resp.clicked() {
                                        self.selected_node_id = Some(n.id);
                                        self.detail_open = true;
                                    }
                                }
                            });
                    });
                self.pending_scroll_to_node = None;
            });

        action
    }
}
