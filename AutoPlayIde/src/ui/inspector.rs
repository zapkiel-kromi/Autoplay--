use crate::core::adb::{self, ScrcpyConfig, ScrcpyController};
use crate::core::runner::{IdeEvent, LogEntry, LogStream};
use crate::core::state::now_hms;
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::thread;

/// 设备抓屏、UI 节点抓取与内置 scrcpy 投屏控制器（供顶部工具栏及中央「图色调试 / 节点调试」调用）
pub struct InspectorState {
    pub display_id: i32,
    pub loading_screen: bool,
    pub loading_nodes: bool,
    pub scrcpy_cfg: ScrcpyConfig,
    pub scrcpy: ScrcpyController,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            display_id: 0,
            loading_screen: false,
            loading_nodes: false,
            scrcpy_cfg: ScrcpyConfig::default(),
            scrcpy: ScrcpyController::default(),
        }
    }
}

impl InspectorState {
    pub fn request_capture(
        &mut self,
        repo_root: &PathBuf,
        serial: &str,
        display_id: i32,
        tx: &Sender<IdeEvent>,
        ctx: &egui::Context,
    ) {
        if serial.is_empty() || self.loading_screen {
            return;
        }
        self.loading_screen = true;
        let root = repo_root.clone();
        let serial = serial.to_string();
        let tx = tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let res = adb::capture_screen_for_display(&root, &serial, display_id);
            let _ = tx.send(IdeEvent::ScreenCaptured(res));
            ctx.request_repaint();
        });
    }

    pub fn request_list_displays(&self, serial: &str, tx: &Sender<IdeEvent>, ctx: &egui::Context) {
        if serial.is_empty() {
            return;
        }
        let serial = serial.to_string();
        let tx = tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let res = adb::list_displays(&serial);
            let _ = tx.send(IdeEvent::DisplaysListed(res));
            ctx.request_repaint();
        });
    }

    pub fn request_dump_nodes(
        &mut self,
        repo_root: &PathBuf,
        serial: &str,
        tx: &Sender<IdeEvent>,
        ctx: &egui::Context,
    ) {
        if serial.is_empty() || self.loading_nodes {
            return;
        }
        self.loading_nodes = true;
        let serial = serial.to_string();
        let root = repo_root.clone();
        let did = self.display_id;
        let tx = tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            // 同步刷新设备屏幕列表（含虚拟屏），便于下拉框实时显示当前活跃的虚拟屏
            if let Ok(disps) = adb::list_displays(&serial) {
                let _ = tx.send(IdeEvent::DisplaysListed(Ok(disps)));
            }
            let res = adb::dump_ui_nodes_and_screen(&root, &serial, did);
            let _ = tx.send(IdeEvent::UiNodesDumped(res));
            ctx.request_repaint();
        });
    }

    pub fn toggle_scrcpy(&mut self, serial: &str, device_model: &str, tx: &Sender<IdeEvent>) {
        if self.scrcpy.is_running() {
            self.scrcpy.stop();
            let _ = tx.send(IdeEvent::Log(LogEntry {
                ts: now_hms(),
                stream: LogStream::System,
                text: "已关闭内置 scrcpy 投屏窗口".to_string(),
            }));
        } else if !serial.is_empty() {
            self.scrcpy_cfg.display_id = self.display_id;
            match self.scrcpy.start(serial, device_model, &self.scrcpy_cfg) {
                Ok(msg) => {
                    let _ = tx.send(IdeEvent::Log(LogEntry {
                        ts: now_hms(),
                        stream: LogStream::System,
                        text: msg,
                    }));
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
}
