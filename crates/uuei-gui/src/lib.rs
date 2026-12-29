#![forbid(unsafe_code)]
//! `uuei-gui`: FlClash-inspired obsidian dark desktop interface for UueiPulse by uuei.
//! Connects to `UueiPulseService` via `\\.\pipe\uuei-pulse-ipc` when running, or falls back
//! seamlessly to an in-process Portable Mode `GovernorRuntime`.
//!
//! Architecture & UX guarantees:
//! - Background Portable EcoQoS/Auto-Trim & Session 1+ UI context heartbeats run on a dedicated
//!   Condvar-paced thread so hiding/minimizing the window never pauses protection.
//! - Heavy disk operations run off the UI thread with live `ScanProgress` & instant cancellation.
//! - Proxy-aware GitHub Releases auto-update check runs non-blocking on startup & on demand.
//! - Closing the window hides cleanly to the system tray (0% UI polling until reopened), while
//!   "Exit & Restore" restores 100% of tracked processes before exiting.

mod theme;
mod widgets;

use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Margin, Rect, RichText, Stroke, Vec2};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use theme::*;
use uuei_domain::audit::AuditRecord;
use uuei_domain::config::{AppPaths, UueiPulseConfig};
use uuei_domain::disk::{build_cleanup_plan, ScanProgress};
use uuei_domain::i18n::strings;
use uuei_domain::types::{
    format_bytes, CleanupCandidate, DiskTreemapNode, DuplicateGroup, ExecutionPlan,
    ExecutionReport, FileLockHolder, Language, MemoryTrimMode, MemoryTrimReport, PlanAction,
    ProcessInfo, RiskLevel, ShadowProcessFinding, StorageSenseItem, SystemStatusSummary, UiMode,
    WslVhdxInfo,
};
use uuei_domain::update::{ReleaseInfo, UpdateCheckState, GITHUB_RELEASES_WEB_URL};
use uuei_domain::{APP_AUTHOR, APP_NAME};
use uuei_ipc::{IpcClient, IpcCommand, IpcResult};
use uuei_service::{merge_audit_logs, GovernorRuntime, InteractiveDiskExecutor};
use uuei_tray::{NativeTray, TrayAction};
use widgets::*;

/// Backend bridge: prefers privileged Named Pipe IPC (`UueiPulseService`) when reachable
/// (routing user-profile disk cleanup, Recycle Bin, WSL VHDX, Storage Sense, SQLite VACUUM,
/// dedup, and file locks through the logged-in user's interactive Session 1+ executor),
/// otherwise executes directly inside the local Portable Mode `GovernorRuntime`.
pub enum BackendBridge {
    ServiceIpc {
        client: IpcClient,
        local_disk: Box<InteractiveDiskExecutor>,
    },
    PortableLocal(Arc<GovernorRuntime>),
}

impl BackendBridge {
    pub fn connect_or_portable(paths: AppPaths) -> Self {
        let hal = uuei_sys::default_system_hal();
        let client = IpcClient::default_pipe();
        if matches!(client.send(IpcCommand::Ping), Ok(IpcResult::Pong { .. })) {
            tracing::info!("Connected to privileged UueiPulseService via Named Pipe IPC.");
            let local_disk = Box::new(InteractiveDiskExecutor::new(hal, &paths));
            return Self::ServiceIpc { client, local_disk };
        }
        let runtime = Arc::new(GovernorRuntime::new(hal, paths, false));
        Self::PortableLocal(runtime)
    }

    pub fn is_service_ipc(&self) -> bool {
        matches!(self, Self::ServiceIpc { .. })
    }

    pub fn scan_cleanup_with_progress(
        &self,
        progress: &Arc<Mutex<ScanProgress>>,
        cancel: &Arc<AtomicBool>,
    ) -> IpcResult {
        match self {
            Self::ServiceIpc { client, local_disk } => {
                let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                local_disk.scan_cleanup_with_progress(&wl, Some(progress), Some(cancel.as_ref()))
            }
            Self::PortableLocal(rt) => {
                rt.scan_cleanup_with_progress(Some(progress), Some(cancel.as_ref()))
            }
        }
    }

    pub fn dispatch(&self, cmd: IpcCommand) -> IpcResult {
        match self {
            Self::ServiceIpc { client, local_disk } => match cmd {
                IpcCommand::ScanCleanupCandidates => {
                    let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                    local_disk.scan_cleanup(&wl)
                }
                IpcCommand::ScanWslVhdx => local_disk.scan_wsl_vhdx(),
                IpcCommand::ExecutePlan(ref plan)
                    if InteractiveDiskExecutor::is_disk_only_plan(plan) =>
                {
                    let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                    local_disk.execute_disk_plan(plan, &wl)
                }
                IpcCommand::FindDuplicates { root, min_bytes } => {
                    local_disk.find_duplicates(&root, min_bytes)
                }
                IpcCommand::FindFileLocks { path } => local_disk.find_file_locks(&path),
                IpcCommand::ScanDiskTreemap { root } => {
                    if uuei_sys::is_current_process_elevated() {
                        match client.send(IpcCommand::ScanDiskTreemap { root }) {
                            Ok(res) => res,
                            Err(e) => IpcResult::Error {
                                code: "IPC_ERROR".to_string(),
                                message: e.to_string(),
                            },
                        }
                    } else {
                        local_disk.scan_treemap_local(&root)
                    }
                }
                IpcCommand::RecentAuditLogs { limit } => {
                    let svc_logs = match client.send(IpcCommand::RecentAuditLogs { limit }) {
                        Ok(IpcResult::AuditLogs(logs)) => logs,
                        _ => Vec::new(),
                    };
                    let user_logs = local_disk.recent_audit_logs(limit);
                    IpcResult::AuditLogs(merge_audit_logs(svc_logs, user_logs, limit))
                }
                other => match client.send(other) {
                    Ok(res) => res,
                    Err(e) => IpcResult::Error {
                        code: "IPC_ERROR".to_string(),
                        message: e.to_string(),
                    },
                },
            },
            Self::PortableLocal(rt) => rt.handle_command(cmd),
        }
    }

    pub fn background_tick(&self) {
        match self {
            Self::PortableLocal(rt) => rt.background_tick(),
            Self::ServiceIpc { client, .. } => {
                let (foreground_pid, visible_pids) = uuei_sys::query_desktop_ui_context();
                if foreground_pid.is_some() || !visible_pids.is_empty() {
                    let _ = client.send(IpcCommand::ReportUiContext {
                        foreground_pid,
                        visible_pids,
                    });
                }
            }
        }
    }

    pub fn restore_on_exit(&self) {
        match self {
            Self::PortableLocal(rt) => {
                let _ = rt.shutdown_and_restore();
            }
            Self::ServiceIpc { client, .. } => {
                let _ = client.send(IpcCommand::RestoreAllProcesses);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BusyKind {
    Idle,
    ScanningCleanup,
    ExecutingCleanup,
    RunningTool,
}

enum WorkerJob {
    ScanCleanup {
        update_toast: bool,
    },
    ExecuteCleanup {
        plan: ExecutionPlan,
        dry_run: bool,
    },
    ExecuteShadowReap {
        plan: ExecutionPlan,
    },
    ScanTreemap {
        root: PathBuf,
    },
    FindDuplicates {
        root: PathBuf,
        min_bytes: u64,
    },
    FindFileLocks {
        path: PathBuf,
    },
    RunStorageSense {
        handler_id: String,
        display_name: String,
    },
    VacuumSqlite {
        path: PathBuf,
    },
}

enum WorkerEvent {
    CleanupScanned {
        candidates: Vec<CleanupCandidate>,
        wsl_vhdx: Vec<WslVhdxInfo>,
        storage_sense: Vec<StorageSenseItem>,
        update_toast: bool,
        cancelled: bool,
    },
    CleanupExecuted {
        result: IpcResult,
        dry_run: bool,
    },
    ShadowReaped {
        result: IpcResult,
    },
    TreemapScanned {
        result: IpcResult,
    },
    DuplicatesFound {
        result: IpcResult,
    },
    FileLocksFound {
        result: IpcResult,
    },
    ToolExecuted {
        result: IpcResult,
        label: String,
    },
}

enum UpdateEvent {
    Checked {
        manual: bool,
        result: Result<ReleaseInfo, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Dashboard,
    Memory,
    Processes,
    ShadowRadar,
    Cleaner,
    DiskMap,
    Audit,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashProcFilter {
    TopRam,
    Managed,
}

struct ToastNotice {
    message: String,
    is_error: bool,
    created_at: Instant,
}

pub struct UueiPulseApp {
    backend: Arc<BackendBridge>,
    tray: Option<NativeTray>,
    avatar_texture: Option<egui::TextureHandle>,
    client_is_elevated: bool,
    bg_stop: Arc<AtomicBool>,
    bg_wake: Arc<(Mutex<bool>, Condvar)>,
    bg_thread: Option<JoinHandle<()>>,
    worker_tx: Option<Sender<WorkerJob>>,
    worker_rx: Receiver<WorkerEvent>,
    worker_thread: Option<JoinHandle<()>>,
    busy_kind: BusyKind,
    scan_progress: Arc<Mutex<ScanProgress>>,
    scan_cancel: Arc<AtomicBool>,
    has_scanned_cleanup: bool,
    update_tx: Sender<UpdateEvent>,
    update_rx: Receiver<UpdateEvent>,
    update_state: UpdateCheckState,
    show_update_modal: bool,
    active_tab: NavTab,
    dash_proc_filter: DashProcFilter,
    config: UueiPulseConfig,
    cjk_font_loaded: bool,
    hidden_to_tray: bool,
    exit_requested: bool,
    status: Option<SystemStatusSummary>,
    processes: Vec<ProcessInfo>,
    shadows: Vec<ShadowProcessFinding>,
    candidates: Vec<CleanupCandidate>,
    selected_candidate_ids: HashSet<String>,
    storage_sense: Vec<StorageSenseItem>,
    wsl_vhdx: Vec<WslVhdxInfo>,
    treemap_root_input: String,
    treemap: Option<DiskTreemapNode>,
    treemap_path_indices: Vec<usize>,
    dedup_root_input: String,
    duplicates: Vec<DuplicateGroup>,
    lock_check_path: String,
    file_locks: Vec<FileLockHolder>,
    sqlite_vacuum_path: String,
    audit_logs: Vec<AuditRecord>,
    ram_history: VecDeque<f32>,
    avail_gb_history: VecDeque<f32>,
    last_mem_report: Option<MemoryTrimReport>,
    last_exec_report: Option<ExecutionReport>,
    toast: Option<ToastNotice>,
    proc_filter: String,
    new_excl_proc: String,
    new_excl_path: String,
    new_proj_root: String,
    winapp2_path_input: String,
    last_refresh: Instant,
    show_about: bool,
}

impl UueiPulseApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        backend: BackendBridge,
        start_minimized: bool,
    ) -> Self {
        apply_flclash_dark_theme(&cc.egui_ctx);

        let backend = Arc::new(backend);
        let config = match backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => UueiPulseConfig::default(),
        };

        let cjk_font_loaded = if config.language == Language::ZhCn {
            install_cjk_fonts(&cc.egui_ctx)
        } else {
            false
        };

        let ctx_for_tray = cc.egui_ctx.clone();
        let tray = NativeTray::new(
            config.language,
            Some(Arc::new(move || ctx_for_tray.request_repaint())),
        )
        .ok();

        let avatar_texture = uuei_tray::decode_brand_avatar_rgba().map(|(rgba, w, h)| {
            let color_image =
                egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            cc.egui_ctx.load_texture(
                "uuei_brand_avatar",
                color_image,
                egui::TextureOptions::LINEAR,
            )
        });
        let client_is_elevated = uuei_sys::is_current_process_elevated();

        // Dedicated background governor / UI-context heartbeat thread.
        let bg_stop = Arc::new(AtomicBool::new(false));
        let bg_wake = Arc::new((Mutex::new(false), Condvar::new()));
        let bg_backend = Arc::clone(&backend);
        let bg_stop_cl = Arc::clone(&bg_stop);
        let bg_wake_cl = Arc::clone(&bg_wake);
        let bg_thread = std::thread::Builder::new()
            .name("uuei-gui-bg-tick".to_string())
            .spawn(move || {
                let (lock, cvar) = &*bg_wake_cl;
                while !bg_stop_cl.load(Ordering::Relaxed) {
                    bg_backend.background_tick();
                    if bg_stop_cl.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(guard) = lock.lock() {
                        if !*guard {
                            let _ = cvar.wait_timeout(guard, Duration::from_secs(3));
                        }
                    }
                }
            })
            .ok();

        let scan_progress = Arc::new(Mutex::new(ScanProgress::default()));
        let scan_cancel = Arc::new(AtomicBool::new(false));

        // Dedicated non-blocking disk/plan worker thread with live ScanProgress & cancel flag.
        let (job_tx, job_rx) = mpsc::channel::<WorkerJob>();
        let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();
        let worker_backend = Arc::clone(&backend);
        let worker_ctx = cc.egui_ctx.clone();
        let worker_prog = Arc::clone(&scan_progress);
        let worker_cancel = Arc::clone(&scan_cancel);
        let worker_thread = std::thread::Builder::new()
            .name("uuei-gui-worker".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let event = match job {
                        WorkerJob::ScanCleanup { update_toast } => {
                            worker_cancel.store(false, Ordering::Relaxed);
                            let candidates = match worker_backend
                                .scan_cleanup_with_progress(&worker_prog, &worker_cancel)
                            {
                                IpcResult::CleanupCandidates(items) => items,
                                _ => Vec::new(),
                            };
                            let cancelled = worker_cancel.load(Ordering::Relaxed);
                            let (wsl_vhdx, storage_sense) = if cancelled {
                                (Vec::new(), Vec::new())
                            } else {
                                let w = match worker_backend.dispatch(IpcCommand::ScanWslVhdx) {
                                    IpcResult::WslVhdx(v) => v,
                                    _ => Vec::new(),
                                };
                                let s = match worker_backend.dispatch(IpcCommand::ListStorageSense)
                                {
                                    IpcResult::StorageSense(v) => v,
                                    _ => Vec::new(),
                                };
                                (w, s)
                            };
                            WorkerEvent::CleanupScanned {
                                candidates,
                                wsl_vhdx,
                                storage_sense,
                                update_toast,
                                cancelled,
                            }
                        }
                        WorkerJob::ExecuteCleanup { plan, dry_run } => {
                            let result = worker_backend.dispatch(IpcCommand::ExecutePlan(plan));
                            WorkerEvent::CleanupExecuted { result, dry_run }
                        }
                        WorkerJob::ExecuteShadowReap { plan } => {
                            let result = worker_backend.dispatch(IpcCommand::ExecutePlan(plan));
                            WorkerEvent::ShadowReaped { result }
                        }
                        WorkerJob::ScanTreemap { root } => {
                            let result =
                                worker_backend.dispatch(IpcCommand::ScanDiskTreemap { root });
                            WorkerEvent::TreemapScanned { result }
                        }
                        WorkerJob::FindDuplicates { root, min_bytes } => {
                            let result = worker_backend
                                .dispatch(IpcCommand::FindDuplicates { root, min_bytes });
                            WorkerEvent::DuplicatesFound { result }
                        }
                        WorkerJob::FindFileLocks { path } => {
                            let result =
                                worker_backend.dispatch(IpcCommand::FindFileLocks { path });
                            WorkerEvent::FileLocksFound { result }
                        }
                        WorkerJob::RunStorageSense {
                            handler_id,
                            display_name,
                        } => {
                            let plan = ExecutionPlan {
                                plan_id: format!("storage-sense-{}", Utc::now().timestamp_millis()),
                                created_at: Utc::now(),
                                dry_run: false,
                                automated: false,
                                actions: vec![PlanAction::RunStorageSenseHandler {
                                    handler_id,
                                    display_name: display_name.clone(),
                                    estimated_bytes: 0,
                                }],
                            };
                            let result = worker_backend.dispatch(IpcCommand::ExecutePlan(plan));
                            WorkerEvent::ToolExecuted {
                                result,
                                label: display_name,
                            }
                        }
                        WorkerJob::VacuumSqlite { path } => {
                            let label = path.display().to_string();
                            let plan = ExecutionPlan {
                                plan_id: format!("sqlite-vacuum-{}", Utc::now().timestamp_millis()),
                                created_at: Utc::now(),
                                dry_run: false,
                                automated: false,
                                actions: vec![PlanAction::VacuumSqlite {
                                    rule_id: "manual.sqlite.vacuum".to_string(),
                                    path,
                                    estimated_bytes: 0,
                                }],
                            };
                            let result = worker_backend.dispatch(IpcCommand::ExecutePlan(plan));
                            WorkerEvent::ToolExecuted { result, label }
                        }
                    };
                    if ev_tx.send(event).is_err() {
                        break;
                    }
                    worker_ctx.request_repaint();
                }
            })
            .ok();

        let (update_tx, update_rx) = mpsc::channel::<UpdateEvent>();

        let default_root = if cfg!(target_os = "windows") {
            r"C:\".to_string()
        } else {
            "/tmp".to_string()
        };
        let winapp2_path_input = config
            .cleanup
            .winapp2_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();

        let check_updates_auto = config.check_updates_on_startup;

        let mut app = Self {
            backend,
            tray,
            avatar_texture,
            client_is_elevated,
            bg_stop,
            bg_wake,
            bg_thread,
            worker_tx: Some(job_tx),
            worker_rx: ev_rx,
            worker_thread,
            busy_kind: BusyKind::Idle,
            scan_progress,
            scan_cancel,
            has_scanned_cleanup: false,
            update_tx,
            update_rx,
            update_state: UpdateCheckState::Idle,
            show_update_modal: false,
            active_tab: NavTab::Dashboard,
            dash_proc_filter: DashProcFilter::TopRam,
            config,
            cjk_font_loaded,
            hidden_to_tray: start_minimized,
            exit_requested: false,
            status: None,
            processes: Vec::new(),
            shadows: Vec::new(),
            candidates: Vec::new(),
            selected_candidate_ids: HashSet::new(),
            storage_sense: Vec::new(),
            wsl_vhdx: Vec::new(),
            treemap_root_input: default_root.clone(),
            treemap: None,
            treemap_path_indices: Vec::new(),
            dedup_root_input: default_root,
            duplicates: Vec::new(),
            lock_check_path: String::new(),
            file_locks: Vec::new(),
            sqlite_vacuum_path: String::new(),
            audit_logs: Vec::new(),
            ram_history: VecDeque::with_capacity(60),
            avail_gb_history: VecDeque::with_capacity(60),
            last_mem_report: None,
            last_exec_report: None,
            toast: None,
            proc_filter: String::new(),
            new_excl_proc: String::new(),
            new_excl_path: String::new(),
            new_proj_root: String::new(),
            winapp2_path_input,
            last_refresh: Instant::now() - Duration::from_secs(10),
            show_about: false,
        };

        if !start_minimized {
            app.refresh_live_metrics();
        }
        if check_updates_auto {
            app.trigger_update_check(cc.egui_ctx.clone(), false, Duration::from_millis(1200));
        }
        app
    }

    fn is_busy(&self) -> bool {
        self.busy_kind != BusyKind::Idle
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(ToastNotice {
            message: message.into(),
            is_error,
            created_at: Instant::now(),
        });
    }

    fn trigger_update_check(&mut self, ctx: egui::Context, manual: bool, initial_delay: Duration) {
        if matches!(self.update_state, UpdateCheckState::Checking) {
            return;
        }
        self.update_state = UpdateCheckState::Checking;
        let tx = self.update_tx.clone();
        let current_ver = env!("CARGO_PKG_VERSION").to_string();
        let _ = std::thread::Builder::new()
            .name("uuei-update-check".to_string())
            .spawn(move || {
                if !initial_delay.is_zero() {
                    std::thread::sleep(initial_delay);
                }
                let result =
                    uuei_sys::check_github_latest_release(&current_ver).map_err(|e| e.to_string());
                let _ = tx.send(UpdateEvent::Checked { manual, result });
                ctx.request_repaint();
            });
    }

    fn poll_update_events(&mut self) {
        while let Ok(UpdateEvent::Checked { manual, result }) = self.update_rx.try_recv() {
            match result {
                Ok(info) => {
                    if info.is_newer {
                        let ver = info.tag_name.clone();
                        self.update_state = UpdateCheckState::Available(info);
                        if manual {
                            self.show_update_modal = true;
                        } else {
                            self.show_toast(
                                match self.config.language {
                                    Language::ZhCn => {
                                        format!("发现 GitHub 新版本 {ver}，可点击右上角查看更新")
                                    }
                                    Language::EnUs => {
                                        format!("New release {ver} available on GitHub")
                                    }
                                },
                                false,
                            );
                        }
                    } else {
                        let checked_at = Utc::now().format("%H:%M").to_string();
                        self.update_state = UpdateCheckState::UpToDate {
                            current_version: env!("CARGO_PKG_VERSION").to_string(),
                            checked_at,
                        };
                        if manual {
                            self.show_toast(
                                match self.config.language {
                                    Language::ZhCn => {
                                        format!("当前已是最新版本 v{}", env!("CARGO_PKG_VERSION"))
                                    }
                                    Language::EnUs => format!(
                                        "Already on latest version v{}",
                                        env!("CARGO_PKG_VERSION")
                                    ),
                                },
                                false,
                            );
                        }
                    }
                }
                Err(err) => {
                    self.update_state = UpdateCheckState::Failed(err.clone());
                    if manual {
                        self.show_toast(
                            match self.config.language {
                                Language::ZhCn => format!("检查更新失败：{err}"),
                                Language::EnUs => format!("Update check failed: {err}"),
                            },
                            true,
                        );
                    }
                }
            }
        }
    }

    fn enqueue_worker(&mut self, job: WorkerJob, kind: BusyKind) {
        if let Some(ref tx) = self.worker_tx {
            if tx.send(job).is_ok() {
                self.busy_kind = kind;
            }
        }
    }

    fn poll_worker_events(&mut self) {
        while let Ok(ev) = self.worker_rx.try_recv() {
            self.busy_kind = BusyKind::Idle;
            match ev {
                WorkerEvent::CleanupScanned {
                    candidates,
                    wsl_vhdx,
                    storage_sense,
                    update_toast,
                    cancelled,
                } => {
                    self.has_scanned_cleanup = true;
                    self.selected_candidate_ids.clear();
                    for item in &candidates {
                        if item.selected_by_default && item.risk == RiskLevel::Safe {
                            self.selected_candidate_ids.insert(item.id.clone());
                        }
                    }
                    let total_bytes: u64 = candidates.iter().map(|c| c.estimated_bytes).sum();
                    self.candidates = candidates;
                    self.wsl_vhdx = wsl_vhdx;
                    self.storage_sense = storage_sense;
                    if cancelled {
                        self.show_toast(
                            match self.config.language {
                                Language::ZhCn => format!(
                                    "已取消扫描（保留已发现的 {} 项，共 {}）",
                                    self.candidates.len(),
                                    format_bytes(total_bytes)
                                ),
                                Language::EnUs => format!(
                                    "Scan cancelled ({} items kept, {})",
                                    self.candidates.len(),
                                    format_bytes(total_bytes)
                                ),
                            },
                            false,
                        );
                    } else if update_toast {
                        self.show_toast(
                            match self.config.language {
                                Language::ZhCn => {
                                    if self.candidates.is_empty() {
                                        "扫描完成：系统很干净，未发现冗余缓存".to_string()
                                    } else {
                                        format!(
                                            "扫描完成：发现 {} 项，可释放 {}",
                                            self.candidates.len(),
                                            format_bytes(total_bytes)
                                        )
                                    }
                                }
                                Language::EnUs => {
                                    if self.candidates.is_empty() {
                                        "Scan complete: system is clean".to_string()
                                    } else {
                                        format!(
                                            "Scan complete: {} items ({})",
                                            self.candidates.len(),
                                            format_bytes(total_bytes)
                                        )
                                    }
                                }
                            },
                            false,
                        );
                    }
                }
                WorkerEvent::CleanupExecuted { result, dry_run } => match result {
                    IpcResult::Execution(rep) => {
                        self.show_toast(
                            match self.config.language {
                                Language::ZhCn => format!(
                                    "{}：完成 {} 项，跳过 {} 项，释放 {}",
                                    if dry_run {
                                        "清单预览"
                                    } else {
                                        "清理完成"
                                    },
                                    rep.succeeded,
                                    rep.blocked,
                                    format_bytes(rep.total_bytes_reclaimed)
                                ),
                                Language::EnUs => format!(
                                    "{}: {} ok, {} skipped, {} reclaimed",
                                    if dry_run { "Preview" } else { "Cleaned" },
                                    rep.succeeded,
                                    rep.blocked,
                                    format_bytes(rep.total_bytes_reclaimed)
                                ),
                            },
                            false,
                        );
                        self.last_exec_report = Some(rep);
                        if !dry_run {
                            if self.active_tab == NavTab::Audit {
                                self.refresh_audit_logs();
                            }
                            self.start_cleanup_scan(false);
                        }
                    }
                    IpcResult::Error { code, message } => {
                        self.show_toast(format!("[{code}] {message}"), true);
                    }
                    _ => {}
                },
                WorkerEvent::ShadowReaped { result } => {
                    match result {
                        IpcResult::Execution(rep) => {
                            self.show_toast(
                                match self.config.language {
                                    Language::ZhCn => format!(
                                        "孤儿进程已处理：完成 {} 项，拦截 {} 项",
                                        rep.succeeded, rep.blocked
                                    ),
                                    Language::EnUs => format!(
                                        "Orphan stop finished: {} ok, {} blocked",
                                        rep.succeeded, rep.blocked
                                    ),
                                },
                                false,
                            );
                            self.last_exec_report = Some(rep);
                        }
                        IpcResult::Error { code, message } => {
                            self.show_toast(format!("[{code}] {message}"), true);
                        }
                        _ => {}
                    }
                    if self.active_tab == NavTab::Audit {
                        self.refresh_audit_logs();
                    }
                    self.refresh_live_metrics();
                }
                WorkerEvent::TreemapScanned { result } => match result {
                    IpcResult::DiskTreemap(tree) => {
                        self.treemap_path_indices.clear();
                        self.treemap = Some(tree);
                    }
                    IpcResult::Error { code, message } => {
                        self.show_toast(format!("[{code}] {message}"), true);
                    }
                    _ => {}
                },
                WorkerEvent::DuplicatesFound { result } => match result {
                    IpcResult::Duplicates(dups) => {
                        self.duplicates = dups;
                    }
                    IpcResult::Error { code, message } => {
                        self.show_toast(format!("[{code}] {message}"), true);
                    }
                    _ => {}
                },
                WorkerEvent::FileLocksFound { result } => match result {
                    IpcResult::FileLocks(locks) => {
                        self.file_locks = locks;
                    }
                    IpcResult::Error { code, message } => {
                        self.show_toast(format!("[{code}] {message}"), true);
                    }
                    _ => {}
                },
                WorkerEvent::ToolExecuted { result, label } => {
                    match result {
                        IpcResult::Execution(rep) => {
                            let first_err = rep.results.iter().find_map(|r| r.error.as_deref());
                            if let Some(err) = first_err {
                                self.show_toast(format!("{label}: {err}"), true);
                            } else {
                                self.show_toast(
                                    match self.config.language {
                                        Language::ZhCn => format!(
                                            "{label} 完成，释放 {}",
                                            format_bytes(rep.total_bytes_reclaimed)
                                        ),
                                        Language::EnUs => format!(
                                            "{label} finished, {} reclaimed",
                                            format_bytes(rep.total_bytes_reclaimed)
                                        ),
                                    },
                                    false,
                                );
                            }
                            self.last_exec_report = Some(rep);
                        }
                        IpcResult::Error { code, message } => {
                            self.show_toast(format!("[{code}] {message}"), true);
                        }
                        _ => {}
                    }
                    if self.active_tab == NavTab::Audit {
                        self.refresh_audit_logs();
                    }
                }
            }
        }
    }

    fn refresh_audit_logs(&mut self) {
        if let IpcResult::AuditLogs(logs) = self
            .backend
            .dispatch(IpcCommand::RecentAuditLogs { limit: 100 })
        {
            self.audit_logs = logs;
        }
    }

    fn refresh_live_metrics(&mut self) {
        if let IpcResult::Status(st) = self.backend.dispatch(IpcCommand::GetStatus) {
            if self.ram_history.len() >= 48 {
                self.ram_history.pop_front();
            }
            self.ram_history
                .push_back(st.memory.memory_load_percent as f32);

            if self.avail_gb_history.len() >= 48 {
                self.avail_gb_history.pop_front();
            }
            let avail_gb = st.memory.available_physical_bytes as f32 / (1024.0 * 1024.0 * 1024.0);
            self.avail_gb_history.push_back(avail_gb);

            if let Some(ref tray) = self.tray {
                tray.update_tooltip(
                    st.memory.memory_load_percent,
                    st.shadow_process_count,
                    self.config.language,
                );
            }
            self.status = Some(st);
        }
        if matches!(self.active_tab, NavTab::Dashboard | NavTab::Processes) {
            if let IpcResult::Processes(p) = self.backend.dispatch(IpcCommand::ListProcesses) {
                self.processes = p;
            }
        }
        if self.active_tab == NavTab::ShadowRadar {
            if let IpcResult::ShadowProcesses(s) =
                self.backend.dispatch(IpcCommand::ScanShadowProcesses)
            {
                self.shadows = s;
            }
        }
        self.last_refresh = Instant::now();
    }

    fn start_cleanup_scan(&mut self, update_toast: bool) {
        if !self.is_busy() {
            self.scan_cancel.store(false, Ordering::Relaxed);
            if let Ok(mut p) = self.scan_progress.lock() {
                *p = ScanProgress {
                    current_label_zh: "正在初始化扫描规则…".to_string(),
                    current_label_en: "Preparing cleanup rules…".to_string(),
                    completed_rules: 0,
                    total_rules: 1,
                    files_scanned: 0,
                    candidates_found: 0,
                    bytes_found: 0,
                    cancelled: false,
                };
            }
            self.enqueue_worker(
                WorkerJob::ScanCleanup { update_toast },
                BusyKind::ScanningCleanup,
            );
        }
    }

    fn cancel_cleanup_scan(&mut self) {
        self.scan_cancel.store(true, Ordering::Relaxed);
    }

    fn execute_selected_cleanup(&mut self, dry_run: bool) {
        if self.is_busy() {
            return;
        }
        let s = strings(self.config.language);
        let selected: Vec<CleanupCandidate> = self
            .candidates
            .iter()
            .filter(|c| self.selected_candidate_ids.contains(&c.id))
            .cloned()
            .collect();
        if selected.is_empty() {
            self.show_toast(s.msg_select_item, true);
            return;
        }
        let plan = build_cleanup_plan(&selected, dry_run, false, false);
        self.enqueue_worker(
            WorkerJob::ExecuteCleanup { plan, dry_run },
            BusyKind::ExecutingCleanup,
        );
    }

    fn run_memory_trim(&mut self, mode: MemoryTrimMode, dry_run: bool) {
        match self
            .backend
            .dispatch(IpcCommand::TrimMemory { mode, dry_run })
        {
            IpcResult::MemoryTrim(rep) => {
                if !dry_run {
                    self.show_toast(self.format_trim_toast(&rep), false);
                }
                self.last_mem_report = Some(rep);
            }
            IpcResult::Error { code, message } => {
                self.show_toast(format!("[{code}] {message}"), true);
            }
            _ => {}
        }
        self.refresh_live_metrics();
    }

    fn poll_tray(&mut self, ctx: &egui::Context) {
        let s = strings(self.config.language);
        while let Some(act) = self.tray.as_ref().and_then(NativeTray::poll_action) {
            match act {
                TrayAction::OpenGui => {
                    self.hidden_to_tray = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.refresh_live_metrics();
                }
                TrayAction::QuickGentleTrim => {
                    self.run_memory_trim(MemoryTrimMode::Gentle, false);
                }
                TrayAction::ToggleEcoQoS => {
                    let next = !self.config.governor.auto_eco_qos_enabled;
                    match self.backend.dispatch(IpcCommand::SetEcoQoSEnabled(next)) {
                        IpcResult::Ack { .. } => {
                            self.config.governor.auto_eco_qos_enabled = next;
                            self.show_toast(
                                if next {
                                    s.msg_eco_enabled
                                } else {
                                    s.msg_eco_disabled
                                },
                                false,
                            );
                        }
                        IpcResult::Error { code, message } => {
                            self.show_toast(format!("[{code}] {message}"), true);
                        }
                        _ => {}
                    }
                }
                TrayAction::ExitAndRestore => {
                    self.exit_requested = true;
                    self.backend.restore_on_exit();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn format_trim_toast(&self, rep: &MemoryTrimReport) -> String {
        match self.config.language {
            Language::ZhCn => format!(
                "已释放 {} 内存（优化 {} 个后台进程）",
                format_bytes(rep.reclaimed_bytes),
                rep.trimmed_processes
            ),
            Language::EnUs => format!(
                "Reclaimed {} ({} background processes optimized)",
                format_bytes(rep.reclaimed_bytes),
                rep.trimmed_processes
            ),
        }
    }

    fn persist_config(&mut self, show_toast: bool) {
        let s = strings(self.config.language);
        match self
            .backend
            .dispatch(IpcCommand::UpdateConfig(self.config.clone()))
        {
            IpcResult::Config(saved) => {
                self.config = saved;
                if show_toast {
                    self.show_toast(s.msg_saved_ok, false);
                }
            }
            IpcResult::Error { code, message } => {
                self.show_toast(format!("[{code}] {message}"), true);
            }
            _ => {}
        }
    }

    fn recover_from_fail_closed(&mut self) {
        let lang = self.config.language;
        let ui_mode = self.config.ui_mode;
        let s = strings(lang);
        let default_cfg = UueiPulseConfig {
            language: lang,
            ui_mode,
            ..Default::default()
        };
        match self
            .backend
            .dispatch(IpcCommand::RecoverFromFailClosed(default_cfg))
        {
            IpcResult::Config(saved) => {
                self.winapp2_path_input = saved
                    .cleanup
                    .winapp2_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.config = saved;
                self.show_toast(s.msg_recover_fail_closed_ok, false);
                self.refresh_live_metrics();
            }
            IpcResult::Error { code, message } => {
                self.show_toast(format!("[{code}] {message}"), true);
            }
            _ => {}
        }
    }

    fn relaunch_admin(&mut self, ctx: &egui::Context) {
        let s = strings(self.config.language);
        match uuei_sys::relaunch_self_elevated() {
            Ok(()) => {
                self.exit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(err) => {
                self.show_toast(format!("{}{err}", s.msg_relaunch_failed), true);
            }
        }
    }

    fn active_treemap_node(&self) -> Option<&DiskTreemapNode> {
        let mut node = self.treemap.as_ref()?;
        for &idx in &self.treemap_path_indices {
            if let Some(child) = node.children.get(idx) {
                node = child;
            } else {
                break;
            }
        }
        Some(node)
    }

    fn current_page_title(&self) -> &'static str {
        let s = strings(self.config.language);
        match self.active_tab {
            NavTab::Dashboard => s.nav_dashboard,
            NavTab::Memory => s.nav_memory,
            NavTab::Processes => s.nav_processes,
            NavTab::ShadowRadar => s.nav_shadow,
            NavTab::Cleaner => s.nav_cleaner,
            NavTab::DiskMap => s.nav_diskmap,
            NavTab::Audit => s.nav_audit,
            NavTab::Settings => s.nav_settings,
        }
    }
}

impl Drop for UueiPulseApp {
    fn drop(&mut self) {
        self.scan_cancel.store(true, Ordering::Relaxed);
        self.bg_stop.store(true, Ordering::Relaxed);
        {
            let (lock, cvar) = &*self.bg_wake;
            if let Ok(mut g) = lock.lock() {
                *g = true;
                cvar.notify_all();
            }
        }
        if let Some(h) = self.bg_thread.take() {
            let _ = h.join();
        }
        self.worker_tx.take();
        if let Some(h) = self.worker_thread.take() {
            let _ = h.join();
        }
        self.backend.restore_on_exit();
    }
}

impl eframe::App for UueiPulseApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_tray(ctx);
        self.poll_worker_events();
        self.poll_update_events();

        // Auto-dismiss transient toast after 6 seconds.
        if let Some(ref t) = self.toast {
            if t.created_at.elapsed() >= Duration::from_secs(6) {
                self.toast = None;
            }
        }

        if ctx.input(|i| i.viewport().close_requested())
            && !self.exit_requested
            && self.tray.as_ref().is_some_and(NativeTray::is_real_tray)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.hidden_to_tray = true;
            return;
        }

        let is_minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.hidden_to_tray || is_minimized {
            ctx.request_repaint_after(Duration::from_secs(5));
            return;
        }

        if self.last_refresh.elapsed() >= Duration::from_millis(2500) {
            self.refresh_live_metrics();
        }
        ctx.request_repaint_after(Duration::from_millis(if self.is_busy() {
            100
        } else {
            1500
        }));

        if self.config.ui_mode == UiMode::Simple
            && matches!(self.active_tab, NavTab::DiskMap | NavTab::Audit)
        {
            self.active_tab = NavTab::Dashboard;
        }

        let s = strings(self.config.language);

        // ---------------- Left Navigation Sidebar (FlClash Style, zero duplicate app icon) ----------------
        egui::SidePanel::left("nav_panel")
            .resizable(false)
            .exact_width(196.0)
            .frame(sidebar_frame())
            .show(ctx, |ui| {
                ui.add_space(6.0);
                let is_expert = self.config.ui_mode == UiMode::Expert;
                let shadow_badge = self
                    .status
                    .as_ref()
                    .map(|st| st.shadow_process_count)
                    .filter(|&n| n > 0);

                let mut tabs: Vec<(NavTab, IconKind, &str, Option<usize>)> = vec![
                    (
                        NavTab::Dashboard,
                        IconKind::Dashboard,
                        s.nav_dashboard,
                        None,
                    ),
                    (NavTab::Memory, IconKind::Memory, s.nav_memory, None),
                    (
                        NavTab::Processes,
                        IconKind::Processes,
                        s.nav_processes,
                        None,
                    ),
                    (
                        NavTab::ShadowRadar,
                        IconKind::ShadowRadar,
                        s.nav_shadow,
                        shadow_badge,
                    ),
                    (NavTab::Cleaner, IconKind::Cleaner, s.nav_cleaner, None),
                ];
                if is_expert {
                    tabs.push((NavTab::DiskMap, IconKind::DiskMap, s.nav_diskmap, None));
                    tabs.push((NavTab::Audit, IconKind::Audit, s.nav_audit, None));
                }
                tabs.push((NavTab::Settings, IconKind::Settings, s.nav_settings, None));

                ui.spacing_mut().item_spacing.y = 4.0;
                for (tab, icon, label, badge) in tabs {
                    if sidebar_nav_item(ui, icon, label, self.active_tab == tab, badge).clicked() {
                        self.active_tab = tab;
                        if tab == NavTab::Audit {
                            self.refresh_audit_logs();
                        }
                        self.refresh_live_metrics();
                    }
                }

                // Subtle bottom footer: version + connection status + update pill (never repeats icon!)
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(2.0);
                    let conn_txt = match (self.backend.is_service_ipc(), self.config.language) {
                        (true, Language::ZhCn) => "服务已连接",
                        (true, Language::EnUs) => "Service",
                        (false, Language::ZhCn) => "便携运行",
                        (false, Language::EnUs) => "Portable",
                    };
                    let footer_resp = ui
                        .horizontal(|ui| {
                            ui.add_space(6.0);
                            let dot_color = if self
                                .status
                                .as_ref()
                                .is_some_and(|st| st.safe_read_only_mode)
                            {
                                RED
                            } else {
                                GREEN
                            };
                            let (dot_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(8.0), egui::Sense::hover());
                            ui.painter()
                                .circle_filled(dot_rect.center(), 3.5, dot_color);
                            ui.label(
                                RichText::new(format!(
                                    "v{} · {conn_txt}",
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .size(11.5)
                                .color(TEXT_MUTED),
                            );
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if footer_resp.clicked() {
                        self.show_about = true;
                    }

                    if let UpdateCheckState::Available(ref info) = self.update_state {
                        ui.add_space(6.0);
                        let label = format!("{} {}", s.lbl_update_available, info.tag_name);
                        if pill_button(
                            ui,
                            &label,
                            GREEN,
                            GREEN_BG,
                            Color32::from_rgba_unmultiplied(34, 197, 94, 70),
                            true,
                        )
                        .clicked()
                        {
                            self.show_update_modal = true;
                        }
                    }
                });
            });

        // ---------------- Main Workspace Canvas ----------------
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_CANVAS)
                    .inner_margin(Margin::symmetric(24, 18)),
            )
            .show(ctx, |ui| {
                // Crisp FlClash Page Header (Title on left, subtle minimal pills on right)
                let mut want_relaunch_admin = false;
                let mut want_check_update = false;

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(self.current_page_title())
                            .size(22.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        // Compact About pill
                        let about_lbl = match self.config.language {
                            Language::ZhCn => "关于",
                            Language::EnUs => "About",
                        };
                        if pill_button(ui, about_lbl, TEXT_SECONDARY, BG_CARD, BORDER, false)
                            .clicked()
                        {
                            self.show_about = !self.show_about;
                        }

                        // Compact Language toggle pill
                        let lang_lbl = match self.config.language {
                            Language::ZhCn => "EN",
                            Language::EnUs => "中文",
                        };
                        if pill_button(ui, lang_lbl, TEXT_SECONDARY, BG_CARD, BORDER, false)
                            .clicked()
                        {
                            self.config.language = match self.config.language {
                                Language::ZhCn => Language::EnUs,
                                Language::EnUs => Language::ZhCn,
                            };
                            if self.config.language == Language::ZhCn && !self.cjk_font_loaded {
                                self.cjk_font_loaded = install_cjk_fonts(ctx);
                            }
                            if let Some(ref mut tray) = self.tray {
                                tray.set_language(self.config.language);
                            }
                            if self.backend.is_service_ipc() && !self.client_is_elevated {
                                let new_s = strings(self.config.language);
                                self.show_toast(new_s.msg_local_ui_only, false);
                            } else {
                                self.persist_config(false);
                            }
                        }

                        // GitHub Update badge pill (visible when update available, or quick check)
                        match &self.update_state {
                            UpdateCheckState::Available(info) => {
                                let txt = format!("{} {}", s.lbl_update_available, info.tag_name);
                                if pill_button(
                                    ui,
                                    &txt,
                                    GREEN,
                                    GREEN_BG,
                                    Color32::from_rgba_unmultiplied(34, 197, 94, 80),
                                    true,
                                )
                                .clicked()
                                {
                                    self.show_update_modal = true;
                                }
                            }
                            UpdateCheckState::Checking => {
                                status_pill(ui, s.lbl_update_checking, ACCENT_CYAN, BG_CARD, true);
                            }
                            _ => {
                                if pill_button(
                                    ui,
                                    s.btn_check_update,
                                    TEXT_SECONDARY,
                                    BG_CARD,
                                    BORDER,
                                    false,
                                )
                                .clicked()
                                {
                                    want_check_update = true;
                                }
                            }
                        }

                        // Subtle Elevation pill on Windows when non-elevated
                        let needs_admin_hint = cfg!(target_os = "windows")
                            && ((self.backend.is_service_ipc() && !self.client_is_elevated)
                                || self.status.as_ref().is_some_and(|st| !st.is_elevated));
                        if needs_admin_hint
                            && pill_button(
                                ui,
                                s.btn_relaunch_admin,
                                AMBER,
                                AMBER_BG,
                                Color32::from_rgba_unmultiplied(245, 158, 11, 70),
                                true,
                            )
                            .on_hover_text(if self.backend.is_service_ipc() {
                                s.banner_service_non_elevated
                            } else {
                                s.banner_portable_limited
                            })
                            .clicked()
                        {
                            want_relaunch_admin = true;
                        }
                    });
                });

                if want_relaunch_admin {
                    self.relaunch_admin(ctx);
                }
                if want_check_update {
                    self.trigger_update_check(ctx.clone(), true, Duration::ZERO);
                }

                ui.add_space(12.0);

                // Critical Fail-Closed alert banner (only shown when config/whitelist is broken)
                let mut trigger_recover = false;
                if let Some(ref st) = self.status {
                    if st.safe_read_only_mode {
                        egui::Frame::new()
                            .fill(RED_BG)
                            .stroke(Stroke::new(
                                1.0_f32,
                                Color32::from_rgba_unmultiplied(239, 68, 68, 90),
                            ))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(s.banner_fail_closed).color(RED).strong(),
                                    );
                                    if let Some(ref r) = st.safe_mode_reason {
                                        ui.label(RichText::new(r).size(12.0).color(TEXT_SECONDARY));
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if secondary_button(ui, s.btn_recover_fail_closed, true)
                                                .clicked()
                                            {
                                                trigger_recover = true;
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(10.0);
                    }
                }
                if trigger_recover {
                    self.recover_from_fail_closed();
                }

                // Sleek dismissible toast pill (auto-dismisses after 6s)
                let mut dismiss_toast = false;
                if let Some(ref notice) = self.toast {
                    let (fg, bg, brd) = if notice.is_error {
                        (
                            RED,
                            RED_BG,
                            Color32::from_rgba_unmultiplied(239, 68, 68, 80),
                        )
                    } else {
                        (
                            GREEN,
                            GREEN_BG,
                            Color32::from_rgba_unmultiplied(34, 197, 94, 70),
                        )
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0_f32, brd))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(14, 9))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&notice.message).color(fg).size(13.0));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×").color(TEXT_SECONDARY),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            dismiss_toast = true;
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(10.0);
                }
                if dismiss_toast {
                    self.toast = None;
                }

                // Active Page Body
                if self.active_tab == NavTab::Processes {
                    self.ui_processes(ui);
                } else {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| match self.active_tab {
                            NavTab::Dashboard => self.ui_dashboard(ui, ctx),
                            NavTab::Memory => self.ui_memory(ui),
                            NavTab::Processes => unreachable!(),
                            NavTab::ShadowRadar => self.ui_shadow_radar(ui),
                            NavTab::Cleaner => self.ui_cleaner(ui),
                            NavTab::DiskMap => self.ui_disk_map(ui),
                            NavTab::Audit => self.ui_audit(ui),
                            NavTab::Settings => self.ui_settings(ui, ctx),
                        });
                }
            });

        // ---------------- GitHub Update Modal ----------------
        if self.show_update_modal {
            let mut open = true;
            let info_opt = match &self.update_state {
                UpdateCheckState::Available(info) => Some(info.clone()),
                _ => None,
            };
            if let Some(info) = info_opt {
                egui::Window::new(s.lbl_update_modal_title)
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .default_width(460.0)
                    .show(ctx, |ui| {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            status_pill(
                                ui,
                                &format!("v{}", env!("CARGO_PKG_VERSION")),
                                TEXT_SECONDARY,
                                BG_SUBCARD,
                                false,
                            );
                            ui.label(RichText::new("->").color(TEXT_MUTED));
                            status_pill(ui, &info.tag_name, GREEN, GREEN_BG, true);
                            if !info.published_at.is_empty() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(&info.published_at)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            }
                        });
                        ui.add_space(10.0);
                        ui.label(RichText::new(&info.title).strong().size(15.0));
                        if !info.body_summary.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(s.lbl_update_notes)
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                            sub_tile_frame().show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(&info.body_summary)
                                                .size(12.5)
                                                .color(TEXT_SECONDARY),
                                        );
                                    });
                            });
                        }
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            if primary_button(ui, s.btn_download_update, true).clicked() {
                                let url = if info.html_url.is_empty() {
                                    GITHUB_RELEASES_WEB_URL
                                } else {
                                    &info.html_url
                                };
                                match uuei_sys::open_github_release_url(url) {
                                    Ok(()) => {
                                        self.show_update_modal = false;
                                    }
                                    Err(err) => {
                                        self.show_toast(err.to_string(), true);
                                    }
                                }
                            }
                            if secondary_button(ui, s.btn_later, true).clicked() {
                                self.show_update_modal = false;
                            }
                        });
                    });
                if !open {
                    self.show_update_modal = false;
                }
            } else {
                self.show_update_modal = false;
            }
        }

        // ---------------- About Modal (single clean place for brand avatar inside UI) ----------------
        if self.show_about {
            let mut open = true;
            let about_title = match self.config.language {
                Language::ZhCn => format!("关于 {APP_NAME}"),
                Language::EnUs => format!("About {APP_NAME}"),
            };
            egui::Window::new(about_title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .default_width(420.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(ref tex) = self.avatar_texture {
                            ui.add(
                                egui::Image::new((tex.id(), egui::vec2(56.0, 56.0)))
                                    .corner_radius(CornerRadius::same(14)),
                            );
                        }
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!("{APP_NAME} v{}", env!("CARGO_PKG_VERSION")))
                                    .size(18.0)
                                    .strong(),
                            );
                            ui.label(
                                RichText::new(format!("by {APP_AUTHOR}"))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(s.about_credit)
                                    .size(12.5)
                                    .color(TEXT_SECONDARY),
                            );
                        });
                    });
                    ui.add_space(12.0);
                    sub_tile_frame().show(ui, |ui| {
                        ui.label(
                            RichText::new(s.lbl_about_repo)
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        );
                        ui.label(
                            RichText::new(s.lbl_about_service)
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        );
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, s.btn_check_update, true).clicked() {
                            self.trigger_update_check(ctx.clone(), true, Duration::ZERO);
                        }
                        if secondary_button(ui, s.btn_ok, true).clicked() {
                            self.show_about = false;
                        }
                    });
                });
            if !open {
                self.show_about = false;
            }
        }
    }
}

impl UueiPulseApp {
    /// FlClash-inspired Bento Dashboard layout.
    fn ui_dashboard(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let s = strings(self.config.language);
        let st_opt = self.status.clone();
        let avail_w = (ui.available_width() - 4.0).max(640.0);
        let gap = 12.0;

        // ==================== ROW 1: Hero Status Card + RAM Sparkline + Available/VRAM Sparkline ====================
        let col1_w = ((avail_w - gap * 2.0) * 0.44).max(280.0);
        let col2_w = ((avail_w - gap * 2.0 - col1_w) * 0.5).max(180.0);
        let row1_h = 168.0;

        let mut want_quick_trim = false;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // Card 1: Hero Status Card (FlClash top-left card)
            ui.allocate_ui_with_layout(
                Vec2::new(col1_w, row1_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(col1_w - 34.0, row1_h - 34.0));
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(
                                        Vec2::splat(16.0),
                                        egui::Sense::hover(),
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        ir,
                                        IconKind::Activity,
                                        TEXT_SECONDARY,
                                    );
                                    ui.label(
                                        RichText::new(s.lbl_status)
                                            .size(13.0)
                                            .color(TEXT_SECONDARY),
                                    );
                                    let is_safe =
                                        st_opt.as_ref().is_some_and(|st| st.safe_read_only_mode);
                                    if is_safe {
                                        status_pill(ui, s.lbl_safe_mode, RED, RED_BG, true);
                                    } else {
                                        status_pill(ui, s.lbl_running, GREEN, GREEN_BG, true);
                                    }
                                });

                                ui.add_space(10.0);
                                let mode_display = match st_opt.as_ref().map(|x| x.mode.as_str()) {
                                    Some("service") => s.lbl_mode_service,
                                    Some("portable") => s.lbl_mode_portable,
                                    _ => s.lbl_mode_standalone,
                                };
                                ui.label(
                                    RichText::new(mode_display)
                                        .size(21.0)
                                        .strong()
                                        .color(TEXT_PRIMARY),
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let etw_on = st_opt.as_ref().is_some_and(|st| st.etw_active);
                                    status_pill(
                                        ui,
                                        if etw_on {
                                            s.lbl_etw_active
                                        } else {
                                            s.lbl_snapshot_mode
                                        },
                                        if etw_on { GREEN } else { ACCENT_CYAN },
                                        if etw_on { GREEN_BG } else { BG_SUBCARD },
                                        false,
                                    );
                                    let elevated = st_opt.as_ref().is_some_and(|st| st.is_elevated)
                                        || self.client_is_elevated;
                                    let priv_txt = match (elevated, self.config.language) {
                                        (true, Language::ZhCn) => "完整权限",
                                        (true, Language::EnUs) => "Elevated",
                                        (false, Language::ZhCn) => "标准权限",
                                        (false, Language::EnUs) => "Standard",
                                    };
                                    status_pill(
                                        ui,
                                        priv_txt,
                                        if elevated { TEXT_PRIMARY } else { AMBER },
                                        if elevated { BG_SUBCARD } else { AMBER_BG },
                                        false,
                                    );
                                });

                                ui.add_space(10.0);
                                let (procs_n, eco_n, frz_n) = st_opt
                                    .as_ref()
                                    .map(|st| {
                                        (
                                            st.process_count,
                                            st.managed_eco_qos_count,
                                            st.suspended_count,
                                        )
                                    })
                                    .unwrap_or((0, 0, 0));
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("{}: {procs_n}", s.lbl_total_procs))
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    );
                                    ui.label(RichText::new("·").color(TEXT_MUTED));
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {eco_n} / {frz_n}",
                                            s.card_eco_frozen
                                        ))
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                    );
                                });
                            });

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.add_space(4.0);
                                    ui.vertical_centered(|ui| {
                                        ui.add_space(16.0);
                                        if hero_action_orb(ui, s.btn_gentle_trim).clicked() {
                                            want_quick_trim = true;
                                        }
                                        let orb_lbl = match self.config.language {
                                            Language::ZhCn => "一键瘦身",
                                            Language::EnUs => "Optimize",
                                        };
                                        ui.label(
                                            RichText::new(orb_lbl).size(11.0).color(TEXT_MUTED),
                                        );
                                    });
                                },
                            );
                        });
                    });
                },
            );

            // Card 2: Physical RAM Sparkline Card (FlClash Upload card)
            ui.allocate_ui_with_layout(
                Vec2::new(col2_w, row1_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(col2_w - 34.0, row1_h - 34.0));
                        let (load_pct, used_b, total_b) = st_opt
                            .as_ref()
                            .map(|st| {
                                (
                                    st.memory.memory_load_percent,
                                    st.memory.used_physical_bytes,
                                    st.memory.total_physical_bytes,
                                )
                            })
                            .unwrap_or((0, 0, 1));
                        let peak_ram = self
                            .ram_history
                            .iter()
                            .copied()
                            .fold(load_pct as f32, f32::max);

                        ui.horizontal(|ui| {
                            ui.label(RichText::new(s.card_ram).size(13.0).color(TEXT_SECONDARY));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let peak_lbl = match self.config.language {
                                        Language::ZhCn => format!("峰值 {:.0}%", peak_ram),
                                        Language::EnUs => format!("Peak {:.0}%", peak_ram),
                                    };
                                    ui.label(RichText::new(peak_lbl).size(11.5).color(TEXT_MUTED));
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("{load_pct}%"))
                                    .size(26.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                        });
                        ui.label(
                            RichText::new(format!(
                                "{} / {}",
                                format_bytes(used_b),
                                format_bytes(total_b)
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        let line_col = if load_pct >= self.config.memory.high_watermark_percent {
                            AMBER
                        } else {
                            ACCENT_BLUE
                        };
                        sparkline_area_chart(ui, &self.ram_history, 46.0, line_col, 100.0);
                    });
                },
            );

            // Card 3: Available RAM & GPU VRAM Card (FlClash Download card)
            ui.allocate_ui_with_layout(
                Vec2::new(col2_w, row1_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(col2_w - 34.0, row1_h - 34.0));
                        let (avail_b, total_b, vram_b) = st_opt
                            .as_ref()
                            .map(|st| {
                                (
                                    st.memory.available_physical_bytes,
                                    st.memory.total_physical_bytes,
                                    st.total_gpu_vram_used_bytes,
                                )
                            })
                            .unwrap_or((0, 1, 0));
                        let total_gb = (total_b as f32 / (1024.0 * 1024.0 * 1024.0)).max(1.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(s.lbl_available)
                                    .size(13.0)
                                    .color(TEXT_SECONDARY),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {}",
                                            s.card_vram,
                                            format_bytes(vram_b)
                                        ))
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                    );
                                },
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format_bytes(avail_b))
                                .size(26.0)
                                .strong()
                                .color(TEXT_PRIMARY),
                        );
                        let free_pct = ((avail_b as f64 / total_b.max(1) as f64) * 100.0).round();
                        let sub_txt = match self.config.language {
                            Language::ZhCn => format!("剩余可用比例 {free_pct:.0}%"),
                            Language::EnUs => format!("Free headroom {free_pct:.0}%"),
                        };
                        ui.label(RichText::new(sub_txt).size(11.5).color(TEXT_MUTED));
                        ui.add_space(6.0);
                        sparkline_area_chart(
                            ui,
                            &self.avail_gb_history,
                            46.0,
                            ACCENT_CYAN,
                            total_gb,
                        );
                    });
                },
            );
        });

        if want_quick_trim {
            self.run_memory_trim(MemoryTrimMode::Gentle, false);
        }

        ui.add_space(gap);

        // ==================== ROW 2: Mode Segmented Control + Quick Toggle Switches (FlClash Row 2) ====================
        let seg_w = ((avail_w - gap * 2.0) * 0.44).max(280.0);
        let sw_w = ((avail_w - gap * 2.0 - seg_w) * 0.5).max(180.0);

        let mut mode_changed = false;
        let mut eco_toggled: Option<bool> = None;
        let mut auto_trim_toggled = false;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // Mode switcher card (`界面模式: [简易] [专家]`)
            ui.allocate_ui_with_layout(
                Vec2::new(seg_w, 56.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_min_width(seg_w - 30.0);
                            ui.horizontal(|ui| {
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                                paint_icon(ui.painter(), ir, IconKind::Sliders, TEXT_SECONDARY);
                                let lbl = match self.config.language {
                                    Language::ZhCn => "视图模式",
                                    Language::EnUs => "View Mode",
                                };
                                ui.label(RichText::new(lbl).size(13.0).color(TEXT_SECONDARY));
                                ui.add_space(8.0);
                                if segmented_control(
                                    ui,
                                    &mut self.config.ui_mode,
                                    &[
                                        (UiMode::Simple, s.mode_simple),
                                        (UiMode::Expert, s.mode_expert),
                                    ],
                                ) {
                                    mode_changed = true;
                                }
                            });
                        });
                },
            );

            // Toggle Card 1: Background EcoQoS
            ui.allocate_ui_with_layout(
                Vec2::new(sw_w, 56.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 14))
                        .show(ui, |ui| {
                            ui.set_min_width(sw_w - 30.0);
                            ui.horizontal(|ui| {
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                                paint_icon(
                                    ui.painter(),
                                    ir,
                                    IconKind::Bolt,
                                    if self.config.governor.auto_eco_qos_enabled {
                                        ACCENT_BLUE
                                    } else {
                                        TEXT_MUTED
                                    },
                                );
                                let lbl = match self.config.language {
                                    Language::ZhCn => "智能能效",
                                    Language::EnUs => "Auto EcoQoS",
                                };
                                ui.label(RichText::new(lbl).size(13.5).color(TEXT_PRIMARY));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let mut val = self.config.governor.auto_eco_qos_enabled;
                                        if toggle_switch(ui, &mut val).changed() {
                                            eco_toggled = Some(val);
                                        }
                                    },
                                );
                            });
                        });
                },
            );

            // Toggle Card 2: High-Watermark Auto Trim
            ui.allocate_ui_with_layout(
                Vec2::new(sw_w, 56.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    egui::Frame::new()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(14, 14))
                        .show(ui, |ui| {
                            ui.set_min_width(sw_w - 30.0);
                            ui.horizontal(|ui| {
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
                                paint_icon(
                                    ui.painter(),
                                    ir,
                                    IconKind::Shield,
                                    if self.config.memory.auto_trim_enabled {
                                        ACCENT_BLUE
                                    } else {
                                        TEXT_MUTED
                                    },
                                );
                                let lbl = match self.config.language {
                                    Language::ZhCn => "自动瘦身",
                                    Language::EnUs => "Auto Trim",
                                };
                                ui.label(RichText::new(lbl).size(13.5).color(TEXT_PRIMARY));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if toggle_switch(
                                            ui,
                                            &mut self.config.memory.auto_trim_enabled,
                                        )
                                        .changed()
                                        {
                                            auto_trim_toggled = true;
                                        }
                                    },
                                );
                            });
                        });
                },
            );
        });

        if mode_changed {
            if self.backend.is_service_ipc() && !self.client_is_elevated {
                self.show_toast(s.msg_local_ui_only, false);
            } else {
                self.persist_config(false);
            }
        }
        if let Some(next_eco) = eco_toggled {
            match self
                .backend
                .dispatch(IpcCommand::SetEcoQoSEnabled(next_eco))
            {
                IpcResult::Ack { .. } => {
                    self.config.governor.auto_eco_qos_enabled = next_eco;
                    self.show_toast(
                        if next_eco {
                            s.msg_eco_enabled
                        } else {
                            s.msg_eco_disabled
                        },
                        false,
                    );
                }
                IpcResult::Error { code, message } => {
                    self.show_toast(format!("[{code}] {message}"), true);
                }
                _ => {}
            }
        }
        if auto_trim_toggled {
            self.persist_config(true);
        }

        ui.add_space(gap);

        // ==================== ROW 3: Cleanup Summary + System Health 2x2 Grid (FlClash Row 3) ====================
        let left3_w = ((avail_w - gap) * 0.38).max(260.0);
        let right3_w = (avail_w - gap - left3_w).max(340.0);
        let row3_h = 186.0;
        let mut goto_cleaner_scan = false;
        let mut want_update_click = false;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // Left: Cleaner Summary Card
            ui.allocate_ui_with_layout(
                Vec2::new(left3_w, row3_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(left3_w - 34.0, row3_h - 34.0));
                        ui.horizontal(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                            paint_icon(ui.painter(), ir, IconKind::Cleaner, TEXT_SECONDARY);
                            ui.label(
                                RichText::new(s.nav_cleaner)
                                    .size(13.0)
                                    .color(TEXT_SECONDARY),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let rec_txt = match self.config.language {
                                        Language::ZhCn => "回收站优先",
                                        Language::EnUs => "Recycle First",
                                    };
                                    status_pill(
                                        ui,
                                        rec_txt,
                                        if self.config.cleanup.recycle_bin_first {
                                            GREEN
                                        } else {
                                            AMBER
                                        },
                                        if self.config.cleanup.recycle_bin_first {
                                            GREEN_BG
                                        } else {
                                            AMBER_BG
                                        },
                                        false,
                                    );
                                },
                            );
                        });
                        ui.add_space(14.0);
                        let found_bytes: u64 =
                            self.candidates.iter().map(|c| c.estimated_bytes).sum();
                        if self.has_scanned_cleanup {
                            ui.label(
                                RichText::new(format_bytes(found_bytes))
                                    .size(24.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            let sub = match self.config.language {
                                Language::ZhCn => {
                                    format!("已发现 {} 个可评估清理项", self.candidates.len())
                                }
                                Language::EnUs => {
                                    format!("{} cleanable items discovered", self.candidates.len())
                                }
                            };
                            ui.label(RichText::new(sub).size(12.0).color(TEXT_MUTED));
                        } else {
                            let ready = match self.config.language {
                                Language::ZhCn => "待体检",
                                Language::EnUs => "Ready to Scan",
                            };
                            ui.label(RichText::new(ready).size(22.0).strong().color(TEXT_PRIMARY));
                            ui.add_space(2.0);
                            let sub = match self.config.language {
                                Language::ZhCn => "支持 AI 缓存、IDE 日志与包管理器缓存",
                                Language::EnUs => "AI caches, IDE logs & dev package caches",
                            };
                            ui.label(RichText::new(sub).size(12.0).color(TEXT_MUTED));
                        }
                        ui.add_space(18.0);
                        if primary_button(ui, s.btn_scan_now, !self.is_busy()).clicked() {
                            goto_cleaner_scan = true;
                        }
                    });
                },
            );

            // Right: Service & System Health 2x2 Card (exact match to FlClash 服务状态)
            ui.allocate_ui_with_layout(
                Vec2::new(right3_w, row3_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(right3_w - 34.0, row3_h - 34.0));
                        let health_title = match self.config.language {
                            Language::ZhCn => "核心模块状态",
                            Language::EnUs => "Core Modules",
                        };
                        let all_ok = !st_opt.as_ref().is_some_and(|st| st.safe_read_only_mode);
                        ui.horizontal(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                            paint_icon(ui.painter(), ir, IconKind::Shield, TEXT_SECONDARY);
                            ui.label(RichText::new(health_title).size(13.0).color(TEXT_SECONDARY));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let badge_txt = match (all_ok, self.config.language) {
                                        (true, Language::ZhCn) => "全部正常",
                                        (true, Language::EnUs) => "All Healthy",
                                        (false, Language::ZhCn) => "需关注",
                                        (false, Language::EnUs) => "Attention",
                                    };
                                    status_pill(
                                        ui,
                                        badge_txt,
                                        if all_ok { GREEN } else { RED },
                                        if all_ok { GREEN_BG } else { RED_BG },
                                        false,
                                    );
                                },
                            );
                        });
                        ui.add_space(10.0);

                        let tile_w = ((right3_w - 34.0 - 10.0) * 0.5).max(130.0);
                        let (etw_on, shadow_cnt) = st_opt
                            .as_ref()
                            .map(|st| (st.etw_active, st.shadow_process_count))
                            .unwrap_or((false, 0));

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            health_mini_tile(
                                ui,
                                tile_w,
                                match self.config.language {
                                    Language::ZhCn => "进程监控",
                                    Language::EnUs => "Lineage Monitor",
                                },
                                if etw_on {
                                    s.lbl_etw_active
                                } else {
                                    s.lbl_snapshot_mode
                                },
                                if etw_on { GREEN } else { ACCENT_CYAN },
                            );
                            health_mini_tile(
                                ui,
                                tile_w,
                                s.nav_shadow,
                                &match self.config.language {
                                    Language::ZhCn => {
                                        if shadow_cnt == 0 {
                                            "无异常孤儿".to_string()
                                        } else {
                                            format!("发现 {shadow_cnt} 个")
                                        }
                                    }
                                    Language::EnUs => {
                                        if shadow_cnt == 0 {
                                            "None detected".to_string()
                                        } else {
                                            format!("{shadow_cnt} flagged")
                                        }
                                    }
                                },
                                if shadow_cnt == 0 { GREEN } else { AMBER },
                            );
                        });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            health_mini_tile(
                                ui,
                                tile_w,
                                match self.config.language {
                                    Language::ZhCn => "安全白名单",
                                    Language::EnUs => "Safety Policy",
                                },
                                &match (all_ok, self.config.language) {
                                    (true, Language::ZhCn) => format!(
                                        "保护 {} 项规则",
                                        self.config.whitelist.excluded_processes.len()
                                            + self.config.whitelist.excluded_paths.len()
                                    ),
                                    (true, Language::EnUs) => format!(
                                        "{} exclusions active",
                                        self.config.whitelist.excluded_processes.len()
                                            + self.config.whitelist.excluded_paths.len()
                                    ),
                                    (false, Language::ZhCn) => "只读熔断中".to_string(),
                                    (false, Language::EnUs) => "Fail-Closed".to_string(),
                                },
                                if all_ok { GREEN } else { RED },
                            );

                            // Clickable GitHub Update Status mini tile!
                            let (upd_sub, upd_dot) = match &self.update_state {
                                UpdateCheckState::Idle => (
                                    format!(
                                        "v{} · {}",
                                        env!("CARGO_PKG_VERSION"),
                                        s.btn_check_update
                                    ),
                                    TEXT_MUTED,
                                ),
                                UpdateCheckState::Checking => {
                                    (s.lbl_update_checking.to_string(), ACCENT_CYAN)
                                }
                                UpdateCheckState::UpToDate { .. } => (
                                    format!(
                                        "{} v{}",
                                        s.lbl_update_latest,
                                        env!("CARGO_PKG_VERSION")
                                    ),
                                    GREEN,
                                ),
                                UpdateCheckState::Available(info) => (
                                    format!("{} {}", s.lbl_update_available, info.tag_name),
                                    AMBER,
                                ),
                                UpdateCheckState::Failed(_) => (
                                    match self.config.language {
                                        Language::ZhCn => "点击重试检查".to_string(),
                                        Language::EnUs => "Click to retry".to_string(),
                                    },
                                    TEXT_MUTED,
                                ),
                            };
                            let resp = health_mini_tile(
                                ui,
                                tile_w,
                                match self.config.language {
                                    Language::ZhCn => "GitHub 版本更新",
                                    Language::EnUs => "GitHub Releases",
                                },
                                &upd_sub,
                                upd_dot,
                            );
                            if resp.clicked() {
                                want_update_click = true;
                            }
                        });
                    });
                },
            );
        });

        if goto_cleaner_scan {
            self.active_tab = NavTab::Cleaner;
            self.start_cleanup_scan(true);
        }
        if want_update_click {
            if matches!(self.update_state, UpdateCheckState::Available(_)) {
                self.show_update_modal = true;
            } else {
                self.trigger_update_check(ctx.clone(), true, Duration::ZERO);
            }
        }

        ui.add_space(gap);

        // ==================== ROW 4: Live Top Processes Table + Quick Actions (FlClash Row 4) ====================
        let proc_w = ((avail_w - gap) * 0.62).max(380.0);
        let side_w = (avail_w - gap - proc_w).max(230.0);
        let row4_h = 278.0;
        let mut goto_tab: Option<NavTab> = None;
        let mut want_restore_all = false;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;

            // Bottom-left: Live Processes Table Card (exact match to FlClash 实时连接 card)
            ui.allocate_ui_with_layout(
                Vec2::new(proc_w, row4_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(proc_w - 34.0, row4_h - 34.0));
                        ui.horizontal(|ui| {
                            let tab1 = match self.config.language {
                                Language::ZhCn => format!("{} 内存排行", self.processes.len()),
                                Language::EnUs => format!("{} Top Memory", self.processes.len()),
                            };
                            let tab2 = match self.config.language {
                                Language::ZhCn => "已优化进程",
                                Language::EnUs => "Managed",
                            };
                            segmented_control(
                                ui,
                                &mut self.dash_proc_filter,
                                &[
                                    (DashProcFilter::TopRam, tab1.as_str()),
                                    (DashProcFilter::Managed, tab2),
                                ],
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let more = match self.config.language {
                                        Language::ZhCn => "查看全部 >",
                                        Language::EnUs => "View all >",
                                    };
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(more).size(12.0).color(TEXT_MUTED),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        goto_tab = Some(NavTab::Processes);
                                    }
                                },
                            );
                        });
                        ui.add_space(10.0);

                        // Table Header
                        let inner_w = ui.available_width();
                        let name_w = (inner_w - 230.0).max(140.0);
                        ui.horizontal(|ui| {
                            left_cell(ui, name_w, 18.0, |ui| {
                                ui.label(RichText::new(s.col_process).size(11.5).color(TEXT_MUTED));
                            });
                            left_cell(ui, 78.0, 18.0, |ui| {
                                ui.label(
                                    RichText::new(s.col_private_ram)
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            });
                            left_cell(ui, 66.0, 18.0, |ui| {
                                ui.label(RichText::new(s.col_vram).size(11.5).color(TEXT_MUTED));
                            });
                            left_cell(ui, 66.0, 18.0, |ui| {
                                ui.label(RichText::new(s.col_state).size(11.5).color(TEXT_MUTED));
                            });
                        });
                        ui.add_space(4.0);

                        let filtered: Vec<&ProcessInfo> = self
                            .processes
                            .iter()
                            .filter(|p| match self.dash_proc_filter {
                                DashProcFilter::TopRam => true,
                                DashProcFilter::Managed => p.eco_qos_enabled || p.is_suspended,
                            })
                            .take(6)
                            .collect();

                        if filtered.is_empty() {
                            ui.add_space(18.0);
                            let empty_txt = match self.config.language {
                                Language::ZhCn => "暂无符合筛选条件的进程",
                                Language::EnUs => "No matching processes",
                            };
                            ui.label(RichText::new(empty_txt).color(TEXT_MUTED).size(12.5));
                        } else {
                            ui.spacing_mut().item_spacing.y = 6.0;
                            for p in filtered {
                                ui.horizontal(|ui| {
                                    left_cell(ui, name_w, 24.0, |ui| {
                                        monogram_avatar(ui, &p.name);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&p.name)
                                                    .size(13.0)
                                                    .color(TEXT_PRIMARY),
                                            )
                                            .truncate(),
                                        );
                                    });
                                    left_cell(ui, 78.0, 24.0, |ui| {
                                        ui.label(
                                            RichText::new(format_bytes(
                                                p.private_working_set_bytes,
                                            ))
                                            .size(12.5)
                                            .color(TEXT_SECONDARY),
                                        );
                                    });
                                    left_cell(ui, 66.0, 24.0, |ui| {
                                        ui.label(
                                            RichText::new(if p.vram_bytes > 0 {
                                                format_bytes(p.vram_bytes)
                                            } else {
                                                "-".to_string()
                                            })
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                        );
                                    });
                                    left_cell(ui, 66.0, 24.0, |ui| {
                                        let (st_txt, st_fg, st_bg) = process_state_style(p, s);
                                        status_pill(ui, st_txt, st_fg, st_bg, false);
                                    });
                                });
                            }
                        }
                    });
                },
            );

            // Bottom-right: Quick Actions Panel (exact match to FlClash 策略组 right card)
            ui.allocate_ui_with_layout(
                Vec2::new(side_w, row4_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    bento_card_frame().show(ui, |ui| {
                        ui.set_min_size(Vec2::new(side_w - 34.0, row4_h - 34.0));
                        let title = match self.config.language {
                            Language::ZhCn => "快捷操作",
                            Language::EnUs => "Quick Actions",
                        };
                        ui.horizontal(|ui| {
                            let (ir, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                            paint_icon(ui.painter(), ir, IconKind::Bolt, TEXT_SECONDARY);
                            ui.label(RichText::new(title).size(13.0).color(TEXT_SECONDARY));
                        });
                        ui.add_space(10.0);
                        ui.spacing_mut().item_spacing.y = 8.0;

                        if quick_action_tile(
                            ui,
                            IconKind::Memory,
                            ACCENT_BLUE,
                            s.btn_gentle_trim,
                            match self.config.language {
                                Language::ZhCn => "温和修剪后台闲置内存，前台零卡顿",
                                Language::EnUs => "Trim idle background working sets smoothly",
                            },
                        )
                        .clicked()
                        {
                            want_quick_trim = true;
                        }

                        if quick_action_tile(
                            ui,
                            IconKind::Cleaner,
                            GREEN,
                            s.btn_scan_now,
                            match self.config.language {
                                Language::ZhCn => "扫描 AI / IDE / 开发包与临时缓存",
                                Language::EnUs => "Scan AI, IDE, package & temp caches",
                            },
                        )
                        .clicked()
                        {
                            goto_cleaner_scan = true;
                        }

                        if quick_action_tile(
                            ui,
                            IconKind::Processes,
                            AMBER,
                            s.btn_restore_eco,
                            match self.config.language {
                                Language::ZhCn => "立即恢复全部能效降权与冻结进程",
                                Language::EnUs => "Restore all EcoQoS & frozen processes",
                            },
                        )
                        .clicked()
                        {
                            want_restore_all = true;
                        }

                        if quick_action_tile(
                            ui,
                            IconKind::Update,
                            ACCENT_CYAN,
                            s.btn_check_update,
                            match self.config.language {
                                Language::ZhCn => "检查 GitHub Releases 最新版本",
                                Language::EnUs => "Check GitHub Releases for updates",
                            },
                        )
                        .clicked()
                        {
                            want_update_click = true;
                        }
                    });
                },
            );
        });

        if want_quick_trim {
            self.run_memory_trim(MemoryTrimMode::Gentle, false);
        }
        if goto_cleaner_scan {
            self.active_tab = NavTab::Cleaner;
            self.start_cleanup_scan(true);
        }
        if want_restore_all {
            if let IpcResult::RestoredCount(n) =
                self.backend.dispatch(IpcCommand::RestoreAllProcesses)
            {
                self.show_toast(
                    match self.config.language {
                        Language::ZhCn => format!("已恢复 {n} 个托管进程至默认优先级"),
                        Language::EnUs => format!("Restored {n} managed processes"),
                    },
                    false,
                );
                self.refresh_live_metrics();
            }
        }
        if want_update_click {
            if matches!(self.update_state, UpdateCheckState::Available(_)) {
                self.show_update_modal = true;
            } else {
                self.trigger_update_check(ctx.clone(), true, Duration::ZERO);
            }
        }
        if let Some(tab) = goto_tab {
            self.active_tab = tab;
            self.refresh_live_metrics();
        }
    }

    fn ui_memory(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        let st_opt = self.status.clone();

        bento_card_frame().show(ui, |ui| {
            let (load_pct, used_b, avail_b, total_b) = st_opt
                .as_ref()
                .map(|st| {
                    (
                        st.memory.memory_load_percent,
                        st.memory.used_physical_bytes,
                        st.memory.available_physical_bytes,
                        st.memory.total_physical_bytes,
                    )
                })
                .unwrap_or((0, 0, 0, 1));

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(s.lbl_ram_load)
                            .size(13.0)
                            .color(TEXT_SECONDARY),
                    );
                    ui.label(
                        RichText::new(format!("{load_pct}%"))
                            .size(32.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} / {} · {} {}",
                            format_bytes(used_b),
                            format_bytes(total_b),
                            s.lbl_available,
                            format_bytes(avail_b)
                        ))
                        .size(12.5)
                        .color(TEXT_MUTED),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, s.btn_gentle_trim, true).clicked() {
                        self.run_memory_trim(MemoryTrimMode::Gentle, false);
                    }
                    if self.config.ui_mode == UiMode::Expert
                        && danger_button(ui, s.btn_deep_trim, true).clicked()
                    {
                        self.run_memory_trim(MemoryTrimMode::Deep, false);
                    }
                    if secondary_button(ui, s.btn_dry_run, true).clicked() {
                        self.run_memory_trim(MemoryTrimMode::Gentle, true);
                    }
                });
            });

            ui.add_space(12.0);
            let frac = (load_pct as f32 / 100.0).clamp(0.0, 1.0);
            sleek_progress_bar(
                ui,
                frac,
                8.0,
                if load_pct >= self.config.memory.high_watermark_percent {
                    AMBER
                } else {
                    ACCENT_BLUE
                },
            );
            ui.add_space(14.0);
            sparkline_area_chart(ui, &self.ram_history, 90.0, ACCENT_BLUE, 100.0);
        });

        if let Some(ref rep) = self.last_mem_report {
            ui.add_space(12.0);
            bento_card_frame().show(ui, |ui| {
                let mode_str = match rep.mode {
                    MemoryTrimMode::Gentle => s.lbl_mode_gentle,
                    MemoryTrimMode::Deep => s.lbl_mode_deep,
                };
                let title = match (rep.dry_run, self.config.language) {
                    (true, Language::ZhCn) => format!("预演结果 · {mode_str}"),
                    (false, Language::ZhCn) => format!("最近一次优化 · {mode_str}"),
                    (true, Language::EnUs) => format!("Dry-Run Preview · {mode_str}"),
                    (false, Language::EnUs) => format!("Last Optimization · {mode_str}"),
                };
                ui.label(RichText::new(title).strong().size(15.0));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    status_pill(
                        ui,
                        &format_bytes(rep.reclaimed_bytes),
                        GREEN,
                        GREEN_BG,
                        false,
                    );
                    let trimmed_lbl = match self.config.language {
                        Language::ZhCn => format!("修剪 {} 个进程", rep.trimmed_processes),
                        Language::EnUs => format!("{} trimmed", rep.trimmed_processes),
                    };
                    status_pill(ui, &trimmed_lbl, ACCENT_CYAN, BG_SUBCARD, false);
                    let prot_lbl = match self.config.language {
                        Language::ZhCn => format!("保护跳过 {} 个", rep.skipped_protected),
                        Language::EnUs => format!("{} protected", rep.skipped_protected),
                    };
                    status_pill(ui, &prot_lbl, TEXT_SECONDARY, BG_SUBCARD, false);
                });
                if !rep.notes.is_empty() {
                    ui.add_space(8.0);
                    for n in &rep.notes {
                        ui.label(
                            RichText::new(localize_trim_note(n, self.config.language))
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        );
                    }
                }
            });
        }
    }

    fn ui_processes(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        let is_expert = self.config.ui_mode == UiMode::Expert;

        bento_card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.proc_filter)
                        .hint_text(s.lbl_filter)
                        .desired_width(260.0),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary_button(ui, s.btn_restore_eco, true).clicked() {
                        if let IpcResult::RestoredCount(n) =
                            self.backend.dispatch(IpcCommand::RestoreAllProcesses)
                        {
                            self.show_toast(
                                match self.config.language {
                                    Language::ZhCn => format!("已恢复 {n} 个托管进程"),
                                    Language::EnUs => format!("Restored {n} processes"),
                                },
                                false,
                            );
                        }
                        self.refresh_live_metrics();
                    }
                });
            });
            ui.add_space(10.0);

            let filter_lc = self.proc_filter.to_ascii_lowercase();
            let filtered_indices: Vec<usize> = self
                .processes
                .iter()
                .enumerate()
                .filter_map(|(idx, p)| {
                    if filter_lc.is_empty()
                        || p.name.to_ascii_lowercase().contains(&filter_lc)
                        || p.cmdline.to_ascii_lowercase().contains(&filter_lc)
                    {
                        Some(idx)
                    } else {
                        None
                    }
                })
                .collect();

            let name_col_w =
                (ui.available_width() - if is_expert { 440.0 } else { 380.0 }).max(180.0);
            ui.horizontal(|ui| {
                ui.add_sized(
                    [54.0, 20.0],
                    egui::Label::new(RichText::new(s.col_pid).size(12.0).color(TEXT_MUTED)),
                );
                if is_expert {
                    ui.add_sized(
                        [54.0, 20.0],
                        egui::Label::new(RichText::new(s.col_ppid).size(12.0).color(TEXT_MUTED)),
                    );
                }
                ui.add_sized(
                    [name_col_w, 20.0],
                    egui::Label::new(RichText::new(s.col_process).size(12.0).color(TEXT_MUTED)),
                );
                ui.add_sized(
                    [84.0, 20.0],
                    egui::Label::new(
                        RichText::new(s.col_private_ram)
                            .size(12.0)
                            .color(TEXT_MUTED),
                    ),
                );
                ui.add_sized(
                    [72.0, 20.0],
                    egui::Label::new(RichText::new(s.col_vram).size(12.0).color(TEXT_MUTED)),
                );
                ui.add_sized(
                    [78.0, 20.0],
                    egui::Label::new(RichText::new(s.col_state).size(12.0).color(TEXT_MUTED)),
                );
                ui.add_sized(
                    [72.0, 20.0],
                    egui::Label::new(RichText::new(s.col_actions).size(12.0).color(TEXT_MUTED)),
                );
            });
            ui.separator();

            let mut pending_cmd: Option<(IpcCommand, bool, String)> = None;
            let row_height = 30.0;
            let scroll_h = (ui.available_height() - 8.0).max(200.0);

            egui::ScrollArea::vertical()
                .id_salt("proc_virtual_rows")
                .auto_shrink([false, false])
                .max_height(scroll_h)
                .show_rows(ui, row_height, filtered_indices.len(), |ui, row_range| {
                    for visible_idx in row_range {
                        let p = &self.processes[filtered_indices[visible_idx]];
                        ui.horizontal(|ui| {
                            ui.set_min_height(row_height);
                            ui.add_sized(
                                [54.0, row_height],
                                egui::Label::new(
                                    RichText::new(p.pid.to_string())
                                        .size(12.0)
                                        .color(TEXT_MUTED),
                                ),
                            );
                            if is_expert {
                                ui.add_sized(
                                    [54.0, row_height],
                                    egui::Label::new(
                                        RichText::new(p.ppid.to_string())
                                            .size(12.0)
                                            .color(TEXT_MUTED),
                                    ),
                                );
                            }
                            ui.horizontal(|ui| {
                                ui.set_width(name_col_w);
                                monogram_avatar(ui, &p.name);
                                let label = if is_expert && !p.cmdline.is_empty() {
                                    format!("{} — {}", p.name, truncate_str(&p.cmdline, 50))
                                } else {
                                    p.name.clone()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(label).size(13.0).color(TEXT_PRIMARY),
                                    )
                                    .truncate(),
                                );
                            });
                            ui.add_sized(
                                [84.0, row_height],
                                egui::Label::new(
                                    RichText::new(format_bytes(p.private_working_set_bytes))
                                        .size(12.5)
                                        .color(TEXT_SECONDARY),
                                ),
                            );
                            ui.add_sized(
                                [72.0, row_height],
                                egui::Label::new(
                                    RichText::new(if p.vram_bytes > 0 {
                                        format_bytes(p.vram_bytes)
                                    } else {
                                        "-".to_string()
                                    })
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                                ),
                            );
                            ui.allocate_ui_with_layout(
                                Vec2::new(78.0, row_height),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let (st_txt, st_fg, st_bg) = process_state_style(p, s);
                                    status_pill(ui, st_txt, st_fg, st_bg, false);
                                },
                            );
                            if p.is_suspended {
                                if pill_button(ui, s.btn_thaw, GREEN, GREEN_BG, BORDER, false)
                                    .clicked()
                                {
                                    pending_cmd = Some((
                                        IpcCommand::ThawProcess {
                                            identity: p.identity(),
                                            process_name: p.name.clone(),
                                        },
                                        false,
                                        format!("{} (PID {})", p.name, p.pid),
                                    ));
                                }
                            } else if pill_button(
                                ui,
                                s.btn_freeze,
                                TEXT_SECONDARY,
                                BG_SUBCARD,
                                BORDER,
                                false,
                            )
                            .clicked()
                            {
                                pending_cmd = Some((
                                    IpcCommand::FreezeProcess {
                                        identity: p.identity(),
                                        process_name: p.name.clone(),
                                        trim_after_suspend: true,
                                    },
                                    true,
                                    format!("{} (PID {})", p.name, p.pid),
                                ));
                            }
                        });
                    }
                });

            if let Some((cmd, is_freeze, target_label)) = pending_cmd {
                match self.backend.dispatch(cmd) {
                    IpcResult::Ack { .. } => {
                        let prefix = if is_freeze {
                            s.msg_frozen
                        } else {
                            s.msg_thawed
                        };
                        self.show_toast(format!("{prefix}{target_label}"), false);
                    }
                    IpcResult::Error { code, message } => {
                        self.show_toast(format!("[{code}] {message}"), true);
                    }
                    _ => {}
                }
                self.refresh_live_metrics();
            }
        });
    }

    fn ui_shadow_radar(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);

        if self.shadows.is_empty() {
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(28.0);
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                    paint_icon(ui.painter(), ir, IconKind::ShadowRadar, GREEN);
                    ui.add_space(10.0);
                    ui.label(RichText::new(s.shadow_empty).size(14.5).color(TEXT_PRIMARY));
                    ui.add_space(28.0);
                });
            });
            return;
        }

        let mut reap_action: Option<PlanAction> = None;
        for f in &self.shadows {
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    status_pill(
                        ui,
                        &format!("{} {}/100", s.lbl_score, f.score),
                        AMBER,
                        AMBER_BG,
                        true,
                    );
                    ui.label(
                        RichText::new(format!("{} (PID {})", f.process_name, f.identity.pid))
                            .strong()
                            .size(14.5),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if f.grace_remaining_secs > 0 {
                            status_pill(
                                ui,
                                &format!("{} {}s", s.lbl_grace_remaining, f.grace_remaining_secs),
                                TEXT_SECONDARY,
                                BG_SUBCARD,
                                false,
                            );
                        } else if danger_button(ui, s.btn_reap_shadow, !self.is_busy()).clicked() {
                            reap_action = Some(PlanAction::TerminateShadowProcess {
                                identity: f.identity.clone(),
                                process_name: f.process_name.clone(),
                                signature_id: f.signature_id.clone(),
                                graceful_first: true,
                                grace_wait_ms: 3000,
                            });
                        }
                        status_pill(
                            ui,
                            &format_bytes(f.private_ram_bytes),
                            ACCENT_CYAN,
                            BG_SUBCARD,
                            false,
                        );
                    });
                });
                ui.add_space(6.0);
                let reason = match self.config.language {
                    Language::ZhCn => &f.reason_zh,
                    Language::EnUs => &f.reason_en,
                };
                ui.label(RichText::new(reason).color(TEXT_SECONDARY).size(13.0));
                if self.config.ui_mode == UiMode::Expert && !f.cmdline.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&f.cmdline)
                            .monospace()
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                }
            });
            ui.add_space(8.0);
        }

        if let Some(action) = reap_action {
            let plan = ExecutionPlan {
                plan_id: format!("shadow-reap-{}", Utc::now().timestamp_millis()),
                created_at: Utc::now(),
                dry_run: false,
                automated: false,
                actions: vec![action],
            };
            self.enqueue_worker(WorkerJob::ExecuteShadowReap { plan }, BusyKind::RunningTool);
        }
    }

    fn ui_cleaner(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        let is_expert = self.config.ui_mode == UiMode::Expert;
        let selected_bytes: u64 = self
            .candidates
            .iter()
            .filter(|c| self.selected_candidate_ids.contains(&c.id))
            .map(|c| c.estimated_bytes)
            .sum();
        let selected_count = self.selected_candidate_ids.len();

        // Action Bar Bento Card
        bento_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if self.busy_kind == BusyKind::ScanningCleanup {
                    if danger_button(ui, s.btn_cancel_scan, true).clicked() {
                        self.cancel_cleanup_scan();
                    }
                } else if primary_button(ui, s.btn_scan_now, !self.is_busy()).clicked() {
                    self.start_cleanup_scan(true);
                }

                if secondary_button(ui, s.btn_dry_run, !self.is_busy() && selected_count > 0)
                    .clicked()
                {
                    self.execute_selected_cleanup(true);
                }

                if primary_button(
                    ui,
                    &if selected_count > 0 {
                        format!("{} ({})", s.btn_execute_clean, format_bytes(selected_bytes))
                    } else {
                        s.btn_execute_clean.to_string()
                    },
                    !self.is_busy() && selected_count > 0,
                )
                .clicked()
                {
                    self.execute_selected_cleanup(false);
                }

                if !self.candidates.is_empty() && !self.is_busy() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(
                            ui,
                            s.lbl_clear_selection,
                            TEXT_SECONDARY,
                            BG_SUBCARD,
                            BORDER,
                            false,
                        )
                        .clicked()
                        {
                            self.selected_candidate_ids.clear();
                        }
                        if pill_button(
                            ui,
                            s.lbl_select_all_safe,
                            ACCENT_CYAN,
                            BG_SUBCARD,
                            BORDER,
                            false,
                        )
                        .clicked()
                        {
                            self.selected_candidate_ids.clear();
                            for item in &self.candidates {
                                if item.risk == RiskLevel::Safe {
                                    self.selected_candidate_ids.insert(item.id.clone());
                                }
                            }
                        }
                    });
                }
            });
        });

        ui.add_space(12.0);

        // Live Real-Time Scanning Progress Card (replaces awkward old text completely!)
        if self.busy_kind == BusyKind::ScanningCleanup {
            let prog = self
                .scan_progress
                .lock()
                .map(|p| p.clone())
                .unwrap_or_default();
            let frac = if prog.total_rules > 0 {
                (prog.completed_rules as f32 / prog.total_rules as f32).clamp(0.04, 1.0)
            } else {
                0.1
            };
            let current_lbl = match self.config.language {
                Language::ZhCn => {
                    if prog.current_label_zh.is_empty() {
                        s.lbl_scanning_busy
                    } else {
                        prog.current_label_zh.as_str()
                    }
                }
                Language::EnUs => {
                    if prog.current_label_en.is_empty() {
                        s.lbl_scanning_busy
                    } else {
                        prog.current_label_en.as_str()
                    }
                }
            };

            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("{} · {current_lbl}", s.lbl_scanning_busy))
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{}/{}", prog.completed_rules, prog.total_rules))
                                .size(12.5)
                                .color(ACCENT_CYAN),
                        );
                    });
                });
                ui.add_space(10.0);
                sleek_progress_bar(ui, frac, 7.0, ACCENT_BLUE);
                ui.add_space(10.0);
                let stats_txt = match self.config.language {
                    Language::ZhCn => format!(
                        "已检查 {} 个文件 · 已发现 {} 项（约 {}）",
                        prog.files_scanned,
                        prog.candidates_found,
                        format_bytes(prog.bytes_found)
                    ),
                    Language::EnUs => format!(
                        "{} files inspected · {} items found ({})",
                        prog.files_scanned,
                        prog.candidates_found,
                        format_bytes(prog.bytes_found)
                    ),
                };
                ui.label(RichText::new(stats_txt).size(12.5).color(TEXT_SECONDARY));
            });
            return;
        } else if self.busy_kind == BusyKind::ExecutingCleanup {
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(s.lbl_cleaning_busy)
                            .size(14.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                });
            });
            return;
        }

        // Empty State Card before first scan or when system is completely clean
        if self.candidates.is_empty() {
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    let (ir, _) = ui.allocate_exact_size(Vec2::splat(40.0), egui::Sense::hover());
                    paint_icon(
                        ui.painter(),
                        ir,
                        IconKind::Cleaner,
                        if self.has_scanned_cleanup {
                            GREEN
                        } else {
                            ACCENT_BLUE
                        },
                    );
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(if self.has_scanned_cleanup {
                            s.lbl_scan_clean_title
                        } else {
                            s.lbl_scan_empty_title
                        })
                        .size(17.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(if self.has_scanned_cleanup {
                            s.lbl_scan_clean_desc
                        } else {
                            s.lbl_scan_empty_desc
                        })
                        .size(13.0)
                        .color(TEXT_SECONDARY),
                    );
                    if !self.has_scanned_cleanup {
                        ui.add_space(16.0);
                        if primary_button(ui, s.btn_scan_now, true).clicked() {
                            self.start_cleanup_scan(true);
                        }
                    }
                    ui.add_space(32.0);
                });
            });
        } else {
            // Candidate Bento Cards
            for item in &self.candidates {
                let mut checked = self.selected_candidate_ids.contains(&item.id);
                let (risk_badge, risk_fg, risk_bg) = match item.risk {
                    RiskLevel::Safe => (s.risk_safe, GREEN, GREEN_BG),
                    RiskLevel::Review => (s.risk_review, AMBER, AMBER_BG),
                    RiskLevel::Protected => (s.risk_protected, RED, RED_BG),
                };
                let title = match self.config.language {
                    Language::ZhCn => &item.title_zh,
                    Language::EnUs => &item.title_en,
                };
                let reason = match self.config.language {
                    Language::ZhCn => &item.reason_zh,
                    Language::EnUs => &item.reason_en,
                };

                bento_card_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                item.risk != RiskLevel::Protected,
                                egui::Checkbox::new(&mut checked, ""),
                            )
                            .changed()
                        {
                            if checked {
                                self.selected_candidate_ids.insert(item.id.clone());
                            } else {
                                self.selected_candidate_ids.remove(&item.id);
                            }
                        }
                        ui.label(RichText::new(title).strong().size(14.5).color(TEXT_PRIMARY));
                        status_pill(ui, risk_badge, risk_fg, risk_bg, false);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format_bytes(item.estimated_bytes))
                                    .strong()
                                    .size(14.5)
                                    .color(ACCENT_CYAN),
                            );
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new(reason).size(12.5).color(TEXT_SECONDARY));
                    if is_expert {
                        ui.add_space(4.0);
                        let match_note = if item.matched_files.is_empty() {
                            String::new()
                        } else {
                            format!(" · {}: {}", s.lbl_matched_files, item.matched_files.len())
                        };
                        ui.label(
                            RichText::new(format!(
                                "{} · {} ({}: {}d{match_note})",
                                item.rule_id,
                                item.path.display(),
                                s.lbl_idle_days,
                                item.idle_days
                            ))
                            .monospace()
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                    }
                });
                ui.add_space(8.0);
            }
        }

        if !self.wsl_vhdx.is_empty() {
            ui.add_space(10.0);
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.collapsing(RichText::new(s.lbl_wsl_section).strong().size(14.0), |ui| {
                    for v in &self.wsl_vhdx {
                        sub_tile_frame().show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.label(
                                RichText::new(format!(
                                    "{} — {} ({})",
                                    v.distro_hint,
                                    format_bytes(v.size_bytes),
                                    v.path.display()
                                ))
                                .strong()
                                .size(13.0),
                            );
                            for cmd in &v.recommended_commands {
                                ui.code(cmd);
                            }
                        });
                        ui.add_space(6.0);
                    }
                });
            });
        }

        if !self.storage_sense.is_empty() {
            ui.add_space(10.0);
            let mut run_ss: Option<(String, String)> = None;
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.collapsing(
                    RichText::new(format!(
                        "{} ({})",
                        s.lbl_storage_sense,
                        self.storage_sense.len()
                    ))
                    .strong()
                    .size(14.0),
                    |ui| {
                        for h in &self.storage_sense {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&h.display_name)
                                        .size(13.0)
                                        .color(TEXT_PRIMARY),
                                );
                                if is_expert {
                                    ui.label(
                                        RichText::new(&h.clsid)
                                            .size(11.0)
                                            .color(TEXT_MUTED)
                                            .monospace(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let can_run = !self.is_busy()
                                                && (!h.requires_elevation
                                                    || self.client_is_elevated);
                                            if secondary_button(ui, s.btn_run_handler, can_run)
                                                .clicked()
                                            {
                                                run_ss = Some((
                                                    h.handler_id.clone(),
                                                    h.display_name.clone(),
                                                ));
                                            }
                                        },
                                    );
                                }
                            });
                        }
                    },
                );
            });
            if let Some((handler_id, display_name)) = run_ss {
                self.enqueue_worker(
                    WorkerJob::RunStorageSense {
                        handler_id,
                        display_name,
                    },
                    BusyKind::RunningTool,
                );
            }
        }
    }

    fn ui_disk_map(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);

        // Treemap card
        bento_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(s.lbl_volume_folder).color(TEXT_SECONDARY));
                ui.add(
                    egui::TextEdit::singleline(&mut self.treemap_root_input).desired_width(240.0),
                );
                if primary_button(ui, s.btn_scan_treemap, !self.is_busy()).clicked() {
                    let root = PathBuf::from(self.treemap_root_input.trim());
                    self.enqueue_worker(WorkerJob::ScanTreemap { root }, BusyKind::RunningTool);
                }
                if !self.treemap_path_indices.is_empty()
                    && secondary_button(ui, s.btn_back, true).clicked()
                {
                    self.treemap_path_indices.pop();
                }
            });

            let mut drill_into: Option<usize> = None;
            if let Some(node) = self.active_treemap_node() {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {} {}",
                        node.path.display(),
                        format_bytes(node.size_bytes),
                        node.file_count,
                        s.lbl_files_unit
                    ))
                    .size(12.5)
                    .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                let total = node.size_bytes.max(1) as f32;
                for (idx, child) in node.children.iter().take(20).enumerate() {
                    let ratio = (child.size_bytes as f32 / total).clamp(0.0, 1.0);
                    ui.horizontal(|ui| {
                        let (badge, fg) = if child.is_dir {
                            (s.badge_dir, ACCENT_BLUE)
                        } else {
                            (s.badge_file, TEXT_MUTED)
                        };
                        status_pill(ui, badge, fg, BG_SUBCARD, false);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(&child.name).color(TEXT_PRIMARY).size(13.0),
                                )
                                .frame(false),
                            )
                            .clicked()
                            && child.is_dir
                        {
                            drill_into = Some(idx);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_sized(
                                [78.0, 18.0],
                                egui::Label::new(
                                    RichText::new(format_bytes(child.size_bytes))
                                        .size(12.5)
                                        .color(ACCENT_CYAN),
                                ),
                            );
                            ui.allocate_ui(Vec2::new(180.0, 12.0), |ui| {
                                sleek_progress_bar(ui, ratio, 6.0, ACCENT_BLUE);
                            });
                        });
                    });
                }
            }
            if let Some(idx) = drill_into {
                self.treemap_path_indices.push(idx);
            }
        });

        ui.add_space(12.0);

        // Duplicate Finder Card
        bento_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(s.lbl_dedup_title).strong().size(14.5));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.dedup_root_input).desired_width(280.0));
                if primary_button(ui, s.btn_find_dups, !self.is_busy()).clicked() {
                    let root = PathBuf::from(self.dedup_root_input.trim());
                    self.enqueue_worker(
                        WorkerJob::FindDuplicates {
                            root,
                            min_bytes: 1024 * 1024,
                        },
                        BusyKind::RunningTool,
                    );
                }
            });
            for grp in self.duplicates.iter().take(15) {
                ui.add_space(6.0);
                sub_tile_frame().show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(
                        RichText::new(format!(
                            "{} ({} × {}) — {}",
                            format_bytes(grp.wasted_bytes),
                            grp.paths.len(),
                            format_bytes(grp.file_size_bytes),
                            truncate_str(&grp.hash_hex, 16)
                        ))
                        .strong()
                        .size(13.0),
                    );
                    for p in &grp.paths {
                        ui.label(
                            RichText::new(p.display().to_string())
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                    }
                });
            }
        });

        ui.add_space(12.0);

        // File Locks & SQLite VACUUM Tools Card
        bento_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(s.lbl_locks_title).strong().size(14.5));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.lock_check_path).desired_width(320.0));
                if secondary_button(ui, s.btn_check_locks, !self.is_busy()).clicked() {
                    let path = PathBuf::from(self.lock_check_path.trim());
                    self.enqueue_worker(WorkerJob::FindFileLocks { path }, BusyKind::RunningTool);
                }
            });
            for lock in &self.file_locks {
                ui.horizontal(|ui| {
                    status_pill(ui, s.badge_lock, AMBER, AMBER_BG, false);
                    ui.label(format!(
                        "{} (PID {}) [{}]",
                        lock.process_name, lock.pid, lock.app_type
                    ));
                });
            }

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(10.0);
            ui.label(RichText::new(s.lbl_sqlite_title).strong().size(14.5));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.sqlite_vacuum_path).desired_width(320.0),
                );
                let can_vacuum = !self.is_busy() && !self.sqlite_vacuum_path.trim().is_empty();
                if secondary_button(ui, s.btn_vacuum_sqlite, can_vacuum).clicked() {
                    let path = PathBuf::from(self.sqlite_vacuum_path.trim());
                    self.enqueue_worker(WorkerJob::VacuumSqlite { path }, BusyKind::RunningTool);
                }
            });
        });
    }

    fn ui_audit(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);

        ui.horizontal(|ui| {
            if secondary_button(ui, s.btn_refresh_audit, true).clicked() {
                self.refresh_audit_logs();
            }
        });
        ui.add_space(10.0);

        if self.audit_logs.is_empty() {
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let empty = match self.config.language {
                    Language::ZhCn => "暂无操作记录",
                    Language::EnUs => "No audit records yet",
                };
                ui.label(RichText::new(empty).color(TEXT_MUTED));
            });
            return;
        }

        for rec in &self.audit_logs {
            bento_card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (badge, fg, bg) = if rec.success {
                        (s.badge_ok, GREEN, GREEN_BG)
                    } else {
                        (s.badge_blocked, RED, RED_BG)
                    };
                    status_pill(ui, badge, fg, bg, false);
                    ui.label(
                        RichText::new(rec.timestamp.format("%Y-%m-%d %H:%M:%S").to_string())
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                    ui.label(RichText::new(&rec.action).strong().size(13.0));
                    ui.label(RichText::new(&rec.target).size(12.5).color(TEXT_SECONDARY));
                    if rec.bytes_reclaimed > 0 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format_bytes(rec.bytes_reclaimed))
                                    .strong()
                                    .color(GREEN),
                            );
                        });
                    }
                });
                if let Some(ref hint) = rec.restore_hint {
                    ui.label(
                        RichText::new(format!("{}: {hint}", s.lbl_restore_hint))
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                }
                if let Some(ref err) = rec.error {
                    ui.label(RichText::new(err).size(12.0).color(RED));
                }
            });
            ui.add_space(6.0);
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let s = strings(self.config.language);
        let is_expert = self.config.ui_mode == UiMode::Expert;

        // Automation & Updates Card
        bento_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let sec1 = match self.config.language {
                Language::ZhCn => "智能优化与自动更新",
                Language::EnUs => "Automation & Updates",
            };
            ui.label(RichText::new(sec1).strong().size(15.0));
            ui.add_space(10.0);

            setting_toggle_row(
                ui,
                s.cfg_auto_trim,
                &mut self.config.memory.auto_trim_enabled,
            );
            ui.add(
                egui::Slider::new(&mut self.config.memory.high_watermark_percent, 60..=95)
                    .text(s.cfg_high_watermark),
            );
            ui.add(
                egui::Slider::new(&mut self.config.memory.cooldown_seconds, 30..=900)
                    .text(s.cfg_cooldown),
            );
            ui.add_space(6.0);
            setting_toggle_row(
                ui,
                s.cfg_auto_eco,
                &mut self.config.governor.auto_eco_qos_enabled,
            );
            if is_expert {
                setting_toggle_row(
                    ui,
                    s.cfg_auto_reap,
                    &mut self.config.governor.shadow_auto_reap_enabled,
                );
            }
            setting_toggle_row(
                ui,
                s.cfg_recycle_first,
                &mut self.config.cleanup.recycle_bin_first,
            );
            ui.add(
                egui::Slider::new(&mut self.config.cleanup.dormant_project_days, 7..=365)
                    .text(s.cfg_dormant_days),
            );
            ui.add(
                egui::Slider::new(&mut self.config.cleanup.ollama_idle_days, 7..=365)
                    .text(s.cfg_ollama_days),
            );

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
            setting_toggle_row(
                ui,
                s.cfg_check_updates,
                &mut self.config.check_updates_on_startup,
            );
            ui.horizontal(|ui| {
                let ver_txt = match self.config.language {
                    Language::ZhCn => format!("当前版本 v{}", env!("CARGO_PKG_VERSION")),
                    Language::EnUs => format!("Current version v{}", env!("CARGO_PKG_VERSION")),
                };
                ui.label(RichText::new(ver_txt).size(12.5).color(TEXT_MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary_button(
                        ui,
                        s.btn_check_update,
                        !matches!(self.update_state, UpdateCheckState::Checking),
                    )
                    .clicked()
                    {
                        self.trigger_update_check(ctx.clone(), true, Duration::ZERO);
                    }
                });
            });
        });

        ui.add_space(12.0);

        // Whitelist & Rules Card
        bento_card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let sec2 = match self.config.language {
                Language::ZhCn => "安全白名单与规则",
                Language::EnUs => "Whitelist & Rules",
            };
            ui.label(RichText::new(sec2).strong().size(15.0));
            ui.add_space(10.0);

            if is_expert {
                ui.label(
                    RichText::new(s.cfg_winapp2_path)
                        .size(13.0)
                        .color(TEXT_SECONDARY),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.winapp2_path_input).desired_width(420.0),
                );
                ui.add_space(8.0);
            }

            ui.label(
                RichText::new(s.cfg_excl_procs)
                    .size(13.0)
                    .color(TEXT_SECONDARY),
            );
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_excl_proc).desired_width(260.0));
                if secondary_button(ui, s.btn_add, !self.new_excl_proc.trim().is_empty()).clicked()
                {
                    let norm = self.new_excl_proc.trim().to_ascii_lowercase();
                    if !self.config.whitelist.excluded_processes.contains(&norm) {
                        self.config.whitelist.excluded_processes.push(norm);
                    }
                    self.new_excl_proc.clear();
                }
            });
            let mut rm_proc_idx = None;
            ui.horizontal_wrapped(|ui| {
                for (i, item) in self.config.whitelist.excluded_processes.iter().enumerate() {
                    if pill_button(
                        ui,
                        &format!("{item}  ×"),
                        TEXT_PRIMARY,
                        BG_SUBCARD,
                        BORDER,
                        false,
                    )
                    .clicked()
                    {
                        rm_proc_idx = Some(i);
                    }
                }
            });
            if let Some(i) = rm_proc_idx {
                self.config.whitelist.excluded_processes.remove(i);
            }

            ui.add_space(10.0);
            ui.label(
                RichText::new(s.cfg_excl_paths)
                    .size(13.0)
                    .color(TEXT_SECONDARY),
            );
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_excl_path).desired_width(340.0));
                if secondary_button(ui, s.btn_add, !self.new_excl_path.trim().is_empty()).clicked()
                {
                    let entry = self.new_excl_path.trim().to_string();
                    if !self.config.whitelist.excluded_paths.contains(&entry) {
                        self.config.whitelist.excluded_paths.push(entry);
                    }
                    self.new_excl_path.clear();
                }
            });
            let mut rm_path_idx = None;
            for (i, item) in self.config.whitelist.excluded_paths.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(item).size(12.5).color(TEXT_SECONDARY));
                    if ui.small_button(s.btn_remove).clicked() {
                        rm_path_idx = Some(i);
                    }
                });
            }
            if let Some(i) = rm_path_idx {
                self.config.whitelist.excluded_paths.remove(i);
            }

            ui.add_space(10.0);
            ui.label(
                RichText::new(s.cfg_proj_roots)
                    .size(13.0)
                    .color(TEXT_SECONDARY),
            );
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_proj_root).desired_width(340.0));
                if secondary_button(ui, s.btn_add, !self.new_proj_root.trim().is_empty()).clicked()
                {
                    let p = PathBuf::from(self.new_proj_root.trim());
                    if !self.config.cleanup.project_scan_roots.contains(&p) {
                        self.config.cleanup.project_scan_roots.push(p);
                    }
                    self.new_proj_root.clear();
                }
            });
            let mut rm_root_idx = None;
            for (i, item) in self.config.cleanup.project_scan_roots.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(item.display().to_string())
                            .size(12.5)
                            .color(TEXT_SECONDARY),
                    );
                    if ui.small_button(s.btn_remove).clicked() {
                        rm_root_idx = Some(i);
                    }
                });
            }
            if let Some(i) = rm_root_idx {
                self.config.cleanup.project_scan_roots.remove(i);
            }
        });

        ui.add_space(14.0);
        let is_fail_closed = self
            .status
            .as_ref()
            .is_some_and(|st| st.safe_read_only_mode);
        let mut do_recover = false;
        ui.horizontal(|ui| {
            if primary_button(ui, s.btn_save_policy, true).clicked() {
                let trimmed_w2 = self.winapp2_path_input.trim();
                self.config.cleanup.winapp2_path = if trimmed_w2.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(trimmed_w2))
                };
                self.persist_config(true);
            }
            if is_fail_closed && danger_button(ui, s.btn_recover_fail_closed, true).clicked() {
                do_recover = true;
            }
        });
        if do_recover {
            self.recover_from_fail_closed();
        }
    }
}

fn left_cell(ui: &mut egui::Ui, width: f32, height: f32, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            add_contents(ui);
        },
    );
}

fn setting_toggle_row(ui: &mut egui::Ui, label: &str, value: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(13.5).color(TEXT_PRIMARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            toggle_switch(ui, value);
        });
    });
}

fn health_mini_tile(
    ui: &mut egui::Ui,
    width: f32,
    title: &str,
    sub: &str,
    dot_color: Color32,
) -> egui::Response {
    let resp = sub_tile_frame()
        .show(ui, |ui| {
            ui.set_min_width((width - 26.0).max(100.0));
            ui.horizontal(|ui| {
                let (dot_r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_r.center(), 4.0, dot_color);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).size(12.5).strong().color(TEXT_PRIMARY));
                    ui.label(RichText::new(sub).size(11.0).color(TEXT_MUTED));
                });
            });
        })
        .response
        .interact(egui::Sense::click());
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn quick_action_tile(
    ui: &mut egui::Ui,
    icon: IconKind,
    icon_color: Color32,
    title: &str,
    subtitle: &str,
) -> egui::Response {
    let desired = Vec2::new(ui.available_width(), 48.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    let bg = if resp.hovered() { BG_HOVER } else { BG_SUBCARD };
    ui.painter().rect_filled(rect, CornerRadius::same(12), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let badge_rect = Rect::from_center_size(
        egui::Pos2::new(rect.left() + 24.0, rect.center().y),
        Vec2::splat(28.0),
    );
    ui.painter().rect_filled(
        badge_rect,
        CornerRadius::same(8),
        Color32::from_rgba_unmultiplied(icon_color.r(), icon_color.g(), icon_color.b(), 32),
    );
    paint_icon(
        ui.painter(),
        Rect::from_center_size(badge_rect.center(), Vec2::splat(15.0)),
        icon,
        icon_color,
    );

    ui.painter().text(
        egui::Pos2::new(rect.left() + 48.0, rect.top() + 16.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(13.0),
        TEXT_PRIMARY,
    );
    ui.painter().text(
        egui::Pos2::new(rect.left() + 48.0, rect.top() + 33.0),
        egui::Align2::LEFT_CENTER,
        subtitle,
        egui::FontId::proportional(11.0),
        TEXT_MUTED,
    );

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn process_state_style(
    p: &ProcessInfo,
    s: &uuei_domain::i18n::Strings,
) -> (&'static str, Color32, Color32) {
    if p.is_suspended {
        (s.state_frozen, AMBER, AMBER_BG)
    } else if p.eco_qos_enabled {
        (s.state_eco, GREEN, GREEN_BG)
    } else if p.has_visible_window {
        (s.state_active, ACCENT_CYAN, BG_SUBCARD)
    } else {
        (s.state_bg, TEXT_MUTED, BG_SUBCARD)
    }
}

fn localize_trim_note(note: &str, lang: Language) -> String {
    if lang == Language::EnUs {
        return note.to_string();
    }
    if note.starts_with("Portable non-elevated mode:") {
        return "标准权限运行：已修剪用户态后台进程工作集（清理系统待机页需管理员权限）。"
            .to_string();
    }
    if let Some(rest) = note.strip_prefix("System standby purge skipped: ") {
        return format!("已跳过系统待机页清理：{rest}");
    }
    if let Some(rest) = note.strip_prefix("Dry-run preview: would trim ") {
        if let Some(count_str) = rest.strip_suffix(" eligible processes.") {
            return format!("预演结果：将温和修剪 {count_str} 个后台进程工作集。");
        }
    }
    note.to_string()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn install_cjk_fonts(ctx: &egui::Context) -> bool {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(windir) = std::env::var("WINDIR").or_else(|_| std::env::var("SystemRoot")) {
        let fonts_dir = PathBuf::from(windir).join("Fonts");
        candidates.push(fonts_dir.join("msyh.ttc"));
        candidates.push(fonts_dir.join("msyh.ttf"));
        candidates.push(fonts_dir.join("simhei.ttf"));
    } else {
        candidates.push(PathBuf::from(r"C:\Windows\Fonts\msyh.ttc"));
        candidates.push(PathBuf::from(r"C:\Windows\Fonts\msyh.ttf"));
    }
    candidates.push(PathBuf::from(
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ));
    candidates.push(PathBuf::from(
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
    ));

    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "uuei_cjk".to_owned(),
                egui::FontData::from_owned(bytes).into(),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push("uuei_cjk".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("uuei_cjk".to_owned());
            ctx.set_fonts(fonts);
            return true;
        }
    }
    false
}
