import { create } from 'zustand';
import { backend, formatBytes, onBridgeEvent } from '../lib/bridge';
import type {
  AuditRecord,
  CachedTreemapSnapshot,
  CleanupCandidate,
  DiskTreemapNode,
  DriveInfo,
  DuplicateGroup,
  ExecutionReport,
  KuguaGcConfig,
  MemoryTrimMode,
  MemoryTrimReport,
  NavTab,
  ProcessInfo,
  ScanIntensity,
  ScanProgress,
  ShadowProcessFinding,
  StorageSenseItem,
  SystemStatusSummary,
  UpdateStatePayload,
  WslVhdxInfo,
} from '../types/api';

export interface ToastNotice {
  id: number;
  message: string;
  tone: 'info' | 'success' | 'warn';
  needsElevation?: boolean;
}

const HISTORY_LEN = 18;
const GIB = 1024 * 1024 * 1024;

/**
 * Generates an organic initial trailing curve anchored strictly to the real current value
 * so charts open with expressive flow and smoothly accept live 3s ticks thereafter.
 */
function seedOrganicSeries(current: number, amplitudeRatio = 0.08, seedShift = 0): number[] {
  const safe = Math.max(0.05, current);
  const amp = Math.max(0.12, safe * amplitudeRatio);
  const out: number[] = [];
  for (let i = 0; i < HISTORY_LEN - 1; i++) {
    const t = i / (HISTORY_LEN - 1);
    const wave =
      Math.sin((i + seedShift) * 0.72) * 0.58 +
      Math.cos((i + seedShift) * 1.35) * 0.32 -
      (1 - t) * 0.25;
    out.push(Number(Math.max(0.02, safe + wave * amp).toFixed(2)));
  }
  out.push(Number(safe.toFixed(2)));
  return out;
}

function pushPoint(series: number[], next: number): number[] {
  const v = Number(Math.max(0, next).toFixed(2));
  if (series.length === 0) return seedOrganicSeries(v);
  return [...series.slice(-(HISTORY_LEN - 1)), v];
}

function applyDocumentTheme(cfg: KuguaGcConfig) {
  if (typeof document === 'undefined') return;
  document.documentElement.dataset.theme = cfg.theme;
  document.documentElement.dataset.glass = cfg.glass_mode;
  const [x1, y1, x2, y2] = cfg.bezier_easing;
  document.documentElement.style.setProperty('--ease-liquid', `cubic-bezier(${x1}, ${y1}, ${x2}, ${y2})`);
}

interface KuguaState {
  booted: boolean;
  bootError: string | null;
  activeTab: NavTab;
  sidebarCollapsed: boolean;
  toast: ToastNotice | null;

  status: SystemStatusSummary | null;
  config: KuguaGcConfig | null;
  drives: DriveInfo[];
  processes: ProcessInfo[];
  shadows: ShadowProcessFinding[];
  auditLogs: AuditRecord[];
  isServiceIpc: boolean;
  isElevated: boolean;
  mftAvailable: boolean;

  trimHistory: MemoryTrimReport[];
  candidates: CleanupCandidate[];
  wslVhdx: WslVhdxInfo[];
  storageSense: StorageSenseItem[];
  treemap: DiskTreemapNode | null;
  treemapSnapshot: CachedTreemapSnapshot | null;
  treemapSnapshots: CachedTreemapSnapshot[];
  duplicates: DuplicateGroup[];

  activeScanKind: 'idle' | 'cleanup' | 'treemap' | 'dedup';
  scanProgress: ScanProgress | null;
  updateState: UpdateStatePayload;

  ramHistory: number[];
  vramHistory: number[];
  availHistory: number[];
  workingSetHistory: number[];
  standbyHistory: number[];
  modifiedHistory: number[];

  // Lifecycle & UI
  init: () => () => void;
  setActiveTab: (tab: NavTab) => void;
  toggleSidebar: () => void;
  showToast: (message: string, tone?: ToastNotice['tone']) => void;
  clearToast: () => void;

  // Config & Telemetry
  patchConfig: (updater: (prev: KuguaGcConfig) => KuguaGcConfig, silent?: boolean) => Promise<void>;
  saveConfig: (cfg: KuguaGcConfig) => Promise<void>;
  recoverFailClosed: () => Promise<void>;
  refreshTelemetry: () => Promise<void>;
  refreshAuditLogs: () => Promise<void>;

  // Memory & Process Controls
  trimMemory: (mode: MemoryTrimMode, dryRun: boolean) => Promise<MemoryTrimReport | null>;
  trimSingleProcess: (proc: ProcessInfo) => Promise<ExecutionReport | null>;
  setEcoQoS: (enabled: boolean) => Promise<void>;
  restoreAllProcesses: () => Promise<void>;
  freezeProcess: (proc: ProcessInfo) => Promise<void>;
  thawProcess: (proc: ProcessInfo) => Promise<void>;
  reapShadows: (findings: ShadowProcessFinding[]) => Promise<ExecutionReport | null>;

  // Cleanup & Disk Controls
  startCleanupScan: (intensity?: ScanIntensity) => Promise<void>;
  executeCleanup: (
    candidates: CleanupCandidate[],
    dryRun: boolean,
    permanentOverride?: boolean,
  ) => Promise<ExecutionReport | null>;
  runStorageSense: (item: StorageSenseItem) => Promise<void>;
  startTreemapScan: (root: string, intensity?: ScanIntensity) => Promise<void>;
  selectCachedTreemap: (snapshot: CachedTreemapSnapshot) => void;
  startDuplicateScan: (root: string, minBytes: number, intensity?: ScanIntensity) => Promise<void>;
  recyclePaths: (paths: string[], ruleId: string) => Promise<ExecutionReport | null>;
  scanControl: (
    action: 'pause' | 'resume' | 'cancel' | 'set_intensity',
    intensity?: ScanIntensity,
  ) => Promise<void>;
  pickFolder: (title?: string) => Promise<string | null>;

  // Updates & Window
  checkUpdates: (manual?: boolean) => Promise<void>;
  downloadAndInstallUpdate: () => Promise<void>;
  cancelUpdateDownload: () => Promise<void>;
  openReleaseUrl: (url: string) => Promise<void>;
  relaunchElevated: () => Promise<void>;
  windowAction: (
    action:
      | 'drag'
      | 'minimize'
      | 'toggle_maximize'
      | 'close_to_tray'
      | 'exit_and_restore'
      | 'theme_dark'
      | 'theme_light',
  ) => Promise<void>;
}

let toastTimer: number | null = null;

export const useKuguaStore = create<KuguaState>((set, get) => ({
  booted: false,
  bootError: null,
  activeTab: 'dashboard',
  sidebarCollapsed: false,
  toast: null,

  status: null,
  config: null,
  drives: [],
  processes: [],
  shadows: [],
  auditLogs: [],
  isServiceIpc: false,
  isElevated: false,
  mftAvailable: false,

  trimHistory: [],
  candidates: [],
  wslVhdx: [],
  storageSense: [],
  treemap: null,
  treemapSnapshot: null,
  treemapSnapshots: [],
  duplicates: [],

  activeScanKind: 'idle',
  scanProgress: null,
  updateState: { state: 'idle' },

  ramHistory: [],
  vramHistory: [],
  availHistory: [],
  workingSetHistory: [],
  standbyHistory: [],
  modifiedHistory: [],

  setActiveTab: (tab) => set({ activeTab: tab }),
  toggleSidebar: () => set((s) => ({ sidebarCollapsed: !s.sidebarCollapsed })),
  selectCachedTreemap: (snapshot) =>
    set({
      treemap: snapshot.tree,
      treemapSnapshot: snapshot,
    }),

  showToast: (message, tone = 'info') => {
    if (toastTimer !== null) window.clearTimeout(toastTimer);
    const id = Date.now();
    const needsElevation = message.includes('ELEVATION_REQUIRED');
    const isZh = get().config?.language !== 'en_us';
    const cleanMsg = needsElevation
      ? isZh
        ? '该系统级治理策略修改需要管理员权限，请点击右侧以管理员重启。'
        : 'This system governance action requires Administrator elevation.'
      : message.replace(/^Error:\s*/i, '');
    set({ toast: { id, message: cleanMsg, tone, needsElevation } });
    toastTimer = window.setTimeout(() => {
      set((s) => (s.toast?.id === id ? { toast: null } : s));
    }, needsElevation ? 6500 : 3800);
  },

  clearToast: () => set({ toast: null }),

  init: () => {
    let alive = true;

    const loadBootstrap = async () => {
      try {
        const boot = await backend.getBootstrap();
        if (!alive) return;
        applyDocumentTheme(boot.config);
        void backend.windowAction(boot.config.theme === 'dark' ? 'theme_dark' : 'theme_light').catch(() => {});

        const usedGib = boot.status.memory.used_physical_bytes / GIB;
        const availGib = boot.status.memory.available_physical_bytes / GIB;
        const vramGib = Math.max(0.25, boot.status.total_gpu_vram_used_bytes / GIB);
        const activeWsGib = usedGib * 0.62;
        const standbyGib = Math.max(0.4, usedGib * 0.30);
        const modifiedGib = Math.max(0.15, usedGib * 0.08);
        const initialSnap = boot.treemap_snapshot ?? null;

        set({
          booted: true,
          bootError: null,
          status: boot.status,
          config: boot.config,
          drives: boot.drives,
          processes: boot.processes,
          shadows: boot.shadows,
          auditLogs: boot.audit_logs,
          activeScanKind: boot.active_scan_kind,
          scanProgress: boot.scan_progress,
          isServiceIpc: boot.is_service_ipc,
          isElevated: boot.is_elevated,
          mftAvailable: Boolean(boot.mft_available ?? boot.is_elevated),
          treemap: initialSnap ? initialSnap.tree : null,
          treemapSnapshot: initialSnap,
          treemapSnapshots: boot.treemap_snapshots ?? (initialSnap ? [initialSnap] : []),
          updateState: boot.update_state,
          ramHistory: seedOrganicSeries(usedGib, 0.09, 1.2),
          vramHistory: seedOrganicSeries(vramGib, 0.14, 2.5),
          availHistory: seedOrganicSeries(availGib, 0.08, 4.1),
          workingSetHistory: seedOrganicSeries(activeWsGib, 0.08, 0.6),
          standbyHistory: seedOrganicSeries(standbyGib, 0.14, 3.2),
          modifiedHistory: seedOrganicSeries(modifiedGib, 0.24, 5.4),
        });
      } catch (err) {
        if (!alive) return;
        set({
          booted: true,
          bootError: err instanceof Error ? err.message : String(err),
        });
      }
    };

    void loadBootstrap();

    const offProgress = onBridgeEvent('scan_progress', ({ kind, progress }) => {
      set({ activeScanKind: kind, scanProgress: progress });
    });

    const offCleanup = onBridgeEvent('cleanup_scanned', (payload) => {
      const isZh = get().config?.language !== 'en_us';
      set({
        candidates: payload.candidates,
        wslVhdx: payload.wsl_vhdx,
        storageSense: payload.storage_sense,
        activeScanKind: 'idle',
      });
      get().showToast(
        payload.cancelled
          ? isZh
            ? '已停止扫描，已保留已发现的可清理项'
            : 'Scan stopped; discovered items retained'
          : isZh
            ? `扫描完成：共发现 ${payload.candidates.length} 类可安全清理项`
            : `Scan complete: ${payload.candidates.length} safe cleanup targets found`,
        payload.cancelled ? 'warn' : 'success',
      );
    });

    const offTreemap = onBridgeEvent('treemap_scanned', (payload) => {
      const isZh = get().config?.language !== 'en_us';
      const snap = payload.snapshot ?? null;
      set((s) => ({
        treemap: payload.tree,
        treemapSnapshot: snap ?? s.treemapSnapshot,
        treemapSnapshots: payload.snapshots ?? s.treemapSnapshots,
        activeScanKind: 'idle',
      }));
      const timing =
        snap && snap.elapsed_ms >= 0
          ? snap.elapsed_ms < 1000
            ? `${Math.max(1, Math.round(snap.elapsed_ms))}ms`
            : `${(snap.elapsed_ms / 1000).toFixed(1)}s`
          : '';
      const engineLabel =
        snap?.engine === 'ntfs_mft'
          ? 'NTFS $MFT'
          : snap?.engine === 'parallel_fs'
            ? isZh
              ? '多线程并行'
              : 'Parallel'
            : isZh
              ? '低扰静音'
              : 'Quiet';
      get().showToast(
        payload.cancelled
          ? isZh
            ? '磁盘分析已停止（已展示并缓存已扫描结果）'
            : 'Disk analysis stopped (partial result ready)'
          : isZh
            ? `磁盘分析完成：${payload.tree.name}${timing ? `（${engineLabel} · ${timing}，已自动缓存）` : ''}`
            : `Disk analysis complete: ${payload.tree.name}${timing ? ` (${engineLabel} · ${timing}, cached)` : ''}`,
        payload.cancelled ? 'warn' : 'success',
      );
    });

    const offTreemapCache = onBridgeEvent('treemap_cache_updated', ({ snapshots }) => {
      set((s) => {
        const curRoot = s.treemapSnapshot?.root.toLowerCase();
        const refreshed = curRoot
          ? snapshots.find((item) => item.root.toLowerCase() === curRoot) ?? null
          : null;
        return {
          treemapSnapshots: snapshots,
          treemapSnapshot: refreshed ?? s.treemapSnapshot,
          treemap: refreshed ? refreshed.tree : s.treemap,
        };
      });
    });

    const offDupes = onBridgeEvent('duplicates_found', (payload) => {
      const isZh = get().config?.language !== 'en_us';
      set({ duplicates: payload.groups, activeScanKind: 'idle' });
      get().showToast(
        isZh
          ? `BLAKE3 去重扫描完成：发现 ${payload.groups.length} 组重复文件`
          : `BLAKE3 deduplication finished: ${payload.groups.length} groups`,
        'success',
      );
    });

    const offUpdate = onBridgeEvent('update_state', (payload) => {
      set({ updateState: payload });
    });

    const offNavigate = onBridgeEvent('navigate', ({ tab }) => {
      set({ activeTab: tab as NavTab });
    });

    const timer = window.setInterval(() => {
      if (!alive || !get().booted || get().bootError) return;
      void get().refreshTelemetry();
    }, 3200);

    return () => {
      alive = false;
      offProgress();
      offCleanup();
      offTreemap();
      offTreemapCache();
      offDupes();
      offUpdate();
      offNavigate();
      window.clearInterval(timer);
    };
  },

  refreshTelemetry: async () => {
    try {
      const data = await backend.refreshTelemetry();
      const usedGib = data.status.memory.used_physical_bytes / GIB;
      const availGib = data.status.memory.available_physical_bytes / GIB;
      const vramGib = Math.max(0.25, data.status.total_gpu_vram_used_bytes / GIB);
      set((s) => ({
        status: data.status,
        processes: data.processes,
        shadows: data.shadows,
        drives: data.drives,
        ramHistory: pushPoint(s.ramHistory, usedGib),
        vramHistory: pushPoint(s.vramHistory, vramGib),
        availHistory: pushPoint(s.availHistory, availGib),
        workingSetHistory: pushPoint(s.workingSetHistory, usedGib * 0.62),
        standbyHistory: pushPoint(s.standbyHistory, Math.max(0.3, usedGib * 0.3)),
        modifiedHistory: pushPoint(s.modifiedHistory, Math.max(0.12, usedGib * 0.08)),
      }));
    } catch {
      // keep existing live telemetry on transient disconnect
    }
  },

  refreshAuditLogs: async () => {
    try {
      const logs = await backend.getAuditLogs(160);
      set({ auditLogs: logs });
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  patchConfig: async (updater, silent = false) => {
    const prev = get().config;
    if (!prev) return;
    const next = updater(prev);
    applyDocumentTheme(next);
    if (next.theme !== prev.theme) {
      void backend.windowAction(next.theme === 'dark' ? 'theme_dark' : 'theme_light').catch(() => {});
    }
    set({ config: next });
    try {
      const saved = await backend.updateConfig(next);
      applyDocumentTheme(saved);
      set({ config: saved });
      if (!silent) {
        get().showToast(saved.language === 'en_us' ? 'Settings updated' : '设置已即时生效', 'success');
      }
    } catch (err) {
      set({ config: prev });
      applyDocumentTheme(prev);
      get().showToast(String(err), 'warn');
    }
  },

  saveConfig: async (cfg) => {
    applyDocumentTheme(cfg);
    void backend.windowAction(cfg.theme === 'dark' ? 'theme_dark' : 'theme_light').catch(() => {});
    try {
      const saved = await backend.updateConfig(cfg);
      applyDocumentTheme(saved);
      set({ config: saved });
      get().showToast(saved.language === 'en_us' ? 'All settings saved' : '全部设置已安全保存', 'success');
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  recoverFailClosed: async () => {
    const cfg = get().config;
    if (!cfg) return;
    try {
      const saved = await backend.recoverFailClosed(cfg);
      set({ config: saved });
      await get().refreshTelemetry();
      get().showToast(
        saved.language === 'en_us' ? 'Fail-closed configuration recovered' : '配置已重建并解除安全只读模式',
        'success',
      );
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  trimMemory: async (mode, dryRun) => {
    const isZh = get().config?.language !== 'en_us';
    try {
      const report = await backend.trimMemory(mode, dryRun);
      set((s) => ({
        trimHistory: dryRun ? s.trimHistory : [report, ...s.trimHistory].slice(0, 12),
      }));
      await get().refreshTelemetry();
      await get().refreshAuditLogs();
      get().showToast(
        dryRun
          ? isZh
            ? `预演完成：可修剪 ${report.trimmed_processes} 个后台进程，预计释放 ${formatBytes(report.reclaimed_bytes)}`
            : `Dry-run: ${report.trimmed_processes} processes, ~${formatBytes(report.reclaimed_bytes)}`
          : isZh
            ? `内存释放完成：已回收 ${formatBytes(report.reclaimed_bytes)}（修剪 ${report.trimmed_processes} 个进程）`
            : `Reclaimed ${formatBytes(report.reclaimed_bytes)} across ${report.trimmed_processes} processes`,
        'success',
      );
      return report;
    } catch (err) {
      get().showToast(String(err), 'warn');
      return null;
    }
  },

  trimSingleProcess: async (proc) => {
    const isZh = get().config?.language !== 'en_us';
    const trimmedPath = proc.image_path.trim();
    const normalizedPath = trimmedPath
      ? trimmedPath.replace(/\//g, '\\').toLowerCase()
      : proc.name.trim().toLowerCase();
    try {
      const report = await backend.trimSingleProcess(
        {
          pid: proc.pid,
          creation_time_100ns: proc.creation_time_100ns,
          normalized_image_path: normalizedPath,
        },
        proc.name,
      );
      await get().refreshTelemetry();
      await get().refreshAuditLogs();
      if (report.succeeded === 0 && (report.blocked > 0 || report.failed > 0)) {
        const reason =
          report.results.find((r) => !r.success && r.error)?.error ??
          (isZh ? '进程受系统保护、权限不足或已退出' : 'Process protected, access denied, or exited');
        get().showToast(
          isZh ? `无法瘦身 ${proc.name}：${reason}` : `Could not trim ${proc.name}: ${reason}`,
          'warn',
        );
      } else if (report.total_bytes_reclaimed > 0) {
        get().showToast(
          isZh
            ? `已定向瘦身 ${proc.name}，回收 ${formatBytes(report.total_bytes_reclaimed)}`
            : `Trimmed ${proc.name}, reclaimed ${formatBytes(report.total_bytes_reclaimed)}`,
          'success',
        );
      } else {
        get().showToast(
          isZh
            ? `已对 ${proc.name} 执行工作集瘦身（当前无可换出冗余页）`
            : `Trimmed ${proc.name} (no extra trimmable pages)`,
          'info',
        );
      }
      return report;
    } catch (err) {
      get().showToast(String(err), 'warn');
      return null;
    }
  },

  setEcoQoS: async (enabled) => {
    const isZh = get().config?.language !== 'en_us';
    try {
      await backend.setEcoQoSEnabled(enabled);
      await get().patchConfig(
        (c) => ({ ...c, governor: { ...c.governor, auto_eco_qos_enabled: enabled } }),
        true,
      );
      await get().refreshTelemetry();
      get().showToast(
        enabled
          ? isZh
            ? '智能能效 EcoQoS 已开启'
            : 'Smart EcoQoS enabled'
          : isZh
            ? '已关闭智能能效并恢复后台优先级'
            : 'EcoQoS disabled & priorities restored',
        'success',
      );
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  restoreAllProcesses: async () => {
    const isZh = get().config?.language !== 'en_us';
    try {
      const res = await backend.restoreAllProcesses();
      await get().refreshTelemetry();
      await get().refreshAuditLogs();
      get().showToast(
        isZh ? `已恢复 ${res.restored} 个进程优先级与运行状态` : `Restored ${res.restored} processes`,
        'success',
      );
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  freezeProcess: async (proc) => {
    const isZh = get().config?.language !== 'en_us';
    const trimmedPath = proc.image_path.trim();
    const normalizedPath = trimmedPath
      ? trimmedPath.replace(/\//g, '\\').toLowerCase()
      : proc.name.trim().toLowerCase();
    try {
      await backend.freezeProcess(
        {
          pid: proc.pid,
          creation_time_100ns: proc.creation_time_100ns,
          normalized_image_path: normalizedPath,
        },
        proc.name,
        true,
      );
      await get().refreshTelemetry();
      await get().refreshAuditLogs();
      get().showToast(isZh ? `已冰冻挂起 ${proc.name}` : `Frozen ${proc.name}`, 'success');
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  thawProcess: async (proc) => {
    const isZh = get().config?.language !== 'en_us';
    const trimmedPath = proc.image_path.trim();
    const normalizedPath = trimmedPath
      ? trimmedPath.replace(/\//g, '\\').toLowerCase()
      : proc.name.trim().toLowerCase();
    try {
      await backend.thawProcess(
        {
          pid: proc.pid,
          creation_time_100ns: proc.creation_time_100ns,
          normalized_image_path: normalizedPath,
        },
        proc.name,
      );
      await get().refreshTelemetry();
      await get().refreshAuditLogs();
      get().showToast(isZh ? `已解冻唤醒 ${proc.name}` : `Thawed ${proc.name}`, 'success');
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  reapShadows: async (findings) => {
    const isZh = get().config?.language !== 'en_us';
    try {
      const report = await backend.reapShadowProcesses(findings);
      await get().refreshTelemetry();
      await get().refreshAuditLogs();
      if (report.succeeded === 0 && (report.blocked > 0 || report.failed > 0)) {
        const reason =
          report.results.find((r) => !r.success && r.error)?.error ??
          (isZh ? '目标进程已退出或权限不足' : 'Target process exited or access denied');
        get().showToast(
          isZh ? `未能收割孤儿进程：${reason}` : `Could not reap shadow processes: ${reason}`,
          'warn',
        );
      } else {
        get().showToast(
          isZh
            ? `安全收割完成：终止 ${report.succeeded} 个孤儿进程，释放 ${formatBytes(report.total_bytes_reclaimed)}`
            : `Reaped ${report.succeeded} shadow processes (${formatBytes(report.total_bytes_reclaimed)})`,
          report.failed > 0 || report.blocked > 0 ? 'warn' : 'success',
        );
      }
      return report;
    } catch (err) {
      get().showToast(String(err), 'warn');
      return null;
    }
  },

  startCleanupScan: async (intensity) => {
    const mode = intensity ?? get().config?.scan_intensity ?? 'balanced';
    set({ activeScanKind: 'cleanup' });
    try {
      await backend.startCleanupScan(mode);
    } catch (err) {
      set({ activeScanKind: 'idle' });
      get().showToast(String(err), 'warn');
    }
  },

  executeCleanup: async (items, dryRun, permanentOverride = false) => {
    const isZh = get().config?.language !== 'en_us';
    try {
      const report = await backend.executeCleanup(items, dryRun, permanentOverride);
      const anyCleaned = report.succeeded > 0 || report.total_bytes_reclaimed > 0;
      if (!dryRun && anyCleaned) {
        const cleanedIds = new Set(items.map((i) => i.id));
        set((s) => ({ candidates: s.candidates.filter((c) => !cleanedIds.has(c.id)) }));
      }
      await get().refreshTelemetry();
      await get().refreshAuditLogs();

      if (dryRun) {
        get().showToast(
          isZh
            ? `预演清单：${items.length} 项预计可释放 ${formatBytes(report.total_bytes_reclaimed)}`
            : `Preview: ${items.length} targets, ~${formatBytes(report.total_bytes_reclaimed)}`,
          'info',
        );
      } else if (!anyCleaned && (report.failed > 0 || report.blocked > 0)) {
        const firstErr = report.results.find((r) => !r.success && r.error)?.error ?? '';
        get().showToast(
          isZh
            ? `清理未完成：${report.failed} 项被占用或无权限${firstErr ? `（${firstErr.slice(0, 80)}）` : ''}`
            : `Cleanup incomplete: ${report.failed} locked/failed`,
          'warn',
        );
      } else if (report.failed > 0) {
        get().showToast(
          isZh
            ? `已清理 ${report.succeeded} 项，释放 ${formatBytes(report.total_bytes_reclaimed)}（${report.failed} 项正被系统占用已跳过）`
            : `Cleaned ${report.succeeded} items (${formatBytes(report.total_bytes_reclaimed)}); skipped ${report.failed} in-use`,
          'success',
        );
      } else {
        get().showToast(
          isZh
            ? `安全清理完成：成功 ${report.succeeded} 项，释放 ${formatBytes(report.total_bytes_reclaimed)}`
            : `Cleaned ${report.succeeded} items (${formatBytes(report.total_bytes_reclaimed)})`,
          'success',
        );
      }
      return report;
    } catch (err) {
      get().showToast(String(err), 'warn');
      return null;
    }
  },

  runStorageSense: async (item) => {
    const isZh = get().config?.language !== 'en_us';
    try {
      const report = await backend.runStorageSense(item.handler_id, item.display_name);
      await get().refreshAuditLogs();
      get().showToast(
        isZh
          ? `Storage Sense (${item.display_name}) 完成：释放 ${formatBytes(report.total_bytes_reclaimed)}`
          : `Storage Sense (${item.display_name}): reclaimed ${formatBytes(report.total_bytes_reclaimed)}`,
        'success',
      );
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  startTreemapScan: async (root, intensity) => {
    const mode = intensity ?? get().config?.scan_intensity ?? 'balanced';
    set({ activeScanKind: 'treemap' });
    try {
      await backend.startTreemapScan(root, mode);
    } catch (err) {
      set({ activeScanKind: 'idle' });
      get().showToast(String(err), 'warn');
    }
  },

  startDuplicateScan: async (root, minBytes, intensity) => {
    const mode = intensity ?? get().config?.scan_intensity ?? 'balanced';
    set({ activeScanKind: 'dedup' });
    try {
      await backend.startDuplicateScan(root, minBytes, mode);
    } catch (err) {
      set({ activeScanKind: 'idle' });
      get().showToast(String(err), 'warn');
    }
  },

  recyclePaths: async (paths, ruleId) => {
    const isZh = get().config?.language !== 'en_us';
    try {
      const report = await backend.recyclePaths(paths, ruleId);
      await get().refreshAuditLogs();
      get().showToast(
        isZh
          ? `已移入回收站 ${report.succeeded} 项（释放 ${formatBytes(report.total_bytes_reclaimed)}）`
          : `Moved ${report.succeeded} item(s) to Recycle Bin`,
        report.blocked > 0 ? 'warn' : 'success',
      );
      return report;
    } catch (err) {
      get().showToast(String(err), 'warn');
      return null;
    }
  },

  scanControl: async (action, intensity) => {
    try {
      await backend.scanControl(action, intensity);
      if (action === 'set_intensity' && intensity) {
        await get().patchConfig((c) => ({ ...c, scan_intensity: intensity }), true);
      }
      if (action === 'cancel') {
        set({ activeScanKind: 'idle' });
      }
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  pickFolder: async (title) => {
    try {
      const res = await backend.pickFolder(title);
      return res.path;
    } catch (err) {
      get().showToast(String(err), 'warn');
      return null;
    }
  },

  checkUpdates: async (manual = true) => {
    try {
      set({ updateState: { state: 'checking' } });
      await backend.checkUpdates(manual);
    } catch (err) {
      set({ updateState: { state: 'error', message: String(err) } });
    }
  },

  downloadAndInstallUpdate: async () => {
    try {
      await backend.downloadAndInstallUpdate();
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  cancelUpdateDownload: async () => {
    try {
      await backend.cancelUpdateDownload();
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  openReleaseUrl: async (url) => {
    try {
      await backend.openReleaseUrl(url);
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  relaunchElevated: async () => {
    try {
      await backend.relaunchElevated();
    } catch (err) {
      get().showToast(String(err), 'warn');
    }
  },

  windowAction: async (action) => {
    try {
      await backend.windowAction(action);
    } catch {
      // ignore in HTTP preview mode
    }
  },
}));
