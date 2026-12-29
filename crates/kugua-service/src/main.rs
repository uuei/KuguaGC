#![forbid(unsafe_code)]
//! `KuguaGCService` privileged background service binary by uuei.

use kugua_domain::config::AppPaths;
use kugua_domain::NAMED_PIPE_PATH;
use kugua_service::{run_service_loop, GovernorRuntime};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--install") {
        let exe = std::env::current_exe()?;
        kugua_sys::install_windows_service(&exe)?;
        println!("Installed KuguaGCService pointing to {}", exe.display());
        return Ok(());
    }
    if args.iter().any(|a| a == "--uninstall") {
        // Best-effort restore any managed processes via IPC before uninstalling.
        let _ =
            kugua_ipc::IpcClient::default_pipe().send(kugua_ipc::IpcCommand::RestoreAllProcesses);
        kugua_sys::uninstall_windows_service()?;
        println!("Uninstalled KuguaGCService cleanly.");
        return Ok(());
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf));

    if args.iter().any(|a| a == "--service") {
        // Defer GovernorRuntime initialization INSIDE the SCM callback so StartServiceCtrlDispatcherW
        // registers immediately without tripping Windows' 30s boot timeout!
        kugua_sys::run_as_windows_service(Box::new(move |stop_flag| {
            let paths = AppPaths::resolve(exe_dir.as_deref(), true);
            let hal = kugua_sys::default_system_hal();
            let runtime = Arc::new(GovernorRuntime::new(hal, paths, true));
            run_service_loop(runtime, NAMED_PIPE_PATH, stop_flag)
        }))?;
    } else {
        let paths = AppPaths::resolve(exe_dir.as_deref(), true);
        let hal = kugua_sys::default_system_hal();
        let runtime = Arc::new(GovernorRuntime::new(hal, paths, true));

        tracing::info!("Running KuguaGCService in foreground console mode (Ctrl+C to stop)...");
        let stop = Arc::new(AtomicBool::new(false));
        kugua_sys::install_console_stop_handler(Arc::clone(&stop));
        run_service_loop(runtime, NAMED_PIPE_PATH, stop)?;
    }
    Ok(())
}
