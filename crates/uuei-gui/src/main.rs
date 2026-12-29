#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//! `UueiPulse.exe` main entry point by uuei.

use uuei_domain::config::AppPaths;
use uuei_gui::{BackendBridge, UueiPulseApp};

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let paths = AppPaths::resolve(exe_dir.as_deref(), false);
    let backend = BackendBridge::connect_or_portable(paths);

    let start_minimized = std::env::args().any(|a| a == "--minimized");

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([1160.0, 740.0])
        .with_min_inner_size([920.0, 600.0])
        .with_title("UueiPulse");
    if let Some((rgba, width, height)) = uuei_tray::decode_app_window_icon_rgba() {
        viewport = viewport.with_icon(eframe::egui::IconData {
            rgba,
            width,
            height,
        });
    }
    if start_minimized {
        viewport = viewport.with_visible(false);
    }

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "UueiPulse",
        options,
        Box::new(move |cc| Ok(Box::new(UueiPulseApp::new(cc, backend, start_minimized)))),
    )
}
