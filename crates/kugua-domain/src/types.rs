use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    ZhCn,
    EnUs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiMode {
    #[default]
    Simple,
    Expert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiTheme {
    #[default]
    Light,
    Dark,
    Jade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GlassMode {
    #[default]
    Refract,
    Lite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScanIntensity {
    /// 1 worker thread + low background I/O priority + gentle yield pauses (CPU < 10%, silent fan).
    #[default]
    Quiet,
    /// Capped at 4 worker threads with light pacing.
    Balanced,
    /// Up to 75% CPU cores for fast NVMe scans without starving the UI.
    Turbo,
}

impl ScanIntensity {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Quiet => 0,
            Self::Balanced => 1,
            Self::Turbo => 2,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Balanced,
            2 => Self::Turbo,
            _ => Self::Quiet,
        }
    }

    pub fn worker_threads(self) -> usize {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        match self {
            Self::Quiet => 1,
            Self::Balanced => cores.clamp(1, 4),
            Self::Turbo => ((cores * 3) / 4).max(2),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Safe,
    Review,
    Protected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTrimMode {
    #[default]
    Gentle,
    Deep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryAreas {
    pub working_sets: bool,
    pub low_priority_standby: bool,
    pub standby_list: bool,
    pub modified_page_list: bool,
    pub system_file_cache: bool,
    pub combine_memory_lists: bool,
}

impl MemoryAreas {
    /// Gentle mode NEVER sets global `working_sets: true` (which would wipe foreground & protected apps).
    /// Instead, eligible background processes are trimmed individually via `TrimProcessWorkingSet`,
    /// paired solely with kernel `MemoryPurgeLowPriorityStandbyList`.
    pub const fn gentle() -> Self {
        Self {
            working_sets: false,
            low_priority_standby: true,
            standby_list: false,
            modified_page_list: false,
            system_file_cache: false,
            combine_memory_lists: false,
        }
    }

    pub const fn deep() -> Self {
        Self {
            working_sets: true,
            low_priority_standby: true,
            standby_list: true,
            modified_page_list: true,
            system_file_cache: true,
            combine_memory_lists: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemorySnapshot {
    pub timestamp: DateTime<Utc>,
    pub total_physical_bytes: u64,
    pub available_physical_bytes: u64,
    pub used_physical_bytes: u64,
    pub memory_load_percent: u32,
    pub total_commit_bytes: u64,
    pub used_commit_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryTrimReport {
    pub timestamp: DateTime<Utc>,
    pub mode: MemoryTrimMode,
    pub dry_run: bool,
    pub before: MemorySnapshot,
    pub after: MemorySnapshot,
    pub reclaimed_bytes: u64,
    pub trimmed_processes: usize,
    pub skipped_protected: usize,
    pub skipped_excluded: usize,
    pub elevated: bool,
    pub notes: Vec<String>,
}

/// Serializes 64-bit Windows `FILETIME` (`creation_time_100ns`, ~1.34e17 = 57 bits) as a JSON string
/// so JavaScript/WebView2 (`Number.MAX_SAFE_INTEGER` = 2^53 - 1) NEVER silently rounds the low bits
/// and breaks PID-reuse identity checks, while still deserializing both JSON strings and integers.
pub mod u64_string_or_number {
    use serde::de::{self, Deserializer, Visitor};
    use serde::Serializer;
    use std::fmt;

    pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct U64Visitor;

        impl<'de> Visitor<'de> for U64Visitor {
            type Value = u64;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a u64 integer or base-10 string")
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(v)
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                u64::try_from(v).map_err(|_| E::custom("negative integer for u64"))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                v.trim()
                    .parse::<u64>()
                    .map_err(|_| E::custom(format!("invalid u64 string `{v}`")))
            }
        }

        deserializer.deserialize_any(U64Visitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Windows FILETIME (100ns intervals since 1601-01-01 UTC) or monotonic creation stamp.
    #[serde(with = "u64_string_or_number")]
    pub creation_time_100ns: u64,
    /// Normalized lowercase executable path for race-safe verification.
    pub normalized_image_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SignatureStatus {
    SignedTrusted,
    SignedUntrusted,
    Unsigned,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    #[serde(with = "u64_string_or_number")]
    pub creation_time_100ns: u64,
    pub name: String,
    pub image_path: String,
    pub cmdline: String,
    pub cpu_percent: f32,
    pub private_working_set_bytes: u64,
    pub working_set_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub vram_bytes: u64,
    pub priority_class: u32,
    pub eco_qos_enabled: bool,
    pub is_suspended: bool,
    pub has_visible_window: bool,
    pub signature_status: SignatureStatus,
    pub is_elevated: bool,
    /// True when matched by KuguaGC's hardcoded system-critical process protection list.
    #[serde(default)]
    pub is_protected: bool,
    /// Human-readable parent lineage summary (e.g. "Cursor.exe (alive)" or "Cursor.exe (exited)").
    #[serde(default)]
    pub parent_name: Option<String>,
}

impl ProcessInfo {
    pub fn identity(&self) -> ProcessIdentity {
        ProcessIdentity {
            pid: self.pid,
            creation_time_100ns: self.creation_time_100ns,
            normalized_image_path: normalize_proc_path(&self.image_path, &self.name),
        }
    }
}

pub fn normalize_proc_path(image_path: &str, fallback_name: &str) -> String {
    let trimmed = image_path.trim();
    if trimmed.is_empty() {
        fallback_name.trim().to_ascii_lowercase()
    } else {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    }
}

/// Exact original Windows EcoQoS & priority state captured before throttling so restoration
/// returns both OS-managed default `(control_mask=0, state_mask=0)` and pre-existing EcoQoS apps
/// to their exact prior priority & throttling flags without trapping them at `IDLE_PRIORITY_CLASS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EcoQoSOriginalState {
    pub priority_class: u32,
    pub control_mask: u32,
    pub state_mask: u32,
}

impl EcoQoSOriginalState {
    pub fn is_eco_qos_enabled(&self) -> bool {
        (self.control_mask & 1) != 0 && (self.state_mask & 1) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EcoQoSAction {
    /// Apply Windows Efficiency Mode (EcoQoS + IDLE_PRIORITY_CLASS).
    Throttle,
    /// Restore exact original priority & power-throttling masks captured prior to throttling.
    Restore(EcoQoSOriginalState),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProcessEvent {
    Started {
        pid: u32,
        ppid: u32,
        #[serde(with = "u64_string_or_number")]
        creation_time_100ns: u64,
        name: String,
        image_path: String,
        cmdline: String,
        timestamp: DateTime<Utc>,
    },
    Exited {
        pid: u32,
        #[serde(with = "u64_string_or_number")]
        creation_time_100ns: u64,
        timestamp: DateTime<Utc>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShadowProcessFinding {
    pub identity: ProcessIdentity,
    pub process_name: String,
    pub cmdline: String,
    pub signature_id: String,
    pub score: u8,
    /// Dimension 1 (0–35): Parent dead / PID-reuse-verified orphan lineage score.
    #[serde(default)]
    pub score_orphan: u8,
    /// Dimension 2 (0–35): AI / MCP / Headless Browser signature & host match score.
    #[serde(default)]
    pub score_signature: u8,
    /// Dimension 3 (0–15): Headless + idle or broken-pipe CPU spin loop score.
    #[serde(default)]
    pub score_behavior: u8,
    /// Dimension 4 (0–15): Heavy RAM / GPU VRAM holding footprint score.
    #[serde(default)]
    pub score_resource: u8,
    pub risk: RiskLevel,
    pub orphan_parent_name: Option<String>,
    pub parent_exited_secs_ago: Option<u64>,
    pub grace_remaining_secs: u64,
    pub private_ram_bytes: u64,
    pub vram_bytes: u64,
    pub cpu_percent: f32,
    pub reason_zh: String,
    pub reason_en: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupCategory {
    AiCache,
    AiModel,
    AiIde,
    DevCache,
    DevArtifacts,
    SystemTemp,
    WslDocker,
    Winapp2,
    StorageSense,
    SqliteVacuum,
    DuplicateFile,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanupCandidate {
    pub id: String,
    pub rule_id: String,
    pub category: CleanupCategory,
    pub title_zh: String,
    pub title_en: String,
    pub reason_zh: String,
    pub reason_en: String,
    pub path: PathBuf,
    /// When non-empty, ONLY these exact matched files will be deleted — NEVER the parent `path` directory.
    #[serde(default)]
    pub matched_files: Vec<PathBuf>,
    pub estimated_bytes: u64,
    pub idle_days: u64,
    pub risk: RiskLevel,
    pub selected_by_default: bool,
    pub requires_elevation: bool,
    pub use_recycle_bin: bool,
    pub git_dirty: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PlanAction {
    RecycleFile {
        rule_id: String,
        path: PathBuf,
        estimated_bytes: u64,
        risk: RiskLevel,
    },
    PermanentDeleteFile {
        rule_id: String,
        path: PathBuf,
        estimated_bytes: u64,
        risk: RiskLevel,
        explicit_user_override: bool,
    },
    VacuumSqlite {
        rule_id: String,
        path: PathBuf,
        estimated_bytes: u64,
    },
    TrimProcessWorkingSet {
        identity: ProcessIdentity,
        process_name: String,
    },
    PurgeSystemMemory {
        areas: MemoryAreas,
        mode: MemoryTrimMode,
    },
    SetEcoQoS {
        identity: ProcessIdentity,
        process_name: String,
        action: EcoQoSAction,
    },
    SuspendProcess {
        identity: ProcessIdentity,
        process_name: String,
        trim_after_suspend: bool,
    },
    ResumeProcess {
        identity: ProcessIdentity,
        process_name: String,
    },
    TerminateShadowProcess {
        identity: ProcessIdentity,
        process_name: String,
        signature_id: String,
        graceful_first: bool,
        grace_wait_ms: u64,
    },
    RunStorageSenseHandler {
        handler_id: String,
        display_name: String,
        estimated_bytes: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionPlan {
    pub plan_id: String,
    pub created_at: DateTime<Utc>,
    pub dry_run: bool,
    pub automated: bool,
    pub actions: Vec<PlanAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionExecutionResult {
    pub action_summary: String,
    pub target: String,
    pub success: bool,
    pub bytes_reclaimed: u64,
    pub error: Option<String>,
    pub restore_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionReport {
    pub plan_id: String,
    pub dry_run: bool,
    pub executed_at: DateTime<Utc>,
    pub total_bytes_reclaimed: u64,
    pub succeeded: usize,
    pub failed: usize,
    pub blocked: usize,
    pub results: Vec<ActionExecutionResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileLockHolder {
    pub pid: u32,
    pub process_name: String,
    pub service_short_name: Option<String>,
    pub app_type: String,
    pub restartable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskTreemapNode {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub allocated_bytes: u64,
    pub file_count: u64,
    pub is_dir: bool,
    pub children: Vec<DiskTreemapNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub hash_hex: String,
    pub file_size_bytes: u64,
    pub wasted_bytes: u64,
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WslVhdxInfo {
    pub distro_hint: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub is_sparse: Option<bool>,
    pub recommended_commands: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DriveInfo {
    pub root: String,
    pub label: String,
    pub file_system: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageSenseItem {
    pub handler_id: String,
    pub clsid: String,
    pub display_name: String,
    pub description: String,
    pub estimated_bytes: u64,
    pub requires_elevation: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemStatusSummary {
    pub app_name: String,
    pub version: String,
    pub author: String,
    pub mode: String,
    pub is_elevated: bool,
    pub safe_read_only_mode: bool,
    pub safe_mode_reason: Option<String>,
    pub memory: MemorySnapshot,
    pub process_count: usize,
    pub managed_eco_qos_count: usize,
    pub suspended_count: usize,
    pub shadow_process_count: usize,
    pub total_gpu_vram_used_bytes: u64,
    pub etw_active: bool,
    pub foreground_pid: Option<u32>,
}

/// Hardware/OS abstraction layer implemented by `kugua-sys` (real Windows APIs or deterministic Mock).
pub trait SystemHal: Send + Sync {
    fn is_elevated(&self) -> bool;
    fn current_pid(&self) -> u32;
    fn query_memory(&self) -> anyhow::Result<MemorySnapshot>;
    fn list_processes(&self) -> anyhow::Result<Vec<ProcessInfo>>;
    fn query_process_identity(&self, pid: u32) -> anyhow::Result<Option<ProcessIdentity>>;
    fn foreground_pid(&self) -> Option<u32>;

    fn trim_process_working_set(&self, identity: &ProcessIdentity) -> anyhow::Result<u64>;
    fn purge_system_memory(&self, areas: MemoryAreas) -> anyhow::Result<()>;

    fn set_process_eco_qos(
        &self,
        identity: &ProcessIdentity,
        action: EcoQoSAction,
    ) -> anyhow::Result<EcoQoSOriginalState>;

    fn suspend_process(&self, identity: &ProcessIdentity) -> anyhow::Result<()>;
    fn resume_process(&self, identity: &ProcessIdentity) -> anyhow::Result<()>;
    fn terminate_process(
        &self,
        identity: &ProcessIdentity,
        graceful_first: bool,
        grace_wait_ms: u64,
    ) -> anyhow::Result<()>;

    fn is_reparse_or_symlink(&self, path: &Path) -> anyhow::Result<bool>;
    /// Resolves 8.3 short filenames and `subst` mappings via open-handle OS canonicalization
    /// without following symlinks/junctions (`Ok(None)` if the path does not yet exist on disk).
    fn canonicalize_final_path(&self, _path: &Path) -> anyhow::Result<Option<PathBuf>> {
        Ok(None)
    }
    fn move_to_recycle_bin(&self, path: &Path) -> anyhow::Result<()>;
    fn permanent_delete(&self, path: &Path) -> anyhow::Result<()>;
    fn find_file_locks(&self, path: &Path) -> anyhow::Result<Vec<FileLockHolder>>;

    fn scan_volume_mft(&self, volume_root: &Path) -> anyhow::Result<Option<DiskTreemapNode>>;
    /// Cancellable variant of `$MFT` scan; defaults to `scan_volume_mft`.
    fn scan_volume_mft_cancellable(
        &self,
        volume_root: &Path,
        _cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> anyhow::Result<Option<DiskTreemapNode>> {
        self.scan_volume_mft(volume_root)
    }
    /// Lists local fixed/removable storage drives with capacity telemetry.
    fn list_local_drives(&self) -> Vec<DriveInfo> {
        Vec::new()
    }
    fn list_storage_sense_handlers(&self) -> anyhow::Result<Vec<StorageSenseItem>>;
    fn run_storage_sense_handler(&self, handler_id: &str) -> anyhow::Result<u64>;

    fn query_total_gpu_vram_used(&self) -> u64;

    /// Verifies (and enforces on Windows) that the Service Mode data directory (`%ProgramData%\KuguaGC`)
    /// is non-reparse, owned by SYSTEM/Administrators, and protected by a SY/BA-only DACL.
    fn ensure_secure_service_data_dir(&self, _dir: &Path) -> anyhow::Result<()> {
        Ok(())
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.2} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod types_tests {
    use super::*;

    #[test]
    fn v2_2_5_filetime_u64_serializes_as_lossless_json_string_and_accepts_numbers() {
        // Real 2026 Windows 57-bit FILETIME (> JavaScript Number.MAX_SAFE_INTEGER = 2^53 - 1)
        let filetime_2026: u64 = 134_114_512_345_678_917;
        assert!(filetime_2026 > 9_007_199_254_740_991);

        let id = ProcessIdentity {
            pid: 101_300,
            creation_time_100ns: filetime_2026,
            normalized_image_path: r"c:\program files\google\chrome\application\chrome.exe"
                .to_string(),
        };
        let val = serde_json::to_value(&id).unwrap();
        assert_eq!(
            val["creation_time_100ns"],
            serde_json::Value::String(filetime_2026.to_string())
        );
        let back: ProcessIdentity = serde_json::from_value(val).unwrap();
        assert_eq!(back, id);

        // Legacy integer JSON remains accepted seamlessly
        let legacy: ProcessIdentity = serde_json::from_str(
            r#"{"pid":101300,"creation_time_100ns":12345,"normalized_image_path":"c:\\a.exe"}"#,
        )
        .unwrap();
        assert_eq!(legacy.creation_time_100ns, 12345);
    }
}
