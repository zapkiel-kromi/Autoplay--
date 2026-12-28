//! AutoPlay 静态 UI（.ui XML 界面）完整使用指南页面
//!
//! 嵌入在 `.ui` 文件顶部模式栏的「📖 静态 UI 使用方法」按钮下，面向用户提供从零上手、
//! `<Layout>` / `<Row>` 布局规则、全部 14 种控件速查、Lua 生命周期与事件绑定、
//! 数据读写与动态刷新、配置持久化、多线程不卡死实战以及常见避坑排查的一站式手册。

use crate::ui::lua_highlight::highlight_lua;
use crate::ui::theme::{
    ACCENT_ICE, ACCENT_LILAC, BG_EDITOR, BG_SIDEBAR, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CARD, GLASS_INPUT, HAIRLINE, STATUS_AMBER, STATUS_GREEN,
    TEXT_BRIGHT, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};

pub struct StaticUiGuideState {
    pub query: String,
    pub active_section: usize, // 0 = 全部
    pub copied_tip: Option<String>,
}

impl Default for StaticUiGuideState {
    fn default() -> Self {
        Self {
            query: String::new(),
            active_section: 0,
            copied_tip: None,
        }
    }
}

pub enum StaticUiGuideAction {
    None,
    InsertLuaCode(String),
}

const SECTIONS: &[&str] = &[
    "全部章节",
    "1. 快速上手",
    "2. 布局与行规则",
    "3. 14 种控件速查",
    "4. 生命周期",
    "5. 事件绑定",
    "6. 读写与动态刷新",
    "7. 配置持久化",
    "8. 多线程实战",
    "9. 避坑 FAQ",
];

impl StaticUiGuideState {
    pub fn show(&mut self, ui: &mut egui::Ui, current_ui_file: &str) -> StaticUiGuideAction {
        let mut action = StaticUiGuideAction::None;
        let ui_file = if current_ui_file.is_empty() {
            "界面.ui"
        } else {
            current_ui_file
        };

        // 顶部标题与搜索过滤条
        egui::Frame::NONE
            .fill(BG_SIDEBAR)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("📖 静态 UI（.ui XML 悬浮窗）完整使用方法")
                            .size(14.5)
                            .strong()
                            .color(TEXT_BRIGHT),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("当前文件: {}", ui_file))
                            .monospace()
                            .size(11.0)
                            .color(ACCENT_ICE),
                    );
                    if let Some(ref tip) = self.copied_tip {
                        ui.add_space(8.0);
                        ui.label(RichText::new(tip).size(11.0).color(STATUS_GREEN));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.query.is_empty() && ui.small_button("清空").clicked() {
                            self.query.clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.query)
                                .desired_width(210.0)
                                .hint_text("搜索控件 / 属性 / 方法，如 SeekBar、gid...")
                                .margin(Margin::symmetric(8, 4)),
                        );
                    });
                });

                ui.add_space(6.0);
                // 章节快速筛选按钮条
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                    for (idx, title) in SECTIONS.iter().enumerate() {
                        let sel = self.active_section == idx;
                        if ui
                            .add(
                                egui::Button::new(RichText::new(*title).size(11.0).color(if sel {
                                    TEXT_BRIGHT
                                } else {
                                    TEXT_SECONDARY
                                }))
                                .fill(if sel { GLASS_ACTIVE } else { GLASS_CARD })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if sel { ACCENT_ICE } else { GLASS_BORDER },
                                ))
                                .corner_radius(CornerRadius::same(5)),
                            )
                            .clicked()
                        {
                            self.active_section = idx;
                        }
                    }
                });
            });

        let (sep, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

        let q = self.query.trim().to_lowercase();
        let show_sec = |sec_idx: usize, keywords: &str| -> bool {
            let tab_ok = self.active_section == 0 || self.active_section == sec_idx;
            if !tab_ok {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            keywords.to_lowercase().contains(&q)
        };

        egui::Frame::NONE
            .fill(BG_EDITOR)
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("static_ui_guide_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(1060.0));
                        ui.spacing_mut().item_spacing.y = 12.0;

                        // ==================== 1. 快速上手 ====================
                        if show_sec(
                            1,
                            "快速上手 入门 目录 界面 ui.load page:show sleep 模板",
                        ) {
                            guide_card(ui, "1. 快速上手（3 步跑通静态 .ui 界面）", ACCENT_ICE, |ui| {
                                bullet(ui, "目录约定", "把界面文件放在项目的 界面/ 目录下（如 界面/界面.ui、界面/设置.ui）。运行或打包时 IDE 会自动同步该目录，Lua 中直接写 ui.load(\"界面.ui\") 或 ui.load(\"界面\") 即可自动查找当前路径、./ui/ 和 ./界面/。");
                                bullet(ui, "双模式编辑", "点击顶部「🎨 可视化拖拽设计」可拖放 14 种控件并按真机分辨率预览横竖屏；切到「</> XML 源码」可直接手写或精调 XML 属性，保存自动双向同步。");
                                bullet(ui, "核心流程", "① ui.load 加载 .ui 文件得到 page 句柄  →  ② 绑定按钮点击/控件变更事件  →  ③ page:show() 显示悬浮窗  →  ④ 用 while page:isShown() do sleep(100) end 保持脚本运行并实时派发 UI 事件。");

                                let quick_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<Layout id="main_ui" title="AutoPlay 控制台" w="600" h="-2" showTitle="true" showBottom="false">
    <Row>
        <TextView id="tv_status" text="状态：等待启动" textColor="#A7F3D0" textSize="14" />
    </Row>
    <Row>
        <EditText id="et_keyword" hint="请输入关键词或账号" w="-1" />
    </Row>
    <Row>
        <Switch id="sw_auto" text="自动循环" checked="true" />
        <CheckBox id="cb_log" text="记录日志" checked="true" />
    </Row>
    <Row>
        <Button id="btn_start" text="开始运行" w="-1" bg="#2F80ED" textColor="#FFFFFF" />
        <Button id="btn_close" text="关闭" w="-1" bg="#394256" textColor="#FFFFFF" />
    </Row>
</Layout>"##;
                                code_block(
                                    ui,
                                    "示例 XML（保存为 界面/界面.ui）",
                                    quick_xml,
                                    false,
                                    &mut self.copied_tip,
                                    &mut action,
                                );

                                let quick_lua = format!(
                                    "local page, err = ui.load(\"{}\")\nif not page then\n    print(\"加载界面失败:\", err)\n    return\nend\n\npage:onClick(\"btn_start\", function()\n    local data = page:getData()\n    page:setText(\"tv_status\", \"运行中: \" .. tostring(data.et_keyword))\n    utils.Toast(\"已启动 | 自动=\" .. tostring(data.sw_auto), -1, -1, 1500)\nend)\n\npage:onClick(\"btn_close\", function()\n    page:destroy()\nend)\n\npage:show()\n\n-- 窗口关闭前保持主线程运行（sleep 内部自动分发所有 UI 点击/变更事件）\nwhile page:isShown() do\n    sleep(100)\nend",
                                    ui_file
                                );
                                code_block(
                                    ui,
                                    "对应 Lua 脚本（脚本/main.lua）",
                                    &quick_lua,
                                    true,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 2. 布局与行规则 ====================
                        if show_sec(
                            2,
                            "Layout Row 根标签 宽度 高度 居中 均分 weight -1 -2 gid 分组 标题栏 底部栏 fullscreen bg titleBg",
                        ) {
                            guide_card(ui, "2. 根标签 <Layout> 与 <Row> 行布局规则", ACCENT_LILAC, |ui| {
                                sub_title(ui, "2.1 <Layout> 根标签全部属性");
                                kv_table(
                                    ui,
                                    &[
                                        ("id / name", "布局唯一标识名（可省略，默认取文件名）。如 id=\"main_ui\"。"),
                                        ("title", "顶部标题栏显示文字，如 title=\"脚本设置\"。"),
                                        ("w / width", "悬浮窗宽度：-1 = 屏幕宽度的 94%；-2 = 按内容自适应（最小 270dp）；正整数 = 精确像素如 w=\"600\"。"),
                                        ("h / height", "悬浮窗高度：-1 = 屏幕高度的 88%；-2 = 按内容自动撑开（超出时内部自动滚动）；正整数 = 精确像素如 h=\"800\"。"),
                                        ("x / y", "悬浮窗左上角像素坐标。省略或不写 x/y 时自动在手机屏幕正中央显示！"),
                                        ("showTitle", "是否显示顶部标题栏（含可拖动区域与右上角 × 关闭按钮），默认 true。"),
                                        ("showBottom", "是否显示底部自带的「退出 / 继续」按钮栏，默认 true（自定义按钮时常设为 false）。"),
                                        ("bg / titleBg", "窗口背景色 / 标题栏背景色，支持 #RRGGBB 或 #AARRGGBB（默认原生深蓝灰 #1B202C / #232A3A）。"),
                                        ("fullscreen", "设为 true 时全屏铺满显示，默认 false。"),
                                        ("onClose / onBack", "XML 内联关闭回调 / 返回键回调（填写全局 Lua 函数名或代码，如 onClose=\"onWinClose()\"）。"),
                                    ],
                                );

                                sub_title(ui, "2.2 <Row> 行布局与宽度（w）核心法则");
                                bullet(ui, "一行放多个控件", "每个 <Row> 是一条横向排列的行（垂直居中对齐，控件间距 6dp）。");
                                bullet(ui, "w=\"-2\"（自适应）", "按控件自身文字/图标自然宽度显示，紧贴左侧排列（适合 TextView、CheckBox、Switch、短按钮）。");
                                bullet(ui, "w=\"-1\"（填满/均分）", "自动按 weight=1 占满本行剩余空间！同一行放 2 个 w=\"-1\" 按钮会自动 50% / 50% 均分；放 TextView(w=-2) + EditText(w=-1) 会让输入框自动撑满右侧全部空间！");
                                bullet(ui, "固定像素 w=\"240\"", "精确占用指定像素宽度（单位 px）。");
                                bullet(ui, "行分组显隐 gid", "给 <Row gid=\"adv\"> 设置分组 ID 后，可在 Lua 中用 page:setRowVisibleByGid(\"adv\", 8) 一次性隐藏/展开整个高级配置区块！");

                                let row_xml = r##"<Row>
    <!-- 左侧标签自适应宽度，右侧输入框自动填满剩余宽度 -->
    <TextView id="tv_lbl" text="循环次数：" w="-2" />
    <EditText id="et_cnt" text="10" inputType="number" w="-1" />
</Row>
<Row gid="advanced_group">
    <TextView id="tv_adv" text="高级间隔(ms)：" w="-2" />
    <SeekBar id="sb_delay" max="5000" progress="1000" w="-1" />
</Row>
<Row>
    <!-- 两个 w="-1" 按钮在同一行精确 50% / 50% 均分 -->
    <Button id="btn_ok" text="保存并启动" w="-1" bg="#2F80ED" textColor="#FFFFFF" />
    <Button id="btn_cancel" text="取消" w="-1" bg="#394256" textColor="#FFFFFF" />
</Row>"##;
                                code_block(
                                    ui,
                                    "<Row> 常见排版技巧（自适应 + 均分 + 分组隐藏）",
                                    row_xml,
                                    false,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 3. 14 种控件速查 ====================
                        if show_sec(
                            3,
                            "控件 TextView Button EditText CheckBox Switch RadioGroup Spinner SeekBar ProgressBar ImageView Line TabView Tab WebView TableView tr td 通用属性 textColor textSize gravity padding visible enable inputType",
                        ) {
                            guide_card(ui, "3. 全部 14 种 XML 控件语法与属性速查", STATUS_GREEN, |ui| {
                                sub_title(ui, "3.1 全 14 种控件明细（含 getData() 返回值类型）");
                                kv_table(
                                    ui,
                                    &[
                                        ("<TextView>", "纯文本标签。属性: text / textColor / textSize / gravity。支持 onClick。示例: <TextView id=\"tv1\" text=\"欢迎使用\" textColor=\"#A7F3D0\" textSize=\"15\" />"),
                                        ("<Button>", "原生圆角按钮。属性: text / bg / textColor / w / h。触发 onClick。示例: <Button id=\"btn_go\" text=\"启动\" w=\"-1\" bg=\"#2F80ED\" textColor=\"#FFFFFF\" />"),
                                        ("<EditText>", "文本输入框（点击自动弹出输入法）。属性: text / hint / inputType=\"text|number|phone|password\"。getData() 返回 string。"),
                                        ("<CheckBox>", "复选框。属性: text / checked=\"true|false\"。getData() 返回 boolean（true/false）。"),
                                        ("<Switch>", "滑动开关。属性: text / checked=\"true|false\"。getData() 返回 boolean（true/false）。"),
                                        ("<RadioGroup>", "单选按钮组。属性: items=\"标准|极速|省电\" / select=\"0\" / orientation=\"horizontal|vertical\"。getData() 返回 0-based 选中索引（0、1、2）。"),
                                        ("<Spinner>", "下拉选择框。属性: items=\"方案一|方案二|方案三\" / select=\"0\"。getData() 返回 0-based 选中索引。"),
                                        ("<SeekBar>", "可拖动滑块。属性: max=\"100\" / progress=\"60\"。拖动实时触发 onChange，getData() 返回当前整数值。"),
                                        ("<ProgressBar>", "水平进度条（只读展示）。属性: max=\"100\" / progress=\"40\" / h=\"18\"。运行中可用 ui.setProgress(id, val, max) 动态刷新。"),
                                        ("<ImageView>", "图片控件。属性: src=\"./res/logo.png\" / w / h（自动查找当前路径、./res/、./资源/、./ui/）。"),
                                        ("<Line>", "水平分割线。属性: w=\"-1\" / h=\"2\" / bg=\"#334155\"。"),
                                        ("<TabView>", "多标签页容器。简写: <TabView id=\"tabs\" tabs=\"基础|高级\" h=\"200\" />；完整嵌套: 在内部写 <Tab id=\"t1\" title=\"基础\"><Row>...</Row></Tab> 可在每个标签页放独立控件！"),
                                        ("<WebView>", "内嵌浏览器。属性: url=\"https://...\" / w=\"-1\" / h=\"360\"。支持 ui.callJs(id, js) 与网页 window.bridge.callLua 双向交互。"),
                                        ("<TableView>", "滚动交互表格。属性: headers=\"ID|名称|状态\" / rows=\"1,签到,完成;2,挂机,运行中\"（也支持 <tr><td> 子标签）+ headerBg / rowBg / rowSelColor / rowHeight 等样式。"),
                                    ],
                                );

                                sub_title(ui, "3.2 所有控件通用属性");
                                kv_table(
                                    ui,
                                    &[
                                        ("id / name", "控件唯一 ID（用于事件绑定、getData() 键名、setText/setVisible 等全部操作）。"),
                                        ("w / h", "宽与高：-1（填满/均分）、-2（自适应内容）、正整数像素（如 240）。"),
                                        ("bg / textColor", "背景色与文字色，支持 \"#RRGGBB\" 或 \"#AARRGGBB\"。"),
                                        ("textSize", "文字大小（单位 sp，默认 14，如 textSize=\"16\"）。"),
                                        ("gravity", "内容对齐：left / right / top / bottom / center / center_h / center_v（可用 | 组合）。"),
                                        ("padding", "内边距（px）：\"12\"（四边）、\"16,8\"（左右,上下）、\"12,8,12,8\"（左上右下）。"),
                                        ("visible", "显隐状态：0（显示）、2（隐藏但占位）、8（完全隐藏不占位 GONE）。"),
                                        ("enable", "是否允许点击/编辑：true / false（禁用时自动变灰不可点）。"),
                                        ("onClick / onChange", "XML 内联事件（填全局 Lua 函数调用，如 onClick=\"startTask()\"）。"),
                                    ],
                                );

                                let tab_table_xml = r#"<!-- TabView 嵌套子页面 + TableView 表格完整写法 -->
<Row>
    <TabView id="main_tabs" w="-1" h="280">
        <Tab id="tab_basic" title="基础配置">
            <Row>
                <CheckBox id="cb_sign" text="自动签到" checked="true" />
                <Switch id="sw_boss" text="自动打BOSS" checked="false" />
            </Row>
            <Row>
                <RadioGroup id="rg_mode" items="普通|极速|省电" select="1" orientation="horizontal" />
            </Row>
        </Tab>
        <Tab id="tab_list" title="任务队列">
            <Row>
                <TableView id="tbl_jobs" headers="序号|任务|状态" rows="1,主线任务,等待;2,日常副本,运行中" w="-1" h="200" />
            </Row>
        </Tab>
    </TabView>
</Row>"#;
                                code_block(
                                    ui,
                                    "高级容器示例：<TabView> 嵌套子页与 <TableView>",
                                    tab_table_xml,
                                    false,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 4. 生命周期 ====================
                        if show_sec(
                            4,
                            "生命周期 加载 显示 销毁 ui.load ui.loadXml ui.showLayout page:show page:destroy page:dismiss page:close page:isShown page:getName",
                        ) {
                            guide_card(ui, "4. Lua 层加载、显示与销毁（生命周期管理）", ACCENT_ICE, |ui| {
                                kv_table(
                                    ui,
                                    &[
                                        ("ui.load(file, [name])", "从 界面/ 目录解析 .ui 文件并构建原生窗口，返回 page, err（此时尚未弹出，方便先 bind 事件和 loadProfile）。"),
                                        ("ui.loadXml(xmlStr, [name])", "直接从 Lua 字符串中的 XML 创建窗口，适合动态拼装界面。"),
                                        ("ui.showLayout(file, ...)", "一步完成 load + show，适合只需展示无需提前设置初始值的简单弹窗。"),
                                        ("page:show([bottom], [x], [y], [title])", "弹出显示窗口。所有参数都可省略（自动沿用 XML <Layout> 中的设置）。"),
                                        ("page:isShown()", "判断窗口当前是否仍处于打开状态（返回 true/false）。最常用于主循环 while page:isShown() do sleep(100) end。"),
                                        ("page:destroy()", "销毁窗口并自动注销该窗口内所有控件的事件回调（别名 page:dismiss() / page:close()）。"),
                                        ("page:getName()", "获取当前布局的唯一名称（即 XML 的 id）。"),
                                    ],
                                );
                                note_box(
                                    ui,
                                    "重要机制：为什么必须有 while page:isShown() do sleep(100) end？",
                                    "AutoPlay 脚本一旦执行到文件末尾，进程就会自然退出，悬浮窗也会随之关闭。sleep() 内部会自动以极低功耗切片轮询并即时派发所有按钮点击、滑块拖动、输入框变化与关闭回调，无需手动写消息循环。",
                                );
                            });
                        }

                        // ==================== 5. 事件绑定 ====================
                        if show_sec(
                            5,
                            "事件 回调 onClick onChange onClose onBack bind 链式 批量 内联",
                        ) {
                            guide_card(ui, "5. 事件绑定（3 种方式任选）", ACCENT_LILAC, |ui| {
                                bullet(ui, "方式 A：批量表绑定 page:bind({...})（最推荐）", "传入一张表，键名就是控件 id！引擎会自动按控件类型绑定：Button/TextView/ImageView 自动绑 onClick；EditText/CheckBox/Switch/RadioGroup/Spinner/SeekBar/TabView/TableView 自动绑 onChange；onClose / onBack 自动绑窗口事件。");
                                bullet(ui, "方式 B：单控件链式绑定", "使用 page:onClick(id, fn)、page:onChange(id, fn)、page:onClose(fn)、page:onBack(fn)，支持连续链式写法。回调签名统一为 function(val, ev, page)。");
                                bullet(ui, "方式 C：XML 内联事件属性", "直接在 XML 控件上写 onClick=\"myStart()\"，触发时会自动调用同名全局 Lua 函数。");

                                let bind_lua = format!(
                                    "local page = ui.load(\"{}\")\n\n-- 方式 A：page:bind 一次性绑定所有控件（最简洁）\npage:bind({{\n    btn_start = function(_, _, p)\n        local d = p:getData()\n        utils.Toast(\"启动成功，关键词=\" .. tostring(d.et_keyword), -1, -1, 1500)\n    end,\n    sw_auto = function(checked)\n        print(\"自动循环开关变为:\", checked)\n    end,\n    sb_speed = function(val)\n        print(\"滑块最新值:\", val)\n    end,\n    rg_mode = function(idx)\n        print(\"单选组选中第\", idx, \"项（0起算）\")\n    end,\n    btn_close = function(_, _, p)\n        p:destroy()\n    end,\n    onClose = function()\n        print(\"用户点击了关闭按钮\")\n    end,\n    onBack = function()\n        print(\"用户按了手机返回键\")\n    end,\n}})\n\npage:show()\nwhile page:isShown() do sleep(100) end",
                                    ui_file
                                );
                                code_block(
                                    ui,
                                    "推荐写法：使用 page:bind() 集中绑定全部交互",
                                    &bind_lua,
                                    true,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 6. 数据读写与动态刷新 ====================
                        if show_sec(
                            6,
                            "读写 数据 getData getText setText getValue setEnable setVisible setRowVisibleByGid setTitle setProgress setBackground TableView addTableViewRow removeTableViewRow callJs",
                        ) {
                            guide_card(ui, "6. 读写表单数据 & 运行时动态修改界面", STATUS_GREEN, |ui| {
                                sub_title(ui, "6.1 page 句柄常用方法");
                                kv_table(
                                    ui,
                                    &[
                                        ("page:getData()", "一次获取全部输入/选择类控件的值表：data.et_xxx（文本）、data.cb_xxx / data.sw_xxx（布尔）、data.rg_xxx / data.sp_xxx（0-based 索引）、data.sb_xxx（数值）。"),
                                        ("page:getText(id) / setText(id, str)", "读取或动态修改 TextView / Button / EditText 等控件的文字。"),
                                        ("page:getValue(id)", "按控件 ID 单独读取当前值字符串。"),
                                        ("page:setEnable(id, bool)", "动态启用/禁用按钮或输入框（例如任务运行中禁用启动按钮防止重复点击）。"),
                                        ("page:setVisible(id, state)", "动态切换单个控件显隐：0 显示 / 2 隐藏占位 / 8 完全隐藏不占位。"),
                                        ("page:setRowVisibleByGid(gid, state)", "按 <Row gid=\"...\"> 批量折叠或展开一整块配置行！"),
                                        ("page:setTitle(text)", "动态修改悬浮窗顶部标题栏文字（如显示当前运行进度）。"),
                                    ],
                                );

                                sub_title(ui, "6.2 进阶动态控制（配合全局 ui.* 接口）");
                                kv_table(
                                    ui,
                                    &[
                                        ("ui.setProgress(id, val, [max])", "实时刷新 ProgressBar 或 SeekBar 的当前进度。"),
                                        ("ui.setBackground(id, color)", "运行时动态修改按钮或文本框背景色（如启动变绿、停止变红）。"),
                                        ("ui.setTextColor(id, color)", "运行时动态修改文字颜色。"),
                                        ("ui.addTableViewRow(id, rowTbl)", "向 TableView 末尾动态追加一行，如 ui.addTableViewRow(\"tbl_jobs\", {\"3\", \"采集\", \"完成\"})。"),
                                        ("ui.removeTableViewRow(id, idx)", "删除 TableView 指定行（0 起算），配合 ui.getTableViewRowCnt(id) 使用。"),
                                        ("ui.getTableViewSelectIndex(id)", "获取表格当前选中行号（未选中返回 -1）。"),
                                        ("ui.callJs(webId, jsCode)", "在 WebView 中执行 JavaScript 代码。"),
                                    ],
                                );

                                let dyn_lua = r#"-- 示例：勾选开关时动态展开/折叠高级设置行，并更新进度条与表格
page:onChange("sw_adv", function(isOn)
    -- 0=显示，8=彻底隐藏不占位
    page:setRowVisibleByGid("advanced_group", isOn and 0 or 8)
end)

-- 动态更新进度条、标题、文字与表格行
page:setTitle("AutoPlay · 执行中 (50%)")
page:setText("tv_status", "正在执行第 3 步...")
ui.setProgress("pb_task", 50, 100)
ui.addTableViewRow("tbl_jobs", { "3", "每日领取", "已完成" })"#;
                                code_block(
                                    ui,
                                    "动态修改界面（分组折叠 / 进度条 / 表格增行）",
                                    dyn_lua,
                                    true,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 7. 配置持久化 ====================
                        if show_sec(
                            7,
                            "持久化 保存 配置 saveProfile loadProfile json 记住参数",
                        ) {
                            guide_card(ui, "7. 配置持久化（自动记住用户上次填写的参数）", ACCENT_ICE, |ui| {
                                bullet(ui, "自动恢复", "调用 page:show() 之前执行 page:loadProfile(path)，即可把上次保存的输入框文字、复选框、开关、单选、下拉、滑块数值一次性全部还原！");
                                bullet(ui, "自动保存", "在点击「开始」按钮或 onClose 回调中执行 page:saveProfile(path)，将当前所有控件值自动序列化保存为 JSON 文件。");

                                let prof_lua = format!(
                                    "local CFG_PATH = \"/sdcard/autoplay_my_config.json\"\nlocal page = ui.load(\"{}\")\n\n-- 启动时自动恢复上次保存的全部界面参数（文件不存在会自动忽略）\npage:loadProfile(CFG_PATH)\n\npage:bind({{\n    btn_start = function(_, _, p)\n        p:saveProfile(CFG_PATH) -- 点启动时自动保存\n        utils.Toast(\"配置已保存\", -1, -1, 1000)\n    end,\n    onClose = function()\n        page:saveProfile(CFG_PATH) -- 关窗口时也自动保存\n    end,\n}})\n\npage:show()\nwhile page:isShown() do sleep(100) end",
                                    ui_file
                                );
                                code_block(
                                    ui,
                                    "开箱即用：配置自动保存与恢复",
                                    &prof_lua,
                                    true,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 8. 多线程实战 ====================
                        if show_sec(
                            8,
                            "多线程 thread.start 卡死 不卡顿 停止 暂停 进度 实战",
                        ) {
                            guide_card(ui, "8. 多线程配合实战（点「开始」不卡死界面！）", STATUS_AMBER, |ui| {
                                note_box(
                                    ui,
                                    "实战黄金原则",
                                    "按钮的 onClick 回调运行在 UI 事件派发线程上。如果直接在 onClick 里写 while true 挂机死循环，界面会无法响应「停止/关闭」按钮！正确做法：主线程只负责展示 UI，耗时脚本逻辑丢给 thread.start(...) 后台线程执行，通过 thread.channel 或标记位安全启停！",
                                );

                                let mt_lua = format!(
                                    "local page = ui.load(\"{}\")\nlocal stopCh = thread.channel(4)\nlocal running = false\n\npage:bind({{\n    btn_start = function(_, _, p)\n        if running then\n            utils.Toast(\"任务已在运行中\", -1, -1, 1000)\n            return\n        end\n        running = true\n        local cfg = p:getData()\n        p:setEnable(\"btn_start\", false)\n        p:setText(\"tv_status\", \"任务运行中...\")\n\n        -- 启动独立子线程执行耗时业务，完全不阻塞 UI 操作！\n        thread.start(function(ch, keyword)\n            for step = 1, 10 do\n                -- 非阻塞检查是否收到停止信号\n                if ch:tryRecv() ~= nil then\n                    ui.setText(\"tv_status\", \"已手动停止\")\n                    return\n                end\n                ui.setText(\"tv_status\", \"执行进度 \" .. step .. \"/10 | \" .. tostring(keyword))\n                ui.setProgress(\"pb_task\", step * 10, 100)\n                sleep(800)\n            end\n            ui.setText(\"tv_status\", \"全部任务完成！\")\n            ui.setEnable(\"btn_start\", true)\n        end, stopCh, cfg.et_keyword)\n    end,\n\n    btn_close = function(_, _, p)\n        if running then\n            stopCh:send(\"stop\")\n            running = false\n        end\n        p:destroy()\n    end,\n\n    onClose = function()\n        if running then stopCh:send(\"stop\") end\n    end,\n}})\n\npage:show()\nwhile page:isShown() do sleep(100) end",
                                    ui_file
                                );
                                code_block(
                                    ui,
                                    "标准生产级模板：UI 主线程 + 后台任务子线程",
                                    &mt_lua,
                                    true,
                                    &mut self.copied_tip,
                                    &mut action,
                                );
                            });
                        }

                        // ==================== 9. 避坑 FAQ ====================
                        if show_sec(
                            9,
                            "FAQ 常见问题 避坑 一闪而过 卡死 同步资源 切换多界面 不生效",
                        ) {
                            guide_card(ui, "9. 常见避坑与排查指南（FAQ）", STATUS_AMBER, |ui| {
                                bullet(ui, "Q1：悬浮窗一闪而过马上消失？", "A：主脚本执行完毕退出导致窗口自动销毁。请在 page:show() 后面加上 while page:isShown() do sleep(100) end。");
                                bullet(ui, "Q2：点按钮后界面卡住、关不掉？", "A：不要在 onClick 回调里直接写长时间 while 循环！请参考第 8 节，用 thread.start(...) 把挂机逻辑放到后台线程，或者在点「确定」后先 page:destroy() 再在主线程往下执行脚本。");
                                bullet(ui, "Q3：如何做「先弹配置界面 → 用户点开始后关闭界面 → 再开始挂机」？", "A：最简单写法：在 btn_start 回调里先把 local cfg = page:getData() 存到外层 local 变量并调用 page:destroy()，然后 while page:isShown() do sleep(100) end 就会自动结束，接着往下用 cfg 执行挂机逻辑即可！");
                                bullet(ui, "Q4：怎么在多个 .ui 界面之间切换？", "A：在 界面/ 文件夹下新建多个 .ui 文件（如 主界面.ui、高级设置.ui），Lua 中分别 ui.load(\"主界面.ui\") 和 ui.load(\"高级设置.ui\")，点击按钮时按需调用 page1:destroy() 和 page2:show()；若只是页签切换，直接用 <TabView> 更省事。");
                                bullet(ui, "Q5：新增的控件（Switch/SeekBar/ProgressBar）或表格数据在真机没显示？", "A：点击 IDE 顶部工具栏的「同步资源」按钮，将最新版的 libautoplay.so、autoplay.dex 与 autoplay-uihost.apk 推送到手机即可。");
                            });
                        }

                        ui.add_space(24.0);
                    });
            });

        action
    }
}

// ==================== 排版辅助组件 ====================

fn guide_card(ui: &mut egui::Ui, title: &str, accent: Color32, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(GLASS_CARD)
        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let (bar, _) = ui.allocate_exact_size(Vec2::new(4.0, 16.0), egui::Sense::hover());
                ui.painter().rect_filled(bar, CornerRadius::same(2), accent);
                ui.add_space(6.0);
                ui.label(RichText::new(title).size(13.5).strong().color(TEXT_BRIGHT));
            });
            ui.add_space(8.0);
            body(ui);
        });
}

fn sub_title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(12.0).strong().color(ACCENT_ICE));
    ui.add_space(2.0);
}

fn bullet(ui: &mut egui::Ui, title: &str, desc: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new("•").size(12.0).color(ACCENT_ICE));
        ui.label(RichText::new(format!("{}: ", title)).size(11.8).strong().color(TEXT_BRIGHT));
        ui.label(RichText::new(desc).size(11.8).color(TEXT_PRIMARY));
    });
}

fn note_box(ui: &mut egui::Ui, title: &str, text: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 22))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(245, 158, 11, 80)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.label(RichText::new(format!("💡 {}", title)).size(11.5).strong().color(STATUS_AMBER));
            ui.add_space(2.0);
            ui.label(RichText::new(text).size(11.3).color(TEXT_PRIMARY));
        });
}

fn kv_table(ui: &mut egui::Ui, rows: &[(&str, &str)]) {
    egui::Frame::NONE
        .fill(GLASS_INPUT)
        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            for (idx, (k, v)) in rows.iter().enumerate() {
                if idx > 0 {
                    let (sep, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), 1.0),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(sep, 0.0, HAIRLINE);
                }
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(220.0, 18.0),
                        egui::Layout::left_to_right(egui::Align::TOP),
                        |ui| {
                            ui.label(RichText::new(*k).monospace().size(11.2).strong().color(ACCENT_ICE));
                        },
                    );
                    ui.add(
                        egui::Label::new(RichText::new(*v).size(11.4).color(TEXT_PRIMARY))
                            .wrap(),
                    );
                });
            }
        });
}

fn code_block(
    ui: &mut egui::Ui,
    caption: &str,
    code: &str,
    is_lua: bool,
    copied_tip: &mut Option<String>,
    action: &mut StaticUiGuideAction,
) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(13, 17, 25))
        .stroke(Stroke::new(1.0_f32, GLASS_BORDER_STRONG))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(caption).size(11.0).strong().color(TEXT_SECONDARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_lua
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new("插入到 Lua").size(10.5).color(ACCENT_LILAC),
                                )
                                .fill(GLASS_CARD)
                                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                                .corner_radius(CornerRadius::same(4)),
                            )
                            .clicked()
                    {
                        *action = StaticUiGuideAction::InsertLuaCode(code.to_string());
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("复制代码").size(10.5).color(ACCENT_ICE),
                            )
                            .fill(GLASS_CARD)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(code.to_string());
                        *copied_tip = Some(format!("✓ 已复制：{}", caption));
                    }
                });
            });
            ui.add_space(4.0);
            let (sep, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(sep, 0.0, HAIRLINE);
            ui.add_space(4.0);

            if is_lua {
                let job = highlight_lua(code, 11.5);
                ui.add(egui::Label::new(job).selectable(true));
            } else {
                ui.add(
                    egui::Label::new(
                        RichText::new(code)
                            .monospace()
                            .size(11.2)
                            .color(Color32::from_rgb(203, 213, 225)),
                    )
                    .selectable(true),
                );
            }
        });
}
