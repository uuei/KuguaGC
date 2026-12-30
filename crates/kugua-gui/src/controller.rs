//! Unified zero-`unsafe` Rust GUI controller and JSON-RPC dispatcher powering both:
//! - Windows WebView2 (`tao` + `wry` custom protocol IPC)
//! - Non-Windows local verification HTTP preview server (`/api/rpc` + `/api/events`).
//!
//! Architecture & UX guarantees preserved from v1.1.0 + enhanced for v2.0.0:
//! - Prefers privileged Named Pipe IPC (`KuguaGCService`) when running, routing interactive
//!   user-profile disk scans/cleanups through `InteractiveDiskExecutor`, else Portable Mode.
//! - Dedicated Condvar-paced 3s background thread keeps EcoQoS/Auto-Trim & UI context heartbeats
//!   alive even when the window is minimized to the system tray.
//! - All 3 scanners (Space Cleaner, Disk Map Treemap, BLAKE3 Duplicates) share `ScanControl`
//!   (Quiet/Balanced/Turbo intensity + Pause/Resume + Instant Cancel) and stream live
//!   `ScanProgress` events every 160ms!

use chrono::Utc;
use kugua_domain::config::{AppPaths, KuguaGcConfig, UiPreferences};
use kugua_domain::disk::{
    build_cleanup_plan, CachedTreemapSnapshot, ScanControl, ScanProgress, TreemapCacheStore,
};
use kugua_domain::types::{
    normalize_proc_path, CleanupCandidate, ExecutionPlan, MemoryTrimMode, PlanAction,
    ProcessIdentity, RiskLevel, ScanIntensity, ShadowProcessFinding,
};
use kugua_domain::update::{
    parse_sha256_file, verify_file_sha256, ReleaseInfo, SelectedUpdateAsset, UpdatePackageKind,
    GITHUB_RELEASES_WEB_URL, MAX_SHA256_FILE_BYTES, MAX_UPDATE_PACKAGE_BYTES,
};
use kugua_ipc::{IpcClient, IpcCommand, IpcResult};
use kugua_service::{merge_audit_logs, GovernorRuntime, InteractiveDiskExecutor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Platform callbacks implemented by either Windows WebView2 host or Linux preview host.
pub trait HostCallbacks: Send + Sync {
    fn emit_event(&self, event: &str, payload: Value);
    fn pick_folder(&self, title: Option<&str>) -> Option<String>;
    fn window_action(&self, action: &str);
}

/// Backend bridge: prefers privileged Named Pipe IPC (`KuguaGCService`) when reachable,
/// otherwise executes directly inside the local Portable Mode `GovernorRuntime`.
pub enum BackendBridge {
    ServiceIpc {
        client: IpcClient,
        local_disk: Box<InteractiveDiskExecutor>,
        ui_prefs_path: PathBuf,
        treemap_cache_path: PathBuf,
    },
    PortableLocal {
        runtime: Arc<GovernorRuntime>,
        ui_prefs_path: PathBuf,
        treemap_cache_path: PathBuf,
    },
}

impl BackendBridge {
    pub fn connect_or_portable(paths: AppPaths) -> Self {
        let hal = kugua_sys::default_system_hal();
        let ui_prefs_path = paths.ui_prefs_file();
        let treemap_cache_path = paths.treemap_cache_file();
        let client = IpcClient::default_pipe();
        if matches!(client.send(IpcCommand::Ping), Ok(IpcResult::Pong { .. })) {
            tracing::info!("Connected to privileged KuguaGCService via Named Pipe IPC.");
            let local_disk = Box::new(InteractiveDiskExecutor::new(hal, &paths));
            return Self::ServiceIpc {
                client,
                local_disk,
                ui_prefs_path,
                treemap_cache_path,
            };
        }
        let runtime = Arc::new(GovernorRuntime::new(hal, paths, false));
        Self::PortableLocal {
            runtime,
            ui_prefs_path,
            treemap_cache_path,
        }
    }

    pub fn is_service_ipc(&self) -> bool {
        matches!(self, Self::ServiceIpc { .. })
    }

    pub fn ui_prefs_path(&self) -> &std::path::Path {
        match self {
            Self::ServiceIpc { ui_prefs_path, .. } | Self::PortableLocal { ui_prefs_path, .. } => {
                ui_prefs_path
            }
        }
    }

    pub fn treemap_cache_path(&self) -> &std::path::Path {
        match self {
            Self::ServiceIpc {
                treemap_cache_path, ..
            }
            | Self::PortableLocal {
                treemap_cache_path, ..
            } => treemap_cache_path,
        }
    }

    pub fn scan_cleanup_with_control(
        &self,
        progress: &Arc<Mutex<ScanProgress>>,
        control: &ScanControl,
    ) -> IpcResult {
        match self {
            Self::ServiceIpc {
                client, local_disk, ..
            } => {
                let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                local_disk.scan_cleanup_with_control(&wl, Some(progress), control)
            }
            Self::PortableLocal { runtime, .. } => {
                runtime.scan_cleanup_with_control(Some(progress), control)
            }
        }
    }

    pub fn scan_treemap_with_control_detailed(
        &self,
        root: &std::path::Path,
        progress: &Arc<Mutex<ScanProgress>>,
        control: &ScanControl,
    ) -> (IpcResult, &'static str) {
        match self {
            Self::ServiceIpc { local_disk, .. } => {
                local_disk.scan_treemap_with_control_detailed(root, Some(progress), control)
            }
            Self::PortableLocal { runtime, .. } => {
                runtime.scan_treemap_with_control_detailed(root, Some(progress), control)
            }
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
            Self::PortableLocal { runtime, .. } => {
                runtime.find_duplicates_with_control(root, min_bytes, Some(progress), control)
            }
        }
    }

    pub fn dispatch(&self, cmd: IpcCommand) -> IpcResult {
        match self {
            Self::ServiceIpc {
                client, local_disk, ..
            } => match cmd {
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
            Self::PortableLocal { runtime, .. } => runtime.handle_command(cmd),
        }
    }

    pub fn background_tick(&self) {
        match self {
            Self::PortableLocal { runtime, .. } => runtime.background_tick(),
            Self::ServiceIpc { client, .. } => {
                let (foreground_pid, visible_pids) = kugua_sys::query_desktop_ui_context();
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
            Self::PortableLocal { runtime, .. } => {
                let _ = runtime.shutdown_and_restore();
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
    asset_name: Option<String>,
    asset_size_bytes: u64,
    package_kind: Option<UpdatePackageKind>,
    can_auto_install: bool,
}

impl ReleaseInfoDto {
    fn from_release(r: &ReleaseInfo, asset: Option<&SelectedUpdateAsset>) -> Self {
        Self {
            tag_name: r.tag_name.clone(),
            version: r.version.clone(),
            html_url: r.html_url.clone(),
            published_at: r.published_at.clone(),
            notes_summary: r.body_summary.clone(),
            is_newer: r.is_newer,
            asset_name: asset.map(|a| a.asset_name.clone()),
            asset_size_bytes: asset.map_or(0, |a| a.size_bytes),
            package_kind: asset.map(|a| a.kind),
            can_auto_install: asset.is_some_and(|a| a.sha256_url.is_some()),
        }
    }
}

type CachedRelease = Option<(ReleaseInfo, Option<SelectedUpdateAsset>)>;

pub struct GuiController {
    backend: Arc<BackendBridge>,
    host: Arc<dyn HostCallbacks>,
    scan_control: ScanControl,
    scan_progress: Arc<Mutex<ScanProgress>>,
    active_scan_kind: Arc<Mutex<String>>,
    update_state: Arc<Mutex<Value>>,
    latest_release: Arc<Mutex<CachedRelease>>,
    update_busy: Arc<AtomicBool>,
    update_cancel: Arc<AtomicBool>,
    bg_stop: Arc<AtomicBool>,
    bg_wake: Arc<(Mutex<bool>, Condvar)>,
    bg_handle: Mutex<Option<JoinHandle<()>>>,
    last_cleanup_candidates: Mutex<std::collections::HashMap<String, CleanupCandidate>>,
    treemap_cache: Mutex<TreemapCacheStore>,
}

impl GuiController {
    pub fn new(backend: BackendBridge, host: Arc<dyn HostCallbacks>) -> Arc<Self> {
        let backend = Arc::new(backend);
        let mut initial_cfg = match backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => KuguaGcConfig::default(),
        };
        if let Some(prefs) = UiPreferences::load_optional(backend.ui_prefs_path()) {
            prefs.apply_to(&mut initial_cfg);
        }
        let initial_treemap_cache = TreemapCacheStore::load_optional(backend.treemap_cache_path());
        let bg_stop = Arc::new(AtomicBool::new(false));
        let bg_wake = Arc::new((Mutex::new(false), Condvar::new()));

        let bg_backend = Arc::clone(&backend);
        let stop_clone = Arc::clone(&bg_stop);
        let wake_clone = Arc::clone(&bg_wake);
        let bg_handle = std::thread::Builder::new()
            .name("kugua-gui-bg-tick".to_string())
            .spawn(move || {
                let (lock, cvar) = &*wake_clone;
                while !stop_clone.load(Ordering::Relaxed) {
                    let tick_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        bg_backend.background_tick();
                    }));
                    if tick_res.is_err() {
                        tracing::error!("Recovered from panic in kugua-gui-bg-tick");
                    }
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
            latest_release: Arc::new(Mutex::new(None)),
            update_busy: Arc::new(AtomicBool::new(false)),
            update_cancel: Arc::new(AtomicBool::new(false)),
            bg_stop,
            bg_wake,
            bg_handle: Mutex::new(bg_handle),
            last_cleanup_candidates: Mutex::new(std::collections::HashMap::new()),
            treemap_cache: Mutex::new(initial_treemap_cache),
        });

        ctrl.spawn_stale_update_staging_cleanup();

        if initial_cfg.check_updates_on_startup {
            // Defer background update check briefly so window creation and WebView2 boot
            // complete first without contending with network/proxy probing.
            ctrl.spawn_update_check_with_delay(
                initial_cfg.auto_install_updates,
                Duration::from_secs(2),
            );
        }

        ctrl
    }

    fn spawn_stale_update_staging_cleanup(self: &Arc<Self>) {
        let ctrl = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("kugua-update-cleanup".to_string())
            .spawn(move || {
                let (lock, cvar) = &*ctrl.bg_wake;
                if let Ok(guard) = lock.lock() {
                    if !*guard && !ctrl.bg_stop.load(Ordering::Relaxed) {
                        let _ = cvar.wait_timeout(guard, Duration::from_secs(6));
                    }
                }
                if ctrl.bg_stop.load(Ordering::Relaxed) || ctrl.update_busy.load(Ordering::Relaxed)
                {
                    return;
                }
                let staging_root = std::env::temp_dir().join("KuguaGC-Update");
                if let Ok(meta) = std::fs::symlink_metadata(&staging_root) {
                    if meta.is_dir() && !meta.file_type().is_symlink() {
                        let _ = std::fs::remove_dir_all(&staging_root);
                    }
                }
            });
    }

    pub fn backend(&self) -> &Arc<BackendBridge> {
        &self.backend
    }

    pub fn current_config(&self) -> KuguaGcConfig {
        let mut cfg = match self.backend.dispatch(IpcCommand::GetConfig) {
            IpcResult::Config(c) => c,
            _ => KuguaGcConfig::default(),
        };
        if let Some(prefs) = UiPreferences::load_optional(self.backend.ui_prefs_path()) {
            prefs.apply_to(&mut cfg);
        }
        cfg
    }

    pub fn emit_event(&self, event: &str, payload: Value) {
        self.host.emit_event(event, payload);
    }

    pub fn shutdown(&self) {
        self.scan_control.request_cancel();
        self.update_cancel.store(true, Ordering::Relaxed);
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

    /// Bounded shutdown guaranteed to return within `timeout` so right-clicking the Windows tray
    /// icon to exit can NEVER hang or leave a zombie `KuguaGC.exe` process behind.
    pub fn shutdown_bounded(self: &Arc<Self>, timeout: Duration) {
        self.scan_control.request_cancel();
        self.update_cancel.store(true, Ordering::Relaxed);
        self.bg_stop.store(true, Ordering::Relaxed);
        let (lock, cvar) = &*self.bg_wake;
        if let Ok(mut guard) = lock.lock() {
            *guard = true;
            cvar.notify_all();
        }

        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let done_clone = Arc::clone(&done);
        let ctrl = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("kugua-shutdown".to_string())
            .spawn(move || {
                ctrl.shutdown();
                let (dlock, dcvar) = &*done_clone;
                if let Ok(mut finished) = dlock.lock() {
                    *finished = true;
                    dcvar.notify_all();
                }
            });

        let (dlock, dcvar) = &*done;
        if let Ok(guard) = dlock.lock() {
            if !*guard {
                let _ = dcvar.wait_timeout(guard, timeout);
            }
        };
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
                let cfg: KuguaGcConfig = parse_field(&params, "config")?;
                cfg.validate().map_err(|e| e.to_string())?;
                self.scan_control.set_intensity(cfg.scan_intensity);

                let prev = self.current_config();
                let prefs = UiPreferences::from_config(&cfg);
                let _ = prefs.save_atomic(self.backend.ui_prefs_path());

                let privileged_changed = cfg.differs_in_privileged_policy(&prev);
                if !privileged_changed
                    && self.backend.is_service_ipc()
                    && !kugua_sys::is_current_process_elevated()
                {
                    return to_json(cfg);
                }

                match self.backend.dispatch(IpcCommand::UpdateConfig(cfg.clone())) {
                    IpcResult::Config(mut saved) => {
                        prefs.apply_to(&mut saved);
                        to_json(saved)
                    }
                    IpcResult::Error { ref code, .. }
                        if code == "ELEVATION_REQUIRED" && !privileged_changed =>
                    {
                        to_json(cfg)
                    }
                    other => unexpected_ipc(other),
                }
            }
            "recover_fail_closed" => {
                let cfg: KuguaGcConfig = parse_field(&params, "config")?;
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
                let mut identity: ProcessIdentity = parse_field(&params, "identity")?;
                let process_name: String = parse_field(&params, "process_name")?;
                identity.normalized_image_path =
                    normalize_proc_path(&identity.normalized_image_path, &process_name);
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
                let mut identity: ProcessIdentity = parse_field(&params, "identity")?;
                let process_name: String = parse_field(&params, "process_name")?;
                identity.normalized_image_path =
                    normalize_proc_path(&identity.normalized_image_path, &process_name);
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
                let mut identity: ProcessIdentity = parse_field(&params, "identity")?;
                let process_name: String = parse_field(&params, "process_name")?;
                identity.normalized_image_path =
                    normalize_proc_path(&identity.normalized_image_path, &process_name);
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
                    .map(|mut f| {
                        f.identity.normalized_image_path =
                            normalize_proc_path(&f.identity.normalized_image_path, &f.process_name);
                        PlanAction::TerminateShadowProcess {
                            identity: f.identity,
                            process_name: f.process_name,
                            signature_id: f.signature_id,
                            graceful_first: true,
                            grace_wait_ms: 3000,
                        }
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
                let mut candidates: Vec<CleanupCandidate> = parse_field(&params, "candidates")?;
                if let Ok(cache) = self.last_cleanup_candidates.lock() {
                    for cand in &mut candidates {
                        if cand.matched_files.is_empty() {
                            if let Some(full) = cache.get(&cand.id) {
                                cand.matched_files = full.matched_files.clone();
                            }
                        }
                    }
                }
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
                    IpcResult::Execution(rep) => {
                        if rep.succeeded > 0 {
                            let deleted: Vec<PathBuf> = rep
                                .results
                                .iter()
                                .filter(|r| r.success)
                                .map(|r| PathBuf::from(&r.target))
                                .collect();
                            let updated_snapshots =
                                self.treemap_cache.lock().ok().and_then(|mut cache| {
                                    if cache.prune_deleted_paths(&deleted) {
                                        let _ =
                                            cache.save_atomic(self.backend.treemap_cache_path());
                                        Some(cache.entries.clone())
                                    } else {
                                        None
                                    }
                                });
                            if let Some(snapshots) = updated_snapshots {
                                self.emit_event(
                                    "treemap_cache_updated",
                                    json!({ "snapshots": snapshots }),
                                );
                            }
                        }
                        to_json(rep)
                    }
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
                self.spawn_update_check(false);
                Ok(json!({ "started": true }))
            }
            "download_and_install_update" => {
                self.spawn_download_and_install_update()?;
                Ok(json!({ "started": true }))
            }
            "cancel_update_download" => {
                self.update_cancel.store(true, Ordering::Relaxed);
                Ok(json!({ "ok": true }))
            }
            "open_release_url" => {
                let url = params
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or(GITHUB_RELEASES_WEB_URL);
                kugua_sys::open_github_release_url(url).map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true }))
            }
            "relaunch_elevated" => {
                kugua_sys::relaunch_self_elevated().map_err(|e| e.to_string())?;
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
        let config = self.current_config();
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
        let (treemap_snapshot, treemap_snapshots) = self
            .treemap_cache
            .lock()
            .map(|c| (c.latest().cloned(), c.entries.clone()))
            .unwrap_or_else(|_| (None, Vec::new()));
        let is_elevated = kugua_sys::is_current_process_elevated();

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
            "is_elevated": is_elevated,
            "mft_available": is_elevated,
            "treemap_snapshot": treemap_snapshot,
            "treemap_snapshots": treemap_snapshots,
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
            .name(format!("kugua-progress-{kind}"))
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
            .name("kugua-scan-cleanup".to_string())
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
                if let Ok(mut cache) = ctrl.last_cleanup_candidates.lock() {
                    cache.clear();
                    for c in &candidates {
                        cache.insert(c.id.clone(), c.clone());
                    }
                }
                let ui_candidates: Vec<Value> = candidates
                    .iter()
                    .map(|c| {
                        let count = c.matched_files.len();
                        let mut compact = c.clone();
                        if count > 20 {
                            compact.matched_files.clear();
                        }
                        let mut val = serde_json::to_value(&compact).unwrap_or(Value::Null);
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert(
                                "matched_file_count".to_string(),
                                Value::from(if count > 0 { count } else { 1 }),
                            );
                        }
                        val
                    })
                    .collect();
                ctrl.emit_event(
                    "cleanup_scanned",
                    json!({
                        "candidates": ui_candidates,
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
            .name("kugua-scan-treemap".to_string())
            .spawn(move || {
                let started = Instant::now();
                let (res, engine) = ctrl.backend.scan_treemap_with_control_detailed(
                    &root,
                    &ctrl.scan_progress,
                    &ctrl.scan_control,
                );
                let elapsed_ms = started.elapsed().as_millis() as u64;
                done.store(true, Ordering::Relaxed);
                if let Some(h) = emitter {
                    let _ = h.join();
                }
                if let Ok(mut active) = ctrl.active_scan_kind.lock() {
                    *active = "idle".to_string();
                }
                if let IpcResult::DiskTreemap(tree) = res {
                    let cancelled = ctrl.scan_control.is_cancelled();
                    let snapshot = CachedTreemapSnapshot {
                        root: root.to_string_lossy().into_owned(),
                        scanned_at: Utc::now(),
                        elapsed_ms,
                        engine: engine.to_string(),
                        cancelled,
                        tree: tree.clone(),
                    };
                    let snapshots = if !cancelled || tree.file_count > 0 || tree.size_bytes > 0 {
                        if let Ok(mut cache) = ctrl.treemap_cache.lock() {
                            cache.upsert(snapshot.clone());
                            if let Err(err) = cache.save_atomic(ctrl.backend.treemap_cache_path()) {
                                tracing::warn!("Failed to persist treemap cache: {err}");
                            }
                            cache.entries.clone()
                        } else {
                            vec![snapshot.clone()]
                        }
                    } else {
                        ctrl.treemap_cache
                            .lock()
                            .map(|c| c.entries.clone())
                            .unwrap_or_default()
                    };
                    ctrl.emit_event(
                        "treemap_scanned",
                        json!({
                            "tree": tree,
                            "cancelled": cancelled,
                            "snapshot": snapshot,
                            "snapshots": snapshots,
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
            .name("kugua-scan-dedup".to_string())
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

    fn set_update_state(&self, val: Value) {
        if let Ok(mut u) = self.update_state.lock() {
            *u = val.clone();
        }
        self.emit_event("update_state", val);
    }

    fn is_portable_runtime(&self) -> bool {
        kugua_sys::detect_prefer_portable_update(self.current_config().portable_mode)
    }

    pub fn spawn_update_check(self: &Arc<Self>, auto_install_if_newer: bool) {
        self.spawn_update_check_with_delay(auto_install_if_newer, Duration::ZERO);
    }

    pub fn spawn_update_check_with_delay(
        self: &Arc<Self>,
        auto_install_if_newer: bool,
        initial_delay: Duration,
    ) {
        if self.update_busy.load(Ordering::Relaxed) {
            return;
        }
        if initial_delay.is_zero() {
            self.set_update_state(json!({ "state": "checking" }));
        }

        let ctrl = Arc::clone(self);
        let current_ver = env!("CARGO_PKG_VERSION").to_string();
        let prefer_portable = self.is_portable_runtime();
        let _ = std::thread::Builder::new()
            .name("kugua-update-check".to_string())
            .spawn(move || {
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    if !initial_delay.is_zero() {
                        let (lock, cvar) = &*ctrl.bg_wake;
                        if let Ok(guard) = lock.lock() {
                            if !*guard && !ctrl.bg_stop.load(Ordering::Relaxed) {
                                let _ = cvar.wait_timeout(guard, initial_delay);
                            }
                        }
                        if ctrl.bg_stop.load(Ordering::Relaxed)
                            || ctrl.update_busy.load(Ordering::Relaxed)
                        {
                            return;
                        }
                        ctrl.set_update_state(json!({ "state": "checking" }));
                    }

                    match kugua_sys::check_github_latest_release(&current_ver) {
                        Ok(info) if info.is_newer => {
                            let selected = info.select_asset(prefer_portable);
                            let dto = ReleaseInfoDto::from_release(&info, selected.as_ref());
                            let can_auto = dto.can_auto_install;
                            if let Ok(mut slot) = ctrl.latest_release.lock() {
                                *slot = Some((info, selected));
                            }
                            ctrl.set_update_state(json!({
                                "state": "available",
                                "release": dto,
                            }));
                            if auto_install_if_newer && can_auto {
                                let _ = ctrl.spawn_download_and_install_update();
                            }
                        }
                        Ok(_) => {
                            ctrl.set_update_state(json!({
                                "state": "up_to_date",
                                "current_version": current_ver,
                            }));
                        }
                        Err(e) => {
                            ctrl.set_update_state(json!({
                                "state": "error",
                                "message": e.to_string(),
                            }));
                        }
                    }
                }));
                if res.is_err() {
                    tracing::error!("Recovered from panic in kugua-update-check");
                }
            });
    }

    pub fn spawn_download_and_install_update(self: &Arc<Self>) -> Result<(), String> {
        let (release, asset) = {
            let slot = self
                .latest_release
                .lock()
                .map_err(|_| "Update state lock poisoned".to_string())?;
            let Some((rel, maybe_asset)) = slot.as_ref() else {
                return Err("请先检查更新以获取最新版本信息".to_string());
            };
            let Some(asset) = maybe_asset.clone() else {
                return Err("该版本未附带可自动安装的 Windows 安装包".to_string());
            };
            (rel.clone(), asset)
        };
        let Some(sha256_url) = asset.sha256_url.clone() else {
            return Err("安全拦截：该版本缺少 SHA-256 校验文件，拒绝自动安装".to_string());
        };

        if self.update_busy.swap(true, Ordering::SeqCst) {
            return Err("更新下载正在进行中".to_string());
        }
        self.update_cancel.store(false, Ordering::Relaxed);

        let ctrl = Arc::clone(self);
        let current_ver = env!("CARGO_PKG_VERSION").to_string();
        std::thread::Builder::new()
            .name("kugua-update-install".to_string())
            .spawn(move || {
                struct BusyGuard(Arc<AtomicBool>);
                impl Drop for BusyGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::SeqCst);
                    }
                }
                let _busy = BusyGuard(Arc::clone(&ctrl.update_busy));

                let ua = format!("KuguaGC/{current_ver}");
                let safe_tag: String = release
                    .tag_name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                let staging_dir = std::env::temp_dir().join("KuguaGC-Update").join(safe_tag);
                let dest_path = staging_dir.join(&asset.asset_name);

                ctrl.set_update_state(json!({
                    "state": "downloading",
                    "tag_name": release.tag_name,
                    "asset_name": asset.asset_name,
                    "downloaded_bytes": 0,
                    "total_bytes": asset.size_bytes,
                    "percent": 0,
                    "speed_bps": 0,
                }));

                // 1. Fetch companion .sha256 checksum first
                let expected_sha = match kugua_sys::download_update_text(
                    &sha256_url,
                    &ua,
                    MAX_SHA256_FILE_BYTES,
                )
                .and_then(|txt| {
                    parse_sha256_file(&txt)
                        .ok_or_else(|| anyhow::anyhow!("SHA-256 校验文件格式异常"))
                }) {
                    Ok(h) => h,
                    Err(e) => {
                        ctrl.set_update_state(json!({
                            "state": "error",
                            "message": format!("获取 SHA-256 校验值失败：{e}"),
                        }));
                        return;
                    }
                };

                // 2. Stream-download package with real-time progress & instant cancel
                let started = Instant::now();
                let dl_res = kugua_sys::download_update_file(
                    &asset.download_url,
                    &dest_path,
                    &ua,
                    MAX_UPDATE_PACKAGE_BYTES,
                    &ctrl.update_cancel,
                    &mut |downloaded, total| {
                        let effective_total = if total > 0 { total } else { asset.size_bytes };
                        let pct = downloaded
                            .saturating_mul(100)
                            .checked_div(effective_total)
                            .unwrap_or(0)
                            .min(100);
                        let secs = started.elapsed().as_secs_f64().max(0.1);
                        let speed_bps = (downloaded as f64 / secs) as u64;
                        ctrl.set_update_state(json!({
                            "state": "downloading",
                            "tag_name": release.tag_name,
                            "asset_name": asset.asset_name,
                            "downloaded_bytes": downloaded,
                            "total_bytes": effective_total,
                            "percent": pct,
                            "speed_bps": speed_bps,
                        }));
                    },
                );

                if ctrl.update_cancel.load(Ordering::Relaxed) {
                    let _ = std::fs::remove_file(&dest_path);
                    let dto = ReleaseInfoDto::from_release(&release, Some(&asset));
                    ctrl.set_update_state(json!({
                        "state": "available",
                        "release": dto,
                    }));
                    return;
                }

                if let Err(e) = dl_res {
                    ctrl.set_update_state(json!({
                        "state": "error",
                        "message": format!("下载更新包失败：{e}"),
                    }));
                    return;
                }

                // 3. Strict byte-for-byte SHA-256 verification before execution!
                ctrl.set_update_state(json!({
                    "state": "verifying",
                    "tag_name": release.tag_name,
                    "asset_name": asset.asset_name,
                }));
                if let Err(e) = verify_file_sha256(&dest_path, &expected_sha) {
                    let _ = std::fs::remove_file(&dest_path);
                    ctrl.set_update_state(json!({
                        "state": "error",
                        "message": format!("安全拦截：SHA-256 校验未通过，已自动丢弃下载文件（{e}）"),
                    }));
                    return;
                }

                // 4. Launch silent NSIS upgrade or Portable hot-swap, then cleanly exit & restore!
                ctrl.set_update_state(json!({
                    "state": "installing",
                    "tag_name": release.tag_name,
                    "asset_name": asset.asset_name,
                    "package_kind": asset.kind,
                }));
                if let Err(e) = kugua_sys::apply_verified_update(&dest_path, asset.kind) {
                    ctrl.set_update_state(json!({
                        "state": "error",
                        "message": format!("启动自动安装失败：{e}"),
                    }));
                    return;
                }

                std::thread::sleep(Duration::from_millis(450));
                ctrl.host.window_action("exit_and_restore");
            })
            .map_err(|e| e.to_string())?;
        Ok(())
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
