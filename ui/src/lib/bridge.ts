import type {
  AuditRecord,
  BootstrapPayload,
  CachedTreemapSnapshot,
  CleanupCandidate,
  DiskTreemapNode,
  DriveInfo,
  DuplicateGroup,
  ExecutionReport,
  FileLockHolder,
  MemoryTrimMode,
  MemoryTrimReport,
  ProcessIdentity,
  ProcessInfo,
  ScanIntensity,
  ScanProgress,
  ShadowProcessFinding,
  StorageSenseItem,
  SystemStatusSummary,
  UpdateStatePayload,
  KuguaGcConfig,
  WslVhdxInfo,
} from '../types/api';

declare global {
  interface Window {
    ipc?: {
      postMessage: (msg: string) => void;
    };
    __kuguaReply?: (msg: { id: number; ok: boolean; data?: unknown; error?: string }) => void;
    __kuguaEvent?: (msg: { event: string; payload: unknown }) => void;
  }
}

export type BridgeEventMap = {
  scan_progress: { kind: 'cleanup' | 'treemap' | 'dedup'; progress: ScanProgress };
  cleanup_scanned: {
    candidates: CleanupCandidate[];
    wsl_vhdx: WslVhdxInfo[];
    storage_sense: StorageSenseItem[];
    cancelled: boolean;
  };
  treemap_scanned: {
    tree: DiskTreemapNode;
    cancelled: boolean;
    snapshot?: CachedTreemapSnapshot;
    snapshots?: CachedTreemapSnapshot[];
  };
  treemap_cache_updated: {
    snapshots: CachedTreemapSnapshot[];
  };
  duplicates_found: { groups: DuplicateGroup[]; cancelled: boolean };
  update_state: UpdateStatePayload;
  navigate: { tab: string };
};

type Listener<K extends keyof BridgeEventMap> = (payload: BridgeEventMap[K]) => void;

const pending = new Map<
  number,
  { resolve: (v: unknown) => void; reject: (e: Error) => void; timer: number }
>();
const listeners = new Map<string, Set<(payload: unknown) => void>>();
let nextRpcId = 1;

export function isWebViewIpc(): boolean {
  return typeof window !== 'undefined' && typeof window.ipc?.postMessage === 'function';
}

function emitEvent(event: string, payload: unknown) {
  const set = listeners.get(event);
  if (!set) return;
  for (const fn of set) {
    try {
      fn(payload);
    } catch (err) {
      console.error('[KuguaGC bridge listener error]', err);
    }
  }
}

if (typeof window !== 'undefined') {
  window.__kuguaReply = (msg) => {
    const entry = pending.get(msg.id);
    if (!entry) return;
    window.clearTimeout(entry.timer);
    pending.delete(msg.id);
    if (msg.ok) {
      entry.resolve(msg.data);
    } else {
      entry.reject(new Error(msg.error || 'RPC failed'));
    }
  };

  window.__kuguaEvent = (msg) => {
    emitEvent(msg.event, msg.payload);
  };
}

let pollTimer: number | null = null;
function ensureHttpEventPolling() {
  if (isWebViewIpc() || pollTimer !== null || typeof window === 'undefined') return;
  pollTimer = window.setInterval(async () => {
    try {
      const resp = await fetch('/api/events', { cache: 'no-store' });
      if (!resp.ok) return;
      const items = (await resp.json()) as Array<{ event: string; payload: unknown }>;
      for (const it of items) {
        emitEvent(it.event, it.payload);
      }
    } catch {
      // ignore transient disconnects during preview shutdown
    }
  }, 220);
}

export function onBridgeEvent<K extends keyof BridgeEventMap>(
  event: K,
  fn: Listener<K>,
): () => void {
  ensureHttpEventPolling();
  let set = listeners.get(event);
  if (!set) {
    set = new Set();
    listeners.set(event, set);
  }
  const wrapped = fn as (payload: unknown) => void;
  set.add(wrapped);
  return () => {
    set?.delete(wrapped);
  };
}

export async function rpc<T>(
  method: string,
  params: Record<string, unknown> = {},
  timeoutMs = 120_000,
): Promise<T> {
  const id = nextRpcId++;
  if (isWebViewIpc()) {
    return new Promise<T>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        pending.delete(id);
        reject(new Error(`IPC timeout waiting for ${method}`));
      }, timeoutMs);
      pending.set(id, {
        resolve: (v) => resolve(v as T),
        reject,
        timer,
      });
      window.ipc!.postMessage(JSON.stringify({ id, method, params }));
    });
  }

  ensureHttpEventPolling();
  const resp = await fetch('/api/rpc', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ id, method, params }),
  });
  const body = (await resp.json()) as { ok: boolean; data?: T; error?: string };
  if (!body.ok) {
    throw new Error(body.error || `HTTP RPC ${method} failed`);
  }
  return body.data as T;
}

export const backend = {
  getBootstrap: () => rpc<BootstrapPayload>('get_bootstrap'),
  refreshTelemetry: () =>
    rpc<{
      status: SystemStatusSummary;
      processes: ProcessInfo[];
      shadows: ShadowProcessFinding[];
      drives: DriveInfo[];
    }>('refresh_telemetry'),
  getAuditLogs: (limit = 120) => rpc<AuditRecord[]>('get_audit_logs', { limit }),
  updateConfig: (config: KuguaGcConfig) => rpc<KuguaGcConfig>('update_config', { config }),
  recoverFailClosed: (config: KuguaGcConfig) =>
    rpc<KuguaGcConfig>('recover_fail_closed', { config }),
  trimMemory: (mode: MemoryTrimMode, dry_run: boolean) =>
    rpc<MemoryTrimReport>('trim_memory', { mode, dry_run }),
  trimSingleProcess: (identity: ProcessIdentity, process_name: string) =>
    rpc<ExecutionReport>('trim_single_process', { identity, process_name }),
  setEcoQoSEnabled: (enabled: boolean) => rpc<{ message: string }>('set_eco_qos_enabled', { enabled }),
  restoreAllProcesses: () => rpc<{ restored: number }>('restore_all_processes'),
  freezeProcess: (identity: ProcessIdentity, process_name: string, trim_after_suspend = true) =>
    rpc<{ message: string }>('freeze_process', { identity, process_name, trim_after_suspend }),
  thawProcess: (identity: ProcessIdentity, process_name: string) =>
    rpc<{ message: string }>('thaw_process', { identity, process_name }),
  reapShadowProcesses: (findings: ShadowProcessFinding[]) =>
    rpc<ExecutionReport>('reap_shadow_processes', { findings }),
  startCleanupScan: (intensity: ScanIntensity) =>
    rpc<{ started: boolean }>('start_cleanup_scan', { intensity }),
  executeCleanup: (
    candidates: CleanupCandidate[],
    dry_run: boolean,
    permanent_override = false,
  ) => rpc<ExecutionReport>('execute_cleanup', { candidates, dry_run, permanent_override }, 600_000),
  runStorageSense: (handler_id: string, display_name: string) =>
    rpc<ExecutionReport>('run_storage_sense', { handler_id, display_name }),
  startTreemapScan: (root: string, intensity: ScanIntensity) =>
    rpc<{ started: boolean }>('start_treemap_scan', { root, intensity }),
  startDuplicateScan: (root: string, min_bytes: number, intensity: ScanIntensity) =>
    rpc<{ started: boolean }>('start_duplicate_scan', { root, min_bytes, intensity }),
  recyclePaths: (paths: string[], rule_id: string) =>
    rpc<ExecutionReport>('recycle_paths', { paths, rule_id }),
  findFileLocks: (path: string) => rpc<FileLockHolder[]>('find_file_locks', { path }),
  vacuumSqlite: (path: string) => rpc<ExecutionReport>('vacuum_sqlite', { path }),
  scanControl: (
    action: 'pause' | 'resume' | 'cancel' | 'set_intensity',
    intensity?: ScanIntensity,
  ) => rpc<{ ok: boolean }>('scan_control', { action, intensity }),
  pickFolder: (title?: string) => rpc<{ path: string | null }>('pick_folder', { title }),
  checkUpdates: (manual = true) => rpc<{ started: boolean }>('check_updates', { manual }),
  downloadAndInstallUpdate: () => rpc<{ started: boolean }>('download_and_install_update'),
  cancelUpdateDownload: () => rpc<{ ok: boolean }>('cancel_update_download'),
  openReleaseUrl: (url: string) => rpc<{ ok: boolean }>('open_release_url', { url }),
  relaunchElevated: () => rpc<{ ok: boolean }>('relaunch_elevated'),
  windowAction: (
    action:
      | 'drag'
      | 'minimize'
      | 'toggle_maximize'
      | 'close_to_tray'
      | 'exit_and_restore'
      | 'theme_dark'
      | 'theme_light',
  ) => rpc<{ ok: boolean }>('window_action', { action }),
};

export function formatBytes(bytes: number): string {
  const KIB = 1024;
  const MIB = KIB * 1024;
  const GIB = MIB * 1024;
  const TIB = GIB * 1024;
  if (bytes >= TIB) return `${(bytes / TIB).toFixed(2)} TiB`;
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(2)} GiB`;
  if (bytes >= MIB) return `${(bytes / MIB).toFixed(1)} MiB`;
  if (bytes >= KIB) return `${(bytes / KIB).toFixed(1)} KiB`;
  return `${Math.max(0, Math.round(bytes))} B`;
}
