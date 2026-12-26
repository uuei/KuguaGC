use crate::config::{MemoryPolicyConfig, WhitelistState};
use crate::lineage::ProcessLineageGraph;
use crate::safety::SafetyValidator;
use crate::types::{
    ExecutionPlan, MemoryAreas, MemorySnapshot, MemoryTrimMode, MemoryTrimReport, PlanAction,
    ProcessInfo, SystemHal,
};
use chrono::{DateTime, Utc};
use std::collections::VecDeque;

const MAX_MEMORY_HISTORY: usize = 120;

pub struct TrimRequest<'a> {
    pub mode: MemoryTrimMode,
    pub automated: bool,
    pub dry_run: bool,
    pub procs: &'a [ProcessInfo],
    pub graph: &'a ProcessLineageGraph,
    pub whitelist: &'a WhitelistState,
    pub validator: &'a SafetyValidator,
    pub foreground_pid: Option<u32>,
    pub now: DateTime<Utc>,
}

/// Smart memory slimming controller with foreground protection, cooldown anti-thrashing,
/// and bounded ring-buffer history for constant RAM footprint.
#[derive(Debug, Default)]
pub struct MemorySlimmer {
    last_trim_at: Option<DateTime<Utc>>,
    history: VecDeque<MemorySnapshot>,
    reports: VecDeque<MemoryTrimReport>,
}

impl MemorySlimmer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_snapshot(&mut self, snap: MemorySnapshot) {
        if self.history.len() >= MAX_MEMORY_HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(snap);
    }

    pub fn history(&self) -> &VecDeque<MemorySnapshot> {
        &self.history
    }

    pub fn recent_reports(&self) -> &VecDeque<MemoryTrimReport> {
        &self.reports
    }

    pub fn cooldown_remaining_secs(&self, min_cooldown_secs: u64, now: DateTime<Utc>) -> u64 {
        if let Some(last) = self.last_trim_at {
            let elapsed = now.signed_duration_since(last).num_seconds().max(0) as u64;
            min_cooldown_secs.saturating_sub(elapsed)
        } else {
            0
        }
    }

    pub fn can_auto_trim(
        &self,
        policy: &MemoryPolicyConfig,
        snap: &MemorySnapshot,
        now: DateTime<Utc>,
    ) -> bool {
        if !policy.auto_trim_enabled {
            return false;
        }
        if snap.memory_load_percent < policy.high_watermark_percent {
            return false;
        }
        self.cooldown_remaining_secs(policy.cooldown_seconds, now) == 0
    }

    /// Builds a read-only `ExecutionPlan` for Gentle or Deep memory slimming.
    /// Protects foreground window process, hardcoded system processes, and user whitelist.
    pub fn build_trim_plan(
        &self,
        req: &TrimRequest<'_>,
        foreground_pid: Option<u32>,
    ) -> (ExecutionPlan, usize, usize) {
        let policy = &req.whitelist.config().memory;
        let excluded = req.whitelist.config().whitelist.normalized_process_set();
        let min_ws_bytes = policy
            .min_process_working_set_mb
            .saturating_mul(1024 * 1024);

        let mut actions = Vec::new();
        let mut skipped_protected = 0usize;
        let mut skipped_excluded = 0usize;

        for p in req.procs {
            if p.pid == 0 || p.pid == 4 {
                skipped_protected += 1;
                continue;
            }
            if policy.protect_foreground_process && Some(p.pid) == foreground_pid {
                skipped_excluded += 1;
                continue;
            }
            if req.validator.is_protected_process_name(&p.name) {
                skipped_protected += 1;
                continue;
            }
            if excluded.contains(&p.name.trim().to_ascii_lowercase()) {
                skipped_excluded += 1;
                continue;
            }
            if p.working_set_bytes < min_ws_bytes {
                continue;
            }
            if req.mode == MemoryTrimMode::Gentle && req.automated {
                let idle = req.graph.idle_seconds(p.pid, req.now);
                if idle < policy.min_idle_seconds && p.has_visible_window {
                    continue;
                }
            }
            actions.push(PlanAction::TrimProcessWorkingSet {
                identity: p.identity(),
                process_name: p.name.clone(),
            });
        }

        let areas = match req.mode {
            MemoryTrimMode::Gentle => MemoryAreas::gentle(),
            MemoryTrimMode::Deep => MemoryAreas::deep(),
        };
        actions.push(PlanAction::PurgeSystemMemory {
            areas,
            mode: req.mode,
        });

        let plan = ExecutionPlan {
            plan_id: format!("mem-trim-{}", req.now.timestamp_millis()),
            created_at: req.now,
            dry_run: req.dry_run,
            automated: req.automated,
            actions,
        };
        (plan, skipped_protected, skipped_excluded)
    }
}

/// Lock-free prepared trim work item allowing callers to release state locks before Win32 syscalls.
pub struct PreparedMemoryTrim {
    pub mode: MemoryTrimMode,
    pub dry_run: bool,
    pub now: DateTime<Utc>,
    pub before: MemorySnapshot,
    pub validated: crate::safety::ValidatedPlan,
    pub skipped_protected: usize,
    pub skipped_excluded: usize,
}

impl MemorySlimmer {
    /// Phase 1 (fast, under state lock): builds and validates the read-only memory trim plan.
    pub fn prepare_trim(
        &self,
        req: &TrimRequest<'_>,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<PreparedMemoryTrim> {
        let before = hal.query_memory()?;
        let fg = req.foreground_pid.or_else(|| hal.foreground_pid());
        let (plan, mut skipped_protected, skipped_excluded) = self.build_trim_plan(req, fg);
        let validated = req.validator.validate_plan(&plan, req.whitelist, hal)?;
        skipped_protected += validated.rejected_actions().len();
        Ok(PreparedMemoryTrim {
            mode: req.mode,
            dry_run: req.dry_run,
            now: req.now,
            before,
            validated,
            skipped_protected,
            skipped_excluded,
        })
    }

    /// Phase 2 (no state lock held!): performs the actual `EmptyWorkingSet` / `NtSetSystemInformation` OS calls.
    pub fn run_prepared_trim(
        prepared: PreparedMemoryTrim,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<MemoryTrimReport> {
        let mut trimmed_processes = 0usize;
        let mut proc_reclaimed = 0u64;
        let mut notes = Vec::new();
        let elevated = hal.is_elevated();

        if !prepared.dry_run {
            for action in prepared.validated.approved_actions() {
                match action {
                    PlanAction::TrimProcessWorkingSet { identity, .. } => {
                        if let Ok(freed) = hal.trim_process_working_set(identity) {
                            trimmed_processes += 1;
                            proc_reclaimed = proc_reclaimed.saturating_add(freed);
                        }
                    }
                    PlanAction::PurgeSystemMemory { areas, .. } => {
                        if elevated {
                            if let Err(err) = hal.purge_system_memory(*areas) {
                                notes.push(format!("System standby purge skipped: {err}"));
                            }
                        } else {
                            notes.push(
                                "Portable non-elevated mode: trimmed user-space working sets only (system standby list requires service/admin elevation).".to_string(),
                            );
                        }
                    }
                    _ => {}
                }
            }
        } else {
            notes.push(format!(
                "Dry-run preview: would trim {} eligible processes.",
                prepared
                    .validated
                    .approved_actions()
                    .iter()
                    .filter(|a| matches!(a, PlanAction::TrimProcessWorkingSet { .. }))
                    .count()
            ));
        }

        let after = hal.query_memory()?;
        let delta = after
            .available_physical_bytes
            .saturating_sub(prepared.before.available_physical_bytes);
        let reclaimed_bytes = delta.max(proc_reclaimed);

        Ok(MemoryTrimReport {
            timestamp: prepared.now,
            mode: prepared.mode,
            dry_run: prepared.dry_run,
            before: prepared.before,
            after,
            reclaimed_bytes,
            trimmed_processes,
            skipped_protected: prepared.skipped_protected,
            skipped_excluded: prepared.skipped_excluded,
            elevated,
            notes,
        })
    }

    /// Reserves the cooldown timestamp immediately under the caller's state lock so concurrent
    /// `TrimMemory` or `ExecutePlan(PurgeSystemMemory)` requests cannot both pass the cooldown gate.
    pub fn mark_trim_started(&mut self, now: DateTime<Utc>) {
        self.last_trim_at = Some(now);
    }

    /// Phase 3 (fast, under state lock): records cooldown timestamp, snapshot, and bounded history.
    pub fn record_trim_report(&mut self, report: &MemoryTrimReport) {
        if !report.dry_run {
            self.last_trim_at = Some(report.timestamp);
        }
        self.record_snapshot(report.after.clone());
        if self.reports.len() >= 30 {
            self.reports.pop_front();
        }
        self.reports.push_back(report.clone());
    }

    /// Convenience synchronous wrapper executing all three phases in sequence.
    pub fn execute_trim(
        &mut self,
        req: &TrimRequest<'_>,
        hal: &dyn SystemHal,
    ) -> anyhow::Result<MemoryTrimReport> {
        let prepared = self.prepare_trim(req, hal)?;
        let report = Self::run_prepared_trim(prepared, hal)?;
        self.record_trim_report(&report);
        Ok(report)
    }
}
