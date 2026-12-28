mod ai_bridge;
mod editor_area;
mod sidebar;
mod titlebar;
mod workbench;

use crate::core::adb::{self, DeviceInfo};
use crate::core::ai_agent::{self, AiRunRequest, ChatMessage, ChatRole, FileChangeStatus};
use crate::core::lua_lsp::{self, DiagSeverity, DiagnosticItem, LspEvent, LuaLspClient};
use crate::core::packager::{self, PackRequest};
use crate::core::project::{
    self, ProjectContext, DIR_LIBS, DIR_RESOURCES, DIR_SCRIPTS, DIR_UI, PROJECT_MANIFEST,
    TARGET_ABIS,
};
use crate::core::rc_archive::{self, RcArchive};
use crate::core::runner::{self, IdeEvent, LogEntry, LogStream, RunningTaskHandle};
use crate::core::snippets::{self, ApiEntry};
use crate::core::state::{detect_repo_root, now_hms};
use crate::core::workspace::{self, FileNode, WorkspaceInfo};
use crate::ui::ai_assistant::{AiAssistantState, AiPanelAction};
use crate::ui::build_modal::BuildProjectModal;
use crate::ui::color_assistant::{ColorAssistantAction, ColorAssistantState};
use crate::ui::editor::{self, EditorAssistState, TabUndoState};
use crate::ui::guide::{self, GuideAction, GuideState};
use crate::ui::icons::{activity_bar_button, icon_button, paint_icon, window_control_button, Icon};
use crate::ui::inspector::InspectorState;
use crate::ui::lua_highlight::highlight_lua;
use crate::ui::node_assistant::{NodeAssistantAction, NodeAssistantState};
use crate::ui::project_modal::NewProjectModal;
use crate::ui::rc_viewer::{RcViewerAction, RcViewerState};
use crate::ui::static_ui_guide::{StaticUiGuideAction, StaticUiGuideState};
use crate::ui::ui_designer::{UiDesignerAction, UiDesignerState};
use crate::ui::theme::{
    self, rgba, ACCENT_ICE, ACCENT_LILAC, BG_EDITOR, BG_SIDEBAR, GLASS_ACTIVE, GLASS_BORDER,
    GLASS_BORDER_STRONG, GLASS_CAPSULE, GLASS_CARD, GLASS_HOVER, GLASS_INPUT, GLASS_SPECULAR,
    HAIRLINE, RUN_FILL, RUN_FILL_HOVER, STATUS_AMBER, STATUS_GREEN, STATUS_RED, STOP_FILL,
    STOP_FILL_HOVER, TEXT_BRIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Margin, PointerButton, Pos2, Rect, ResizeDirection,
    RichText, Sense, Stroke, Vec2, ViewportCommand,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarMode {
    Explorer,
    Api,
    Build,
    Guide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Output,
    Terminal,
    Problems,
    ApiDoc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CenterView {
    Editor,
    ColorAssistant,
    NodeAssistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreateKind {
    Script,
    ResourceRc,
    UiXml,
    Folder,
    GenericFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiTabMode {
    Design,
    Xml,
    Guide,
}

struct OpenFileTab {
    path: PathBuf,
    name: String,
    rel_display: String,
    content: String,
    saved_content: String,
    undo: TabUndoState,
    rc_viewer: Option<RcViewerState>,
    ui_designer: Option<UiDesignerState>,
    ui_mode: UiTabMode,
    ui_guide: StaticUiGuideState,
}

impl OpenFileTab {
    fn is_dirty(&self) -> bool {
        if self.rc_viewer.is_some() {
            return false;
        }
        let designer_dirty = self.ui_designer.as_ref().map(|d| d.dirty).unwrap_or(false);
        designer_dirty || self.content != self.saved_content
    }
}

pub struct AutoPlayIde {
    workspace: WorkspaceInfo,
    current_project: Option<ProjectContext>,
    recent_projects: Vec<PathBuf>,
    new_project_modal: NewProjectModal,
    build_project_modal: BuildProjectModal,

    files: Vec<FileNode>,
    expanded_dirs: HashSet<PathBuf>,

    sidebar_mode: SidebarMode,
    show_sidebar: bool,
    show_bottom_panel: bool,
    show_ai_panel: bool,
    ai_assistant: AiAssistantState,

    open_tabs: Vec<OpenFileTab>,
    active_tab_idx: Option<usize>,
    center_view: CenterView,
    color_tab_open: bool,
    node_tab_open: bool,
    color_assistant: ColorAssistantState,
    node_assistant: NodeAssistantState,
    pending_color_capture: bool,
    net_adb_input: String,
    egui_ctx: egui::Context,

    creating_entry: Option<(PathBuf, CreateKind)>,
    new_entry_name: String,

    api_query: String,
    expanded_api_cats: HashSet<String>,
    selected_api: Option<Arc<ApiEntry>>,
    guide_state: GuideState,

    bottom_tab: BottomTab,
    bottom_panel_height: f32,
    term_logs: Vec<LogEntry>,
    term_input: String,
    term_cwd: PathBuf,
    term_history: Vec<String>,
    term_history_idx: Option<usize>,
    term_running: bool,
    term_pid: Arc<Mutex<Option<u32>>>,

    lsp: LuaLspClient,
    lsp_diagnostics: HashMap<PathBuf, Vec<DiagnosticItem>>,
    project_symbols: Vec<(String, String, PathBuf, usize)>,
    editor_assist: EditorAssistState,
    pending_lsp_comp_req: Option<u64>,

    devices: Vec<DeviceInfo>,
    selected_serial: String,
    refreshing_devices: bool,

    logs: Vec<LogEntry>,
    only_errors: bool,
    auto_scroll: bool,
    is_running: bool,
    running_kind: String,
    status_text: String,
    logo_tex: Option<egui::TextureHandle>,
    running_task: RunningTaskHandle,

    inspector: InspectorState,

    tx: Sender<IdeEvent>,
    rx: Receiver<IdeEvent>,
}

fn action_pill_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    fill_idle: Color32,
    fill_hover: Color32,
    enabled: bool,
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(11.5),
        if enabled { Color32::WHITE } else { TEXT_MUTED },
    );
    let size = Vec2::new(galley.size().x + 28.0, 23.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        let fill = if !enabled {
            rgba(255, 255, 255, 10)
        } else if resp.hovered() {
            fill_hover
        } else {
            fill_idle
        };
        let fg = if enabled { Color32::WHITE } else { TEXT_MUTED };
        ui.painter().rect_filled(rect, CornerRadius::same(7), fill);
        if enabled {
            ui.painter().line_segment(
                [
                    Pos2::new(rect.left() + 7.0, rect.top() + 0.8),
                    Pos2::new(rect.right() - 7.0, rect.top() + 0.8),
                ],
                Stroke::new(1.0_f32, rgba(255, 255, 255, 65)),
            );
        }
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(rect.left() + 12.0, rect.center().y),
                Vec2::splat(11.0),
            ),
            icon,
            fg,
        );
        ui.painter().galley(
            Pos2::new(rect.left() + 21.0, rect.center().y - galley.size().y * 0.5),
            galley,
            fg,
        );
    }
    resp
}

fn quiet_toolbar_button_state(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    active: bool,
) -> egui::Response {
    let fg = if !enabled {
        TEXT_MUTED
    } else if active {
        TEXT_BRIGHT
    } else {
        TEXT_PRIMARY
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), egui::FontId::proportional(11.5), fg);
    let size = Vec2::new(galley.size().x + 27.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        if active {
            ui.painter().rect(
                rect,
                CornerRadius::same(7),
                GLASS_ACTIVE,
                Stroke::new(1.0_f32, GLASS_BORDER_STRONG),
                egui::StrokeKind::Inside,
            );
        } else if enabled && resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(7), GLASS_HOVER);
        }
        let icon_col = if !enabled {
            TEXT_MUTED
        } else if active {
            ACCENT_ICE
        } else if resp.hovered() {
            TEXT_BRIGHT
        } else {
            TEXT_SECONDARY
        };
        let text_col = if !enabled {
            TEXT_MUTED
        } else if active || resp.hovered() {
            TEXT_BRIGHT
        } else {
            TEXT_PRIMARY
        };
        paint_icon(
            ui.painter(),
            Rect::from_center_size(
                Pos2::new(rect.left() + 11.5, rect.center().y),
                Vec2::splat(12.0),
            ),
            icon,
            icon_col,
        );
        ui.painter().galley(
            Pos2::new(rect.left() + 20.5, rect.center().y - galley.size().y * 0.5),
            galley,
            text_col,
        );
    }
    resp
}

fn quiet_toolbar_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
) -> egui::Response {
    quiet_toolbar_button_state(ui, icon, label, enabled, false)
}

fn text_glass_button(ui: &mut egui::Ui, label: &str, primary: bool, width: f32) -> egui::Response {
    let fg = if primary { Color32::WHITE } else { TEXT_PRIMARY };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), egui::FontId::proportional(12.0), fg);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if primary {
            let fill = if resp.hovered() {
                RUN_FILL_HOVER
            } else {
                RUN_FILL
            };
            ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
            ui.painter().line_segment(
                [
                    Pos2::new(rect.left() + 8.0, rect.top() + 0.8),
                    Pos2::new(rect.right() - 8.0, rect.top() + 0.8),
                ],
                Stroke::new(1.0_f32, rgba(255, 255, 255, 68)),
            );
        } else {
            theme::paint_glass_pill(
                ui.painter(),
                rect,
                if resp.hovered() {
                    GLASS_ACTIVE
                } else {
                    GLASS_CARD
                },
                if resp.hovered() {
                    GLASS_BORDER_STRONG
                } else {
                    GLASS_BORDER
                },
                8,
                resp.hovered(),
            );
        }
        ui.painter().galley(rect.center() - galley.size() * 0.5, galley, fg);
    }
    resp
}

impl AutoPlayIde {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::setup_fonts(&cc.egui_ctx);
        theme::apply_minimal_glass_theme(&cc.egui_ctx);

        let repo_root = detect_repo_root();
        let workspace = workspace::load_workspace_info(&repo_root);
        let recent_projects = project::load_recent_projects();
        let (tx, rx) = mpsc::channel();
        let mut expanded_api_cats = HashSet::new();
        expanded_api_cats.insert("images".to_string());
        expanded_api_cats.insert("ppocr".to_string());
        expanded_api_cats.insert("yolo".to_string());
        expanded_api_cats.insert("motion".to_string());

        let empty_ws = std::env::temp_dir().join("autoplay_studio_empty_ws");
        let _ = std::fs::create_dir_all(&empty_ws);
        let lsp = LuaLspClient::start(empty_ws, cc.egui_ctx.clone());

        let logo_tex = image::load_from_memory(include_bytes!("../../assets/logo.png"))
            .ok()
            .map(|im| {
                let rgba = im.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color_img = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                cc.egui_ctx.load_texture(
                    "autoplay_brand_logo",
                    color_img,
                    egui::TextureOptions::LINEAR,
                )
            });

        let mut ide = Self {
            term_cwd: repo_root.clone(),
            workspace,
            current_project: None,
            recent_projects,
            new_project_modal: NewProjectModal::default(),
            build_project_modal: BuildProjectModal::default(),
            files: Vec::new(),
            expanded_dirs: HashSet::new(),
            sidebar_mode: SidebarMode::Explorer,
            show_sidebar: true,
            show_bottom_panel: true,
            show_ai_panel: true,
            ai_assistant: AiAssistantState::default(),
            open_tabs: Vec::new(),
            active_tab_idx: None,
            center_view: CenterView::Editor,
            color_tab_open: false,
            node_tab_open: false,
            color_assistant: ColorAssistantState::default(),
            node_assistant: NodeAssistantState::default(),
            pending_color_capture: false,
            net_adb_input: "127.0.0.1:5555".to_string(),
            egui_ctx: cc.egui_ctx.clone(),
            creating_entry: None,
            new_entry_name: String::new(),
            api_query: String::new(),
            expanded_api_cats,
            selected_api: None,
            guide_state: GuideState::default(),
            bottom_tab: BottomTab::Output,
            bottom_panel_height: 235.0,
            term_logs: vec![LogEntry {
                ts: now_hms(),
                stream: LogStream::System,
                text: "Windows PowerShell (AutoPlay Studio 集成终端 · 已注入内置 adb / scrcpy)".to_string(),
            }],
            term_input: String::new(),
            term_history: Vec::new(),
            term_history_idx: None,
            term_running: false,
            term_pid: Arc::new(Mutex::new(None)),
            lsp,
            lsp_diagnostics: HashMap::new(),
            project_symbols: Vec::new(),
            editor_assist: EditorAssistState::default(),
            pending_lsp_comp_req: None,
            devices: Vec::new(),
            selected_serial: String::new(),
            refreshing_devices: false,
            logs: Vec::new(),
            only_errors: false,
            auto_scroll: true,
            is_running: false,
            running_kind: String::new(),
            status_text: "就绪".to_string(),
            logo_tex,
            running_task: Arc::new(Mutex::new(None)),
            inspector: InspectorState::default(),
            tx,
            rx,
        };

        ide.push_log(LogStream::System, "AutoPlay IDE 已就绪，请新建或打开自动化项目");

        // 自动恢复最近一次打开的项目
        if let Some(last) = ide.recent_projects.first().cloned() {
            if let Ok(proj) = project::open_project(&last) {
                ide.activate_project(proj);
            }
        }

        ide.refresh_devices(&cc.egui_ctx);
        ai_agent::spawn_detect_cli_agents(ide.tx.clone(), cc.egui_ctx.clone());
        ide
    }

    fn activate_project(&mut self, proj: ProjectContext) {
        let entry = proj.entry_path();
        self.expanded_dirs.clear();
        self.expanded_dirs.insert(proj.scripts_dir());
        self.expanded_dirs.insert(proj.resources_dir());
        self.expanded_dirs.insert(proj.ui_dir());
        self.expanded_dirs.insert(proj.libs_dir());

        self.open_tabs.clear();
        self.active_tab_idx = None;
        self.creating_entry = None;

        self.files = workspace::list_project_files(&proj.root).unwrap_or_default();
        self.project_symbols = lua_lsp::collect_project_lua_symbols(&proj.scripts_dir());
        self.term_cwd = proj.root.clone();
        self.lsp_diagnostics.clear();
        // 仅将 LuaLS 作用域限定在当前项目的 脚本/ 目录，彻底避免扫描 IDE 自身脚本导致数万误报
        self.lsp
            .restart_for_workspace(proj.scripts_dir(), self.egui_ctx.clone());
        self.push_log(
            LogStream::System,
            format!(
                "已打开项目: {} ({})  ·  {}",
                proj.manifest.name,
                proj.manifest.language.label(),
                proj.root.display()
            ),
        );
        self.current_project = Some(proj);
        self.recent_projects = project::load_recent_projects();

        if entry.exists() {
            self.open_file(&entry);
        }
    }

    fn open_project_via_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("选择 AutoPlay 项目目录");
        let default_dir = project::default_projects_parent(&self.workspace.repo_root);
        if default_dir.exists() {
            dialog = dialog.set_directory(&default_dir);
        }
        if let Some(folder) = dialog.pick_folder() {
            match project::open_project(&folder) {
                Ok(proj) => self.activate_project(proj),
                Err(e) => self.push_log(LogStream::Stderr, e),
            }
        }
    }

    fn push_log(&mut self, stream: LogStream, text: impl Into<String>) {
        if self.logs.len() >= 1000 {
            self.logs.drain(0..200);
        }
        self.logs.push(LogEntry {
            ts: now_hms(),
            stream,
            text: text.into(),
        });
    }

    fn refresh_workspace(&mut self) {
        self.workspace = workspace::load_workspace_info(&self.workspace.repo_root);
        self.recent_projects = project::load_recent_projects();
        if let Some(proj) = &self.current_project {
            self.files = workspace::list_project_files(&proj.root).unwrap_or_default();
            self.project_symbols = lua_lsp::collect_project_lua_symbols(&proj.scripts_dir());
        }
        for tab in &mut self.open_tabs {
            if let Some(rv) = tab.rc_viewer.as_mut() {
                rv.reload();
            }
        }
    }

    fn refresh_devices(&mut self, ctx: &egui::Context) {
        if self.refreshing_devices {
            return;
        }
        self.refreshing_devices = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let res = adb::list_devices();
            let _ = tx.send(IdeEvent::DevicesUpdated(res));
            ctx.request_repaint();
        });
    }

    fn open_file(&mut self, path: &PathBuf) {
        // 二进制 .so / 图片文件不按文本强行打开
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            let ext_low = ext.to_lowercase();
            if ext_low == "so" {
                let sz = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("lib.so");
                self.push_log(
                    LogStream::System,
                    format!(
                        "原生动态库: {} ({}) | 脚本中可通过 ffi.load(\"./libs/{}\") 加载",
                        fname,
                        workspace::format_bytes(sz),
                        fname
                    ),
                );
                return;
            }
            if matches!(ext_low.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "webp") {
                let sz = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("img");
                self.push_log(
                    LogStream::System,
                    format!(
                        "图像资源: {} ({}) | 运行时位于 ./res/{}",
                        fname,
                        workspace::format_bytes(sz),
                        fname
                    ),
                );
                return;
            }
        }

        if let Some(idx) = self.open_tabs.iter().position(|t| &t.path == path) {
            self.active_tab_idx = Some(idx);
            self.center_view = CenterView::Editor;
            if let Some(rv) = self.open_tabs[idx].rc_viewer.as_mut() {
                rv.reload();
            }
            return;
        }

        // .rc 文件作为可视化资源包容器（类似文件夹）在中央编辑区独立标签中打开
        let is_rc = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("rc"))
            .unwrap_or(false);
        if is_rc {
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "资源.rc".to_string());
            let base = self
                .current_project
                .as_ref()
                .map(|p| &p.root)
                .unwrap_or(&self.workspace.repo_root);
            let rel_display = path
                .strip_prefix(base)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "  ›  ");
            self.open_tabs.push(OpenFileTab {
                path: path.clone(),
                name,
                rel_display,
                saved_content: String::new(),
                content: String::new(),
                undo: TabUndoState::default(),
                rc_viewer: Some(RcViewerState::open(path.clone())),
                ui_designer: None,
                ui_mode: UiTabMode::Xml,
                ui_guide: StaticUiGuideState::default(),
            });
            self.active_tab_idx = Some(self.open_tabs.len() - 1);
            self.center_view = CenterView::Editor;
            return;
        }

        match workspace::read_file(path) {
            Ok(content) => {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "untitled".to_string());
                let base = self
                    .current_project
                    .as_ref()
                    .map(|p| &p.root)
                    .unwrap_or(&self.workspace.repo_root);
                let rel_display = path
                    .strip_prefix(base)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "  ›  ");
                let is_ui_file = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("ui"))
                    .unwrap_or(false);
                let dev_res = self.active_device_resolution();
                let ui_designer = if is_ui_file {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("界面");
                    Some(UiDesignerState::from_xml_text(&content, stem, dev_res))
                } else {
                    None
                };
                self.open_tabs.push(OpenFileTab {
                    path: path.clone(),
                    name,
                    rel_display,
                    saved_content: content.clone(),
                    content: content.clone(),
                    undo: TabUndoState::default(),
                    rc_viewer: None,
                    ui_designer,
                    ui_mode: if is_ui_file { UiTabMode::Design } else { UiTabMode::Xml },
                    ui_guide: StaticUiGuideState::default(),
                });
                self.active_tab_idx = Some(self.open_tabs.len() - 1);
                self.center_view = CenterView::Editor;
                self.lsp.sync_document(path, &content);
            }
            Err(e) => self.push_log(LogStream::Stderr, e),
        }
    }

    fn save_active_tab(&mut self) -> bool {
        let Some(idx) = self.active_tab_idx else {
            return false;
        };
        let saved_info = if let Some(tab) = self.open_tabs.get_mut(idx) {
            if tab.rc_viewer.is_some() {
                return false;
            }
            if tab.ui_mode == UiTabMode::Design {
                if let Some(d) = tab.ui_designer.as_mut() {
                    if d.dirty {
                        tab.content = d.doc.to_xml();
                        d.dirty = false;
                    }
                }
            }
            match workspace::write_file(&tab.path, &tab.content) {
                Ok(()) => {
                    tab.saved_content = tab.content.clone();
                    self.lsp.notify_saved(&tab.path, &tab.content);
                    Some((tab.name.clone(), tab.path.clone()))
                }
                Err(e) => {
                    self.push_log(LogStream::Stderr, e);
                    return false;
                }
            }
        } else {
            None
        };
        if let Some((name, saved_path)) = saved_info {
            if let Some(proj) = &self.current_project {
                self.project_symbols = lua_lsp::collect_project_lua_symbols(&proj.scripts_dir());
            }
            self.push_log(LogStream::System, format!("已保存: {}", name));
            if saved_path
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("api.json"))
                .unwrap_or(false)
            {
                self.reload_api_config_and_lsp();
            }
            return true;
        }
        false
    }

    fn reload_api_config_and_lsp(&mut self) {
        match snippets::reload_api_registry() {
            Ok((path, cnt)) => {
                self.selected_api = None;
                self.lsp_diagnostics.clear();
                let ws_dir = self
                    .current_project
                    .as_ref()
                    .map(|p| p.scripts_dir())
                    .unwrap_or_else(|| std::env::temp_dir().join("autoplay_studio_empty_ws"));
                self.lsp.restart_for_workspace(ws_dir, self.egui_ctx.clone());
                for tab in &self.open_tabs {
                    if tab.path.extension().and_then(|e| e.to_str()) == Some("lua") {
                        self.lsp.sync_document(&tab.path, &tab.content);
                    }
                }
                self.push_log(
                    LogStream::System,
                    format!(
                        "已热重载 API 配置（共 {} 个函数）并刷新 LuaLS 语法库: {}",
                        cnt,
                        path.display()
                    ),
                );
            }
            Err(e) => {
                self.push_log(LogStream::Stderr, format!("重载 api.json 失败: {}", e));
            }
        }
    }

    fn save_all_dirty_tabs(&mut self) {
        let mut saved = 0;
        for tab in &mut self.open_tabs {
            if tab.rc_viewer.is_some() {
                continue;
            }
            if tab.ui_mode == UiTabMode::Design {
                if let Some(d) = tab.ui_designer.as_mut() {
                    if d.dirty {
                        tab.content = d.doc.to_xml();
                        d.dirty = false;
                    }
                }
            }
            if tab.is_dirty() && workspace::write_file(&tab.path, &tab.content).is_ok() {
                tab.saved_content = tab.content.clone();
                saved += 1;
            }
        }
        if saved > 0 {
            self.push_log(LogStream::System, format!("已自动保存 {} 个已修改文件", saved));
        }
    }

    fn active_device_resolution(&self) -> Option<(i32, i32)> {
        self.devices
            .iter()
            .find(|d| {
                d.serial == self.selected_serial
                    && d.state == "device"
                    && d.width > 100
                    && d.height > 100
            })
            .or_else(|| {
                self.devices
                    .iter()
                    .find(|d| d.state == "device" && d.width > 100 && d.height > 100)
            })
            .map(|d| (d.width, d.height))
    }

    fn open_visual_ui_designer(&mut self) {
        let dev_res = self.active_device_resolution();
        // 1. 若已有打开的 .ui 标签，直接切换并进入可视化设计模式
        if let Some(idx) = self.open_tabs.iter().position(|t| t.ui_designer.is_some()) {
            let tab = &mut self.open_tabs[idx];
            if tab.ui_mode != UiTabMode::Design {
                let stem = tab
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("界面");
                tab.ui_designer = Some(UiDesignerState::from_xml_text(&tab.content, stem, dev_res));
                tab.ui_mode = UiTabMode::Design;
            }
            self.active_tab_idx = Some(idx);
            self.center_view = CenterView::Editor;
            return;
        }
        // 2. 否则查找当前项目的 界面/界面.ui（或首个 .ui 文件；不存在则自动创建）
        if let Some(proj) = self.current_project.clone() {
            let ui_dir = proj.ui_dir();
            let _ = std::fs::create_dir_all(&ui_dir);
            let default_ui = ui_dir.join("界面.ui");
            let target = if default_ui.exists() {
                default_ui
            } else if let Some(found) = std::fs::read_dir(&ui_dir)
                .ok()
                .and_then(|rd| {
                    rd.flatten().map(|e| e.path()).find(|p| {
                        p.extension()
                            .and_then(|s| s.to_str())
                            .map(|e| e.eq_ignore_ascii_case("ui"))
                            .unwrap_or(false)
                    })
                })
            {
                found
            } else {
                let _ = std::fs::write(
                    &default_ui,
                    project::default_ui_xml_template("界面", &proj.manifest.name),
                );
                self.refresh_workspace();
                default_ui
            };
            self.open_file(&target);
            if let Some(idx) = self.active_tab_idx {
                if let Some(tab) = self.open_tabs.get_mut(idx) {
                    tab.ui_mode = UiTabMode::Design;
                }
            }
        } else {
            self.push_log(LogStream::Stderr, "请先新建或打开一个项目，再打开界面设计器");
        }
    }

    fn sync_runtime_resources(&mut self, ctx: &egui::Context) {
        self.show_bottom_panel = true;
        self.bottom_tab = BottomTab::Output;
        if self.selected_serial.is_empty() {
            self.push_log(LogStream::Stderr, "请先连接并选择一台在线 Android 设备");
            return;
        }
        runner::spawn_sync_runtime_resources(
            self.workspace.repo_root.clone(),
            self.selected_serial.clone(),
            self.current_project.clone(),
            self.running_task.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
    }

    fn run_active_project(&mut self, ctx: &egui::Context) {
        self.show_bottom_panel = true;
        self.bottom_tab = BottomTab::Output;
        if self.selected_serial.is_empty() {
            self.push_log(LogStream::Stderr, "请先连接并选择一台在线 Android 设备");
            return;
        }
        let Some(proj) = self.current_project.clone() else {
            self.push_log(LogStream::Stderr, "请先新建或打开一个项目");
            return;
        };
        self.save_all_dirty_tabs();
        runner::spawn_run_project(
            self.workspace.repo_root.clone(),
            self.selected_serial.clone(),
            proj,
            self.running_task.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
    }

    fn open_pack_modal(&mut self) {
        self.save_all_dirty_tabs();
        self.build_project_modal
            .open_for_project(&self.workspace.repo_root, self.current_project.as_ref());
    }

    fn start_single_file_pack(&mut self, req: PackRequest, ctx: &egui::Context) {
        self.show_bottom_panel = true;
        self.bottom_tab = BottomTab::Output;
        self.save_all_dirty_tabs();
        let fallback_entry = self
            .current_project
            .as_ref()
            .map(|p| p.entry_path())
            .unwrap_or_else(|| self.workspace.repo_root.join("scripts").join("main.lua"));
        match req {
            PackRequest::Binary(cfg) => packager::spawn_pack_single_file(
                self.workspace.repo_root.clone(),
                self.current_project.clone(),
                fallback_entry,
                cfg,
                self.running_task.clone(),
                self.tx.clone(),
                ctx.clone(),
            ),
            PackRequest::Apk(cfg) => packager::spawn_pack_apk(
                self.workspace.repo_root.clone(),
                self.current_project.clone(),
                fallback_entry,
                cfg,
                self.running_task.clone(),
                self.tx.clone(),
                ctx.clone(),
            ),
        }
    }

    fn build_project(&mut self, skip_dex: bool, ctx: &egui::Context) {
        self.show_bottom_panel = true;
        self.bottom_tab = BottomTab::Output;
        self.save_all_dirty_tabs();
        let entry = self
            .current_project
            .as_ref()
            .map(|p| p.entry_path())
            .unwrap_or_else(|| self.workspace.repo_root.join("scripts").join("main.lua"));

        runner::spawn_build_project(
            self.workspace.repo_root.clone(),
            entry,
            skip_dex,
            self.running_task.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
    }

    fn insert_code_into_editor(&mut self, code: String) {
        if let Some(idx) = self.active_tab_idx {
            let name = if let Some(tab) = self.open_tabs.get_mut(idx) {
                if !tab.content.is_empty() && !tab.content.ends_with('\n') {
                    tab.content.push('\n');
                }
                tab.content.push_str(&code);
                tab.content.push('\n');
                Some(tab.name.clone())
            } else {
                None
            };
            if let Some(name) = name {
                self.push_log(LogStream::System, format!("已插入代码片段至 {}", name));
                return;
            }
        }
        self.push_log(LogStream::Stderr, "请先在编辑器中打开一个 .lua 文件再插入代码");
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        // 1. 消费 Lua Language Server 后台事件（实时诊断 + 异步补全）
        for ev in self.lsp.poll_events() {
            match ev {
                LspEvent::Status { .. } => {}
                LspEvent::Diagnostics { path, items } => {
                    // 严格仅保留当前项目 脚本/ 目录或已打开标签内的 Lua 文件诊断，过滤 IDE 内置 tools/lua-ls 文件
                    let norm_p = path.to_string_lossy().to_lowercase();
                    let in_project = self
                        .current_project
                        .as_ref()
                        .map(|proj| {
                            let sdir = proj.scripts_dir().to_string_lossy().to_lowercase();
                            norm_p.starts_with(&sdir)
                        })
                        .unwrap_or(false);
                    let in_open_tabs = self
                        .open_tabs
                        .iter()
                        .any(|t| t.path.to_string_lossy().to_lowercase() == norm_p);
                    if in_project || in_open_tabs {
                        if items.is_empty() {
                            self.lsp_diagnostics.remove(&path);
                        } else {
                            self.lsp_diagnostics.insert(path, items);
                        }
                    }
                }
                LspEvent::Completions { req_id, items } => {
                    if self.pending_lsp_comp_req == Some(req_id) && self.editor_assist.comp_open {
                        let existing: HashSet<String> = self
                            .editor_assist
                            .comp_items
                            .iter()
                            .map(|it| it.label.clone())
                            .collect();
                        for it in items {
                            if !existing.contains(&it.label) {
                                self.editor_assist.comp_items.push(it);
                            }
                        }
                        self.editor_assist.comp_items.truncate(40);
                    }
                }
                LspEvent::Hover { .. } => {}
            }
        }

        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                IdeEvent::Log(entry) => {
                    if self.logs.len() >= 1000 {
                        self.logs.drain(0..200);
                    }
                    self.logs.push(entry);
                }
                IdeEvent::TaskStatus {
                    running,
                    kind,
                    message,
                } => {
                    self.is_running = running;
                    self.running_kind = kind;
                    self.status_text = message;
                }
                IdeEvent::DevicesUpdated(res) => {
                    self.refreshing_devices = false;
                    match res {
                        Ok(list) => {
                            let online: Vec<&DeviceInfo> =
                                list.iter().filter(|d| d.state == "device").collect();
                            let prev_valid = online.iter().any(|d| d.serial == self.selected_serial);
                            if !prev_valid {
                                self.selected_serial =
                                    online.first().map(|d| d.serial.clone()).unwrap_or_default();
                            }
                            self.devices = list;
                        }
                        Err(e) => self.push_log(LogStream::Stderr, e),
                    }
                }
                IdeEvent::DisplaysListed(res) => match res {
                    Ok(list) => {
                        let v_cnt = list.iter().filter(|d| d.id > 0).count();
                        let latest_vid = list.iter().filter(|d| d.id > 0).map(|d| d.id).max();
                        // 若原先选中的虚拟屏 ID 已销毁，自动切换到当前最新活跃虚拟屏（无虚拟屏时回退主屏 0）
                        if self.node_assistant.display_id > 0
                            && !list.iter().any(|d| d.id == self.node_assistant.display_id)
                        {
                            self.node_assistant.display_id = latest_vid.unwrap_or(0);
                        }
                        if self.color_assistant.display_id > 0
                            && !list.iter().any(|d| d.id == self.color_assistant.display_id)
                        {
                            self.color_assistant.display_id = latest_vid.unwrap_or(0);
                        }
                        self.node_assistant.displays = list.clone();
                        self.color_assistant.displays = list;
                        if v_cnt > 0 {
                            self.push_log(
                                LogStream::System,
                                format!("检测到 {} 个虚拟屏/副屏，已在图色/节点调试下拉框中同步", v_cnt),
                            );
                        }
                    }
                    Err(e) => self.push_log(LogStream::Stderr, e),
                },
                IdeEvent::ScreenCaptured(res) => {
                    self.inspector.loading_screen = false;
                    match res {
                        Ok(frame) => {
                            if self.pending_color_capture || self.color_assistant.snapshots.is_empty() {
                                self.pending_color_capture = false;
                                self.color_assistant
                                    .push_snapshot(ctx, now_hms(), frame);
                            }
                        }
                        Err(e) => {
                            self.pending_color_capture = false;
                            self.push_log(LogStream::Stderr, e);
                        }
                    }
                }
                IdeEvent::UiNodesDumped(res) => {
                    self.inspector.loading_nodes = false;
                    match res {
                        Ok((frame, nodes)) => {
                            let w = frame.width;
                            let h = frame.height;
                            let count = nodes.len();
                            self.node_assistant.apply_snapshot(ctx, frame, nodes);
                            self.push_log(
                                LogStream::System,
                                format!("已抓取画面 ({}×{}) 与 {} 个 UI 节点", w, h, count),
                            );
                        }
                        Err(e) => self.push_log(LogStream::Stderr, e),
                    }
                }
                IdeEvent::BuildFinished => {
                    if let Some(proj) = &self.current_project {
                        let build_dir = proj.root.join("build");
                        if build_dir.exists() {
                            self.expanded_dirs.insert(build_dir);
                        }
                    }
                    self.refresh_workspace();
                }
                IdeEvent::TerminalOutput(entry) => {
                    if self.term_logs.len() >= 1500 {
                        self.term_logs.drain(0..300);
                    }
                    self.term_logs.push(entry);
                }
                IdeEvent::TerminalDone(code) => {
                    self.term_running = false;
                    if code != 0 {
                        self.term_logs.push(LogEntry {
                            ts: now_hms(),
                            stream: LogStream::Stderr,
                            text: format!("[退出码: {}]", code),
                        });
                    }
                }
                IdeEvent::Ai(ev) => {
                    if let Some(changed_path) = self.ai_assistant.handle_event(ctx, ev) {
                        self.reload_open_tab_from_disk(&changed_path);
                        self.refresh_workspace();
                    }
                }
            }
        }
    }

    fn execute_terminal_input(&mut self, ctx: &egui::Context) {
        let raw = self.term_input.trim().to_string();
        if raw.is_empty() {
            return;
        }
        self.term_input.clear();
        self.term_history_idx = None;
        if self.term_history.last().map(|s| s.as_str()) != Some(raw.as_str()) {
            self.term_history.push(raw.clone());
            if self.term_history.len() > 100 {
                self.term_history.remove(0);
            }
        }

        self.term_logs.push(LogEntry {
            ts: now_hms(),
            stream: LogStream::System,
            text: format!("PS {}> {}", self.term_cwd.display(), raw),
        });

        let lower = raw.to_ascii_lowercase();
        if lower == "cls" || lower == "clear" {
            self.term_logs.clear();
            return;
        }
        if lower == "cd" || lower == "pwd" || lower == "get-location" {
            self.term_logs.push(LogEntry {
                ts: now_hms(),
                stream: LogStream::Stdout,
                text: self.term_cwd.display().to_string(),
            });
            return;
        }
        // 支持直接输入盘符切换（如 D: / C:）
        if raw.len() == 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':' {
            let drive = PathBuf::from(format!("{}\\", raw.to_ascii_uppercase()));
            if drive.is_dir() {
                self.term_cwd = drive;
                return;
            }
        }
        let cd_rest = raw
            .strip_prefix("cd ")
            .or_else(|| raw.strip_prefix("CD "))
            .or_else(|| raw.strip_prefix("Set-Location "))
            .or_else(|| raw.strip_prefix("set-location "))
            .or_else(|| raw.strip_prefix("sl "));
        if let Some(rest) = cd_rest {
            let target_str = rest.trim().trim_matches('"').trim_matches('\'');
            let target = if PathBuf::from(target_str).is_absolute() {
                PathBuf::from(target_str)
            } else {
                self.term_cwd.join(target_str)
            };
            match std::fs::canonicalize(&target) {
                Ok(canon) if canon.is_dir() => {
                    let s = canon.to_string_lossy();
                    let cleaned = s.strip_prefix(r"\\?\").unwrap_or(&s);
                    self.term_cwd = PathBuf::from(cleaned);
                }
                _ => {
                    self.term_logs.push(LogEntry {
                        ts: now_hms(),
                        stream: LogStream::Stderr,
                        text: format!("找不到路径: {}", target.display()),
                    });
                }
            }
            return;
        }

        if self.term_running {
            self.term_logs.push(LogEntry {
                ts: now_hms(),
                stream: LogStream::Stderr,
                text: "终端已有命令正在运行，请先点击停止按钮".to_string(),
            });
            return;
        }

        self.term_running = true;
        runner::spawn_terminal_command(
            self.term_cwd.clone(),
            raw,
            self.term_pid.clone(),
            self.tx.clone(),
            ctx.clone(),
        );
    }
}

impl eframe::App for AutoPlayIde {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);

        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));

        let bg_painter = ctx.layer_painter(egui::LayerId::background());
        theme::paint_window_shell(&bg_painter, ctx.screen_rect(), is_maximized);

        self.handle_frameless_resize(ctx, is_maximized);

        // GoLand 全局开发快捷键
        if !self.new_project_modal.open && !self.build_project_modal.open {
            if ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::S)) {
                self.save_all_dirty_tabs();
            } else if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::S)) {
                self.save_active_tab();
            }
            if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::N)) {
                self.new_project_modal
                    .open_with_default_dir(&self.workspace.repo_root);
            }
            if ctx.input(|i| {
                i.key_pressed(egui::Key::F5)
                    || (i.modifiers.shift && i.key_pressed(egui::Key::F10))
            }) && !self.is_running
            {
                self.run_active_project(ctx);
            }
            if ctx.input(|i| i.modifiers.shift && i.key_pressed(egui::Key::F2)) && self.is_running {
                runner::stop_running_task(&self.running_task, &self.tx, ctx);
            }
            if ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::B))
                && !self.is_running
                && self.current_project.is_some()
            {
                self.open_pack_modal();
            }
            if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Backtick)) {
                self.show_bottom_panel = !self.show_bottom_panel;
                if self.show_bottom_panel {
                    self.bottom_tab = BottomTab::Terminal;
                }
            }
            if ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::A)) {
                self.show_ai_panel = !self.show_ai_panel;
            }
        }

        self.show_title_bar(ctx, is_maximized);
        self.show_status_bar(ctx);
        self.show_activity_bar(ctx);
        self.show_sidebar(ctx);
        self.show_ai_panel(ctx);
        self.show_center_workbench(ctx);

        // 渲染居中的「新建项目」液态玻璃弹窗
        if let Some(new_proj) = self.new_project_modal.show(ctx) {
            self.activate_project(new_proj);
        }

        // 渲染居中的「单文件自解压打包配置」液态玻璃弹窗
        if let Some(pack_cfg) = self
            .build_project_modal
            .show(ctx, &self.workspace.repo_root)
        {
            self.start_single_file_pack(pack_cfg, ctx);
        }
    }
}
