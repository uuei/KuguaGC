//! `kugua-sys`: The SOLE crate in the KuguaGC workspace allowed to contain `unsafe` code.
//! Provides RAII-safe wrappers over Win32, NT Native API, ETW, NTFS `$MFT`,
//! Windows Restart Manager, NVIDIA NVML, SDDL Named Pipes, and SCM Services,
//! plus a deterministic `MockSystemHal` for cross-platform testing.

pub mod mock;
pub mod pipe;

#[cfg(target_os = "windows")]
pub mod win;

use kugua_domain::types::SystemHal;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub fn default_system_hal() -> Arc<dyn SystemHal> {
    #[cfg(target_os = "windows")]
    {
        Arc::new(win::WindowsSystemHal::new())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Arc::new(mock::MockSystemHal::with_realistic_sample())
    }
}

pub fn start_process_lineage_stream(
    tx: std::sync::mpsc::SyncSender<kugua_domain::types::ProcessEvent>,
) -> anyhow::Result<Option<ProcessStreamHandle>> {
    #[cfg(target_os = "windows")]
    {
        win::etw::start_kernel_process_etw(tx)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = tx;
        Ok(None)
    }
}

/// RAII handle that stops the background ETW trace session and joins its worker thread on Drop.
pub struct ProcessStreamHandle {
    stop_fn: Option<Box<dyn FnOnce() + Send>>,
}

impl ProcessStreamHandle {
    pub fn new(stop_fn: impl FnOnce() + Send + 'static) -> Self {
        Self {
            stop_fn: Some(Box::new(stop_fn)),
        }
    }
}

impl Drop for ProcessStreamHandle {
    fn drop(&mut self) {
        if let Some(f) = self.stop_fn.take() {
            f();
        }
    }
}

/// Installs a console Ctrl+C / shutdown handler to flip `stop_flag` cleanly so foreground
/// service mode always runs `shutdown_and_restore()` before exiting.
pub fn install_console_stop_handler(stop_flag: Arc<AtomicBool>) {
    #[cfg(target_os = "windows")]
    {
        win::handles::install_console_ctrl_handler(stop_flag);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = stop_flag;
    }
}

/// Queries the interactive desktop's current foreground PID and visible window PIDs
/// with zero `OpenProcess` overhead (used by the Session 1+ tray/GUI to heartbeat Session 0 service).
pub fn query_desktop_ui_context() -> (Option<u32>, Vec<u32>) {
    #[cfg(target_os = "windows")]
    {
        let fg = win::process::get_foreground_pid();
        let vis: Vec<u32> = win::process::collect_visible_window_pids()
            .into_iter()
            .collect();
        (fg, vis)
    }
    #[cfg(not(target_os = "windows"))]
    {
        (None, Vec::new())
    }
}

pub fn install_windows_service(exe_path: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win::service::install_service(exe_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_path;
        anyhow::bail!("Windows Service installation is only available on Windows")
    }
}

pub fn uninstall_windows_service() -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win::service::uninstall_service()
    }
    #[cfg(not(target_os = "windows"))]
    {
        anyhow::bail!("Windows Service removal is only available on Windows")
    }
}

pub fn run_as_windows_service(
    on_start: Box<dyn FnOnce(Arc<AtomicBool>) -> anyhow::Result<()> + Send + 'static>,
) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win::service::dispatch_service(on_start)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = on_start;
        anyhow::bail!("Windows SCM dispatcher is only available on Windows")
    }
}

/// Signals SCM that the service has bound its Named Pipe and is ready to accept clients.
pub fn notify_service_ready() {
    #[cfg(target_os = "windows")]
    {
        win::service::notify_service_ready();
    }
}

/// Ensures `%ProgramData%\KuguaGC` has a protected Admin/SYSTEM-only DACL, is not a reparse point,
/// and is owned by `SYSTEM` or `Administrators`. On non-Windows hosts, creates the directory cleanly.
pub fn ensure_secure_service_data_dir(dir: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win::handles::ensure_secure_service_data_dir(dir)
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(meta) = std::fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() {
                anyhow::bail!("Service data dir cannot be a symlink: {}", dir.display());
            }
        }
        std::fs::create_dir_all(dir)?;
        Ok(())
    }
}

/// Returns `true` if the current process itself holds an elevated Administrator/SYSTEM token.
pub fn is_current_process_elevated() -> bool {
    #[cfg(target_os = "windows")]
    {
        win::handles::is_current_process_elevated()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Relaunches the current GUI/CLI binary via UAC (`ShellExecuteW("runas")`) on Windows.
pub fn relaunch_self_elevated() -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win::handles::relaunch_self_elevated()
    }
    #[cfg(not(target_os = "windows"))]
    {
        anyhow::bail!("UAC elevation relaunch is only available on Windows")
    }
}

/// Queries GitHub Releases (`uuei/KuguaGC`) over TLS using proxy-aware Windows WinHTTP
/// (primary: `api.github.com`, automatic zero-rate-limit fallback: `github.com/.../releases/latest`)
/// and compares the latest tag against `current_version`.
pub fn check_github_latest_release(
    current_version: &str,
) -> anyhow::Result<kugua_domain::update::ReleaseInfo> {
    #[cfg(target_os = "windows")]
    {
        let ua = format!("KuguaGC/{current_version}");
        match win::update::fetch_github_latest_release_json(&ua).and_then(|body| {
            kugua_domain::update::parse_github_latest_release_json(&body, current_version)
        }) {
            Ok(info) => Ok(info),
            Err(api_err) => {
                tracing::warn!(
                    "Primary GitHub API update check failed ({api_err}); falling back to /releases/latest redirect."
                );
                let tag = win::update::fetch_github_latest_release_tag_fallback(&ua).map_err(
                    |fb_err| anyhow::anyhow!("{api_err} (fallback also failed: {fb_err})"),
                )?;
                kugua_domain::update::build_fallback_release_from_tag(&tag, current_version)
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = current_version;
        anyhow::bail!("Automatic GitHub Releases check uses Windows WinHTTP on Windows hosts")
    }
}

/// Opens a strictly allowlisted `https://github.com/uuei/KuguaGC/...` URL in the default browser.
pub fn open_github_release_url(url: &str) -> anyhow::Result<()> {
    if !kugua_domain::update::is_safe_github_release_url(url) {
        anyhow::bail!("Refusing non-allowlisted release URL");
    }
    #[cfg(target_os = "windows")]
    {
        win::update::open_github_release_url(url)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
        anyhow::bail!("Opening release URL is supported on Windows desktop sessions")
    }
}

/// Downloads a small allowlisted HTTPS text asset (such as `.sha256` checksums).
pub fn download_update_text(url: &str, user_agent: &str, max_bytes: u64) -> anyhow::Result<String> {
    #[cfg(target_os = "windows")]
    {
        win::update::download_allowlisted_https_text(url, user_agent, max_bytes)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (url, user_agent, max_bytes);
        anyhow::bail!("In-app WinHTTP update downloads run on Windows hosts")
    }
}

/// Streams a GitHub Releases update asset to disk with real-time progress and instant cancellation.
pub fn download_update_file(
    url: &str,
    dest_path: &std::path::Path,
    user_agent: &str,
    max_bytes: u64,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<u64> {
    #[cfg(target_os = "windows")]
    {
        win::update::download_allowlisted_https_to_file(
            url,
            dest_path,
            user_agent,
            max_bytes,
            cancel,
            on_progress,
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (url, dest_path, user_agent, max_bytes, cancel, on_progress);
        anyhow::bail!("In-app WinHTTP update downloads run on Windows hosts")
    }
}

/// Detects whether in-app auto-update should use Portable ZIP in-place swap (portable or
/// standalone exe) or NSIS Setup EXE (installed in default or custom directory).
pub fn detect_prefer_portable_update(config_portable_mode: bool) -> bool {
    #[cfg(target_os = "windows")]
    {
        win::update::detect_prefer_portable_update(config_portable_mode)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let has_marker = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(".portable").exists()))
            .unwrap_or(false);
        has_marker || config_portable_mode
    }
}

/// Applies a SHA-256 verified KuguaGC update automatically (NSIS `/S /LAUNCH /D=<orig_dir>`
/// uninstall-then-reinstall or Unicode-safe Portable hot-swap).
pub fn apply_verified_update(
    package_path: &std::path::Path,
    kind: kugua_domain::update::UpdatePackageKind,
) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win::update::apply_verified_update(package_path, kind)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (package_path, kind);
        anyhow::bail!("Automatic update installation runs on Windows hosts")
    }
}

/// Cross-platform RAII guard for low-IO / low-CPU background scanning threads.
pub struct BackgroundIoGuard {
    #[cfg(target_os = "windows")]
    _inner: win::handles::WinBackgroundIoGuard,
}

impl BackgroundIoGuard {
    pub fn enter() -> Self {
        Self {
            #[cfg(target_os = "windows")]
            _inner: win::handles::WinBackgroundIoGuard::enter(),
        }
    }
}

/// Applies native Windows 11 rounded corners and immersive dark/light DWM frame attributes.
pub fn apply_win11_frameless_dwm(hwnd_raw: isize, dark_mode: bool) {
    #[cfg(target_os = "windows")]
    {
        win::handles::apply_win11_frameless_dwm(hwnd_raw, dark_mode);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (hwnd_raw, dark_mode);
    }
}

/// Displays a native OS error dialog (Win32 `MessageBoxW` on Windows, stderr elsewhere).
pub fn show_native_error_dialog(title: &str, message: &str) {
    #[cfg(target_os = "windows")]
    {
        win::handles::show_native_error_dialog(title, message);
    }
    #[cfg(not(target_os = "windows"))]
    {
        eprintln!("[{title}] {message}");
    }
}

/// Process-lifetime guard ensuring only ONE interactive `KuguaGC.exe` desktop window runs per
/// Windows user session. Dropping the guard releases the kernel mutex and stops the activation watcher.
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    inner: win::handles::WinSingleInstanceGuard,
}

impl SingleInstanceGuard {
    /// Starts a zero-polling background listener that invokes `on_activate` whenever a second
    /// launch tries to open `KuguaGC.exe`, and `on_replace_exit` when an elevated relaunch takes over.
    pub fn start_watchers(
        &self,
        on_activate: Arc<dyn Fn() + Send + Sync>,
        on_replace_exit: Arc<dyn Fn() + Send + Sync>,
    ) {
        #[cfg(target_os = "windows")]
        {
            self.inner.start_watchers(on_activate, on_replace_exit);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (on_activate, on_replace_exit);
        }
    }
}

pub enum SingleInstanceOutcome {
    Primary(SingleInstanceGuard),
    AlreadyRunning,
}

/// Acquires the per-session KuguaGC single-instance mutex.
/// - Normal second launch: signals the existing instance to unhide/focus (when `signal_activate` is true)
///   and returns `SingleInstanceOutcome::AlreadyRunning`.
/// - Elevated relaunch (`replace_existing = true`): signals the existing non-elevated instance to exit
///   cleanly and waits up to 3s for mutex handoff.
pub fn acquire_single_instance(
    replace_existing: bool,
    signal_activate: bool,
) -> SingleInstanceOutcome {
    #[cfg(target_os = "windows")]
    {
        match win::handles::acquire_single_instance(replace_existing, signal_activate) {
            win::handles::WinSingleInstanceOutcome::Primary(inner) => {
                SingleInstanceOutcome::Primary(SingleInstanceGuard { inner })
            }
            win::handles::WinSingleInstanceOutcome::AlreadyRunning => {
                SingleInstanceOutcome::AlreadyRunning
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (replace_existing, signal_activate);
        SingleInstanceOutcome::Primary(SingleInstanceGuard {})
    }
}

/// Restores a minimized/hidden top-level Windows window and brings it cleanly to the foreground.
pub fn bring_window_to_foreground(hwnd_raw: isize) {
    #[cfg(target_os = "windows")]
    {
        win::handles::bring_window_to_foreground(hwnd_raw);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = hwnd_raw;
    }
}
