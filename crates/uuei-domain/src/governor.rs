use crate::config::WhitelistState;
use crate::safety::SafetyValidator;
use crate::types::{
    EcoQoSAction, EcoQoSOriginalState, ExecutionPlan, PlanAction, ProcessIdentity, ProcessInfo,
    SystemHal,
};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct ManagedEcoProcess {
    pub identity: ProcessIdentity,
    pub process_name: String,
    pub original: EcoQoSOriginalState,
    pub applied_at: DateTime<Utc>,
}

/// Tracks every process placed into Windows Efficiency Mode (EcoQoS) or suspended via `NtSuspendProcess`,
/// guaranteeing:
/// - Idempotent suspension (never stacks kernel suspend counts!)
/// - Exact original `(priority_class, control_mask, state_mask)` restoration (even for pre-existing EcoQoS apps!)
/// - Retention of entries if a transient restore fails while the process is still alive
/// - PID + CreationTime pruning against PID reuse
#[derive(Debug, Default)]
pub struct EcoQoSTracker {
    managed: HashMap<u32, ManagedEcoProcess>,
    suspended: HashMap<u32, (ProcessIdentity, String)>,
}

impl EcoQoSTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn managed_count(&self) -> usize {
        self.managed.len()
    }

    pub fn suspended_count(&self) -> usize {
        self.suspended.len()
    }

    pub fn is_managed(&self, pid: u32) -> bool {
        self.managed.contains_key(&pid)
    }

    pub fn is_suspended(&self, pid: u32) -> bool {
        self.suspended.contains_key(&pid)
    }

    pub fn get_managed_original(&self, identity: &ProcessIdentity) -> Option<EcoQoSOriginalState> {
        self.managed
            .get(&identity.pid)
            .filter(|e| e.identity == *identity)
            .map(|e| e.original)
    }

    pub fn suspended_identities(&self) -> Vec<(ProcessIdentity, String)> {
        self.suspended.values().cloned().collect()
    }

    /// Atomically persists active suspended identities so even under `panic = "abort"` or
    /// abrupt service termination, the next startup resumes stranded frozen processes cleanly.
    pub fn save_suspended_recovery(&self, path: &std::path::Path) {
        if self.suspended.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return;
            }
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let entries: Vec<&ProcessIdentity> = self.suspended.values().map(|(id, _)| id).collect();
        if let Ok(json) = serde_json::to_vec(&entries) {
            use std::io::Write;
            use std::sync::atomic::{AtomicU64, Ordering};
            static RECOVERY_SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = RECOVERY_SEQ.fetch_add(1, Ordering::Relaxed);
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("suspended_recovery.json");
            let tmp =
                path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
            {
                if f.write_all(&json).is_ok() && f.sync_all().is_ok() {
                    drop(f);
                    let _ = std::fs::rename(&tmp, path);
                } else {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
    }

    /// Resumes any still-matching suspended processes left behind by a prior crash (`panic = "abort"`).
    pub fn recover_suspended_from_disk(path: &std::path::Path, hal: &dyn SystemHal) -> usize {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return 0;
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 256 * 1024 {
            return 0;
        }
        let Ok(raw) = std::fs::read(path) else {
            return 0;
        };
        let Ok(identities) = serde_json::from_slice::<Vec<ProcessIdentity>>(&raw) else {
            let _ = std::fs::remove_file(path);
            return 0;
        };
        let mut resumed = 0usize;
        for id in identities {
            if let Ok(Some(live)) = hal.query_process_identity(id.pid) {
                if live == id && hal.resume_process(&id).is_ok() {
                    resumed += 1;
                }
            }
        }
        let _ = std::fs::remove_file(path);
        resumed
    }

    /// Restores ONLY EcoQoS-throttled processes (leaving explicitly user-frozen apps untouched).
    /// Used when Session 0 `UI_CONTEXT_TTL` expires so foreground apps are never stranded at `IDLE`.
    pub fn restore_managed_eco_only(
        &mut self,
        whitelist: &WhitelistState,
        validator: &SafetyValidator,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<usize> {
        let excluded: HashSet<String> = HashSet::new();
        let mut count = 0usize;
        let eco_keys: Vec<u32> = self.managed.keys().copied().collect();
        for pid in eco_keys {
            let Some(entry) = self.managed.get(&pid).cloned() else {
                continue;
            };
            match validator.validate_process_action_with_set(
                &entry.identity,
                &entry.process_name,
                whitelist,
                &excluded,
                hal,
                true,
            ) {
                Ok(()) => {
                    if hal
                        .set_process_eco_qos(&entry.identity, EcoQoSAction::Restore(entry.original))
                        .is_ok()
                    {
                        self.managed.remove(&pid);
                        count += 1;
                    }
                }
                Err(_) => {
                    self.managed.remove(&pid);
                }
            }
        }
        Ok(count)
    }

    /// Reconciles EcoQoS state against live processes and current foreground window:
    /// - Foreground process & excluded processes are IMMEDIATELY restored to exact original state.
    /// - Eligible background processes are throttled to EcoQoS.
    /// - Dead or PID-reused entries are pruned by `(pid, creation_time_100ns)`.
    pub fn reconcile_background_eco_qos(
        &mut self,
        procs: &[ProcessInfo],
        foreground_pid: Option<u32>,
        whitelist: &WhitelistState,
        validator: &SafetyValidator,
        hal: &dyn SystemHal,
        now: DateTime<Utc>,
    ) -> anyhow::Result<(usize, usize)> {
        if !whitelist.is_healthy() || !whitelist.config().governor.auto_eco_qos_enabled {
            let restored = self.restore_all(whitelist, validator, hal)?;
            return Ok((0, restored));
        }

        let excluded = whitelist.config().whitelist.normalized_process_set();
        let live_identities: HashMap<u32, u64> = procs
            .iter()
            .map(|p| (p.pid, p.creation_time_100ns))
            .collect();

        // Prune dead OR PID-reused entries using `(pid, creation_time_100ns)`!
        self.managed.retain(|pid, entry| {
            live_identities
                .get(pid)
                .map(|&ct| ct == entry.identity.creation_time_100ns)
                .unwrap_or(false)
        });
        self.suspended.retain(|pid, (id, _)| {
            live_identities
                .get(pid)
                .map(|&ct| ct == id.creation_time_100ns)
                .unwrap_or(false)
        });

        let mut throttled = 0usize;
        let mut restored = 0usize;

        for p in procs {
            let is_fg = Some(p.pid) == foreground_pid;
            let is_excluded = excluded.contains(&p.name.trim().to_ascii_lowercase())
                || validator.is_protected_process_name(&p.name);

            if is_fg || is_excluded {
                if let Some(entry) = self.managed.get(&p.pid).cloned() {
                    if validator
                        .validate_process_action_with_set(
                            &entry.identity,
                            &entry.process_name,
                            whitelist,
                            &excluded,
                            hal,
                            true,
                        )
                        .is_ok()
                        && hal
                            .set_process_eco_qos(
                                &entry.identity,
                                EcoQoSAction::Restore(entry.original),
                            )
                            .is_ok()
                    {
                        self.managed.remove(&p.pid);
                        restored += 1;
                    }
                }
                continue;
            }

            if self.managed.contains_key(&p.pid) || self.suspended.contains_key(&p.pid) {
                continue;
            }

            let identity = p.identity();
            if validator
                .validate_process_action_with_set(
                    &identity, &p.name, whitelist, &excluded, hal, false,
                )
                .is_err()
            {
                continue;
            }

            if let Ok(original) = hal.set_process_eco_qos(&identity, EcoQoSAction::Throttle) {
                self.managed.insert(
                    p.pid,
                    ManagedEcoProcess {
                        identity,
                        process_name: p.name.clone(),
                        original,
                        applied_at: now,
                    },
                );
                throttled += 1;
            }
        }

        Ok((throttled, restored))
    }

    pub fn record_external_throttle(
        &mut self,
        identity: ProcessIdentity,
        process_name: String,
        original: EcoQoSOriginalState,
        now: DateTime<Utc>,
    ) {
        self.managed
            .entry(identity.pid)
            .or_insert(ManagedEcoProcess {
                identity,
                process_name,
                original,
                applied_at: now,
            });
    }

    pub fn remove_managed(&mut self, pid: u32) {
        self.managed.remove(&pid);
    }

    pub fn is_suspended_identity(&self, identity: &ProcessIdentity) -> bool {
        self.suspended
            .get(&identity.pid)
            .map(|(existing, _)| existing == identity)
            .unwrap_or(false)
    }

    pub fn record_external_suspend(&mut self, identity: ProcessIdentity, process_name: String) {
        self.suspended
            .insert(identity.pid, (identity, process_name));
    }

    pub fn remove_suspended(&mut self, pid: u32) {
        self.suspended.remove(&pid);
    }

    /// Builds a restore-only plan for all currently tracked EcoQoS & suspended processes.
    pub fn build_restore_all_plan(&self, now: DateTime<Utc>) -> ExecutionPlan {
        let mut actions = Vec::with_capacity(self.managed.len() + self.suspended.len());
        for entry in self.managed.values() {
            actions.push(PlanAction::SetEcoQoS {
                identity: entry.identity.clone(),
                process_name: entry.process_name.clone(),
                action: EcoQoSAction::Restore(entry.original),
            });
        }
        for (identity, name) in self.suspended.values() {
            actions.push(PlanAction::ResumeProcess {
                identity: identity.clone(),
                process_name: name.clone(),
            });
        }
        ExecutionPlan {
            plan_id: format!("restore-all-{}", now.timestamp_millis()),
            created_at: now,
            dry_run: false,
            automated: false,
            actions,
        }
    }

    /// Restores every EcoQoS-throttled and suspended process back to its exact original state.
    /// Retains any still-alive entry whose restore transiently failed so callers can retry.
    pub fn restore_all(
        &mut self,
        whitelist: &WhitelistState,
        validator: &SafetyValidator,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<usize> {
        let excluded: HashSet<String> = HashSet::new();
        let mut count = 0usize;

        let eco_keys: Vec<u32> = self.managed.keys().copied().collect();
        for pid in eco_keys {
            let Some(entry) = self.managed.get(&pid).cloned() else {
                continue;
            };
            match validator.validate_process_action_with_set(
                &entry.identity,
                &entry.process_name,
                whitelist,
                &excluded,
                hal,
                true,
            ) {
                Ok(()) => {
                    if hal
                        .set_process_eco_qos(&entry.identity, EcoQoSAction::Restore(entry.original))
                        .is_ok()
                    {
                        self.managed.remove(&pid);
                        count += 1;
                    }
                }
                Err(_) => {
                    // Process exited or PID reused — drop stale tracking record cleanly.
                    self.managed.remove(&pid);
                }
            }
        }

        let susp_keys: Vec<u32> = self.suspended.keys().copied().collect();
        for pid in susp_keys {
            let Some((identity, name)) = self.suspended.get(&pid).cloned() else {
                continue;
            };
            match validator
                .validate_process_action_with_set(&identity, &name, whitelist, &excluded, hal, true)
            {
                Ok(()) => {
                    if hal.resume_process(&identity).is_ok() {
                        self.suspended.remove(&pid);
                        count += 1;
                    }
                }
                Err(_) => {
                    self.suspended.remove(&pid);
                }
            }
        }

        Ok(count)
    }

    /// Idempotently freezes (suspends) a non-foreground, non-protected process.
    /// Refuses double-suspension so kernel `NtSuspendProcess` suspend counters never stack.
    #[allow(clippy::too_many_arguments)]
    pub fn freeze_process(
        &mut self,
        identity: &ProcessIdentity,
        process_name: &str,
        trim_after_suspend: bool,
        foreground_pid: Option<u32>,
        whitelist: &WhitelistState,
        validator: &SafetyValidator,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<u64> {
        if Some(identity.pid) == foreground_pid {
            anyhow::bail!(
                "Refusing to freeze active foreground process {} (PID {})",
                process_name,
                identity.pid
            );
        }
        if let Some((existing, _)) = self.suspended.get(&identity.pid) {
            if existing == identity {
                // Already frozen — idempotent no-op to avoid stacking NtSuspendProcess counters!
                return Ok(0);
            }
        }
        validator.validate_process_action(identity, process_name, whitelist, hal, false)?;
        hal.suspend_process(identity)?;
        self.suspended
            .insert(identity.pid, (identity.clone(), process_name.to_string()));
        let trimmed = if trim_after_suspend {
            hal.trim_process_working_set(identity).unwrap_or(0)
        } else {
            0
        };
        Ok(trimmed)
    }

    pub fn thaw_process(
        &mut self,
        identity: &ProcessIdentity,
        process_name: &str,
        whitelist: &WhitelistState,
        validator: &SafetyValidator,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<()> {
        validator.validate_process_action(identity, process_name, whitelist, hal, true)?;
        hal.resume_process(identity)?;
        self.suspended.remove(&identity.pid);
        Ok(())
    }
}
