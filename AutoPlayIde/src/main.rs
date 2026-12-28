#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod core;
mod ui;

use app::AutoPlayIde;
use eframe::egui;
use std::sync::Arc;

fn load_app_icon() -> Option<Arc<egui::IconData>> {
    let bytes = include_bytes!("../assets/logo.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }))
}

fn main() -> eframe::Result {
    // 支持以标准 MCP stdio 服务器模式运行：autoplay-ide.exe --mcp [--project <dir>] [--serial <dev>]
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        let mut project_root: Option<std::path::PathBuf> = None;
        let mut serial: Option<String> = None;
        let mut i = 1;
        while i < args.len() {
            if args[i] == "--project" && i + 1 < args.len() {
                project_root = Some(std::path::PathBuf::from(&args[i + 1]));
                i += 2;
            } else if args[i] == "--serial" && i + 1 < args.len() {
                serial = Some(args[i + 1].clone());
                i += 2;
            } else {
                i += 1;
            }
        }
        core::mcp::run_stdio_server(project_root, serial);
        return Ok(());
    }

    let mut vp = egui::ViewportBuilder::default()
        .with_title("AutoPlay IDE")
        .with_inner_size([1280.0, 760.0])
        .with_min_inner_size([960.0, 600.0])
        .with_decorations(false)
        .with_transparent(true);
    if let Some(icon) = load_app_icon() {
        vp = vp.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport: vp,
        ..Default::default()
    };

    eframe::run_native(
        "AutoPlay IDE",
        options,
        Box::new(|cc| Ok(Box::new(AutoPlayIde::new(cc)))),
    )
}
