//! AutoPlay 可视化界面拖拽设计器（与 Android FlatUiManager 1:1 高保真预览 · 行吸附拖拽 · 全 14 种动态 UI 控件）
//!
//! 特性：
//! 1. 按当前连接设备的真实屏幕分辨率与估算像素密度 (dp/sp) 等比绘制手机画面（支持一键竖屏/横屏切换）；
//! 2. 悬浮窗圆角、配色、标题栏、底部栏、内边距、行间距、控件 `w=-2 (WRAP_CONTENT)` / `w=-1 (weight=1)` /
//!    固定像素宽度与 Android 原生 `FlatUiManager` 保持 1:1 一致，画布内部无多余行标题条干扰；
//! 3. 完整支持全部 14 种动态 UI 控件与行吸附拖拽布局（`<Row>` 自动对齐排布）；
//! 4. 实时双向同步标准 `.ui` XML，一键插入 Lua 绑定代码。

use crate::core::runner::IdeEvent;
use crate::ui::theme::{
    ACCENT_ICE, ACCENT_LILAC, BG_SIDEBAR, BG_STAGE, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CARD, GLASS_HOVER, HAIRLINE, RUN_FILL, STATUS_AMBER,
    STATUS_GREEN, STATUS_RED, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Margin, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, Vec2,
};
use std::sync::mpsc::Sender;

// Android FlatUiManager 原生默认配色常量（1:1 同步）
const ANDROID_SURFACE_BG: Color32 = Color32::from_rgba_premultiplied(26, 30, 42, 242); // 0xF21B202C
const ANDROID_TITLE_BG: Color32 = Color32::from_rgb(0x23, 0x2A, 0x3A);
const ANDROID_BOTTOM_BG: Color32 = Color32::from_rgb(0x1F, 0x25, 0x34);
const ANDROID_BORDER: Color32 = Color32::from_rgba_premultiplied(51, 51, 51, 51); // 0x33FFFFFF
const ANDROID_ACCENT: Color32 = Color32::from_rgb(0x2F, 0x80, 0xED);
const ANDROID_BTN_BG: Color32 = Color32::from_rgb(0x2E, 0x38, 0x4D);
const ANDROID_INPUT_BG: Color32 = Color32::from_rgb(0x14, 0x18, 0x22);
const ANDROID_INPUT_STROKE: Color32 = Color32::from_rgba_premultiplied(37, 43, 52, 68); // 0x448CA0C4
const ANDROID_TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF1, 0xF5, 0xFB);
const ANDROID_TEXT_HINT: Color32 = Color32::from_rgb(0x8C, 0x97, 0xAB);
const ANDROID_LINE_DEFAULT: Color32 = Color32::from_rgba_premultiplied(41, 45, 53, 85); // 0x557B879E
const ANDROID_TAB_BG: Color32 = Color32::from_rgb(0x25, 0x2D, 0x3F);
const ANDROID_EXIT_BTN_BG: Color32 = Color32::from_rgb(0x39, 0x42, 0x56);

// ==================== 1. 控件数据模型（全 14 种动态 UI 控件） ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetKind {
    TextView,
    Button,
    EditText,
    CheckBox,
    Switch,
    RadioGroup,
    Spinner,
    SeekBar,
    ProgressBar,
    ImageView,
    Line,
    TabView,
    WebView,
    TableView,
}

impl WidgetKind {
    pub fn label(self) -> &'static str {
        match self {
            WidgetKind::TextView => "文本 TextView",
            WidgetKind::Button => "按钮 Button",
            WidgetKind::EditText => "输入框 EditText",
            WidgetKind::CheckBox => "复选框 CheckBox",
            WidgetKind::Switch => "开关 Switch",
            WidgetKind::RadioGroup => "单选组 RadioGroup",
            WidgetKind::Spinner => "下拉框 Spinner",
            WidgetKind::SeekBar => "滑块 SeekBar",
            WidgetKind::ProgressBar => "进度条 ProgressBar",
            WidgetKind::ImageView => "图片 ImageView",
            WidgetKind::Line => "分割线 Line",
            WidgetKind::TabView => "标签页 TabView",
            WidgetKind::WebView => "网页 WebView",
            WidgetKind::TableView => "表格 TableView",
        }
    }

    pub fn xml_tag(self) -> &'static str {
        match self {
            WidgetKind::TextView => "TextView",
            WidgetKind::Button => "Button",
            WidgetKind::EditText => "EditText",
            WidgetKind::CheckBox => "CheckBox",
            WidgetKind::Switch => "Switch",
            WidgetKind::RadioGroup => "RadioGroup",
            WidgetKind::Spinner => "Spinner",
            WidgetKind::SeekBar => "SeekBar",
            WidgetKind::ProgressBar => "ProgressBar",
            WidgetKind::ImageView => "ImageView",
            WidgetKind::Line => "Line",
            WidgetKind::TabView => "TabView",
            WidgetKind::WebView => "WebView",
            WidgetKind::TableView => "TableView",
        }
    }

    pub fn id_prefix(self) -> &'static str {
        match self {
            WidgetKind::TextView => "tv",
            WidgetKind::Button => "btn",
            WidgetKind::EditText => "et",
            WidgetKind::CheckBox => "cb",
            WidgetKind::Switch => "sw",
            WidgetKind::RadioGroup => "rg",
            WidgetKind::Spinner => "sp",
            WidgetKind::SeekBar => "sb",
            WidgetKind::ProgressBar => "pb",
            WidgetKind::ImageView => "img",
            WidgetKind::Line => "line",
            WidgetKind::TabView => "tab",
            WidgetKind::WebView => "web",
            WidgetKind::TableView => "tbl",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            WidgetKind::TextView => "T",
            WidgetKind::Button => "B",
            WidgetKind::EditText => "I",
            WidgetKind::CheckBox => "☑",
            WidgetKind::Switch => "ON",
            WidgetKind::RadioGroup => "◉",
            WidgetKind::Spinner => "▾",
            WidgetKind::SeekBar => "━●",
            WidgetKind::ProgressBar => "▰▱",
            WidgetKind::ImageView => "IMG",
            WidgetKind::Line => "—",
            WidgetKind::TabView => "TAB",
            WidgetKind::WebView => "WEB",
            WidgetKind::TableView => "TBL",
        }
    }

    pub fn accent(self) -> Color32 {
        match self {
            WidgetKind::TextView => Color32::from_rgb(125, 211, 252),
            WidgetKind::Button => Color32::from_rgb(56, 189, 248),
            WidgetKind::EditText => Color32::from_rgb(167, 139, 250),
            WidgetKind::CheckBox => Color32::from_rgb(52, 211, 153),
            WidgetKind::Switch => Color32::from_rgb(34, 197, 94),
            WidgetKind::RadioGroup => Color32::from_rgb(251, 191, 36),
            WidgetKind::Spinner => Color32::from_rgb(244, 114, 182),
            WidgetKind::SeekBar => Color32::from_rgb(96, 165, 250),
            WidgetKind::ProgressBar => Color32::from_rgb(45, 212, 191),
            WidgetKind::ImageView => Color32::from_rgb(251, 146, 60),
            WidgetKind::Line => Color32::from_rgb(148, 163, 184),
            WidgetKind::TabView => Color32::from_rgb(129, 140, 248),
            WidgetKind::WebView => Color32::from_rgb(56, 189, 248),
            WidgetKind::TableView => Color32::from_rgb(192, 132, 252),
        }
    }

    /// 块级控件：点击组件箱时默认独占新行
    pub fn prefers_own_row(self) -> bool {
        matches!(
            self,
            WidgetKind::Line
                | WidgetKind::SeekBar
                | WidgetKind::ProgressBar
                | WidgetKind::TabView
                | WidgetKind::WebView
                | WidgetKind::TableView
        )
    }

    pub fn from_xml_tag(tag: &str) -> Option<Self> {
        match tag.to_ascii_lowercase().as_str() {
            "textview" | "text" | "label" => Some(WidgetKind::TextView),
            "button" | "btn" => Some(WidgetKind::Button),
            "edittext" | "edit" | "input" => Some(WidgetKind::EditText),
            "checkbox" | "check" => Some(WidgetKind::CheckBox),
            "switch" | "toggle" => Some(WidgetKind::Switch),
            "radiogroup" | "radio" => Some(WidgetKind::RadioGroup),
            "spinner" | "select" | "dropdown" => Some(WidgetKind::Spinner),
            "seekbar" | "slider" => Some(WidgetKind::SeekBar),
            "progressbar" | "progress" => Some(WidgetKind::ProgressBar),
            "imageview" | "image" | "img" => Some(WidgetKind::ImageView),
            "line" | "divider" => Some(WidgetKind::Line),
            "tabview" | "tabs" => Some(WidgetKind::TabView),
            "webview" | "web" => Some(WidgetKind::WebView),
            "tableview" | "table" => Some(WidgetKind::TableView),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UiWidgetModel {
    pub kind: WidgetKind,
    pub id: String,
    pub text: String,
    pub hint: String,
    pub checked: bool,
    pub items: String,       // RadioGroup / Spinner: "选项A|选项B"
    pub select: i32,         // RadioGroup / Spinner 默认选中索引
    pub orientation: String, // RadioGroup: "horizontal" / "vertical"
    pub max_val: i32,        // SeekBar / ProgressBar 最大值
    pub progress: i32,       // SeekBar / ProgressBar 当前值
    pub src: String,         // ImageView 图片路径
    pub tabs: String,        // TabView: "基础|高级|日志"
    pub url: String,         // WebView URL
    pub headers: String,     // TableView: "ID|名称|状态"
    pub rows_data: String,   // TableView: "1,任务A,运行中;2,任务B,等待"
    pub w: String,           // 宽: "-1" 填满/均分, "-2" 自适应内容, 或像素值如 "240"
    pub h: String,           // 高: "-2" 自适应, 或像素值如 "72"
    pub bg: String,          // "#2F80ED"（留空表示使用 Android 原生默认色）
    pub text_color: String,  // "#FFFFFF"（留空表示使用 Android 原生默认色）
    pub text_size: String,   // "14"（sp）
    pub visible: i32,        // 0=显示 2=占位隐藏 8=GONE
    pub enable: bool,
}

impl UiWidgetModel {
    pub fn new_default(kind: WidgetKind, seq: usize) -> Self {
        let id = format!("{}_{}", kind.id_prefix(), seq);
        let mut m = Self {
            kind,
            id,
            text: String::new(),
            hint: String::new(),
            checked: false,
            items: String::new(),
            select: 0,
            orientation: "horizontal".to_string(),
            max_val: 100,
            progress: 50,
            src: String::new(),
            tabs: String::new(),
            url: String::new(),
            headers: String::new(),
            rows_data: String::new(),
            w: "-2".to_string(),
            h: "-2".to_string(),
            bg: String::new(),
            text_color: String::new(),
            text_size: String::new(),
            visible: 0,
            enable: true,
        };
        match kind {
            WidgetKind::TextView => {
                m.text = "提示文本".to_string();
                m.text_size = "14".to_string();
            }
            WidgetKind::Button => {
                m.text = "执行操作".to_string();
                m.bg = "#2F80ED".to_string();
                m.text_color = "#FFFFFF".to_string();
                m.w = "-1".to_string();
                m.h = "-2".to_string();
            }
            WidgetKind::EditText => {
                m.hint = "请输入内容".to_string();
                m.w = "-1".to_string();
                m.h = "-2".to_string();
            }
            WidgetKind::CheckBox => {
                m.text = "启用选项".to_string();
                m.checked = true;
            }
            WidgetKind::Switch => {
                m.text = "自动运行".to_string();
                m.checked = true;
            }
            WidgetKind::RadioGroup => {
                m.items = "标准|极速|省电".to_string();
                m.select = 0;
                m.orientation = "horizontal".to_string();
                m.w = "-2".to_string();
            }
            WidgetKind::Spinner => {
                m.items = "方案一|方案二|方案三".to_string();
                m.select = 0;
                m.w = "-1".to_string();
                m.h = "-2".to_string();
            }
            WidgetKind::SeekBar => {
                m.max_val = 100;
                m.progress = 60;
                m.w = "-1".to_string();
                m.h = "-2".to_string();
            }
            WidgetKind::ProgressBar => {
                m.max_val = 100;
                m.progress = 45;
                m.w = "-1".to_string();
                m.h = "18".to_string();
            }
            WidgetKind::ImageView => {
                m.src = "./res/logo.png".to_string();
                m.w = "120".to_string();
                m.h = "120".to_string();
            }
            WidgetKind::Line => {
                m.w = "-1".to_string();
                m.h = "2".to_string();
            }
            WidgetKind::TabView => {
                m.tabs = "基础设置|高级选项|运行日志".to_string();
                m.w = "-1".to_string();
                m.h = "180".to_string();
            }
            WidgetKind::WebView => {
                m.url = "https://www.baidu.com".to_string();
                m.w = "-1".to_string();
                m.h = "260".to_string();
            }
            WidgetKind::TableView => {
                m.headers = "ID|任务名称|状态".to_string();
                m.rows_data = "1,日常签到,已完成;2,自动挂机,运行中".to_string();
                m.w = "-1".to_string();
                m.h = "220".to_string();
            }
        }
        m
    }
}

#[derive(Debug, Clone)]
pub struct UiRowModel {
    pub gid: String,
    pub items: Vec<UiWidgetModel>,
}

#[derive(Debug, Clone)]
pub struct UiDesignDoc {
    pub id: String,
    pub title: String,
    pub w: i32, // 悬浮窗宽（px，-1 表示 94% 屏宽，-2 表示自适应）
    pub h: i32, // 悬浮窗高（px，-1 表示 88% 屏高，-2 表示按内容自适应）
    pub x: i32, // -1 表示居中
    pub y: i32, // -1 表示居中
    pub show_title: bool,
    pub show_bottom: bool,
    pub bg: String,       // 留空表示使用 Android 原生 #1B202C
    pub title_bg: String, // 留空表示使用 Android 原生 #232A3A
    pub on_close: String,
    pub on_back: String,
    // 手机屏幕预览参数
    pub screen_short: i32,
    pub screen_long: i32,
    pub landscape: bool,
    pub rows: Vec<UiRowModel>,
}

impl Default for UiDesignDoc {
    fn default() -> Self {
        let mut tv = UiWidgetModel::new_default(WidgetKind::TextView, 1);
        tv.id = "tv_status".to_string();
        tv.text = "状态：等待启动".to_string();
        tv.text_color = "#A7F3D0".to_string();
        tv.text_size = "14".to_string();

        let mut et = UiWidgetModel::new_default(WidgetKind::EditText, 2);
        et.id = "et_keyword".to_string();
        et.hint = "请输入参数内容".to_string();

        let mut sw = UiWidgetModel::new_default(WidgetKind::Switch, 3);
        sw.id = "sw_auto".to_string();
        sw.text = "自动循环".to_string();
        sw.checked = true;

        let mut cb = UiWidgetModel::new_default(WidgetKind::CheckBox, 4);
        cb.id = "cb_log".to_string();
        cb.text = "详细日志".to_string();
        cb.checked = true;

        let mut btn_start = UiWidgetModel::new_default(WidgetKind::Button, 5);
        btn_start.id = "btn_start".to_string();
        btn_start.text = "开始运行".to_string();
        btn_start.w = "-1".to_string();

        let mut btn_close = UiWidgetModel::new_default(WidgetKind::Button, 6);
        btn_close.id = "btn_close".to_string();
        btn_close.text = "关闭".to_string();
        btn_close.bg = "#394256".to_string();
        btn_close.w = "-1".to_string();

        Self {
            id: "main_ui".to_string(),
            title: "AutoPlay 控制台".to_string(),
            w: 600,
            h: -2,
            x: -1,
            y: -1,
            show_title: true,
            show_bottom: false,
            bg: String::new(),
            title_bg: String::new(),
            on_close: String::new(),
            on_back: String::new(),
            screen_short: 720,
            screen_long: 1280,
            landscape: false,
            rows: vec![
                UiRowModel { gid: String::new(), items: vec![tv] },
                UiRowModel { gid: String::new(), items: vec![et] },
                UiRowModel { gid: String::new(), items: vec![sw, cb] },
                UiRowModel { gid: String::new(), items: vec![btn_start, btn_close] },
            ],
        }
    }
}

impl UiDesignDoc {
    pub fn eff_screen_size(&self) -> (i32, i32) {
        let s = self.screen_short.clamp(320, 3000);
        let l = self.screen_long.clamp(480, 4000);
        if self.landscape {
            (l, s)
        } else {
            (s, l)
        }
    }

    /// 估算对应分辨率的 Android 屏幕逻辑密度（720p≈2.0, 1080p≈3.0, 1440p≈4.0）
    pub fn eff_density(&self) -> f32 {
        (self.screen_short.clamp(320, 3000) as f32 / 360.0).clamp(1.5, 4.0)
    }

    pub fn apply_device_res(&mut self, dev_w: i32, dev_h: i32) {
        if dev_w > 100 && dev_h > 100 {
            self.screen_short = dev_w.min(dev_h);
            self.screen_long = dev_w.max(dev_h);
            self.landscape = dev_w > dev_h;
        }
    }

    fn next_seq(&self) -> usize {
        self.rows.iter().map(|r| r.items.len()).sum::<usize>() + 1
    }

    /// 导出标准 AutoPlay `<Layout><Row>...</Row></Layout>` XML
    pub fn to_xml(&self) -> String {
        let mut out = String::with_capacity(2048);
        out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        out.push_str("<Layout");
        push_attr(&mut out, "id", if self.id.is_empty() { "main_ui" } else { &self.id });
        push_attr(&mut out, "title", &self.title);
        push_attr(&mut out, "w", &self.w.to_string());
        push_attr(&mut out, "h", &self.h.to_string());
        if self.x != -1 {
            push_attr(&mut out, "x", &self.x.to_string());
        }
        if self.y != -1 {
            push_attr(&mut out, "y", &self.y.to_string());
        }
        push_attr(&mut out, "showTitle", if self.show_title { "true" } else { "false" });
        push_attr(&mut out, "showBottom", if self.show_bottom { "true" } else { "false" });
        if !self.bg.trim().is_empty() {
            push_attr(&mut out, "bg", self.bg.trim());
        }
        if !self.title_bg.trim().is_empty() {
            push_attr(&mut out, "titleBg", self.title_bg.trim());
        }
        if !self.on_close.trim().is_empty() {
            push_attr(&mut out, "onClose", self.on_close.trim());
        }
        if !self.on_back.trim().is_empty() {
            push_attr(&mut out, "onBack", self.on_back.trim());
        }
        out.push_str(">\n");

        for row in &self.rows {
            if row.items.is_empty() && row.gid.trim().is_empty() {
                continue;
            }
            out.push_str("    <Row");
            if !row.gid.trim().is_empty() {
                push_attr(&mut out, "gid", row.gid.trim());
            }
            if row.items.is_empty() {
                out.push_str(" />\n");
                continue;
            }
            out.push_str(">\n");
            for w in &row.items {
                out.push_str("        <");
                out.push_str(w.kind.xml_tag());
                if !w.id.trim().is_empty() {
                    push_attr(&mut out, "id", w.id.trim());
                }
                match w.kind {
                    WidgetKind::TextView | WidgetKind::Button => {
                        push_attr(&mut out, "text", &w.text);
                    }
                    WidgetKind::EditText => {
                        if !w.text.is_empty() {
                            push_attr(&mut out, "text", &w.text);
                        }
                        if !w.hint.is_empty() {
                            push_attr(&mut out, "hint", &w.hint);
                        }
                    }
                    WidgetKind::CheckBox | WidgetKind::Switch => {
                        push_attr(&mut out, "text", &w.text);
                        push_attr(&mut out, "checked", if w.checked { "true" } else { "false" });
                    }
                    WidgetKind::RadioGroup => {
                        push_attr(&mut out, "items", &w.items);
                        push_attr(&mut out, "select", &w.select.to_string());
                        // 显式输出 orientation，避免 Android 默认垂直而设计器默认水平导致不一致
                        let ori = if w.orientation == "vertical" {
                            "vertical"
                        } else {
                            "horizontal"
                        };
                        push_attr(&mut out, "orientation", ori);
                    }
                    WidgetKind::Spinner => {
                        push_attr(&mut out, "items", &w.items);
                        push_attr(&mut out, "select", &w.select.to_string());
                    }
                    WidgetKind::SeekBar | WidgetKind::ProgressBar => {
                        push_attr(&mut out, "max", &w.max_val.max(1).to_string());
                        push_attr(
                            &mut out,
                            "progress",
                            &w.progress.clamp(0, w.max_val.max(1)).to_string(),
                        );
                    }
                    WidgetKind::ImageView => {
                        push_attr(&mut out, "src", &w.src);
                    }
                    WidgetKind::Line => {}
                    WidgetKind::TabView => {
                        push_attr(&mut out, "tabs", &w.tabs);
                    }
                    WidgetKind::WebView => {
                        push_attr(&mut out, "url", &w.url);
                    }
                    WidgetKind::TableView => {
                        push_attr(&mut out, "headers", &w.headers);
                        if !w.rows_data.trim().is_empty() {
                            push_attr(&mut out, "rows", w.rows_data.trim());
                        }
                    }
                }
                // 注意：xml_ui.cpp 对 EditText/SeekBar/ProgressBar/Line/WebView/TabView 默认 w=-1，其它默认 w=-2
                // 因此显式保留 w / h（只要与默认不同或为 -1）保证两端行为 100% 对齐
                let wt = w.w.trim();
                if !wt.is_empty() && wt != "-2" {
                    push_attr(&mut out, "w", wt);
                } else if wt == "-2"
                    && matches!(
                        w.kind,
                        WidgetKind::EditText
                            | WidgetKind::SeekBar
                            | WidgetKind::ProgressBar
                            | WidgetKind::Line
                            | WidgetKind::WebView
                            | WidgetKind::TabView
                    )
                {
                    push_attr(&mut out, "w", "-2");
                }
                let ht = w.h.trim();
                if !ht.is_empty() && ht != "-2" {
                    push_attr(&mut out, "h", ht);
                }
                if !w.bg.trim().is_empty() {
                    push_attr(&mut out, "bg", w.bg.trim());
                }
                if !w.text_color.trim().is_empty() {
                    push_attr(&mut out, "textColor", w.text_color.trim());
                }
                if !w.text_size.trim().is_empty() {
                    push_attr(&mut out, "textSize", w.text_size.trim());
                }
                if w.visible != 0 {
                    push_attr(&mut out, "visible", &w.visible.to_string());
                }
                if !w.enable {
                    push_attr(&mut out, "enable", "false");
                }
                out.push_str(" />\n");
            }
            out.push_str("    </Row>\n");
        }
        out.push_str("</Layout>\n");
        out
    }

    pub fn to_lua_snippet(&self, file_name: &str) -> String {
        let mut out = format!(
            "local page, err = ui.load(\"{}\")\nif not page then\n    print(\"加载界面失败:\", err)\n    return\nend\n\npage:bind({{\n",
            file_name
        );
        for row in &self.rows {
            for w in &row.items {
                if w.id.trim().is_empty() {
                    continue;
                }
                match w.kind {
                    WidgetKind::Button => {
                        out.push_str(&format!(
                            "    {} = function()\n        local data = page:getData()\n        print(\"界面数据:\", data)\n        utils.Toast(\"点击了 {}\", -1, -1, 1200)\n    end,\n",
                            w.id,
                            if w.text.is_empty() { &w.id } else { &w.text }
                        ));
                    }
                    WidgetKind::CheckBox
                    | WidgetKind::Switch
                    | WidgetKind::Spinner
                    | WidgetKind::RadioGroup
                    | WidgetKind::SeekBar
                    | WidgetKind::TabView => {
                        out.push_str(&format!(
                            "    {} = function(val)\n        print(\"{} 变更:\", val)\n    end,\n",
                            w.id, w.id
                        ));
                    }
                    _ => {}
                }
            }
        }
        out.push_str("    onClose = function()\n        print(\"窗口已关闭\")\n    end,\n");
        out.push_str("})\n\npage:show()\nsleep(100000)\n");
        out
    }

    /// 解析标准 `<Row>` XML（也兼容直接放在 `<Layout>` 下的绝对定位控件，按 y 自动归行）
    pub fn from_xml(
        src: &str,
        fallback_id: &str,
        dev_res: Option<(i32, i32)>,
    ) -> Result<Self, String> {
        let nodes = parse_simple_xml(src)?;
        let root = nodes
            .into_iter()
            .find(|n| matches!(n.tag.as_str(), "layout" | "ui" | "window" | "page"))
            .ok_or_else(|| "未找到根标签 <Layout>".to_string())?;

        let mut doc = UiDesignDoc {
            id: root
                .attr("id")
                .or_else(|| root.attr("name"))
                .unwrap_or(fallback_id)
                .to_string(),
            title: root.attr("title").unwrap_or("AutoPlay 界面").to_string(),
            w: root.attr("w").or_else(|| root.attr("width")).and_then(|s| parse_dim_opt(s)).unwrap_or(-2),
            h: root.attr("h").or_else(|| root.attr("height")).and_then(|s| parse_dim_opt(s)).unwrap_or(-2),
            x: root.attr("x").and_then(|s| s.parse().ok()).unwrap_or(-1),
            y: root.attr("y").and_then(|s| s.parse().ok()).unwrap_or(-1),
            show_title: root.attr("showtitle").map(parse_bool).unwrap_or(true),
            show_bottom: root.attr("showbottom").map(parse_bool).unwrap_or(true),
            bg: root.attr("bg").or_else(|| root.attr("background")).unwrap_or("").to_string(),
            title_bg: root.attr("titlebg").or_else(|| root.attr("titlebackground")).unwrap_or("").to_string(),
            on_close: root.attr("onclose").unwrap_or("").to_string(),
            on_back: root.attr("onback").unwrap_or("").to_string(),
            screen_short: 720,
            screen_long: 1280,
            landscape: false,
            rows: Vec::new(),
        };

        if let Some((dw, dh)) = dev_res {
            doc.apply_device_res(dw, dh);
        }

        let mut seq = 1usize;
        let mut loose_widgets: Vec<(i32, i32, UiWidgetModel)> = Vec::new();

        for ch in &root.children {
            if ch.tag == "row" || ch.tag == "linearlayout" || ch.tag == "hbox" {
                let gid = ch.attr("gid").unwrap_or("").to_string();
                let mut items = Vec::new();
                for wnode in &ch.children {
                    if let Some(wm) = parse_widget_node(wnode, seq) {
                        seq += 1;
                        items.push(wm);
                    }
                }
                doc.rows.push(UiRowModel { gid, items });
            } else if let Some(wm) = parse_widget_node(ch, seq) {
                let wx = ch.attr("x").and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
                let wy = ch
                    .attr("y")
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or((seq as i32) * 80);
                seq += 1;
                loose_widgets.push((wy, wx, wm));
            }
        }

        if !loose_widgets.is_empty() {
            loose_widgets.sort_by_key(|(y, x, _)| (*y, *x));
            let mut cur_y: Option<i32> = None;
            for (wy, _, wm) in loose_widgets {
                let same_row = cur_y.map(|cy| (wy - cy).abs() <= 28).unwrap_or(false);
                if same_row {
                    if let Some(last_row) = doc.rows.last_mut() {
                        last_row.items.push(wm);
                    }
                } else {
                    cur_y = Some(wy);
                    doc.rows.push(UiRowModel {
                        gid: String::new(),
                        items: vec![wm],
                    });
                }
            }
        }

        if doc.rows.is_empty() {
            doc.rows.push(UiRowModel {
                gid: String::new(),
                items: Vec::new(),
            });
        }
        Ok(doc)
    }
}

fn parse_dim_opt(s: &str) -> Option<i32> {
    let l = s.trim().to_ascii_lowercase();
    if l == "match_parent" || l == "match" || l == "fill" || l == "100%" {
        return Some(-1);
    }
    if l == "wrap_content" || l == "wrap" || l == "auto" {
        return Some(-2);
    }
    l.trim_end_matches("px").trim_end_matches("dp").parse::<i32>().ok()
}

fn parse_widget_node(node: &XmlNode, seq: usize) -> Option<UiWidgetModel> {
    let kind = WidgetKind::from_xml_tag(&node.tag)?;
    let mut m = UiWidgetModel::new_default(kind, seq);
    // 解析外部 XML 时，先清空默认强制样式，仅保留 XML 显式属性，确保与 Android 运行时 1:1 一致
    m.bg.clear();
    m.text_color.clear();
    m.text_size.clear();
    m.w = match kind {
        WidgetKind::EditText
        | WidgetKind::SeekBar
        | WidgetKind::ProgressBar
        | WidgetKind::Line
        | WidgetKind::WebView
        | WidgetKind::TabView => "-1".to_string(),
        _ => "-2".to_string(),
    };
    m.h = match kind {
        WidgetKind::Line => "2".to_string(),
        WidgetKind::ProgressBar => "18".to_string(),
        WidgetKind::WebView => "500".to_string(),
        _ => "-2".to_string(),
    };
    if kind == WidgetKind::RadioGroup {
        m.orientation = "vertical".to_string(); // xml_ui.cpp 未指定时默认为 vertical
    }

    if let Some(id) = node.attr("id").or_else(|| node.attr("name")) {
        m.id = id.to_string();
    }
    if let Some(t) = node.attr("text") {
        m.text = t.to_string();
    } else if !node.text_content.trim().is_empty()
        && matches!(kind, WidgetKind::TextView | WidgetKind::Button)
    {
        m.text = node.text_content.trim().to_string();
    }
    if let Some(h) = node.attr("hint") {
        m.hint = h.to_string();
    }
    if let Some(c) = node
        .attr("checked")
        .or_else(|| node.attr("sel"))
        .or_else(|| node.attr("selected"))
    {
        m.checked = parse_bool(c);
    }
    if let Some(it) = node
        .attr("items")
        .or_else(|| node.attr("options"))
        .or_else(|| node.attr("list"))
    {
        m.items = it.to_string();
    }
    if let Some(sel) = node.attr("select").or_else(|| node.attr("selected")) {
        if let Ok(v) = sel.parse() {
            m.select = v;
        }
    }
    if let Some(hflag) = node.attr("horizontal") {
        m.orientation = if parse_bool(hflag) {
            "horizontal".to_string()
        } else {
            "vertical".to_string()
        };
    } else if let Some(ori) = node.attr("orientation") {
        m.orientation = ori.to_ascii_lowercase();
    }
    if let Some(mx) = node.attr("max") {
        m.max_val = mx.parse().unwrap_or(100).max(1);
    }
    if let Some(pr) = node.attr("progress").or_else(|| node.attr("value")) {
        m.progress = pr.parse().unwrap_or(0);
    }
    if let Some(src) = node.attr("src").or_else(|| node.attr("path")) {
        m.src = src.to_string();
    }
    if let Some(tabs) = node.attr("tabs") {
        m.tabs = tabs.to_string();
    } else if kind == WidgetKind::TabView && !node.children.is_empty() {
        let titles: Vec<String> = node
            .children
            .iter()
            .filter_map(|c| c.attr("title").or_else(|| c.attr("text")).or_else(|| c.attr("id")).map(|s| s.to_string()))
            .collect();
        if !titles.is_empty() {
            m.tabs = titles.join("|");
        }
    }
    if let Some(u) = node.attr("url") {
        m.url = u.to_string();
    }
    if let Some(hd) = node.attr("headers").or_else(|| node.attr("columns")) {
        m.headers = hd.to_string();
    }
    if let Some(rd) = node.attr("rows").or_else(|| node.attr("data")) {
        m.rows_data = rd.to_string();
    }
    if let Some(w) = node.attr("w").or_else(|| node.attr("width")) {
        m.w = parse_dim_opt(w).map(|v| v.to_string()).unwrap_or_else(|| w.to_string());
    }
    if let Some(h) = node.attr("h").or_else(|| node.attr("height")) {
        m.h = parse_dim_opt(h).map(|v| v.to_string()).unwrap_or_else(|| h.to_string());
    }
    if let Some(bg) = node.attr("bg").or_else(|| node.attr("background")) {
        m.bg = bg.to_string();
    }
    if let Some(tc) = node.attr("textcolor").or_else(|| node.attr("color")) {
        if kind == WidgetKind::Line && m.bg.is_empty() {
            m.bg = tc.to_string();
        } else {
            m.text_color = tc.to_string();
        }
    }
    if let Some(ts) = node.attr("textsize").or_else(|| node.attr("size")) {
        m.text_size = ts.to_string();
    }
    if let Some(v) = node.attr("visible").or_else(|| node.attr("visibility")) {
        m.visible = v.parse().unwrap_or(0);
    }
    if let Some(en) = node.attr("enable").or_else(|| node.attr("enabled")) {
        m.enable = parse_bool(en);
    }
    Some(m)
}

fn push_attr(out: &mut String, k: &str, v: &str) {
    out.push(' ');
    out.push_str(k);
    out.push_str("=\"");
    for ch in v.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

fn parse_bool(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes")
}

// ==================== 2. 轻量容错 XML 解析器 ====================

#[derive(Debug, Clone)]
struct XmlNode {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
    text_content: String,
}

impl XmlNode {
    fn attr(&self, key_lower: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key_lower))
            .map(|(_, v)| v.as_str())
    }
}

fn unescape_xml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn parse_simple_xml(src: &str) -> Result<Vec<XmlNode>, String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut roots: Vec<XmlNode> = Vec::new();

    while i < n {
        if bytes[i] == b'<' {
            if src[i..].starts_with("<!--") {
                if let Some(end) = src[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    continue;
                }
                break;
            }
            if src[i..].starts_with("<?") {
                if let Some(end) = src[i + 2..].find("?>") {
                    i += 2 + end + 2;
                    continue;
                }
                break;
            }
            if src[i..].starts_with("</") {
                if let Some(end) = src[i + 2..].find('>') {
                    let close_tag = src[i + 2..i + 2 + end].trim().to_ascii_lowercase();
                    i += 2 + end + 1;
                    while let Some(top) = stack.pop() {
                        let matched = top.tag == close_tag;
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(top);
                        } else {
                            roots.push(top);
                        }
                        if matched {
                            break;
                        }
                    }
                    continue;
                }
                break;
            }

            i += 1;
            let tag_start = i;
            while i < n
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            let tag = src[tag_start..i].to_ascii_lowercase();
            let mut attrs = Vec::new();
            let mut self_closing = false;

            while i < n {
                while i < n && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i >= n {
                    break;
                }
                if bytes[i] == b'>' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'/' && i + 1 < n && bytes[i + 1] == b'>' {
                    self_closing = true;
                    i += 2;
                    break;
                }
                let k_start = i;
                while i < n
                    && bytes[i] != b'='
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'>'
                    && bytes[i] != b'/'
                {
                    i += 1;
                }
                let key = src[k_start..i].to_string();
                while i < n && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let mut val = String::new();
                if i < n && bytes[i] == b'=' {
                    i += 1;
                    while i < n && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < n && (bytes[i] == b'"' || bytes[i] == b'\'') {
                        let q = bytes[i];
                        i += 1;
                        let v_start = i;
                        while i < n && bytes[i] != q {
                            i += 1;
                        }
                        val = unescape_xml(&src[v_start..i]);
                        if i < n {
                            i += 1;
                        }
                    } else {
                        let v_start = i;
                        while i < n
                            && !bytes[i].is_ascii_whitespace()
                            && bytes[i] != b'>'
                            && bytes[i] != b'/'
                        {
                            i += 1;
                        }
                        val = unescape_xml(&src[v_start..i]);
                    }
                }
                if !key.is_empty() {
                    attrs.push((key, val));
                }
            }

            let node = XmlNode {
                tag,
                attrs,
                children: Vec::new(),
                text_content: String::new(),
            };
            if self_closing {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    roots.push(node);
                }
            } else {
                stack.push(node);
            }
        } else {
            let txt_start = i;
            while i < n && bytes[i] != b'<' {
                i += 1;
            }
            if let Some(top) = stack.last_mut() {
                top.text_content.push_str(&unescape_xml(&src[txt_start..i]));
            }
        }
    }

    while let Some(top) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.children.push(top);
        } else {
            roots.push(top);
        }
    }
    Ok(roots)
}

// ==================== 3. 设计器交互状态 ====================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Layout,
    Row(usize),
    Widget(usize, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragPayload {
    Palette(WidgetKind),
    Existing { row: usize, col: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropTarget {
    NewRowAt(usize),
    InRow { row: usize, col: usize },
}

pub enum UiDesignerAction {
    None,
    SyncXml { xml: String, save_disk: bool },
    InsertLuaCode(String),
}

pub struct UiDesignerState {
    pub doc: UiDesignDoc,
    pub selection: Selection,
    pub dirty: bool,
    pub parse_warning: Option<String>,
    pub show_xml_preview: bool,
    pub auto_scale: bool,
    pub manual_scale: f32,
    pub device_synced: bool,
    active_drag: Option<DragPayload>,
    drag_start_pos: Option<Pos2>,
    drag_engaged: bool,
}

impl UiDesignerState {
    pub fn from_xml_text(xml: &str, fallback_id: &str, dev_res: Option<(i32, i32)>) -> Self {
        let trimmed = xml.trim();
        let (doc, warn) = if trimmed.is_empty() {
            let mut d = UiDesignDoc::default();
            if !fallback_id.is_empty() {
                d.id = fallback_id.to_string();
            }
            if let Some((dw, dh)) = dev_res {
                d.apply_device_res(dw, dh);
            }
            (d, None)
        } else {
            match UiDesignDoc::from_xml(trimmed, fallback_id, dev_res) {
                Ok(d) => (d, None),
                Err(e) => {
                    let mut d = UiDesignDoc::default();
                    if let Some((dw, dh)) = dev_res {
                        d.apply_device_res(dw, dh);
                    }
                    (d, Some(format!("解析 XML 回退到默认模板: {}", e)))
                }
            }
        };
        Self {
            doc,
            selection: Selection::Layout,
            dirty: false,
            parse_warning: warn,
            show_xml_preview: false,
            auto_scale: true,
            manual_scale: 0.65,
            device_synced: dev_res.is_some(),
            active_drag: None,
            drag_start_pos: None,
            drag_engaged: false,
        }
    }

    pub fn sync_device_resolution_if_needed(&mut self, dev_res: Option<(i32, i32)>) {
        if !self.device_synced {
            if let Some((dw, dh)) = dev_res {
                self.doc.apply_device_res(dw, dh);
                self.device_synced = true;
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        file_name: &str,
        device_res: Option<(i32, i32)>,
        _tx: &Sender<IdeEvent>,
    ) -> UiDesignerAction {
        self.sync_device_resolution_if_needed(device_res);
        let mut action = UiDesignerAction::None;

        self.show_toolbar(ui, file_name, device_res, &mut action);

        if let Some(ref warn) = self.parse_warning {
            egui::Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 24))
                .inner_margin(Margin::symmetric(12, 4))
                .show(ui, |ui| {
                    ui.label(RichText::new(format!("提示: {}", warn)).size(11.0).color(STATUS_AMBER));
                });
        }

        // Delete 快捷删除选中控件
        if !ui.ctx().wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            if let Selection::Widget(r, c) = self.selection {
                if r < self.doc.rows.len() && c < self.doc.rows[r].items.len() {
                    self.doc.rows[r].items.remove(c);
                    if self.doc.rows[r].items.is_empty() && self.doc.rows.len() > 1 {
                        self.doc.rows.remove(r);
                    }
                    self.selection = Selection::Layout;
                    self.dirty = true;
                }
            }
        }

        let total = ui.available_rect_before_wrap();
        let left_w = 212.0_f32.min((total.width() * 0.23).max(176.0));
        let right_w = 286.0_f32.min((total.width() * 0.30).max(232.0));
        let center_w = (total.width() - left_w - right_w - 2.0).max(260.0);

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;

            // 左栏：全 14 种动态 UI 组件箱
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, total.height()),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::Frame::NONE
                        .fill(BG_SIDEBAR)
                        .inner_margin(Margin::symmetric(10, 10))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(left_w - 20.0, total.height() - 20.0));
                            self.show_palette(ui);
                        });
                },
            );

            let (sep1, _) = ui.allocate_exact_size(Vec2::new(1.0, total.height()), Sense::hover());
            ui.painter().rect_filled(sep1, 0.0, HAIRLINE);

            // 中栏：真机分辨率手机屏幕预览 + 1:1 Android 高保真行吸附画布
            ui.allocate_ui_with_layout(
                Vec2::new(center_w, total.height()),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::Frame::NONE.fill(BG_STAGE).show(ui, |ui| {
                        ui.set_min_size(Vec2::new(center_w, total.height()));
                        self.show_phone_canvas(ui);
                    });
                },
            );

            let (sep2, _) = ui.allocate_exact_size(Vec2::new(1.0, total.height()), Sense::hover());
            ui.painter().rect_filled(sep2, 0.0, HAIRLINE);

            // 右栏：属性面板
            ui.allocate_ui_with_layout(
                Vec2::new(right_w, total.height()),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::Frame::NONE
                        .fill(BG_SIDEBAR)
                        .inner_margin(Margin::symmetric(10, 10))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(right_w - 20.0, total.height() - 20.0));
                            self.show_inspector(ui);
                        });
                },
            );
        });

        // 实时 XML 预览弹窗
        if self.show_xml_preview {
            let mut open = self.show_xml_preview;
            let xml_str = self.doc.to_xml();
            egui::Window::new(format!("XML 实时预览 · {}", file_name))
                .open(&mut open)
                .default_size(Vec2::new(620.0, 440.0))
                .resizable(true)
                .show(ui.ctx(), |ui| {
                    egui::ScrollArea::both().show(ui, |ui| {
                        let mut ro = xml_str.clone();
                        ui.add(
                            egui::TextEdit::multiline(&mut ro)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .interactive(false),
                        );
                    });
                });
            self.show_xml_preview = open;
        }

        // 拖拽过程中显示跟随光标的吸附提示浮标
        if self.drag_engaged {
            if let Some(payload) = self.active_drag {
                if let Some(ptr) = ui.ctx().pointer_latest_pos() {
                    let (badge, title, accent) = match payload {
                        DragPayload::Palette(k) => (k.badge(), k.label().to_string(), k.accent()),
                        DragPayload::Existing { row, col } => {
                            if let Some(w) = self.doc.rows.get(row).and_then(|r| r.items.get(col)) {
                                (
                                    w.kind.badge(),
                                    format!("{} ({})", w.kind.xml_tag(), w.id),
                                    w.kind.accent(),
                                )
                            } else {
                                ("•", "控件".to_string(), ACCENT_ICE)
                            }
                        }
                    };
                    let fg = ui.ctx().layer_painter(egui::LayerId::new(
                        egui::Order::Tooltip,
                        egui::Id::new("ui_snap_drag_ghost"),
                    ));
                    let rect = Rect::from_min_size(ptr + Vec2::new(14.0, 12.0), Vec2::new(178.0, 30.0));
                    fg.rect_filled(rect, CornerRadius::same(7), Color32::from_rgba_unmultiplied(15, 23, 42, 235));
                    fg.rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.5_f32, accent), StrokeKind::Outside);
                    fg.text(
                        Pos2::new(rect.min.x + 10.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        format!("{}  {}", badge, title),
                        FontId::proportional(11.5),
                        TEXT_BRIGHT,
                    );
                }
            }
        }

        if self.dirty && matches!(action, UiDesignerAction::None) {
            action = UiDesignerAction::SyncXml {
                xml: self.doc.to_xml(),
                save_disk: false,
            };
        }
        action
    }

    // ---------- 顶部工具栏 ----------
    fn show_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        file_name: &str,
        device_res: Option<(i32, i32)>,
        action: &mut UiDesignerAction,
    ) {
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    let (sw, sh) = self.doc.eff_screen_size();

                    if let Some((dw, dh)) = device_res {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("📱 设备 {}×{}", dw, dh))
                                        .size(11.0)
                                        .color(STATUS_GREEN),
                                )
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .on_hover_text("同步当前已连接设备的真实屏幕分辨率")
                            .clicked()
                        {
                            self.doc.apply_device_res(dw, dh);
                            self.device_synced = true;
                        }
                    }

                    egui::ComboBox::from_id_salt("ui_designer_res_preset")
                        .width(114.0)
                        .selected_text(RichText::new(format!("{}×{}", sw, sh)).size(11.0).color(TEXT_BRIGHT))
                        .show_ui(ui, |ui| {
                            if let Some((dw, dh)) = device_res {
                                if ui
                                    .selectable_label(false, format!("当前设备 ({}×{})", dw, dh))
                                    .clicked()
                                {
                                    self.doc.apply_device_res(dw, dh);
                                }
                                ui.separator();
                            }
                            for (label, s, l) in [
                                ("720×1280 (HD)", 720, 1280),
                                ("1080×1920 (FHD)", 1080, 1920),
                                ("1080×2400 (全面屏)", 1080, 2400),
                                ("1440×3200 (2K)", 1440, 3200),
                            ] {
                                if ui
                                    .selectable_label(
                                        self.doc.screen_short == s && self.doc.screen_long == l,
                                        label,
                                    )
                                    .clicked()
                                {
                                    self.doc.screen_short = s;
                                    self.doc.screen_long = l;
                                }
                            }
                        });

                    let p_active = !self.doc.landscape;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("📱 竖屏")
                                    .size(11.0)
                                    .color(if p_active { TEXT_BRIGHT } else { TEXT_SECONDARY }),
                            )
                            .fill(if p_active { GLASS_ACTIVE } else { GLASS_CARD })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if p_active { ACCENT_ICE } else { GLASS_BORDER },
                            ))
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        self.doc.landscape = false;
                    }
                    let l_active = self.doc.landscape;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("📲 横屏")
                                    .size(11.0)
                                    .color(if l_active { TEXT_BRIGHT } else { TEXT_SECONDARY }),
                            )
                            .fill(if l_active { GLASS_ACTIVE } else { GLASS_CARD })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if l_active { ACCENT_ICE } else { GLASS_BORDER },
                            ))
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        self.doc.landscape = true;
                    }

                    ui.separator();

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(if self.auto_scale { "自适应缩放" } else { "手动缩放" })
                                    .size(11.0)
                                    .color(if self.auto_scale { ACCENT_ICE } else { TEXT_SECONDARY }),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        self.auto_scale = !self.auto_scale;
                    }
                    if !self.auto_scale {
                        ui.add(
                            egui::Slider::new(&mut self.manual_scale, 0.25..=1.2)
                                .show_value(true)
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                        );
                    }

                    ui.separator();

                    if ui
                        .add(
                            egui::Button::new(RichText::new("+ 新增行").size(11.0).color(TEXT_BRIGHT))
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        self.doc.rows.push(UiRowModel {
                            gid: String::new(),
                            items: Vec::new(),
                        });
                        self.selection = Selection::Row(self.doc.rows.len() - 1);
                        self.dirty = true;
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new("预览 XML").size(11.0).color(TEXT_PRIMARY))
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        self.show_xml_preview = !self.show_xml_preview;
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new("插入 Lua 模板").size(11.0).color(ACCENT_LILAC))
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        *action = UiDesignerAction::InsertLuaCode(self.doc.to_lua_snippet(file_name));
                    }

                    if ui
                        .add(
                            egui::Button::new(RichText::new("保存 .ui").size(11.0).color(Color32::WHITE))
                                .fill(RUN_FILL)
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .clicked()
                    {
                        self.dirty = false;
                        *action = UiDesignerAction::SyncXml {
                            xml: self.doc.to_xml(),
                            save_disk: true,
                        };
                    }
                });
            });

        let (sep, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);
    }

    // ---------- 左侧：全 14 种动态 UI 组件箱 ----------
    fn show_palette(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("组件箱（14 种控件）").size(12.0).strong().color(TEXT_BRIGHT));
        ui.label(
            RichText::new("点击添加 或 拖入手机画布自动吸附")
                .size(10.0)
                .color(TEXT_MUTED),
        );
        ui.add_space(6.0);

        let groups: &[(&str, &[WidgetKind])] = &[
            (
                "基础与表单",
                &[
                    WidgetKind::TextView,
                    WidgetKind::Button,
                    WidgetKind::EditText,
                    WidgetKind::CheckBox,
                    WidgetKind::Switch,
                    WidgetKind::RadioGroup,
                    WidgetKind::Spinner,
                ],
            ),
            ("进度与滑块", &[WidgetKind::SeekBar, WidgetKind::ProgressBar]),
            (
                "媒体与高级容器",
                &[
                    WidgetKind::ImageView,
                    WidgetKind::Line,
                    WidgetKind::TabView,
                    WidgetKind::WebView,
                    WidgetKind::TableView,
                ],
            ),
        ];

        egui::ScrollArea::vertical()
            .id_salt("ui_palette_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (gtitle, kinds) in groups {
                    ui.add_space(4.0);
                    ui.label(RichText::new(*gtitle).size(10.5).strong().color(TEXT_MUTED));
                    ui.add_space(3.0);

                    for &kind in *kinds {
                        let desired = Vec2::new(ui.available_width(), 28.0);
                        let (rect, resp) = ui.allocate_exact_size(desired, Sense::click_and_drag());
                        let hovered = resp.hovered();
                        let fill = if hovered { GLASS_HOVER } else { GLASS_CARD };
                        let border = if hovered { kind.accent() } else { GLASS_BORDER };

                        ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
                        ui.painter().rect_stroke(
                            rect,
                            CornerRadius::same(6),
                            Stroke::new(1.0_f32, border),
                            StrokeKind::Inside,
                        );

                        let badge_rect = Rect::from_min_size(
                            Pos2::new(rect.min.x + 5.0, rect.min.y + 4.0),
                            Vec2::new(30.0, 20.0),
                        );
                        let accent = kind.accent();
                        ui.painter().rect_filled(
                            badge_rect,
                            CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 36),
                        );
                        ui.painter().text(
                            badge_rect.center(),
                            Align2::CENTER_CENTER,
                            kind.badge(),
                            FontId::monospace(9.5),
                            accent,
                        );

                        ui.painter().text(
                            Pos2::new(badge_rect.max.x + 7.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            kind.label(),
                            FontId::proportional(11.2),
                            TEXT_PRIMARY,
                        );

                        if hovered {
                            ui.ctx().set_cursor_icon(CursorIcon::Grab);
                        }

                        if resp.drag_started() {
                            self.active_drag = Some(DragPayload::Palette(kind));
                            self.drag_start_pos = ui.ctx().pointer_latest_pos();
                            self.drag_engaged = true;
                        } else if resp.clicked() {
                            self.insert_widget_by_click(kind);
                        }
                        ui.add_space(3.0);
                    }
                }
            });
    }

    fn insert_widget_by_click(&mut self, kind: WidgetKind) {
        let seq = self.doc.next_seq();
        let w = UiWidgetModel::new_default(kind, seq);

        if kind.prefers_own_row() {
            let insert_at = match self.selection {
                Selection::Row(r) | Selection::Widget(r, _) => (r + 1).min(self.doc.rows.len()),
                Selection::Layout => self.doc.rows.len(),
            };
            self.doc.rows.insert(
                insert_at,
                UiRowModel {
                    gid: String::new(),
                    items: vec![w],
                },
            );
            self.selection = Selection::Widget(insert_at, 0);
        } else {
            match self.selection {
                Selection::Row(r) if r < self.doc.rows.len() => {
                    self.doc.rows[r].items.push(w);
                    let c = self.doc.rows[r].items.len() - 1;
                    self.selection = Selection::Widget(r, c);
                }
                Selection::Widget(r, c) if r < self.doc.rows.len() => {
                    let pos = (c + 1).min(self.doc.rows[r].items.len());
                    self.doc.rows[r].items.insert(pos, w);
                    self.selection = Selection::Widget(r, pos);
                }
                _ => {
                    self.doc.rows.push(UiRowModel {
                        gid: String::new(),
                        items: vec![w],
                    });
                    self.selection = Selection::Widget(self.doc.rows.len() - 1, 0);
                }
            }
        }
        self.dirty = true;
    }

    // ---------- 中央：1:1 Android 高保真真机屏幕预览 + 行吸附画布 ----------
    fn show_phone_canvas(&mut self, ui: &mut egui::Ui) {
        let stage_rect = ui.available_rect_before_wrap();
        let (screen_w, screen_h) = self.doc.eff_screen_size();
        let density = self.doc.eff_density();

        let pad = 34.0_f32;
        let avail_w = (stage_rect.width() - pad * 2.0).max(200.0);
        let avail_h = (stage_rect.height() - pad * 2.0).max(200.0);
        let scale = if self.auto_scale {
            (avail_w / screen_w as f32)
                .min(avail_h / screen_h as f32)
                .clamp(0.22, 1.0)
        } else {
            self.manual_scale.clamp(0.22, 1.2)
        };

        // 1 dp 在预览画布上的点数 = density * scale（1:1 匹配 Android FlatUiManager.dp()）
        let dp = |v: f32| -> f32 { v * density * scale };
        let px = |v: f32| -> f32 { v * scale };

        let phone_screen_w = px(screen_w as f32);
        let phone_screen_h = px(screen_h as f32);
        let bezel = 12.0_f32;

        egui::ScrollArea::both()
            .id_salt("ui_phone_stage_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let canvas_w = stage_rect.width().max(phone_screen_w + bezel * 2.0 + 72.0);
                let canvas_h = stage_rect.height().max(phone_screen_h + bezel * 2.0 + 56.0);
                let (canvas_rect, bg_resp) =
                    ui.allocate_exact_size(Vec2::new(canvas_w, canvas_h), Sense::click());

                if bg_resp.clicked() {
                    self.selection = Selection::Layout;
                }

                let screen_min = Pos2::new(
                    canvas_rect.center().x - phone_screen_w * 0.5,
                    canvas_rect.center().y - phone_screen_h * 0.5 + 4.0,
                );
                let screen_rect =
                    Rect::from_min_size(screen_min, Vec2::new(phone_screen_w, phone_screen_h));
                let outer_rect = screen_rect.expand(bezel);

                ui.painter().text(
                    Pos2::new(outer_rect.center().x, outer_rect.min.y - 12.0),
                    Align2::CENTER_CENTER,
                    format!(
                        "真机画面 {}×{} ({} · {:.1}x)  ·  缩放 {:.0}%  ·  1:1 原生预览",
                        screen_w,
                        screen_h,
                        if self.doc.landscape { "横屏" } else { "竖屏" },
                        density,
                        scale * 100.0
                    ),
                    FontId::proportional(11.0),
                    TEXT_SECONDARY,
                );

                // 手机外框 + 阴影
                ui.painter().rect_filled(
                    outer_rect.translate(Vec2::new(0.0, 6.0)),
                    CornerRadius::same(26),
                    Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                );
                ui.painter().rect_filled(
                    outer_rect,
                    CornerRadius::same(24),
                    Color32::from_rgb(18, 22, 30),
                );
                ui.painter().rect_stroke(
                    outer_rect,
                    CornerRadius::same(24),
                    Stroke::new(1.5_f32, Color32::from_rgb(56, 66, 84)),
                    StrokeKind::Inside,
                );

                // 手机屏幕背景
                ui.painter().rect_filled(
                    screen_rect,
                    CornerRadius::same(14),
                    Color32::from_rgb(14, 21, 35),
                );

                // Android 状态栏（约 24dp）
                let status_h = dp(24.0).clamp(14.0, 26.0);
                ui.painter().text(
                    Pos2::new(screen_rect.min.x + dp(10.0).max(8.0), screen_rect.min.y + status_h * 0.5),
                    Align2::LEFT_CENTER,
                    "12:00",
                    FontId::proportional(dp(11.0).clamp(8.5, 11.5)),
                    TEXT_MUTED,
                );
                ui.painter().text(
                    Pos2::new(screen_rect.max.x - dp(10.0).max(8.0), screen_rect.min.y + status_h * 0.5),
                    Align2::RIGHT_CENTER,
                    "5G  100%",
                    FontId::proportional(dp(10.5).clamp(8.0, 11.0)),
                    TEXT_MUTED,
                );

                // 底部手势条
                let home_bar = Rect::from_center_size(
                    Pos2::new(screen_rect.center().x, screen_rect.max.y - 6.0),
                    Vec2::new((phone_screen_w * 0.28).clamp(40.0, 110.0), 3.0),
                );
                ui.painter().rect_filled(
                    home_bar,
                    CornerRadius::same(2),
                    Color32::from_rgba_unmultiplied(203, 213, 225, 90),
                );

                // ===== 按 FlatUiManager.java 精确计算悬浮窗真实宽高与位置 =====
                let body_pad_h = dp(12.0);
                let body_pad_v = dp(10.0);
                let row_margin_v = dp(4.0);
                let item_gap = dp(6.0);
                let divider_h = dp(1.0).max(1.0);
                let card_radius = dp(14.0).clamp(6.0, 16.0) as u8;

                // 标题栏真实高度：10dp 上下 padding + 26dp 关闭按钮 = 46dp
                let title_h = if self.doc.show_title { dp(46.0) } else { 0.0 };
                let title_div_h = if self.doc.show_title { divider_h } else { 0.0 };
                // 底部栏真实高度：8dp top + 36dp 按钮 + 10dp bottom = 54dp
                let bottom_h = if self.doc.show_bottom { dp(54.0) } else { 0.0 };
                let bottom_div_h = if self.doc.show_bottom { divider_h } else { 0.0 };

                // 窗口宽度（精确匹配 FlatUiManager.resolveWindowWidth）
                let win_w = if self.doc.w == -1 {
                    phone_screen_w * 0.94
                } else if self.doc.w > 0 {
                    px((self.doc.w.min(screen_w)) as f32)
                } else {
                    // WRAP_CONTENT (-2): minWidth = min(270dp, 88% 屏宽)，并容纳最长行
                    let min_w = dp(270.0).min(phone_screen_w * 0.88);
                    let max_row_content = self
                        .doc
                        .rows
                        .iter()
                        .map(|r| estimate_row_intrinsic_w(r, density, scale, item_gap))
                        .fold(0.0_f32, f32::max);
                    (max_row_content + body_pad_h * 2.0).clamp(min_w, phone_screen_w * 0.94)
                };

                // 精确累加所有行的真实高度（无多余假标题条）
                let mut rows_total_h = 0.0_f32;
                for r in &self.doc.rows {
                    rows_total_h += row_margin_v * 2.0 + compute_row_height_ui(r, density, scale);
                }
                let content_total_h = body_pad_v * 2.0 + rows_total_h.max(dp(36.0));
                let max_win_h = (phone_screen_h - status_h - dp(12.0)).max(dp(100.0));

                // 窗口高度（精确匹配 FlatUiManager.resolveWindowHeight）
                let win_h = if self.doc.h == -1 {
                    (phone_screen_h * 0.88).min(max_win_h)
                } else if self.doc.h > 0 {
                    px((self.doc.h.min(screen_h)) as f32).min(max_win_h)
                } else {
                    (title_h + title_div_h + content_total_h + bottom_div_h + bottom_h)
                        .clamp(dp(80.0), max_win_h)
                };

                // 窗口坐标（x=-1/y=-1 对应 Gravity.CENTER；否则 TOP|START）
                let win_x = if self.doc.x < 0 {
                    screen_rect.center().x - win_w * 0.5
                } else {
                    (screen_rect.min.x + px(self.doc.x as f32))
                        .clamp(screen_rect.min.x, (screen_rect.max.x - win_w).max(screen_rect.min.x))
                };
                let win_y = if self.doc.y < 0 {
                    screen_rect.center().y - win_h * 0.5
                } else {
                    (screen_rect.min.y + px(self.doc.y as f32))
                        .clamp(screen_rect.min.y, (screen_rect.max.y - win_h).max(screen_rect.min.y))
                };
                let win_rect = Rect::from_min_size(Pos2::new(win_x, win_y), Vec2::new(win_w, win_h));

                // 绘制悬浮窗根卡片（1:1 Android GradientDrawable）
                let win_bg = parse_hex_color(&self.doc.bg).unwrap_or(ANDROID_SURFACE_BG);
                let title_bg = parse_hex_color(&self.doc.title_bg).unwrap_or(ANDROID_TITLE_BG);
                let win_selected = matches!(self.selection, Selection::Layout);

                ui.painter().rect_filled(
                    win_rect.translate(Vec2::new(0.0, dp(3.0))),
                    CornerRadius::same(card_radius),
                    Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                );
                ui.painter().rect_filled(win_rect, CornerRadius::same(card_radius), win_bg);
                ui.painter().rect_stroke(
                    win_rect,
                    CornerRadius::same(card_radius),
                    Stroke::new(
                        if win_selected { 2.0_f32 } else { dp(1.0).max(1.0) },
                        if win_selected { ACCENT_ICE } else { ANDROID_BORDER },
                    ),
                    StrokeKind::Outside,
                );

                // 1. 标题栏（14dp 左 / 10dp 右 / 15sp 粗体 / 26dp 关闭钮）
                let mut cursor_y = win_rect.min.y;
                if self.doc.show_title {
                    let t_rect = Rect::from_min_size(win_rect.min, Vec2::new(win_w, title_h));
                    ui.painter().rect_filled(
                        t_rect,
                        CornerRadius {
                            nw: card_radius,
                            ne: card_radius,
                            sw: 0,
                            se: 0,
                        },
                        title_bg,
                    );
                    let t_resp = ui.interact(t_rect, egui::Id::new("ui_win_title_click"), Sense::click());
                    if t_resp.clicked() {
                        self.selection = Selection::Layout;
                    }
                    ui.painter().text(
                        Pos2::new(t_rect.min.x + dp(14.0), t_rect.center().y),
                        Align2::LEFT_CENTER,
                        if self.doc.title.is_empty() { &self.doc.id } else { &self.doc.title },
                        FontId::proportional(dp(15.0).clamp(9.0, 18.0)),
                        ANDROID_TEXT_PRIMARY,
                    );
                    let c_sz = dp(26.0).clamp(13.0, 26.0);
                    let c_rect = Rect::from_min_size(
                        Pos2::new(t_rect.max.x - dp(10.0) - c_sz, t_rect.center().y - c_sz * 0.5),
                        Vec2::splat(c_sz),
                    );
                    ui.painter().rect_filled(
                        c_rect,
                        CornerRadius::same(dp(8.0).clamp(3.0, 8.0) as u8),
                        Color32::from_rgba_unmultiplied(0xFF, 0x4D, 0x4F, 0x30),
                    );
                    ui.painter().text(
                        c_rect.center(),
                        Align2::CENTER_CENTER,
                        "×",
                        FontId::proportional(dp(16.0).clamp(9.5, 16.0)),
                        Color32::from_rgb(0xFF, 0x8A, 0x8C),
                    );
                    cursor_y = t_rect.max.y;
                    ui.painter().line_segment(
                        [Pos2::new(win_rect.min.x, cursor_y), Pos2::new(win_rect.max.x, cursor_y)],
                        Stroke::new(divider_h, ANDROID_BORDER),
                    );
                    cursor_y += title_div_h;
                }

                // 2. 主体内容区（12dp 左右 / 10dp 上下，无多余行边框与标题条）
                let body_bottom = win_rect.max.y - bottom_h - bottom_div_h;
                let body_outer_rect = Rect::from_min_max(
                    Pos2::new(win_rect.min.x, cursor_y),
                    Pos2::new(win_rect.max.x, body_bottom.max(cursor_y + dp(32.0))),
                );
                let body_inner_rect = Rect::from_min_max(
                    Pos2::new(body_outer_rect.min.x + body_pad_h, body_outer_rect.min.y + body_pad_v),
                    Pos2::new(
                        (body_outer_rect.max.x - body_pad_h).max(body_outer_rect.min.x + body_pad_h + 24.0),
                        (body_outer_rect.max.y - body_pad_v).max(body_outer_rect.min.y + body_pad_v + 20.0),
                    ),
                );

                let mut row_rects: Vec<Rect> = Vec::with_capacity(self.doc.rows.len());
                let mut widget_rects: Vec<Vec<Rect>> = Vec::with_capacity(self.doc.rows.len());

                let mut child_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(body_inner_rect)
                        .layout(egui::Layout::top_down(egui::Align::LEFT)),
                );
                child_ui.set_clip_rect(body_outer_rect);

                egui::ScrollArea::vertical()
                    .id_salt("ui_win_rows_scroll")
                    .auto_shrink([false, false])
                    .show(&mut child_ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(0.0, row_margin_v * 2.0);
                        let row_avail_w = body_inner_rect.width().max(40.0);
                        let row_count = self.doc.rows.len();

                        for r_idx in 0..row_count {
                            let row_selected = matches!(self.selection, Selection::Row(r) if r == r_idx);
                            let mut cur_w_rects: Vec<Rect> = Vec::new();
                            let items_len = self.doc.rows[r_idx].items.len();

                            let row_h = compute_row_height_ui(&self.doc.rows[r_idx], density, scale);
                            let (row_rect, row_resp) =
                                ui.allocate_exact_size(Vec2::new(row_avail_w, row_h), Sense::click());

                            if row_selected {
                                ui.painter().rect_stroke(
                                    row_rect.expand(1.5),
                                    CornerRadius::same(4),
                                    Stroke::new(1.2_f32, ACCENT_ICE),
                                    StrokeKind::Outside,
                                );
                            }

                            if items_len == 0 {
                                ui.painter().rect_stroke(
                                    row_rect,
                                    CornerRadius::same(4),
                                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(148, 163, 184, 50)),
                                    StrokeKind::Inside,
                                );
                                ui.painter().text(
                                    row_rect.center(),
                                    Align2::CENTER_CENTER,
                                    "空行 · 拖入控件吸附",
                                    FontId::proportional(dp(11.0).clamp(8.5, 11.5)),
                                    TEXT_MUTED,
                                );
                                if row_resp.clicked() {
                                    self.selection = Selection::Row(r_idx);
                                }
                            } else {
                                // 按 Android LinearLayout(HORIZONTAL) 精确排布：
                                // w=-2 -> 内容自适应宽; w=-1 -> 均分剩余宽度 (weight=1); w>0 -> 固定像素宽
                                let widths = compute_android_row_widths(
                                    &self.doc.rows[r_idx].items,
                                    row_avail_w,
                                    item_gap,
                                    density,
                                    scale,
                                );
                                let mut cur_x = row_rect.min.x;
                                let mut clicked_widget = false;

                                for c_idx in 0..items_len {
                                    let w_model = &self.doc.rows[r_idx].items[c_idx];
                                    let item_w = widths[c_idx];
                                    let item_h = compute_widget_height_ui(w_model, density, scale);
                                    // Android row.setGravity(Gravity.CENTER_VERTICAL)
                                    let item_y = row_rect.center().y - item_h * 0.5;
                                    let w_rect = Rect::from_min_size(
                                        Pos2::new(cur_x, item_y),
                                        Vec2::new(item_w, item_h),
                                    );
                                    cur_x += item_w + item_gap;

                                    let is_sel = matches!(
                                        self.selection,
                                        Selection::Widget(sr, sc) if sr == r_idx && sc == c_idx
                                    );
                                    let is_dragging_self = self.drag_engaged
                                        && matches!(
                                            self.active_drag,
                                            Some(DragPayload::Existing { row, col })
                                                if row == r_idx && col == c_idx
                                        );

                                    let w_resp = ui.interact(
                                        w_rect,
                                        egui::Id::new(("ui_w", r_idx, c_idx)),
                                        Sense::click_and_drag(),
                                    );
                                    draw_android_widget_preview(
                                        ui.painter(),
                                        w_rect,
                                        w_model,
                                        density,
                                        scale,
                                        is_sel,
                                        is_dragging_self,
                                    );
                                    cur_w_rects.push(w_rect);

                                    if w_resp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::Grab);
                                    }
                                    if w_resp.clicked() {
                                        self.selection = Selection::Widget(r_idx, c_idx);
                                        clicked_widget = true;
                                    }
                                    if w_resp.drag_started() {
                                        self.selection = Selection::Widget(r_idx, c_idx);
                                        self.active_drag = Some(DragPayload::Existing {
                                            row: r_idx,
                                            col: c_idx,
                                        });
                                        self.drag_start_pos = ui.ctx().pointer_latest_pos();
                                        self.drag_engaged = false;
                                    }
                                }
                                if !clicked_widget && row_resp.clicked() {
                                    self.selection = Selection::Row(r_idx);
                                }
                            }

                            row_rects.push(row_rect);
                            widget_rects.push(cur_w_rects);
                        }
                    });

                // 3. 底部默认控制栏（退出 / 继续 — 1:1 Android FlatUiManager）
                if self.doc.show_bottom {
                    let div_y = body_bottom;
                    ui.painter().line_segment(
                        [Pos2::new(win_rect.min.x, div_y), Pos2::new(win_rect.max.x, div_y)],
                        Stroke::new(divider_h, ANDROID_BORDER),
                    );
                    let b_rect = Rect::from_min_size(
                        Pos2::new(win_rect.min.x, div_y + bottom_div_h),
                        Vec2::new(win_w, bottom_h),
                    );
                    ui.painter().rect_filled(
                        b_rect,
                        CornerRadius {
                            nw: 0,
                            ne: 0,
                            sw: card_radius,
                            se: card_radius,
                        },
                        ANDROID_BOTTOM_BG,
                    );
                    let bpad_h = dp(12.0);
                    let bgap = dp(8.0);
                    let bw = ((win_w - bpad_h * 2.0 - bgap) * 0.5).max(20.0);
                    let bh = dp(36.0).min(bottom_h - dp(8.0)).max(14.0);
                    let by = b_rect.min.y + dp(8.0);
                    let br = dp(8.0).clamp(3.0, 8.0) as u8;
                    let r1 = Rect::from_min_size(Pos2::new(b_rect.min.x + bpad_h, by), Vec2::new(bw, bh));
                    let r2 = Rect::from_min_size(Pos2::new(r1.max.x + bgap, by), Vec2::new(bw, bh));
                    let bfs = dp(13.5).clamp(8.5, 14.0);
                    ui.painter().rect_filled(r1, CornerRadius::same(br), ANDROID_EXIT_BTN_BG);
                    ui.painter().text(r1.center(), Align2::CENTER_CENTER, "退出", FontId::proportional(bfs), ANDROID_TEXT_PRIMARY);
                    ui.painter().rect_filled(r2, CornerRadius::same(br), ANDROID_ACCENT);
                    ui.painter().text(r2.center(), Align2::CENTER_CENTER, "继续", FontId::proportional(bfs), Color32::WHITE);
                }

                // ===== 手机外侧微标：行快捷选中标号（不占用手机内部一像素！） =====
                for (r_idx, rr) in row_rects.iter().enumerate() {
                    if rr.center().y < body_outer_rect.min.y || rr.center().y > body_outer_rect.max.y {
                        continue;
                    }
                    let is_r_active = matches!(
                        self.selection,
                        Selection::Row(r) | Selection::Widget(r, _) if r == r_idx
                    );
                    let tag_rect = Rect::from_center_size(
                        Pos2::new(outer_rect.min.x - 16.0, rr.center().y),
                        Vec2::new(22.0, 16.0),
                    );
                    let tresp = ui.interact(tag_rect, egui::Id::new(("ui_row_gutter", r_idx)), Sense::click());
                    ui.painter().rect_filled(
                        tag_rect,
                        CornerRadius::same(4),
                        if is_r_active {
                            Color32::from_rgba_unmultiplied(56, 189, 248, 45)
                        } else {
                            Color32::from_rgba_unmultiplied(30, 41, 59, 170)
                        },
                    );
                    ui.painter().text(
                        tag_rect.center(),
                        Align2::CENTER_CENTER,
                        format!("R{}", r_idx + 1),
                        FontId::monospace(9.0),
                        if is_r_active { ACCENT_ICE } else { TEXT_MUTED },
                    );
                    if tresp.clicked() {
                        self.selection = Selection::Row(r_idx);
                    }
                }

                // ===== 处理拖拽吸附反馈与释放落点 =====
                if let Some(payload) = self.active_drag {
                    let ptr = ui.ctx().pointer_latest_pos();
                    let still_down = ui.ctx().input(|i| i.pointer.primary_down());

                    if !self.drag_engaged {
                        if let (Some(st), Some(cur)) = (self.drag_start_pos, ptr) {
                            if st.distance(cur) > 5.0 {
                                self.drag_engaged = true;
                            }
                        }
                    }

                    let drop_target = if self.drag_engaged {
                        ptr.and_then(|p| {
                            if win_rect.expand(40.0).contains(p) {
                                Some(compute_snap_drop_target(p, &row_rects, &widget_rects))
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    };

                    if let Some(dt) = drop_target {
                        let overlay = ui.ctx().layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("ui_snap_guide_overlay"),
                        ));
                        match dt {
                            DropTarget::NewRowAt(idx) => {
                                let y = if row_rects.is_empty() {
                                    body_inner_rect.min.y + 8.0
                                } else if idx == 0 {
                                    row_rects[0].min.y - 2.0
                                } else if idx >= row_rects.len() {
                                    row_rects[row_rects.len() - 1].max.y + 2.0
                                } else {
                                    (row_rects[idx - 1].max.y + row_rects[idx].min.y) * 0.5
                                };
                                let x0 = body_inner_rect.min.x;
                                let x1 = body_inner_rect.max.x;
                                overlay.line_segment(
                                    [Pos2::new(x0, y), Pos2::new(x1, y)],
                                    Stroke::new(2.5_f32, ACCENT_ICE),
                                );
                                overlay.circle_filled(Pos2::new(x0, y), 3.5, ACCENT_ICE);
                                overlay.circle_filled(Pos2::new(x1, y), 3.5, ACCENT_ICE);
                                let pill = Rect::from_center_size(
                                    Pos2::new((x0 + x1) * 0.5, y - 10.0),
                                    Vec2::new(82.0, 16.0),
                                );
                                overlay.rect_filled(pill, CornerRadius::same(4), ACCENT_ICE);
                                overlay.text(
                                    pill.center(),
                                    Align2::CENTER_CENTER,
                                    "吸附 · 插入新行",
                                    FontId::proportional(9.5),
                                    Color32::from_rgb(10, 16, 28),
                                );
                            }
                            DropTarget::InRow { row, col } => {
                                if let Some(rr) = row_rects.get(row) {
                                    let wlist = &widget_rects[row];
                                    let x = if wlist.is_empty() {
                                        rr.min.x + 4.0
                                    } else if col == 0 {
                                        wlist[0].min.x - 2.0
                                    } else if col >= wlist.len() {
                                        wlist[wlist.len() - 1].max.x + 2.0
                                    } else {
                                        (wlist[col - 1].max.x + wlist[col].min.x) * 0.5
                                    };
                                    overlay.line_segment(
                                        [Pos2::new(x, rr.min.y), Pos2::new(x, rr.max.y)],
                                        Stroke::new(2.5_f32, STATUS_GREEN),
                                    );
                                    overlay.circle_filled(Pos2::new(x, rr.min.y), 3.5, STATUS_GREEN);
                                    overlay.circle_filled(Pos2::new(x, rr.max.y), 3.5, STATUS_GREEN);
                                }
                            }
                        }
                    }

                    if !still_down {
                        if let Some(dt) = drop_target {
                            self.apply_drop(payload, dt);
                        }
                        self.active_drag = None;
                        self.drag_start_pos = None;
                        self.drag_engaged = false;
                    }
                }
            });
    }

    fn apply_drop(&mut self, payload: DragPayload, target: DropTarget) {
        match payload {
            DragPayload::Palette(kind) => {
                let seq = self.doc.next_seq();
                let w = UiWidgetModel::new_default(kind, seq);
                match target {
                    DropTarget::NewRowAt(r_ins) => {
                        let idx = r_ins.min(self.doc.rows.len());
                        self.doc.rows.insert(
                            idx,
                            UiRowModel {
                                gid: String::new(),
                                items: vec![w],
                            },
                        );
                        self.selection = Selection::Widget(idx, 0);
                    }
                    DropTarget::InRow { row, col } => {
                        if row < self.doc.rows.len() {
                            let c = col.min(self.doc.rows[row].items.len());
                            self.doc.rows[row].items.insert(c, w);
                            self.selection = Selection::Widget(row, c);
                        }
                    }
                }
                self.dirty = true;
            }
            DragPayload::Existing { row: src_r, col: src_c } => {
                if src_r >= self.doc.rows.len() || src_c >= self.doc.rows[src_r].items.len() {
                    return;
                }
                if let DropTarget::InRow { row: dst_r, col: dst_c } = target {
                    if dst_r == src_r && (dst_c == src_c || dst_c == src_c + 1) {
                        return;
                    }
                }
                let item = self.doc.rows[src_r].items.remove(src_c);
                let src_became_empty = self.doc.rows[src_r].items.is_empty();

                match target {
                    DropTarget::NewRowAt(mut dst_r) => {
                        if src_became_empty && self.doc.rows.len() > 1 {
                            self.doc.rows.remove(src_r);
                            if dst_r > src_r {
                                dst_r -= 1;
                            }
                        }
                        let idx = dst_r.min(self.doc.rows.len());
                        self.doc.rows.insert(
                            idx,
                            UiRowModel {
                                gid: String::new(),
                                items: vec![item],
                            },
                        );
                        self.selection = Selection::Widget(idx, 0);
                    }
                    DropTarget::InRow { row: mut dst_r, col: mut dst_c } => {
                        if dst_r == src_r && dst_c > src_c {
                            dst_c -= 1;
                        }
                        if src_became_empty && dst_r != src_r && self.doc.rows.len() > 1 {
                            self.doc.rows.remove(src_r);
                            if dst_r > src_r {
                                dst_r -= 1;
                            }
                        }
                        if dst_r < self.doc.rows.len() {
                            let c = dst_c.min(self.doc.rows[dst_r].items.len());
                            self.doc.rows[dst_r].items.insert(c, item);
                            self.selection = Selection::Widget(dst_r, c);
                        }
                    }
                }
                self.dirty = true;
            }
        }
    }

    // ---------- 右侧：属性检查器 ----------
    fn show_inspector(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("属性设置").size(12.0).strong().color(TEXT_BRIGHT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !matches!(self.selection, Selection::Layout)
                    && ui
                        .add(
                            egui::Button::new(RichText::new("窗口属性").size(10.5).color(ACCENT_ICE))
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                {
                    self.selection = Selection::Layout;
                }
            });
        });
        ui.add_space(6.0);

        egui::ScrollArea::vertical()
            .id_salt("ui_inspector_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| match self.selection {
                Selection::Layout => self.show_layout_inspector(ui),
                Selection::Row(r_idx) => self.show_row_inspector(ui, r_idx),
                Selection::Widget(r_idx, c_idx) => self.show_widget_inspector(ui, r_idx, c_idx),
            });
    }

    fn show_layout_inspector(&mut self, ui: &mut egui::Ui) {
        section_header(ui, "悬浮窗属性 (<Layout>)");
        let mut ch = false;
        ch |= prop_text(ui, "布局 ID", &mut self.doc.id);
        ch |= prop_text(ui, "标题文字", &mut self.doc.title);

        ui.horizontal(|ui| {
            ui.label(RichText::new("窗口宽 w").size(11.0).color(TEXT_SECONDARY));
            ch |= ui
                .add(egui::DragValue::new(&mut self.doc.w).range(-2..=3000).speed(4))
                .changed();
            ui.label(RichText::new("高 h").size(11.0).color(TEXT_SECONDARY));
            ch |= ui
                .add(egui::DragValue::new(&mut self.doc.h).range(-2..=3000).speed(4))
                .changed();
        });
        ui.label(
            RichText::new("提示：w=-1 占 94% 屏宽，w=-2/h=-2 自适应内容")
                .size(9.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.label(RichText::new("位置 x").size(11.0).color(TEXT_SECONDARY));
            ch |= ui
                .add(egui::DragValue::new(&mut self.doc.x).range(-1..=3000).speed(4))
                .changed();
            ui.label(RichText::new("y").size(11.0).color(TEXT_SECONDARY));
            ch |= ui
                .add(egui::DragValue::new(&mut self.doc.y).range(-1..=3000).speed(4))
                .changed();
        });
        ui.label(
            RichText::new("提示：x=-1, y=-1 表示在手机屏幕自动居中")
                .size(9.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(6.0);

        ch |= ui.checkbox(&mut self.doc.show_title, "显示顶部标题栏").changed();
        ch |= ui.checkbox(&mut self.doc.show_bottom, "显示底部「退出 / 继续」栏").changed();
        ui.add_space(4.0);

        ch |= prop_color(ui, "窗口背景色 (空=默认 #1B202C)", &mut self.doc.bg);
        ch |= prop_color(ui, "标题栏色 (空=默认 #232A3A)", &mut self.doc.title_bg);
        ch |= prop_text(ui, "关闭回调 onClose", &mut self.doc.on_close);
        ch |= prop_text(ui, "返回回调 onBack", &mut self.doc.on_back);

        ui.add_space(10.0);
        section_header(ui, "预览手机分辨率");
        ui.horizontal(|ui| {
            ui.label(RichText::new("短边").size(11.0).color(TEXT_SECONDARY));
            ui.add(egui::DragValue::new(&mut self.doc.screen_short).range(360..=2400).speed(8));
            ui.label(RichText::new("长边").size(11.0).color(TEXT_SECONDARY));
            ui.add(egui::DragValue::new(&mut self.doc.screen_long).range(640..=3840).speed(8));
        });

        if ch {
            self.dirty = true;
        }
    }

    fn show_row_inspector(&mut self, ui: &mut egui::Ui, r_idx: usize) {
        if r_idx >= self.doc.rows.len() {
            self.selection = Selection::Layout;
            return;
        }
        let row_cnt = self.doc.rows.len();
        section_header(ui, &format!("第 {} 行属性 (<Row>)", r_idx + 1));

        ui.horizontal(|ui| {
            if r_idx > 0 && ui.small_button("↑ 上移整行").clicked() {
                self.doc.rows.swap(r_idx, r_idx - 1);
                self.selection = Selection::Row(r_idx - 1);
                self.dirty = true;
                return;
            }
            if r_idx + 1 < row_cnt && ui.small_button("↓ 下移整行").clicked() {
                self.doc.rows.swap(r_idx, r_idx + 1);
                self.selection = Selection::Row(r_idx + 1);
                self.dirty = true;
                return;
            }
            if row_cnt > 1
                && ui
                    .add(
                        egui::Button::new(RichText::new("删除整行").size(10.5).color(STATUS_RED))
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, STATUS_RED))
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .clicked()
            {
                self.doc.rows.remove(r_idx);
                self.selection = Selection::Layout;
                self.dirty = true;
                return;
            }
        });
        ui.add_space(6.0);

        if r_idx >= self.doc.rows.len() {
            return;
        }
        if prop_text(ui, "分组 ID (gid)", &mut self.doc.rows[r_idx].gid) {
            self.dirty = true;
        }
        ui.label(
            RichText::new("填 gid 后可用 page:setRowVisibleByGid(gid, 8) 整行隐藏")
                .size(9.5)
                .color(TEXT_MUTED),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!("本行包含 {} 个控件", self.doc.rows[r_idx].items.len()))
                .size(11.0)
                .color(TEXT_SECONDARY),
        );
    }

    fn show_widget_inspector(&mut self, ui: &mut egui::Ui, r_idx: usize, c_idx: usize) {
        if r_idx >= self.doc.rows.len() || c_idx >= self.doc.rows[r_idx].items.len() {
            self.selection = Selection::Layout;
            return;
        }
        let kind = self.doc.rows[r_idx].items[c_idx].kind;
        let row_len = self.doc.rows[r_idx].items.len();
        let row_cnt = self.doc.rows.len();

        section_header(ui, &format!("控件属性 · {}", kind.label()));

        let mut act_left = false;
        let mut act_right = false;
        let mut act_split = false;
        let mut act_row_up = false;
        let mut act_row_down = false;
        let mut act_dup = false;
        let mut act_del = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if c_idx > 0 && ui.small_button("← 左移").clicked() {
                act_left = true;
            }
            if c_idx + 1 < row_len && ui.small_button("→ 右移").clicked() {
                act_right = true;
            }
            if row_len > 1 && ui.small_button("移至新行").clicked() {
                act_split = true;
            }
            if r_idx > 0 && ui.small_button("行↑").clicked() {
                act_row_up = true;
            }
            if r_idx + 1 < row_cnt && ui.small_button("行↓").clicked() {
                act_row_down = true;
            }
            if ui.small_button("复制").clicked() {
                act_dup = true;
            }
            if ui
                .add(
                    egui::Button::new(RichText::new("删除").size(10.5).color(STATUS_RED))
                        .fill(GLASS_CARD)
                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                        .corner_radius(CornerRadius::same(4)),
                )
                .clicked()
            {
                act_del = true;
            }
        });
        ui.add_space(6.0);

        if act_left {
            self.doc.rows[r_idx].items.swap(c_idx, c_idx - 1);
            self.selection = Selection::Widget(r_idx, c_idx - 1);
            self.dirty = true;
            return;
        }
        if act_right {
            self.doc.rows[r_idx].items.swap(c_idx, c_idx + 1);
            self.selection = Selection::Widget(r_idx, c_idx + 1);
            self.dirty = true;
            return;
        }
        if act_split {
            let item = self.doc.rows[r_idx].items.remove(c_idx);
            self.doc.rows.insert(
                r_idx + 1,
                UiRowModel {
                    gid: String::new(),
                    items: vec![item],
                },
            );
            self.selection = Selection::Widget(r_idx + 1, 0);
            self.dirty = true;
            return;
        }
        if act_row_up {
            self.doc.rows.swap(r_idx, r_idx - 1);
            self.selection = Selection::Widget(r_idx - 1, c_idx);
            self.dirty = true;
            return;
        }
        if act_row_down {
            self.doc.rows.swap(r_idx, r_idx + 1);
            self.selection = Selection::Widget(r_idx + 1, c_idx);
            self.dirty = true;
            return;
        }
        if act_dup {
            let mut copy = self.doc.rows[r_idx].items[c_idx].clone();
            copy.id = format!("{}_{}", copy.kind.id_prefix(), self.doc.next_seq());
            self.doc.rows[r_idx].items.insert(c_idx + 1, copy);
            self.selection = Selection::Widget(r_idx, c_idx + 1);
            self.dirty = true;
            return;
        }
        if act_del {
            self.doc.rows[r_idx].items.remove(c_idx);
            if self.doc.rows[r_idx].items.is_empty() && self.doc.rows.len() > 1 {
                self.doc.rows.remove(r_idx);
            }
            self.selection = Selection::Layout;
            self.dirty = true;
            return;
        }

        let w = &mut self.doc.rows[r_idx].items[c_idx];
        let mut ch = false;
        ch |= prop_text(ui, "控件 ID", &mut w.id);

        match kind {
            WidgetKind::TextView | WidgetKind::Button => {
                ch |= prop_text(ui, "显示文字", &mut w.text);
            }
            WidgetKind::EditText => {
                ch |= prop_text(ui, "默认文本", &mut w.text);
                ch |= prop_text(ui, "占位提示 hint", &mut w.hint);
            }
            WidgetKind::CheckBox | WidgetKind::Switch => {
                ch |= prop_text(ui, "标签文字", &mut w.text);
                ch |= ui.checkbox(&mut w.checked, "默认选中 / 开启").changed();
            }
            WidgetKind::RadioGroup => {
                ch |= prop_text(ui, "选项列表 (|分隔)", &mut w.items);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("默认选中索引").size(11.0).color(TEXT_SECONDARY));
                    ch |= ui.add(egui::DragValue::new(&mut w.select).range(0..=30)).changed();
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("排列方向").size(11.0).color(TEXT_SECONDARY));
                    if ui.selectable_label(w.orientation != "vertical", "横向").clicked() {
                        w.orientation = "horizontal".to_string();
                        ch = true;
                    }
                    if ui.selectable_label(w.orientation == "vertical", "纵向").clicked() {
                        w.orientation = "vertical".to_string();
                        ch = true;
                    }
                });
            }
            WidgetKind::Spinner => {
                ch |= prop_text(ui, "下拉项 (|分隔)", &mut w.items);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("默认选中索引").size(11.0).color(TEXT_SECONDARY));
                    ch |= ui.add(egui::DragValue::new(&mut w.select).range(0..=50)).changed();
                });
            }
            WidgetKind::SeekBar | WidgetKind::ProgressBar => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("最大值 max").size(11.0).color(TEXT_SECONDARY));
                    ch |= ui.add(egui::DragValue::new(&mut w.max_val).range(1..=10000)).changed();
                });
                let max_v = w.max_val.max(1);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("当前进度").size(11.0).color(TEXT_SECONDARY));
                    ch |= ui.add(egui::Slider::new(&mut w.progress, 0..=max_v)).changed();
                });
            }
            WidgetKind::ImageView => {
                ch |= prop_text(ui, "图片路径 src", &mut w.src);
            }
            WidgetKind::Line => {}
            WidgetKind::TabView => {
                ch |= prop_text(ui, "标签页 (|分隔)", &mut w.tabs);
            }
            WidgetKind::WebView => {
                ch |= prop_text(ui, "网页地址 url", &mut w.url);
            }
            WidgetKind::TableView => {
                ch |= prop_text(ui, "表头 (|分隔)", &mut w.headers);
                ch |= prop_text(ui, "示例行 (;分行 ,分列)", &mut w.rows_data);
            }
        }

        ui.add_space(6.0);
        section_header(ui, "尺寸与外观");
        // 快捷宽模式切换（自适应 / 填满均分 / 固定像素）
        ui.horizontal(|ui| {
            ui.label(RichText::new("宽模式").size(10.5).color(TEXT_SECONDARY));
            if ui.selectable_label(w.w.trim() == "-2", "自适应").clicked() {
                w.w = "-2".to_string();
                ch = true;
            }
            if ui.selectable_label(w.w.trim() == "-1", "填满/均分").clicked() {
                w.w = "-1".to_string();
                ch = true;
            }
        });
        ch |= prop_text(ui, "宽 w (-1填满 / -2自适应 / 像素)", &mut w.w);
        ch |= prop_text(ui, "高 h (-2自适应 / 像素)", &mut w.h);
        ch |= prop_color(ui, "背景色 bg", &mut w.bg);
        if !matches!(
            kind,
            WidgetKind::Line
                | WidgetKind::ImageView
                | WidgetKind::SeekBar
                | WidgetKind::ProgressBar
                | WidgetKind::WebView
        ) {
            ch |= prop_color(ui, "文字颜色", &mut w.text_color);
            ch |= prop_text(ui, "字号 sp (默认 14)", &mut w.text_size);
        }
        ch |= ui.checkbox(&mut w.enable, "启用交互 (enable)").changed();
        ui.horizontal(|ui| {
            ui.label(RichText::new("显隐").size(11.0).color(TEXT_SECONDARY));
            for (val, lbl) in [(0, "显示"), (2, "占位隐"), (8, "GONE")] {
                if ui.selectable_label(w.visible == val, lbl).clicked() {
                    w.visible = val;
                    ch = true;
                }
            }
        });

        if ch {
            self.dirty = true;
        }
    }
}

// ==================== 4. 1:1 Android 尺寸估算、吸附算法与控件渲染 ====================

fn compute_snap_drop_target(
    ptr: Pos2,
    row_rects: &[Rect],
    widget_rects: &[Vec<Rect>],
) -> DropTarget {
    if row_rects.is_empty() {
        return DropTarget::NewRowAt(0);
    }
    if ptr.y < row_rects[0].min.y + 4.0 {
        return DropTarget::NewRowAt(0);
    }
    for (r_idx, rr) in row_rects.iter().enumerate() {
        let edge_zone = (rr.height() * 0.22).clamp(5.0, 10.0);
        if ptr.y < rr.min.y + edge_zone {
            return DropTarget::NewRowAt(r_idx);
        }
        if ptr.y <= rr.max.y - edge_zone {
            let wlist = &widget_rects[r_idx];
            if wlist.is_empty() {
                return DropTarget::InRow { row: r_idx, col: 0 };
            }
            for (c_idx, wr) in wlist.iter().enumerate() {
                if ptr.x < wr.center().x {
                    return DropTarget::InRow { row: r_idx, col: c_idx };
                }
            }
            return DropTarget::InRow {
                row: r_idx,
                col: wlist.len(),
            };
        }
        if ptr.y <= rr.max.y + 5.0 {
            return DropTarget::NewRowAt(r_idx + 1);
        }
    }
    DropTarget::NewRowAt(row_rects.len())
}

fn estimate_text_width_dp(text: &str, sp: f32) -> f32 {
    let mut w = 0.0_f32;
    for ch in text.chars() {
        if ch.is_ascii() {
            w += sp * 0.58;
        } else {
            w += sp * 1.02;
        }
    }
    w
}

/// 估算 Android `WRAP_CONTENT (-2)` 控件的真实自然宽度（预览画布坐标）
fn estimate_widget_intrinsic_w_ui(w: &UiWidgetModel, density: f32, scale: f32) -> f32 {
    let dp = |v: f32| v * density * scale;
    let sp = w.text_size.trim().parse::<f32>().unwrap_or(14.0).clamp(9.0, 32.0);
    let wd = match w.kind {
        WidgetKind::TextView => {
            let t = if w.text.is_empty() { "TextView" } else { &w.text };
            estimate_text_width_dp(t, sp) + 10.0
        }
        WidgetKind::Button => {
            let t = if w.text.is_empty() { "Button" } else { &w.text };
            (estimate_text_width_dp(t, sp.min(13.5)) + 26.0).max(56.0)
        }
        WidgetKind::EditText => {
            let t = if !w.text.is_empty() {
                w.text.as_str()
            } else if !w.hint.is_empty() {
                w.hint.as_str()
            } else {
                "输入内容"
            };
            (estimate_text_width_dp(t, sp) + 24.0).max(120.0)
        }
        WidgetKind::CheckBox => estimate_text_width_dp(&w.text, sp) + 34.0,
        WidgetKind::Switch => estimate_text_width_dp(&w.text, sp) + 56.0,
        WidgetKind::RadioGroup => {
            let opts: Vec<&str> = w.items.split('|').filter(|s| !s.trim().is_empty()).collect();
            let list = if opts.is_empty() { vec!["选项A", "选项B"] } else { opts };
            if w.orientation == "vertical" {
                list.iter()
                    .map(|o| estimate_text_width_dp(o, sp) + 34.0)
                    .fold(80.0_f32, f32::max)
            } else {
                list.iter()
                    .map(|o| estimate_text_width_dp(o, sp) + 36.0)
                    .sum::<f32>()
            }
        }
        WidgetKind::Spinner => {
            let opts: Vec<&str> = w.items.split('|').filter(|s| !s.trim().is_empty()).collect();
            let longest = opts
                .iter()
                .map(|o| estimate_text_width_dp(o, sp))
                .fold(48.0_f32, f32::max);
            (longest + 44.0).max(96.0)
        }
        WidgetKind::SeekBar | WidgetKind::ProgressBar => 160.0,
        WidgetKind::ImageView => 64.0,
        WidgetKind::Line => 120.0,
        WidgetKind::TabView | WidgetKind::WebView | WidgetKind::TableView => 220.0,
    };
    dp(wd).max(16.0)
}

fn estimate_row_intrinsic_w(row: &UiRowModel, density: f32, scale: f32, gap: f32) -> f32 {
    if row.items.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0_f32;
    for (i, w) in row.items.iter().enumerate() {
        if i > 0 {
            sum += gap;
        }
        if let Ok(px_v) = w.w.trim().parse::<i32>() {
            if px_v > 0 {
                sum += px_v as f32 * scale;
                continue;
            }
        }
        sum += estimate_widget_intrinsic_w_ui(w, density, scale);
    }
    sum
}

/// 精确模拟 Android `LinearLayout(HORIZONTAL)` 宽度分配：
/// - `w > 0`: 固定像素 `w * scale`
/// - `w == -2` (`WRAP_CONTENT`): 按内容自然宽度，不强行拉满
/// - `w == -1` (`MATCH_PARENT` -> `0, weight=1f`): 平分本行剩余可用宽度
fn compute_android_row_widths(
    items: &[UiWidgetModel],
    avail_w: f32,
    gap: f32,
    density: f32,
    scale: f32,
) -> Vec<f32> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let total_gap = gap * (n.saturating_sub(1) as f32);
    let usable = (avail_w - total_gap).max(24.0);

    let mut out: Vec<Option<f32>> = Vec::with_capacity(n);
    let mut used = 0.0_f32;
    let mut weight_count = 0usize;

    for w in items {
        let wt = w.w.trim();
        if let Ok(px_v) = wt.parse::<i32>() {
            if px_v > 0 {
                let sw = (px_v as f32 * scale).min(usable);
                out.push(Some(sw));
                used += sw;
                continue;
            }
            if px_v == -1 {
                out.push(None);
                weight_count += 1;
                continue;
            }
        }
        // WRAP_CONTENT (-2)
        let iw = estimate_widget_intrinsic_w_ui(w, density, scale).min(usable);
        out.push(Some(iw));
        used += iw;
    }

    let each_weight = if weight_count > 0 {
        ((usable - used) / weight_count as f32).max(28.0)
    } else {
        0.0
    };
    let mut res: Vec<f32> = out.into_iter().map(|v| v.unwrap_or(each_weight)).collect();
    let total: f32 = res.iter().sum();
    if total > usable && total > 1.0 {
        let ratio = usable / total;
        for v in &mut res {
            *v = (*v * ratio).max(18.0);
        }
    }
    res
}

/// 精确计算 Android 控件真实高度（结合 `dp` 与显式 `h` px）
fn compute_widget_height_ui(w: &UiWidgetModel, density: f32, scale: f32) -> f32 {
    let dp = |v: f32| v * density * scale;
    if let Ok(px_v) = w.h.trim().parse::<i32>() {
        if px_v > 0 {
            return (px_v as f32 * scale).max(if w.kind == WidgetKind::Line { 2.0 } else { 12.0 });
        }
    }
    let sp = w.text_size.trim().parse::<f32>().unwrap_or(14.0).clamp(9.0, 32.0);
    let hd = match w.kind {
        WidgetKind::TextView => sp * 1.45 + 8.0, // 4dp top/bottom padding
        WidgetKind::Button => 36.0_f32.max(sp * 1.4 + 14.0), // FlatUiManager minimumHeight = 36dp
        WidgetKind::EditText => 38.0_f32.max(sp * 1.4 + 16.0), // 8dp top/bottom padding
        WidgetKind::CheckBox => 32.0_f32.max(sp * 1.6),
        WidgetKind::Switch => 32.0_f32.max(sp * 1.6),
        WidgetKind::RadioGroup => {
            if w.orientation == "vertical" {
                let cnt = w.items.split('|').filter(|s| !s.trim().is_empty()).count().max(2);
                cnt as f32 * 30.0
            } else {
                32.0
            }
        }
        WidgetKind::Spinner => 36.0,
        WidgetKind::SeekBar => 30.0,
        WidgetKind::ProgressBar => 10.0,
        WidgetKind::ImageView => 64.0,
        WidgetKind::Line => 2.0,
        WidgetKind::TabView => 96.0,
        WidgetKind::WebView => 160.0,
        WidgetKind::TableView => 130.0,
    };
    dp(hd).max(if w.kind == WidgetKind::Line { 2.0 } else { 14.0 })
}

fn compute_row_height_ui(row: &UiRowModel, density: f32, scale: f32) -> f32 {
    if row.items.is_empty() {
        return (28.0 * density * scale).max(20.0);
    }
    row.items
        .iter()
        .map(|w| compute_widget_height_ui(w, density, scale))
        .fold(16.0_f32, f32::max)
}

fn draw_android_widget_preview(
    painter: &egui::Painter,
    rect: Rect,
    w: &UiWidgetModel,
    density: f32,
    scale: f32,
    selected: bool,
    dragging: bool,
) {
    let dp = |v: f32| v * density * scale;
    let sp_val = w.text_size.trim().parse::<f32>().unwrap_or(14.0).clamp(9.0, 32.0);
    let fs = dp(sp_val).clamp(7.5, 22.0);
    let r8 = dp(8.0).clamp(3.0, 8.0) as u8;
    let alpha_dim = dragging || w.visible != 0;
    let tc = parse_hex_color(&w.text_color).unwrap_or(ANDROID_TEXT_PRIMARY);
    let bg_custom = parse_hex_color(&w.bg);

    match w.kind {
        WidgetKind::TextView => {
            if let Some(bg) = bg_custom {
                painter.rect_filled(rect, CornerRadius::same(4), bg);
            }
            painter.text(
                Pos2::new(rect.min.x + dp(4.0), rect.center().y),
                Align2::LEFT_CENTER,
                if w.text.is_empty() { "TextView" } else { &w.text },
                FontId::proportional(fs),
                tc,
            );
        }
        WidgetKind::Button => {
            let fill = bg_custom.unwrap_or(ANDROID_BTN_BG);
            painter.rect_filled(rect, CornerRadius::same(r8), fill);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                if w.text.is_empty() { "Button" } else { &w.text },
                FontId::proportional(dp(w.text_size.trim().parse::<f32>().unwrap_or(13.5)).clamp(7.5, 20.0)),
                parse_hex_color(&w.text_color).unwrap_or(ANDROID_TEXT_PRIMARY),
            );
        }
        WidgetKind::EditText => {
            painter.rect_filled(rect, CornerRadius::same(r8), bg_custom.unwrap_or(ANDROID_INPUT_BG));
            painter.rect_stroke(
                rect,
                CornerRadius::same(r8),
                Stroke::new(dp(1.0).max(1.0), ANDROID_INPUT_STROKE),
                StrokeKind::Inside,
            );
            let show_txt = if !w.text.is_empty() {
                w.text.as_str()
            } else if !w.hint.is_empty() {
                w.hint.as_str()
            } else {
                ""
            };
            painter.text(
                Pos2::new(rect.min.x + dp(10.0), rect.center().y),
                Align2::LEFT_CENTER,
                show_txt,
                FontId::proportional(fs),
                if w.text.is_empty() { ANDROID_TEXT_HINT } else { tc },
            );
        }
        WidgetKind::CheckBox => {
            let bsz = dp(17.0).clamp(10.0, 17.0);
            let bx = Rect::from_min_size(
                Pos2::new(rect.min.x + dp(3.0), rect.center().y - bsz * 0.5),
                Vec2::splat(bsz),
            );
            painter.rect_filled(
                bx,
                CornerRadius::same(3),
                if w.checked { ANDROID_ACCENT } else { Color32::TRANSPARENT },
            );
            painter.rect_stroke(
                bx,
                CornerRadius::same(3),
                Stroke::new(1.2_f32, if w.checked { ANDROID_ACCENT } else { ANDROID_TEXT_HINT }),
                StrokeKind::Inside,
            );
            if w.checked {
                painter.text(bx.center(), Align2::CENTER_CENTER, "✓", FontId::proportional(bsz * 0.78), Color32::WHITE);
            }
            painter.text(
                Pos2::new(bx.max.x + dp(6.0), rect.center().y),
                Align2::LEFT_CENTER,
                &w.text,
                FontId::proportional(fs),
                tc,
            );
        }
        WidgetKind::Switch => {
            let tw = dp(36.0).clamp(22.0, 38.0);
            let th = (tw * 0.52).clamp(11.0, 19.0);
            let tr = Rect::from_min_size(
                Pos2::new(rect.max.x - tw - dp(2.0), rect.center().y - th * 0.5),
                Vec2::new(tw, th),
            );
            painter.rect_filled(
                tr,
                CornerRadius::same((th * 0.5) as u8),
                if w.checked {
                    Color32::from_rgba_unmultiplied(47, 128, 237, 140)
                } else {
                    Color32::from_rgb(71, 85, 105)
                },
            );
            let knob_r = (th * 0.56).clamp(6.0, 11.0);
            let knob_x = if w.checked { tr.max.x - knob_r * 0.65 } else { tr.min.x + knob_r * 0.65 };
            painter.circle_filled(
                Pos2::new(knob_x, tr.center().y),
                knob_r,
                if w.checked { Color32::from_rgb(168, 200, 255) } else { Color32::from_rgb(203, 213, 225) },
            );
            painter.text(
                Pos2::new(rect.min.x + dp(2.0), rect.center().y),
                Align2::LEFT_CENTER,
                &w.text,
                FontId::proportional(fs),
                tc,
            );
        }
        WidgetKind::RadioGroup => {
            let opts: Vec<&str> = w.items.split('|').filter(|s| !s.trim().is_empty()).collect();
            let list = if opts.is_empty() { vec!["选项A", "选项B"] } else { opts };
            let r_out = dp(7.0).clamp(4.5, 7.5);
            let r_in = r_out * 0.52;
            if w.orientation == "vertical" {
                let row_h = rect.height() / list.len() as f32;
                for (idx, opt) in list.iter().enumerate() {
                    let cy = rect.min.y + row_h * (idx as f32 + 0.5);
                    let cx = rect.min.x + r_out + dp(3.0);
                    let on = idx as i32 == w.select;
                    painter.circle_stroke(Pos2::new(cx, cy), r_out, Stroke::new(1.3_f32, if on { ANDROID_ACCENT } else { ANDROID_TEXT_HINT }));
                    if on {
                        painter.circle_filled(Pos2::new(cx, cy), r_in, ANDROID_ACCENT);
                    }
                    painter.text(Pos2::new(cx + r_out + dp(6.0), cy), Align2::LEFT_CENTER, *opt, FontId::proportional(fs), tc);
                }
            } else {
                let mut cur_x = rect.min.x + dp(2.0);
                let cy = rect.center().y;
                for (idx, opt) in list.iter().enumerate() {
                    let cx = cur_x + r_out;
                    let on = idx as i32 == w.select;
                    painter.circle_stroke(Pos2::new(cx, cy), r_out, Stroke::new(1.3_f32, if on { ANDROID_ACCENT } else { ANDROID_TEXT_HINT }));
                    if on {
                        painter.circle_filled(Pos2::new(cx, cy), r_in, ANDROID_ACCENT);
                    }
                    let tx = cx + r_out + dp(5.0);
                    painter.text(Pos2::new(tx, cy), Align2::LEFT_CENTER, *opt, FontId::proportional(fs), tc);
                    cur_x = tx + dp(estimate_text_width_dp(opt, sp_val) + 12.0);
                }
            }
        }
        WidgetKind::Spinner => {
            painter.rect_filled(rect, CornerRadius::same(r8), bg_custom.unwrap_or(ANDROID_INPUT_BG));
            painter.rect_stroke(
                rect,
                CornerRadius::same(r8),
                Stroke::new(dp(1.0).max(1.0), ANDROID_INPUT_STROKE),
                StrokeKind::Inside,
            );
            let opts: Vec<&str> = w.items.split('|').filter(|s| !s.trim().is_empty()).collect();
            let cur = opts.get(w.select.max(0) as usize).copied().unwrap_or("请选择");
            painter.text(Pos2::new(rect.min.x + dp(10.0), rect.center().y), Align2::LEFT_CENTER, cur, FontId::proportional(fs), tc);
            painter.text(Pos2::new(rect.max.x - dp(10.0), rect.center().y), Align2::RIGHT_CENTER, "▾", FontId::proportional(fs), ANDROID_TEXT_HINT);
        }
        WidgetKind::SeekBar => {
            let ratio = (w.progress as f32 / w.max_val.max(1) as f32).clamp(0.0, 1.0);
            let th = dp(3.0).clamp(2.0, 4.0);
            let track = Rect::from_min_size(
                Pos2::new(rect.min.x + dp(8.0), rect.center().y - th * 0.5),
                Vec2::new((rect.width() - dp(16.0)).max(12.0), th),
            );
            painter.rect_filled(track, CornerRadius::same(2), Color32::from_rgb(71, 85, 105));
            let active = Rect::from_min_size(track.min, Vec2::new(track.width() * ratio, th));
            painter.rect_filled(active, CornerRadius::same(2), Color32::from_rgb(168, 200, 255));
            painter.circle_filled(Pos2::new(active.max.x, track.center().y), dp(7.0).clamp(4.5, 8.0), Color32::from_rgb(168, 200, 255));
        }
        WidgetKind::ProgressBar => {
            let ratio = (w.progress as f32 / w.max_val.max(1) as f32).clamp(0.0, 1.0);
            let bh = dp(5.0).clamp(3.0, 7.0);
            let bar = Rect::from_min_size(
                Pos2::new(rect.min.x + dp(2.0), rect.center().y - bh * 0.5),
                Vec2::new((rect.width() - dp(4.0)).max(12.0), bh),
            );
            painter.rect_filled(bar, CornerRadius::same(3), Color32::from_rgb(60, 72, 92));
            painter.rect_filled(
                Rect::from_min_size(bar.min, Vec2::new(bar.width() * ratio, bh)),
                CornerRadius::same(3),
                Color32::from_rgb(168, 200, 255),
            );
        }
        WidgetKind::ImageView => {
            painter.rect_filled(rect, CornerRadius::same(6), bg_custom.unwrap_or(ANDROID_TITLE_BG));
            painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, ANDROID_BORDER), StrokeKind::Inside);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                format!("IMG\n{}", if w.src.is_empty() { "图片" } else { w.src.rsplit('/').next().unwrap_or(&w.src) }),
                FontId::proportional((fs * 0.85).max(7.5)),
                ANDROID_TEXT_HINT,
            );
        }
        WidgetKind::Line => {
            let lc = bg_custom.unwrap_or(ANDROID_LINE_DEFAULT);
            painter.line_segment(
                [Pos2::new(rect.min.x, rect.center().y), Pos2::new(rect.max.x, rect.center().y)],
                Stroke::new(rect.height().clamp(1.0, 6.0), lc),
            );
        }
        WidgetKind::TabView => {
            let tabs: Vec<&str> = w.tabs.split('|').filter(|s| !s.trim().is_empty()).collect();
            let list = if tabs.is_empty() { vec!["标签1", "标签2"] } else { tabs };
            let th = dp(32.0).min(rect.height() * 0.5).clamp(16.0, 32.0);
            let hrect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), th));
            painter.rect_filled(hrect, CornerRadius::same(6), ANDROID_TAB_BG);
            let pad4 = dp(3.0).max(2.0);
            let tw = ((rect.width() - pad4 * 2.0) / list.len() as f32).max(16.0);
            for (idx, t) in list.iter().enumerate() {
                let tr = Rect::from_min_size(
                    Pos2::new(hrect.min.x + pad4 + tw * idx as f32, hrect.min.y + pad4),
                    Vec2::new(tw, (th - pad4 * 2.0).max(10.0)),
                );
                if idx == 0 {
                    painter.rect_filled(tr, CornerRadius::same(dp(7.0).clamp(3.0, 7.0) as u8), ANDROID_ACCENT);
                }
                painter.text(
                    tr.center(),
                    Align2::CENTER_CENTER,
                    *t,
                    FontId::proportional((fs * 0.9).max(7.5)),
                    if idx == 0 { Color32::WHITE } else { ANDROID_TEXT_HINT },
                );
            }
            if rect.height() > th + 10.0 {
                let body = Rect::from_min_max(Pos2::new(rect.min.x, hrect.max.y + dp(4.0)), rect.max);
                painter.rect_stroke(body, CornerRadius::same(4), Stroke::new(0.8_f32, ANDROID_BORDER), StrokeKind::Inside);
                painter.text(body.center(), Align2::CENTER_CENTER, "TabView 内容区", FontId::proportional((fs * 0.82).max(7.5)), ANDROID_TEXT_HINT);
            }
        }
        WidgetKind::WebView => {
            painter.rect_filled(rect, CornerRadius::same(6), ANDROID_INPUT_BG);
            painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, ANDROID_BORDER), StrokeKind::Inside);
            let bar_h = dp(20.0).clamp(12.0, 20.0);
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(rect.width(), bar_h)),
                CornerRadius::same(4),
                ANDROID_TITLE_BG,
            );
            painter.text(
                Pos2::new(rect.min.x + 6.0, rect.min.y + bar_h * 0.5),
                Align2::LEFT_CENTER,
                if w.url.is_empty() { "https://..." } else { &w.url },
                FontId::monospace(8.5),
                ACCENT_ICE,
            );
            painter.text(
                Pos2::new(rect.center().x, rect.min.y + bar_h + (rect.height() - bar_h) * 0.5),
                Align2::CENTER_CENTER,
                "WebView",
                FontId::proportional((fs * 0.85).max(8.0)),
                ANDROID_TEXT_HINT,
            );
        }
        WidgetKind::TableView => {
            painter.rect_filled(rect, CornerRadius::same(6), ANDROID_INPUT_BG);
            painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, ANDROID_BORDER), StrokeKind::Inside);
            let cols: Vec<&str> = w.headers.split('|').filter(|s| !s.trim().is_empty()).collect();
            let clist = if cols.is_empty() { vec!["ID", "名称", "状态"] } else { cols };
            let hh = dp(26.0).clamp(14.0, 26.0);
            let cw = rect.width() / clist.len() as f32;
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(rect.width(), hh)),
                CornerRadius::same(4),
                ANDROID_TITLE_BG,
            );
            for (ci, htxt) in clist.iter().enumerate() {
                painter.text(
                    Pos2::new(rect.min.x + cw * (ci as f32 + 0.5), rect.min.y + hh * 0.5),
                    Align2::CENTER_CENTER,
                    *htxt,
                    FontId::proportional((fs * 0.88).max(7.5)),
                    ANDROID_TEXT_PRIMARY,
                );
            }
            let rh = dp(24.0).clamp(12.0, 24.0);
            for (ri, rline) in w.rows_data.split(';').filter(|s| !s.trim().is_empty()).enumerate() {
                let ry = rect.min.y + hh + ri as f32 * rh;
                if ry + rh * 0.7 > rect.max.y {
                    break;
                }
                painter.line_segment(
                    [Pos2::new(rect.min.x, ry), Pos2::new(rect.max.x, ry)],
                    Stroke::new(0.6_f32, ANDROID_BORDER),
                );
                for (ci, cell) in rline.split(',').take(clist.len()).enumerate() {
                    painter.text(
                        Pos2::new(rect.min.x + cw * (ci as f32 + 0.5), ry + rh * 0.5),
                        Align2::CENTER_CENTER,
                        cell.trim(),
                        FontId::proportional((fs * 0.82).max(7.5)),
                        ANDROID_TEXT_HINT,
                    );
                }
            }
        }
    }

    if alpha_dim {
        painter.rect_filled(rect, CornerRadius::same(5), Color32::from_rgba_unmultiplied(15, 23, 42, 130));
    }
    if selected {
        painter.rect_stroke(
            rect.expand(1.5),
            CornerRadius::same(6),
            Stroke::new(1.8_f32, ACCENT_ICE),
            StrokeKind::Outside,
        );
    }
}

fn section_header(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(11.0).strong().color(ACCENT_ICE));
    ui.add_space(4.0);
}

fn prop_text(ui: &mut egui::Ui, label: &str, val: &mut String) -> bool {
    let mut changed = false;
    ui.label(RichText::new(label).size(10.5).color(TEXT_SECONDARY));
    let r = ui.add(
        egui::TextEdit::singleline(val)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(6, 4)),
    );
    if r.changed() {
        changed = true;
    }
    ui.add_space(3.0);
    changed
}

fn prop_color(ui: &mut egui::Ui, label: &str, val: &mut String) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(10.5).color(TEXT_SECONDARY));
        if let Some(c) = parse_hex_color(val) {
            let (sw, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
            ui.painter().rect_filled(sw, CornerRadius::same(3), c);
            ui.painter().rect_stroke(sw, CornerRadius::same(3), Stroke::new(1.0_f32, GLASS_BORDER_STRONG), StrokeKind::Inside);
        }
    });
    let r = ui.add(
        egui::TextEdit::singleline(val)
            .hint_text("#RRGGBB")
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(6, 4)),
    );
    if r.changed() {
        changed = true;
    }
    ui.add_space(3.0);
    changed
}

fn parse_hex_color(s: &str) -> Option<Color32> {
    let t = s.trim().trim_start_matches('#');
    if t.len() == 6 {
        let r = u8::from_str_radix(&t[0..2], 16).ok()?;
        let g = u8::from_str_radix(&t[2..4], 16).ok()?;
        let b = u8::from_str_radix(&t[4..6], 16).ok()?;
        Some(Color32::from_rgb(r, g, b))
    } else if t.len() == 8 {
        let a = u8::from_str_radix(&t[0..2], 16).ok()?;
        let r = u8::from_str_radix(&t[2..4], 16).ok()?;
        let g = u8::from_str_radix(&t[4..6], 16).ok()?;
        let b = u8::from_str_radix(&t[6..8], 16).ok()?;
        Some(Color32::from_rgba_unmultiplied(r, g, b, a))
    } else {
        None
    }
}
