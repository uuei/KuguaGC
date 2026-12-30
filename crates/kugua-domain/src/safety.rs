use crate::config::WhitelistState;
use crate::rules::{expand_env_template, glob_match_ci, RulePack};
use crate::types::{
    EcoQoSAction, ExecutionPlan, PlanAction, ProcessIdentity, RiskLevel, SystemHal,
};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};
use thiserror::Error;

/// Hardcoded immutable system-critical Windows & virtualization processes that KuguaGC refuses
/// to trim, throttle, suspend, or terminate regardless of config, IPC, or restore flags.
pub const IMMUTABLE_PROTECTED_PROCESSES: &[&str] = &[
    "system",
    "idle",
    "system idle process",
    "secure system",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "logonui.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "dwm.exe",
    "explorer.exe",
    "fontdrvhost.exe",
    "memory compression",
    "msmpeng.exe",
    "mpdefendercoreservice.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "sgrmbroker.exe",
    "smartscreen.exe",
    "trustedinstaller.exe",
    "tiworker.exe",
    "audiodg.exe",
    "sihost.exe",
    "ctfmon.exe",
    "conhost.exe",
    "openconsole.exe",
    "taskhostw.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "runtimebroker.exe",
    "textinputhost.exe",
    "dllhost.exe",
    "spoolsv.exe",
    "vmmem",
    "vmmemwsl",
    "wslservice.exe",
    "kuguagc.exe",
    "kuguagcservice.exe",
    "kugua-gc.exe",
];

/// Fallback OS protected prefixes (augmented dynamically from `%SystemDrive%`, `%WINDIR%`,
/// `%ProgramFiles%`, `%ProgramFiles(x86)%`, `%ProgramData%`, `%USERPROFILE%`).
pub const IMMUTABLE_PROTECTED_PATH_PREFIXES: &[&str] = &[
    "c:\\windows\\system32",
    "c:\\windows\\syswow64",
    "c:\\windows\\winsxs",
    "c:\\windows\\boot",
    "c:\\program files",
    "c:\\program files (x86)",
    "/etc",
    "/usr",
    "/bin",
    "/sbin",
    "/boot",
    "/lib",
    "/sys",
    "/proc",
];

/// Hardcoded immutable protected user/AI asset path patterns (both exact directory & descendants).
pub const IMMUTABLE_PROTECTED_ASSET_GLOBS: &[&str] = &[
    "*/.git/*",
    "*/.git",
    "*/.ssh/*",
    "*/.ssh",
    "*/.gnupg/*",
    "*/.gnupg",
    "*/memories/*",
    "*/memories",
    "*/skills/*",
    "*/skills",
    "*/prompts/*",
    "*/prompts",
    "*/claude.md",
    "*/.cursor/rules/*",
    "*/.cursor/rules",
    "*/documents/*",
    "*/documents",
    "*/desktop/*",
    "*/desktop",
    "*.vhdx",
    "*.vhd",
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SafetyViolation {
    #[error("Fail-Closed Safe Mode active: {0}")]
    FailClosedMode(String),
    #[error("Protected system or self process blocked: {0}")]
    ProtectedProcess(String),
    #[error("User-whitelisted process blocked: {0}")]
    ExcludedProcess(String),
    #[error("PID identity mismatch (possible PID reuse race) for PID {pid}")]
    PidReuseDetected { pid: u32 },
    #[error("Invalid or dangerous path syntax rejected: {0}")]
    InvalidPath(String),
    #[error("Path traversal component ('..' or '.') rejected: {0}")]
    PathTraversal(String),
    #[error("Drive, UNC, device, or filesystem root path rejected: {0}")]
    RootPathBlocked(String),
    #[error("Protected OS or AI/user asset path (or ancestor thereof) blocked: {0}")]
    ProtectedPath(String),
    #[error("User-excluded path (or ancestor thereof) blocked: {0}")]
    ExcludedPath(String),
    #[error("Symlink / Junction / Reparse Point blocked to prevent escape: {0}")]
    ReparsePointBlocked(String),
    #[error("Automated execution cannot run Review or Protected risk actions: {0}")]
    AutomatedHighRiskBlocked(String),
    #[error("Permanent delete requires explicit user override and Recycle-Bin-first bypass: {0}")]
    PermanentDeleteDisallowed(String),
    #[error("Refusing to act on PID {0} (system reserved or self PID)")]
    ReservedPid(u32),
    #[error("Disallowed process priority class 0x{0:X}")]
    DisallowedPriority(u32),
}

/// Compile-time witness that an `ExecutionPlan` has passed `SafetyValidator`.
#[derive(Debug, Clone)]
pub struct ValidatedPlan {
    plan: ExecutionPlan,
    rejected: Vec<(String, SafetyViolation)>,
}

impl ValidatedPlan {
    pub fn plan(&self) -> &ExecutionPlan {
        &self.plan
    }

    pub fn approved_actions(&self) -> &[PlanAction] {
        &self.plan.actions
    }

    pub fn rejected_actions(&self) -> &[(String, SafetyViolation)] {
        &self.rejected
    }
}

pub struct SafetyValidator {
    protected_processes: HashSet<String>,
    protected_os_prefixes: Vec<String>,
    protected_exact_roots: Vec<String>,
    protected_asset_globs: Vec<String>,
    env_map: HashMap<String, String>,
}

impl SafetyValidator {
    pub fn new(rule_pack: &RulePack, env_map: HashMap<String, String>) -> Self {
        let mut protected_processes: HashSet<String> = IMMUTABLE_PROTECTED_PROCESSES
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        for name in &rule_pack.protected_processes.names {
            protected_processes.insert(name.trim().to_ascii_lowercase());
        }

        let mut protected_os_prefixes: Vec<String> = IMMUTABLE_PROTECTED_PATH_PREFIXES
            .iter()
            .map(|s| s.replace('\\', "/").to_ascii_lowercase())
            .collect();
        // Default-deny C:\Windows and C:\ProgramData (only explicitly allowlisted benign cache leaves are permitted).
        protected_os_prefixes.push("c:/windows".to_string());
        protected_os_prefixes.push("c:/programdata".to_string());

        // Dynamically protect non-C: Windows OS roots from live environment variables.
        let mut protected_exact_roots = vec![
            "c:/windows".to_string(),
            "c:/users".to_string(),
            "c:/programdata".to_string(),
        ];
        if let Some(sys_drive) = env_map.get("SYSTEMDRIVE") {
            let sd = sys_drive
                .trim()
                .trim_end_matches(['\\', '/'])
                .to_ascii_lowercase();
            if !sd.is_empty() {
                protected_exact_roots.push(format!("{sd}/windows"));
                protected_exact_roots.push(format!("{sd}/users"));
                protected_exact_roots.push(format!("{sd}/programdata"));
                protected_os_prefixes.push(format!("{sd}/windows"));
                protected_os_prefixes.push(format!("{sd}/programdata"));
                protected_os_prefixes.push(format!("{sd}/windows/system32"));
                protected_os_prefixes.push(format!("{sd}/windows/syswow64"));
                protected_os_prefixes.push(format!("{sd}/windows/winsxs"));
                protected_os_prefixes.push(format!("{sd}/windows/boot"));
            }
        }
        for var in ["SYSTEMROOT", "WINDIR"] {
            if let Some(v) = env_map.get(var) {
                let norm = normalize_path_for_policy(v).replace('\\', "/");
                if !norm.is_empty() {
                    protected_exact_roots.push(norm.clone());
                    protected_os_prefixes.push(norm.clone());
                    protected_os_prefixes.push(format!("{norm}/system32"));
                    protected_os_prefixes.push(format!("{norm}/syswow64"));
                    protected_os_prefixes.push(format!("{norm}/winsxs"));
                    protected_os_prefixes.push(format!("{norm}/boot"));
                }
            }
        }
        for var in ["PROGRAMDATA", "PROGRAMFILES", "PROGRAMFILES(X86)"] {
            if let Some(v) = env_map.get(var) {
                let norm = normalize_path_for_policy(v).replace('\\', "/");
                if !norm.is_empty() {
                    protected_exact_roots.push(norm.clone());
                    protected_os_prefixes.push(norm);
                }
            }
        }
        for var in ["TEMP", "TMP"] {
            if let Some(v) = env_map.get(var) {
                let norm = normalize_path_for_policy(v).replace('\\', "/");
                if !norm.is_empty() {
                    // Never delete the %TEMP% root directory itself (aged items inside it remain cleanable).
                    protected_exact_roots.push(norm);
                }
            }
        }
        if let Some(la) = env_map.get("LOCALAPPDATA") {
            let norm = normalize_path_for_policy(la).replace('\\', "/");
            if !norm.is_empty() {
                protected_exact_roots.push(norm.clone());
                protected_exact_roots.push(format!("{norm}/temp"));
            }
        }
        if let Some(up) = env_map.get("USERPROFILE") {
            let norm = normalize_path_for_policy(up).replace('\\', "/");
            if !norm.is_empty() {
                // Never allow deleting the entire user profile root or Documents/Desktop
                protected_exact_roots.push(norm.clone());
                protected_os_prefixes.push(format!("{norm}/documents"));
                protected_os_prefixes.push(format!("{norm}/desktop"));
            }
        }

        let mut protected_asset_globs: Vec<String> = IMMUTABLE_PROTECTED_ASSET_GLOBS
            .iter()
            .map(|s| s.to_string())
            .collect();
        for g in &rule_pack.protected_assets.path_globs {
            let expanded = expand_env_template(g, &env_map)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| g.clone());
            protected_asset_globs.push(expanded);
        }

        Self {
            protected_processes,
            protected_os_prefixes,
            protected_exact_roots,
            protected_asset_globs,
            env_map,
        }
    }

    pub fn is_protected_process_name(&self, name: &str) -> bool {
        let lower = name.trim().to_ascii_lowercase();
        let base = lower
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&lower)
            .to_string();
        self.protected_processes.contains(&lower) || self.protected_processes.contains(&base)
    }

    /// Returns `true` if `path` falls inside protected OS / ProgramData / system directories
    /// (used by MCP lock-oracle to refuse probing system secrets such as `System32\config\SAM`).
    pub fn is_protected_os_or_system_path(&self, path: &Path) -> bool {
        let norm_win = normalize_path_for_policy(&path.to_string_lossy());
        let norm_slash = norm_win.replace('\\', "/");
        if is_root_path(&norm_win) || is_user_profile_root(&norm_slash) {
            return true;
        }
        self.protected_os_prefixes
            .iter()
            .any(|p| is_same_or_descendant(&norm_slash, p))
    }

    /// Rejects dangerous raw path syntax (interior NUL, wildcards, control chars, UNC/device
    /// namespaces, relative paths, ADS colons, traversal, or Win32 trailing dots/spaces).
    pub fn validate_path_syntax(path: &Path) -> Result<String, SafetyViolation> {
        let raw = path.to_string_lossy();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SafetyViolation::RootPathBlocked("<empty>".to_string()));
        }

        // Reject NUL, wildcards, control chars, shell redirectors
        if raw.chars().any(|c| {
            c == '\0'
                || c == '*'
                || c == '?'
                || c == '<'
                || c == '>'
                || c == '|'
                || c == '"'
                || c.is_control()
        }) {
            return Err(SafetyViolation::InvalidPath(raw.into_owned()));
        }

        // Reject UNC, device namespace (`\\.\`, `//./`, `\\?\GLOBALROOT`, `\\?\Volume`, `\\server\share`)
        let unified_lower = trimmed.replace('/', "\\").to_ascii_lowercase();
        if unified_lower.starts_with(r"\\.\")
            || unified_lower.starts_with(r"\\?\unc\")
            || unified_lower.starts_with(r"\\?\globalroot")
            || unified_lower.starts_with(r"\\?\volume")
        {
            return Err(SafetyViolation::RootPathBlocked(raw.into_owned()));
        }
        let without_ext = unified_lower
            .strip_prefix(r"\\?\")
            .unwrap_or(&unified_lower);
        if without_ext.starts_with(r"\\") {
            return Err(SafetyViolation::RootPathBlocked(raw.into_owned()));
        }

        // Must be absolute: either `X:\...` or POSIX `/...`
        let is_win_abs = without_ext.len() >= 3
            && without_ext.as_bytes()[0].is_ascii_alphabetic()
            && without_ext.as_bytes()[1] == b':'
            && without_ext.as_bytes()[2] == b'\\';
        let is_posix_abs = without_ext.starts_with('\\') && !cfg!(target_os = "windows");
        if !is_win_abs && !is_posix_abs {
            return Err(SafetyViolation::InvalidPath(raw.into_owned()));
        }

        // Reject Alternate Data Streams (`:` anywhere after drive prefix)
        let after_drive = if is_win_abs {
            &without_ext[2..]
        } else {
            without_ext
        };
        if after_drive.contains(':') {
            return Err(SafetyViolation::InvalidPath(raw.into_owned()));
        }

        // Reject `.`, `..`, and Win32 trailing dot/space tricks (`System32.`, `CLAUDE.md `)
        for seg in after_drive.split('\\').filter(|s| !s.is_empty()) {
            if seg == "." || seg == ".." {
                return Err(SafetyViolation::PathTraversal(raw.into_owned()));
            }
            if seg.ends_with('.') || seg.ends_with(' ') {
                return Err(SafetyViolation::InvalidPath(raw.into_owned()));
            }
        }
        for comp in path.components() {
            if matches!(comp, Component::ParentDir | Component::CurDir) {
                return Err(SafetyViolation::PathTraversal(raw.into_owned()));
            }
        }

        Ok(normalize_path_for_policy(trimmed))
    }

    /// Pre-normalizes user-configured `excluded_paths` once per scan so evaluating
    /// 100k+ candidate files never re-expands environment templates per entry.
    pub fn compile_excluded_paths(&self, whitelist: &WhitelistState) -> Vec<String> {
        whitelist
            .config()
            .whitelist
            .excluded_paths
            .iter()
            .filter_map(|excl| {
                let expanded = expand_env_template(excl, &self.env_map)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| excl.clone());
                let norm = normalize_path_for_policy(&expanded).replace('\\', "/");
                if norm.is_empty() {
                    None
                } else {
                    Some(norm)
                }
            })
            .collect()
    }

    fn validate_normalized_cleanup_policy(
        &self,
        norm_win: &str,
        raw_display: &str,
        whitelist: &WhitelistState,
    ) -> Result<(), SafetyViolation> {
        let compiled = self.compile_excluded_paths(whitelist);
        self.validate_normalized_cleanup_policy_with_excludes(norm_win, raw_display, &compiled)
    }

    fn validate_normalized_cleanup_policy_with_excludes(
        &self,
        norm_win: &str,
        raw_display: &str,
        compiled_excludes: &[String],
    ) -> Result<(), SafetyViolation> {
        let norm_slash = norm_win.replace('\\', "/");

        if is_root_path(norm_win) {
            return Err(SafetyViolation::RootPathBlocked(raw_display.to_string()));
        }

        // Never delete ANY Windows user profile root (`C:\Users\alice`) or KuguaGC's own ProgramData dir.
        if is_user_profile_root(&norm_slash)
            || glob_match_ci("*/programdata/kuguagc", &norm_slash)
            || glob_match_ci("*/programdata/kuguagc/*", &norm_slash)
        {
            return Err(SafetyViolation::ProtectedPath(raw_display.to_string()));
        }

        // Never delete exact protected roots or any ancestor thereof.
        for exact in &self.protected_exact_roots {
            if norm_slash == *exact || is_same_or_descendant(exact, &norm_slash) {
                return Err(SafetyViolation::ProtectedPath(raw_display.to_string()));
            }
        }

        // Reject protected OS / ProgramData directories (and ancestors), except explicitly allowlisted benign caches!
        let allowlisted_os_cache = is_explicitly_allowlisted_os_cache(&norm_slash);
        for prefix in &self.protected_os_prefixes {
            if is_same_or_descendant(prefix, &norm_slash) {
                return Err(SafetyViolation::ProtectedPath(raw_display.to_string()));
            }
            if is_same_or_descendant(&norm_slash, prefix) && !allowlisted_os_cache {
                return Err(SafetyViolation::ProtectedPath(raw_display.to_string()));
            }
        }

        // Reject protected AI/user asset globs (exact, descendants, and `.vhdx`/`.vhd` virtual disks)
        for glob in &self.protected_asset_globs {
            if glob_match_ci(glob, &norm_slash) {
                return Err(SafetyViolation::ProtectedPath(raw_display.to_string()));
            }
        }

        // Bidirectional user-exclusion check (neither delete an excluded path NOR its parent!)
        for excl_norm in compiled_excludes {
            if !excl_norm.is_empty()
                && (is_same_or_descendant(&norm_slash, excl_norm)
                    || is_same_or_descendant(excl_norm, &norm_slash)
                    || glob_match_ci(excl_norm, &norm_slash))
            {
                return Err(SafetyViolation::ExcludedPath(raw_display.to_string()));
            }
        }

        Ok(())
    }

    /// Fast in-memory policy check for child files/subdirs discovered under a root directory
    /// that has ALREADY passed full OS `validate_cleanup_path` (ancestor reparse check +
    /// canonical final path resolution + protected marker check).
    /// Eliminates per-file `CreateFileW` / `GetFinalPathNameByHandleW` syscall storms during
    /// read-only scanning, while `validate_plan` still enforces full OS canonicalization
    /// and handle-pinned reparse verification before ANY real deletion.
    pub fn validate_child_for_scan(
        &self,
        path: &Path,
        whitelist: &WhitelistState,
        compiled_excludes: &[String],
    ) -> Result<(), SafetyViolation> {
        if let Some(reason) = whitelist.failure_reason() {
            return Err(SafetyViolation::FailClosedMode(reason.to_string()));
        }
        let norm_win = Self::validate_path_syntax(path)?;
        let raw = path.to_string_lossy();
        self.validate_normalized_cleanup_policy_with_excludes(&norm_win, &raw, compiled_excludes)
    }

    /// Validates a cleanup path against all Five Safety Laws:
    /// syntax, 8.3/subst canonical path resolution, root, default-deny OS/ProgramData prefixes,
    /// user-profile roots, AI/user assets & directory markers, bidirectional user exclusions,
    /// and **immutable ancestor+leaf Reparse/Symlink check**.
    pub fn validate_cleanup_path(
        &self,
        path: &Path,
        whitelist: &WhitelistState,
        hal: &dyn SystemHal,
    ) -> Result<(), SafetyViolation> {
        if let Some(reason) = whitelist.failure_reason() {
            return Err(SafetyViolation::FailClosedMode(reason.to_string()));
        }

        let norm_win = Self::validate_path_syntax(path)?;
        let raw = path.to_string_lossy();
        self.validate_normalized_cleanup_policy(&norm_win, &raw, whitelist)?;

        // Immutable ancestor + leaf Reparse Point / Symlink check (cannot be turned off by config!).
        // Both `WindowsSystemHal` and `MockSystemHal` inspect `path` and every existing ancestor
        // up to the volume root in a single O(depth) pass.
        match hal.is_reparse_or_symlink(path) {
            Ok(false) => {}
            Ok(true) | Err(_) => {
                return Err(SafetyViolation::ReparsePointBlocked(raw.into_owned()));
            }
        }

        // Resolve 8.3 short filenames (e.g. `PROGRA~1`, `DOCUME~1`, `CLAUDE~1.MD`) & `subst` drives
        // via open-handle OS canonicalization and re-validate the canonical final path!
        let canon = hal
            .canonicalize_final_path(path)
            .map_err(|_| SafetyViolation::ReparsePointBlocked(raw.clone().into_owned()))?;
        if let Some(ref canon_path) = canon {
            let canon_norm = Self::validate_path_syntax(canon_path)?;
            let canon_raw = canon_path.to_string_lossy();
            self.validate_normalized_cleanup_policy(&canon_norm, &canon_raw, whitelist)?;
        }

        // Prevent ancestor directory wipe of repositories or user profile asset containers
        // (e.g., deleting a repo root that directly contains `.git`, `.ssh`, `CLAUDE.md`, `Documents`, etc.).
        let check_dir = canon.as_deref().unwrap_or(path);
        if directory_contains_protected_marker(check_dir) {
            return Err(SafetyViolation::ProtectedPath(raw.into_owned()));
        }

        Ok(())
    }

    /// Validates a process control action against protected lists, user exclusions (checked against
    /// BOTH caller name AND OS-verified live image basename!), reserved PIDs, and live triple-identity.
    pub fn validate_process_action(
        &self,
        identity: &ProcessIdentity,
        process_name: &str,
        whitelist: &WhitelistState,
        hal: &dyn SystemHal,
        allow_when_restoring: bool,
    ) -> Result<(), SafetyViolation> {
        let excluded_set = whitelist.config().whitelist.normalized_process_set();
        self.validate_process_action_with_set(
            identity,
            process_name,
            whitelist,
            &excluded_set,
            hal,
            allow_when_restoring,
        )
    }

    pub fn validate_process_action_with_set(
        &self,
        identity: &ProcessIdentity,
        process_name: &str,
        whitelist: &WhitelistState,
        user_excluded: &HashSet<String>,
        hal: &dyn SystemHal,
        allow_when_restoring: bool,
    ) -> Result<(), SafetyViolation> {
        if !allow_when_restoring {
            if let Some(reason) = whitelist.failure_reason() {
                return Err(SafetyViolation::FailClosedMode(reason.to_string()));
            }
        }

        // System reserved PIDs (0 = Idle, 4 = System) and self PID
        if identity.pid == 0 || identity.pid == 4 || identity.pid == hal.current_pid() {
            return Err(SafetyViolation::ReservedPid(identity.pid));
        }
        // Fail closed on missing creation timestamp or image path
        if identity.creation_time_100ns == 0 || identity.normalized_image_path.trim().is_empty() {
            return Err(SafetyViolation::PidReuseDetected { pid: identity.pid });
        }

        // Protected processes are ALWAYS blocked — even if `allow_when_restoring` is set!
        if self.is_protected_process_name(process_name)
            || self.is_protected_process_name(&identity.normalized_image_path)
        {
            return Err(SafetyViolation::ProtectedProcess(process_name.to_string()));
        }

        // Triple-identity verification against live OS state to defeat PID reuse races & name spoofing.
        let live = hal
            .query_process_identity(identity.pid)
            .map_err(|_| SafetyViolation::PidReuseDetected { pid: identity.pid })?;
        let actual = match live {
            Some(actual)
                if actual.pid == identity.pid
                    && actual.creation_time_100ns == identity.creation_time_100ns
                    && actual.creation_time_100ns != 0
                    && !actual.normalized_image_path.is_empty()
                    && actual.normalized_image_path == identity.normalized_image_path =>
            {
                actual
            }
            _ => return Err(SafetyViolation::PidReuseDetected { pid: identity.pid }),
        };

        // Re-check protected process AND user whitelist against OS-verified live executable basename!
        let live_basename = actual
            .normalized_image_path
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&actual.normalized_image_path);
        if self.is_protected_process_name(live_basename) {
            return Err(SafetyViolation::ProtectedProcess(live_basename.to_string()));
        }

        if !allow_when_restoring {
            let lower_name = process_name.trim().to_ascii_lowercase();
            if user_excluded.contains(&lower_name) || user_excluded.contains(live_basename) {
                return Err(SafetyViolation::ExcludedProcess(live_basename.to_string()));
            }
        }

        Ok(())
    }

    /// Validates a complete `ExecutionPlan`, producing a `ValidatedPlan` containing only
    /// actions that strictly satisfied all Five Safety Laws.
    pub fn validate_plan(
        &self,
        plan: &ExecutionPlan,
        whitelist: &WhitelistState,
        hal: &dyn SystemHal,
    ) -> Result<ValidatedPlan, SafetyViolation> {
        let all_restore_only = !plan.actions.is_empty()
            && plan.actions.iter().all(|a| {
                matches!(
                    a,
                    PlanAction::SetEcoQoS {
                        action: EcoQoSAction::Restore(_),
                        ..
                    } | PlanAction::ResumeProcess { .. }
                )
            });

        if !all_restore_only {
            if let Some(reason) = whitelist.failure_reason() {
                return Err(SafetyViolation::FailClosedMode(reason.to_string()));
            }
        }

        let mut approved = Vec::with_capacity(plan.actions.len());
        let mut rejected = Vec::new();
        let disabled_rules: HashSet<String> = whitelist
            .config()
            .whitelist
            .disabled_rule_ids
            .iter()
            .cloned()
            .collect();
        let user_excluded = whitelist.config().whitelist.normalized_process_set();

        let use_parent_cache = plan.actions.len() > 25;
        let mut verified_parents: HashSet<std::path::PathBuf> = HashSet::new();

        let mut validate_path_for_plan = |path: &Path| -> Result<(), SafetyViolation> {
            if !use_parent_cache {
                return self.validate_cleanup_path(path, whitelist, hal);
            }
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    if !verified_parents.contains(parent) {
                        Self::validate_path_syntax(parent)?;
                        match hal.is_reparse_or_symlink(parent) {
                            Ok(false) => {}
                            Ok(true) | Err(_) => {
                                return Err(SafetyViolation::ReparsePointBlocked(
                                    parent.to_string_lossy().into_owned(),
                                ));
                            }
                        }
                        if hal.canonicalize_final_path(parent).is_err() {
                            return Err(SafetyViolation::ReparsePointBlocked(
                                parent.to_string_lossy().into_owned(),
                            ));
                        }
                        verified_parents.insert(parent.to_path_buf());
                    }

                    // Fast leaf verification for regular non-symlink files inside a verified parent.
                    // Directories still undergo full `validate_cleanup_path` (including protected marker scan).
                    if let Ok(meta) = std::fs::symlink_metadata(path) {
                        if meta.file_type().is_symlink() {
                            return Err(SafetyViolation::ReparsePointBlocked(
                                path.to_string_lossy().into_owned(),
                            ));
                        }
                        if meta.is_file() {
                            let norm_win = Self::validate_path_syntax(path)?;
                            let raw = path.to_string_lossy();
                            self.validate_normalized_cleanup_policy(&norm_win, &raw, whitelist)?;
                            return Ok(());
                        }
                    }
                }
            }
            self.validate_cleanup_path(path, whitelist, hal)
        };

        for action in &plan.actions {
            let check = match action {
                PlanAction::RecycleFile {
                    rule_id,
                    path,
                    risk,
                    ..
                } => {
                    if *risk == RiskLevel::Protected {
                        Err(SafetyViolation::ProtectedPath(
                            path.to_string_lossy().into_owned(),
                        ))
                    } else if plan.automated && *risk != RiskLevel::Safe {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(rule_id.clone()))
                    } else if disabled_rules.contains(rule_id) {
                        Err(SafetyViolation::ExcludedPath(format!("rule {rule_id}")))
                    } else {
                        validate_path_for_plan(path)
                    }
                }
                PlanAction::PermanentDeleteFile {
                    rule_id,
                    path,
                    risk,
                    explicit_user_override,
                    ..
                } => {
                    if *risk == RiskLevel::Protected {
                        Err(SafetyViolation::ProtectedPath(
                            path.to_string_lossy().into_owned(),
                        ))
                    } else if plan.automated {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(rule_id.clone()))
                    } else if disabled_rules.contains(rule_id) {
                        Err(SafetyViolation::ExcludedPath(format!("rule {rule_id}")))
                    } else if !*explicit_user_override
                        && whitelist.config().cleanup.recycle_bin_first
                    {
                        Err(SafetyViolation::PermanentDeleteDisallowed(
                            path.to_string_lossy().into_owned(),
                        ))
                    } else {
                        validate_path_for_plan(path)
                    }
                }
                PlanAction::VacuumSqlite { rule_id, path, .. } => {
                    if plan.automated {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(rule_id.clone()))
                    } else if disabled_rules.contains(rule_id) {
                        Err(SafetyViolation::ExcludedPath(format!("rule {rule_id}")))
                    } else {
                        self.validate_cleanup_path(path, whitelist, hal)
                    }
                }
                PlanAction::TrimProcessWorkingSet {
                    identity,
                    process_name,
                } => self.validate_process_action_with_set(
                    identity,
                    process_name,
                    whitelist,
                    &user_excluded,
                    hal,
                    false,
                ),
                PlanAction::PurgeSystemMemory { areas, mode } => {
                    if plan.automated
                        && (*mode == crate::types::MemoryTrimMode::Deep
                            || areas.working_sets
                            || areas.standby_list)
                    {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(format!(
                            "automated deep system memory purge ({mode:?})"
                        )))
                    } else {
                        Ok(())
                    }
                }
                PlanAction::SetEcoQoS {
                    identity,
                    process_name,
                    action,
                } => match action {
                    EcoQoSAction::Throttle => self.validate_process_action_with_set(
                        identity,
                        process_name,
                        whitelist,
                        &user_excluded,
                        hal,
                        false,
                    ),
                    EcoQoSAction::Restore(orig) => {
                        if !is_safe_restore_priority(orig.priority_class) {
                            Err(SafetyViolation::DisallowedPriority(orig.priority_class))
                        } else {
                            self.validate_process_action_with_set(
                                identity,
                                process_name,
                                whitelist,
                                &user_excluded,
                                hal,
                                true,
                            )
                        }
                    }
                },
                PlanAction::SuspendProcess {
                    identity,
                    process_name,
                    ..
                } => {
                    if plan.automated {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(
                            process_name.clone(),
                        ))
                    } else {
                        self.validate_process_action_with_set(
                            identity,
                            process_name,
                            whitelist,
                            &user_excluded,
                            hal,
                            false,
                        )
                    }
                }
                PlanAction::ResumeProcess {
                    identity,
                    process_name,
                } => self.validate_process_action_with_set(
                    identity,
                    process_name,
                    whitelist,
                    &user_excluded,
                    hal,
                    true,
                ),
                PlanAction::TerminateShadowProcess {
                    identity,
                    process_name,
                    ..
                } => {
                    if plan.automated && !whitelist.config().governor.shadow_auto_reap_enabled {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(format!(
                            "shadow auto-reap disabled for {process_name}"
                        )))
                    } else {
                        self.validate_process_action_with_set(
                            identity,
                            process_name,
                            whitelist,
                            &user_excluded,
                            hal,
                            false,
                        )
                    }
                }
                PlanAction::RunStorageSenseHandler { handler_id, .. } => {
                    if plan.automated {
                        Err(SafetyViolation::AutomatedHighRiskBlocked(
                            handler_id.clone(),
                        ))
                    } else if disabled_rules.contains(handler_id) {
                        Err(SafetyViolation::ExcludedPath(handler_id.clone()))
                    } else {
                        Ok(())
                    }
                }
            };

            match check {
                Ok(()) => approved.push(action.clone()),
                Err(v) => rejected.push((format!("{action:?}"), v)),
            }
        }

        Ok(ValidatedPlan {
            plan: ExecutionPlan {
                plan_id: plan.plan_id.clone(),
                created_at: plan.created_at,
                dry_run: plan.dry_run,
                automated: plan.automated,
                actions: approved,
            },
            rejected,
        })
    }
}

/// Rejects dangerous priorities such as `REALTIME_PRIORITY_CLASS` (0x100) from untrusted restore requests.
fn is_safe_restore_priority(prio: u32) -> bool {
    matches!(
        prio,
        0x0000_0020 // NORMAL_PRIORITY_CLASS
        | 0x0000_0040 // IDLE_PRIORITY_CLASS
        | 0x0000_0080 // HIGH_PRIORITY_CLASS
        | 0x0000_4000 // BELOW_NORMAL_PRIORITY_CLASS
        | 0x0000_8000 // ABOVE_NORMAL_PRIORITY_CLASS
    )
}

fn is_same_or_descendant(path_slash: &str, prefix_slash: &str) -> bool {
    path_slash == prefix_slash
        || (path_slash.len() > prefix_slash.len()
            && path_slash.starts_with(prefix_slash)
            && path_slash.as_bytes()[prefix_slash.len()] == b'/')
}

pub fn normalize_path_for_policy(raw: &str) -> String {
    let trimmed = raw.trim();
    let unified = trimmed.replace('/', "\\").to_ascii_lowercase();
    let stripped = unified
        .strip_prefix(r"\\?\unc\")
        .map(|s| format!(r"\\{s}"))
        .or_else(|| unified.strip_prefix(r"\\?\").map(ToString::to_string))
        .unwrap_or(unified);
    let mut out = String::with_capacity(stripped.len());
    let mut prev_sep = false;
    for (i, ch) in stripped.chars().enumerate() {
        if ch == '\\' {
            if !prev_sep || i < 2 {
                out.push(ch);
            }
            prev_sep = true;
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    if out.len() > 3 && out.ends_with('\\') {
        out.pop();
    }
    out
}

pub fn is_root_path(norm_win: &str) -> bool {
    if norm_win == "\\" || norm_win == "/" || norm_win.is_empty() {
        return true;
    }
    let bytes = norm_win.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return true;
    }
    if let Some(rest) = norm_win.strip_prefix(r"\\") {
        let segments: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
        if segments.len() <= 2 {
            return true;
        }
    }
    false
}

/// Returns `true` for any immediate Windows user profile directory (`X:/users/<name>`),
/// preventing accidental deletion of ANY user's home directory even when running as `LocalSystem`.
fn is_user_profile_root(norm_slash: &str) -> bool {
    let bytes = norm_slash.as_bytes();
    if bytes.len() < 9 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'/' {
        return false;
    }
    let rest = &norm_slash[3..];
    if let Some(after_users) = rest.strip_prefix("users/") {
        return !after_users.is_empty() && !after_users.contains('/');
    }
    false
}

/// Explicit benign OS cache leaf allowlist inside default-denied `Windows` / `ProgramData` trees.
fn is_explicitly_allowlisted_os_cache(norm_slash: &str) -> bool {
    let allowlist = [
        "?:/*/windows/logs/windowsupdate",
        "?:/windows/logs/windowsupdate",
        "?:/windows/logs/windowsupdate/*",
        "?:/windows/softwaredistribution/deliveryoptimization/cache",
        "?:/windows/softwaredistribution/deliveryoptimization/cache/*",
        "?:/windows/temp/*",
        "?:/programdata/microsoft/windows/wer/reportarchive",
        "?:/programdata/microsoft/windows/wer/reportarchive/*",
        "?:/programdata/microsoft/windows/wer/reportqueue",
        "?:/programdata/microsoft/windows/wer/reportqueue/*",
    ];
    allowlist.iter().any(|g| glob_match_ci(g, norm_slash))
}

/// Refuses deleting an existing directory if it directly contains high-value user/repo/AI markers.
fn directory_contains_protected_marker(dir: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    const MARKERS: &[&str] = &[
        ".git",
        ".ssh",
        ".gnupg",
        "claude.md",
        "documents",
        "desktop",
        "memories",
        "skills",
        "prompts",
    ];
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if MARKERS.contains(&name.as_str()) {
            return true;
        }
    }
    false
}
