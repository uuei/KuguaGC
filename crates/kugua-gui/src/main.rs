#![forbid(unsafe_code)]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
//! `KuguaGC.exe` main entry point by uuei.

use chrono::Utc;
use kugua_domain::config::AppPaths;
use kugua_gui::{run_app, BackendBridge};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

fn append_crash_log(kind: &str, detail: &str) -> PathBuf {
    let primary = AppPaths::crash_log_file();
    let fallback = std::env::temp_dir().join("KuguaGC-crash.log");
    let exe_path = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "<unknown>".to_string());
    let elevated = kugua_sys::is_current_process_elevated();
    let wv_dir = AppPaths::webview_data_dir(elevated);
    let entry = format!(
        "=== KuguaGC v{} {kind} @ {} ===\nexe: {exe_path}\nelevated: {elevated}\nwebview_dir: {}\n{detail}\n\n",
        env!("CARGO_PKG_VERSION"),
        Utc::now().to_rfc3339(),
        wv_dir.display(),
    );

    for target in [&primary, &fallback] {
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(target) {
            if f.write_all(entry.as_bytes()).is_ok() {
                return target.clone();
            }
        }
    }
    primary
}

fn format_startup_dialog(err_text: &str, log_path: &std::path::Path) -> String {
    let lower = err_text.to_ascii_lowercase();
    let hint = if lower.contains("webview2")
        || lower.contains("0x80070002")
        || lower.contains("file_not_found")
    {
        "\n\n排查建议：\n1. 请确认系统已安装 Microsoft Edge WebView2 Runtime（Win11 默认自带，Win10 可从微软官网安装 Evergreen Runtime）。\n2. 若刚覆盖安装，请稍等 2 秒后重试，或右键检查是否有安全软件拦截。\n"
    } else {
        "\n\n排查建议：请将下方日志文件反馈给开发者以快速定位。\n"
    };
    format!(
        "KuguaGC v{} 启动失败：\n\n{err_text}{hint}\n日志位置：{}",
        env!("CARGO_PKG_VERSION"),
        log_path.display()
    )
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_string();
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let detail = format!("thread: {thread_name}\nlocation: {location}\npayload: {payload}");
        let log_path = append_crash_log("PANIC", &detail);
        if thread_name == "main" {
            let msg = format_startup_dialog(&detail, &log_path);
            kugua_sys::show_native_error_dialog("KuguaGC 启动异常", &msg);
        }
    }));

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();

    let result = std::panic::catch_unwind(|| -> anyhow::Result<()> {
        let args: Vec<String> = std::env::args().collect();
        let start_minimized = args.iter().any(|a| a == "--minimized");
        let replace_existing = args.iter().any(|a| a == "--replace-existing");

        let instance_guard =
            match kugua_sys::acquire_single_instance(replace_existing, !start_minimized) {
                kugua_sys::SingleInstanceOutcome::Primary(guard) => guard,
                kugua_sys::SingleInstanceOutcome::AlreadyRunning => {
                    tracing::info!(
                        "Another KuguaGC instance is already running; activated existing window."
                    );
                    return Ok(());
                }
            };

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        let paths = AppPaths::resolve(exe_dir.as_deref(), false);
        let backend = BackendBridge::connect_or_portable(paths);

        let preview_port = args
            .windows(2)
            .find(|w| w[0] == "--port")
            .and_then(|w| w[1].parse::<u16>().ok())
            .or_else(|| {
                std::env::var("KUGUA_PREVIEW_PORT")
                    .ok()
                    .and_then(|v| v.parse::<u16>().ok())
            })
            .unwrap_or(4173);

        run_app(backend, start_minimized, preview_port, instance_guard)
    });

    match result {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            let err_text = format!("{err:#}");
            let log_path = append_crash_log("STARTUP_ERROR", &err_text);
            let msg = format_startup_dialog(&err_text, &log_path);
            kugua_sys::show_native_error_dialog("KuguaGC 启动失败", &msg);
            std::process::exit(1);
        }
        Err(_) => {
            // Panic hook already logged and showed native dialog on main thread.
            std::process::exit(1);
        }
    }
}
