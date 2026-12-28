use crate::core::packager::{
    detect_used_modules, find_ndk_clang, sanitize_binary_prefix, validate_package_name,
    ApkPackConfig, CompileMode, DetectedModules, PackConfig, PackRequest, ALL_ABIS,
    PLATFORM_SO_SPECS,
};
use crate::core::project::ProjectContext;
use crate::core::state::resolve_abi_dist_dir;
use crate::ui::icons::{icon_button, Icon};
use crate::ui::theme::{
    self, rgba, ACCENT_ICE, BG_ELEVATED, GLASS_ACTIVE, GLASS_BORDER, GLASS_BORDER_STRONG,
    GLASS_CARD, GLASS_HOVER, GLASS_INPUT, HAIRLINE, RUN_FILL, RUN_FILL_HOVER, STATUS_AMBER,
    STATUS_GREEN, STATUS_RED, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Margin, Order, Pos2, RichText, Sense, Shadow, Stroke,
    Vec2,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackMode {
    Binary,
    Apk,
}

pub struct BuildProjectModal {
    pub open: bool,
    pub mode: PackMode,

    // 共用配置
    pub selected_abis: BTreeSet<String>,
    pub selected_sos: BTreeSet<String>,
    pub detected: DetectedModules,
    pub include_ppocr_v5: bool,
    pub include_ppocr_v6: bool,
    pub compile_bytecode: bool,
    pub compile_mode: CompileMode,
    pub ollvm_obfuscate: bool,
    pub custom_clang_path: String,
    pub output_dir: String,

    // 二进制模式专属
    pub embed_deps: bool,
    pub binary_prefix: String,

    // APK 模式专属（应用信息 + 应用行为）
    pub app_name: String,
    pub package_name: String,
    pub icon_path: String,
    pub auto_run: bool,
    pub record_log: bool,
    pub show_floating_ball: bool,
    pub activation_waiting_text: String,

    pub error_msg: Option<String>,
}

impl Default for BuildProjectModal {
    fn default() -> Self {
        let mut abis = BTreeSet::new();
        abis.insert("arm64-v8a".to_string());
        abis.insert("x86_64".to_string());
        let mut sos = BTreeSet::new();
        sos.insert("libautoplay_sys.so".to_string());
        Self {
            open: false,
            mode: PackMode::Binary,
            selected_abis: abis,
            selected_sos: sos,
            detected: DetectedModules::default(),
            include_ppocr_v5: false,
            include_ppocr_v6: false,
            compile_bytecode: true,
            compile_mode: CompileMode::AotNative,
            ollvm_obfuscate: false,
            custom_clang_path: String::new(),
            output_dir: String::new(),
            embed_deps: true,
            binary_prefix: "MyAutoProject".to_string(),
            app_name: "AutoPlay助手".to_string(),
            package_name: "com.autoplay.demo".to_string(),
            icon_path: String::new(),
            auto_run: false,
            record_log: false,
            show_floating_ball: true,
            activation_waiting_text: "等待激活".to_string(),
            error_msg: None,
        }
    }
}

impl BuildProjectModal {
    pub fn open_for_project(&mut self, repo_root: &Path, project: Option<&ProjectContext>) {
        self.open = true;
        self.error_msg = None;

        self.detected = detect_used_modules(project);
        self.selected_sos = self.detected.sos.clone();
        self.include_ppocr_v5 = self.detected.ppocr_v5;
        self.include_ppocr_v6 = self.detected.ppocr_v6;

        if self.selected_abis.is_empty() {
            self.selected_abis.insert("arm64-v8a".to_string());
            self.selected_abis.insert("x86_64".to_string());
        }

        if let Some(p) = project {
            let safe = sanitize_binary_prefix(&p.manifest.name);
            self.binary_prefix = safe.clone();
            self.app_name = p.manifest.name.clone();
            let pkg_suffix: String = safe
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
                .to_lowercase();
            let valid_suffix = if pkg_suffix.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
                pkg_suffix
            } else {
                format!("app{}", pkg_suffix)
            };
            self.package_name = format!("com.autoplay.{}", valid_suffix);
            self.output_dir = p.root.join("build").to_string_lossy().to_string();
        } else {
            self.binary_prefix = "autoplay_app".to_string();
            self.app_name = "AutoPlay助手".to_string();
            self.package_name = "com.autoplay.demo".to_string();
            self.output_dir = repo_root.join("build").to_string_lossy().to_string();
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, repo_root: &Path) -> Option<PackRequest> {
        if !self.open {
            return None;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = false;
            return None;
        }

        let mut confirmed: Option<PackRequest> = None;
        let screen = ctx.screen_rect();

        // 1. 半透明遮罩
        egui::Area::new(egui::Id::new("build_modal_backdrop"))
            .order(Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(r, 0.0, rgba(0, 0, 0, 155));
            });

        // 2. 居中液态玻璃配置窗
        let modal_w = 620.0;
        let max_body_h = (screen.height() - 190.0).clamp(340.0, 580.0);
        egui::Area::new(egui::Id::new("build_modal_dialog"))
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
                        color: rgba(0, 0, 0, 145),
                    })
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_width(modal_w);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        // 标题栏 + 二进制 / APK 模式切换胶囊
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(18, 13))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new("项目打包配置")
                                                .size(15.0)
                                                .strong()
                                                .color(TEXT_BRIGHT),
                                        );
                                        ui.add_space(2.0);
                                        let sub = match self.mode {
                                            PackMode::Binary => "支持完整自解压二进制或极简热更新二进制，输出至当前项目 build/ 目录",
                                            PackMode::Apk => "打包为可独立安装的 Android APK，自定义名称/包名/图标与运行行为",
                                        };
                                        ui.label(RichText::new(sub).size(11.0).color(TEXT_MUTED));
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::TOP),
                                        |ui| {
                                            if icon_button(ui, Icon::Close, 24.0, false, "关闭").clicked() {
                                                self.open = false;
                                            }
                                        },
                                    );
                                });

                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    for (m, label) in [
                                        (PackMode::Binary, "打包为二进制"),
                                        (PackMode::Apk, "打包为 APK"),
                                    ] {
                                        let active = self.mode == m;
                                        let (r, resp) = ui.allocate_exact_size(Vec2::new(124.0, 29.0), Sense::click());
                                        theme::paint_glass_pill(
                                            ui.painter(),
                                            r,
                                            if active {
                                                RUN_FILL
                                            } else if resp.hovered() {
                                                GLASS_HOVER
                                            } else {
                                                GLASS_CARD
                                            },
                                            if active { GLASS_BORDER_STRONG } else { HAIRLINE },
                                            8,
                                            active,
                                        );
                                        let col = if active { Color32::WHITE } else { TEXT_PRIMARY };
                                        let g = ui.painter().layout_no_wrap(
                                            label.to_string(),
                                            egui::FontId::proportional(12.0),
                                            col,
                                        );
                                        ui.painter().galley(r.center() - g.size() * 0.5, g, col);
                                        if resp.clicked() {
                                            self.mode = m;
                                            self.error_msg = None;
                                        }
                                    }
                                });
                            });

                        let sep = ui.allocate_exact_size(Vec2::new(modal_w, 1.0), Sense::hover()).0;
                        ui.painter().rect_filled(sep, 0.0, HAIRLINE);

                        // 可滚动表单主体
                        egui::ScrollArea::vertical()
                            .id_salt("build_modal_scroll")
                            .max_height(max_body_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(18, 14))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.y = 12.0;

                                        match self.mode {
                                            PackMode::Binary => self.render_binary_form(ui, modal_w, repo_root),
                                            PackMode::Apk => self.render_apk_form(ui, modal_w, repo_root),
                                        }

                                        // 公共：输出目录设置（默认 <项目目录>/build）
                                        self.render_output_dir_row(ui);

                                        if let Some(err) = &self.error_msg {
                                            ui.label(RichText::new(err).size(11.5).color(STATUS_RED));
                                        }
                                    });
                            });

                        let sep2 = ui.allocate_exact_size(Vec2::new(modal_w, 1.0), Sense::hover()).0;
                        ui.painter().rect_filled(sep2, 0.0, HAIRLINE);

                        // 底部操作按钮
                        egui::Frame::NONE
                            .inner_margin(Margin::symmetric(18, 12))
                            .show(ui, |ui| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let btn_label = match self.mode {
                                        PackMode::Binary => format!("开始打包 ({} 架构)", self.selected_abis.len()),
                                        PackMode::Apk => "开始打包 APK".to_string(),
                                    };
                                    let (ok_r, ok_resp) = ui.allocate_exact_size(Vec2::new(124.0, 29.0), Sense::click());
                                    ui.painter().rect_filled(
                                        ok_r,
                                        CornerRadius::same(8),
                                        if ok_resp.hovered() { RUN_FILL_HOVER } else { RUN_FILL },
                                    );
                                    let ok_g = ui.painter().layout_no_wrap(
                                        btn_label,
                                        egui::FontId::proportional(12.0),
                                        Color32::WHITE,
                                    );
                                    ui.painter().galley(ok_r.center() - ok_g.size() * 0.5, ok_g, Color32::WHITE);

                                    ui.add_space(6.0);

                                    let (cancel_r, cancel_resp) = ui.allocate_exact_size(Vec2::new(72.0, 29.0), Sense::click());
                                    theme::paint_glass_pill(
                                        ui.painter(),
                                        cancel_r,
                                        if cancel_resp.hovered() { GLASS_HOVER } else { GLASS_CARD },
                                        GLASS_BORDER,
                                        8,
                                        false,
                                    );
                                    let c_g = ui.painter().layout_no_wrap(
                                        "取消".to_string(),
                                        egui::FontId::proportional(12.0),
                                        TEXT_PRIMARY,
                                    );
                                    ui.painter().galley(cancel_r.center() - c_g.size() * 0.5, c_g, TEXT_PRIMARY);

                                    if cancel_resp.clicked() {
                                        self.open = false;
                                    }

                                    if ok_resp.clicked() {
                                        confirmed = self.validate_and_build_request();
                                    }
                                });
                            });
                    });

                let r = frame_resp.response.rect;
                ui.painter().line_segment(
                    [Pos2::new(r.left() + 18.0, r.top() + 0.8), Pos2::new(r.right() - 18.0, r.top() + 0.8)],
                    Stroke::new(1.0_f32, rgba(255, 255, 255, 72)),
                );
            });

        confirmed
    }

    fn render_compile_mode_card(&mut self, ui: &mut egui::Ui) {
        let custom_opt = if self.custom_clang_path.trim().is_empty() {
            None
        } else {
            Some(Path::new(self.custom_clang_path.trim()))
        };
        let clang_found = find_ndk_clang(custom_opt);

        egui::Frame::NONE
            .fill(rgba(56, 189, 248, 12))
            .stroke(Stroke::new(1.0_f32, rgba(56, 189, 248, 55)))
            .corner_radius(CornerRadius::same(9))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("编译引擎（方案 3 · 调试走 LuaJIT，打包可彻底脱离虚拟机）")
                            .size(11.8)
                            .strong()
                            .color(TEXT_BRIGHT),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.radio_value(
                        &mut self.compile_mode,
                        CompileMode::AotNative,
                        RichText::new("⚡ 零虚拟机原生 AOT（推荐 · 符号混淆 + 字符串加密 + 加密 API 调用）")
                            .size(11.3)
                            .color(TEXT_BRIGHT),
                    );
                    ui.radio_value(
                        &mut self.compile_mode,
                        CompileMode::LuaJitBytecode,
                        RichText::new("📦 LuaJIT 字节码外壳（快速兼容模式）")
                            .size(11.3)
                            .color(TEXT_SECONDARY),
                    );
                });

                if self.compile_mode == CompileMode::AotNative {
                    ui.horizontal(|ui| {
                        if let Some(ref cp) = clang_found {
                            ui.label(
                                RichText::new(format!("✓ 已就绪 Clang++: {}", cp.display()))
                                    .size(10.2)
                                    .color(STATUS_GREEN),
                            );
                        } else {
                            ui.label(
                                RichText::new("⚠ 未检测到 NDK Clang++，请指定 clang++.exe 或切换为 LuaJIT 字节码")
                                    .size(10.2)
                                    .color(STATUS_AMBER),
                            );
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut self.ollvm_obfuscate,
                            RichText::new("启用高强度多态 VMP 防逆向（随机指令集虚拟机 + 滚动流加密 + 静默反调试密钥 + 抹除 ELF 节表 + 随机二进制封装）")
                                .size(10.8)
                                .color(TEXT_PRIMARY),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("自定义 Clang/OLLVM:").size(10.5).color(TEXT_SECONDARY));
                        let btn_w = 68.0;
                        egui::Frame::NONE
                            .fill(GLASS_INPUT)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(6, 4))
                            .show(ui, |ui| {
                                ui.set_width((ui.available_width() - btn_w - 10.0).max(160.0));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.custom_clang_path)
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("留空自动使用本机 Android NDK Clang++"),
                                );
                            });
                        if ui.add_sized([btn_w, 24.0], egui::Button::new("浏览...")).clicked() {
                            if let Some(f) = rfd::FileDialog::new()
                                .set_title("选择 Clang++ / OLLVM 编译器")
                                .add_filter("可执行文件", &["exe"])
                                .pick_file()
                            {
                                self.custom_clang_path = f.to_string_lossy().to_string();
                            }
                        }
                    });
                }
            });
    }

    fn render_binary_form(&mut self, ui: &mut egui::Ui, modal_w: f32, repo_root: &Path) {
        // 0. 方案 3 编译引擎选择
        self.render_compile_mode_card(ui);

        // 1. 架构勾选
        self.render_abi_selector(ui, modal_w, repo_root, "1. 选择目标 Android 架构");

        // 2. 独立复选框：是否将依赖文件及项目资源/界面/动态库嵌入二进制
        egui::Frame::NONE
            .fill(if self.embed_deps { rgba(64, 156, 255, 16) } else { rgba(245, 158, 11, 16) })
            .stroke(Stroke::new(
                1.0_f32,
                if self.embed_deps { rgba(100, 180, 255, 60) } else { rgba(245, 158, 11, 70) },
            ))
            .corner_radius(CornerRadius::same(9))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.checkbox(
                    &mut self.embed_deps,
                    RichText::new("将依赖文件嵌入二进制（DEX + UIHost APK + 平台 .so + 项目资源/界面/动态库）")
                        .size(12.0)
                        .strong()
                        .color(TEXT_BRIGHT),
                );
                ui.add_space(3.0);
                if self.embed_deps {
                    ui.label(
                        RichText::new("已勾选：静态裁剪链接 libc++(-Oz) 并将 autoplay.dex、autoplay-uihost.apk、libautoplay.so、所选 .so 以及本项目的 资源/(含 .rc)、界面/(.ui)、动态库/(用户 .so) 全部内嵌进单个二进制，新机零依赖自动释放运行。")
                            .size(10.8)
                            .color(ACCENT_ICE),
                    );
                } else {
                    ui.label(
                        RichText::new("精简热更新模式：自动拆出 libc++_shared.so 动态链接（体积降至 ~200KB 级），不嵌入 DEX/APK/.so，运行时通过 RPATH 自动复用设备 /data/local/tmp/autoplay/ 已有运行库（请先点「同步资源」）。")
                            .size(10.8)
                            .color(STATUS_AMBER),
                    );
                }
            });

        // 3. 当勾选内嵌依赖时，展示 .so 勾选列表
        if self.embed_deps {
            self.render_so_selector(ui, modal_w, repo_root, "2. 选择内嵌平台原生 .so 模块（已按项目代码自动识别）");
        } else if self.compile_mode == CompileMode::LuaJitBytecode {
            ui.checkbox(&mut self.compile_bytecode, "编译 Lua 为 LuaJIT 字节码（防源码明文泄露）");
        }

        // 4. 文件名前缀
        ui.horizontal(|ui| {
            ui.label(RichText::new("输出文件名前缀").size(11.5).strong().color(TEXT_PRIMARY));
            egui::Frame::NONE
                .fill(GLASS_INPUT)
                .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(180.0);
                    ui.add(egui::TextEdit::singleline(&mut self.binary_prefix).frame(false).desired_width(f32::INFINITY));
                });
            let suffix = if self.embed_deps { "" } else { "_hotfix" };
            ui.label(
                RichText::new(format!("示例: {}_arm64-v8a{}", sanitize_binary_prefix(&self.binary_prefix), suffix))
                    .monospace()
                    .size(10.5)
                    .color(TEXT_MUTED),
            );
        });
    }

    fn render_apk_form(&mut self, ui: &mut egui::Ui, modal_w: f32, repo_root: &Path) {
        // 0. 方案 3 编译引擎选择
        self.render_compile_mode_card(ui);

        // 1. 应用信息卡片（应用名称、应用包名、应用图标）
        egui::Frame::NONE
            .fill(rgba(255, 255, 255, 6))
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(RichText::new("1. 应用信息").size(12.0).strong().color(TEXT_BRIGHT));

                // 应用名称 + 应用包名（双列）
                ui.horizontal(|ui| {
                    let half_w = (ui.available_width() - 12.0) * 0.5;
                    ui.vertical(|ui| {
                        ui.set_width(half_w);
                        ui.label(RichText::new("应用名称").size(11.0).color(TEXT_SECONDARY));
                        egui::Frame::NONE
                            .fill(GLASS_INPUT)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.app_name)
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("例如：我的自动化助手"),
                                );
                            });
                    });
                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        ui.set_width(half_w);
                        ui.label(RichText::new("应用包名").size(11.0).color(TEXT_SECONDARY));
                        egui::Frame::NONE
                            .fill(GLASS_INPUT)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.package_name)
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("例如：com.autoplay.mybot"),
                                );
                            });
                    });
                });

                // 应用图标
                ui.vertical(|ui| {
                    ui.label(RichText::new("应用图标（PNG / JPG，留空自动生成默认图标）").size(11.0).color(TEXT_SECONDARY));
                    ui.horizontal(|ui| {
                        let btn_w = 88.0;
                        egui::Frame::NONE
                            .fill(GLASS_INPUT)
                            .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_width((ui.available_width() - btn_w - 64.0).max(180.0));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.icon_path)
                                        .frame(false)
                                        .desired_width(f32::INFINITY)
                                        .hint_text("留空使用默认 AutoPlay 图标"),
                                );
                            });
                        if ui.add_sized([btn_w, 26.0], egui::Button::new("选择图标...")).clicked() {
                            if let Some(f) = rfd::FileDialog::new()
                                .set_title("选择应用图标")
                                .add_filter("图片文件", &["png", "jpg", "jpeg"])
                                .pick_file()
                            {
                                self.icon_path = f.to_string_lossy().to_string();
                            }
                        }
                        if !self.icon_path.is_empty() && ui.add_sized([52.0, 26.0], egui::Button::new("清空")).clicked() {
                            self.icon_path.clear();
                        }
                    });
                });
            });

        // 2. 应用行为卡片
        egui::Frame::NONE
            .fill(rgba(255, 255, 255, 6))
            .stroke(Stroke::new(1.0_f32, HAIRLINE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(RichText::new("2. 应用行为").size(12.0).strong().color(TEXT_BRIGHT));

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(16.0, 6.0);
                    ui.checkbox(&mut self.auto_run, "App 打开后自动运行脚本");
                    ui.checkbox(&mut self.record_log, "默认开启日志记录模式");
                    ui.checkbox(&mut self.show_floating_ball, "显示悬浮球");
                });

                ui.vertical(|ui| {
                    ui.label(RichText::new("激活提示文本（等待激活时显示的提示字符）").size(11.0).color(TEXT_SECONDARY));
                    egui::Frame::NONE
                        .fill(GLASS_INPUT)
                        .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.activation_waiting_text)
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("等待激活"),
                            );
                        });
                });
            });

        // 3. APK 内置架构与 .so 依赖（自动全量内嵌项目 资源/界面/动态库）
        ui.label(
            RichText::new("✓ APK 打包将自动内嵌：DEX + UIHost APK + libautoplay.so + 所选 .so + 本项目的 资源/(含 .rc)、界面/(.ui)、动态库/(用户 .so)")
                .size(10.8)
                .color(STATUS_GREEN),
        );
        self.render_abi_selector(ui, modal_w, repo_root, "3. 选择 APK 内置架构（推荐按需勾选以控制包体）");
        self.render_so_selector(ui, modal_w, repo_root, "4. 选择内置平台原生 .so 模块");
    }

    fn render_abi_selector(&mut self, ui: &mut egui::Ui, modal_w: f32, repo_root: &Path, title: &str) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(12.0).strong().color(TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("仅 64 位").clicked() {
                        self.selected_abis.clear();
                        self.selected_abis.insert("arm64-v8a".to_string());
                        self.selected_abis.insert("x86_64".to_string());
                    }
                    if ui.small_button("全选 4 架构").clicked() {
                        for (abi, _) in ALL_ABIS {
                            self.selected_abis.insert((*abi).to_string());
                        }
                    }
                });
            });

            egui::Grid::new(format!("abi_grid_{}", title))
                .num_columns(2)
                .spacing(Vec2::new(10.0, 7.0))
                .show(ui, |ui| {
                    let cell_w = (modal_w - 46.0) * 0.5;
                    for (idx, (abi, desc)) in ALL_ABIS.iter().enumerate() {
                        let checked = self.selected_abis.contains(*abi);
                        let shell_ok = resolve_abi_dist_dir(repo_root, abi).join("autoplay").exists();

                        egui::Frame::NONE
                            .fill(if checked { GLASS_ACTIVE } else { GLASS_CARD })
                            .stroke(Stroke::new(1.0_f32, if checked { GLASS_BORDER_STRONG } else { HAIRLINE }))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(9, 7))
                            .show(ui, |ui| {
                                ui.set_width(cell_w - 18.0);
                                let mut val = checked;
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut val, "").changed() {
                                        if val {
                                            self.selected_abis.insert((*abi).to_string());
                                        } else {
                                            self.selected_abis.remove(*abi);
                                        }
                                        self.error_msg = None;
                                    }
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(*abi)
                                                    .monospace()
                                                    .strong()
                                                    .size(12.0)
                                                    .color(if checked { TEXT_BRIGHT } else { TEXT_PRIMARY }),
                                            );
                                            if !shell_ok {
                                                ui.label(RichText::new("(缺少基础壳)").size(10.0).color(STATUS_RED));
                                            }
                                        });
                                        ui.label(RichText::new(*desc).size(10.2).color(TEXT_MUTED));
                                    });
                                });
                            });

                        if idx % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
        });
    }

    fn render_so_selector(&mut self, ui: &mut egui::Ui, modal_w: f32, repo_root: &Path, title: &str) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(12.0).strong().color(TEXT_PRIMARY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("全选常用").clicked() {
                        for spec in PLATFORM_SO_SPECS {
                            if !spec.needs_ncnn && spec.file != "libncnn.so" {
                                self.selected_sos.insert(spec.file.to_string());
                            }
                        }
                    }
                    if ui.small_button("全部勾选").clicked() {
                        for spec in PLATFORM_SO_SPECS {
                            self.selected_sos.insert(spec.file.to_string());
                        }
                    }
                });
            });

            let sample_abi = self.selected_abis.iter().next().map(|s| s.as_str()).unwrap_or("arm64-v8a");
            let sample_dir = resolve_abi_dist_dir(repo_root, sample_abi);

            egui::Grid::new(format!("so_grid_{}", title))
                .num_columns(2)
                .spacing(Vec2::new(10.0, 6.0))
                .show(ui, |ui| {
                    let cell_w = (modal_w - 46.0) * 0.5;
                    for (idx, spec) in PLATFORM_SO_SPECS.iter().enumerate() {
                        let checked = self.selected_sos.contains(spec.file);
                        let auto_used = self.detected.sos.contains(spec.file);
                        let size_kb = std::fs::metadata(sample_dir.join(spec.file))
                            .map(|m| m.len() as f64 / 1024.0)
                            .unwrap_or(0.0);
                        let size_str = if size_kb >= 1024.0 {
                            format!("{:.1} MB", size_kb / 1024.0)
                        } else if size_kb > 0.0 {
                            format!("{:.0} KB", size_kb)
                        } else {
                            String::new()
                        };

                        egui::Frame::NONE
                            .fill(if checked { rgba(255, 255, 255, 12) } else { GLASS_CARD })
                            .stroke(Stroke::new(1.0_f32, if checked { GLASS_BORDER_STRONG } else { HAIRLINE }))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.set_width(cell_w - 16.0);
                                let mut val = checked;
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut val, "").changed() {
                                        if val {
                                            self.selected_sos.insert(spec.file.to_string());
                                            if spec.needs_ncnn {
                                                self.selected_sos.insert("libncnn.so".to_string());
                                            }
                                        } else {
                                            self.selected_sos.remove(spec.file);
                                        }
                                    }
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(spec.label)
                                                    .size(11.3)
                                                    .strong()
                                                    .color(if checked { TEXT_BRIGHT } else { TEXT_PRIMARY }),
                                            );
                                            if auto_used {
                                                ui.label(RichText::new("已用到").size(9.5).color(STATUS_GREEN));
                                            }
                                            if !size_str.is_empty() {
                                                ui.label(RichText::new(&size_str).monospace().size(9.5).color(TEXT_MUTED));
                                            }
                                        });
                                        ui.label(RichText::new(spec.hint).size(9.8).color(TEXT_MUTED));
                                    });
                                });
                            });

                        if idx % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });

            ui.horizontal_wrapped(|ui| {
                if self.compile_mode == CompileMode::LuaJitBytecode {
                    ui.checkbox(&mut self.compile_bytecode, "编译 Lua 为 LuaJIT 字节码（防源码明文泄露）");
                }
                if self.selected_sos.contains("libautoplay_ppocr.so") {
                    ui.checkbox(&mut self.include_ppocr_v6, "内嵌 PP-OCRv6 模型");
                    ui.checkbox(&mut self.include_ppocr_v5, "内嵌 PP-OCRv5 模型");
                }
            });
        });
    }

    fn render_output_dir_row(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new("输出目录（默认当前项目目录/build）").size(11.5).strong().color(TEXT_PRIMARY));
            ui.horizontal(|ui| {
                let browse_w = 88.0;
                egui::Frame::NONE
                    .fill(GLASS_INPUT)
                    .stroke(Stroke::new(1.0_f32, GLASS_BORDER))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - browse_w - 8.0).max(200.0));
                        ui.add(egui::TextEdit::singleline(&mut self.output_dir).frame(false).desired_width(f32::INFINITY));
                    });
                if ui.add_sized([browse_w, 26.0], egui::Button::new("选择目录...")).clicked() {
                    let mut dlg = rfd::FileDialog::new().set_title("选择打包输出目录");
                    let cur = PathBuf::from(self.output_dir.trim());
                    if cur.exists() {
                        dlg = dlg.set_directory(&cur);
                    }
                    if let Some(folder) = dlg.pick_folder() {
                        self.output_dir = folder.to_string_lossy().to_string();
                    }
                }
            });
        });
    }

    fn validate_and_build_request(&mut self) -> Option<PackRequest> {
        if self.selected_abis.is_empty() {
            self.error_msg = Some("请至少勾选 1 个目标 Android 架构".to_string());
            return None;
        }
        if self.output_dir.trim().is_empty() {
            self.error_msg = Some("请指定打包输出目录".to_string());
            return None;
        }
        let abis: Vec<String> = ALL_ABIS
            .iter()
            .filter(|(a, _)| self.selected_abis.contains(*a))
            .map(|(a, _)| (*a).to_string())
            .collect();

        let custom_clang_path = if self.custom_clang_path.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.custom_clang_path.trim()))
        };

        match self.mode {
            PackMode::Binary => {
                self.open = false;
                self.error_msg = None;
                Some(PackRequest::Binary(PackConfig {
                    abis,
                    embed_deps: self.embed_deps,
                    selected_sos: self.selected_sos.clone(),
                    include_ppocr_v5: self.embed_deps
                        && self.include_ppocr_v5
                        && self.selected_sos.contains("libautoplay_ppocr.so"),
                    include_ppocr_v6: self.embed_deps
                        && self.include_ppocr_v6
                        && self.selected_sos.contains("libautoplay_ppocr.so"),
                    compile_bytecode: self.compile_bytecode,
                    compile_mode: self.compile_mode,
                    ollvm_obfuscate: self.ollvm_obfuscate,
                    custom_clang_path,
                    output_dir: PathBuf::from(self.output_dir.trim()),
                    binary_prefix: self.binary_prefix.clone(),
                }))
            }
            PackMode::Apk => {
                if self.app_name.trim().is_empty() {
                    self.error_msg = Some("请填写应用名称".to_string());
                    return None;
                }
                if let Err(e) = validate_package_name(&self.package_name) {
                    self.error_msg = Some(e);
                    return None;
                }
                let icon_trimmed = self.icon_path.trim();
                let icon_path = if icon_trimmed.is_empty() {
                    None
                } else {
                    let p = PathBuf::from(icon_trimmed);
                    if !p.exists() || !p.is_file() {
                        self.error_msg = Some(format!("图标文件不存在: {}", icon_trimmed));
                        return None;
                    }
                    Some(p)
                };
                self.open = false;
                self.error_msg = None;
                Some(PackRequest::Apk(ApkPackConfig {
                    app_name: self.app_name.trim().to_string(),
                    package_name: self.package_name.trim().to_string(),
                    icon_path,
                    auto_run: self.auto_run,
                    record_log: self.record_log,
                    show_floating_ball: self.show_floating_ball,
                    activation_waiting_text: if self.activation_waiting_text.trim().is_empty() {
                        "等待激活".to_string()
                    } else {
                        self.activation_waiting_text.trim().to_string()
                    },
                    abis,
                    selected_sos: self.selected_sos.clone(),
                    include_ppocr_v5: self.include_ppocr_v5
                        && self.selected_sos.contains("libautoplay_ppocr.so"),
                    include_ppocr_v6: self.include_ppocr_v6
                        && self.selected_sos.contains("libautoplay_ppocr.so"),
                    compile_bytecode: self.compile_bytecode,
                    compile_mode: self.compile_mode,
                    ollvm_obfuscate: self.ollvm_obfuscate,
                    custom_clang_path,
                    output_dir: PathBuf::from(self.output_dir.trim()),
                }))
            }
        }
    }
}
