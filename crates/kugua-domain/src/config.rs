use crate::types::{Language, MemoryTrimMode, UiMode};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read configuration file {path}: {source}")]
    ReadFailed {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse configuration file {path}: {source}")]
    ParseFailed {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("failed to write configuration file {path}: {source}")]
    WriteFailed {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("configuration validation failed: {0}")]
    ValidationFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryPolicyConfig {
    pub auto_trim_enabled: bool,
    pub mode: MemoryTrimMode,
    pub high_watermark_percent: u32,
    pub cooldown_seconds: u64,
    pub min_idle_seconds: u64,
    pub min_process_working_set_mb: u64,
    pub protect_foreground_process: bool,
}

impl Default for MemoryPolicyConfig {
    fn default() -> Self {
        Self {
            auto_trim_enabled: true,
            mode: MemoryTrimMode::Gentle,
            high_watermark_percent: 82,
            cooldown_seconds: 180,
            min_idle_seconds: 120,
            min_process_working_set_mb: 128,
            protect_foreground_process: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GovernorPolicyConfig {
    pub auto_eco_qos_enabled: bool,
    pub restore_on_exit: bool,
    pub throttle_when_on_ac_power: bool,
    pub shadow_radar_enabled: bool,
    pub shadow_auto_reap_enabled: bool,
    pub shadow_min_score_to_flag: u8,
    pub shadow_min_score_to_auto_reap: u8,
    pub shadow_default_grace_seconds: u64,
}

impl Default for GovernorPolicyConfig {
    fn default() -> Self {
        Self {
            auto_eco_qos_enabled: true,
            restore_on_exit: true,
            throttle_when_on_ac_power: true,
            shadow_radar_enabled: true,
            // Safe by default: never auto-kill shadow processes unless explicitly opted in.
            shadow_auto_reap_enabled: false,
            shadow_min_score_to_flag: 55,
            shadow_min_score_to_auto_reap: 85,
            shadow_default_grace_seconds: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CleanupPolicyConfig {
    pub recycle_bin_first: bool,
    pub winapp2_path: Option<PathBuf>,
    pub project_scan_roots: Vec<PathBuf>,
    pub dormant_project_days: u64,
    pub ollama_idle_days: u64,
    pub max_audit_log_bytes: u64,
}

impl Default for CleanupPolicyConfig {
    fn default() -> Self {
        Self {
            recycle_bin_first: true,
            winapp2_path: None,
            project_scan_roots: Vec::new(),
            dormant_project_days: 14,
            ollama_idle_days: 30,
            max_audit_log_bytes: 10 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WhitelistConfig {
    /// Process executable names (lowercase, e.g. "ollama.exe", "postgres.exe") excluded from trim/EcoQoS/reap.
    pub excluded_processes: Vec<String>,
    /// Directory/file path prefixes excluded from all cleanup scans and deletions.
    pub excluded_paths: Vec<String>,
    /// Rule IDs disabled by the user.
    pub disabled_rule_ids: Vec<String>,
}

impl Default for WhitelistConfig {
    fn default() -> Self {
        Self {
            excluded_processes: vec![
                "obs64.exe".to_string(),
                "audacity.exe".to_string(),
                "postgres.exe".to_string(),
            ],
            excluded_paths: Vec::new(),
            disabled_rule_ids: Vec::new(),
        }
    }
}

impl WhitelistConfig {
    pub fn normalized_process_set(&self) -> HashSet<String> {
        self.excluded_processes
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }
}

fn default_true() -> bool {
    true
}

fn default_bezier_easing() -> [f32; 4] {
    [0.22, 1.0, 0.36, 1.0]
}

fn default_bento_order() -> Vec<String> {
    vec![
        "eco".to_string(),
        "autotrim".to_string(),
        "recycle".to_string(),
        "shadow".to_string(),
    ]
}

/// Strict on-disk config wrapper: requires explicit `schema_version` and `[whitelist]` section
/// so empty/0-byte or truncated files NEVER silently fall back to `Healthy(default)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KuguaGcConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub language: Language,
    #[serde(default)]
    pub ui_mode: UiMode,
    #[serde(default)]
    pub theme: crate::types::UiTheme,
    #[serde(default)]
    pub glass_mode: crate::types::GlassMode,
    #[serde(default)]
    pub scan_intensity: crate::types::ScanIntensity,
    #[serde(default = "default_bezier_easing")]
    pub bezier_easing: [f32; 4],
    #[serde(default = "default_bento_order")]
    pub bento_order: Vec<String>,
    #[serde(default)]
    pub portable_mode: bool,
    #[serde(default = "default_true")]
    pub check_updates_on_startup: bool,
    #[serde(default)]
    pub auto_install_updates: bool,
    #[serde(default)]
    pub memory: MemoryPolicyConfig,
    #[serde(default)]
    pub governor: GovernorPolicyConfig,
    #[serde(default)]
    pub cleanup: CleanupPolicyConfig,
    pub whitelist: WhitelistConfig,
}

impl Default for KuguaGcConfig {
    fn default() -> Self {
        Self {
            schema_version: 1,
            language: Language::ZhCn,
            ui_mode: UiMode::Expert,
            theme: crate::types::UiTheme::Light,
            glass_mode: crate::types::GlassMode::Refract,
            scan_intensity: crate::types::ScanIntensity::Quiet,
            bezier_easing: default_bezier_easing(),
            bento_order: default_bento_order(),
            portable_mode: false,
            check_updates_on_startup: true,
            auto_install_updates: false,
            memory: MemoryPolicyConfig::default(),
            governor: GovernorPolicyConfig::default(),
            cleanup: CleanupPolicyConfig::default(),
            whitelist: WhitelistConfig::default(),
        }
    }
}

impl KuguaGcConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != 1 {
            return Err(ConfigError::ValidationFailed(format!(
                "unsupported schema_version {} (expected 1)",
                self.schema_version
            )));
        }
        if !(50..=99).contains(&self.memory.high_watermark_percent) {
            return Err(ConfigError::ValidationFailed(format!(
                "memory.high_watermark_percent {} out of safe bounds (50..=99)",
                self.memory.high_watermark_percent
            )));
        }
        if self.memory.cooldown_seconds < 30 {
            return Err(ConfigError::ValidationFailed(
                "memory.cooldown_seconds must be >= 30s to prevent page-fault thrashing"
                    .to_string(),
            ));
        }
        if self.governor.shadow_min_score_to_auto_reap < 70 {
            return Err(ConfigError::ValidationFailed(
                "governor.shadow_min_score_to_auto_reap must be >= 70".to_string(),
            ));
        }
        if self.governor.shadow_default_grace_seconds < 10 {
            return Err(ConfigError::ValidationFailed(
                "governor.shadow_default_grace_seconds must be >= 10s".to_string(),
            ));
        }
        let [x1, y1, x2, y2] = self.bezier_easing;
        if !x1.is_finite()
            || !y1.is_finite()
            || !x2.is_finite()
            || !y2.is_finite()
            || !(0.0..=1.0).contains(&x1)
            || !(0.0..=1.0).contains(&x2)
            || !(-0.6..=2.0).contains(&y1)
            || !(-0.6..=2.0).contains(&y2)
        {
            return Err(ConfigError::ValidationFailed(
                "bezier_easing control points out of valid bounds".to_string(),
            ));
        }
        if let Some(ref wp) = self.cleanup.winapp2_path {
            let s = wp.to_string_lossy();
            if s.starts_with(r"\\") || s.starts_with("//") || s.contains('\0') {
                return Err(ConfigError::ValidationFailed(
                    "cleanup.winapp2_path cannot be a UNC or NUL path".to_string(),
                ));
            }
        }
        for root in &self.cleanup.project_scan_roots {
            let s = root.to_string_lossy();
            if s.starts_with(r"\\") || s.starts_with("//") || s.contains('\0') {
                return Err(ConfigError::ValidationFailed(
                    "cleanup.project_scan_roots cannot contain UNC or NUL paths".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// Fail-closed runtime state for configuration and user whitelist integrity.
#[derive(Debug, Clone)]
pub enum WhitelistState {
    /// Configuration and whitelist loaded cleanly; automation & validated actions allowed.
    Healthy(KuguaGcConfig),
    /// Configuration or whitelist file was corrupt/unreadable/truncated — system enters read-only safe mode.
    FailedClosed {
        reason: String,
        fallback_view: KuguaGcConfig,
    },
}

impl WhitelistState {
    pub fn is_healthy(&self) -> bool {
        matches!(self, Self::Healthy(_))
    }

    pub fn failure_reason(&self) -> Option<&str> {
        match self {
            Self::Healthy(_) => None,
            Self::FailedClosed { reason, .. } => Some(reason.as_str()),
        }
    }

    pub fn config(&self) -> &KuguaGcConfig {
        match self {
            Self::Healthy(cfg) => cfg,
            Self::FailedClosed { fallback_view, .. } => fallback_view,
        }
    }

    /// Loads config with strict Fail-Closed semantics:
    /// - Uses `symlink_metadata` directly (never `Path::exists()` which fails open on permission errors).
    /// - Rejects symlinks, 0-byte/truncated files, unknown fields, and out-of-bounds values as `FailedClosed`.
    /// - Only `ErrorKind::NotFound` on first launch returns `Healthy(Default)`.
    pub fn load_fail_closed(path: &Path) -> Self {
        match std::fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Self::FailedClosed {
                        reason: format!(
                            "Refusing symlink/non-regular config file at {}. Entering Fail-Closed mode.",
                            path.display()
                        ),
                        fallback_view: KuguaGcConfig::default(),
                    };
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Self::Healthy(KuguaGcConfig::default());
            }
            Err(err) => {
                return Self::FailedClosed {
                    reason: format!(
                        "Cannot inspect config/whitelist at {} ({}). Entering Fail-Closed mode.",
                        path.display(),
                        err
                    ),
                    fallback_view: KuguaGcConfig::default(),
                };
            }
        }

        match std::fs::read_to_string(path) {
            Ok(raw) => {
                if raw.trim().is_empty() {
                    return Self::FailedClosed {
                        reason: format!(
                            "Empty/truncated config file at {}. Entering Fail-Closed mode.",
                            path.display()
                        ),
                        fallback_view: KuguaGcConfig::default(),
                    };
                }
                match toml::from_str::<KuguaGcConfig>(&raw) {
                    Ok(cfg) => match cfg.validate() {
                        Ok(()) => Self::Healthy(cfg),
                        Err(err) => Self::FailedClosed {
                            reason: format!(
                                "Invalid config policy at {} ({}). Entering Fail-Closed mode.",
                                path.display(),
                                err
                            ),
                            fallback_view: KuguaGcConfig::default(),
                        },
                    },
                    Err(err) => Self::FailedClosed {
                        reason: format!(
                            "Corrupted config/whitelist at {} ({}). Entering Fail-Closed mode.",
                            path.display(),
                            err
                        ),
                        fallback_view: KuguaGcConfig::default(),
                    },
                }
            }
            Err(err) => Self::FailedClosed {
                reason: format!(
                    "Unreadable config/whitelist at {} ({}). Entering Fail-Closed mode.",
                    path.display(),
                    err
                ),
                fallback_view: KuguaGcConfig::default(),
            },
        }
    }

    /// Saves configuration atomically using a unique `create_new` temporary file + `sync_all()`
    /// before replacing the target file, preventing power-loss truncation and symlink overwrite attacks.
    pub fn save_atomic(cfg: &KuguaGcConfig, path: &Path) -> Result<(), ConfigError> {
        cfg.validate()?;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(ConfigError::ValidationFailed(format!(
                    "refusing to overwrite symlink config path {}",
                    path.display()
                )));
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFailed {
                path: path.to_path_buf(),
                source,
            })?;
        }

        static ATOMIC_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let body = toml::to_string_pretty(cfg).expect("KuguaGcConfig must serialize to TOML");
        let nonce = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let seq = ATOMIC_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_name = format!(
            ".{}.{pid}.{nonce}.{seq}.tmp",
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("kugua-gc.toml")
        );
        let tmp_path = path
            .parent()
            .map(|p| p.join(&tmp_name))
            .unwrap_or_else(|| PathBuf::from(&tmp_name));

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| ConfigError::WriteFailed {
                path: tmp_path.clone(),
                source,
            })?;
        file.write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|source| {
                let _ = std::fs::remove_file(&tmp_path);
                ConfigError::WriteFailed {
                    path: tmp_path.clone(),
                    source,
                }
            })?;
        drop(file);

        std::fs::rename(&tmp_path, path).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_path);
            ConfigError::WriteFailed {
                path: path.to_path_buf(),
                source,
            }
        })?;
        Ok(())
    }
}

/// Resolves config & audit paths supporting Portable Mode (`kugua-gc.toml` next to binary)
/// and standard Windows `%APPDATA%\KuguaGC` / `%ProgramData%\KuguaGC`.
/// Security rule: `for_service == true` NEVER honors `.portable` next to binary to prevent hijack.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_file: PathBuf,
    pub audit_log_file: PathBuf,
    pub data_dir: PathBuf,
    pub is_portable: bool,
}

impl AppPaths {
    pub fn resolve(exe_dir: Option<&Path>, for_service: bool) -> Self {
        if !for_service {
            if let Some(dir) = exe_dir {
                let portable_cfg = dir.join("kugua-gc.toml");
                let portable_marker = dir.join(".portable");
                if portable_cfg.exists() || portable_marker.exists() {
                    return Self {
                        config_file: portable_cfg,
                        audit_log_file: dir.join("operations.jsonl"),
                        data_dir: dir.to_path_buf(),
                        is_portable: true,
                    };
                }
            }
        }

        let base = if for_service {
            std::env::var_os("ProgramData")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
                .join("KuguaGC")
        } else {
            std::env::var_os("APPDATA")
                .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join(".config").into_os_string())
                })
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("KuguaGC")
        };

        Self {
            config_file: base.join("kugua-gc.toml"),
            audit_log_file: base.join("operations.jsonl"),
            data_dir: base,
            is_portable: false,
        }
    }

    /// Per-user interactive UI preferences file (`%APPDATA%\KuguaGC\ui-prefs.json` or next to portable exe),
    /// always writable by the interactive user without administrator elevation even when `KuguaGCService`
    /// owns `ProgramData\KuguaGC\kugua-gc.toml`.
    pub fn ui_prefs_file(&self) -> PathBuf {
        self.data_dir.join("ui-prefs.json")
    }

    /// Persistent per-user Disk Map treemap snapshot cache (`%LOCALAPPDATA%\KuguaGC\treemap-cache.json`
    /// or next to portable exe) so reopening Disk Map renders instantly instead of rescanning from zero.
    pub fn treemap_cache_file(&self) -> PathBuf {
        if self.is_portable {
            return self.data_dir.join("treemap-cache.json");
        }
        if let Some(local) =
            std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        {
            return PathBuf::from(local)
                .join("KuguaGC")
                .join("treemap-cache.json");
        }
        self.data_dir.join("treemap-cache.json")
    }

    /// Always-writable per-user WebView2 user data directory (`%LOCALAPPDATA%\KuguaGC\WebView2` or
    /// `WebView2-Admin` when elevated). Prevents WebView2 from attempting to write inside read-only
    /// `C:\Program Files\KuguaGC\` (`E_ACCESSDENIED`) and prevents integrity-level collisions
    /// (`ERROR_INVALID_STATE`) when mixing elevated and standard instances.
    pub fn webview_data_dir(is_elevated: bool) -> PathBuf {
        let leaf = if is_elevated {
            "WebView2-Admin"
        } else {
            "WebView2"
        };
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
        {
            return PathBuf::from(local).join("KuguaGC").join(leaf);
        }
        std::env::temp_dir().join("KuguaGC").join(leaf)
    }

    /// Always-writable per-user startup crash log file (`%LOCALAPPDATA%\KuguaGC\startup-crash.log`,
    /// falling back to `%TEMP%\KuguaGC-crash.log`).
    pub fn crash_log_file() -> PathBuf {
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .or_else(|| std::env::var_os("XDG_STATE_HOME"))
        {
            return PathBuf::from(local)
                .join("KuguaGC")
                .join("startup-crash.log");
        }
        std::env::temp_dir().join("KuguaGC-crash.log")
    }
}

impl KuguaGcConfig {
    /// Returns `true` iff any privileged governance, memory policy, cleanup policy, or whitelist field
    /// differs between `self` and `other`. Pure UI/UX changes (theme, language, layout, Bézier curve,
    /// scan intensity, update check preferences) return `false`.
    pub fn differs_in_privileged_policy(&self, other: &Self) -> bool {
        self.portable_mode != other.portable_mode
            || self.memory != other.memory
            || self.governor != other.governor
            || self.cleanup != other.cleanup
            || self.whitelist != other.whitelist
    }
}

/// Interactive per-user UI & update preferences stored in the current user's writable profile so
/// switching themes (`carbon` / `paper` / `jade`), languages, Bézier curves, or update preferences
/// NEVER triggers `[ELEVATION_REQUIRED]` against `KuguaGCService`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPreferences {
    pub language: Language,
    pub ui_mode: UiMode,
    pub theme: crate::types::UiTheme,
    pub glass_mode: crate::types::GlassMode,
    pub scan_intensity: crate::types::ScanIntensity,
    pub bezier_easing: [f32; 4],
    pub bento_order: Vec<String>,
    pub check_updates_on_startup: bool,
    pub auto_install_updates: bool,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self::from_config(&KuguaGcConfig::default())
    }
}

impl UiPreferences {
    pub fn from_config(cfg: &KuguaGcConfig) -> Self {
        Self {
            language: cfg.language,
            ui_mode: cfg.ui_mode,
            theme: cfg.theme,
            glass_mode: cfg.glass_mode,
            scan_intensity: cfg.scan_intensity,
            bezier_easing: cfg.bezier_easing,
            bento_order: cfg.bento_order.clone(),
            check_updates_on_startup: cfg.check_updates_on_startup,
            auto_install_updates: cfg.auto_install_updates,
        }
    }

    pub fn apply_to(&self, cfg: &mut KuguaGcConfig) {
        cfg.language = self.language;
        cfg.ui_mode = self.ui_mode;
        cfg.theme = self.theme;
        cfg.glass_mode = self.glass_mode;
        cfg.scan_intensity = self.scan_intensity;
        if self.bezier_easing.iter().all(|v| v.is_finite())
            && (0.0..=1.0).contains(&self.bezier_easing[0])
            && (0.0..=1.0).contains(&self.bezier_easing[2])
        {
            cfg.bezier_easing = self.bezier_easing;
        }
        if !self.bento_order.is_empty() && self.bento_order.len() <= 16 {
            cfg.bento_order = self.bento_order.clone();
        }
        cfg.check_updates_on_startup = self.check_updates_on_startup;
        cfg.auto_install_updates = self.auto_install_updates;
    }

    pub fn load_optional(path: &Path) -> Option<Self> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || meta.len() > 64 * 1024 {
            return None;
        }
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str::<Self>(&raw).ok()
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(ConfigError::ValidationFailed(format!(
                    "refusing to overwrite symlink ui prefs path {}",
                    path.display()
                )));
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| ConfigError::WriteFailed {
                path: path.to_path_buf(),
                source,
            })?;
        }
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| ConfigError::ValidationFailed(e.to_string()))?;
        static UI_PREFS_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let nonce = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
        let seq = UI_PREFS_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pid = std::process::id();
        let tmp_path = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!(".ui-prefs.{pid}.{nonce}.{seq}.tmp"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| ConfigError::WriteFailed {
                path: tmp_path.clone(),
                source,
            })?;
        file.write_all(body.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|source| {
                let _ = std::fs::remove_file(&tmp_path);
                ConfigError::WriteFailed {
                    path: tmp_path.clone(),
                    source,
                }
            })?;
        drop(file);
        std::fs::rename(&tmp_path, path).map_err(|source| {
            let _ = std::fs::remove_file(&tmp_path);
            ConfigError::WriteFailed {
                path: path.to_path_buf(),
                source,
            }
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod ui_prefs_tests {
    use super::*;
    use crate::types::{ScanIntensity, UiTheme};

    #[test]
    fn ui_preference_changes_are_not_classified_as_privileged_policy() {
        let base = KuguaGcConfig::default();
        let mut ui_only = base.clone();
        ui_only.theme = UiTheme::Jade;
        ui_only.language = Language::EnUs;
        ui_only.ui_mode = UiMode::Simple;
        ui_only.scan_intensity = ScanIntensity::Turbo;
        ui_only.bezier_easing = [0.34, 1.0, 0.68, 1.0];
        ui_only.auto_install_updates = true;
        assert!(!ui_only.differs_in_privileged_policy(&base));

        let mut priv_changed = base.clone();
        priv_changed
            .whitelist
            .excluded_processes
            .push("calc.exe".to_string());
        assert!(priv_changed.differs_in_privileged_policy(&base));

        let mut mem_changed = base.clone();
        mem_changed.memory.high_watermark_percent = 90;
        assert!(mem_changed.differs_in_privileged_policy(&base));

        // Round-trip atomic persistence & overlay
        let dir = tempfile::TempDir::new().unwrap();
        let prefs_path = dir.path().join("ui-prefs.json");
        UiPreferences::from_config(&ui_only)
            .save_atomic(&prefs_path)
            .unwrap();
        let loaded = UiPreferences::load_optional(&prefs_path).unwrap();
        let mut merged = base.clone();
        loaded.apply_to(&mut merged);
        assert_eq!(merged.theme, UiTheme::Jade);
        assert_eq!(merged.language, Language::EnUs);
        assert!(merged.auto_install_updates);
        assert!(!merged.differs_in_privileged_policy(&base));
    }

    #[test]
    fn webview_data_dir_separates_standard_and_elevated_sessions() {
        let normal = AppPaths::webview_data_dir(false);
        let admin = AppPaths::webview_data_dir(true);
        assert_ne!(normal, admin);
        assert_eq!(
            normal.file_name().and_then(|s| s.to_str()),
            Some("WebView2")
        );
        assert_eq!(
            admin.file_name().and_then(|s| s.to_str()),
            Some("WebView2-Admin")
        );
        let crash_log = AppPaths::crash_log_file();
        assert!(
            crash_log
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.contains("crash.log")),
            "unexpected crash log path: {}",
            crash_log.display()
        );
    }
}
