use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, Pos2, Rect, Stroke,
    Style, Visuals,
};
use std::fs;
use std::sync::Arc;

pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    let pr = ((r as u16 * a as u16 + 127) / 255) as u8;
    let pg = ((g as u16 * a as u16 + 127) / 255) as u8;
    let pb = ((b as u16 * a as u16 + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(pr, pg, pb, a)
}

// ==================== Modern Studio: Zed Ocean-Slate + AutoPlay Cyan-Emerald 色板 ====================
// 深度冷调海洋岩板层级，护眼耐看且与 AutoPlay 品牌青绿渐变 Logo 浑然一体
pub const BG_STAGE: Color32 = Color32::from_rgb(9, 14, 20); // #090e14 真机画布深凹展示台
pub const BG_CHROME: Color32 = Color32::from_rgb(12, 18, 25); // #0c1219 顶部栏/活动轨/状态栏
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(16, 23, 32); // #101720 侧边栏/底部工作台/右侧 AI 栏
pub const BG_EDITOR: Color32 = Color32::from_rgb(19, 27, 38); // #131b26 主代码编辑器区
pub const BG_ELEVATED: Color32 = Color32::from_rgb(23, 33, 46); // #17212e 悬浮弹窗/模态卡/输入舱

// 冷调磨砂玻璃浮层（用于悬浮胶囊、活动标签、按钮、弹出菜单）
pub const GLASS_CAPSULE: Color32 = rgba(170, 218, 255, 14); // 悬浮胶囊底
pub const GLASS_ACTIVE: Color32 = rgba(56, 156, 234, 36); // Zed 冰海蓝激活磨砂面
pub const GLASS_HOVER: Color32 = rgba(130, 202, 255, 20); // 丝滑悬停态
pub const GLASS_CARD: Color32 = rgba(175, 216, 255, 10); // 次级微光卡片
pub const GLASS_INPUT: Color32 = rgba(8, 13, 19, 155); // 深凹高对比输入框

// 精致极细玻璃描边与折射高光
pub const HAIRLINE: Color32 = rgba(166, 208, 248, 21); // 结构 1px 分割线
pub const GLASS_BORDER: Color32 = rgba(150, 204, 250, 32); // 胶囊常规描边
pub const GLASS_BORDER_STRONG: Color32 = rgba(92, 184, 255, 88); // 聚焦/激活冰蓝描边
pub const GLASS_SPECULAR: Color32 = rgba(198, 236, 255, 64); // 顶部 1px 折射高光

// 品牌功能语义点缀色（与 AutoPlay 青绿渐变 Logo 同源）
pub const STATUS_GREEN: Color32 = Color32::from_rgb(48, 214, 152); // 翡翠绿（在线点/运行态）
pub const RUN_FILL: Color32 = Color32::from_rgb(24, 148, 102); // 品牌翡翠绿（主运行按钮）
pub const RUN_FILL_HOVER: Color32 = Color32::from_rgb(32, 172, 120);
pub const PRIMARY_FILL: Color32 = Color32::from_rgb(30, 126, 198); // 品牌深海青蓝（工具主操作按钮）
pub const PRIMARY_FILL_HOVER: Color32 = Color32::from_rgb(42, 148, 226);
pub const STOP_FILL: Color32 = Color32::from_rgb(188, 56, 66); // 沉稳深绯红（停止按钮）
pub const STOP_FILL_HOVER: Color32 = Color32::from_rgb(216, 68, 78);
pub const STATUS_RED: Color32 = Color32::from_rgb(242, 106, 116); // 柔和珊瑚红（错误日志）
pub const STATUS_AMBER: Color32 = Color32::from_rgb(236, 194, 118); // 温润香槟金（未保存/资源包）
pub const ACCENT_ICE: Color32 = Color32::from_rgb(96, 192, 255); // 清透天青冰蓝（主焦点点缀）
pub const ACCENT_LILAC: Color32 = Color32::from_rgb(194, 166, 242); // 柔和丁香紫（UI/节点标签）

// 层次分明的冷调文字阶梯
pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(244, 247, 252); // 主高亮雪白
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(212, 220, 232); // 正文清灰白
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(142, 155, 174); // 次级标签冷灰
pub const TEXT_MUTED: Color32 = Color32::from_rgb(88, 101, 120); // 行号/时间戳/提示灰

// Cursor / One Dark Pro 风格低饱和优雅语法高亮
pub const SYN_KEYWORD_CTRL: Color32 = Color32::from_rgb(198, 155, 222); // 柔和薰衣草紫
pub const SYN_KEYWORD_DECL: Color32 = Color32::from_rgb(122, 178, 235); // 清透雾蓝
pub const SYN_FUNC: Color32 = Color32::from_rgb(229, 206, 154); // 淡香槟金
pub const SYN_MODULE: Color32 = Color32::from_rgb(116, 204, 189); // 雅致薄荷青
pub const SYN_STRING: Color32 = Color32::from_rgb(163, 201, 152); // 柔和鼠尾草绿
pub const SYN_NUMBER: Color32 = Color32::from_rgb(224, 165, 126); // 温润暖杏色
pub const SYN_COMMENT: Color32 = Color32::from_rgb(102, 111, 128); // 高级冷灰注释（不抢代码视线）
pub const SYN_IDENT: Color32 = Color32::from_rgb(218, 222, 232); // 柔和雪白

pub fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    // 优先使用静态 TrueType 等宽字体 Consolas（全版本 Windows 自带，字形基线稳定；
    // 避免 Windows 11 可变字体 CascadiaMono 在 ab_glyph 下出现基线/字重异常）
    // 稍微下移基线使数字/字母在行高内视觉居中
    let mono_tweak = egui::FontTweak {
        scale: 1.0,
        baseline_offset_factor: 0.14,
        ..Default::default()
    };
    let mono_candidates = [
        r"C:\Windows\Fonts\consola.ttf",
        r"C:\Windows\Fonts\CascadiaMono.ttf",
    ];
    let mut has_code_mono = false;
    for path in mono_candidates {
        if let Ok(bytes) = fs::read(path) {
            fonts.font_data.insert(
                "code_mono".to_owned(),
                Arc::new(FontData::from_owned(bytes).tweak(mono_tweak)),
            );
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "code_mono".to_owned());
            has_code_mono = true;
            break;
        }
    }

    // 中文字体：Proportional 直接作为主字体（自身中英文/数字基线统一）；
    // Monospace 单独注册一份带基线校准的 cjk_mono 紧跟在 code_mono 之后，
    // 消除微软雅黑(ascent=1.058)与 Consolas(ascent=0.743) 混排时汉字下沉 3~4px 的问题
    let cjk_candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\Deng.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
    ];
    for path in cjk_candidates {
        if let Ok(bytes) = fs::read(path) {
            fonts.font_data.insert(
                "cjk_ui".to_owned(),
                Arc::new(FontData::from_owned(bytes.clone())),
            );
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk_ui".to_owned());

            let cjk_mono_tweak = if path.to_ascii_lowercase().contains("msyh") {
                egui::FontTweak {
                    scale: 0.92,
                    baseline_offset_factor: -0.04,
                    ..Default::default()
                }
            } else {
                egui::FontTweak {
                    scale: 0.94,
                    baseline_offset_factor: 0.02,
                    ..Default::default()
                }
            };
            fonts.font_data.insert(
                "cjk_mono".to_owned(),
                Arc::new(FontData::from_owned(bytes).tweak(cjk_mono_tweak)),
            );
            let mono_fam = fonts.families.entry(FontFamily::Monospace).or_default();
            let insert_idx = if has_code_mono { 1 } else { 0 };
            mono_fam.insert(insert_idx.min(mono_fam.len()), "cjk_mono".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

pub fn apply_minimal_glass_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_ELEVATED;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.extreme_bg_color = BG_STAGE;
    visuals.faint_bg_color = GLASS_CARD;
    visuals.code_bg_color = Color32::TRANSPARENT;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.hyperlink_color = ACCENT_ICE;

    visuals.selection.bg_fill = rgba(56, 158, 240, 62);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_ICE);

    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_stroke = Stroke::new(1.0_f32, GLASS_BORDER_STRONG);
    visuals.menu_corner_radius = CornerRadius::same(10);
    let float_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: rgba(0, 0, 0, 115),
    };
    visuals.window_shadow = float_shadow;
    visuals.popup_shadow = float_shadow;

    // 关键：把 noninteractive.bg_stroke 设为极细 HAIRLINE，消除 egui 默认粗糙分割线！
    visuals.widgets.noninteractive.bg_fill = BG_SIDEBAR;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);

    visuals.widgets.inactive.bg_fill = GLASS_CAPSULE;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, GLASS_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

    visuals.widgets.hovered.bg_fill = GLASS_HOVER;
    visuals.widgets.hovered.weak_bg_fill = GLASS_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, GLASS_BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);

    visuals.widgets.active.bg_fill = GLASS_ACTIVE;
    visuals.widgets.active.weak_bg_fill = GLASS_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, GLASS_BORDER_STRONG);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);

    visuals.widgets.open.bg_fill = GLASS_ACTIVE;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, GLASS_BORDER_STRONG);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    visuals.widgets.open.corner_radius = CornerRadius::same(7);

    ctx.set_visuals(visuals);

    let mut style: Style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(9.0, 4.0);
    style.spacing.window_margin = Margin::same(8);
    style.spacing.scroll.bar_width = 5.0;
    style.spacing.scroll.floating = true;
    style.spacing.scroll.handle_min_length = 28.0;
    style.interaction.tooltip_delay = 0.35;
    ctx.set_style(style);

    // 禁用 egui 全局键盘缩放，由代码编辑器接管 Ctrl+滚轮 / Ctrl+0/+/- 独立缩放
    ctx.options_mut(|o| {
        o.zoom_with_keyboard = false;
    });
}

/// 绘制现代深海岩板无边框圆角主窗体：纯净冷调底色 + 顶部极克制冰青微光 + 1px 玻璃细边框
pub fn paint_window_shell(painter: &egui::Painter, rect: Rect, maximized: bool) {
    let radius = if maximized { 0 } else { 14 };
    let cr = CornerRadius::same(radius);

    // 1. 纯净深海岩板底色
    painter.rect_filled(rect, cr, BG_CHROME);

    // 2. 顶部 46px 极克制冰青磨砂微光层
    let top_glaze = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 46.0));
    painter.rect_filled(
        top_glaze,
        CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        rgba(96, 192, 255, 7),
    );

    // 3. 外窗 1px 冰银细边框 + 顶部 1px 折射高光线
    if !maximized {
        painter.rect_stroke(
            rect,
            cr,
            Stroke::new(1.0_f32, rgba(145, 204, 252, 42)),
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [
                Pos2::new(rect.left() + 18.0, rect.top() + 0.8),
                Pos2::new(rect.right() - 18.0, rect.top() + 0.8),
            ],
            Stroke::new(1.0_f32, rgba(190, 232, 255, 76)),
        );
    }
}

/// 绘制 Apple 液态玻璃悬浮胶囊（磨砂填充 + 1px 细边框 + 顶部 1px 折射高光）
pub fn paint_glass_pill(
    painter: &egui::Painter,
    rect: Rect,
    fill: Color32,
    border: Color32,
    radius: u8,
    specular: bool,
) {
    let cr = CornerRadius::same(radius);
    painter.rect(rect, cr, fill, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    if specular && rect.width() > (radius as f32) * 2.0 + 4.0 {
        let inset = (radius as f32).max(5.0);
        painter.line_segment(
            [
                Pos2::new(rect.left() + inset, rect.top() + 0.8),
                Pos2::new(rect.right() - inset, rect.top() + 0.8),
            ],
            Stroke::new(1.0_f32, GLASS_SPECULAR),
        );
    }
}
