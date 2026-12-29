#![forbid(unsafe_code)]
//! `uuei-gui`: Ultra-lightweight native `egui` desktop interface for UueiPulse by uuei.
//! Connects to `UueiPulseService` via `\\.\pipe\uuei-pulse-ipc` when running, or falls back
//! seamlessly to an in-process Portable Mode `GovernorRuntime`.
//!
//! Performance & UX guarantees:
//! - Background Portable EcoQoS/Auto-Trim & Session 1+ UI context heartbeats run on a dedicated
//!   Condvar-paced thread so hiding/minimizing the window never pauses protection.
//! - Heavy disk operations (cleanup scans, plan execution, `$MFT` treemap, BLAKE3 dedup,
//!   Restart Manager locks) run off the UI thread via a background worker channel.
//! - Closing the window hides cleanly to the system tray (0% UI polling until reopened), while
//!   "Exit & Restore" restores 100% of tracked processes before exiting.
//! - 100% bilingual (`zh-CN` / `en-US`) with crisp non-emoji badges and genuine Simple vs Expert modes.

use chrono::Utc;
use eframe::egui;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use uuei_domain::audit::AuditRecord;
use uuei_domain::config::{AppPaths, UueiPulseConfig};
use uuei_domain::disk::build_cleanup_plan;
use uuei_domain::i18n::strings;
use uuei_domain::types::{
    format_bytes, CleanupCandidate, DiskTreemapNode, DuplicateGroup, ExecutionPlan,
    ExecutionReport, FileLockHolder, Language, MemoryTrimMode, MemoryTrimReport, PlanAction,
    ProcessInfo, RiskLevel, ShadowProcessFinding, StorageSenseItem, SystemStatusSummary, UiMode,
    WslVhdxInfo,
};
use uuei_domain::{APP_AUTHOR, APP_NAME};
use uuei_ipc::{IpcClient, IpcCommand, IpcResult};
use uuei_service::{merge_audit_logs, GovernorRuntime, InteractiveDiskExecutor};
use uuei_tray::{NativeTray, TrayAction};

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
                // Heartbeat Session 1+ foreground PID & visible window PIDs to Session 0 service.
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
                // Ensure tracked EcoQoS/frozen processes are restored when the user exits via tray/GUI.
                let _ = client.send(IpcCommand::RestoreAllProcesses);
            }
        }
    }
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
    worker_busy: bool,
    active_tab: NavTab,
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
    last_mem_report: Option<MemoryTrimReport>,
    last_exec_report: Option<ExecutionReport>,
    toast_banner: Option<String>,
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
        apply_uuei_theme(&cc.egui_ctx);

        let backend = Arc::new(backend);
        let config = match backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => UueiPulseConfig::default(),
        };

        // Lazy-load CJK font only when Chinese UI is active (saves ~18MB RAM in English-only mode).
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

        // Dedicated background governor / UI-context heartbeat thread (runs even when hidden to tray!)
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

        // Dedicated non-blocking disk/plan worker thread so the egui frame loop never stalls.
        let (job_tx, job_rx) = mpsc::channel::<WorkerJob>();
        let (ev_tx, ev_rx) = mpsc::channel::<WorkerEvent>();
        let worker_backend = Arc::clone(&backend);
        let worker_ctx = cc.egui_ctx.clone();
        let worker_thread = std::thread::Builder::new()
            .name("uuei-gui-worker".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let event = match job {
                        WorkerJob::ScanCleanup { update_toast } => {
                            let candidates =
                                match worker_backend.dispatch(IpcCommand::ScanCleanupCandidates) {
                                    IpcResult::CleanupCandidates(items) => items,
                                    _ => Vec::new(),
                                };
                            let wsl_vhdx = match worker_backend.dispatch(IpcCommand::ScanWslVhdx) {
                                IpcResult::WslVhdx(v) => v,
                                _ => Vec::new(),
                            };
                            let storage_sense =
                                match worker_backend.dispatch(IpcCommand::ListStorageSense) {
                                    IpcResult::StorageSense(s) => s,
                                    _ => Vec::new(),
                                };
                            WorkerEvent::CleanupScanned {
                                candidates,
                                wsl_vhdx,
                                storage_sense,
                                update_toast,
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
            worker_busy: false,
            active_tab: NavTab::Dashboard,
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
            last_mem_report: None,
            last_exec_report: None,
            toast_banner: None,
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
        app
    }

    fn enqueue_worker(&mut self, job: WorkerJob) {
        if let Some(ref tx) = self.worker_tx {
            if tx.send(job).is_ok() {
                self.worker_busy = true;
            }
        }
    }

    fn poll_worker_events(&mut self) {
        while let Ok(ev) = self.worker_rx.try_recv() {
            self.worker_busy = false;
            match ev {
                WorkerEvent::CleanupScanned {
                    candidates,
                    wsl_vhdx,
                    storage_sense,
                    update_toast,
                } => {
                    self.selected_candidate_ids.clear();
                    for item in &candidates {
                        if item.selected_by_default && item.risk == RiskLevel::Safe {
                            self.selected_candidate_ids.insert(item.id.clone());
                        }
                    }
                    self.candidates = candidates;
                    self.wsl_vhdx = wsl_vhdx;
                    self.storage_sense = storage_sense;
                    if update_toast {
                        self.toast_banner = Some(match self.config.language {
                            Language::ZhCn => {
                                format!("扫描完成：发现 {} 项可评估清理项。", self.candidates.len())
                            }
                            Language::EnUs => format!(
                                "Scan complete: {} candidate items found.",
                                self.candidates.len()
                            ),
                        });
                    }
                }
                WorkerEvent::CleanupExecuted { result, dry_run } => match result {
                    IpcResult::Execution(rep) => {
                        self.toast_banner = Some(match self.config.language {
                            Language::ZhCn => format!(
                                "{}: 成功 {}，拦截 {}，释放 {}",
                                if dry_run {
                                    "预演完成"
                                } else {
                                    "安全清理完成"
                                },
                                rep.succeeded,
                                rep.blocked,
                                format_bytes(rep.total_bytes_reclaimed)
                            ),
                            Language::EnUs => format!(
                                "{}: {} ok, {} blocked, {} reclaimed",
                                if dry_run { "Dry-Run" } else { "Cleaned" },
                                rep.succeeded,
                                rep.blocked,
                                format_bytes(rep.total_bytes_reclaimed)
                            ),
                        });
                        self.last_exec_report = Some(rep);
                        if !dry_run {
                            if self.active_tab == NavTab::Audit {
                                self.refresh_audit_logs();
                            }
                            // Refresh candidates quietly without overwriting the cleanup result toast!
                            self.enqueue_worker(WorkerJob::ScanCleanup {
                                update_toast: false,
                            });
                        }
                    }
                    IpcResult::Error { code, message } => {
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                },
                WorkerEvent::ShadowReaped { result } => {
                    match result {
                        IpcResult::Execution(rep) => {
                            self.toast_banner = Some(match self.config.language {
                                Language::ZhCn => format!(
                                    "孤儿进程收割完成：成功 {}，拦截 {}",
                                    rep.succeeded, rep.blocked
                                ),
                                Language::EnUs => format!(
                                    "Shadow reap finished: {} succeeded, {} blocked",
                                    rep.succeeded, rep.blocked
                                ),
                            });
                            self.last_exec_report = Some(rep);
                        }
                        IpcResult::Error { code, message } => {
                            self.toast_banner = Some(format!("[{code}] {message}"));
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
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                },
                WorkerEvent::DuplicatesFound { result } => match result {
                    IpcResult::Duplicates(dups) => {
                        self.duplicates = dups;
                    }
                    IpcResult::Error { code, message } => {
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                },
                WorkerEvent::FileLocksFound { result } => match result {
                    IpcResult::FileLocks(locks) => {
                        self.file_locks = locks;
                    }
                    IpcResult::Error { code, message } => {
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                },
                WorkerEvent::ToolExecuted { result, label } => {
                    match result {
                        IpcResult::Execution(rep) => {
                            let first_err = rep.results.iter().find_map(|r| r.error.as_deref());
                            self.toast_banner = Some(if let Some(err) = first_err {
                                format!("{label}: {err}")
                            } else {
                                match self.config.language {
                                    Language::ZhCn => format!(
                                        "{label} 完成：成功 {}，拦截 {}，释放 {}",
                                        rep.succeeded,
                                        rep.blocked,
                                        format_bytes(rep.total_bytes_reclaimed)
                                    ),
                                    Language::EnUs => format!(
                                        "{label} finished: {} ok, {} blocked, {} reclaimed",
                                        rep.succeeded,
                                        rep.blocked,
                                        format_bytes(rep.total_bytes_reclaimed)
                                    ),
                                }
                            });
                            self.last_exec_report = Some(rep);
                        }
                        IpcResult::Error { code, message } => {
                            self.toast_banner = Some(format!("[{code}] {message}"));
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

    /// Lightweight per-tab live refresh (avoids redundant `ListProcesses` and `RecentAuditLogs` disk I/O).
    fn refresh_live_metrics(&mut self) {
        if let IpcResult::Status(st) = self.backend.dispatch(IpcCommand::GetStatus) {
            if self.ram_history.len() >= 60 {
                self.ram_history.pop_front();
            }
            self.ram_history
                .push_back(st.memory.memory_load_percent as f32);
            if let Some(ref tray) = self.tray {
                tray.update_tooltip(
                    st.memory.memory_load_percent,
                    st.shadow_process_count,
                    self.config.language,
                );
            }
            self.status = Some(st);
        }
        if self.active_tab == NavTab::Processes {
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
        if !self.worker_busy {
            self.enqueue_worker(WorkerJob::ScanCleanup { update_toast });
        }
    }

    fn execute_selected_cleanup(&mut self, dry_run: bool) {
        if self.worker_busy {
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
            self.toast_banner = Some(s.msg_select_item.to_string());
            return;
        }
        let plan = build_cleanup_plan(&selected, dry_run, false, false);
        self.enqueue_worker(WorkerJob::ExecuteCleanup { plan, dry_run });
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
                    match self.backend.dispatch(IpcCommand::TrimMemory {
                        mode: MemoryTrimMode::Gentle,
                        dry_run: false,
                    }) {
                        IpcResult::MemoryTrim(rep) => {
                            self.toast_banner = Some(self.format_trim_toast(&rep));
                            self.last_mem_report = Some(rep);
                        }
                        IpcResult::Error { code, message } => {
                            self.toast_banner = Some(format!("[{code}] {message}"));
                        }
                        _ => {}
                    }
                    if !self.hidden_to_tray {
                        self.refresh_live_metrics();
                    }
                }
                TrayAction::ToggleEcoQoS => {
                    let next = !self.config.governor.auto_eco_qos_enabled;
                    match self.backend.dispatch(IpcCommand::SetEcoQoSEnabled(next)) {
                        IpcResult::Ack { .. } => {
                            self.config.governor.auto_eco_qos_enabled = next;
                            self.toast_banner = Some(
                                if next {
                                    s.msg_eco_enabled
                                } else {
                                    s.msg_eco_disabled
                                }
                                .to_string(),
                            );
                        }
                        IpcResult::Error { code, message } => {
                            self.toast_banner = Some(format!("[{code}] {message}"));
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
                "内存瘦身完成：释放 {}（已修剪 {} 个后台进程）",
                format_bytes(rep.reclaimed_bytes),
                rep.trimmed_processes
            ),
            Language::EnUs => format!(
                "RAM reclaimed: {} ({} background procs trimmed)",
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
                    self.toast_banner = Some(s.msg_saved_ok.to_string());
                }
            }
            IpcResult::Error { code, message } => {
                self.toast_banner = Some(format!("[{code}] {message}"));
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
                self.toast_banner = Some(s.msg_recover_fail_closed_ok.to_string());
                self.refresh_live_metrics();
            }
            IpcResult::Error { code, message } => {
                self.toast_banner = Some(format!("[{code}] {message}"));
            }
            _ => {}
        }
    }

    /// Traverses `self.treemap` by child index without cloning any subtree nodes.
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
}

impl Drop for UueiPulseApp {
    fn drop(&mut self) {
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
        // Close worker channel and join worker cleanly.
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

        // Hide-to-tray on window close only when a real OS tray is active and explicit Exit wasn't requested.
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
            // Pause UI polling completely while hidden/minimized!
            // Tray clicks wake us immediately via `ctx.request_repaint()`; this 5s timer is purely a safety fallback.
            ctx.request_repaint_after(Duration::from_secs(5));
            return;
        }

        if self.last_refresh.elapsed() >= Duration::from_millis(2500) {
            self.refresh_live_metrics();
        }
        ctx.request_repaint_after(Duration::from_millis(if self.worker_busy {
            250
        } else {
            1500
        }));

        // Ensure Simple Mode never strands the user on an Expert-only tab.
        if self.config.ui_mode == UiMode::Simple
            && matches!(self.active_tab, NavTab::DiskMap | NavTab::Audit)
        {
            self.active_tab = NavTab::Dashboard;
        }

        let s = strings(self.config.language);

        // Top Bar
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(ref tex) = self.avatar_texture {
                    ui.add(egui::Image::new((tex.id(), egui::vec2(24.0, 24.0))));
                }
                ui.heading(
                    egui::RichText::new(APP_NAME)
                        .color(egui::Color32::from_rgb(56, 189, 248))
                        .strong(),
                );
                ui.label(egui::RichText::new(format!("by {APP_AUTHOR}")).weak());
                ui.separator();

                let mut mode_changed = false;
                if ui
                    .selectable_value(&mut self.config.ui_mode, UiMode::Simple, s.mode_simple)
                    .changed()
                {
                    mode_changed = true;
                }
                if ui
                    .selectable_value(&mut self.config.ui_mode, UiMode::Expert, s.mode_expert)
                    .changed()
                {
                    mode_changed = true;
                }
                if mode_changed {
                    if self.backend.is_service_ipc() && !self.client_is_elevated {
                        self.toast_banner = Some(s.msg_local_ui_only.to_string());
                    } else {
                        self.persist_config(false);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let about_btn = match self.config.language {
                        Language::ZhCn => "关于",
                        Language::EnUs => "About",
                    };
                    if ui.button(about_btn).on_hover_text(s.about_credit).clicked() {
                        self.show_about = !self.show_about;
                    }
                    let lang_btn = match self.config.language {
                        Language::ZhCn => "EN",
                        Language::EnUs => "中文",
                    };
                    if ui.button(lang_btn).clicked() {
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
                            self.toast_banner = Some(new_s.msg_local_ui_only.to_string());
                        } else {
                            self.persist_config(false);
                        }
                    }
                    if ui.button(s.btn_gentle_trim).clicked() {
                        match self.backend.dispatch(IpcCommand::TrimMemory {
                            mode: MemoryTrimMode::Gentle,
                            dry_run: false,
                        }) {
                            IpcResult::MemoryTrim(rep) => {
                                self.toast_banner = Some(self.format_trim_toast(&rep));
                                self.last_mem_report = Some(rep);
                            }
                            IpcResult::Error { code, message } => {
                                self.toast_banner = Some(format!("[{code}] {message}"));
                            }
                            _ => {}
                        }
                        self.refresh_live_metrics();
                    }
                });
            });

            let mut trigger_recover = false;
            let mut trigger_relaunch_admin = false;
            if let Some(ref st) = self.status {
                if st.safe_read_only_mode {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(248, 113, 113),
                            format!(
                                "[!] {} ({})",
                                s.banner_fail_closed,
                                st.safe_mode_reason.as_deref().unwrap_or("")
                            ),
                        );
                        if ui.small_button(s.btn_recover_fail_closed).clicked() {
                            trigger_recover = true;
                        }
                        if self.backend.is_service_ipc()
                            && !self.client_is_elevated
                            && ui.small_button(s.btn_relaunch_admin).clicked()
                        {
                            trigger_relaunch_admin = true;
                        }
                    });
                } else if self.backend.is_service_ipc() && !self.client_is_elevated {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(251, 191, 36),
                            format!("[i] {}", s.banner_service_non_elevated),
                        );
                        if ui.small_button(s.btn_relaunch_admin).clicked() {
                            trigger_relaunch_admin = true;
                        }
                    });
                } else if !st.is_elevated {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(251, 191, 36),
                            format!("[i] {}", s.banner_portable_limited),
                        );
                        if cfg!(target_os = "windows")
                            && ui.small_button(s.btn_relaunch_admin).clicked()
                        {
                            trigger_relaunch_admin = true;
                        }
                    });
                }
            }
            if trigger_recover {
                self.recover_from_fail_closed();
            }
            if trigger_relaunch_admin {
                match uuei_sys::relaunch_self_elevated() {
                    Ok(()) => {
                        self.exit_requested = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    Err(err) => {
                        self.toast_banner = Some(format!("{}{err}", s.msg_relaunch_failed));
                    }
                }
            }
            if self.worker_busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(egui::Color32::from_rgb(56, 189, 248), s.lbl_scanning_busy);
                });
            }
            if let Some(ref msg) = self.toast_banner {
                ui.colored_label(egui::Color32::from_rgb(52, 211, 153), msg);
            }
        });

        // Left Sidebar
        egui::SidePanel::left("nav_panel")
            .resizable(false)
            .default_width(195.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                let is_expert = self.config.ui_mode == UiMode::Expert;
                let mut tabs = vec![
                    (NavTab::Dashboard, s.nav_dashboard),
                    (NavTab::Memory, s.nav_memory),
                    (NavTab::Processes, s.nav_processes),
                    (NavTab::ShadowRadar, s.nav_shadow),
                    (NavTab::Cleaner, s.nav_cleaner),
                ];
                if is_expert {
                    tabs.push((NavTab::DiskMap, s.nav_diskmap));
                    tabs.push((NavTab::Audit, s.nav_audit));
                }
                tabs.push((NavTab::Settings, s.nav_settings));

                for (tab, label) in tabs {
                    if ui.selectable_label(self.active_tab == tab, label).clicked() {
                        self.active_tab = tab;
                        if tab == NavTab::Audit {
                            self.refresh_audit_logs();
                        }
                        self.refresh_live_metrics();
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    let conn_txt = match (self.backend.is_service_ipc(), self.config.language) {
                        (true, Language::ZhCn) => "服务模式",
                        (true, Language::EnUs) => "IPC · Service",
                        (false, Language::ZhCn) => "便携模式",
                        (false, Language::EnUs) => "Portable",
                    };
                    ui.small(format!(
                        "v{} · {APP_AUTHOR} · {conn_txt}",
                        env!("CARGO_PKG_VERSION")
                    ));
                });
            });

        // Main Workspace
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.active_tab == NavTab::Processes {
                // Processes tab uses its own pinned header + virtualized ScrollArea::show_rows.
                self.ui_processes(ui);
            } else {
                egui::ScrollArea::vertical().show(ui, |ui| match self.active_tab {
                    NavTab::Dashboard => self.ui_dashboard(ui),
                    NavTab::Memory => self.ui_memory(ui),
                    NavTab::Processes => unreachable!(),
                    NavTab::ShadowRadar => self.ui_shadow_radar(ui),
                    NavTab::Cleaner => self.ui_cleaner(ui),
                    NavTab::DiskMap => self.ui_disk_map(ui),
                    NavTab::Audit => self.ui_audit(ui),
                    NavTab::Settings => self.ui_settings(ui),
                });
            }
        });

        if self.show_about {
            let about_title = match self.config.language {
                Language::ZhCn => format!("关于 {APP_NAME}"),
                Language::EnUs => format!("About {APP_NAME}"),
            };
            egui::Window::new(about_title)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(ref tex) = self.avatar_texture {
                            ui.add(egui::Image::new((tex.id(), egui::vec2(56.0, 56.0))));
                        }
                        ui.vertical(|ui| {
                            ui.heading(format!("{APP_NAME} v{}", env!("CARGO_PKG_VERSION")));
                            ui.label(s.about_credit);
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(s.lbl_about_repo);
                    ui.label(s.lbl_about_service);
                    if ui.button(s.btn_ok).clicked() {
                        self.show_about = false;
                    }
                });
        }
    }
}

impl UueiPulseApp {
    fn ui_dashboard(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        ui.heading(s.nav_dashboard);
        ui.add_space(6.0);

        if let Some(ref st) = self.status {
            ui.columns(4, |cols| {
                metric_card(
                    &mut cols[0],
                    s.card_ram,
                    &format!("{}%", st.memory.memory_load_percent),
                    &format!(
                        "{} / {}",
                        format_bytes(st.memory.used_physical_bytes),
                        format_bytes(st.memory.total_physical_bytes)
                    ),
                );
                metric_card(
                    &mut cols[1],
                    s.card_shadows,
                    &st.shadow_process_count.to_string(),
                    if st.etw_active {
                        s.lbl_etw_active
                    } else {
                        s.lbl_snapshot_mode
                    },
                );
                metric_card(
                    &mut cols[2],
                    s.card_eco_frozen,
                    &format!("{} / {}", st.managed_eco_qos_count, st.suspended_count),
                    &format!("{}: {}", s.lbl_total_procs, st.process_count),
                );
                let mode_display = match st.mode.as_str() {
                    "service" => s.lbl_mode_service,
                    "portable" => s.lbl_mode_portable,
                    _ => s.lbl_mode_standalone,
                };
                metric_card(
                    &mut cols[3],
                    s.card_vram,
                    &format_bytes(st.total_gpu_vram_used_bytes),
                    &format!("{}: {}", s.lbl_mode, mode_display),
                );
            });

            ui.add_space(10.0);
            let frac = (st.memory.memory_load_percent as f32 / 100.0).clamp(0.0, 1.0);
            ui.add(
                egui::ProgressBar::new(frac)
                    .text(format!(
                        "{}: {}% ({} {})",
                        s.lbl_ram_load,
                        st.memory.memory_load_percent,
                        s.lbl_available,
                        format_bytes(st.memory.available_physical_bytes)
                    ))
                    .animate(false),
            );
        }

        ui.add_space(10.0);
        draw_ram_sparkline(ui, &self.ram_history);

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button(s.btn_gentle_trim).clicked() {
                match self.backend.dispatch(IpcCommand::TrimMemory {
                    mode: MemoryTrimMode::Gentle,
                    dry_run: false,
                }) {
                    IpcResult::MemoryTrim(rep) => {
                        self.toast_banner = Some(self.format_trim_toast(&rep));
                        self.last_mem_report = Some(rep);
                    }
                    IpcResult::Error { code, message } => {
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                }
                self.refresh_live_metrics();
            }
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_scan_now))
                .clicked()
            {
                self.active_tab = NavTab::Cleaner;
                self.start_cleanup_scan(true);
            }
            if ui.button(s.btn_restore_eco).clicked() {
                if let IpcResult::RestoredCount(n) =
                    self.backend.dispatch(IpcCommand::RestoreAllProcesses)
                {
                    self.toast_banner = Some(match self.config.language {
                        Language::ZhCn => format!("已恢复 {n} 个托管进程至原始优先级与状态。"),
                        Language::EnUs => format!("Restored {n} tracked processes."),
                    });
                }
            }
        });
    }

    fn ui_memory(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        ui.heading(s.nav_memory);
        ui.horizontal(|ui| {
            if ui.button(s.btn_gentle_trim).clicked() {
                match self.backend.dispatch(IpcCommand::TrimMemory {
                    mode: MemoryTrimMode::Gentle,
                    dry_run: false,
                }) {
                    IpcResult::MemoryTrim(rep) => {
                        self.toast_banner = Some(self.format_trim_toast(&rep));
                        self.last_mem_report = Some(rep);
                    }
                    IpcResult::Error { code, message } => {
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                }
                self.refresh_live_metrics();
            }
            if self.config.ui_mode == UiMode::Expert && ui.button(s.btn_deep_trim).clicked() {
                match self.backend.dispatch(IpcCommand::TrimMemory {
                    mode: MemoryTrimMode::Deep,
                    dry_run: false,
                }) {
                    IpcResult::MemoryTrim(rep) => {
                        self.toast_banner = Some(self.format_trim_toast(&rep));
                        self.last_mem_report = Some(rep);
                    }
                    IpcResult::Error { code, message } => {
                        self.toast_banner = Some(format!("[{code}] {message}"));
                    }
                    _ => {}
                }
                self.refresh_live_metrics();
            }
            if ui.button(s.btn_dry_run).clicked() {
                if let IpcResult::MemoryTrim(rep) = self.backend.dispatch(IpcCommand::TrimMemory {
                    mode: MemoryTrimMode::Gentle,
                    dry_run: true,
                }) {
                    self.last_mem_report = Some(rep);
                }
            }
        });

        if let Some(ref rep) = self.last_mem_report {
            ui.add_space(8.0);
            ui.group(|ui| {
                let mode_str = match rep.mode {
                    MemoryTrimMode::Gentle => s.lbl_mode_gentle,
                    MemoryTrimMode::Deep => s.lbl_mode_deep,
                };
                let dry_str = if rep.dry_run { s.lbl_yes } else { s.lbl_no };
                let summary = match self.config.language {
                    Language::ZhCn => format!(
                        "模式: {mode_str} | 预演: {dry_str} | 释放: {} | 已修剪进程: {} | 保护跳过: {}",
                        format_bytes(rep.reclaimed_bytes),
                        rep.trimmed_processes,
                        rep.skipped_protected
                    ),
                    Language::EnUs => format!(
                        "Mode: {mode_str} | DryRun: {dry_str} | Reclaimed: {} | Trimmed: {} | Protected Skipped: {}",
                        format_bytes(rep.reclaimed_bytes),
                        rep.trimmed_processes,
                        rep.skipped_protected
                    ),
                };
                ui.label(summary);
                for n in &rep.notes {
                    ui.small(localize_trim_note(n, self.config.language));
                }
            });
        }
    }

    fn ui_processes(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        let is_expert = self.config.ui_mode == UiMode::Expert;
        ui.heading(s.nav_processes);
        ui.horizontal(|ui| {
            ui.label(s.lbl_filter);
            ui.text_edit_singleline(&mut self.proc_filter);
            if ui.button(s.btn_restore_eco).clicked() {
                if let IpcResult::RestoredCount(n) =
                    self.backend.dispatch(IpcCommand::RestoreAllProcesses)
                {
                    self.toast_banner = Some(match self.config.language {
                        Language::ZhCn => format!("已恢复 {n} 个托管进程。"),
                        Language::EnUs => format!("Restored {n} tracked processes."),
                    });
                }
                self.refresh_live_metrics();
            }
        });
        ui.separator();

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

        // Pinned header row matching fixed column widths below.
        let name_col_w = (ui.available_width() - if is_expert { 430.0 } else { 370.0 }).max(180.0);
        ui.horizontal(|ui| {
            ui.add_sized(
                [54.0, 20.0],
                egui::Label::new(egui::RichText::new(s.col_pid).strong()),
            );
            if is_expert {
                ui.add_sized(
                    [54.0, 20.0],
                    egui::Label::new(egui::RichText::new(s.col_ppid).strong()),
                );
            }
            ui.add_sized(
                [name_col_w, 20.0],
                egui::Label::new(egui::RichText::new(s.col_process).strong()),
            );
            ui.add_sized(
                [84.0, 20.0],
                egui::Label::new(egui::RichText::new(s.col_private_ram).strong()),
            );
            ui.add_sized(
                [74.0, 20.0],
                egui::Label::new(egui::RichText::new(s.col_vram).strong()),
            );
            ui.add_sized(
                [82.0, 20.0],
                egui::Label::new(egui::RichText::new(s.col_state).strong()),
            );
            ui.add_sized(
                [72.0, 20.0],
                egui::Label::new(egui::RichText::new(s.col_actions).strong()),
            );
        });
        ui.separator();

        let mut pending_cmd: Option<(IpcCommand, bool, String)> = None;
        let row_height = 24.0;
        let scroll_h = (ui.available_height() - 6.0).max(200.0);

        egui::ScrollArea::vertical()
            .id_salt("proc_virtual_rows")
            .auto_shrink([false, false])
            .max_height(scroll_h)
            .show_rows(ui, row_height, filtered_indices.len(), |ui, row_range| {
                for visible_idx in row_range {
                    let p = &self.processes[filtered_indices[visible_idx]];
                    ui.horizontal(|ui| {
                        ui.set_min_height(row_height);
                        ui.add_sized([54.0, row_height], egui::Label::new(p.pid.to_string()));
                        if is_expert {
                            ui.add_sized([54.0, row_height], egui::Label::new(p.ppid.to_string()));
                        }
                        let label = if is_expert && !p.cmdline.is_empty() {
                            format!("{} — {}", p.name, truncate_str(&p.cmdline, 54))
                        } else {
                            p.name.clone()
                        };
                        ui.add_sized([name_col_w, row_height], egui::Label::new(label).truncate());
                        ui.add_sized(
                            [84.0, row_height],
                            egui::Label::new(format_bytes(p.private_working_set_bytes)),
                        );
                        ui.add_sized(
                            [74.0, row_height],
                            egui::Label::new(if p.vram_bytes > 0 {
                                format_bytes(p.vram_bytes)
                            } else {
                                "-".to_string()
                            }),
                        );
                        let state_txt = if p.is_suspended {
                            s.state_frozen
                        } else if p.eco_qos_enabled {
                            s.state_eco
                        } else if p.has_visible_window {
                            s.state_active
                        } else {
                            s.state_bg
                        };
                        ui.add_sized([82.0, row_height], egui::Label::new(state_txt));
                        if p.is_suspended {
                            if ui.small_button(s.btn_thaw).clicked() {
                                pending_cmd = Some((
                                    IpcCommand::ThawProcess {
                                        identity: p.identity(),
                                        process_name: p.name.clone(),
                                    },
                                    false,
                                    format!("{} (PID {})", p.name, p.pid),
                                ));
                            }
                        } else if ui.small_button(s.btn_freeze).clicked() {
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
                    self.toast_banner = Some(format!("{prefix}{target_label}"));
                }
                IpcResult::Error { code, message } => {
                    self.toast_banner = Some(format!("[{code}] {message}"))
                }
                _ => {}
            }
            self.refresh_live_metrics();
        }
    }

    fn ui_shadow_radar(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        ui.heading(s.nav_shadow);
        if self.shadows.is_empty() {
            ui.label(s.shadow_empty);
            return;
        }

        let mut reap_action: Option<PlanAction> = None;
        for f in &self.shadows {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(
                        egui::Color32::from_rgb(251, 191, 36),
                        format!("{} {}/100", s.lbl_score, f.score),
                    );
                    ui.strong(format!("{} (PID {})", f.process_name, f.identity.pid));
                    ui.label(format!(
                        "{}: {}",
                        s.col_private_ram,
                        format_bytes(f.private_ram_bytes)
                    ));
                    if f.vram_bytes > 0 {
                        ui.label(format!("{}: {}", s.col_vram, format_bytes(f.vram_bytes)));
                    }
                });
                let reason = match self.config.language {
                    Language::ZhCn => &f.reason_zh,
                    Language::EnUs => &f.reason_en,
                };
                ui.label(reason);
                if self.config.ui_mode == UiMode::Expert && !f.cmdline.is_empty() {
                    ui.small(format!("CMD: {}", f.cmdline));
                }
                ui.horizontal(|ui| {
                    if f.grace_remaining_secs > 0 {
                        ui.small(format!(
                            "{}: {}s",
                            s.lbl_grace_remaining, f.grace_remaining_secs
                        ));
                    } else if ui
                        .add_enabled(!self.worker_busy, egui::Button::new(s.btn_reap_shadow))
                        .clicked()
                    {
                        reap_action = Some(PlanAction::TerminateShadowProcess {
                            identity: f.identity.clone(),
                            process_name: f.process_name.clone(),
                            signature_id: f.signature_id.clone(),
                            graceful_first: true,
                            grace_wait_ms: 3000,
                        });
                    }
                });
            });
        }

        if let Some(action) = reap_action {
            let plan = ExecutionPlan {
                plan_id: format!("shadow-reap-{}", Utc::now().timestamp_millis()),
                created_at: Utc::now(),
                dry_run: false,
                automated: false,
                actions: vec![action],
            };
            self.enqueue_worker(WorkerJob::ExecuteShadowReap { plan });
        }
    }

    fn ui_cleaner(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        let is_expert = self.config.ui_mode == UiMode::Expert;
        ui.heading(s.nav_cleaner);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_scan_now))
                .clicked()
            {
                self.start_cleanup_scan(true);
            }
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_dry_run))
                .clicked()
            {
                self.execute_selected_cleanup(true);
            }
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_execute_clean))
                .clicked()
            {
                self.execute_selected_cleanup(false);
            }
        });
        ui.separator();

        for item in &self.candidates {
            let mut checked = self.selected_candidate_ids.contains(&item.id);
            let (risk_badge, risk_color) = match item.risk {
                RiskLevel::Safe => (s.risk_safe, egui::Color32::from_rgb(52, 211, 153)),
                RiskLevel::Review => (s.risk_review, egui::Color32::from_rgb(251, 191, 36)),
                RiskLevel::Protected => (s.risk_protected, egui::Color32::from_rgb(248, 113, 113)),
            };
            let title = match self.config.language {
                Language::ZhCn => &item.title_zh,
                Language::EnUs => &item.title_en,
            };
            let reason = match self.config.language {
                Language::ZhCn => &item.reason_zh,
                Language::EnUs => &item.reason_en,
            };

            ui.group(|ui| {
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
                    ui.strong(title);
                    ui.colored_label(risk_color, risk_badge);
                    ui.label(format_bytes(item.estimated_bytes));
                });
                ui.label(reason);
                if is_expert {
                    let match_note = if item.matched_files.is_empty() {
                        String::new()
                    } else {
                        format!(" | {}: {}", s.lbl_matched_files, item.matched_files.len())
                    };
                    ui.small(format!(
                        "{}: {} | {}: {} | {}: {}d{match_note}",
                        s.lbl_rule,
                        item.rule_id,
                        s.lbl_path,
                        item.path.display(),
                        s.lbl_idle_days,
                        item.idle_days
                    ));
                }
            });
        }

        if !self.wsl_vhdx.is_empty() {
            ui.add_space(8.0);
            ui.collapsing(s.lbl_wsl_section, |ui| {
                for v in &self.wsl_vhdx {
                    ui.group(|ui| {
                        ui.strong(format!(
                            "{} — {} ({})",
                            v.distro_hint,
                            format_bytes(v.size_bytes),
                            v.path.display()
                        ));
                        for cmd in &v.recommended_commands {
                            ui.code(cmd);
                        }
                    });
                }
            });
        }

        if !self.storage_sense.is_empty() {
            ui.add_space(8.0);
            let mut run_ss: Option<(String, String)> = None;
            ui.collapsing(
                format!("{} ({})", s.lbl_storage_sense, self.storage_sense.len()),
                |ui| {
                    for h in &self.storage_sense {
                        ui.horizontal(|ui| {
                            if is_expert {
                                ui.label(format!("• {} ({})", h.display_name, h.clsid));
                                let can_run = !self.worker_busy
                                    && (!h.requires_elevation || self.client_is_elevated);
                                if ui
                                    .add_enabled(
                                        can_run,
                                        egui::Button::new(s.btn_run_handler).small(),
                                    )
                                    .clicked()
                                {
                                    run_ss = Some((h.handler_id.clone(), h.display_name.clone()));
                                }
                            } else {
                                ui.label(format!("• {}", h.display_name));
                            }
                        });
                    }
                },
            );
            if let Some((handler_id, display_name)) = run_ss {
                self.enqueue_worker(WorkerJob::RunStorageSense {
                    handler_id,
                    display_name,
                });
            }
        }
    }

    fn ui_disk_map(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        ui.heading(s.nav_diskmap);

        ui.horizontal(|ui| {
            ui.label(s.lbl_volume_folder);
            ui.text_edit_singleline(&mut self.treemap_root_input);
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_scan_treemap))
                .clicked()
            {
                let root = PathBuf::from(self.treemap_root_input.trim());
                self.enqueue_worker(WorkerJob::ScanTreemap { root });
            }
            if !self.treemap_path_indices.is_empty() && ui.button(s.btn_back).clicked() {
                self.treemap_path_indices.pop();
            }
        });

        let mut drill_into: Option<usize> = None;
        if let Some(node) = self.active_treemap_node() {
            ui.label(format!(
                "{} | {} | {} {}",
                node.path.display(),
                format_bytes(node.size_bytes),
                node.file_count,
                s.lbl_files_unit
            ));
            let total = node.size_bytes.max(1) as f32;
            for (idx, child) in node.children.iter().take(20).enumerate() {
                let ratio = (child.size_bytes as f32 / total).clamp(0.0, 1.0);
                ui.horizontal(|ui| {
                    let prefix = if child.is_dir {
                        s.badge_dir
                    } else {
                        s.badge_file
                    };
                    let btn_txt = format!("{prefix} {}", child.name);
                    if ui.button(btn_txt).clicked() && child.is_dir {
                        drill_into = Some(idx);
                    }
                    ui.add(
                        egui::ProgressBar::new(ratio)
                            .desired_width(220.0)
                            .text(format_bytes(child.size_bytes)),
                    );
                });
            }
        }
        if let Some(idx) = drill_into {
            self.treemap_path_indices.push(idx);
        }

        ui.separator();
        ui.subheading_or_label(s.lbl_dedup_title);
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.dedup_root_input);
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_find_dups))
                .clicked()
            {
                let root = PathBuf::from(self.dedup_root_input.trim());
                self.enqueue_worker(WorkerJob::FindDuplicates {
                    root,
                    min_bytes: 1024 * 1024,
                });
            }
        });
        for grp in self.duplicates.iter().take(15) {
            ui.group(|ui| {
                ui.label(format!(
                    "{} ({} × {}) — {}",
                    format_bytes(grp.wasted_bytes),
                    grp.paths.len(),
                    format_bytes(grp.file_size_bytes),
                    truncate_str(&grp.hash_hex, 16)
                ));
                for p in &grp.paths {
                    ui.small(p.display().to_string());
                }
            });
        }

        ui.separator();
        ui.subheading_or_label(s.lbl_locks_title);
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.lock_check_path);
            if ui
                .add_enabled(!self.worker_busy, egui::Button::new(s.btn_check_locks))
                .clicked()
            {
                let path = PathBuf::from(self.lock_check_path.trim());
                self.enqueue_worker(WorkerJob::FindFileLocks { path });
            }
        });
        for lock in &self.file_locks {
            ui.label(format!(
                "{} {} (PID {}) [{}]",
                s.badge_lock, lock.process_name, lock.pid, lock.app_type
            ));
        }

        ui.separator();
        ui.subheading_or_label(s.lbl_sqlite_title);
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.sqlite_vacuum_path);
            let can_vacuum = !self.worker_busy && !self.sqlite_vacuum_path.trim().is_empty();
            if ui
                .add_enabled(can_vacuum, egui::Button::new(s.btn_vacuum_sqlite))
                .clicked()
            {
                let path = PathBuf::from(self.sqlite_vacuum_path.trim());
                self.enqueue_worker(WorkerJob::VacuumSqlite { path });
            }
        });
    }

    fn ui_audit(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        ui.heading(s.nav_audit);
        if ui.button(s.btn_refresh_audit).clicked() {
            self.refresh_audit_logs();
        }
        ui.separator();

        for rec in &self.audit_logs {
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    let (badge, color) = if rec.success {
                        (s.badge_ok, egui::Color32::from_rgb(52, 211, 153))
                    } else {
                        (s.badge_blocked, egui::Color32::from_rgb(248, 113, 113))
                    };
                    ui.colored_label(color, badge);
                    ui.label(format!(
                        "{} | {} | {}",
                        rec.timestamp.format("%Y-%m-%d %H:%M:%S"),
                        rec.action,
                        rec.target
                    ));
                    if rec.bytes_reclaimed > 0 {
                        ui.strong(format_bytes(rec.bytes_reclaimed));
                    }
                });
                if let Some(ref hint) = rec.restore_hint {
                    ui.small(format!("{}: {hint}", s.lbl_restore_hint));
                }
                if let Some(ref err) = rec.error {
                    ui.colored_label(egui::Color32::from_rgb(248, 113, 113), err);
                }
            });
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let s = strings(self.config.language);
        let is_expert = self.config.ui_mode == UiMode::Expert;
        ui.heading(s.nav_settings);

        ui.checkbox(&mut self.config.memory.auto_trim_enabled, s.cfg_auto_trim);
        ui.add(
            egui::Slider::new(&mut self.config.memory.high_watermark_percent, 60..=95)
                .text(s.cfg_high_watermark),
        );
        ui.add(
            egui::Slider::new(&mut self.config.memory.cooldown_seconds, 30..=900)
                .text(s.cfg_cooldown),
        );
        ui.checkbox(
            &mut self.config.governor.auto_eco_qos_enabled,
            s.cfg_auto_eco,
        );
        if is_expert {
            ui.checkbox(
                &mut self.config.governor.shadow_auto_reap_enabled,
                s.cfg_auto_reap,
            );
        }
        ui.checkbox(
            &mut self.config.cleanup.recycle_bin_first,
            s.cfg_recycle_first,
        );
        ui.add(
            egui::Slider::new(&mut self.config.cleanup.dormant_project_days, 7..=365)
                .text(s.cfg_dormant_days),
        );
        ui.add(
            egui::Slider::new(&mut self.config.cleanup.ollama_idle_days, 7..=365)
                .text(s.cfg_ollama_days),
        );

        if is_expert {
            ui.separator();
            ui.label(s.cfg_winapp2_path);
            ui.text_edit_singleline(&mut self.winapp2_path_input);
        }

        ui.separator();
        ui.label(s.cfg_excl_procs);
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.new_excl_proc);
            if ui.button(s.btn_add).clicked() && !self.new_excl_proc.trim().is_empty() {
                let norm = self.new_excl_proc.trim().to_ascii_lowercase();
                if !self.config.whitelist.excluded_processes.contains(&norm) {
                    self.config.whitelist.excluded_processes.push(norm);
                }
                self.new_excl_proc.clear();
            }
        });
        let mut rm_proc_idx = None;
        for (i, item) in self.config.whitelist.excluded_processes.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.small(item);
                if ui.small_button(s.btn_remove).clicked() {
                    rm_proc_idx = Some(i);
                }
            });
        }
        if let Some(i) = rm_proc_idx {
            self.config.whitelist.excluded_processes.remove(i);
        }

        ui.separator();
        ui.label(s.cfg_excl_paths);
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.new_excl_path);
            if ui.button(s.btn_add).clicked() && !self.new_excl_path.trim().is_empty() {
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
                ui.small(item);
                if ui.small_button(s.btn_remove).clicked() {
                    rm_path_idx = Some(i);
                }
            });
        }
        if let Some(i) = rm_path_idx {
            self.config.whitelist.excluded_paths.remove(i);
        }

        ui.separator();
        ui.label(s.cfg_proj_roots);
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.new_proj_root);
            if ui.button(s.btn_add).clicked() && !self.new_proj_root.trim().is_empty() {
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
                ui.small(item.display().to_string());
                if ui.small_button(s.btn_remove).clicked() {
                    rm_root_idx = Some(i);
                }
            });
        }
        if let Some(i) = rm_root_idx {
            self.config.cleanup.project_scan_roots.remove(i);
        }

        ui.add_space(10.0);
        let is_fail_closed = self
            .status
            .as_ref()
            .is_some_and(|st| st.safe_read_only_mode);
        let mut do_recover = false;
        ui.horizontal(|ui| {
            if ui.button(s.btn_save_policy).clicked() {
                let trimmed_w2 = self.winapp2_path_input.trim();
                self.config.cleanup.winapp2_path = if trimmed_w2.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(trimmed_w2))
                };
                self.persist_config(true);
            }
            if is_fail_closed && ui.button(s.btn_recover_fail_closed).clicked() {
                do_recover = true;
            }
        });
        if do_recover {
            self.recover_from_fail_closed();
        }
    }
}

trait UiExt {
    fn subheading_or_label(&mut self, text: &str);
}

impl UiExt for egui::Ui {
    fn subheading_or_label(&mut self, text: &str) {
        self.label(egui::RichText::new(text).strong().size(15.0));
    }
}

fn metric_card(ui: &mut egui::Ui, title: &str, value: &str, sub: &str) {
    ui.group(|ui| {
        ui.set_min_width(140.0);
        ui.small(title);
        ui.heading(
            egui::RichText::new(value)
                .color(egui::Color32::from_rgb(56, 189, 248))
                .strong(),
        );
        ui.small(sub);
    });
}

fn draw_ram_sparkline(ui: &mut egui::Ui, samples: &VecDeque<f32>) {
    let desired = egui::vec2(ui.available_width().max(260.0), 70.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(15, 23, 42));
    if samples.len() >= 2 {
        let step_x = rect.width() / (samples.len() - 1) as f32;
        let pts: Vec<egui::Pos2> = samples
            .iter()
            .enumerate()
            .map(|(i, &val)| {
                let x = rect.left() + i as f32 * step_x;
                let y =
                    rect.bottom() - (val.clamp(0.0, 100.0) / 100.0) * (rect.height() - 8.0) - 4.0;
                egui::pos2(x, y)
            })
            .collect();
        painter.add(egui::Shape::line(
            pts,
            egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(52, 211, 153)),
        ));
    }
}

fn localize_trim_note(note: &str, lang: Language) -> String {
    if lang == Language::EnUs {
        return note.to_string();
    }
    if note.starts_with("Portable non-elevated mode:") {
        return "便携非提权模式：仅修剪用户态后台进程工作集（清理系统待机页需要管理员或 UueiPulseService 服务权限）。".to_string();
    }
    if let Some(rest) = note.strip_prefix("System standby purge skipped: ") {
        return format!("已跳过系统待机页清理：{rest}");
    }
    if let Some(rest) = note.strip_prefix("Dry-run preview: would trim ") {
        if let Some(count_str) = rest.strip_suffix(" eligible processes.") {
            return format!("预演结果：将温和修剪 {count_str} 个符合条件的后台进程工作集。");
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

fn apply_uuei_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = egui::Color32::from_rgb(11, 18, 32);
    visuals.panel_fill = egui::Color32::from_rgb(15, 23, 42);
    visuals.selection.bg_fill = egui::Color32::from_rgb(14, 116, 144);
    ctx.set_visuals(visuals);
}

/// Lazily loads Windows/Linux CJK system fonts dynamically from `%WINDIR%\Fonts` (never hardcoded `C:\`)
/// so Chinese (`zh-CN`) renders crisply while keeping English mode lean.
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
