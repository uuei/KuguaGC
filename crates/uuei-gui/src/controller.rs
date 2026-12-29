//! Unified zero-`unsafe` Rust GUI controller and JSON-RPC dispatcher powering both:
//! - Windows WebView2 (`tao` + `wry` custom protocol IPC)
//! - Non-Windows local verification HTTP preview server (`/api/rpc` + `/api/events`).
//!
//! Architecture & UX guarantees preserved from v1.1.0 + enhanced for v2.0.0:
//! - Prefers privileged Named Pipe IPC (`UueiPulseService`) when running, routing interactive
//!   user-profile disk scans/cleanups through `InteractiveDiskExecutor`, else Portable Mode.
//! - Dedicated Condvar-paced 3s background thread keeps EcoQoS/Auto-Trim & UI context heartbeats
//!   alive even when the window is minimized to the system tray.
//! - All 3 scanners (Space Cleaner, Disk Map Treemap, BLAKE3 Duplicates) share `ScanControl`
//!   (Quiet/Balanced/Turbo intensity + Pause/Resume + Instant Cancel) and stream live
//!   `ScanProgress` events every 160ms!

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use uuei_domain::config::{AppPaths, UueiPulseConfig};
use uuei_domain::disk::{build_cleanup_plan, ScanControl, ScanProgress};
use uuei_domain::types::{
    CleanupCandidate, ExecutionPlan, MemoryTrimMode, PlanAction, ProcessIdentity, RiskLevel,
    ScanIntensity, ShadowProcessFinding,
};
use uuei_domain::update::{ReleaseInfo, GITHUB_RELEASES_WEB_URL};
use uuei_ipc::{IpcClient, IpcCommand, IpcResult};
use uuei_service::{merge_audit_logs, GovernorRuntime, InteractiveDiskExecutor};

/// Platform callbacks implemented by either Windows WebView2 host or Linux preview host.
pub trait HostCallbacks: Send + Sync {
    fn emit_event(&self, event: &str, payload: Value);
    fn pick_folder(&self, title: Option<&str>) -> Option<String>;
    fn window_action(&self, action: &str);
}

/// Backend bridge: prefers privileged Named Pipe IPC (`UueiPulseService`) when reachable,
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

    pub fn scan_cleanup_with_control(
        &self,
        progress: &Arc<Mutex<ScanProgress>>,
        control: &ScanControl,
    ) -> IpcResult {
        match self {
            Self::ServiceIpc { client, local_disk } => {
                let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                local_disk.scan_cleanup_with_control(&wl, Some(progress), control)
            }
            Self::PortableLocal(rt) => rt.scan_cleanup_with_control(Some(progress), control),
        }
    }

    pub fn scan_treemap_with_control(
        &self,
        root: &std::path::Path,
        progress: &Arc<Mutex<ScanProgress>>,
        control: &ScanControl,
    ) -> IpcResult {
        match self {
            Self::ServiceIpc { local_disk, .. } => {
                local_disk.scan_treemap_with_control(root, Some(progress), control)
            }
            Self::PortableLocal(rt) => rt.scan_treemap_with_control(root, Some(progress), control),
        }
    }

    pub fn find_duplicates_with_control(
        &self,
        root: &std::path::Path,
        min_bytes: u64,
        progress: &Arc<Mutex<ScanProgress>>,
        control: &ScanControl,
    ) -> IpcResult {
        match self {
            Self::ServiceIpc { local_disk, .. } => {
                local_disk.find_duplicates_with_control(root, min_bytes, Some(progress), control)
            }
            Self::PortableLocal(rt) => {
                rt.find_duplicates_with_control(root, min_bytes, Some(progress), control)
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
                IpcCommand::ListLocalDrives => local_disk.list_local_drives(),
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
                IpcCommand::ScanDiskTreemap { root } => local_disk.scan_treemap_local(&root),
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

#[derive(Serialize)]
struct ReleaseInfoDto {
    tag_name: String,
    version: String,
    html_url: String,
    published_at: String,
    notes_summary: String,
    is_newer: bool,
}

impl From<ReleaseInfo> for ReleaseInfoDto {
    fn from(r: ReleaseInfo) -> Self {
        Self {
            tag_name: r.tag_name,
            version: r.version,
            html_url: r.html_url,
            published_at: r.published_at,
            notes_summary: r.body_summary,
            is_newer: r.is_newer,
        }
    }
}

pub struct GuiController {
    backend: Arc<BackendBridge>,
    host: Arc<dyn HostCallbacks>,
    scan_control: ScanControl,
    scan_progress: Arc<Mutex<ScanProgress>>,
    active_scan_kind: Arc<Mutex<String>>,
    update_state: Arc<Mutex<Value>>,
    bg_stop: Arc<AtomicBool>,
    bg_wake: Arc<(Mutex<bool>, Condvar)>,
    bg_handle: Mutex<Option<JoinHandle<()>>>,
}

impl GuiController {
    pub fn new(backend: BackendBridge, host: Arc<dyn HostCallbacks>) -> Arc<Self> {
        let backend = Arc::new(backend);
        let initial_cfg = match backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => UueiPulseConfig::default(),
        };
        let bg_stop = Arc::new(AtomicBool::new(false));
        let bg_wake = Arc::new((Mutex::new(false), Condvar::new()));

        let bg_backend = Arc::clone(&backend);
        let stop_clone = Arc::clone(&bg_stop);
        let wake_clone = Arc::clone(&bg_wake);
        let bg_handle = std::thread::Builder::new()
            .name("uuei-gui-bg-tick".to_string())
            .spawn(move || {
                let (lock, cvar) = &*wake_clone;
                while !stop_clone.load(Ordering::Relaxed) {
                    bg_backend.background_tick();
                    if stop_clone.load(Ordering::Relaxed) {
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

        let ctrl = Arc::new(Self {
            backend,
            host,
            scan_control: ScanControl::new(initial_cfg.scan_intensity),
            scan_progress: Arc::new(Mutex::new(ScanProgress::default())),
            active_scan_kind: Arc::new(Mutex::new("idle".to_string())),
            update_state: Arc::new(Mutex::new(json!({ "state": "idle" }))),
            bg_stop,
            bg_wake,
            bg_handle: Mutex::new(bg_handle),
        });

        if initial_cfg.check_updates_on_startup {
            ctrl.spawn_update_check();
        }

        ctrl
    }

    pub fn backend(&self) -> &Arc<BackendBridge> {
        &self.backend
    }

    pub fn current_config(&self) -> UueiPulseConfig {
        match self.backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => UueiPulseConfig::default(),
        }
    }

    pub fn emit_event(&self, event: &str, payload: Value) {
        self.host.emit_event(event, payload);
    }

    pub fn shutdown(&self) {
        self.scan_control.request_cancel();
        self.bg_stop.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.bg_wake;
        if let Ok(mut guard) = lock.lock() {
            *guard = true;
            cvar.notify_all();
        }
        if let Ok(mut handle_slot) = self.bg_handle.lock() {
            if let Some(h) = handle_slot.take() {
                let _ = h.join();
            }
        }
        if self.current_config().governor.restore_on_exit {
            self.backend.restore_on_exit();
        }
    }

    pub fn handle_rpc(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "get_bootstrap" => self.rpc_get_bootstrap(),
            "refresh_telemetry" => self.rpc_refresh_telemetry(),
            "get_audit_logs" => {
                let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(120) as usize;
                match self.backend.dispatch(IpcCommand::RecentAuditLogs { limit }) {
                    IpcResult::AuditLogs(logs) => to_json(logs),
                    other => unexpected_ipc(other),
                }
            }
            "update_config" => {
                let cfg: UueiPulseConfig = parse_field(&params, "config")?;
                self.scan_control.set_intensity(cfg.scan_intensity);
                match self.backend.dispatch(IpcCommand::UpdateConfig(cfg)) {
                    IpcResult::Config(saved) => to_json(saved),
                    other => unexpected_ipc(other),
                }
            }
            "recover_fail_closed" => {
                let cfg: UueiPulseConfig = parse_field(&params, "config")?;
                match self
                    .backend
                    .dispatch(IpcCommand::RecoverFromFailClosed(cfg))
                {
                    IpcResult::Config(saved) => to_json(saved),
                    other => unexpected_ipc(other),
                }
            }
            "trim_memory" => {
                let mode: MemoryTrimMode = parse_field(&params, "mode")?;
                let dry_run = params
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                match self
                    .backend
                    .dispatch(IpcCommand::TrimMemory { mode, dry_run })
                {
                    IpcResult::MemoryTrim(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "trim_single_process" => {
                let identity: ProcessIdentity = parse_field(&params, "identity")?;
                let process_name: String = parse_field(&params, "process_name")?;
                match self.backend.dispatch(IpcCommand::TrimSingleProcess {
                    identity,
                    process_name,
                }) {
                    IpcResult::Execution(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "set_eco_qos_enabled" => {
                let enabled = params
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "Missing `enabled` boolean".to_string())?;
                match self.backend.dispatch(IpcCommand::SetEcoQoSEnabled(enabled)) {
                    IpcResult::Ack { message } => Ok(json!({ "message": message })),
                    other => unexpected_ipc(other),
                }
            }
            "restore_all_processes" => {
                match self.backend.dispatch(IpcCommand::RestoreAllProcesses) {
                    IpcResult::RestoredCount(restored) => Ok(json!({ "restored": restored })),
                    other => unexpected_ipc(other),
                }
            }
            "freeze_process" => {
                let identity: ProcessIdentity = parse_field(&params, "identity")?;
                let process_name: String = parse_field(&params, "process_name")?;
                let trim_after_suspend = params
                    .get("trim_after_suspend")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                match self.backend.dispatch(IpcCommand::FreezeProcess {
                    identity,
                    process_name,
                    trim_after_suspend,
                }) {
                    IpcResult::Ack { message } => Ok(json!({ "message": message })),
                    other => unexpected_ipc(other),
                }
            }
            "thaw_process" => {
                let identity: ProcessIdentity = parse_field(&params, "identity")?;
                let process_name: String = parse_field(&params, "process_name")?;
                match self.backend.dispatch(IpcCommand::ThawProcess {
                    identity,
                    process_name,
                }) {
                    IpcResult::Ack { message } => Ok(json!({ "message": message })),
                    other => unexpected_ipc(other),
                }
            }
            "reap_shadow_processes" => {
                let findings: Vec<ShadowProcessFinding> = parse_field(&params, "findings")?;
                let actions: Vec<PlanAction> = findings
                    .into_iter()
                    .map(|f| PlanAction::TerminateShadowProcess {
                        identity: f.identity,
                        process_name: f.process_name,
                        signature_id: f.signature_id,
                        graceful_first: true,
                        grace_wait_ms: 3000,
                    })
                    .collect();
                let plan = ExecutionPlan {
                    plan_id: format!("shadow-reap-{}", Utc::now().timestamp_millis()),
                    created_at: Utc::now(),
                    dry_run: false,
                    automated: false,
                    actions,
                };
                match self.backend.dispatch(IpcCommand::ExecutePlan(plan)) {
                    IpcResult::Execution(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "start_cleanup_scan" => {
                let intensity: ScanIntensity = parse_field(&params, "intensity")
                    .unwrap_or_else(|_| self.scan_control.intensity());
                self.spawn_cleanup_scan(intensity)?;
                Ok(json!({ "started": true }))
            }
            "execute_cleanup" => {
                let candidates: Vec<CleanupCandidate> = parse_field(&params, "candidates")?;
                let dry_run = params
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let permanent_override = params
                    .get("permanent_override")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let plan = build_cleanup_plan(&candidates, dry_run, false, permanent_override);
                match self.backend.dispatch(IpcCommand::ExecutePlan(plan)) {
                    IpcResult::Execution(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "run_storage_sense" => {
                let handler_id: String = parse_field(&params, "handler_id")?;
                let display_name: String = parse_field(&params, "display_name")?;
                let estimated_bytes = params
                    .get("estimated_bytes")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let plan = ExecutionPlan {
                    plan_id: format!("storage-sense-{}", Utc::now().timestamp_millis()),
                    created_at: Utc::now(),
                    dry_run: false,
                    automated: false,
                    actions: vec![PlanAction::RunStorageSenseHandler {
                        handler_id,
                        display_name,
                        estimated_bytes,
                    }],
                };
                match self.backend.dispatch(IpcCommand::ExecutePlan(plan)) {
                    IpcResult::Execution(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "start_treemap_scan" => {
                let root: String = parse_field(&params, "root")?;
                let intensity: ScanIntensity = parse_field(&params, "intensity")
                    .unwrap_or_else(|_| self.scan_control.intensity());
                self.spawn_treemap_scan(PathBuf::from(root), intensity)?;
                Ok(json!({ "started": true }))
            }
            "start_duplicate_scan" => {
                let root: String = parse_field(&params, "root")?;
                let min_bytes = params
                    .get("min_bytes")
                    .and_then(Value::as_u64)
                    .unwrap_or(10 * 1024 * 1024);
                let intensity: ScanIntensity = parse_field(&params, "intensity")
                    .unwrap_or_else(|_| self.scan_control.intensity());
                self.spawn_duplicate_scan(PathBuf::from(root), min_bytes, intensity)?;
                Ok(json!({ "started": true }))
            }
            "recycle_paths" => {
                let paths: Vec<String> = parse_field(&params, "paths")?;
                let rule_id = params
                    .get("rule_id")
                    .and_then(Value::as_str)
                    .unwrap_or("direct-recycle")
                    .to_string();
                let actions: Vec<PlanAction> = paths
                    .into_iter()
                    .map(|p| {
                        let pb = PathBuf::from(&p);
                        let est = std::fs::metadata(&pb).map(|m| m.len()).unwrap_or(0);
                        PlanAction::RecycleFile {
                            rule_id: rule_id.clone(),
                            path: pb,
                            estimated_bytes: est,
                            risk: RiskLevel::Review,
                        }
                    })
                    .collect();
                let plan = ExecutionPlan {
                    plan_id: format!("recycle-{}", Utc::now().timestamp_millis()),
                    created_at: Utc::now(),
                    dry_run: false,
                    automated: false,
                    actions,
                };
                match self.backend.dispatch(IpcCommand::ExecutePlan(plan)) {
                    IpcResult::Execution(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "find_file_locks" => {
                let path: String = parse_field(&params, "path")?;
                match self.backend.dispatch(IpcCommand::FindFileLocks {
                    path: PathBuf::from(path),
                }) {
                    IpcResult::FileLocks(locks) => to_json(locks),
                    other => unexpected_ipc(other),
                }
            }
            "vacuum_sqlite" => {
                let path: String = parse_field(&params, "path")?;
                let pb = PathBuf::from(&path);
                let est = std::fs::metadata(&pb).map(|m| m.len()).unwrap_or(0);
                let plan = ExecutionPlan {
                    plan_id: format!("sqlite-vacuum-{}", Utc::now().timestamp_millis()),
                    created_at: Utc::now(),
                    dry_run: false,
                    automated: false,
                    actions: vec![PlanAction::VacuumSqlite {
                        rule_id: "manual-sqlite-vacuum".to_string(),
                        path: pb,
                        estimated_bytes: est,
                    }],
                };
                match self.backend.dispatch(IpcCommand::ExecutePlan(plan)) {
                    IpcResult::Execution(rep) => to_json(rep),
                    other => unexpected_ipc(other),
                }
            }
            "scan_control" => {
                let action = params
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "Missing `action`".to_string())?;
                match action {
                    "pause" => self.scan_control.set_paused(true),
                    "resume" => self.scan_control.set_paused(false),
                    "cancel" => self.scan_control.request_cancel(),
                    "set_intensity" => {
                        let intensity: ScanIntensity = parse_field(&params, "intensity")?;
                        self.scan_control.set_intensity(intensity);
                    }
                    other => return Err(format!("Unknown scan_control action: {other}")),
                }
                Ok(json!({ "ok": true }))
            }
            "pick_folder" => {
                let title = params.get("title").and_then(Value::as_str);
                let path = self.host.pick_folder(title);
                Ok(json!({ "path": path }))
            }
            "check_updates" => {
                self.spawn_update_check();
                Ok(json!({ "started": true }))
            }
            "open_release_url" => {
                let url = params
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or(GITHUB_RELEASES_WEB_URL);
                uuei_sys::open_github_release_url(url).map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "relaunch_elevated" => {
                uuei_sys::relaunch_self_elevated().map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "window_action" => {
                let action = params.get("action").and_then(Value::as_str).unwrap_or("");
                self.host.window_action(action);
                Ok(json!({ "ok": true }))
            }
            other => Err(format!("Unknown RPC method: {other}")),
        }
    }

    fn rpc_get_bootstrap(&self) -> Result<Value, String> {
        let status = match self.backend.dispatch(IpcCommand::GetStatus) {
            IpcResult::Status(s) => s,
            other => return unexpected_ipc(other),
        };
        let config = match self.backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => UueiPulseConfig::default(),
        };
        let drives = match self.backend.dispatch(IpcCommand::ListLocalDrives) {
            IpcResult::Drives(d) => d,
            _ => Vec::new(),
        };
        let processes = match self.backend.dispatch(IpcCommand::ListProcesses) {
            IpcResult::Processes(p) => p,
            _ => Vec::new(),
        };
        let shadows = match self.backend.dispatch(IpcCommand::ScanShadowProcesses) {
            IpcResult::ShadowProcesses(s) => s,
            _ => Vec::new(),
        };
        let audit_logs = match self
            .backend
            .dispatch(IpcCommand::RecentAuditLogs { limit: 150 })
        {
            IpcResult::AuditLogs(a) => a,
            _ => Vec::new(),
        };
        let scan_progress = self
            .scan_progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or_default();
        let active_scan_kind = self
            .active_scan_kind
            .lock()
            .map(|k| k.clone())
            .unwrap_or_else(|_| "idle".to_string());
        let update_state = self
            .update_state
            .lock()
            .map(|u| u.clone())
            .unwrap_or_else(|_| json!({ "state": "idle" }));

        Ok(json!({
            "status": status,
            "config": config,
            "drives": drives,
            "processes": processes,
            "shadows": shadows,
            "audit_logs": audit_logs,
            "scan_progress": scan_progress,
            "active_scan_kind": active_scan_kind,
            "is_service_ipc": self.backend.is_service_ipc(),
            "is_elevated": uuei_sys::is_current_process_elevated(),
            "update_state": update_state,
        }))
    }

    fn rpc_refresh_telemetry(&self) -> Result<Value, String> {
        let status = match self.backend.dispatch(IpcCommand::GetStatus) {
            IpcResult::Status(s) => s,
            other => return unexpected_ipc(other),
        };
        let processes = match self.backend.dispatch(IpcCommand::ListProcesses) {
            IpcResult::Processes(p) => p,
            _ => Vec::new(),
        };
        let shadows = match self.backend.dispatch(IpcCommand::ScanShadowProcesses) {
            IpcResult::ShadowProcesses(s) => s,
            _ => Vec::new(),
        };
        let drives = match self.backend.dispatch(IpcCommand::ListLocalDrives) {
            IpcResult::Drives(d) => d,
            _ => Vec::new(),
        };
        Ok(json!({
            "status": status,
            "processes": processes,
            "shadows": shadows,
            "drives": drives,
        }))
    }

    fn claim_scan_slot(&self, kind: &str, intensity: ScanIntensity) -> Result<(), String> {
        let mut active = self
            .active_scan_kind
            .lock()
            .map_err(|_| "Scan state lock poisoned".to_string())?;
        if *active != "idle" {
            return Err("A scan is already running; pause or stop it first.".to_string());
        }
        *active = kind.to_string();
        self.scan_control.reset(intensity);
        if let Ok(mut p) = self.scan_progress.lock() {
            *p = ScanProgress {
                intensity,
                phase: kind.to_string(),
                ..ScanProgress::default()
            };
        }
        Ok(())
    }

    fn spawn_progress_emitter(
        self: &Arc<Self>,
        kind: &'static str,
        done: Arc<AtomicBool>,
    ) -> Option<JoinHandle<()>> {
        let ctrl = Arc::clone(self);
        std::thread::Builder::new()
            .name(format!("uuei-progress-{kind}"))
            .spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    if let Ok(p) = ctrl.scan_progress.lock() {
                        ctrl.emit_event(
                            "scan_progress",
                            json!({
                                "kind": kind,
                                "progress": p.clone(),
                            }),
                        );
                    }
                    std::thread::sleep(Duration::from_millis(160));
                }
            })
            .ok()
    }

    fn spawn_cleanup_scan(self: &Arc<Self>, intensity: ScanIntensity) -> Result<(), String> {
        self.claim_scan_slot("cleanup", intensity)?;
        let ctrl = Arc::clone(self);
        let done = Arc::new(AtomicBool::new(false));
        let emitter = self.spawn_progress_emitter("cleanup", Arc::clone(&done));

        std::thread::Builder::new()
            .name("uuei-scan-cleanup".to_string())
            .spawn(move || {
                let candidates = match ctrl
                    .backend
                    .scan_cleanup_with_control(&ctrl.scan_progress, &ctrl.scan_control)
                {
                    IpcResult::CleanupCandidates(c) => c,
                    _ => Vec::new(),
                };
                let wsl_vhdx = if ctrl.scan_control.is_cancelled() {
                    Vec::new()
                } else {
                    match ctrl.backend.dispatch(IpcCommand::ScanWslVhdx) {
                        IpcResult::WslVhdx(v) => v,
                        _ => Vec::new(),
                    }
                };
                let storage_sense = if ctrl.scan_control.is_cancelled() {
                    Vec::new()
                } else {
                    match ctrl.backend.dispatch(IpcCommand::ListStorageSense) {
                        IpcResult::StorageSense(v) => v,
                        _ => Vec::new(),
                    }
                };
                done.store(true, Ordering::Relaxed);
                if let Some(h) = emitter {
                    let _ = h.join();
                }
                if let Ok(mut active) = ctrl.active_scan_kind.lock() {
                    *active = "idle".to_string();
                }
                ctrl.emit_event(
                    "cleanup_scanned",
                    json!({
                        "candidates": candidates,
                        "wsl_vhdx": wsl_vhdx,
                        "storage_sense": storage_sense,
                        "cancelled": ctrl.scan_control.is_cancelled(),
                    }),
                );
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn spawn_treemap_scan(
        self: &Arc<Self>,
        root: PathBuf,
        intensity: ScanIntensity,
    ) -> Result<(), String> {
        self.claim_scan_slot("treemap", intensity)?;
        let ctrl = Arc::clone(self);
        let done = Arc::new(AtomicBool::new(false));
        let emitter = self.spawn_progress_emitter("treemap", Arc::clone(&done));

        std::thread::Builder::new()
            .name("uuei-scan-treemap".to_string())
            .spawn(move || {
                let res = ctrl.backend.scan_treemap_with_control(
                    &root,
                    &ctrl.scan_progress,
                    &ctrl.scan_control,
                );
                done.store(true, Ordering::Relaxed);
                if let Some(h) = emitter {
                    let _ = h.join();
                }
                if let Ok(mut active) = ctrl.active_scan_kind.lock() {
                    *active = "idle".to_string();
                }
                if let IpcResult::DiskTreemap(tree) = res {
                    ctrl.emit_event(
                        "treemap_scanned",
                        json!({
                            "tree": tree,
                            "cancelled": ctrl.scan_control.is_cancelled(),
                        }),
                    );
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn spawn_duplicate_scan(
        self: &Arc<Self>,
        root: PathBuf,
        min_bytes: u64,
        intensity: ScanIntensity,
    ) -> Result<(), String> {
        self.claim_scan_slot("dedup", intensity)?;
        let ctrl = Arc::clone(self);
        let done = Arc::new(AtomicBool::new(false));
        let emitter = self.spawn_progress_emitter("dedup", Arc::clone(&done));

        std::thread::Builder::new()
            .name("uuei-scan-dedup".to_string())
            .spawn(move || {
                let groups = match ctrl.backend.find_duplicates_with_control(
                    &root,
                    min_bytes,
                    &ctrl.scan_progress,
                    &ctrl.scan_control,
                ) {
                    IpcResult::Duplicates(g) => g,
                    _ => Vec::new(),
                };
                done.store(true, Ordering::Relaxed);
                if let Some(h) = emitter {
                    let _ = h.join();
                }
                if let Ok(mut active) = ctrl.active_scan_kind.lock() {
                    *active = "idle".to_string();
                }
                ctrl.emit_event(
                    "duplicates_found",
                    json!({
                        "groups": groups,
                        "cancelled": ctrl.scan_control.is_cancelled(),
                    }),
                );
            })
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn spawn_update_check(self: &Arc<Self>) {
        let checking = json!({ "state": "checking" });
        if let Ok(mut u) = self.update_state.lock() {
            *u = checking.clone();
        }
        self.emit_event("update_state", checking);

        let ctrl = Arc::clone(self);
        let current_ver = env!("CARGO_PKG_VERSION").to_string();
        let _ = std::thread::Builder::new()
            .name("uuei-update-check".to_string())
            .spawn(move || {
                let next_val = match uuei_sys::check_github_latest_release(&current_ver) {
                    Ok(info) if info.is_newer => json!({
                        "state": "available",
                        "release": ReleaseInfoDto::from(info),
                    }),
                    Ok(_) => json!({
                        "state": "up_to_date",
                        "current_version": current_ver,
                    }),
                    Err(e) => json!({
                        "state": "error",
                        "message": e.to_string(),
                    }),
                };
                if let Ok(mut u) = ctrl.update_state.lock() {
                    *u = next_val.clone();
                }
                ctrl.emit_event("update_state", next_val);
            });
    }
}

fn parse_field<T: for<'de> Deserialize<'de>>(params: &Value, key: &str) -> Result<T, String> {
    let val = params
        .get(key)
        .ok_or_else(|| format!("Missing parameter `{key}`"))?;
    serde_json::from_value(val.clone()).map_err(|e| format!("Invalid parameter `{key}`: {e}"))
}

fn to_json<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn unexpected_ipc(res: IpcResult) -> Result<Value, String> {
    match res {
        IpcResult::Error { code, message } => Err(format!("[{code}] {message}")),
        other => Err(format!("Unexpected IPC response: {other:?}")),
    }
}
