use crate::ui::lua_highlight::highlight_lua;
use crate::ui::theme::{
    self, ACCENT_ICE, ACCENT_LILAC, BG_EDITOR, GLASS_ACTIVE, GLASS_BORDER, GLASS_BORDER_STRONG,
    GLASS_CARD, GLASS_INPUT, HAIRLINE, STATUS_AMBER, STATUS_GREEN, TEXT_BRIGHT, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};
use std::collections::HashSet;

pub struct GuideState {
    pub query: String,
    pub expanded: HashSet<&'static str>,
}

impl Default for GuideState {
    fn default() -> Self {
        let mut expanded = HashSet::new();
        expanded.insert("shortcuts");
        expanded.insert("quickstart");
        Self {
            query: String::new(),
            expanded,
        }
    }
}

pub enum GuideAction {
    None,
    InsertCode(String),
    OpenUsageDoc,
}

struct ShortcutRow {
    keys: &'static str,
    desc: &'static str,
}

const SHORTCUT_EDIT: &[ShortcutRow] = &[
    ShortcutRow { keys: "Ctrl + Space", desc: "触发智能代码补全（模块. / 实例: / 模板）" },
    ShortcutRow { keys: "Ctrl + P", desc: "查看当前函数参数签名与高亮提示" },
    ShortcutRow { keys: "Ctrl + B / F12", desc: "跳转到定义（函数 / 变量 / 内置 API 文档）" },
    ShortcutRow { keys: "Shift + F6", desc: "当前文件安全重命名符号" },
    ShortcutRow { keys: "Ctrl + Alt + L", desc: "Lua 代码一键 4 空格规范自动格式化" },
    ShortcutRow { keys: "Ctrl + D", desc: "复制当前行或选中文本（GoLand 经典）" },
    ShortcutRow { keys: "Ctrl + Shift + K", desc: "删除当前整行" },
    ShortcutRow { keys: "Alt + ↑ / ↓", desc: "将当前行整体上移 / 下移" },
    ShortcutRow { keys: "Ctrl + /", desc: "切换行注释（-- ），支持多行选区" },
    ShortcutRow { keys: "Tab / Shift+Tab", desc: "增加 / 减少 4 空格缩进（弹窗时确认补全）" },
    ShortcutRow { keys: "Enter", desc: "智能回车：自动继承缩进，块首自动加 4 空格" },
    ShortcutRow { keys: "Ctrl + Z", desc: "撤销编辑（多步撤销栈）" },
    ShortcutRow { keys: "Ctrl+Shift+Z / Y", desc: "重做编辑" },
];

const SHORTCUT_NAV: &[ShortcutRow] = &[
    ShortcutRow { keys: "Ctrl + F", desc: "当前文件查找（自动带入光标下词）" },
    ShortcutRow { keys: "Ctrl + H", desc: "当前文件查找并替换 / 全部替换" },
    ShortcutRow { keys: "Ctrl + Shift + F", desc: "全项目跨文件搜索（.lua / .rc 点击直达）" },
    ShortcutRow { keys: "Ctrl + G", desc: "快速跳转到指定行号" },
    ShortcutRow { keys: "Ctrl + S", desc: "保存当前标签文件并同步 LuaLS" },
    ShortcutRow { keys: "Ctrl + Shift + S", desc: "保存所有已修改文件" },
    ShortcutRow { keys: "Ctrl + N", desc: "打开「新建项目」向导弹窗" },
    ShortcutRow { keys: "F5 / Shift+F10", desc: "同步脚本/资源/.so 并在选中设备运行项目" },
    ShortcutRow { keys: "Shift + F2", desc: "立即停止当前运行中的脚本或构建任务" },
    ShortcutRow { keys: "Ctrl + Shift + B", desc: "编译打包全 4 架构单文件外壳" },
    ShortcutRow { keys: "Ctrl + `", desc: "快速切换底部 PowerShell 终端显示/隐藏" },
];

struct LiveTemplate {
    trigger: &'static str,
    title: &'static str,
    code: &'static str,
}

const LIVE_TEMPLATES: &[LiveTemplate] = &[
    LiveTemplate {
        trigger: "ocr_init",
        title: "PP-OCRv6 初始化与全屏识字",
        code: "local ocr = ppocr.New(\"v6\")\nif ocr ~= nil then\n    for _, item in ipairs(ocr:Ocr(0, 0, 0, 0, \"\")) do\n        print(item.Label, item.Score, item.CenterX, item.CenterY)\n    end\n    ocr:Close()\nend",
    },
    LiveTemplate {
        trigger: "yolo_init",
        title: "YOLOv8 加载模型与实时检测",
        code: "local det = yolo.New(\"v8\", 4, files.Path(\"./res/model.param\"), files.Path(\"./res/model.bin\"), \"person,car\")\nif det ~= nil then\n    for _, item in ipairs(det:Detect(0, 0, 0, 0)) do\n        print(item.Label, item.Score, item.CenterX, item.CenterY)\n    end\n    det:Close()\nend",
    },
    LiveTemplate {
        trigger: "ui_flat",
        title: "扁平函数式原生悬浮窗模板",
        code: "ui.beginUiQueue()\nui.newLayout(\"layout1\")\nui.addTextView(\"layout1\", \"tv1\", \"脚本配置\")\nui.newRow(\"layout1\", \"row1\")\nui.addCheckBox(\"layout1\", \"ck1\", \"自动挂机\", true)\nui.newRow(\"layout1\", \"row2\")\nui.addButton(\"layout1\", \"btn1\", \"保存配置\", 240, 60)\nui.setOnClick(\"btn1\", function()\n    print(ui.getValue(\"ck1\"))\n    ui.saveProfile(\"/sdcard/autoplay_cfg.json\")\nend)\nui.show(\"layout1\")\nui.endUiQueue()\nsleep(100000)",
    },
    LiveTemplate {
        trigger: "uiacc_click",
        title: "等待无障碍节点并点击中心",
        code: "local obj = uiacc.New(0):Text(\"确定\"):WaitFor(3000)\nif obj then\n    obj:ClickCenter()\nend",
    },
    LiveTemplate {
        trigger: "fori",
        title: "ipairs 数组遍历",
        code: "for i, item in ipairs(list) do\n    \nend",
    },
    LiveTemplate {
        trigger: "forp",
        title: "pairs 字典表遍历",
        code: "for k, v in pairs(tbl) do\n    \nend",
    },
    LiveTemplate {
        trigger: "lfunc",
        title: "局部函数定义",
        code: "local function name()\n    \nend",
    },
    LiveTemplate {
        trigger: "ife",
        title: "if / else 分支",
        code: "if cond then\n    \nelse\n    \nend",
    },
];

fn paint_keycap(ui: &mut egui::Ui, keys: &str) {
    let g = ui.painter().layout_no_wrap(
        keys.to_string(),
        egui::FontId::monospace(10.0),
        ACCENT_ICE,
    );
    let size = Vec2::new(g.size().x + 10.0, 18.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    theme::paint_glass_pill(ui.painter(), rect, BG_EDITOR, GLASS_BORDER, 5, false);
    ui.painter()
        .galley(rect.center() - g.size() * 0.5, g, ACCENT_ICE);
}

fn section_card(
    ui: &mut egui::Ui,
    state: &mut GuideState,
    id: &'static str,
    badge: &str,
    badge_col: Color32,
    title: &str,
    force_open: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    let is_open = force_open || state.expanded.contains(id);

    egui::Frame::NONE
        .fill(GLASS_CARD)
        .stroke(Stroke::new(
            1.0_f32,
            if is_open { GLASS_BORDER_STRONG } else { HAIRLINE },
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());

            let header = ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if is_open { "▾" } else { "▸" })
                        .size(11.0)
                        .color(TEXT_MUTED),
                );
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(
                        badge_col.r(),
                        badge_col.g(),
                        badge_col.b(),
                        32,
                    ))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(badge)
                                .monospace()
                                .size(9.5)
                                .strong()
                                .color(badge_col),
                        );
                    });
                ui.label(
                    RichText::new(title)
                        .size(11.5)
                        .strong()
                        .color(if is_open { TEXT_BRIGHT } else { TEXT_PRIMARY }),
                );
            });
            let click_resp = ui.interact(
                header.response.rect,
                ui.id().with(("guide_hdr", id)),
                Sense::click(),
            );
            if click_resp.clicked() && !force_open {
                if state.expanded.contains(id) {
                    state.expanded.remove(id);
                } else {
                    state.expanded.insert(id);
                }
            }

            if is_open {
                ui.add_space(6.0);
                let sep = ui
                    .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
                    .0;
                ui.painter().rect_filled(sep, 0.0, HAIRLINE);
                ui.add_space(6.0);
                body(ui);
            }
        });
    ui.add_space(6.0);
}

fn bullet(ui: &mut egui::Ui, lead: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new("•").size(11.0).color(ACCENT_ICE));
        if !lead.is_empty() {
            ui.label(RichText::new(lead).size(11.0).strong().color(TEXT_BRIGHT));
        }
        ui.label(RichText::new(text).size(11.0).color(TEXT_SECONDARY));
    });
}

pub fn show_guide_sidebar(ui: &mut egui::Ui, state: &mut GuideState) -> GuideAction {
    let mut action = GuideAction::None;

    // 顶部标题栏
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(14, 0))
        .show(ui, |ui| {
            ui.set_height(38.0);
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new("GUIDE · 使用教程")
                        .size(11.0)
                        .strong()
                        .color(TEXT_SECONDARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("完整手册")
                                    .size(10.0)
                                    .color(ACCENT_ICE),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, HAIRLINE))
                            .corner_radius(CornerRadius::same(5)),
                        )
                        .on_hover_text("在中央编辑器大屏打开 docs/USAGE.md 完整文档")
                        .clicked()
                    {
                        action = GuideAction::OpenUsageDoc;
                    }
                });
            });
        });

    let sep = ui
        .allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover())
        .0;
    ui.painter().rect_filled(sep, 0.0, HAIRLINE);

    // 搜索框
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            egui::Frame::NONE
                .fill(GLASS_INPUT)
                .stroke(Stroke::new(1.0_f32, HAIRLINE))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.query)
                            .frame(false)
                            .desired_width(f32::INFINITY)
                            .font(egui::FontId::proportional(11.5))
                            .hint_text("搜索快捷键、图色、节点、OCR、YOLO..."),
                    );
                });
        });

    let q = state.query.trim().to_lowercase();
    let searching = !q.is_empty();
    let matches_q = |hay: &str| -> bool { q.is_empty() || hay.to_lowercase().contains(&q) };

    egui::ScrollArea::vertical()
        .id_salt("ide_guide_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(10, 2))
                .show(ui, |ui| {
                    // 1. GoLand 级编辑与导航快捷键
                    let edit_hits: Vec<&ShortcutRow> = SHORTCUT_EDIT
                        .iter()
                        .filter(|r| matches_q(r.keys) || matches_q(r.desc) || matches_q("快捷键 编辑"))
                        .collect();
                    let nav_hits: Vec<&ShortcutRow> = SHORTCUT_NAV
                        .iter()
                        .filter(|r| matches_q(r.keys) || matches_q(r.desc) || matches_q("快捷键 导航 运行"))
                        .collect();
                    if !edit_hits.is_empty() || !nav_hits.is_empty() {
                        section_card(
                            ui,
                            state,
                            "shortcuts",
                            "KEYS",
                            ACCENT_ICE,
                            "GoLand 级快捷键大全",
                            searching,
                            |ui| {
                                if !edit_hits.is_empty() {
                                    ui.label(
                                        RichText::new("代码编辑与智能辅助")
                                            .size(10.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.add_space(4.0);
                                    for r in edit_hits {
                                        ui.horizontal_wrapped(|ui| {
                                            paint_keycap(ui, r.keys);
                                            ui.label(
                                                RichText::new(r.desc)
                                                    .size(10.8)
                                                    .color(TEXT_SECONDARY),
                                            );
                                        });
                                        ui.add_space(2.0);
                                    }
                                }
                                if !nav_hits.is_empty() {
                                    ui.add_space(5.0);
                                    ui.label(
                                        RichText::new("搜索、运行与窗口操作")
                                            .size(10.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.add_space(4.0);
                                    for r in nav_hits {
                                        ui.horizontal_wrapped(|ui| {
                                            paint_keycap(ui, r.keys);
                                            ui.label(
                                                RichText::new(r.desc)
                                                    .size(10.8)
                                                    .color(TEXT_SECONDARY),
                                            );
                                        });
                                        ui.add_space(2.0);
                                    }
                                }
                            },
                        );
                    }

                    // 2. 快速上手与项目目录结构
                    if matches_q("快速上手 新建项目 脚本 资源 界面 动态库 F5 运行 打包 结构") {
                        section_card(
                            ui,
                            state,
                            "quickstart",
                            "START",
                            STATUS_GREEN,
                            "快速上手与项目结构",
                            searching,
                            |ui| {
                                bullet(ui, "1. 新建项目：", "按 Ctrl+N 创建项目，自动生成标准四目录结构。");
                                bullet(ui, "脚本/：", "存放入口 main.lua 与分模块 .lua，运行时映射到 ./scripts/，支持 require(\"子模块\")。");
                                bullet(ui, "资源/：", "存放找图 PNG 模板与 资源.rc 配置，运行时映射到 ./res/，可用 files.ReadBytes(\"./res/xxx.png\") 读取。");
                                bullet(ui, "界面/：", "存放 XML 声明式布局文件（默认自动生成 界面.ui，支持新建多个 .ui），在 Lua 中通过 ui.load(\"界面.ui\") 加载、绑定事件、展示与销毁。");
                                bullet(ui, "动态库/：", "按 arm64-v8a / armeabi-v7a / x86_64 / x86 存放自定义 .so，运行时自动按设备架构同步至 ./libs/，用 ffi.load(\"./libs/xxx.so\") 调用。");
                                ui.add_space(4.0);
                                bullet(ui, "2. 连接设备：", "打开模拟器或手机 USB 调试，顶部胶囊栏自动识别设备型号、架构与 API 版本。");
                                bullet(ui, "3. 一键运行：", "按 F5 自动保存文件、按需同步引擎/.so/模型并在真机运行，日志实时流式输出。");
                            },
                        );
                    }

                    // 3. LuaLS 智能补全与 Live Templates
                    let tpl_hits: Vec<&LiveTemplate> = LIVE_TEMPLATES
                        .iter()
                        .filter(|t| {
                            matches_q(t.trigger)
                                || matches_q(t.title)
                                || matches_q("补全 模板 luals 推导 诊断")
                        })
                        .collect();
                    if !tpl_hits.is_empty() {
                        section_card(
                            ui,
                            state,
                            "lsp",
                            "LSP",
                            ACCENT_LILAC,
                            "Lua 语言服务器与代码模板",
                            searching,
                            |ui| {
                                bullet(ui, "LuaLS 3.19 引擎：", "启动即自动注入全 16 模块 EmmyLua 注解，实时检测未闭合块、括号与语义警告，点击底部「问题」直达报错行。");
                                bullet(ui, "实例类型推导：", "写 local ocr = ppocr.New(\"v6\") 后输入 ocr: 自动弹出 Ocr / OcrFromImage 等方法；遍历 item. 自动提示 Label / Score / CenterX。");
                                bullet(ui, "模糊缩写：", "如输入 images.fmc 可直接匹配 FindMultiColors。");
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new("内置 Live Templates（编辑器输入缩写按 Tab 展开，或点下方直接插入）")
                                        .size(10.5)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                ui.add_space(4.0);
                                for tpl in tpl_hits {
                                    ui.horizontal(|ui| {
                                        paint_keycap(ui, tpl.trigger);
                                        ui.label(
                                            RichText::new(tpl.title)
                                                .size(10.5)
                                                .color(TEXT_SECONDARY),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button("插入").clicked() {
                                                    action = GuideAction::InsertCode(
                                                        tpl.code.to_string(),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                }
                            },
                        );
                    }

                    // 4. 右侧设备工作台：图色调试 + 节点调试 + 内置 scrcpy
                    if matches_q("图色 调试 放大镜 多点找色 多点比色 偏色 裁剪 找图 节点 uiacc scrcpy 投屏 虚拟屏")
                    {
                        section_card(
                            ui,
                            state,
                            "device_tools",
                            "DEBUG",
                            STATUS_AMBER,
                            "图色调试 · 节点调试 · scrcpy 投屏",
                            searching,
                            |ui| {
                                ui.label(
                                    RichText::new("① 图色调试（顶部「打包」右侧点击「图色调试」）")
                                        .size(10.8)
                                        .strong()
                                        .color(TEXT_BRIGHT),
                                );
                                bullet(ui, "实时放大镜：", "鼠标悬停设备画面自动弹出 11×11 像素放大镜，显示精准坐标与 #RRGGBB。");
                                bullet(ui, "多点取色：", "「多点取色」下左键点击采样，#1 为基准点，#2..#N 自动算相对偏移 (dx, dy)。");
                                bullet(ui, "本地测试找色：", "直接在本机截屏帧上验证偏色与相似度，绿色准星实时标出全部命中点，再一键插入 Pixel / CmpColor / FindColor / FindMultiColors 代码。");
                                bullet(ui, "框选找图/OCR：", "切到「框选找图/OCR」拖拽框选矩形，点「裁剪存到 资源/」自动保存 PNG 并登记到 资源.rc，一键插入 FindImage / ocr:Ocr / yolo:Detect。");
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new("② 节点调试（顶部「打包」右侧点击「节点调试」）")
                                        .size(10.8)
                                        .strong()
                                        .color(TEXT_BRIGHT),
                                );
                                bullet(ui, "双向联动：", "点击右上角图层图标抓节点（支持指定虚拟屏 displayId）；支持关键词/仅可点击过滤，点击列表或画面均可高亮完整属性。");
                                bullet(ui, "选择器生成：", "自由勾选 Id / Text / Desc / Class / Clickable / Bounds 与动作，一键插入 uiacc 链式代码。");
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new("③ 内置 scrcpy 60FPS 投屏")
                                        .size(10.8)
                                        .strong()
                                        .color(TEXT_BRIGHT),
                                );
                                bullet(ui, "一键投屏：", "点击顶部工具栏「scrcpy」按钮直接启动/停止内置 scrcpy 3.3.1 实时投屏窗口（网络 ADB 连接入口已收纳至顶部设备下拉框内）。");
                            },
                        );
                    }

                    // 5. 底部 PowerShell 终端与输出面板
                    if matches_q("终端 powershell 输出 问题 拖拽 高度 底部面板 adb scrcpy") {
                        section_card(
                            ui,
                            state,
                            "bottom_panel",
                            "TERM",
                            ACCENT_ICE,
                            "PowerShell 终端与底部面板技巧",
                            searching,
                            |ui| {
                                bullet(ui, "自由调节高度：", "拖动底部面板顶边缘 6px 分隔条可平滑调高至窗口 75%；双击分隔条可在常规/展开高度间一键切换。");
                                bullet(ui, "真实 PowerShell：", "提示符显示完整路径 PS C:\\...>，支持 cd / Set-Location / 盘符切换 (D:) / cls / 上下键命令历史 / Ctrl+C 停止命令。");
                                bullet(ui, "自动注入工具链：", "终端已自动把内置 adb 与 scrcpy 目录加入 PATH，可直接执行 adb devices、scrcpy --display-id=2 等命令。");
                                bullet(ui, "函数功能与问题：", "在左侧「API」双击任意函数可在底部「函数功能」查看参数表与示例；点击「问题」条目直达报错代码行。");
                            },
                        );
                    }

                    // 6. 16 大平台核心模块速览与热更新架构
                    if matches_q("模块 api images ppocr yolo motion vdisplay uiacc ui hud app device files system utils https media ffi 热更新 libncnn")
                    {
                        section_card(
                            ui,
                            state,
                            "modules",
                            "API",
                            STATUS_GREEN,
                            "16 大内置模块与热更新架构",
                            searching,
                            |ui| {
                                for (m, desc) in [
                                    ("images", "实时 H.264 零拷贝截屏、找色、零 OpenCV 找图、投屏推流"),
                                    ("ppocr", "官方 PP-OCRv5/v6 文字识别，零拷贝直读帧缓冲，支持颜色过滤"),
                                    ("yolo", "YOLOv5/v8 目标检测，共享 libncnn.so，兼容单头/DFL/三头导出"),
                                    ("motion", "InputManager / *_uinput / *_uhid 防检测触控与系统按键"),
                                    ("vdisplay", "Android 10+ 虚拟屏创建、启动 App 与可拖拽缩放原生预览窗"),
                                    ("uiacc", "免无障碍权限控件定位（支持虚拟屏）与点击/输入/滑动"),
                                    ("ui / hud", "Android 原生悬浮窗与多实例点击穿透彩色 HUD"),
                                    ("app / device", "包管理/Intent 与亮度/音量/电量/息屏挂机/震动"),
                                    ("files / https", "纯 Native 高速文件/MD5 与原生 BoringSSL HTTP/HTTPS"),
                                    ("system / utils", "进程 PID/CPU/内存/开机自启、Shell、Toast、Alert 弹窗"),
                                    ("media / ffi", "媒体库扫描、MP3 播放、发短信与 LuaJIT FFI 直调 .so"),
                                ] {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(m)
                                                .monospace()
                                                .size(10.5)
                                                .strong()
                                                .color(ACCENT_ICE),
                                        );
                                        ui.label(
                                            RichText::new(desc)
                                                .size(10.5)
                                                .color(TEXT_SECONDARY),
                                        );
                                    });
                                }
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("最小化热更新示例（OCR + 点击）：")
                                        .size(10.5)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                egui::Frame::NONE
                                    .fill(BG_EDITOR)
                                    .stroke(Stroke::new(1.0_f32, HAIRLINE))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        let sample = "local ocr = ppocr.New(\"v6\")\nif ocr then\n    for _, it in ipairs(ocr:Ocr(0,0,0,0,\"\")) do\n        if it.Label == \"开始\" then\n            motion.Click_uhid(it.CenterX, it.CenterY, 0, 0)\n        end\n    end\n    ocr:Close()\nend";
                                        ui.add(egui::Label::new(highlight_lua(sample, 10.5)).selectable(true));
                                    });
                                ui.add_space(5.0);
                                bullet(ui, "轻量热更新：", "单文件外壳 autoplay 仅 ~1 MB；重型引擎按需外置在 /data/local/tmp/libncnn.so 与 7 个独立 .so 中，ppocr/yolo 业务库仅 ~60KB。");
                            },
                        );
                    }

                    // 底部快速打开完整文档卡片
                    ui.add_space(4.0);
                    let w = ui.available_width();
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("📖 在编辑器打开完整文档 (docs/USAGE.md)")
                                    .size(11.0)
                                    .color(TEXT_BRIGHT),
                            )
                            .fill(GLASS_ACTIVE)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(w, 28.0)),
                        )
                        .clicked()
                    {
                        action = GuideAction::OpenUsageDoc;
                    }
                    ui.add_space(10.0);
                });
        });

    action
}
