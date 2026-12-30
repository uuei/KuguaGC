#![forbid(unsafe_code)]
//! `kugua-service`: Privileged Windows Service (`KuguaGCService`) & Portable Mode runtime.
//! Zero `unsafe` code — all OS calls go through `kugua-sys` and all policy decisions go through `kugua-domain`.
//!
//! Security & Concurrency Architecture:
//! - Lock discipline invariant: `self.state` and `self.eco_tracker` are NEVER acquired simultaneously.
//! - Service Mode verifies `%ProgramData%\KuguaGC` DACL/ownership before reading config (Fail-Closed).
//! - Service Mode enforces `PeerCredentials::is_elevated_admin` on EVERY privileged/mutating IPC command,
//!   redacts elevated cmdlines for unprivileged telemetry readers, and blocks self-freeze/kill of `peer.pid`.
//! - Session 0 UI heartbeat expiry automatically restores managed EcoQoS processes (never stranding apps at IDLE).
//! - Crash recovery journal (`suspended_recovery.json`) auto-resumes stranded frozen processes after aborts.
//! - Bounded concurrent IPC worker pool (8 max concurrent connections) prevents long disk scans from
//!   blocking `GetStatus` or `ReportUiContext`, and all workers join cleanly before final restore.

use chrono::Utc;
use kugua_domain::audit::{AuditJournal, AuditRecord};
use kugua_domain::config::{AppPaths, KuguaGcConfig, WhitelistState};
use kugua_domain::disk::{
    execute_validated_plan_with_tracker, find_duplicate_files, find_duplicate_files_with_control,
    scan_cleanup_candidates_with_control, scan_cleanup_candidates_with_progress,
    scan_directory_treemap_fallback, scan_directory_treemap_with_control, scan_wsl_vhdx,
    ScanControl, ScanProgress,
};
use kugua_domain::governor::EcoQoSTracker;
use kugua_domain::lineage::{scan_shadow_processes, ProcessLineageGraph};
use kugua_domain::memory::{MemorySlimmer, TrimRequest};
use kugua_domain::rules::{collect_process_env_upper, load_winapp2_rules, RulePack, Winapp2Entry};
use kugua_domain::safety::SafetyValidator;
use kugua_domain::types::{
    ExecutionPlan, MemoryTrimMode, PlanAction, ProcessEvent, ProcessInfo, SystemHal,
    SystemStatusSummary,
};
use kugua_domain::{APP_AUTHOR, APP_NAME};
use kugua_ipc::{IpcCommand, IpcResult, IpcServer, PeerCredentials};
use kugua_sys::ProcessStreamHandle;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const UI_CONTEXT_TTL: Duration = Duration::from_secs(15);
const MANUAL_TRIM_MIN_COOLDOWN_SECS: u64 = 30;
const PROC_CACHE_TTL: Duration = Duration::from_millis(800);
const MAX_CONCURRENT_IPC_WORKERS: usize = 8;

struct UiContextSnapshot {
    foreground_pid: Option<u32>,
    visible_pids: HashSet<u32>,
    updated_at: Instant,
}

struct RuntimeInner {
    whitelist: WhitelistState,
    winapp2_rules: Vec<Winapp2Entry>,
    lineage: ProcessLineageGraph,
    memory: MemorySlimmer,
    ui_context: Option<UiContextSnapshot>,
    proc_cache: Option<(Instant, Vec<ProcessInfo>)>,
}

/// Core runtime powering both `KuguaGCService` (Windows Service) and Portable Mode.
/// Lock discipline invariant: `self.state` and `self.eco_tracker` are NEVER held simultaneously.
pub struct GovernorRuntime {
    hal: Arc<dyn SystemHal>,
    paths: AppPaths,
    recovery_file: PathBuf,
    rule_pack: RulePack,
    env_map: HashMap<String, String>,
    validator: SafetyValidator,
    audit: AuditJournal,
    state: Mutex<RuntimeInner>,
    eco_tracker: Mutex<EcoQoSTracker>,
    etw_rx: Mutex<Option<Receiver<ProcessEvent>>>,
    etw_handle: Mutex<Option<ProcessStreamHandle>>,
    etw_active: AtomicBool,
    is_service_mode: bool,
}

impl GovernorRuntime {
    pub fn new(hal: Arc<dyn SystemHal>, paths: AppPaths, is_service_mode: bool) -> Self {
        let recovery_file = paths.data_dir.join("suspended_recovery.json");

        // Service Mode security invariant: verify `%ProgramData%\KuguaGC` DACL/owner BEFORE reading
        // either `suspended_recovery.json` or `kugua-gc.toml` (Fail-Closed on untrusted directory)!
        let (dir_verified, whitelist) = if is_service_mode {
            match hal.ensure_secure_service_data_dir(&paths.data_dir) {
                Ok(()) => (true, WhitelistState::load_fail_closed(&paths.config_file)),
                Err(err) => (
                    false,
                    WhitelistState::FailedClosed {
                        reason: format!("Insecure service data directory: {err}"),
                        fallback_view: KuguaGcConfig::default(),
                    },
                ),
            }
        } else {
            (true, WhitelistState::load_fail_closed(&paths.config_file))
        };

        // Crash recovery: automatically resume any processes left frozen before an abrupt abort!
        if dir_verified {
            let recovered =
                EcoQoSTracker::recover_suspended_from_disk(&recovery_file, hal.as_ref());
            if recovered > 0 {
                tracing::warn!(
                    "Crash recovery resumed {recovered} previously frozen process(es) from {}",
                    recovery_file.display()
                );
            }
        }

        let env_map = collect_process_env_upper();
        let rule_pack = RulePack::builtin();
        let winapp2_rules = load_winapp2_rules(whitelist.config().cleanup.winapp2_path.as_deref());
        let validator = SafetyValidator::new(&rule_pack, env_map.clone());
        let audit = AuditJournal::new(
            paths.audit_log_file.clone(),
            whitelist.config().cleanup.max_audit_log_bytes,
        );

        let (tx, rx) = mpsc::sync_channel::<ProcessEvent>(2048);
        let etw_handle = kugua_sys::start_process_lineage_stream(tx).ok().flatten();
        let etw_active = etw_handle.is_some();

        let runtime = Self {
            hal,
            paths,
            recovery_file,
            rule_pack,
            env_map,
            validator,
            audit,
            state: Mutex::new(RuntimeInner {
                whitelist,
                winapp2_rules,
                lineage: ProcessLineageGraph::new(),
                memory: MemorySlimmer::new(),
                ui_context: None,
                proc_cache: None,
            }),
            eco_tracker: Mutex::new(EcoQoSTracker::new()),
            etw_rx: Mutex::new(Some(rx)),
            etw_handle: Mutex::new(etw_handle),
            etw_active: AtomicBool::new(etw_active),
            is_service_mode,
        };

        // Initial non-mutating lineage seed from current snapshot
        if let Ok(procs) = runtime.hal.list_processes() {
            if let Ok(mut inner) = runtime.state.lock() {
                inner.lineage.reconcile_snapshot(&procs, Utc::now());
            }
        }
        runtime
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn hal(&self) -> &Arc<dyn SystemHal> {
        &self.hal
    }

    pub fn audit(&self) -> &AuditJournal {
        &self.audit
    }

    fn resolve_ui_context(
        &self,
        inner: &RuntimeInner,
    ) -> (Option<u32>, Option<HashSet<u32>>, bool) {
        if let Some(ref ctx) = inner.ui_context {
            if ctx.updated_at.elapsed() <= UI_CONTEXT_TTL {
                let fg = ctx.foreground_pid.or_else(|| self.hal.foreground_pid());
                return (fg, Some(ctx.visible_pids.clone()), true);
            }
        }
        let fg = self.hal.foreground_pid();
        (fg, None, fg.is_some())
    }

    fn enrich_visible_windows(procs: &mut [ProcessInfo], visible_pids: Option<&HashSet<u32>>) {
        if let Some(vis) = visible_pids {
            for p in procs {
                if vis.contains(&p.pid) {
                    p.has_visible_window = true;
                }
            }
        }
    }

    /// Short-lived (800ms) snapshot cache preventing duplicate `hal.list_processes()` calls
    /// when GUI polls `GetStatus` + `ListProcesses`/`ScanShadowProcesses` back-to-back.
    fn list_processes_cached(&self, force_fresh: bool) -> anyhow::Result<Vec<ProcessInfo>> {
        if !force_fresh {
            if let Ok(inner) = self.state.lock() {
                if let Some((ts, ref cached)) = inner.proc_cache {
                    if ts.elapsed() <= PROC_CACHE_TTL {
                        return Ok(cached.clone());
                    }
                }
            }
        }
        let procs = self.hal.list_processes()?;
        if let Ok(mut inner) = self.state.lock() {
            inner.proc_cache = Some((Instant::now(), procs.clone()));
        }
        Ok(procs)
    }

    fn persist_suspended_recovery(&self) {
        if let Ok(trk) = self.eco_tracker.lock() {
            trk.save_suspended_recovery(&self.recovery_file);
        }
    }

    pub fn drain_etw_events(&self) -> usize {
        let mut drained = 0usize;
        let Ok(rx_guard) = self.etw_rx.lock() else {
            return 0;
        };
        let Some(rx) = rx_guard.as_ref() else {
            return 0;
        };
        let Ok(mut inner) = self.state.lock() else {
            return 0;
        };
        while let Ok(ev) = rx.try_recv() {
            inner.lineage.ingest_event(ev);
            drained += 1;
            if drained >= 1024 {
                break;
            }
        }
        drained
    }

    /// Periodic low-frequency background tick (~3s interval) for EcoQoS reconciliation,
    /// lock-free high-watermark gentle memory trimming, and optional opt-in shadow reaping.
    pub fn background_tick(&self) {
        self.drain_etw_events();

        let now = Utc::now();
        let Ok(mut procs) = self.list_processes_cached(true) else {
            return;
        };

        let (whitelist_clone, fg, has_ui_context) = {
            let Ok(mut inner) = self.state.lock() else {
                return;
            };
            let (fg, visible, has_ctx) = self.resolve_ui_context(&inner);
            Self::enrich_visible_windows(&mut procs, visible.as_ref());
            inner.lineage.reconcile_snapshot(&procs, now);
            (inner.whitelist.clone(), fg, has_ctx)
        };

        if !whitelist_clone.is_healthy() {
            if let Ok(mut trk) = self.eco_tracker.lock() {
                let _ = trk.restore_all(&whitelist_clone, &self.validator, self.hal.as_ref());
                trk.save_suspended_recovery(&self.recovery_file);
            }
            return;
        }

        let safe_for_foreground_aware_auto = !self.is_service_mode || has_ui_context;

        // 1. Background EcoQoS reconciliation (never holding `self.state`!)
        if safe_for_foreground_aware_auto {
            if let Ok(mut trk) = self.eco_tracker.lock() {
                let _ = trk.reconcile_background_eco_qos(
                    &procs,
                    fg,
                    &whitelist_clone,
                    &self.validator,
                    self.hal.as_ref(),
                    now,
                );
            }
        } else {
            // Session 0 UI heartbeat expired: restore previously EcoQoS-throttled apps immediately
            // so switching back to Chrome/Cursor/games never leaves them stranded at IDLE_PRIORITY_CLASS!
            if let Ok(mut trk) = self.eco_tracker.lock() {
                if trk.managed_count() > 0 {
                    let restored = trk
                        .restore_managed_eco_only(
                            &whitelist_clone,
                            &self.validator,
                            self.hal.as_ref(),
                        )
                        .unwrap_or(0);
                    tracing::info!(
                        "Session 0 UI heartbeat expired; restored {restored} EcoQoS process(es) to prevent IDLE stranding."
                    );
                }
            }
        }

        // 2. Lock-free high-watermark Gentle Memory Slimming (with cooldown protection & audit trail)
        if let Ok(snap) = self.hal.query_memory() {
            let prepared_opt = {
                let Ok(mut inner) = self.state.lock() else {
                    return;
                };
                inner.memory.record_snapshot(snap.clone());
                if safe_for_foreground_aware_auto
                    && inner
                        .memory
                        .can_auto_trim(&whitelist_clone.config().memory, &snap, now)
                {
                    let mode = whitelist_clone.config().memory.mode;
                    inner
                        .memory
                        .prepare_trim(
                            &TrimRequest {
                                mode,
                                automated: true,
                                dry_run: false,
                                procs: &procs,
                                graph: &inner.lineage,
                                whitelist: &whitelist_clone,
                                validator: &self.validator,
                                foreground_pid: fg,
                                now,
                            },
                            self.hal.as_ref(),
                        )
                        .ok()
                } else {
                    None
                }
            };

            // Execute EmptyWorkingSet / NtSetSystemInformation WITHOUT holding `self.state`!
            if let Some(prepared) = prepared_opt {
                let mode = prepared.mode;
                if let Ok(report) = MemorySlimmer::run_prepared_trim(prepared, self.hal.as_ref()) {
                    if let Ok(mut inner) = self.state.lock() {
                        inner.memory.record_trim_report(&report);
                    }
                    let _ = self.audit.append(&AuditRecord {
                        timestamp: now,
                        plan_id: format!("auto-mem-trim-{}", now.timestamp_millis()),
                        action: format!("auto_memory_trim_{mode:?}"),
                        rule_id: None,
                        target: format!("{} processes", report.trimmed_processes),
                        dry_run: false,
                        success: true,
                        bytes_reclaimed: report.reclaimed_bytes,
                        restore_hint: None,
                        error: None,
                    });
                }
            }
        }

        // 3. Optional opt-in shadow process auto-reap (disabled by default!)
        let gov_cfg = whitelist_clone.config().governor.clone();
        if gov_cfg.shadow_radar_enabled && gov_cfg.shadow_auto_reap_enabled {
            let findings = {
                let Ok(inner) = self.state.lock() else {
                    return;
                };
                let excluded = whitelist_clone.config().whitelist.normalized_process_set();
                scan_shadow_processes(
                    &procs,
                    &inner.lineage,
                    &self.rule_pack.shadow_signatures,
                    &gov_cfg,
                    &self.validator,
                    &excluded,
                    now,
                )
            };
            let reap_actions: Vec<PlanAction> = findings
                .into_iter()
                .filter(|f| {
                    f.score >= gov_cfg.shadow_min_score_to_auto_reap && f.grace_remaining_secs == 0
                })
                .map(|f| PlanAction::TerminateShadowProcess {
                    identity: f.identity,
                    process_name: f.process_name,
                    signature_id: f.signature_id,
                    graceful_first: true,
                    grace_wait_ms: 3000,
                })
                .collect();
            if !reap_actions.is_empty() {
                let plan = ExecutionPlan {
                    plan_id: format!("auto-shadow-{}", now.timestamp_millis()),
                    created_at: now,
                    dry_run: false,
                    automated: true,
                    actions: reap_actions,
                };
                if let Ok(validated) =
                    self.validator
                        .validate_plan(&plan, &whitelist_clone, self.hal.as_ref())
                {
                    let _ = execute_validated_plan_with_tracker(
                        &validated,
                        self.hal.as_ref(),
                        &self.audit,
                        Some(&self.eco_tracker),
                        fg,
                    );
                }
            }
        }
    }

    pub fn restore_all_managed(&self) -> usize {
        let wl = {
            let Ok(inner) = self.state.lock() else {
                return 0;
            };
            inner.whitelist.clone()
        };
        let Ok(mut trk) = self.eco_tracker.lock() else {
            return 0;
        };
        let count = trk
            .restore_all(&wl, &self.validator, self.hal.as_ref())
            .unwrap_or(0);
        trk.save_suspended_recovery(&self.recovery_file);
        count
    }

    pub fn shutdown_and_restore(&self) -> usize {
        if let Ok(mut etw) = self.etw_handle.lock() {
            let _ = etw.take();
        }
        self.etw_active.store(false, Ordering::Relaxed);
        self.restore_all_managed()
    }

    pub fn reload_config_fail_closed(&self) {
        let reloaded = WhitelistState::load_fail_closed(&self.paths.config_file);
        let new_winapp2 = load_winapp2_rules(reloaded.config().cleanup.winapp2_path.as_deref());
        self.audit
            .set_max_bytes(reloaded.config().cleanup.max_audit_log_bytes);
        if let Ok(mut inner) = self.state.lock() {
            inner.whitelist = reloaded;
            inner.winapp2_rules = new_winapp2;
        }
    }

    /// Dispatches a command in local/Portable Mode (self-process caller).
    pub fn handle_command(&self, cmd: IpcCommand) -> IpcResult {
        self.handle_command_with_peer(
            cmd,
            PeerCredentials {
                pid: 0,
                is_elevated_admin: true,
            },
        )
    }

    /// Authoritative IPC command dispatcher enforcing `PeerCredentials` privilege separation
    /// when running as `LocalSystem` (`self.is_service_mode == true`).
    pub fn handle_command_with_peer(&self, cmd: IpcCommand, peer: PeerCredentials) -> IpcResult {
        self.drain_etw_events();

        // Enforce strict privilege boundary in Service Mode:
        // Medium-IL interactive users may inspect telemetry, report Session 1+ UI context,
        // or run dry-run previews, but CANNOT invoke privileged `LocalSystem` mutations or cross-user probes!
        if self.is_service_mode
            && !peer.is_elevated_admin
            && !is_allowed_for_non_elevated_peer(&cmd)
        {
            return err_res(
                "ELEVATION_REQUIRED",
                "Administrator elevation is required to perform privileged mutations or full-disk scans via KuguaGCService.",
            );
        }

        let redact_cross_user_cmdlines = self.is_service_mode && !peer.is_elevated_admin;

        match cmd {
            IpcCommand::Ping => IpcResult::Pong {
                service_name: kugua_domain::SERVICE_NAME.to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            IpcCommand::ReportUiContext {
                foreground_pid,
                visible_pids,
            } => {
                let Ok(mut inner) = self.state.lock() else {
                    return err_res("LOCK_ERROR", "State lock poisoned");
                };
                inner.ui_context = Some(UiContextSnapshot {
                    foreground_pid,
                    visible_pids: visible_pids.into_iter().take(4096).collect(),
                    updated_at: Instant::now(),
                });
                IpcResult::Ack {
                    message: "UI context updated.".to_string(),
                }
            }
            IpcCommand::GetStatus => self.cmd_status(),
            IpcCommand::GetConfig => {
                let Ok(inner) = self.state.lock() else {
                    return err_res("LOCK_ERROR", "State lock poisoned");
                };
                IpcResult::Config(inner.whitelist.config().clone())
            }
            IpcCommand::UpdateConfig(new_cfg) => self.cmd_update_config(new_cfg, false),
            IpcCommand::RecoverFromFailClosed(new_cfg) => self.cmd_update_config(new_cfg, true),
            IpcCommand::ListProcesses => match self.list_processes_cached(false) {
                Ok(mut procs) => {
                    let now = Utc::now();
                    {
                        if let Ok(mut inner) = self.state.lock() {
                            let (_, visible, _) = self.resolve_ui_context(&inner);
                            Self::enrich_visible_windows(&mut procs, visible.as_ref());
                            inner.lineage.reconcile_snapshot(&procs, now);
                            for p in &mut procs {
                                p.is_protected = self.validator.is_protected_process_name(&p.name);
                                p.parent_name = inner.lineage.parent_display_name(p, now);
                            }
                        }
                    }
                    if let Ok(trk) = self.eco_tracker.lock() {
                        for p in &mut procs {
                            if trk.is_managed(p.pid) {
                                p.eco_qos_enabled = true;
                            }
                            if trk.is_suspended(p.pid) {
                                p.is_suspended = true;
                            }
                            if redact_cross_user_cmdlines {
                                p.cmdline.clear();
                            }
                        }
                    }
                    procs.sort_by_key(|a| std::cmp::Reverse(a.private_working_set_bytes));
                    IpcResult::Processes(procs)
                }
                Err(e) => err_res("LIST_PROCESSES_FAILED", e.to_string()),
            },
            IpcCommand::ScanShadowProcesses => self.cmd_scan_shadow(redact_cross_user_cmdlines),
            IpcCommand::TrimMemory { mode, dry_run } => self.cmd_trim_memory(mode, dry_run),
            IpcCommand::TrimSingleProcess {
                identity,
                process_name,
            } => {
                let plan = ExecutionPlan {
                    plan_id: format!("trim-proc-{}", identity.pid),
                    created_at: Utc::now(),
                    dry_run: false,
                    automated: false,
                    actions: vec![PlanAction::TrimProcessWorkingSet {
                        identity,
                        process_name,
                    }],
                };
                self.cmd_execute_plan(plan, peer)
            }
            IpcCommand::SetEcoQoSEnabled(enabled) => self.cmd_set_eco_qos(enabled),
            IpcCommand::RestoreAllProcesses => {
                let count = self.restore_all_managed();
                IpcResult::RestoredCount(count)
            }
            IpcCommand::FreezeProcess {
                identity,
                process_name,
                trim_after_suspend,
            } => {
                if peer.pid != 0 && identity.pid == peer.pid {
                    return err_res(
                        "SELF_TARGET_BLOCKED",
                        "Refusing to freeze the calling client process.",
                    );
                }
                self.cmd_freeze(identity, &process_name, trim_after_suspend)
            }
            IpcCommand::ThawProcess {
                identity,
                process_name,
            } => self.cmd_thaw(identity, &process_name),
            IpcCommand::ScanCleanupCandidates => self.cmd_scan_cleanup(),
            IpcCommand::ExecutePlan(plan) => self.cmd_execute_plan(plan, peer),
            IpcCommand::ScanDiskTreemap { root } => self.cmd_disk_treemap(&root),
            IpcCommand::FindDuplicates { root, min_bytes } => {
                if let Err(v) = SafetyValidator::validate_path_syntax(&root) {
                    return err_res("INVALID_PATH", v.to_string());
                }
                let groups = find_duplicate_files(&root, min_bytes.max(1));
                IpcResult::Duplicates(groups)
            }
            IpcCommand::FindFileLocks { path } => {
                if let Err(v) = SafetyValidator::validate_path_syntax(&path) {
                    return err_res("INVALID_PATH", v.to_string());
                }
                match self.hal.find_file_locks(&path) {
                    Ok(locks) => IpcResult::FileLocks(locks),
                    Err(e) => err_res("FILE_LOCK_QUERY_FAILED", e.to_string()),
                }
            }
            IpcCommand::ListLocalDrives => IpcResult::Drives(self.hal.list_local_drives()),
            IpcCommand::ScanWslVhdx => IpcResult::WslVhdx(scan_wsl_vhdx(&self.env_map)),
            IpcCommand::ListStorageSense => match self.hal.list_storage_sense_handlers() {
                Ok(items) => IpcResult::StorageSense(items),
                Err(e) => err_res("STORAGE_SENSE_FAILED", e.to_string()),
            },
            IpcCommand::RecentAuditLogs { limit } => match self.audit.read_recent(limit.min(500)) {
                Ok(logs) => IpcResult::AuditLogs(logs),
                Err(e) => err_res("AUDIT_READ_FAILED", e.to_string()),
            },
        }
    }

    fn cmd_status(&self) -> IpcResult {
        let mem = match self.hal.query_memory() {
            Ok(m) => m,
            Err(e) => return err_res("MEMORY_QUERY_FAILED", e.to_string()),
        };
        let mut procs = self.list_processes_cached(false).unwrap_or_default();
        let vram = self.hal.query_total_gpu_vram_used();

        let (wl, shadow_count, fg) = {
            let Ok(mut inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            let (fg, visible, _) = self.resolve_ui_context(&inner);
            Self::enrich_visible_windows(&mut procs, visible.as_ref());
            inner.lineage.reconcile_snapshot(&procs, Utc::now());
            let wl = inner.whitelist.clone();
            let excluded = wl.config().whitelist.normalized_process_set();
            let shadows = scan_shadow_processes(
                &procs,
                &inner.lineage,
                &self.rule_pack.shadow_signatures,
                &wl.config().governor,
                &self.validator,
                &excluded,
                Utc::now(),
            );
            (wl, shadows.len(), fg)
        };

        let (managed_eco_qos_count, suspended_count) = self
            .eco_tracker
            .lock()
            .map(|t| (t.managed_count(), t.suspended_count()))
            .unwrap_or((0, 0));

        let mode = if self.is_service_mode {
            "service".to_string()
        } else if self.paths.is_portable {
            "portable".to_string()
        } else {
            "standalone".to_string()
        };

        IpcResult::Status(SystemStatusSummary {
            app_name: APP_NAME.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            author: APP_AUTHOR.to_string(),
            mode,
            is_elevated: self.hal.is_elevated(),
            safe_read_only_mode: !wl.is_healthy(),
            safe_mode_reason: wl.failure_reason().map(ToString::to_string),
            memory: mem,
            process_count: procs.len(),
            managed_eco_qos_count,
            suspended_count,
            shadow_process_count: shadow_count,
            total_gpu_vram_used_bytes: vram,
            etw_active: self.etw_active.load(Ordering::Relaxed),
            foreground_pid: fg,
        })
    }

    fn cmd_update_config(
        &self,
        new_cfg: KuguaGcConfig,
        allow_fail_closed_recovery: bool,
    ) -> IpcResult {
        if let Err(err) = new_cfg.validate() {
            return err_res("CONFIG_INVALID", err.to_string());
        }
        {
            let Ok(inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            if !inner.whitelist.is_healthy() && !allow_fail_closed_recovery {
                return err_res(
                    "FAIL_CLOSED_RECOVERY_REQUIRED",
                    "Service is in Fail-Closed Safe Mode; explicit administrative RecoverFromFailClosed is required.",
                );
            }
        }
        if self.is_service_mode {
            if let Err(err) = self
                .hal
                .ensure_secure_service_data_dir(&self.paths.data_dir)
            {
                return err_res(
                    "INSECURE_DATA_DIR",
                    format!("Refusing to save config into unverified service directory: {err}"),
                );
            }
        }
        if let Err(err) = WhitelistState::save_atomic(&new_cfg, &self.paths.config_file) {
            return err_res("CONFIG_SAVE_FAILED", err.to_string());
        }
        let reloaded_winapp2 = load_winapp2_rules(new_cfg.cleanup.winapp2_path.as_deref());
        self.audit
            .set_max_bytes(new_cfg.cleanup.max_audit_log_bytes);
        {
            let Ok(mut inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            inner.whitelist = WhitelistState::Healthy(new_cfg.clone());
            inner.winapp2_rules = reloaded_winapp2;
        }
        let _ = self.audit.append(&AuditRecord {
            timestamp: Utc::now(),
            plan_id: format!("config-{}", Utc::now().timestamp_millis()),
            action: if allow_fail_closed_recovery {
                "fail_closed_recovery".to_string()
            } else {
                "update_config".to_string()
            },
            rule_id: None,
            target: self.paths.config_file.to_string_lossy().into_owned(),
            dry_run: false,
            success: true,
            bytes_reclaimed: 0,
            restore_hint: None,
            error: None,
        });
        IpcResult::Config(new_cfg)
    }

    fn cmd_scan_shadow(&self, redact_cmdlines: bool) -> IpcResult {
        let mut procs = match self.list_processes_cached(false) {
            Ok(p) => p,
            Err(e) => return err_res("LIST_PROCESSES_FAILED", e.to_string()),
        };
        let Ok(mut inner) = self.state.lock() else {
            return err_res("LOCK_ERROR", "State lock poisoned");
        };
        let (_, visible, _) = self.resolve_ui_context(&inner);
        Self::enrich_visible_windows(&mut procs, visible.as_ref());
        let now = Utc::now();
        inner.lineage.reconcile_snapshot(&procs, now);
        let wl = inner.whitelist.clone();
        let excluded = wl.config().whitelist.normalized_process_set();
        let mut findings = scan_shadow_processes(
            &procs,
            &inner.lineage,
            &self.rule_pack.shadow_signatures,
            &wl.config().governor,
            &self.validator,
            &excluded,
            now,
        );
        if redact_cmdlines {
            for f in &mut findings {
                f.cmdline.clear();
            }
        }
        IpcResult::ShadowProcesses(findings)
    }

    fn cmd_trim_memory(&self, mode: MemoryTrimMode, dry_run: bool) -> IpcResult {
        let mut procs = match self.list_processes_cached(true) {
            Ok(p) => p,
            Err(e) => return err_res("LIST_PROCESSES_FAILED", e.to_string()),
        };
        let now = Utc::now();

        // Phase 1 under short lock: cooldown check + build & validate plan
        let prepared = {
            let Ok(mut inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            if !dry_run {
                let rem = inner
                    .memory
                    .cooldown_remaining_secs(MANUAL_TRIM_MIN_COOLDOWN_SECS, now);
                if rem > 0 {
                    return err_res(
                        "COOLDOWN_ACTIVE",
                        format!(
                            "Memory trim cooldown active ({rem}s remaining) to prevent page-fault thrashing."
                        ),
                    );
                }
            }
            let (fg, visible, _) = self.resolve_ui_context(&inner);
            Self::enrich_visible_windows(&mut procs, visible.as_ref());
            inner.lineage.reconcile_snapshot(&procs, now);
            let wl = inner.whitelist.clone();
            match inner.memory.prepare_trim(
                &TrimRequest {
                    mode,
                    automated: false,
                    dry_run,
                    procs: &procs,
                    graph: &inner.lineage,
                    whitelist: &wl,
                    validator: &self.validator,
                    foreground_pid: fg,
                    now,
                },
                self.hal.as_ref(),
            ) {
                Ok(p) => {
                    if !dry_run {
                        // Reserve cooldown atomically before releasing lock so concurrent callers serialize.
                        inner.memory.mark_trim_started(now);
                    }
                    p
                }
                Err(e) => return err_res("MEMORY_TRIM_BLOCKED", e.to_string()),
            }
        };

        // Phase 2 lock-free: invoke EmptyWorkingSet / NtSetSystemInformation
        match MemorySlimmer::run_prepared_trim(prepared, self.hal.as_ref()) {
            Ok(report) => {
                // Phase 3 under short lock: record cooldown & history
                if let Ok(mut inner) = self.state.lock() {
                    inner.memory.record_trim_report(&report);
                }
                if !dry_run {
                    let _ = self.audit.append(&AuditRecord {
                        timestamp: now,
                        plan_id: format!("mem-trim-{}", now.timestamp_millis()),
                        action: format!("memory_trim_{mode:?}"),
                        rule_id: None,
                        target: format!("{} processes", report.trimmed_processes),
                        dry_run: false,
                        success: true,
                        bytes_reclaimed: report.reclaimed_bytes,
                        restore_hint: None,
                        error: None,
                    });
                }
                IpcResult::MemoryTrim(report)
            }
            Err(e) => err_res("MEMORY_TRIM_BLOCKED", e.to_string()),
        }
    }

    fn cmd_set_eco_qos(&self, enabled: bool) -> IpcResult {
        let wl = {
            let Ok(mut inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            if !inner.whitelist.is_healthy() && enabled {
                return err_res(
                    "FAIL_CLOSED",
                    inner
                        .whitelist
                        .failure_reason()
                        .unwrap_or("Fail-Closed mode active"),
                );
            }
            let mut cfg = inner.whitelist.config().clone();
            cfg.governor.auto_eco_qos_enabled = enabled;
            if inner.whitelist.is_healthy() {
                let _ = WhitelistState::save_atomic(&cfg, &self.paths.config_file);
                inner.whitelist = WhitelistState::Healthy(cfg);
            }
            inner.whitelist.clone()
        };

        if !enabled {
            let restored = self
                .eco_tracker
                .lock()
                .ok()
                .and_then(|mut trk| {
                    let n = trk
                        .restore_managed_eco_only(&wl, &self.validator, self.hal.as_ref())
                        .ok()?;
                    Some(n)
                })
                .unwrap_or(0);
            return IpcResult::Ack {
                message: format!("EcoQoS disabled; restored {restored} tracked processes."),
            };
        }
        IpcResult::Ack {
            message: "EcoQoS auto-throttling enabled.".to_string(),
        }
    }

    fn cmd_freeze(
        &self,
        identity: kugua_domain::types::ProcessIdentity,
        process_name: &str,
        trim_after_suspend: bool,
    ) -> IpcResult {
        let (wl, fg) = {
            let Ok(inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            let (fg, _, _) = self.resolve_ui_context(&inner);
            (inner.whitelist.clone(), fg)
        };
        let Ok(mut trk) = self.eco_tracker.lock() else {
            return err_res("LOCK_ERROR", "EcoQoS lock poisoned");
        };
        match trk.freeze_process(
            &identity,
            process_name,
            trim_after_suspend,
            fg,
            &wl,
            &self.validator,
            self.hal.as_ref(),
        ) {
            Ok(freed) => {
                trk.save_suspended_recovery(&self.recovery_file);
                let _ = self.audit.append(&AuditRecord {
                    timestamp: Utc::now(),
                    plan_id: format!("freeze-{}", identity.pid),
                    action: "freeze_process".to_string(),
                    rule_id: None,
                    target: format!("{process_name} (PID {})", identity.pid),
                    dry_run: false,
                    success: true,
                    bytes_reclaimed: freed,
                    restore_hint: Some("Resume anytime with thaw".to_string()),
                    error: None,
                });
                IpcResult::Ack {
                    message: format!("Frozen {process_name} (PID {})", identity.pid),
                }
            }
            Err(e) => err_res("FREEZE_BLOCKED", e.to_string()),
        }
    }

    fn cmd_thaw(
        &self,
        identity: kugua_domain::types::ProcessIdentity,
        process_name: &str,
    ) -> IpcResult {
        let wl = {
            let Ok(inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            inner.whitelist.clone()
        };
        let Ok(mut trk) = self.eco_tracker.lock() else {
            return err_res("LOCK_ERROR", "EcoQoS lock poisoned");
        };
        match trk.thaw_process(
            &identity,
            process_name,
            &wl,
            &self.validator,
            self.hal.as_ref(),
        ) {
            Ok(()) => {
                trk.save_suspended_recovery(&self.recovery_file);
                let _ = self.audit.append(&AuditRecord {
                    timestamp: Utc::now(),
                    plan_id: format!("thaw-{}", identity.pid),
                    action: "thaw_process".to_string(),
                    rule_id: None,
                    target: format!("{process_name} (PID {})", identity.pid),
                    dry_run: false,
                    success: true,
                    bytes_reclaimed: 0,
                    restore_hint: None,
                    error: None,
                });
                IpcResult::Ack {
                    message: format!("Resumed {process_name} (PID {})", identity.pid),
                }
            }
            Err(e) => err_res("THAW_FAILED", e.to_string()),
        }
    }

    fn cmd_scan_cleanup(&self) -> IpcResult {
        self.scan_cleanup_with_progress(None, None)
    }

    /// Runs cleanup scan with optional live progress reporting and cancellation flag.
    pub fn scan_cleanup_with_progress(
        &self,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        cancel: Option<&AtomicBool>,
    ) -> IpcResult {
        let (wl, winapp2) = {
            let Ok(inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            (inner.whitelist.clone(), inner.winapp2_rules.clone())
        };
        let candidates = scan_cleanup_candidates_with_progress(
            &self.rule_pack,
            &winapp2,
            &wl,
            &self.validator,
            self.hal.as_ref(),
            &self.env_map,
            progress,
            cancel,
        );
        IpcResult::CleanupCandidates(candidates)
    }

    /// Runs cleanup scan with full ScanControl (throttling, low-IO priority, pause, instant cancel).
    pub fn scan_cleanup_with_control(
        &self,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> IpcResult {
        let _io_guard = (control.intensity() == kugua_domain::types::ScanIntensity::Quiet)
            .then(kugua_sys::BackgroundIoGuard::enter);
        let (wl, winapp2) = {
            let Ok(inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            (inner.whitelist.clone(), inner.winapp2_rules.clone())
        };
        let candidates = scan_cleanup_candidates_with_control(
            &self.rule_pack,
            &winapp2,
            &wl,
            &self.validator,
            self.hal.as_ref(),
            &self.env_map,
            progress,
            Some(control),
        );
        IpcResult::CleanupCandidates(candidates)
    }

    /// Runs controllable, pausable, instantaneously cancellable treemap scan.
    pub fn scan_treemap_with_control(
        &self,
        root: &std::path::Path,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> IpcResult {
        self.scan_treemap_with_control_detailed(root, progress, control)
            .0
    }

    /// Runs controllable treemap scan and returns `(result, engine_tag)` where `engine_tag` is
    /// `"ntfs_mft"`, `"parallel_fs"`, or `"quiet_fs"`.
    pub fn scan_treemap_with_control_detailed(
        &self,
        root: &std::path::Path,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> (IpcResult, &'static str) {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return (err_res("INVALID_PATH", v.to_string()), "error");
        }
        let intensity = control.intensity();
        let _io_guard = (intensity == kugua_domain::types::ScanIntensity::Quiet)
            .then(kugua_sys::BackgroundIoGuard::enter);
        if let Some(mtx) = progress {
            if let Ok(mut p) = mtx.lock() {
                p.phase = "treemap".to_string();
                p.current_path = root.to_string_lossy().into_owned();
                p.current_label_zh = "正在尝试直读 NTFS $MFT 主文件表…".to_string();
                p.current_label_en = "Reading NTFS $MFT master file table…".to_string();
                p.completed_rules = 15;
                p.total_rules = 100;
                p.intensity = intensity;
            }
        }
        if let Ok(Some(mft_tree)) = self
            .hal
            .scan_volume_mft_cancellable(root, Some(control.cancel.as_ref()))
        {
            if let Some(mtx) = progress {
                if let Ok(mut p) = mtx.lock() {
                    p.current_label_zh = "NTFS $MFT 极速分析完成".to_string();
                    p.current_label_en = "NTFS $MFT analysis complete".to_string();
                    p.completed_rules = 100;
                    p.total_rules = 100;
                    p.files_scanned = mft_tree.file_count;
                    p.bytes_found = mft_tree.size_bytes;
                    p.candidates_found = mft_tree.children.len();
                    p.cancelled = control.is_cancelled();
                }
            }
            return (IpcResult::DiskTreemap(mft_tree), "ntfs_mft");
        }
        let tree = scan_directory_treemap_with_control(root, 4, 64, progress, Some(control));
        let engine = if intensity == kugua_domain::types::ScanIntensity::Quiet {
            "quiet_fs"
        } else {
            "parallel_fs"
        };
        (IpcResult::DiskTreemap(tree), engine)
    }

    /// Runs controllable, throttled, pausable, instantaneously cancellable BLAKE3 duplicate scan.
    pub fn find_duplicates_with_control(
        &self,
        root: &std::path::Path,
        min_bytes: u64,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> IpcResult {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return err_res("INVALID_PATH", v.to_string());
        }
        let _io_guard = (control.intensity() == kugua_domain::types::ScanIntensity::Quiet)
            .then(kugua_sys::BackgroundIoGuard::enter);
        let groups =
            find_duplicate_files_with_control(root, min_bytes.max(1), progress, Some(control));
        IpcResult::Duplicates(groups)
    }

    fn cmd_execute_plan(&self, plan: ExecutionPlan, peer: PeerCredentials) -> IpcResult {
        let now = Utc::now();
        let has_purge = !plan.dry_run
            && plan
                .actions
                .iter()
                .any(|a| matches!(a, PlanAction::PurgeSystemMemory { .. }));
        let (wl, fg) = {
            let Ok(mut inner) = self.state.lock() else {
                return err_res("LOCK_ERROR", "State lock poisoned");
            };
            // Enforce AND reserve cooldown atomically on plan-driven non-dry-run PurgeSystemMemory!
            if has_purge {
                let rem = inner
                    .memory
                    .cooldown_remaining_secs(MANUAL_TRIM_MIN_COOLDOWN_SECS, now);
                if rem > 0 {
                    return err_res(
                        "COOLDOWN_ACTIVE",
                        format!("Memory purge cooldown active ({rem}s remaining)."),
                    );
                }
                inner.memory.mark_trim_started(now);
            }
            let (fg, _, _) = self.resolve_ui_context(&inner);
            (inner.whitelist.clone(), fg)
        };

        // Block self-targeting via IPC plans (`peer.pid`).
        if peer.pid != 0 {
            for a in &plan.actions {
                let target_pid = match a {
                    PlanAction::SuspendProcess { identity, .. }
                    | PlanAction::TerminateShadowProcess { identity, .. } => Some(identity.pid),
                    _ => None,
                };
                if target_pid == Some(peer.pid) {
                    return err_res(
                        "SELF_TARGET_BLOCKED",
                        "Refusing to suspend or terminate the calling client process.",
                    );
                }
            }
        }

        // Server-side verification of TerminateShadowProcess targets against live shadow radar (Fail-Closed)!
        if !plan.dry_run
            && plan
                .actions
                .iter()
                .any(|a| matches!(a, PlanAction::TerminateShadowProcess { .. }))
        {
            let mut procs = match self.list_processes_cached(true) {
                Ok(p) => p,
                Err(e) => return err_res("LIST_PROCESSES_FAILED", e.to_string()),
            };
            let live_shadow_ids: HashSet<_> = {
                let Ok(mut inner) = self.state.lock() else {
                    return err_res("LOCK_ERROR", "State lock poisoned");
                };
                let (_, visible, _) = self.resolve_ui_context(&inner);
                Self::enrich_visible_windows(&mut procs, visible.as_ref());
                inner.lineage.reconcile_snapshot(&procs, now);
                let excluded = wl.config().whitelist.normalized_process_set();
                scan_shadow_processes(
                    &procs,
                    &inner.lineage,
                    &self.rule_pack.shadow_signatures,
                    &wl.config().governor,
                    &self.validator,
                    &excluded,
                    now,
                )
                .into_iter()
                .map(|f| f.identity)
                .collect()
            };
            for a in &plan.actions {
                if let PlanAction::TerminateShadowProcess {
                    identity,
                    process_name,
                    ..
                } = a
                {
                    if !live_shadow_ids.contains(identity) {
                        return err_res(
                            "UNVERIFIED_SHADOW_TARGET",
                            format!(
                                "Process {process_name} (PID {}) is not a verified shadow process finding.",
                                identity.pid
                            ),
                        );
                    }
                }
            }
        }

        match self.validator.validate_plan(&plan, &wl, self.hal.as_ref()) {
            Ok(validated) => {
                let report = execute_validated_plan_with_tracker(
                    &validated,
                    self.hal.as_ref(),
                    &self.audit,
                    Some(&self.eco_tracker),
                    fg,
                );
                self.persist_suspended_recovery();
                IpcResult::Execution(report)
            }
            Err(violation) => err_res("SAFETY_VIOLATION", violation.to_string()),
        }
    }

    fn cmd_disk_treemap(&self, root: &std::path::Path) -> IpcResult {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return err_res("INVALID_PATH", v.to_string());
        }
        if let Ok(Some(mft_tree)) = self.hal.scan_volume_mft(root) {
            return IpcResult::DiskTreemap(mft_tree);
        }
        let tree = scan_directory_treemap_fallback(root, 4, 64);
        IpcResult::DiskTreemap(tree)
    }
}

impl Drop for GovernorRuntime {
    fn drop(&mut self) {
        let _ = self.shutdown_and_restore();
    }
}

fn is_allowed_for_non_elevated_peer(cmd: &IpcCommand) -> bool {
    match cmd {
        IpcCommand::Ping
        | IpcCommand::GetStatus
        | IpcCommand::GetConfig
        | IpcCommand::ReportUiContext { .. }
        | IpcCommand::ListProcesses
        | IpcCommand::ScanShadowProcesses
        | IpcCommand::ListLocalDrives
        | IpcCommand::ListStorageSense
        | IpcCommand::ScanWslVhdx
        | IpcCommand::ScanCleanupCandidates
        | IpcCommand::RecentAuditLogs { .. } => true,
        IpcCommand::TrimMemory { dry_run: true, .. } => true,
        IpcCommand::ExecutePlan(plan) => plan.dry_run,
        _ => false,
    }
}

fn err_res(code: &str, message: impl Into<String>) -> IpcResult {
    IpcResult::Error {
        code: code.to_string(),
        message: message.into(),
    }
}

/// Runs the bounded-concurrency IPC server + event-driven background governor loop until `stop_flag`
/// is signaled, notifying SCM `SERVICE_RUNNING` only AFTER `IpcServer::bind` succeeds, and joining
/// ALL active IPC workers and background threads before final restoration and ETW teardown.
pub fn run_service_loop(
    runtime: Arc<GovernorRuntime>,
    pipe_name: &str,
    stop_flag: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let server = IpcServer::bind(pipe_name)?;
    // Signal Windows SCM `SERVICE_RUNNING` now that Named Pipe is cleanly bound!
    kugua_sys::notify_service_ready();

    let wake_pair = Arc::new((Mutex::new(false), Condvar::new()));

    let bg_runtime = Arc::clone(&runtime);
    let bg_stop = Arc::clone(&stop_flag);
    let bg_wake = Arc::clone(&wake_pair);
    let bg_thread = std::thread::Builder::new()
        .name("kugua-governor-tick".to_string())
        .spawn(move || {
            let (lock, cvar) = &*bg_wake;
            while !bg_stop.load(Ordering::Relaxed) {
                bg_runtime.background_tick();
                if bg_stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(guard) = lock.lock() {
                    if !*guard {
                        let _ = cvar.wait_timeout(guard, Duration::from_secs(3));
                    }
                }
            }
        })?;

    let ipc_runtime = Arc::clone(&runtime);
    let ipc_stop = Arc::clone(&stop_flag);
    let ipc_wake = Arc::clone(&wake_pair);
    let ipc_thread = std::thread::Builder::new()
        .name("kugua-ipc-accept".to_string())
        .spawn(move || {
            let active_workers = Arc::new(AtomicUsize::new(0));
            let mut worker_handles: Vec<JoinHandle<()>> = Vec::new();

            while !ipc_stop.load(Ordering::Relaxed) {
                // Reap finished worker threads to keep handle count bounded.
                worker_handles.retain(|h| !h.is_finished());

                match server.accept_until(&ipc_stop) {
                    Ok(Some(stream)) => {
                        if active_workers.load(Ordering::Relaxed) >= MAX_CONCURRENT_IPC_WORKERS {
                            // Backpressure: handle inline if all 8 worker slots are saturated.
                            let _ = IpcServer::handle_stream(stream, |cmd, peer| {
                                ipc_runtime.handle_command_with_peer(cmd, peer)
                            });
                        } else {
                            active_workers.fetch_add(1, Ordering::Relaxed);
                            let rt = Arc::clone(&ipc_runtime);
                            let cnt = Arc::clone(&active_workers);
                            if let Ok(h) = std::thread::Builder::new()
                                .name("kugua-ipc-worker".to_string())
                                .spawn(move || {
                                    let _ = IpcServer::handle_stream(stream, |cmd, peer| {
                                        rt.handle_command_with_peer(cmd, peer)
                                    });
                                    cnt.fetch_sub(1, Ordering::Relaxed);
                                })
                            {
                                worker_handles.push(h);
                            } else {
                                active_workers.fetch_sub(1, Ordering::Relaxed);
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        tracing::debug!("IPC accept iteration ended: {err}");
                        if !ipc_stop.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            }

            // Join every active IPC worker BEFORE exiting accept thread!
            for h in worker_handles {
                let _ = h.join();
            }

            let (lock, cvar) = &*ipc_wake;
            if let Ok(mut g) = lock.lock() {
                *g = true;
                cvar.notify_all();
            }
        })?;

    let _ = ipc_thread.join();
    {
        let (lock, cvar) = &*wake_pair;
        if let Ok(mut g) = lock.lock() {
            *g = true;
            cvar.notify_all();
        }
    }
    let _ = bg_thread.join();

    let restored = runtime.shutdown_and_restore();
    tracing::info!("KuguaGCService stopped cleanly; restored {restored} processes.");
    Ok(())
}

/// Interactive Session 1+ disk executor used by GUI/CLI when connected to `KuguaGCService`
/// (which runs as `LocalSystem` in Session 0).
///
/// Running user-profile cleanup, WSL `.vhdx` discovery, Desktop Recycle Bin (`FOF_ALLOWUNDO`),
/// Storage Sense (`cleanmgr.exe`), SQLite `VACUUM`, BLAKE3 dedup, and Restart Manager queries
/// inside the logged-in user's own session ensures:
/// 1. `%USERPROFILE%`, `%APPDATA%`, `%LOCALAPPDATA%`, and `%TEMP%` resolve to the REAL user
///    rather than `C:\Windows\System32\config\systemprofile`.
/// 2. Recycled files land in the user's visible Desktop Recycle Bin.
/// 3. Least-privilege: user cleanup runs under the user's own OS token while still honoring
///    `SafetyValidator` and the service's authoritative Fail-Closed state.
pub struct InteractiveDiskExecutor {
    hal: Arc<dyn SystemHal>,
    rule_pack: RulePack,
    env_map: HashMap<String, String>,
    validator: SafetyValidator,
    audit: AuditJournal,
}

impl InteractiveDiskExecutor {
    pub fn new(hal: Arc<dyn SystemHal>, paths: &AppPaths) -> Self {
        let env_map = collect_process_env_upper();
        let rule_pack = RulePack::builtin();
        let validator = SafetyValidator::new(&rule_pack, env_map.clone());
        let audit = AuditJournal::new(paths.audit_log_file.clone(), 10 * 1024 * 1024);
        Self {
            hal,
            rule_pack,
            env_map,
            validator,
            audit,
        }
    }

    pub fn is_disk_only_plan(plan: &ExecutionPlan) -> bool {
        !plan.actions.is_empty()
            && plan.actions.iter().all(|a| {
                matches!(
                    a,
                    PlanAction::RecycleFile { .. }
                        | PlanAction::PermanentDeleteFile { .. }
                        | PlanAction::VacuumSqlite { .. }
                        | PlanAction::RunStorageSenseHandler { .. }
                )
            })
    }

    /// Reconstructs an authoritative `WhitelistState` from `KuguaGCService` status & config.
    /// Strictly Fail-Closed on any IPC error or active service safe-mode flag.
    pub fn whitelist_from_service_ipc(client: &kugua_ipc::IpcClient) -> WhitelistState {
        let status = match client.send(IpcCommand::GetStatus) {
            Ok(IpcResult::Status(st)) => st,
            Ok(IpcResult::Error { code, message }) => {
                return WhitelistState::FailedClosed {
                    reason: format!("Service status unavailable ([{code}] {message})"),
                    fallback_view: KuguaGcConfig::default(),
                };
            }
            _ => {
                return WhitelistState::FailedClosed {
                    reason: "Failed to verify KuguaGCService safety state over IPC".to_string(),
                    fallback_view: KuguaGcConfig::default(),
                };
            }
        };
        let cfg = match client.send(IpcCommand::GetConfig) {
            Ok(IpcResult::Config(c)) => c,
            _ => {
                return WhitelistState::FailedClosed {
                    reason: "Failed to read KuguaGCService config over IPC".to_string(),
                    fallback_view: KuguaGcConfig::default(),
                };
            }
        };
        if status.safe_read_only_mode {
            WhitelistState::FailedClosed {
                reason: status
                    .safe_mode_reason
                    .unwrap_or_else(|| "KuguaGCService is in Fail-Closed Safe Mode".to_string()),
                fallback_view: cfg,
            }
        } else {
            WhitelistState::Healthy(cfg)
        }
    }

    pub fn scan_cleanup(&self, whitelist: &WhitelistState) -> IpcResult {
        self.scan_cleanup_with_progress(whitelist, None, None)
    }

    pub fn scan_cleanup_with_progress(
        &self,
        whitelist: &WhitelistState,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        cancel: Option<&AtomicBool>,
    ) -> IpcResult {
        let winapp2 = load_winapp2_rules(whitelist.config().cleanup.winapp2_path.as_deref());
        let candidates = scan_cleanup_candidates_with_progress(
            &self.rule_pack,
            &winapp2,
            whitelist,
            &self.validator,
            self.hal.as_ref(),
            &self.env_map,
            progress,
            cancel,
        );
        IpcResult::CleanupCandidates(candidates)
    }

    pub fn scan_cleanup_with_control(
        &self,
        whitelist: &WhitelistState,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> IpcResult {
        let _io_guard = (control.intensity() == kugua_domain::types::ScanIntensity::Quiet)
            .then(kugua_sys::BackgroundIoGuard::enter);
        let winapp2 = load_winapp2_rules(whitelist.config().cleanup.winapp2_path.as_deref());
        let candidates = scan_cleanup_candidates_with_control(
            &self.rule_pack,
            &winapp2,
            whitelist,
            &self.validator,
            self.hal.as_ref(),
            &self.env_map,
            progress,
            Some(control),
        );
        IpcResult::CleanupCandidates(candidates)
    }

    pub fn scan_wsl_vhdx(&self) -> IpcResult {
        IpcResult::WslVhdx(scan_wsl_vhdx(&self.env_map))
    }

    pub fn list_local_drives(&self) -> IpcResult {
        IpcResult::Drives(self.hal.list_local_drives())
    }

    pub fn execute_disk_plan(&self, plan: &ExecutionPlan, whitelist: &WhitelistState) -> IpcResult {
        self.audit
            .set_max_bytes(whitelist.config().cleanup.max_audit_log_bytes);
        match self
            .validator
            .validate_plan(plan, whitelist, self.hal.as_ref())
        {
            Ok(validated) => {
                let report = execute_validated_plan_with_tracker(
                    &validated,
                    self.hal.as_ref(),
                    &self.audit,
                    None,
                    None,
                );
                IpcResult::Execution(report)
            }
            Err(violation) => err_res("SAFETY_VIOLATION", violation.to_string()),
        }
    }

    pub fn scan_treemap_local(&self, root: &std::path::Path) -> IpcResult {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return err_res("INVALID_PATH", v.to_string());
        }
        if let Ok(Some(mft_tree)) = self.hal.scan_volume_mft(root) {
            return IpcResult::DiskTreemap(mft_tree);
        }
        IpcResult::DiskTreemap(scan_directory_treemap_fallback(root, 4, 64))
    }

    pub fn scan_treemap_with_control(
        &self,
        root: &std::path::Path,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> IpcResult {
        self.scan_treemap_with_control_detailed(root, progress, control)
            .0
    }

    pub fn scan_treemap_with_control_detailed(
        &self,
        root: &std::path::Path,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> (IpcResult, &'static str) {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return (err_res("INVALID_PATH", v.to_string()), "error");
        }
        let intensity = control.intensity();
        let _io_guard = (intensity == kugua_domain::types::ScanIntensity::Quiet)
            .then(kugua_sys::BackgroundIoGuard::enter);
        if let Some(mtx) = progress {
            if let Ok(mut p) = mtx.lock() {
                p.phase = "treemap".to_string();
                p.current_path = root.to_string_lossy().into_owned();
                p.current_label_zh = "正在尝试直读 NTFS $MFT 主文件表…".to_string();
                p.current_label_en = "Reading NTFS $MFT master file table…".to_string();
                p.completed_rules = 15;
                p.total_rules = 100;
                p.intensity = intensity;
            }
        }
        if let Ok(Some(mft_tree)) = self
            .hal
            .scan_volume_mft_cancellable(root, Some(control.cancel.as_ref()))
        {
            if let Some(mtx) = progress {
                if let Ok(mut p) = mtx.lock() {
                    p.current_label_zh = "NTFS $MFT 极速分析完成".to_string();
                    p.current_label_en = "NTFS $MFT analysis complete".to_string();
                    p.completed_rules = 100;
                    p.total_rules = 100;
                    p.files_scanned = mft_tree.file_count;
                    p.bytes_found = mft_tree.size_bytes;
                    p.candidates_found = mft_tree.children.len();
                    p.cancelled = control.is_cancelled();
                }
            }
            return (IpcResult::DiskTreemap(mft_tree), "ntfs_mft");
        }
        let tree = scan_directory_treemap_with_control(root, 4, 64, progress, Some(control));
        let engine = if intensity == kugua_domain::types::ScanIntensity::Quiet {
            "quiet_fs"
        } else {
            "parallel_fs"
        };
        (IpcResult::DiskTreemap(tree), engine)
    }

    pub fn find_duplicates(&self, root: &std::path::Path, min_bytes: u64) -> IpcResult {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return err_res("INVALID_PATH", v.to_string());
        }
        IpcResult::Duplicates(find_duplicate_files(root, min_bytes.max(1)))
    }

    pub fn find_duplicates_with_control(
        &self,
        root: &std::path::Path,
        min_bytes: u64,
        progress: Option<&Arc<Mutex<ScanProgress>>>,
        control: &ScanControl,
    ) -> IpcResult {
        if let Err(v) = SafetyValidator::validate_path_syntax(root) {
            return err_res("INVALID_PATH", v.to_string());
        }
        let _io_guard = (control.intensity() == kugua_domain::types::ScanIntensity::Quiet)
            .then(kugua_sys::BackgroundIoGuard::enter);
        IpcResult::Duplicates(find_duplicate_files_with_control(
            root,
            min_bytes.max(1),
            progress,
            Some(control),
        ))
    }

    pub fn find_file_locks(&self, path: &std::path::Path) -> IpcResult {
        if let Err(v) = SafetyValidator::validate_path_syntax(path) {
            return err_res("INVALID_PATH", v.to_string());
        }
        match self.hal.find_file_locks(path) {
            Ok(locks) => IpcResult::FileLocks(locks),
            Err(e) => err_res("FILE_LOCK_QUERY_FAILED", e.to_string()),
        }
    }

    pub fn recent_audit_logs(&self, limit: usize) -> Vec<AuditRecord> {
        self.audit.read_recent(limit.min(500)).unwrap_or_default()
    }
}

/// Merges service-side and interactive-user-session audit logs newest-first up to `limit`.
pub fn merge_audit_logs(
    mut service_logs: Vec<AuditRecord>,
    user_logs: Vec<AuditRecord>,
    limit: usize,
) -> Vec<AuditRecord> {
    service_logs.extend(user_logs);
    service_logs.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
    service_logs.truncate(limit.min(500));
    service_logs
}
