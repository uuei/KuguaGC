use crate::audit::{AuditJournal, AuditRecord};
use crate::config::WhitelistState;
use crate::rules::{expand_env_template, glob_match_ci, RulePack, Winapp2Entry, Winapp2ExcludeKey};
use crate::safety::{normalize_path_for_policy, SafetyValidator, ValidatedPlan};
use crate::types::{
    ActionExecutionResult, CleanupCandidate, CleanupCategory, DiskTreemapNode, DuplicateGroup,
    ExecutionPlan, ExecutionReport, PlanAction, RiskLevel, ScanIntensity, SystemHal, WslVhdxInfo,
};
use chrono::Utc;
use jwalk::{Parallelism, WalkDir};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const MAX_DUPLICATE_FILES_SCAN: usize = 250_000;
const MAX_FALLBACK_TREE_DEPTH: usize = 128;
const MAX_SCAN_FILES_PER_TARGET: usize = 120_000;
const EXPLICIT_FILE_LIST_THRESHOLD: usize = 2_000;

/// Thread-safe scan throttle, pause, and instant-cancellation controller shared across
/// Space Cleaner, Disk Map Treemap, and BLAKE3 Duplicate Finder.
#[derive(Debug, Clone)]
pub struct ScanControl {
    pub cancel: Arc<AtomicBool>,
    pub paused: Arc<AtomicBool>,
    pub intensity: Arc<AtomicU8>,
    started_at: Instant,
    last_yield_ms: Arc<AtomicU64>,
}

impl Default for ScanControl {
    fn default() -> Self {
        Self::new(ScanIntensity::Quiet)
    }
}

impl ScanControl {
    pub fn new(intensity: ScanIntensity) -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            intensity: Arc::new(AtomicU8::new(intensity.as_u8())),
            started_at: Instant::now(),
            last_yield_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn from_cancel_flag(cancel: Arc<AtomicBool>, intensity: ScanIntensity) -> Self {
        Self {
            cancel,
            paused: Arc::new(AtomicBool::new(false)),
            intensity: Arc::new(AtomicU8::new(intensity.as_u8())),
            started_at: Instant::now(),
            last_yield_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn reset(&self, intensity: ScanIntensity) {
        self.cancel.store(false, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
        self.intensity.store(intensity.as_u8(), Ordering::Relaxed);
        self.last_yield_ms.store(
            self.started_at.elapsed().as_millis() as u64,
            Ordering::Relaxed,
        );
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.paused.store(false, Ordering::Relaxed);
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn intensity(&self) -> ScanIntensity {
        ScanIntensity::from_u8(self.intensity.load(Ordering::Relaxed))
    }

    pub fn set_intensity(&self, intensity: ScanIntensity) {
        self.intensity.store(intensity.as_u8(), Ordering::Relaxed);
    }

    pub fn walk_parallelism(&self) -> Parallelism {
        match self.intensity() {
            ScanIntensity::Quiet => Parallelism::Serial,
            ScanIntensity::Balanced => {
                Parallelism::RayonNewPool(ScanIntensity::Balanced.worker_threads())
            }
            ScanIntensity::Turbo => {
                Parallelism::RayonNewPool(ScanIntensity::Turbo.worker_threads())
            }
        }
    }

    /// Blocks gently while paused (releasing CPU & disk queues), waking immediately on resume or cancel.
    /// Returns `true` if cancelled.
    pub fn check_pause_or_cancel(&self, progress: Option<&Arc<Mutex<ScanProgress>>>) -> bool {
        if self.is_cancelled() {
            if let Some(mtx) = progress {
                if let Ok(mut p) = mtx.lock() {
                    p.cancelled = true;
                    p.paused = false;
                }
            }
            return true;
        }
        if self.is_paused() {
            if let Some(mtx) = progress {
                if let Ok(mut p) = mtx.lock() {
                    p.paused = true;
                }
            }
            while self.is_paused() {
                if self.is_cancelled() {
                    if let Some(mtx) = progress {
                        if let Ok(mut p) = mtx.lock() {
                            p.cancelled = true;
                            p.paused = false;
                        }
                    }
                    return true;
                }
                std::thread::sleep(Duration::from_millis(35));
            }
            if let Some(mtx) = progress {
                if let Ok(mut p) = mtx.lock() {
                    p.paused = false;
                }
            }
        }
        self.is_cancelled()
    }

    /// Time-budgeted pacing yield so Quiet/Balanced scans NEVER saturate SSD queues or spin up fans,
    /// while avoiding Windows' 15.6ms timer-quantum trap caused by per-128-entry `sleep(2ms)` calls.
    pub fn throttle_yield(&self, entries_seen: u64) {
        match self.intensity() {
            ScanIntensity::Quiet => {
                if (entries_seen & 0x3FF) == 0 {
                    let now_ms = self.started_at.elapsed().as_millis() as u64;
                    let prev = self.last_yield_ms.load(Ordering::Relaxed);
                    if now_ms.saturating_sub(prev) >= 60
                        && self
                            .last_yield_ms
                            .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                            .is_ok()
                    {
                        std::thread::sleep(Duration::from_millis(4));
                    }
                }
            }
            ScanIntensity::Balanced => {
                if (entries_seen & 0xFFF) == 0 {
                    let now_ms = self.started_at.elapsed().as_millis() as u64;
                    let prev = self.last_yield_ms.load(Ordering::Relaxed);
                    if now_ms.saturating_sub(prev) >= 180
                        && self
                            .last_yield_ms
                            .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                            .is_ok()
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            ScanIntensity::Turbo => {}
        }
    }
}

/// Live progress telemetry emitted while Cleanup, Treemap, or Duplicate scans run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanProgress {
    pub current_label_zh: String,
    pub current_label_en: String,
    #[serde(default)]
    pub current_path: String,
    #[serde(default)]
    pub phase: String,
    pub completed_rules: usize,
    pub total_rules: usize,
    pub files_scanned: u64,
    pub candidates_found: usize,
    pub bytes_found: u64,
    pub cancelled: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub intensity: ScanIntensity,
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Relaxed))
}

fn update_progress_rule(
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    label_zh: &str,
    label_en: &str,
    completed_rules: usize,
    total_rules: usize,
    candidates_found: usize,
    bytes_found: u64,
) {
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            p.current_label_zh.clear();
            p.current_label_zh.push_str(label_zh);
            p.current_label_en.clear();
            p.current_label_en.push_str(label_en);
            p.completed_rules = completed_rules;
            p.total_rules = total_rules;
            p.candidates_found = candidates_found;
            p.bytes_found = bytes_found;
        }
    }
}

fn update_progress_path(progress: Option<&Arc<Mutex<ScanProgress>>>, path: &Path) {
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            p.current_path = path.to_string_lossy().into_owned();
        }
    }
}

fn add_progress_files(progress: Option<&Arc<Mutex<ScanProgress>>>, delta_files: u64) {
    if delta_files == 0 {
        return;
    }
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            p.files_scanned = p.files_scanned.saturating_add(delta_files);
        }
    }
}

fn add_progress_bytes(progress: Option<&Arc<Mutex<ScanProgress>>>, delta_bytes: u64) {
    if delta_bytes == 0 {
        return;
    }
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            p.bytes_found = p.bytes_found.saturating_add(delta_bytes);
        }
    }
}

/// Scans built-in AI/Dev TOML rules, dormant project artifacts, and Winapp2.ini rules
/// into read-only `CleanupCandidate` entries (never deletes during scan!).
pub fn scan_cleanup_candidates(
    rule_pack: &RulePack,
    winapp2_rules: &[Winapp2Entry],
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    hal: &dyn SystemHal,
    env_map: &HashMap<String, String>,
) -> Vec<CleanupCandidate> {
    scan_cleanup_candidates_with_control(
        rule_pack,
        winapp2_rules,
        whitelist,
        validator,
        hal,
        env_map,
        None,
        None,
    )
}

/// Backwards-compatible wrapper accepting a raw `AtomicBool` cancel flag.
#[allow(clippy::too_many_arguments)]
pub fn scan_cleanup_candidates_with_progress(
    rule_pack: &RulePack,
    winapp2_rules: &[Winapp2Entry],
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    hal: &dyn SystemHal,
    env_map: &HashMap<String, String>,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    cancel: Option<&AtomicBool>,
) -> Vec<CleanupCandidate> {
    let ctrl = cancel.map(|c| {
        let copy = Arc::new(AtomicBool::new(c.load(Ordering::Relaxed)));
        // If caller passed a raw flag, prefer the direct path unless cancelled.
        ScanControl::from_cancel_flag(copy, whitelist.config().scan_intensity)
    });
    if cancel.is_some() {
        // Honor caller's exact `&AtomicBool` live without indirection.
        return scan_cleanup_candidates_internal(
            rule_pack,
            winapp2_rules,
            whitelist,
            validator,
            hal,
            env_map,
            progress,
            cancel,
            None,
        );
    }
    scan_cleanup_candidates_with_control(
        rule_pack,
        winapp2_rules,
        whitelist,
        validator,
        hal,
        env_map,
        progress,
        ctrl.as_ref(),
    )
}

/// High-speed, throttled, pausable & instantaneously cancellable cleanup scanner.
#[allow(clippy::too_many_arguments)]
pub fn scan_cleanup_candidates_with_control(
    rule_pack: &RulePack,
    winapp2_rules: &[Winapp2Entry],
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    hal: &dyn SystemHal,
    env_map: &HashMap<String, String>,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    control: Option<&ScanControl>,
) -> Vec<CleanupCandidate> {
    scan_cleanup_candidates_internal(
        rule_pack,
        winapp2_rules,
        whitelist,
        validator,
        hal,
        env_map,
        progress,
        control.map(|c| c.cancel.as_ref()),
        control,
    )
}

#[allow(clippy::too_many_arguments)]
fn scan_cleanup_candidates_internal(
    rule_pack: &RulePack,
    winapp2_rules: &[Winapp2Entry],
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    hal: &dyn SystemHal,
    env_map: &HashMap<String, String>,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    cancel: Option<&AtomicBool>,
    control: Option<&ScanControl>,
) -> Vec<CleanupCandidate> {
    let cfg = whitelist.config();
    let disabled: std::collections::HashSet<&str> = cfg
        .whitelist
        .disabled_rule_ids
        .iter()
        .map(String::as_str)
        .collect();
    let compiled_excludes = validator.compile_excluded_paths(whitelist);
    let mut candidates = Vec::new();
    let mut total_found_bytes = 0u64;
    let now = SystemTime::now();

    let enabled_disk_count = rule_pack
        .disk_rules
        .iter()
        .filter(|r| !disabled.contains(r.id.as_str()) && r.category != CleanupCategory::WslDocker)
        .count();
    let enabled_winapp2_count = winapp2_rules
        .iter()
        .filter(|e| !disabled.contains(e.id.as_str()) && e.risk != RiskLevel::Protected)
        .count();
    let total_rules = (enabled_disk_count + enabled_winapp2_count).max(1);
    let mut completed_rules = 0usize;

    let eff_intensity = control
        .map(ScanControl::intensity)
        .unwrap_or(cfg.scan_intensity);
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            *p = ScanProgress {
                current_label_zh: "正在准备扫描规则…".to_string(),
                current_label_en: "Preparing cleanup rules…".to_string(),
                current_path: String::new(),
                phase: "cleanup".to_string(),
                completed_rules: 0,
                total_rules,
                files_scanned: 0,
                candidates_found: 0,
                bytes_found: 0,
                cancelled: false,
                paused: false,
                intensity: eff_intensity,
            };
        }
    }

    let check_stop = |progress: Option<&Arc<Mutex<ScanProgress>>>| -> bool {
        if let Some(ctrl) = control {
            ctrl.check_pause_or_cancel(progress)
        } else if is_cancelled(cancel) {
            if let Some(mtx) = progress {
                if let Ok(mut p) = mtx.lock() {
                    p.cancelled = true;
                }
            }
            true
        } else {
            false
        }
    };

    // 1. Path-based AI/Dev/System rules
    for rule in &rule_pack.disk_rules {
        if disabled.contains(rule.id.as_str()) || rule.category == CleanupCategory::WslDocker {
            continue;
        }
        if check_stop(progress) {
            break;
        }

        update_progress_rule(
            progress,
            &rule.name_zh,
            &rule.name_en,
            completed_rules,
            total_rules,
            candidates.len(),
            total_found_bytes,
        );

        if rule.category == CleanupCategory::DevArtifacts && !rule.artifact_dirs.is_empty() {
            let dormant = scan_dormant_project_artifacts(
                &cfg.cleanup.project_scan_roots,
                rule,
                cfg.cleanup.dormant_project_days,
                whitelist,
                validator,
                &compiled_excludes,
                hal,
                progress,
                cancel,
                control,
            );
            for c in &dormant {
                total_found_bytes = total_found_bytes.saturating_add(c.estimated_bytes);
            }
            candidates.extend(dormant);
            completed_rules += 1;
            continue;
        }

        let effective_idle = if rule.id == "ai.ollama.models" {
            cfg.cleanup.ollama_idle_days
        } else {
            rule.min_idle_days
        };

        let mut seen_rule_paths = std::collections::HashSet::new();
        for raw_tpl in &rule.paths {
            if check_stop(progress) {
                break;
            }
            let Some(expanded) = expand_env_template(raw_tpl, env_map) else {
                continue;
            };
            for target_path in expand_single_wildcard_path(&expanded) {
                if check_stop(progress) {
                    break;
                }
                let norm_key = normalize_path_for_policy(&target_path.to_string_lossy());
                if norm_key.is_empty() || !seen_rule_paths.insert(norm_key.clone()) {
                    continue;
                }
                let Ok(meta) = std::fs::symlink_metadata(&target_path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }

                // SystemTemp roots (`%TEMP%`, `%LOCALAPPDATA%\Temp`) are intentionally listed in
                // `protected_exact_roots` so the directory itself is NEVER deleted, while aged child
                // files inside them ARE cleanable. Validate syntax + non-reparse + canonical path on
                // the container once, then validate child entries fast in-memory during scan!
                let is_temp_container =
                    rule.category == CleanupCategory::SystemTemp && meta.is_dir();
                if is_temp_container {
                    if !whitelist.is_healthy()
                        || SafetyValidator::validate_path_syntax(&target_path).is_err()
                        || !matches!(hal.is_reparse_or_symlink(&target_path), Ok(false))
                        || hal.canonicalize_final_path(&target_path).is_err()
                    {
                        continue;
                    }
                } else if validator
                    .validate_cleanup_path(&target_path, whitelist, hal)
                    .is_err()
                {
                    continue;
                }

                update_progress_path(progress, &target_path);
                let (size_bytes, idle_days, matched_files, skipped_any) = collect_path_files_safely(
                    &target_path,
                    &rule.exclude_globs,
                    effective_idle,
                    now,
                    validator,
                    whitelist,
                    &compiled_excludes,
                    progress,
                    cancel,
                    control,
                );
                if size_bytes == 0 || matched_files.is_empty() {
                    continue;
                }

                // Always emit explicit file-level `matched_files` when:
                // - scanning a SystemTemp container (root directory itself MUST NEVER be deleted),
                // - any file was skipped (newer than `min_idle_days`, excluded, protected, symlink, or hit scan cap),
                // - `exclude_globs` is non-empty, or
                // - `effective_idle > 0` with a modest file list (<= EXPLICIT_FILE_LIST_THRESHOLD).
                // When every file in a huge non-temp cache dir is already idle with zero exclusions
                // and zero skipped files, directory-level Recycle Bin deletion is 1000x faster!
                let explicit_files = if meta.is_dir()
                    && (is_temp_container
                        || skipped_any
                        || !rule.exclude_globs.is_empty()
                        || (effective_idle > 0
                            && matched_files.len() <= EXPLICIT_FILE_LIST_THRESHOLD))
                {
                    matched_files
                } else {
                    Vec::new()
                };

                let norm_slash = norm_key.replace('\\', "/");
                let requires_elevation =
                    norm_slash.contains("/programdata/") || norm_slash.contains("/windows/");

                total_found_bytes = total_found_bytes.saturating_add(size_bytes);
                candidates.push(CleanupCandidate {
                    id: format!("{}::{}", rule.id, target_path.to_string_lossy()),
                    rule_id: rule.id.clone(),
                    category: rule.category,
                    title_zh: rule.name_zh.clone(),
                    title_en: rule.name_en.clone(),
                    reason_zh: rule.description_zh.clone(),
                    reason_en: rule.description_en.clone(),
                    path: target_path,
                    matched_files: explicit_files,
                    estimated_bytes: size_bytes,
                    idle_days,
                    risk: rule.risk,
                    selected_by_default: rule.risk == RiskLevel::Safe,
                    requires_elevation,
                    use_recycle_bin: cfg.cleanup.recycle_bin_first,
                    git_dirty: None,
                });
            }
        }
        completed_rules += 1;
    }

    // 2. Winapp2.ini rules (honoring DetectFile, FileKey patterns, ExcludeKey, and REMOVESELF!)
    for entry in winapp2_rules {
        if disabled.contains(entry.id.as_str()) || entry.risk == RiskLevel::Protected {
            continue;
        }
        if check_stop(progress) {
            break;
        }

        update_progress_rule(
            progress,
            &entry.name,
            &entry.name,
            completed_rules,
            total_rules,
            candidates.len(),
            total_found_bytes,
        );

        // Honor DetectFile gating when DetectFile entries are present and no Detect reg keys override.
        if !entry.detect_files.is_empty() && entry.detect_reg_keys.is_empty() {
            let any_detected = entry.detect_files.iter().any(|df| {
                expand_env_template(df, env_map)
                    .map(|p| {
                        expand_single_wildcard_path(&p)
                            .into_iter()
                            .any(|x| x.exists())
                    })
                    .unwrap_or(false)
            });
            if !any_detected {
                completed_rules += 1;
                continue;
            }
        }

        let expanded_excludes = expand_winapp2_excludes(&entry.exclude_keys, env_map);

        for fk in &entry.file_keys {
            if check_stop(progress) {
                break;
            }
            let Some(base_expanded) = expand_env_template(&fk.base_path, env_map) else {
                continue;
            };
            for target_dir in expand_single_wildcard_path(&base_expanded) {
                if check_stop(progress) {
                    break;
                }
                if !target_dir.exists() {
                    continue;
                }
                if validator
                    .validate_cleanup_path(&target_dir, whitelist, hal)
                    .is_err()
                {
                    continue;
                }
                update_progress_path(progress, &target_dir);
                let (bytes, idle_days, matched_files, skipped_any) = collect_winapp2_matches(
                    &target_dir,
                    &fk.patterns,
                    fk.recurse,
                    &expanded_excludes,
                    now,
                    validator,
                    whitelist,
                    &compiled_excludes,
                    progress,
                    cancel,
                    control,
                );
                if bytes == 0 || matched_files.is_empty() {
                    continue;
                }

                // Only allow directory-level deletion if REMOVESELF is set, wildcard-all, zero excludes, AND zero skipped files!
                let can_remove_dir = fk.remove_self
                    && !skipped_any
                    && expanded_excludes.is_empty()
                    && fk.patterns.iter().any(|p| p == "*.*" || p == "*");

                total_found_bytes = total_found_bytes.saturating_add(bytes);
                candidates.push(CleanupCandidate {
                    id: format!("{}::{}", entry.id, target_dir.to_string_lossy()),
                    rule_id: entry.id.clone(),
                    category: CleanupCategory::Winapp2,
                    title_zh: format!("[Winapp2] {}", entry.name),
                    title_en: format!("[Winapp2] {}", entry.name),
                    reason_zh: entry.warning.clone().unwrap_or_else(|| {
                        format!(
                            "社区规则分类：{}（精准匹配 {} 个文件）",
                            entry.section,
                            matched_files.len()
                        )
                    }),
                    reason_en: entry.warning.clone().unwrap_or_else(|| {
                        format!(
                            "Community rule ({}, {} matched files)",
                            entry.section,
                            matched_files.len()
                        )
                    }),
                    path: target_dir,
                    matched_files: if can_remove_dir {
                        Vec::new()
                    } else {
                        matched_files
                    },
                    estimated_bytes: bytes,
                    idle_days,
                    risk: entry.risk,
                    selected_by_default: entry.risk == RiskLevel::Safe && entry.default_enabled,
                    requires_elevation: false,
                    use_recycle_bin: cfg.cleanup.recycle_bin_first,
                    git_dirty: None,
                });
            }
        }
        completed_rules += 1;
    }

    update_progress_rule(
        progress,
        "扫描完成",
        "Scan complete",
        total_rules,
        total_rules,
        candidates.len(),
        total_found_bytes,
    );

    candidates.sort_by_key(|a| std::cmp::Reverse(a.estimated_bytes));
    candidates
}

#[allow(clippy::too_many_arguments)]
fn scan_dormant_project_artifacts(
    roots: &[PathBuf],
    rule: &crate::rules::DiskRule,
    min_idle_days: u64,
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    compiled_excludes: &[String],
    hal: &dyn SystemHal,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    cancel: Option<&AtomicBool>,
    control: Option<&ScanControl>,
) -> Vec<CleanupCandidate> {
    let now = SystemTime::now();
    let mut found = Vec::new();
    let par = control
        .map(ScanControl::walk_parallelism)
        .unwrap_or(Parallelism::Serial);

    for root in roots {
        if control.is_some_and(|c| c.check_pause_or_cancel(progress)) || is_cancelled(cancel) {
            break;
        }
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .parallelism(par.clone())
            .follow_links(false)
            .max_depth(4)
            .into_iter()
            .flatten()
        {
            if control.is_some_and(|c| c.check_pause_or_cancel(progress)) || is_cancelled(cancel) {
                break;
            }
            if !entry.file_type().is_dir() {
                continue;
            }
            let dir_path = entry.path();
            let has_marker = rule
                .project_markers
                .iter()
                .any(|m| dir_path.join(m).exists());
            if !has_marker {
                continue;
            }

            let project_idle_days = compute_project_idle_days(&dir_path, now);
            if project_idle_days < min_idle_days {
                continue;
            }
            let git_dirty = detect_git_dirty_heuristic(&dir_path);

            for art in &rule.artifact_dirs {
                if control.is_some_and(|c| c.check_pause_or_cancel(progress))
                    || is_cancelled(cancel)
                {
                    break;
                }
                let art_path = dir_path.join(art);
                if !art_path.is_dir() {
                    continue;
                }
                if validator
                    .validate_cleanup_path(&art_path, whitelist, hal)
                    .is_err()
                {
                    continue;
                }
                let (bytes, _, _, _) = collect_path_files_safely(
                    &art_path,
                    &rule.exclude_globs,
                    0,
                    now,
                    validator,
                    whitelist,
                    compiled_excludes,
                    progress,
                    cancel,
                    control,
                );
                if bytes < 1024 * 1024 {
                    continue;
                }
                let project_name = dir_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("project");
                found.push(CleanupCandidate {
                    id: format!("{}::{}", rule.id, art_path.to_string_lossy()),
                    rule_id: rule.id.clone(),
                    category: CleanupCategory::DevArtifacts,
                    title_zh: format!("沉睡项目构建产物：{project_name}/{art}"),
                    title_en: format!("Dormant project artifact: {project_name}/{art}"),
                    reason_zh: format!(
                        "项目已沉睡 {} 天{}；删除后可通过包管理器重新构建。",
                        project_idle_days,
                        if git_dirty == Some(true) {
                            "（检测到 Git 工作区可能有未提交改动，请确认）"
                        } else {
                            ""
                        }
                    ),
                    reason_en: format!(
                        "Project idle for {} days{}; rebuildable via build tool.",
                        project_idle_days,
                        if git_dirty == Some(true) {
                            " (Git worktree may have uncommitted changes)"
                        } else {
                            ""
                        }
                    ),
                    path: art_path,
                    matched_files: Vec::new(),
                    estimated_bytes: bytes,
                    idle_days: project_idle_days,
                    risk: RiskLevel::Review,
                    selected_by_default: false,
                    requires_elevation: false,
                    use_recycle_bin: whitelist.config().cleanup.recycle_bin_first,
                    git_dirty,
                });
            }
        }
    }
    found
}

fn is_skipped_source_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "target"
            | "node_modules"
            | ".venv"
            | "venv"
            | "dist"
            | "build"
            | ".next"
            | ".turbo"
            | "__pycache__"
    )
}

/// Recursively checks non-artifact project files (depth <= 6) so edits inside `src/`/`crates/`
/// accurately reflect active projects rather than falsely marking them dormant!
pub fn compute_project_idle_days(project_dir: &Path, now: SystemTime) -> u64 {
    let mut latest = SystemTime::UNIX_EPOCH;
    let mut stack = vec![(project_dir.to_path_buf(), 0usize)];
    let mut visited = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 || visited > 10_000 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if is_skipped_source_dir(&s) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if let Ok(m) = meta.modified() {
                if m > latest {
                    latest = m;
                }
            }
            if meta.is_dir() && depth < 6 {
                stack.push((entry.path(), depth + 1));
            }
        }
    }

    if latest == SystemTime::UNIX_EPOCH {
        if let Ok(meta) = std::fs::metadata(project_dir) {
            if let Ok(m) = meta.modified() {
                latest = m;
            }
        }
    }
    now.duration_since(latest)
        .unwrap_or(Duration::ZERO)
        .as_secs()
        / 86400
}

/// Detects potential uncommitted source edits across nested `src/` directories and supports
/// both standard `.git/` directories and `.git` worktree/submodule `gitdir:` pointer files.
pub fn detect_git_dirty_heuristic(project_dir: &Path) -> Option<bool> {
    let git_entry = project_dir.join(".git");
    let git_meta = std::fs::symlink_metadata(&git_entry).ok()?;
    if git_meta.file_type().is_symlink() {
        return None;
    }
    let resolved_git_dir = if git_meta.is_dir() {
        git_entry
    } else if git_meta.is_file() {
        let content = std::fs::read_to_string(&git_entry).ok()?;
        let target = content.trim().strip_prefix("gitdir:")?.trim();
        let p = PathBuf::from(target);
        let candidate = if p.is_absolute() {
            p
        } else {
            project_dir.join(p)
        };
        // Reject UNC (`\\attacker\share`), device namespaces, `..` traversal, and symlinks to prevent SMB coercion!
        if SafetyValidator::validate_path_syntax(&candidate).is_err() {
            return None;
        }
        let target_meta = std::fs::symlink_metadata(&candidate).ok()?;
        if target_meta.file_type().is_symlink() || !target_meta.is_dir() {
            return None;
        }
        candidate
    } else {
        return None;
    };

    let index_path = resolved_git_dir.join("index");
    let index_meta = std::fs::symlink_metadata(&index_path).ok()?;
    if index_meta.file_type().is_symlink() || !index_meta.is_file() {
        return None;
    }
    let index_mtime = index_meta.modified().ok()?;

    let mut stack = vec![(project_dir.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 || visited > 10_000 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with('.') || is_skipped_source_dir(&s) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_file() {
                if let Ok(m) = meta.modified() {
                    if m > index_mtime + Duration::from_secs(60) {
                        return Some(true);
                    }
                }
            } else if meta.is_dir() && depth < 6 {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Some(false)
}

/// Escapes a string safely inside a PowerShell single-quoted literal (`'...'` with `'` -> `''`).
fn ps_single_quote(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    format!("'{}'", clean.replace('\'', "''"))
}

/// Inspects WSL2 & Docker `.vhdx` virtual disks (strictly read-only advisor — NEVER deletable).
pub fn scan_wsl_vhdx(env_map: &HashMap<String, String>) -> Vec<WslVhdxInfo> {
    let patterns = [
        "%LOCALAPPDATA%\\Docker\\wsl\\disk\\docker_data.vhdx",
        "%LOCALAPPDATA%\\Docker\\wsl\\data\\ext4.vhdx",
        "%LOCALAPPDATA%\\Packages\\*\\LocalState\\ext4.vhdx",
    ];
    let mut out = Vec::new();
    for tpl in patterns {
        let Some(expanded) = expand_env_template(tpl, env_map) else {
            continue;
        };
        for path in expand_single_wildcard_path(&expanded) {
            if let Ok(meta) = std::fs::symlink_metadata(&path) {
                if meta.is_file() {
                    let distro_hint = path
                        .parent()
                        .and_then(|p| p.parent())
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("WSL2")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>();
                    let p_quoted = ps_single_quote(&path.to_string_lossy());
                    let d_quoted = ps_single_quote(&distro_hint);
                    out.push(WslVhdxInfo {
                        distro_hint,
                        path,
                        size_bytes: meta.len(),
                        is_sparse: None,
                        recommended_commands: vec![
                            "wsl --shutdown".to_string(),
                            format!("wsl --manage {d_quoted} --set-sparse true"),
                            format!(
                                "Optimize-VHD -Path {p_quoted} -Mode Full  # (or diskpart compact vdisk)"
                            ),
                        ],
                    });
                }
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    out
}

/// Multi-phase duplicate file finder (Czkawka-inspired), defaulting to Quiet intensity.
pub fn find_duplicate_files(root: &Path, min_file_bytes: u64) -> Vec<DuplicateGroup> {
    let ctrl = ScanControl::new(ScanIntensity::Balanced);
    find_duplicate_files_with_control(root, min_file_bytes, None, Some(&ctrl))
}

/// Controllable, throttled, pausable & instantaneously cancellable BLAKE3 duplicate file finder.
/// Uses a bounded `rayon::ThreadPool` matching `ScanIntensity` (never saturates all CPU cores / SSD IOPS).
pub fn find_duplicate_files_with_control(
    root: &Path,
    min_file_bytes: u64,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    control: Option<&ScanControl>,
) -> Vec<DuplicateGroup> {
    let default_ctrl = ScanControl::new(ScanIntensity::Quiet);
    let ctrl = control.unwrap_or(&default_ctrl);
    let intensity = ctrl.intensity();

    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            *p = ScanProgress {
                current_label_zh: "阶段 1/3 · 按体积初筛文件…".to_string(),
                current_label_en: "Phase 1/3 · Grouping files by size…".to_string(),
                current_path: root.to_string_lossy().into_owned(),
                phase: "dedup".to_string(),
                completed_rules: 0,
                total_rules: 100,
                files_scanned: 0,
                candidates_found: 0,
                bytes_found: 0,
                cancelled: false,
                paused: false,
                intensity,
            };
        }
    }

    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut seen: u64 = 0;
    let mut pending_files: u64 = 0;
    let walker = WalkDir::new(root)
        .parallelism(ctrl.walk_parallelism())
        .follow_links(false)
        .max_depth(MAX_FALLBACK_TREE_DEPTH)
        .process_read_dir(|_depth, _parent, _state, children| {
            for dir_entry in children.iter_mut().flatten() {
                if dir_entry.file_type.is_symlink()
                    || is_hardlink_blackhole_dir(&dir_entry.file_name)
                {
                    dir_entry.read_children_path = None;
                }
            }
        });

    if ctrl.check_pause_or_cancel(progress) {
        return Vec::new();
    }

    for entry in walker.into_iter().flatten() {
        if seen as usize >= MAX_DUPLICATE_FILES_SCAN {
            break;
        }
        seen += 1;
        pending_files += 1;
        if seen == 1 || (seen & 0x7F) == 0 {
            if ctrl.check_pause_or_cancel(progress) {
                break;
            }
            ctrl.throttle_yield(seen);
        }
        if pending_files >= 256 {
            add_progress_files(progress, pending_files);
            pending_files = 0;
            update_progress_path(progress, &entry.path());
            update_progress_rule(
                progress,
                "阶段 1/3 · 按体积初筛文件…",
                "Phase 1/3 · Grouping files by size…",
                ((seen as usize * 35) / MAX_DUPLICATE_FILES_SCAN.max(1)).min(35),
                100,
                0,
                0,
            );
        }
        let ft = entry.file_type();
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let len = meta.len();
            if len >= min_file_bytes {
                by_size.entry(len).or_default().push(entry.path());
            }
        }
    }
    add_progress_files(progress, pending_files);
    if ctrl.is_cancelled() {
        return Vec::new();
    }

    let size_candidates: Vec<(u64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .collect();

    update_progress_rule(
        progress,
        "阶段 2/3 · 计算头尾 4KB 局部哈希…",
        "Phase 2/3 · Computing partial BLAKE3 hashes…",
        40,
        100,
        size_candidates.len(),
        0,
    );

    let threads = ctrl.intensity().worker_threads();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .ok();

    let run_partial = || -> Vec<((u64, [u8; 32]), PathBuf)> {
        if threads <= 1 {
            let mut out = Vec::new();
            let mut idx: u64 = 0;
            'outer: for (sz, paths) in &size_candidates {
                for p in paths {
                    idx += 1;
                    if ctrl.check_pause_or_cancel(progress) {
                        break 'outer;
                    }
                    ctrl.throttle_yield(idx);
                    if (idx & 0x1F) == 0 {
                        update_progress_path(progress, p);
                    }
                    if let Ok(h) = partial_blake3(p, *sz) {
                        out.push(((*sz, h), p.clone()));
                    }
                }
            }
            out
        } else {
            size_candidates
                .par_iter()
                .flat_map(|(sz, paths)| {
                    paths.par_iter().filter_map(move |p| {
                        if ctrl.check_pause_or_cancel(progress) {
                            return None;
                        }
                        partial_blake3(p, *sz).ok().map(|h| ((*sz, h), p.clone()))
                    })
                })
                .collect()
        }
    };

    let partial_pairs = match pool.as_ref() {
        Some(p) if threads > 1 => p.install(run_partial),
        _ => run_partial(),
    };
    if ctrl.is_cancelled() {
        return Vec::new();
    }

    let mut by_partial: HashMap<(u64, [u8; 32]), Vec<PathBuf>> = HashMap::new();
    for (key, path) in partial_pairs {
        by_partial.entry(key).or_default().push(path);
    }

    let mut groups: Vec<DuplicateGroup> = Vec::new();
    let mut need_full: Vec<(u64, Vec<PathBuf>)> = Vec::new();

    for ((sz, partial_hash), mut paths) in by_partial {
        if paths.len() < 2 {
            continue;
        }
        if sz <= 4096 {
            paths.sort();
            let wasted_bytes = sz.saturating_mul((paths.len() as u64).saturating_sub(1));
            groups.push(DuplicateGroup {
                hash_hex: blake3::Hash::from_bytes(partial_hash).to_hex().to_string(),
                file_size_bytes: sz,
                wasted_bytes,
                paths,
            });
        } else {
            need_full.push((sz, paths));
        }
    }

    update_progress_rule(
        progress,
        "阶段 3/3 · 校验疑似重复文件全文哈希…",
        "Phase 3/3 · Verifying full BLAKE3 hashes…",
        70,
        100,
        need_full.len(),
        0,
    );

    let total_full_files: usize = need_full
        .iter()
        .map(|(_, ps)| ps.len())
        .sum::<usize>()
        .max(1);
    let done_full = std::sync::atomic::AtomicUsize::new(0);
    let run_full = || -> Vec<((u64, String), PathBuf)> {
        if threads <= 1 {
            let mut out = Vec::new();
            'outer: for (sz, paths) in &need_full {
                for p in paths {
                    if ctrl.check_pause_or_cancel(progress) {
                        break 'outer;
                    }
                    update_progress_path(progress, p);
                    if let Ok(Some(h)) = full_blake3_hex_cancellable(p, Some(ctrl), progress) {
                        out.push(((*sz, h), p.clone()));
                    }
                    let d = done_full.fetch_add(1, Ordering::Relaxed) + 1;
                    let pct = 70 + ((d * 29) / total_full_files).min(29);
                    update_progress_rule(
                        progress,
                        "阶段 3/3 · 校验疑似重复文件全文哈希…",
                        "Phase 3/3 · Verifying full BLAKE3 hashes…",
                        pct,
                        100,
                        groups.len(),
                        0,
                    );
                }
            }
            out
        } else {
            need_full
                .par_iter()
                .flat_map(|(sz, paths)| {
                    paths.par_iter().filter_map(|p| {
                        if ctrl.check_pause_or_cancel(progress) {
                            return None;
                        }
                        let res = full_blake3_hex_cancellable(p, Some(ctrl), progress)
                            .ok()
                            .flatten()
                            .map(|h| ((*sz, h), p.clone()));
                        let d = done_full.fetch_add(1, Ordering::Relaxed) + 1;
                        let pct = 70 + ((d * 29) / total_full_files).min(29);
                        update_progress_rule(
                            progress,
                            "阶段 3/3 · 校验疑似重复文件全文哈希…",
                            "Phase 3/3 · Verifying full BLAKE3 hashes…",
                            pct,
                            100,
                            groups.len(),
                            0,
                        );
                        res
                    })
                })
                .collect()
        }
    };

    let full_pairs = match pool.as_ref() {
        Some(p) if threads > 1 => p.install(run_full),
        _ => run_full(),
    };

    let mut by_full: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
    for (key, path) in full_pairs {
        by_full.entry(key).or_default().push(path);
    }

    let mut total_wasted = 0u64;
    for ((sz, hash_hex), mut paths) in by_full {
        if paths.len() < 2 {
            continue;
        }
        paths.sort();
        let wasted_bytes = sz.saturating_mul((paths.len() as u64).saturating_sub(1));
        total_wasted = total_wasted.saturating_add(wasted_bytes);
        groups.push(DuplicateGroup {
            hash_hex,
            file_size_bytes: sz,
            wasted_bytes,
            paths,
        });
    }

    groups.sort_by_key(|a| std::cmp::Reverse(a.wasted_bytes));
    update_progress_rule(
        progress,
        if ctrl.is_cancelled() {
            "已中止查重"
        } else {
            "重复文件查重完成"
        },
        if ctrl.is_cancelled() {
            "Duplicate scan cancelled"
        } else {
            "Duplicate scan complete"
        },
        100,
        100,
        groups.len(),
        total_wasted,
    );
    groups
}

fn is_hardlink_blackhole_dir(name: &std::ffi::OsStr) -> bool {
    let s = name.to_string_lossy();
    s.eq_ignore_ascii_case("WinSxS") || s.eq_ignore_ascii_case("System Volume Information")
}

fn open_regular_non_symlink(path: &Path) -> std::io::Result<File> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Refusing to hash symlink or non-regular file",
        ));
    }
    File::open(path)
}

fn partial_blake3(path: &Path, size: u64) -> std::io::Result<[u8; 32]> {
    let mut f = open_regular_non_symlink(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 4096];
    let n = f.read(&mut buf)?;
    hasher.update(&buf[..n]);
    if size > 8192 {
        f.seek(SeekFrom::End(-4096))?;
        let m = f.read(&mut buf)?;
        hasher.update(&buf[..m]);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn full_blake3_hex_cancellable(
    path: &Path,
    control: Option<&ScanControl>,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
) -> std::io::Result<Option<String>> {
    let mut f = open_regular_non_symlink(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65536];
    let mut chunks: u64 = 0;
    loop {
        if let Some(ctrl) = control {
            if (chunks & 0x3F) == 0 {
                if ctrl.check_pause_or_cancel(progress) {
                    return Ok(None);
                }
                if chunks > 0 {
                    ctrl.throttle_yield(chunks << 4);
                }
            }
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        chunks += 1;
    }
    Ok(Some(hasher.finalize().to_hex().to_string()))
}

struct TreemapLiveStats<'a> {
    files: AtomicU64,
    bytes: AtomicU64,
    entries: AtomicU64,
    top_done: AtomicUsize,
    top_total: AtomicUsize,
    started_at: Instant,
    last_flush_ms: AtomicU64,
    progress: Option<&'a Arc<Mutex<ScanProgress>>>,
    control: Option<&'a ScanControl>,
}

impl<'a> TreemapLiveStats<'a> {
    fn new(
        progress: Option<&'a Arc<Mutex<ScanProgress>>>,
        control: Option<&'a ScanControl>,
    ) -> Self {
        Self {
            files: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            entries: AtomicU64::new(0),
            top_done: AtomicUsize::new(0),
            top_total: AtomicUsize::new(1),
            started_at: Instant::now(),
            last_flush_ms: AtomicU64::new(0),
            progress,
            control,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.control.is_some_and(ScanControl::is_cancelled)
    }

    fn check_control(&self, seen: u64) -> bool {
        let Some(ctrl) = self.control else {
            return false;
        };
        if ctrl.check_pause_or_cancel(self.progress) {
            return true;
        }
        ctrl.throttle_yield(seen);
        false
    }

    fn add_batch(&self, delta_files: u64, delta_bytes: u64, delta_entries: u64) -> u64 {
        if delta_files > 0 {
            self.files.fetch_add(delta_files, Ordering::Relaxed);
        }
        if delta_bytes > 0 {
            self.bytes.fetch_add(delta_bytes, Ordering::Relaxed);
        }
        self.entries
            .fetch_add(delta_entries, Ordering::Relaxed)
            .saturating_add(delta_entries)
    }

    fn flush_progress(&self, path: Option<&Path>, folder_label: Option<&str>, force: bool) {
        let Some(mtx) = self.progress else {
            return;
        };
        let now_ms = self.started_at.elapsed().as_millis() as u64;
        if !force {
            let prev = self.last_flush_ms.load(Ordering::Relaxed);
            if now_ms.saturating_sub(prev) < 110
                || self
                    .last_flush_ms
                    .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                    .is_err()
            {
                return;
            }
        } else {
            self.last_flush_ms.store(now_ms, Ordering::Relaxed);
        }
        if let Ok(mut p) = mtx.lock() {
            let done = self.top_done.load(Ordering::Relaxed);
            let total = self.top_total.load(Ordering::Relaxed).max(1);
            let pct = ((done.saturating_mul(98)) / total).min(98);
            p.completed_rules = pct;
            p.total_rules = 100;
            p.files_scanned = self.files.load(Ordering::Relaxed);
            p.bytes_found = self.bytes.load(Ordering::Relaxed);
            p.candidates_found = done;
            if let Some(dir_path) = path {
                p.current_path = dir_path.to_string_lossy().into_owned();
            }
            if let Some(name) = folder_label {
                p.current_label_zh = format!("正在统计目录：{name}");
                p.current_label_en = format!("Scanning folder: {name}");
            }
        }
    }
}

/// Zero-allocation iterative accumulator for directories at or beyond `max_depth`.
/// Reuses `DirEntry::file_type()` and `DirEntry::metadata()` directly (zero extra Win32 stat syscalls)
/// and never allocates `String`/`PathBuf`/`DiskTreemapNode` per leaf file.
fn scan_subtree_summary(
    root_dir: PathBuf,
    start_depth: usize,
    stats: &TreemapLiveStats<'_>,
) -> (u64, u64) {
    let mut stack = vec![(root_dir, start_depth)];
    let mut total_bytes: u64 = 0;
    let mut total_files: u64 = 0;
    let mut local_files: u64 = 0;
    let mut local_bytes: u64 = 0;
    let mut local_entries: u64 = 0;

    while let Some((dir, depth)) = stack.pop() {
        if stats.is_cancelled() {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry_res in rd {
            let Ok(entry) = entry_res else {
                continue;
            };
            local_entries += 1;
            if (local_entries & 0xFF) == 0 {
                let seen = stats.add_batch(local_files, local_bytes, local_entries);
                local_files = 0;
                local_bytes = 0;
                local_entries = 0;
                if stats.check_control(seen) {
                    return (total_bytes, total_files);
                }
                stats.flush_progress(Some(&dir), None, false);
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_file() {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                total_bytes = total_bytes.saturating_add(len);
                total_files = total_files.saturating_add(1);
                local_files += 1;
                local_bytes = local_bytes.saturating_add(len);
            } else if ft.is_dir()
                && depth < MAX_FALLBACK_TREE_DEPTH
                && !is_hardlink_blackhole_dir(&entry.file_name())
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }

    if local_files > 0 || local_bytes > 0 || local_entries > 0 {
        stats.add_batch(local_files, local_bytes, local_entries);
    }
    (total_bytes, total_files)
}

fn scan_dir_node(
    path: PathBuf,
    name: String,
    depth: usize,
    max_depth: usize,
    max_children: usize,
    stats: &TreemapLiveStats<'_>,
    allow_parallel: bool,
) -> DiskTreemapNode {
    if stats.is_cancelled() {
        return DiskTreemapNode {
            name,
            path,
            size_bytes: 0,
            allocated_bytes: 0,
            file_count: 0,
            is_dir: true,
            children: Vec::new(),
        };
    }

    if depth >= max_depth {
        let (size_bytes, file_count) = scan_subtree_summary(path.clone(), depth, stats);
        return DiskTreemapNode {
            name,
            path,
            size_bytes,
            allocated_bytes: size_bytes,
            file_count,
            is_dir: true,
            children: Vec::new(),
        };
    }

    if depth <= 2 {
        stats.flush_progress(Some(&path), None, false);
    }

    let Ok(rd) = std::fs::read_dir(&path) else {
        return DiskTreemapNode {
            name,
            path,
            size_bytes: 0,
            allocated_bytes: 0,
            file_count: 0,
            is_dir: true,
            children: Vec::new(),
        };
    };

    let mut direct_file_bytes: u64 = 0;
    let mut direct_file_count: u64 = 0;
    let mut kept_files: Vec<DiskTreemapNode> = Vec::new();
    let mut min_kept_file_size: u64 = 0;
    let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
    let mut local_files: u64 = 0;
    let mut local_bytes: u64 = 0;
    let mut local_entries: u64 = 0;

    for entry_res in rd {
        let Ok(entry) = entry_res else {
            continue;
        };
        local_entries += 1;
        if (local_entries & 0xFF) == 0 {
            let seen = stats.add_batch(local_files, local_bytes, local_entries);
            local_files = 0;
            local_bytes = 0;
            local_entries = 0;
            if stats.check_control(seen) {
                break;
            }
            stats.flush_progress(Some(&path), None, false);
        }

        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_file() {
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            direct_file_bytes = direct_file_bytes.saturating_add(len);
            direct_file_count = direct_file_count.saturating_add(1);
            local_files += 1;
            local_bytes = local_bytes.saturating_add(len);

            if max_children > 0 && (kept_files.len() < max_children || len > min_kept_file_size) {
                let child_path = entry.path();
                let child_name = entry.file_name().to_string_lossy().into_owned();
                kept_files.push(DiskTreemapNode {
                    name: child_name,
                    path: child_path,
                    size_bytes: len,
                    allocated_bytes: len,
                    file_count: 1,
                    is_dir: false,
                    children: Vec::new(),
                });
                if kept_files.len() >= max_children.saturating_mul(2).saturating_add(16) {
                    kept_files.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
                    kept_files.truncate(max_children);
                    min_kept_file_size = kept_files.last().map_or(0, |n| n.size_bytes);
                }
            }
        } else if ft.is_dir() && depth < MAX_FALLBACK_TREE_DEPTH {
            let fname = entry.file_name();
            if is_hardlink_blackhole_dir(&fname) {
                continue;
            }
            subdirs.push((entry.path(), fname.to_string_lossy().into_owned()));
        }
    }

    if local_files > 0 || local_bytes > 0 || local_entries > 0 {
        stats.add_batch(local_files, local_bytes, local_entries);
    }

    if depth == 0 {
        stats
            .top_total
            .store(subdirs.len().max(1), Ordering::Relaxed);
    }

    let scan_child = |(child_path, child_name): (PathBuf, String)| -> DiskTreemapNode {
        let seen = stats
            .entries
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if stats.check_control(seen) {
            return DiskTreemapNode {
                name: child_name,
                path: child_path,
                size_bytes: 0,
                allocated_bytes: 0,
                file_count: 0,
                is_dir: true,
                children: Vec::new(),
            };
        }
        let label_for_top = (depth == 0).then(|| child_name.clone());
        let node = scan_dir_node(
            child_path,
            child_name,
            depth + 1,
            max_depth,
            max_children,
            stats,
            allow_parallel,
        );
        if let Some(top_label) = label_for_top {
            stats.top_done.fetch_add(1, Ordering::Relaxed);
            stats.flush_progress(Some(&node.path), Some(&top_label), false);
        }
        node
    };

    let dir_children: Vec<DiskTreemapNode> = if allow_parallel && depth < 2 && subdirs.len() > 1 {
        subdirs.into_par_iter().map(scan_child).collect()
    } else {
        subdirs.into_iter().map(scan_child).collect()
    };

    let mut total_size = direct_file_bytes;
    let mut total_alloc = direct_file_bytes;
    let mut total_files = direct_file_count;

    let mut all_children = Vec::with_capacity(kept_files.len() + dir_children.len());
    all_children.extend(kept_files);
    for child in dir_children {
        total_size = total_size.saturating_add(child.size_bytes);
        total_alloc = total_alloc.saturating_add(child.allocated_bytes);
        total_files = total_files.saturating_add(child.file_count);
        all_children.push(child);
    }

    all_children.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    all_children.truncate(max_children);

    DiskTreemapNode {
        name,
        path,
        size_bytes: total_size,
        allocated_bytes: total_alloc,
        file_count: total_files,
        is_dir: true,
        children: all_children,
    }
}

/// Depth-capped directory treemap builder (zero stack overflow on deep trees;
/// strictly ignores symlinks/reparse points).
pub fn scan_directory_treemap_fallback(
    root: &Path,
    max_depth: usize,
    max_children: usize,
) -> DiskTreemapNode {
    scan_directory_treemap_with_control(root, max_depth, max_children, None, None)
}

/// Controllable, pausable, instantaneously cancellable directory treemap scanner with:
/// - Zero extra `symlink_metadata` syscalls (reuses `DirEntry::file_type` & `DirEntry::metadata` directly)
/// - Zero per-file heap allocations beyond `max_depth`
/// - Work-stealing Rayon parallelism in `Balanced` / `Turbo` modes and low-I/O single-thread execution in `Quiet`
/// - Automatic skipping of `WinSxS` hardlink black holes and symlinks/junctions.
pub fn scan_directory_treemap_with_control(
    root: &Path,
    max_depth: usize,
    max_children: usize,
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    control: Option<&ScanControl>,
) -> DiskTreemapNode {
    let eff_intensity = control
        .map(ScanControl::intensity)
        .unwrap_or(ScanIntensity::Quiet);
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            *p = ScanProgress {
                current_label_zh: "正在分析目录占用…".to_string(),
                current_label_en: "Analyzing directory storage…".to_string(),
                current_path: root.to_string_lossy().into_owned(),
                phase: "treemap".to_string(),
                completed_rules: 0,
                total_rules: 100,
                files_scanned: 0,
                candidates_found: 0,
                bytes_found: 0,
                cancelled: false,
                paused: false,
                intensity: eff_intensity,
            };
        }
    }

    let root_name = root
        .file_name()
        .and_then(|s| s.to_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| root.to_string_lossy().into_owned());

    if control.is_some_and(|c| c.check_pause_or_cancel(progress)) {
        return DiskTreemapNode {
            name: root_name,
            path: root.to_path_buf(),
            size_bytes: 0,
            allocated_bytes: 0,
            file_count: 0,
            is_dir: true,
            children: Vec::new(),
        };
    }

    let Ok(root_meta) = std::fs::symlink_metadata(root) else {
        return DiskTreemapNode {
            name: root_name,
            path: root.to_path_buf(),
            size_bytes: 0,
            allocated_bytes: 0,
            file_count: 0,
            is_dir: true,
            children: Vec::new(),
        };
    };

    if root_meta.file_type().is_symlink() {
        return DiskTreemapNode {
            name: root_name,
            path: root.to_path_buf(),
            size_bytes: 0,
            allocated_bytes: 0,
            file_count: 0,
            is_dir: false,
            children: Vec::new(),
        };
    }

    if root_meta.is_file() {
        let len = root_meta.len();
        add_progress_files(progress, 1);
        add_progress_bytes(progress, len);
        return DiskTreemapNode {
            name: root_name,
            path: root.to_path_buf(),
            size_bytes: len,
            allocated_bytes: len,
            file_count: 1,
            is_dir: false,
            children: Vec::new(),
        };
    }

    let stats = TreemapLiveStats::new(progress, control);
    let worker_threads = eff_intensity.worker_threads().min(12);
    let root_node = if worker_threads > 1 {
        if let Ok(pool) = rayon::ThreadPoolBuilder::new()
            .num_threads(worker_threads)
            .thread_name(|idx| format!("kugua-treemap-{idx}"))
            .build()
        {
            pool.install(|| {
                scan_dir_node(
                    root.to_path_buf(),
                    root_name.clone(),
                    0,
                    max_depth,
                    max_children,
                    &stats,
                    true,
                )
            })
        } else {
            scan_dir_node(
                root.to_path_buf(),
                root_name.clone(),
                0,
                max_depth,
                max_children,
                &stats,
                false,
            )
        }
    } else {
        scan_dir_node(
            root.to_path_buf(),
            root_name.clone(),
            0,
            max_depth,
            max_children,
            &stats,
            false,
        )
    };

    let cancelled_mid = control.is_some_and(ScanControl::is_cancelled);
    stats.flush_progress(Some(root), None, true);
    if let Some(mtx) = progress {
        if let Ok(mut p) = mtx.lock() {
            p.files_scanned = root_node.file_count.max(p.files_scanned);
            p.bytes_found = root_node.size_bytes.max(p.bytes_found);
            p.cancelled = cancelled_mid;
            p.paused = false;
        }
    }
    update_progress_rule(
        progress,
        if cancelled_mid {
            "已中止分析（已保留部分结果）"
        } else {
            "磁盘分析完成"
        },
        if cancelled_mid {
            "Analysis cancelled (partial results kept)"
        } else {
            "Disk analysis complete"
        },
        100,
        100,
        root_node.children.len(),
        root_node.size_bytes,
    );
    root_node
}

const MAX_CACHED_TREEMAP_ENTRIES: usize = 6;
const MAX_TREEMAP_CACHE_BYTES: u64 = 12 * 1024 * 1024;

/// Cached result of a completed Disk Map treemap scan, persisted locally so reopening Disk Map
/// or switching drives renders immediately instead of re-walking the entire drive every time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedTreemapSnapshot {
    pub root: String,
    pub scanned_at: chrono::DateTime<Utc>,
    pub elapsed_ms: u64,
    /// `"ntfs_mft"` | `"parallel_fs"` | `"quiet_fs"`
    pub engine: String,
    pub cancelled: bool,
    pub tree: DiskTreemapNode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreemapCacheStore {
    pub schema_version: u32,
    pub last_root: Option<String>,
    pub entries: Vec<CachedTreemapSnapshot>,
}

impl Default for TreemapCacheStore {
    fn default() -> Self {
        Self {
            schema_version: 1,
            last_root: None,
            entries: Vec::new(),
        }
    }
}

pub fn normalize_treemap_root_key(root: &str) -> String {
    let trimmed = root.trim().replace('/', "\\");
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return format!("{}\\", trimmed.to_ascii_lowercase());
    }
    if trimmed.len() == 3 && trimmed.as_bytes()[1] == b':' && trimmed.as_bytes()[2] == b'\\' {
        return trimmed.to_ascii_lowercase();
    }
    let no_trail = trimmed.trim_end_matches('\\');
    if no_trail.is_empty() {
        "/".to_string()
    } else if no_trail.len() == 2 && no_trail.as_bytes()[1] == b':' {
        format!("{}\\", no_trail.to_ascii_lowercase())
    } else {
        no_trail.to_ascii_lowercase()
    }
}

fn prune_node_paths(node: &mut DiskTreemapNode, targets: &[String]) -> (u64, u64, u64) {
    let mut removed_bytes = 0u64;
    let mut removed_alloc = 0u64;
    let mut removed_files = 0u64;
    let mut kept = Vec::with_capacity(node.children.len());

    for mut child in std::mem::take(&mut node.children) {
        let key = normalize_treemap_root_key(&child.path.to_string_lossy());
        if targets.iter().any(|t| t == &key) {
            removed_bytes = removed_bytes.saturating_add(child.size_bytes);
            removed_alloc = removed_alloc.saturating_add(child.allocated_bytes);
            removed_files = removed_files.saturating_add(child.file_count);
        } else {
            let (rb, ra, rf) = prune_node_paths(&mut child, targets);
            removed_bytes = removed_bytes.saturating_add(rb);
            removed_alloc = removed_alloc.saturating_add(ra);
            removed_files = removed_files.saturating_add(rf);
            kept.push(child);
        }
    }

    node.children = kept;
    node.size_bytes = node.size_bytes.saturating_sub(removed_bytes);
    node.allocated_bytes = node.allocated_bytes.saturating_sub(removed_alloc);
    node.file_count = node.file_count.saturating_sub(removed_files);
    (removed_bytes, removed_alloc, removed_files)
}

impl TreemapCacheStore {
    pub fn load_optional(path: &Path) -> Self {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Self::default();
        };
        if meta.file_type().is_symlink() || meta.len() > MAX_TREEMAP_CACHE_BYTES {
            return Self::default();
        }
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut store) if store.schema_version == 1 => {
                store.entries.truncate(MAX_CACHED_TREEMAP_ENTRIES);
                store
            }
            _ => Self::default(),
        }
    }

    pub fn upsert(&mut self, snapshot: CachedTreemapSnapshot) {
        let key = normalize_treemap_root_key(&snapshot.root);
        self.entries
            .retain(|e| normalize_treemap_root_key(&e.root) != key);
        self.last_root = Some(snapshot.root.clone());
        self.entries.insert(0, snapshot);
        self.entries.truncate(MAX_CACHED_TREEMAP_ENTRIES);
    }

    pub fn latest(&self) -> Option<&CachedTreemapSnapshot> {
        if let Some(ref last) = self.last_root {
            let key = normalize_treemap_root_key(last);
            if let Some(found) = self
                .entries
                .iter()
                .find(|e| normalize_treemap_root_key(&e.root) == key)
            {
                return Some(found);
            }
        }
        self.entries.first()
    }

    pub fn prune_deleted_paths(&mut self, deleted_paths: &[PathBuf]) -> bool {
        if deleted_paths.is_empty() || self.entries.is_empty() {
            return false;
        }
        let targets: Vec<String> = deleted_paths
            .iter()
            .map(|p| normalize_treemap_root_key(&p.to_string_lossy()))
            .collect();
        let mut changed = false;
        for entry in &mut self.entries {
            let (rb, _, rf) = prune_node_paths(&mut entry.tree, &targets);
            if rb > 0 || rf > 0 {
                changed = true;
            }
        }
        changed
    }

    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to overwrite symlink treemap cache path",
                ));
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        static CACHE_SEQ: AtomicU64 = AtomicU64::new(1);
        let nonce = Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let seq = CACHE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_path = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!(".treemap-cache.{pid}.{nonce}.{seq}.tmp"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        if let Err(err) = file.write_all(&body).and_then(|()| file.sync_all()) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        drop(file);
        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }
}

/// Safe SQLite lossless `VACUUM`: checks symlink/reparse on target and ancestors,
/// active Restart Manager file locks, and refuses any existing or symlinked `-wal`/`-shm`/`-journal` sidecars.
pub fn vacuum_sqlite_safely(path: &Path, hal: &dyn SystemHal) -> anyhow::Result<u64> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        anyhow::bail!(
            "SQLite target is a symlink or not a regular file: {}",
            path.display()
        );
    }
    if hal.is_reparse_or_symlink(path)? {
        anyhow::bail!(
            "Refusing to VACUUM symlink/reparse point: {}",
            path.display()
        );
    }
    let locks = hal.find_file_locks(path)?;
    if !locks.is_empty() {
        let holders: Vec<String> = locks
            .iter()
            .map(|l| format!("{} (PID {})", l.process_name, l.pid))
            .collect();
        anyhow::bail!("SQLite file is currently locked by: {}", holders.join(", "));
    }
    let base_str = path.to_string_lossy();
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = PathBuf::from(format!("{base_str}{suffix}"));
        if std::fs::symlink_metadata(&sidecar).is_ok()
            || hal.is_reparse_or_symlink(&sidecar).unwrap_or(true)
        {
            anyhow::bail!(
                "Active or unsafe SQLite sidecar detected ({}); skipping VACUUM.",
                sidecar.display()
            );
        }
    }

    let before = meta.len();
    let conn = rusqlite::Connection::open(path)?;
    conn.busy_timeout(Duration::from_millis(500))?;
    conn.execute_batch("VACUUM;")?;
    drop(conn);
    let after = std::fs::symlink_metadata(path)?.len();
    Ok(before.saturating_sub(after))
}

/// Builds a read-only `ExecutionPlan` from selected cleanup candidates.
/// - Refuses `CleanupCategory::WslDocker` and `*.vhdx`/`*.vhd` unconditionally.
/// - Expands selective `matched_files` into individual file-level actions so parent dirs are NEVER deleted!
pub fn build_cleanup_plan(
    selected: &[CleanupCandidate],
    dry_run: bool,
    automated: bool,
    explicit_permanent_override: bool,
) -> ExecutionPlan {
    let now = Utc::now();
    let mut actions = Vec::new();

    for c in selected {
        if c.category == CleanupCategory::WslDocker {
            continue;
        }
        if c.category == CleanupCategory::SqliteVacuum {
            actions.push(PlanAction::VacuumSqlite {
                rule_id: c.rule_id.clone(),
                path: c.path.clone(),
                estimated_bytes: c.estimated_bytes,
            });
            continue;
        }

        // Large ephemeral temp/cache batches (e.g. 35,000+ files or >= 512 MiB inside `%TEMP%`,
        // `uv\cache`, `pip\Cache`) stall Windows Explorer's `SHFileOperationW(Recycle Bin)` for 10+
        // minutes and overflow `$Recycle.Bin`. For interactive safe cleanups of these ephemeral
        // caches, route directly to TOCTOU-free handle-pinned deletion while preserving Recycle Bin
        // rollback for small batches and all Review / AI Model / Project Artifact items.
        let use_fast_bulk_delete = !automated
            && c.risk == RiskLevel::Safe
            && !c.matched_files.is_empty()
            && (c.matched_files.len() > 100 || c.estimated_bytes >= 512 * 1024 * 1024)
            && matches!(
                c.category,
                CleanupCategory::SystemTemp
                    | CleanupCategory::DevCache
                    | CleanupCategory::AiIde
                    | CleanupCategory::Winapp2
            );

        if !c.matched_files.is_empty() {
            let per_file_est = c.estimated_bytes / (c.matched_files.len() as u64).max(1);
            for file_path in &c.matched_files {
                if c.use_recycle_bin && !explicit_permanent_override && !use_fast_bulk_delete {
                    actions.push(PlanAction::RecycleFile {
                        rule_id: c.rule_id.clone(),
                        path: file_path.clone(),
                        estimated_bytes: per_file_est,
                        risk: c.risk,
                    });
                } else {
                    actions.push(PlanAction::PermanentDeleteFile {
                        rule_id: c.rule_id.clone(),
                        path: file_path.clone(),
                        estimated_bytes: per_file_est,
                        risk: c.risk,
                        explicit_user_override: explicit_permanent_override || use_fast_bulk_delete,
                    });
                }
            }
        } else if c.use_recycle_bin && !explicit_permanent_override {
            actions.push(PlanAction::RecycleFile {
                rule_id: c.rule_id.clone(),
                path: c.path.clone(),
                estimated_bytes: c.estimated_bytes,
                risk: c.risk,
            });
        } else {
            actions.push(PlanAction::PermanentDeleteFile {
                rule_id: c.rule_id.clone(),
                path: c.path.clone(),
                estimated_bytes: c.estimated_bytes,
                risk: c.risk,
                explicit_user_override: explicit_permanent_override,
            });
        }
    }

    ExecutionPlan {
        plan_id: format!("clean-{}", now.timestamp_millis()),
        created_at: now,
        dry_run,
        automated,
        actions,
    }
}

/// Executes a compile-time `ValidatedPlan`, recording every action atomically to `operations.jsonl`.
pub fn execute_validated_plan(
    validated: &ValidatedPlan,
    hal: &dyn SystemHal,
    audit: &AuditJournal,
) -> ExecutionReport {
    execute_validated_plan_with_tracker(validated, hal, audit, None, None)
}

/// Executes a compile-time `ValidatedPlan`, optionally synchronizing `SetEcoQoS` /
/// `SuspendProcess` / `ResumeProcess` actions with `EcoQoSTracker` so zero untracked
/// throttles or stacked suspensions can ever escape exit restoration.
pub fn execute_validated_plan_with_tracker(
    validated: &ValidatedPlan,
    hal: &dyn SystemHal,
    audit: &AuditJournal,
    eco_tracker: Option<&std::sync::Mutex<crate::governor::EcoQoSTracker>>,
    foreground_pid: Option<u32>,
) -> ExecutionReport {
    let now = Utc::now();
    let plan = validated.plan();
    let bulk_mode = validated.approved_actions().len() > 25;
    let mut results = Vec::new();
    let mut ok_samples = 0usize;
    let mut err_samples = 0usize;
    let mut lock_lookups = 0usize;
    let mut total_reclaimed = 0u64;
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let blocked = validated.rejected_actions().len();
    let mut deleted_parent_dirs: std::collections::HashSet<PathBuf> =
        std::collections::HashSet::new();
    #[derive(Default)]
    struct BulkAuditBucket {
        succeeded: usize,
        failed: usize,
        bytes: u64,
        sample_target: String,
        restore_hint: Option<String>,
        first_error: Option<String>,
    }
    let mut bulk_audit: std::collections::HashMap<(&'static str, Option<String>), BulkAuditBucket> =
        std::collections::HashMap::new();

    if !plan.dry_run {
        for (summary, violation) in validated.rejected_actions().iter().take(25) {
            let _ = audit.append(&AuditRecord {
                timestamp: now,
                plan_id: plan.plan_id.clone(),
                action: "safety_blocked".to_string(),
                rule_id: None,
                target: summary.clone(),
                dry_run: false,
                success: false,
                bytes_reclaimed: 0,
                restore_hint: None,
                error: Some(violation.to_string()),
            });
        }
    }

    for action in validated.approved_actions() {
        let (action_name, rule_id, target, outcome, bytes, restore_hint) = match action {
            PlanAction::RecycleFile {
                rule_id,
                path,
                estimated_bytes,
                ..
            } => {
                let target_str = path.to_string_lossy().into_owned();
                let actual_bytes = std::fs::symlink_metadata(path)
                    .ok()
                    .filter(|m| m.is_file())
                    .map(|m| m.len())
                    .unwrap_or(*estimated_bytes);
                if plan.dry_run {
                    (
                        "recycle_file",
                        Some(rule_id.clone()),
                        target_str,
                        Ok(()),
                        actual_bytes,
                        Some("Dry-run: would move to Windows Recycle Bin".to_string()),
                    )
                } else {
                    let res = hal.move_to_recycle_bin(path).map_err(|err| {
                        if !bulk_mode || lock_lookups < 3 {
                            lock_lookups += 1;
                            enrich_lock_error(path, err, hal)
                        } else {
                            err
                        }
                    });
                    if res.is_ok() && bulk_mode {
                        if let Some(parent) = path.parent() {
                            deleted_parent_dirs.insert(parent.to_path_buf());
                        }
                    }
                    let reclaimed = if res.is_ok() { actual_bytes } else { 0 };
                    (
                        "recycle_file",
                        Some(rule_id.clone()),
                        target_str,
                        res,
                        reclaimed,
                        Some("Recoverable from Windows Recycle Bin".to_string()),
                    )
                }
            }
            PlanAction::PermanentDeleteFile {
                rule_id,
                path,
                estimated_bytes,
                ..
            } => {
                let target_str = path.to_string_lossy().into_owned();
                let actual_bytes = std::fs::symlink_metadata(path)
                    .ok()
                    .filter(|m| m.is_file())
                    .map(|m| m.len())
                    .unwrap_or(*estimated_bytes);
                if plan.dry_run {
                    (
                        "permanent_delete",
                        Some(rule_id.clone()),
                        target_str,
                        Ok(()),
                        actual_bytes,
                        None,
                    )
                } else {
                    let res = hal.permanent_delete(path).map_err(|err| {
                        if !bulk_mode || lock_lookups < 3 {
                            lock_lookups += 1;
                            enrich_lock_error(path, err, hal)
                        } else {
                            err
                        }
                    });
                    if res.is_ok() && bulk_mode {
                        if let Some(parent) = path.parent() {
                            deleted_parent_dirs.insert(parent.to_path_buf());
                        }
                    }
                    let reclaimed = if res.is_ok() { actual_bytes } else { 0 };
                    (
                        "permanent_delete",
                        Some(rule_id.clone()),
                        target_str,
                        res,
                        reclaimed,
                        None,
                    )
                }
            }
            PlanAction::VacuumSqlite {
                rule_id,
                path,
                estimated_bytes,
            } => {
                let target_str = path.to_string_lossy().into_owned();
                if plan.dry_run {
                    (
                        "vacuum_sqlite",
                        Some(rule_id.clone()),
                        target_str,
                        Ok(()),
                        *estimated_bytes,
                        Some("Lossless SQLite VACUUM".to_string()),
                    )
                } else {
                    match vacuum_sqlite_safely(path, hal) {
                        Ok(saved) => (
                            "vacuum_sqlite",
                            Some(rule_id.clone()),
                            target_str,
                            Ok(()),
                            saved,
                            Some("Lossless SQLite VACUUM completed".to_string()),
                        ),
                        Err(e) => (
                            "vacuum_sqlite",
                            Some(rule_id.clone()),
                            target_str,
                            Err(e),
                            0,
                            None,
                        ),
                    }
                }
            }
            PlanAction::TrimProcessWorkingSet {
                identity,
                process_name,
            } => {
                let target_str = format!("{process_name} (PID {})", identity.pid);
                if plan.dry_run {
                    ("trim_working_set", None, target_str, Ok(()), 0, None)
                } else {
                    match hal.trim_process_working_set(identity) {
                        Ok(freed) => ("trim_working_set", None, target_str, Ok(()), freed, None),
                        Err(e) => ("trim_working_set", None, target_str, Err(e), 0, None),
                    }
                }
            }
            PlanAction::PurgeSystemMemory { areas, mode } => {
                let target_str = format!("system_memory ({mode:?})");
                if plan.dry_run {
                    ("purge_system_memory", None, target_str, Ok(()), 0, None)
                } else {
                    (
                        "purge_system_memory",
                        None,
                        target_str,
                        hal.purge_system_memory(*areas),
                        0,
                        None,
                    )
                }
            }
            PlanAction::SetEcoQoS {
                identity,
                process_name,
                action,
            } => {
                let target_str = format!("{process_name} (PID {}) {action:?}", identity.pid);
                if plan.dry_run {
                    ("set_eco_qos", None, target_str, Ok(()), 0, None)
                } else {
                    let res = match action {
                        crate::types::EcoQoSAction::Throttle => {
                            if Some(identity.pid) == foreground_pid {
                                Err(anyhow::anyhow!(
                                    "Refusing to throttle active foreground process {} (PID {})",
                                    process_name,
                                    identity.pid
                                ))
                            } else {
                                hal.set_process_eco_qos(identity, *action).map(|orig| {
                                    if let Some(mtx) = eco_tracker {
                                        if let Ok(mut trk) = mtx.lock() {
                                            trk.record_external_throttle(
                                                identity.clone(),
                                                process_name.clone(),
                                                orig,
                                                now,
                                            );
                                        }
                                    }
                                })
                            }
                        }
                        crate::types::EcoQoSAction::Restore(_) => {
                            if let Some(mtx) = eco_tracker {
                                let recorded = mtx
                                    .lock()
                                    .ok()
                                    .and_then(|trk| trk.get_managed_original(identity));
                                match recorded {
                                    Some(orig) => hal
                                        .set_process_eco_qos(
                                            identity,
                                            crate::types::EcoQoSAction::Restore(orig),
                                        )
                                        .map(|_| {
                                            if let Ok(mut trk) = mtx.lock() {
                                                trk.remove_managed(identity.pid);
                                            }
                                        }),
                                    None => Err(anyhow::anyhow!(
                                        "Refusing EcoQoS Restore for untracked process {} (PID {})",
                                        process_name,
                                        identity.pid
                                    )),
                                }
                            } else {
                                hal.set_process_eco_qos(identity, *action).map(|_| ())
                            }
                        }
                    };
                    (
                        "set_eco_qos",
                        None,
                        target_str,
                        res,
                        0,
                        Some("Reversible via Restore All EcoQoS".to_string()),
                    )
                }
            }
            PlanAction::SuspendProcess {
                identity,
                process_name,
                trim_after_suspend,
            } => {
                let target_str = format!("{process_name} (PID {})", identity.pid);
                if plan.dry_run {
                    ("suspend_process", None, target_str, Ok(()), 0, None)
                } else if Some(identity.pid) == foreground_pid {
                    (
                        "suspend_process",
                        None,
                        target_str,
                        Err(anyhow::anyhow!(
                            "Refusing to suspend active foreground process {} (PID {})",
                            process_name,
                            identity.pid
                        )),
                        0,
                        None,
                    )
                } else {
                    let already_suspended = eco_tracker
                        .and_then(|m| m.lock().ok().map(|t| t.is_suspended_identity(identity)))
                        .unwrap_or(false);
                    if already_suspended {
                        (
                            "suspend_process",
                            None,
                            target_str,
                            Ok(()),
                            0,
                            Some("Already frozen (idempotent no-op)".to_string()),
                        )
                    } else {
                        let res = hal.suspend_process(identity);
                        let freed = if res.is_ok() {
                            if let Some(mtx) = eco_tracker {
                                if let Ok(mut trk) = mtx.lock() {
                                    trk.record_external_suspend(
                                        identity.clone(),
                                        process_name.clone(),
                                    );
                                }
                            }
                            if *trim_after_suspend {
                                hal.trim_process_working_set(identity).unwrap_or(0)
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        (
                            "suspend_process",
                            None,
                            target_str,
                            res,
                            freed,
                            Some("Thaw anytime via KuguaGC ResumeProcess".to_string()),
                        )
                    }
                }
            }
            PlanAction::ResumeProcess {
                identity,
                process_name,
            } => {
                let target_str = format!("{process_name} (PID {})", identity.pid);
                if plan.dry_run {
                    ("resume_process", None, target_str, Ok(()), 0, None)
                } else {
                    let allowed = eco_tracker
                        .map(|m| {
                            m.lock()
                                .ok()
                                .map(|t| t.is_suspended_identity(identity))
                                .unwrap_or(false)
                        })
                        .unwrap_or(true);
                    let res = if !allowed {
                        Err(anyhow::anyhow!(
                            "Refusing ResumeProcess for untracked process {} (PID {})",
                            process_name,
                            identity.pid
                        ))
                    } else {
                        let r = hal.resume_process(identity);
                        if r.is_ok() {
                            if let Some(mtx) = eco_tracker {
                                if let Ok(mut trk) = mtx.lock() {
                                    trk.remove_suspended(identity.pid);
                                }
                            }
                        }
                        r
                    };
                    ("resume_process", None, target_str, res, 0, None)
                }
            }
            PlanAction::TerminateShadowProcess {
                identity,
                process_name,
                signature_id,
                graceful_first,
                grace_wait_ms,
            } => {
                let target_str =
                    format!("{process_name} (PID {}, sig={signature_id})", identity.pid);
                if plan.dry_run {
                    (
                        "terminate_shadow_process",
                        Some(signature_id.clone()),
                        target_str,
                        Ok(()),
                        0,
                        None,
                    )
                } else {
                    let res = hal.terminate_process(identity, *graceful_first, *grace_wait_ms);
                    (
                        "terminate_shadow_process",
                        Some(signature_id.clone()),
                        target_str,
                        res,
                        0,
                        None,
                    )
                }
            }
            PlanAction::RunStorageSenseHandler {
                handler_id,
                display_name,
                estimated_bytes,
            } => {
                let target_str = format!("{display_name} ({handler_id})");
                if plan.dry_run {
                    (
                        "storage_sense",
                        Some(handler_id.clone()),
                        target_str,
                        Ok(()),
                        *estimated_bytes,
                        None,
                    )
                } else {
                    match hal.run_storage_sense_handler(handler_id) {
                        Ok(freed) => (
                            "storage_sense",
                            Some(handler_id.clone()),
                            target_str,
                            Ok(()),
                            freed,
                            None,
                        ),
                        Err(e) => (
                            "storage_sense",
                            Some(handler_id.clone()),
                            target_str,
                            Err(e),
                            0,
                            None,
                        ),
                    }
                }
            }
        };

        let (ok, err_str) = match outcome {
            Ok(()) => {
                succeeded += 1;
                total_reclaimed = total_reclaimed.saturating_add(bytes);
                (true, None)
            }
            Err(e) => {
                failed += 1;
                (false, Some(e.to_string()))
            }
        };

        if !plan.dry_run {
            if bulk_mode {
                let entry = bulk_audit
                    .entry((action_name, rule_id.clone()))
                    .or_default();
                if entry.sample_target.is_empty() {
                    entry.sample_target = target.clone();
                }
                if entry.restore_hint.is_none() {
                    entry.restore_hint = restore_hint.clone();
                }
                if ok {
                    entry.succeeded += 1;
                    entry.bytes = entry.bytes.saturating_add(bytes);
                } else {
                    entry.failed += 1;
                    if entry.first_error.is_none() {
                        entry.first_error = err_str.clone();
                    }
                }
            } else {
                let _ = audit.append(&AuditRecord {
                    timestamp: Utc::now(),
                    plan_id: plan.plan_id.clone(),
                    action: action_name.to_string(),
                    rule_id,
                    target: target.clone(),
                    dry_run: false,
                    success: ok,
                    bytes_reclaimed: bytes,
                    restore_hint: restore_hint.clone(),
                    error: err_str.clone(),
                });
            }
        }

        let keep_sample = !bulk_mode || (ok && ok_samples < 60) || (!ok && err_samples < 60);
        if keep_sample {
            if ok {
                ok_samples += 1;
            } else {
                err_samples += 1;
            }
            results.push(ActionExecutionResult {
                action_summary: action_name.to_string(),
                target,
                success: ok,
                bytes_reclaimed: bytes,
                error: err_str,
                restore_hint,
            });
        }
    }

    if !plan.dry_run && bulk_mode {
        // Safely prune newly-emptied nested subdirectories inside cleaned temp/cache containers
        // (deepest first; `remove_dir` ONLY succeeds on completely empty directories and skips
        // named container roots such as `Temp`, `Cache`, `Local`, `AppData`, `Packages`).
        if !deleted_parent_dirs.is_empty() {
            let mut dirs: Vec<PathBuf> = deleted_parent_dirs.into_iter().collect();
            dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
            for dir in dirs {
                if dir.components().count() < 4 {
                    continue;
                }
                let leaf = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    leaf.as_str(),
                    "temp" | "tmp" | "cache" | "caches" | "local" | "appdata" | "packages"
                ) {
                    continue;
                }
                let _ = std::fs::remove_dir(&dir);
            }
        }

        for ((action_name, rule_id), bucket) in bulk_audit {
            let summary_target = format!(
                "{} (+{} ok, {} skipped)",
                bucket.sample_target, bucket.succeeded, bucket.failed
            );
            let _ = audit.append(&AuditRecord {
                timestamp: Utc::now(),
                plan_id: plan.plan_id.clone(),
                action: action_name.to_string(),
                rule_id,
                target: summary_target,
                dry_run: false,
                success: bucket.succeeded > 0 || bucket.failed == 0,
                bytes_reclaimed: bucket.bytes,
                restore_hint: bucket.restore_hint,
                error: if bucket.failed > 0 {
                    bucket.first_error
                } else {
                    None
                },
            });
        }
    }

    ExecutionReport {
        plan_id: plan.plan_id.clone(),
        dry_run: plan.dry_run,
        executed_at: now,
        total_bytes_reclaimed: total_reclaimed,
        succeeded,
        failed,
        blocked,
        results,
    }
}

fn enrich_lock_error(path: &Path, err: anyhow::Error, hal: &dyn SystemHal) -> anyhow::Error {
    if let Ok(locks) = hal.find_file_locks(path) {
        if !locks.is_empty() {
            let names: Vec<String> = locks
                .iter()
                .map(|l| format!("{} (PID {})", l.process_name, l.pid))
                .collect();
            return anyhow::anyhow!("{err} — locked by: {}", names.join(", "));
        }
    }
    err
}

fn expand_single_wildcard_path(path: &Path) -> Vec<PathBuf> {
    let s = path.to_string_lossy();
    if !s.contains('*') {
        return vec![path.to_path_buf()];
    }
    let parts: Vec<&str> = s.split(['\\', '/']).collect();
    let mut frontier = vec![PathBuf::new()];
    for part in parts {
        if part.is_empty() {
            if frontier.len() == 1 && frontier[0].as_os_str().is_empty() {
                frontier[0].push("/");
            }
            continue;
        }
        if !part.contains('*') {
            for p in &mut frontier {
                if part.ends_with(':') && p.as_os_str().is_empty() {
                    p.push(format!("{part}\\"));
                } else {
                    p.push(part);
                }
            }
        } else {
            let mut next = Vec::new();
            for base in &frontier {
                if let Ok(rd) = std::fs::read_dir(base) {
                    for entry in rd.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if glob_match_ci(part, &name) {
                            next.push(entry.path());
                        }
                    }
                }
            }
            frontier = next;
        }
    }
    frontier
}

fn expand_winapp2_excludes(
    excludes: &[Winapp2ExcludeKey],
    env_map: &HashMap<String, String>,
) -> Vec<String> {
    let mut globs = Vec::new();
    for ek in excludes {
        let Some(base) = expand_env_template(&ek.path_template, env_map) else {
            continue;
        };
        let base_str = base.to_string_lossy().replace('\\', "/");
        let base_trim = base_str.trim_end_matches('/');
        if let Some(ref pat) = ek.pattern {
            let eff_pat = if pat == "*.*" { "*" } else { pat.as_str() };
            globs.push(format!("{base_trim}/{eff_pat}"));
        } else {
            globs.push(format!("{base_trim}/*"));
            globs.push(base_trim.to_string());
        }
    }
    globs
}

#[allow(clippy::too_many_arguments)]
fn collect_path_files_safely(
    path: &Path,
    exclude_globs: &[String],
    min_idle_days: u64,
    now: SystemTime,
    validator: &SafetyValidator,
    whitelist: &WhitelistState,
    compiled_excludes: &[String],
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    cancel: Option<&AtomicBool>,
    control: Option<&ScanControl>,
) -> (u64, u64, Vec<PathBuf>, bool) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (0, 0, Vec::new(), false);
    };
    if meta.file_type().is_symlink() {
        return (0, 0, Vec::new(), true);
    }
    if meta.is_file() {
        add_progress_files(progress, 1);
        let p_str = path.to_string_lossy();
        if exclude_globs.iter().any(|g| glob_match_ci(g, &p_str)) {
            return (0, 0, Vec::new(), true);
        }
        let idle = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .map(|d| d.as_secs() / 86400)
            .unwrap_or(0);
        if idle < min_idle_days {
            return (0, 0, Vec::new(), true);
        }
        return (meta.len(), idle, vec![path.to_path_buf()], false);
    }

    let mut total = 0u64;
    let mut min_matched_idle = u64::MAX;
    let mut files = Vec::new();
    let mut skipped_any = false;
    let mut seen_entries: u64 = 0;
    let mut pending_progress_files: u64 = 0;
    let par = control
        .map(ScanControl::walk_parallelism)
        .unwrap_or(Parallelism::Serial);

    let walker = WalkDir::new(path)
        .parallelism(par)
        .follow_links(false)
        .max_depth(MAX_FALLBACK_TREE_DEPTH)
        .process_read_dir(|_depth, _parent, _state, children| {
            for dir_entry in children.iter_mut().flatten() {
                // Never descend into symlinks or NTFS directory junctions/reparse points.
                if dir_entry.file_type.is_symlink() {
                    dir_entry.read_children_path = None;
                }
            }
        });

    for entry in walker.into_iter().flatten() {
        if entry.path() == path {
            continue;
        }
        seen_entries += 1;
        pending_progress_files += 1;
        if (seen_entries & 0x7F) == 0 {
            if let Some(ctrl) = control {
                if ctrl.check_pause_or_cancel(progress) {
                    skipped_any = true;
                    break;
                }
                ctrl.throttle_yield(seen_entries);
            } else if is_cancelled(cancel) {
                skipped_any = true;
                break;
            }
        }
        if pending_progress_files >= 512 {
            add_progress_files(progress, pending_progress_files);
            pending_progress_files = 0;
        }
        if files.len() >= MAX_SCAN_FILES_PER_TARGET {
            skipped_any = true;
            break;
        }
        let ft = entry.file_type();
        if ft.is_symlink() {
            skipped_any = true;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let p = entry.path();
        if !exclude_globs.is_empty() {
            let p_str = p.to_string_lossy();
            if exclude_globs.iter().any(|g| glob_match_ci(g, &p_str)) {
                skipped_any = true;
                continue;
            }
        }
        if validator
            .validate_child_for_scan(&p, whitelist, compiled_excludes)
            .is_err()
        {
            skipped_any = true;
            continue;
        }
        if let Ok(m) = entry.metadata() {
            let file_idle = if min_idle_days > 0 {
                m.modified()
                    .ok()
                    .and_then(|mt| now.duration_since(mt).ok())
                    .map(|d| d.as_secs() / 86400)
                    .unwrap_or(0)
            } else {
                0
            };
            if file_idle < min_idle_days {
                skipped_any = true;
                continue;
            }
            total = total.saturating_add(m.len());
            min_matched_idle = min_matched_idle.min(file_idle);
            files.push(p);
        } else {
            skipped_any = true;
        }
    }
    add_progress_files(progress, pending_progress_files);

    let idle = if min_matched_idle == u64::MAX {
        0
    } else {
        min_matched_idle
    };
    (total, idle, files, skipped_any)
}

#[allow(clippy::too_many_arguments)]
fn collect_winapp2_matches(
    base_dir: &Path,
    patterns: &[String],
    recurse: bool,
    exclude_globs: &[String],
    now: SystemTime,
    validator: &SafetyValidator,
    whitelist: &WhitelistState,
    compiled_excludes: &[String],
    progress: Option<&Arc<Mutex<ScanProgress>>>,
    cancel: Option<&AtomicBool>,
    control: Option<&ScanControl>,
) -> (u64, u64, Vec<PathBuf>, bool) {
    let max_depth = if recurse { MAX_FALLBACK_TREE_DEPTH } else { 1 };
    let mut total = 0u64;
    let mut latest = SystemTime::UNIX_EPOCH;
    let mut matched = Vec::new();
    let mut skipped_any = false;
    let mut seen_entries: u64 = 0;
    let mut pending_progress_files: u64 = 0;
    let par = control
        .map(ScanControl::walk_parallelism)
        .unwrap_or(Parallelism::Serial);

    let walker = WalkDir::new(base_dir)
        .parallelism(par)
        .follow_links(false)
        .max_depth(max_depth)
        .process_read_dir(|_depth, _parent, _state, children| {
            for dir_entry in children.iter_mut().flatten() {
                if dir_entry.file_type.is_symlink() {
                    dir_entry.read_children_path = None;
                }
            }
        });

    for entry in walker.into_iter().flatten() {
        if entry.path() == base_dir {
            continue;
        }
        seen_entries += 1;
        pending_progress_files += 1;
        if (seen_entries & 0x7F) == 0 {
            if let Some(ctrl) = control {
                if ctrl.check_pause_or_cancel(progress) {
                    skipped_any = true;
                    break;
                }
                ctrl.throttle_yield(seen_entries);
            } else if is_cancelled(cancel) {
                skipped_any = true;
                break;
            }
        }
        if pending_progress_files >= 512 {
            add_progress_files(progress, pending_progress_files);
            pending_progress_files = 0;
        }
        if matched.len() >= MAX_SCAN_FILES_PER_TARGET {
            skipped_any = true;
            break;
        }
        let ft = entry.file_type();
        if ft.is_symlink() {
            skipped_any = true;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        let matches = patterns
            .iter()
            .any(|pat| pat == "*.*" || pat == "*" || glob_match_ci(pat, &name));
        if !matches {
            skipped_any = true;
            continue;
        }
        let p = entry.path();
        if !exclude_globs.is_empty() {
            let p_str = p.to_string_lossy();
            if exclude_globs.iter().any(|g| glob_match_ci(g, &p_str)) {
                skipped_any = true;
                continue;
            }
        }
        if validator
            .validate_child_for_scan(&p, whitelist, compiled_excludes)
            .is_err()
        {
            skipped_any = true;
            continue;
        }
        if let Ok(m) = entry.metadata() {
            total = total.saturating_add(m.len());
            if let Ok(mt) = m.modified() {
                if mt > latest {
                    latest = mt;
                }
            }
            matched.push(p);
        }
    }
    add_progress_files(progress, pending_progress_files);

    let idle = if latest == SystemTime::UNIX_EPOCH {
        0
    } else {
        now.duration_since(latest)
            .unwrap_or(Duration::ZERO)
            .as_secs()
            / 86400
    };
    (total, idle, matched, skipped_any)
}
