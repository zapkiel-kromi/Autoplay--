use crate::ui::theme::{
    ACCENT_ICE, GLASS_ACTIVE, GLASS_BORDER, GLASS_HOVER, rgba, TEXT_BRIGHT, TEXT_MUTED,
    TEXT_SECONDARY,
};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Vec2};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Files,
    Blocks,
    Package,
    Device,
    Play,
    Stop,
    Save,
    Refresh,
    PlusFile,
    PlusFolder,
    Trash,
    Close,
    ChevronRight,
    ChevronDown,
    Crosshair,
    Hand,
    Camera,
    Layers,
    Terminal,
    SidebarLeft,
    PanelBottom,
    SidebarRight,
    BackArrow,
    Home,
    Recents,
    Search,
    Folder,
    FolderOpen,
    CodeFile,
    WinMinimize,
    WinMaximize,
    WinRestore,
    Book,
    Sparkles,
    History,
    Settings,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let u = s / 16.0;
    let p = |x: f32, y: f32| Pos2::new(c.x + (x - 8.0) * u, c.y + (y - 8.0) * u);
    let st = Stroke::new((1.25 * u).max(1.05), color);

    match icon {
        Icon::Files => {
            painter.line_segment([p(5.8, 2.6), p(12.2, 2.6)], st);
            painter.line_segment([p(12.2, 2.6), p(12.2, 11.2)], st);
            painter.rect_stroke(
                Rect::from_min_max(p(3.6, 4.6), p(10.4, 13.4)),
                1.6,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Blocks => {
            for r in [
                Rect::from_min_max(p(2.6, 2.6), p(6.8, 6.8)),
                Rect::from_min_max(p(9.2, 2.6), p(13.4, 6.8)),
                Rect::from_min_max(p(2.6, 9.2), p(6.8, 13.4)),
                Rect::from_min_max(p(9.2, 9.2), p(13.4, 13.4)),
            ] {
                painter.rect_stroke(r, 1.5, st, egui::StrokeKind::Middle);
            }
        }
        Icon::Package => {
            let top = p(8.0, 2.2);
            let right = p(13.2, 5.1);
            let left = p(2.8, 5.1);
            let mid = p(8.0, 8.0);
            let bot = p(8.0, 13.8);
            let br = p(13.2, 10.9);
            let bl = p(2.8, 10.9);
            painter.line_segment([top, right], st);
            painter.line_segment([right, mid], st);
            painter.line_segment([mid, left], st);
            painter.line_segment([left, top], st);
            painter.line_segment([left, bl], st);
            painter.line_segment([bl, bot], st);
            painter.line_segment([bot, br], st);
            painter.line_segment([br, right], st);
            painter.line_segment([mid, bot], st);
        }
        Icon::Device => {
            painter.rect_stroke(
                Rect::from_min_max(p(4.4, 2.0), p(11.6, 14.0)),
                2.4 * u,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(6.8, 12.1), p(9.2, 12.1)], st);
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(5.0, 3.3), p(12.6, 8.0), p(5.0, 12.7)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Stop => {
            painter.rect_filled(Rect::from_min_max(p(4.2, 4.2), p(11.8, 11.8)), 2.0, color);
        }
        Icon::Save => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.6, 2.6), p(13.4, 13.4)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(5.2, 2.6), p(10.6, 6.0)),
                0.8,
                st,
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(5.0, 9.4), p(11.0, 13.4)),
                0.8,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Refresh => {
            let r = 4.8 * u;
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let ang = -0.35 + (i as f32 / 20.0) * std::f32::consts::PI * 1.55;
                    Pos2::new(c.x + r * ang.cos(), c.y + r * ang.sin())
                })
                .collect();
            painter.add(egui::Shape::line(pts, st));
            painter.line_segment([p(12.4, 4.3), p(12.6, 7.0)], st);
            painter.line_segment([p(12.4, 4.3), p(9.8, 4.7)], st);
        }
        Icon::PlusFile => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.2, 2.6), p(11.6, 13.4)),
                1.6,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(7.4, 6.0), p(7.4, 10.2)], st);
            painter.line_segment([p(5.3, 8.1), p(9.5, 8.1)], st);
        }
        Icon::PlusFolder => {
            painter.line_segment([p(2.2, 4.2), p(6.4, 4.2)], st);
            painter.line_segment([p(6.4, 4.2), p(7.8, 5.6)], st);
            painter.line_segment([p(7.8, 5.6), p(13.8, 5.6)], st);
            painter.line_segment([p(13.8, 5.6), p(13.8, 12.6)], st);
            painter.line_segment([p(13.8, 12.6), p(2.2, 12.6)], st);
            painter.line_segment([p(2.2, 12.6), p(2.2, 4.2)], st);
            painter.line_segment([p(8.0, 7.4), p(8.0, 11.0)], st);
            painter.line_segment([p(6.2, 9.2), p(9.8, 9.2)], st);
        }
        Icon::Trash => {
            painter.line_segment([p(3.2, 4.6), p(12.8, 4.6)], st);
            painter.line_segment([p(6.2, 3.0), p(9.8, 3.0)], st);
            painter.rect_stroke(
                Rect::from_min_max(p(4.6, 4.6), p(11.4, 13.2)),
                1.5,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(6.8, 6.8), p(6.8, 11.2)], st);
            painter.line_segment([p(9.2, 6.8), p(9.2, 11.2)], st);
        }
        Icon::Close => {
            painter.line_segment([p(4.2, 4.2), p(11.8, 11.8)], st);
            painter.line_segment([p(11.8, 4.2), p(4.2, 11.8)], st);
        }
        Icon::ChevronRight => {
            painter.line_segment([p(6.2, 4.2), p(10.0, 8.0)], st);
            painter.line_segment([p(10.0, 8.0), p(6.2, 11.8)], st);
        }
        Icon::ChevronDown => {
            painter.line_segment([p(4.2, 6.2), p(8.0, 10.0)], st);
            painter.line_segment([p(8.0, 10.0), p(11.8, 6.2)], st);
        }
        Icon::Crosshair => {
            painter.circle_stroke(c, 4.4 * u, st);
            painter.line_segment([p(8.0, 2.0), p(8.0, 4.6)], st);
            painter.line_segment([p(8.0, 11.4), p(8.0, 14.0)], st);
            painter.line_segment([p(2.0, 8.0), p(4.6, 8.0)], st);
            painter.line_segment([p(11.4, 8.0), p(14.0, 8.0)], st);
        }
        Icon::Hand => {
            painter.circle_stroke(p(8.0, 6.6), 3.4 * u, st);
            painter.circle_filled(p(8.0, 6.6), 1.3 * u, color);
            painter.line_segment([p(8.0, 10.1), p(8.0, 13.8)], st);
        }
        Icon::Camera => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.2, 4.6), p(13.8, 12.6)),
                2.2,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(5.6, 4.6), p(6.5, 3.0)], st);
            painter.line_segment([p(6.5, 3.0), p(9.5, 3.0)], st);
            painter.line_segment([p(9.5, 3.0), p(10.4, 4.6)], st);
            painter.circle_stroke(p(8.0, 8.6), 2.1 * u, st);
        }
        Icon::Layers => {
            painter.line_segment([p(8.0, 2.6), p(13.6, 5.5)], st);
            painter.line_segment([p(13.6, 5.5), p(8.0, 8.4)], st);
            painter.line_segment([p(8.0, 8.4), p(2.4, 5.5)], st);
            painter.line_segment([p(2.4, 5.5), p(8.0, 2.6)], st);
            painter.line_segment([p(2.4, 8.6), p(8.0, 11.5)], st);
            painter.line_segment([p(8.0, 11.5), p(13.6, 8.6)], st);
            painter.line_segment([p(2.4, 11.4), p(8.0, 14.0)], st);
            painter.line_segment([p(8.0, 14.0), p(13.6, 11.4)], st);
        }
        Icon::Terminal => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.2, 3.0), p(13.8, 13.0)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(4.6, 6.2), p(7.0, 8.1)], st);
            painter.line_segment([p(7.0, 8.1), p(4.6, 10.0)], st);
            painter.line_segment([p(8.2, 10.0), p(11.4, 10.0)], st);
        }
        Icon::SidebarLeft => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.2, 3.0), p(13.8, 13.0)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(6.2, 3.0), p(6.2, 13.0)], st);
        }
        Icon::PanelBottom => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.2, 3.0), p(13.8, 13.0)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(2.2, 9.6), p(13.8, 9.6)], st);
        }
        Icon::SidebarRight => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.2, 3.0), p(13.8, 13.0)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(9.8, 3.0), p(9.8, 13.0)], st);
        }
        Icon::BackArrow => {
            painter.line_segment([p(12.0, 8.0), p(4.2, 8.0)], st);
            painter.line_segment([p(7.6, 4.6), p(4.2, 8.0)], st);
            painter.line_segment([p(7.6, 11.4), p(4.2, 8.0)], st);
        }
        Icon::Book => {
            // 极简翻开书本图标
            painter.line_segment([p(8.0, 4.0), p(8.0, 12.8)], st);
            painter.line_segment([p(2.4, 3.4), p(8.0, 4.4)], st);
            painter.line_segment([p(13.6, 3.4), p(8.0, 4.4)], st);
            painter.line_segment([p(2.4, 3.4), p(2.4, 12.0)], st);
            painter.line_segment([p(13.6, 3.4), p(13.6, 12.0)], st);
            painter.line_segment([p(2.4, 12.0), p(8.0, 12.8)], st);
            painter.line_segment([p(13.6, 12.0), p(8.0, 12.8)], st);
        }
        Icon::Home => {
            painter.line_segment([p(2.6, 8.0), p(8.0, 3.0)], st);
            painter.line_segment([p(8.0, 3.0), p(13.4, 8.0)], st);
            painter.line_segment([p(4.4, 6.8), p(4.4, 13.0)], st);
            painter.line_segment([p(11.6, 6.8), p(11.6, 13.0)], st);
            painter.line_segment([p(4.4, 13.0), p(11.6, 13.0)], st);
        }
        Icon::Recents => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.6, 3.6), p(12.4, 12.4)),
                2.4,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::Search => {
            painter.circle_stroke(p(7.0, 7.0), 3.8 * u, st);
            painter.line_segment([p(9.8, 9.8), p(13.2, 13.2)], st);
        }
        Icon::Folder | Icon::FolderOpen => {
            painter.line_segment([p(2.2, 4.0), p(6.4, 4.0)], st);
            painter.line_segment([p(6.4, 4.0), p(7.8, 5.5)], st);
            painter.line_segment([p(7.8, 5.5), p(13.8, 5.5)], st);
            painter.line_segment([p(13.8, 5.5), p(13.8, 12.6)], st);
            painter.line_segment([p(13.8, 12.6), p(2.2, 12.6)], st);
            painter.line_segment([p(2.2, 12.6), p(2.2, 4.0)], st);
            if matches!(icon, Icon::FolderOpen) {
                painter.line_segment([p(2.2, 7.8), p(13.8, 7.8)], st);
            }
        }
        Icon::CodeFile => {
            // 极简代码文件图标（折角文档 + 内部两道代码横线）
            painter.line_segment([p(3.6, 2.4), p(9.6, 2.4)], st);
            painter.line_segment([p(9.6, 2.4), p(12.4, 5.2)], st);
            painter.line_segment([p(12.4, 5.2), p(12.4, 13.6)], st);
            painter.line_segment([p(12.4, 13.6), p(3.6, 13.6)], st);
            painter.line_segment([p(3.6, 13.6), p(3.6, 2.4)], st);
            painter.line_segment([p(5.8, 8.2), p(10.2, 8.2)], st);
            painter.line_segment([p(5.8, 10.6), p(8.8, 10.6)], st);
        }
        Icon::WinMinimize => {
            painter.line_segment([p(3.8, 8.0), p(12.2, 8.0)], st);
        }
        Icon::WinMaximize => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.8, 3.8), p(12.2, 12.2)),
                2.0,
                st,
                egui::StrokeKind::Middle,
            );
        }
        Icon::WinRestore => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.4, 5.2), p(10.6, 12.4)),
                1.5,
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([p(5.4, 5.2), p(5.4, 3.4)], st);
            painter.line_segment([p(5.4, 3.4), p(12.6, 3.4)], st);
            painter.line_segment([p(12.6, 3.4), p(12.6, 10.6)], st);
            painter.line_segment([p(12.6, 10.6), p(10.6, 10.6)], st);
        }
        Icon::Sparkles => {
            // Zed 风格四角星芒 + 右上小星芒
            let star = vec![
                p(7.2, 2.2),
                p(8.5, 6.2),
                p(12.4, 7.5),
                p(8.5, 8.8),
                p(7.2, 12.8),
                p(5.9, 8.8),
                p(2.0, 7.5),
                p(5.9, 6.2),
            ];
            for i in 0..star.len() {
                painter.line_segment([star[i], star[(i + 1) % star.len()]], st);
            }
            // 右上小星芒
            painter.line_segment([p(12.6, 2.2), p(12.6, 4.8)], st);
            painter.line_segment([p(11.3, 3.5), p(13.9, 3.5)], st);
        }
        Icon::History => {
            // 极简时钟回溯图标
            painter.circle_stroke(p(8.0, 8.0), 5.2 * u, st);
            painter.line_segment([p(8.0, 4.8), p(8.0, 8.2)], st);
            painter.line_segment([p(8.0, 8.2), p(10.5, 9.6)], st);
        }
        Icon::Settings => {
            // 极简齿轮 / 调节图标
            painter.circle_stroke(p(8.0, 8.0), 2.3 * u, st);
            painter.circle_stroke(p(8.0, 8.0), 5.0 * u, st);
            for (x1, y1, x2, y2) in [
                (8.0, 1.8, 8.0, 3.1),
                (8.0, 12.9, 8.0, 14.2),
                (1.8, 8.0, 3.1, 8.0),
                (12.9, 8.0, 14.2, 8.0),
            ] {
                painter.line_segment([p(x1, y1), p(x2, y2)], st);
            }
        }
    }
}

/// 极简无框图标按钮：平时完全安静透明，激活态为清透冰海蓝微光
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    size: f32,
    active: bool,
    tooltip: &str,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        if active {
            ui.painter().rect(
                rect,
                CornerRadius::same(7),
                GLASS_ACTIVE,
                Stroke::new(1.0_f32, GLASS_BORDER),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(7), GLASS_HOVER);
        }
        let icon_color = if !ui.is_enabled() {
            TEXT_MUTED
        } else if active {
            ACCENT_ICE
        } else if resp.hovered() {
            TEXT_BRIGHT
        } else {
            TEXT_SECONDARY
        };
        let pad = (size - 14.0).max(4.0) * 0.5;
        paint_icon(ui.painter(), rect.shrink(pad), icon, icon_color);
    }
    resp.on_hover_text(tooltip)
}

/// 右上角精致窗口控制按钮（最小化 / 最大化 / 关闭）
pub fn window_control_button(
    ui: &mut egui::Ui,
    icon: Icon,
    is_close: bool,
    tooltip: &str,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(30.0, 26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            let fill = if is_close {
                rgba(218, 56, 62, 220)
            } else {
                GLASS_ACTIVE
            };
            ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
        }
        let fg = if resp.hovered() {
            Color32::WHITE
        } else {
            TEXT_SECONDARY
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(12.5));
        paint_icon(ui.painter(), icon_rect, icon, fg);
    }
    resp.on_hover_text(tooltip)
}

/// 左侧现代活动栏图标（激活态：冰海蓝微光胶囊 + 左侧 2.5px 品牌天青指示条）
pub fn activity_bar_button(
    ui: &mut egui::Ui,
    icon: Icon,
    active: bool,
    tooltip: &str,
) -> Response {
    let (outer, resp) = ui.allocate_exact_size(Vec2::new(46.0, 40.0), Sense::click());
    if ui.is_rect_visible(outer) {
        let pill = outer.shrink2(Vec2::new(6.5, 3.5));
        if active {
            ui.painter().rect(
                pill,
                CornerRadius::same(9),
                GLASS_ACTIVE,
                Stroke::new(1.0_f32, GLASS_BORDER),
                egui::StrokeKind::Inside,
            );
            let ind = Rect::from_min_size(
                Pos2::new(outer.left() + 0.5, outer.center().y - 9.0),
                Vec2::new(2.5, 18.0),
            );
            ui.painter()
                .rect_filled(ind, CornerRadius::same(2), ACCENT_ICE);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(pill, CornerRadius::same(9), GLASS_HOVER);
        }
        let color = if active {
            ACCENT_ICE
        } else if resp.hovered() {
            TEXT_BRIGHT
        } else {
            TEXT_SECONDARY
        };
        let icon_rect = Rect::from_center_size(pill.center(), Vec2::splat(17.5));
        paint_icon(ui.painter(), icon_rect, icon, color);
    }
    resp.on_hover_text(tooltip)
}
