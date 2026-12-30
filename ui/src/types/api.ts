export type Language = 'zh_cn' | 'en_us';
export type UiMode = 'simple' | 'expert';
export type UiTheme = 'light' | 'dark' | 'jade';
export type GlassMode = 'refract' | 'lite';
export type ScanIntensity = 'quiet' | 'balanced' | 'turbo';
export type RiskLevel = 'safe' | 'review' | 'protected';
export type MemoryTrimMode = 'gentle' | 'deep';
export type NavTab =
  | 'dashboard'
  | 'memory'
  | 'processes'
  | 'shadow'
  | 'cleaner'
  | 'diskmap'
  | 'audit'
  | 'settings';

export interface MemorySnapshot {
  timestamp: string;
  total_physical_bytes: number;
  available_physical_bytes: number;
  used_physical_bytes: number;
  memory_load_percent: number;
  total_commit_bytes: number;
  used_commit_bytes: number;
}

export interface MemoryTrimReport {
  timestamp: string;
  mode: MemoryTrimMode;
  dry_run: boolean;
  before: MemorySnapshot;
  after: MemorySnapshot;
  reclaimed_bytes: number;
  trimmed_processes: number;
  skipped_protected: number;
  skipped_excluded: number;
  elevated: boolean;
  notes: string[];
}

export interface ProcessIdentity {
  pid: number;
  creation_time_100ns: number;
  normalized_image_path: string;
}

export interface ProcessInfo {
  pid: number;
  ppid: number;
  creation_time_100ns: number;
  name: string;
  image_path: string;
  cmdline: string;
  cpu_percent: number;
  private_working_set_bytes: number;
  working_set_bytes: number;
  io_read_bytes: number;
  io_write_bytes: number;
  vram_bytes: number;
  priority_class: number;
  eco_qos_enabled: boolean;
  is_suspended: boolean;
  has_visible_window: boolean;
  signature_status: 'signed_trusted' | 'signed_untrusted' | 'unsigned' | 'unknown';
  is_elevated: boolean;
  is_protected: boolean;
  parent_name?: string | null;
}

export interface ShadowProcessFinding {
  identity: ProcessIdentity;
  process_name: string;
  cmdline: string;
  signature_id: string;
  score: number;
  score_orphan: number;
  score_signature: number;
  score_behavior: number;
  score_resource: number;
  risk: RiskLevel;
  orphan_parent_name?: string | null;
  parent_exited_secs_ago?: number | null;
  grace_remaining_secs: number;
  private_ram_bytes: number;
  vram_bytes: number;
  cpu_percent: number;
  reason_zh: string;
  reason_en: string;
}

export type CleanupCategory =
  | 'ai_cache'
  | 'ai_model'
  | 'ai_ide'
  | 'dev_cache'
  | 'dev_artifacts'
  | 'system_temp'
  | 'wsl_docker'
  | 'winapp2'
  | 'storage_sense'
  | 'sqlite_vacuum'
  | 'duplicate_file';

export interface CleanupCandidate {
  id: string;
  rule_id: string;
  category: CleanupCategory;
  title_zh: string;
  title_en: string;
  reason_zh: string;
  reason_en: string;
  path: string;
  matched_files: string[];
  matched_file_count?: number;
  estimated_bytes: number;
  idle_days: number;
  risk: RiskLevel;
  selected_by_default: boolean;
  requires_elevation: boolean;
  use_recycle_bin: boolean;
  git_dirty?: boolean | null;
}

export interface ActionExecutionResult {
  action_summary: string;
  target: string;
  success: boolean;
  bytes_reclaimed: number;
  error?: string | null;
  restore_hint?: string | null;
}

export interface ExecutionReport {
  plan_id: string;
  dry_run: boolean;
  executed_at: string;
  total_bytes_reclaimed: number;
  succeeded: number;
  failed: number;
  blocked: number;
  results: ActionExecutionResult[];
}

export interface DriveInfo {
  root: string;
  label: string;
  file_system: string;
  total_bytes: number;
  available_bytes: number;
  used_bytes: number;
}

export interface DiskTreemapNode {
  name: string;
  path: string;
  size_bytes: number;
  allocated_bytes: number;
  file_count: number;
  is_dir: boolean;
  children: DiskTreemapNode[];
}

export interface CachedTreemapSnapshot {
  root: string;
  scanned_at: string;
  elapsed_ms: number;
  engine: 'ntfs_mft' | 'parallel_fs' | 'quiet_fs' | string;
  cancelled: boolean;
  tree: DiskTreemapNode;
}

export interface DuplicateGroup {
  hash_hex: string;
  file_size_bytes: number;
  wasted_bytes: number;
  paths: string[];
}

export interface FileLockHolder {
  pid: number;
  process_name: string;
  service_short_name?: string | null;
  app_type: string;
  restartable: boolean;
}

export interface WslVhdxInfo {
  distro_hint: string;
  path: string;
  size_bytes: number;
  is_sparse?: boolean | null;
  recommended_commands: string[];
}

export interface StorageSenseItem {
  handler_id: string;
  clsid: string;
  display_name: string;
  description: string;
  estimated_bytes: number;
  requires_elevation: boolean;
}

export interface AuditRecord {
  timestamp: string;
  plan_id: string;
  action: string;
  rule_id?: string | null;
  target: string;
  dry_run: boolean;
  success: boolean;
  bytes_reclaimed: number;
  restore_hint?: string | null;
  error?: string | null;
}

export interface SystemStatusSummary {
  app_name: string;
  version: string;
  author: string;
  mode: string;
  is_elevated: boolean;
  safe_read_only_mode: boolean;
  safe_mode_reason?: string | null;
  memory: MemorySnapshot;
  process_count: number;
  managed_eco_qos_count: number;
  suspended_count: number;
  shadow_process_count: number;
  total_gpu_vram_used_bytes: number;
  etw_active: boolean;
  foreground_pid?: number | null;
}

export interface KuguaGcConfig {
  schema_version: number;
  language: Language;
  ui_mode: UiMode;
  theme: UiTheme;
  glass_mode: GlassMode;
  scan_intensity: ScanIntensity;
  bezier_easing: [number, number, number, number];
  bento_order: string[];
  portable_mode: boolean;
  check_updates_on_startup: boolean;
  auto_install_updates: boolean;
  memory: {
    auto_trim_enabled: boolean;
    mode: MemoryTrimMode;
    high_watermark_percent: number;
    cooldown_seconds: number;
    min_idle_seconds: number;
    min_process_working_set_mb: number;
    protect_foreground_process: boolean;
  };
  governor: {
    auto_eco_qos_enabled: boolean;
    restore_on_exit: boolean;
    throttle_when_on_ac_power: boolean;
    shadow_radar_enabled: boolean;
    shadow_auto_reap_enabled: boolean;
    shadow_min_score_to_flag: number;
    shadow_min_score_to_auto_reap: number;
    shadow_default_grace_seconds: number;
  };
  cleanup: {
    recycle_bin_first: boolean;
    winapp2_path?: string | null;
    project_scan_roots: string[];
    dormant_project_days: number;
    ollama_idle_days: number;
    max_audit_log_bytes: number;
  };
  whitelist: {
    excluded_processes: string[];
    excluded_paths: string[];
    disabled_rule_ids: string[];
  };
}

export interface ScanProgress {
  current_label_zh: string;
  current_label_en: string;
  current_path: string;
  phase: string;
  completed_rules: number;
  total_rules: number;
  files_scanned: number;
  candidates_found: number;
  bytes_found: number;
  cancelled: boolean;
  paused: boolean;
  intensity: ScanIntensity;
}

export interface ReleaseInfo {
  tag_name: string;
  version: string;
  html_url: string;
  published_at: string;
  notes_summary: string;
  is_newer: boolean;
  asset_name?: string | null;
  asset_size_bytes: number;
  package_kind?: 'installer_exe' | 'portable_zip' | null;
  can_auto_install: boolean;
}

export type UpdateStatePayload =
  | { state: 'idle' }
  | { state: 'checking' }
  | { state: 'up_to_date'; current_version: string }
  | { state: 'available'; release: ReleaseInfo }
  | {
      state: 'downloading';
      tag_name: string;
      asset_name: string;
      downloaded_bytes: number;
      total_bytes: number;
      percent: number;
      speed_bps: number;
    }
  | { state: 'verifying'; tag_name: string; asset_name: string }
  | {
      state: 'installing';
      tag_name: string;
      asset_name: string;
      package_kind: 'installer_exe' | 'portable_zip';
    }
  | { state: 'error'; message: string };

export interface BootstrapPayload {
  status: SystemStatusSummary;
  config: KuguaGcConfig;
  drives: DriveInfo[];
  processes: ProcessInfo[];
  shadows: ShadowProcessFinding[];
  audit_logs: AuditRecord[];
  scan_progress: ScanProgress;
  active_scan_kind: 'idle' | 'cleanup' | 'treemap' | 'dedup';
  is_service_ipc: boolean;
  is_elevated: boolean;
  mft_available?: boolean;
  treemap_snapshot?: CachedTreemapSnapshot | null;
  treemap_snapshots?: CachedTreemapSnapshot[];
  update_state: UpdateStatePayload;
}
