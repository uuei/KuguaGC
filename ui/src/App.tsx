import { useCallback, useEffect, useRef, useState } from 'react';
import { AnimatePresence, MotionConfig, motion } from 'motion/react';
import {
  AlertTriangle,
  Cpu,
  FileClock,
  HardDrive,
  Layers,
  LayoutDashboard,
  Minus,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Radar,
  RefreshCw,
  Settings,
  Sparkles,
  Square,
  Sun,
  X,
} from 'lucide-react';
import { LiquidGlassBackdrop, fireClickSpark } from './components/LiquidGlassDefs';
import { SplitTitle } from './components/MotionPrimitives';
import { backend, formatBytes, isWebViewIpc, onBridgeEvent } from './lib/bridge';
import { getStrings } from './lib/i18n';
import { AuditPage } from './pages/AuditPage';
import { CleanerPage } from './pages/CleanerPage';
import { DashboardPage } from './pages/DashboardPage';
import { DiskMapPage } from './pages/DiskMapPage';
import { MemoryPage } from './pages/MemoryPage';
import { ProcessesPage } from './pages/ProcessesPage';
import { SettingsPage } from './pages/SettingsPage';
import { ShadowRadarPage } from './pages/ShadowRadarPage';
import type {
  AuditRecord,
  CleanupCandidate,
  DiskTreemapNode,
  DriveInfo,
  DuplicateGroup,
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
  KuguaGcConfig,
  WslVhdxInfo,
} from './types/api';

const GIB = 1024 ** 3;

const EMPTY_PROGRESS: ScanProgress = {
  current_label_zh: '',
  current_label_en: '',
  current_path: '',
  phase: 'idle',
  completed_rules: 0,
  total_rules: 0,
  files_scanned: 0,
  candidates_found: 0,
  bytes_found: 0,
  cancelled: false,
  paused: false,
  intensity: 'quiet',
};

const NAV_ITEMS: Array<{ id: NavTab; icon: typeof LayoutDashboard }> = [
  { id: 'dashboard', icon: LayoutDashboard },
  { id: 'memory', icon: Cpu },
  { id: 'processes', icon: Layers },
  { id: 'shadow', icon: Radar },
  { id: 'cleaner', icon: Sparkles },
  { id: 'diskmap', icon: HardDrive },
  { id: 'audit', icon: FileClock },
  { id: 'settings', icon: Settings },
];

export default function App() {
  const [status, setStatus] = useState<SystemStatusSummary | null>(null);
  const [config, setConfig] = useState<KuguaGcConfig | null>(null);
  const [drives, setDrives] = useState<DriveInfo[]>([]);
  const [processes, setProcesses] = useState<ProcessInfo[]>([]);
  const [shadows, setShadows] = useState<ShadowProcessFinding[]>([]);
  const [auditLogs, setAuditLogs] = useState<AuditRecord[]>([]);
  const [trimHistory, setTrimHistory] = useState<MemoryTrimReport[]>([]);

  const [candidates, setCandidates] = useState<CleanupCandidate[]>([]);
  const [wslVhdx, setWslVhdx] = useState<WslVhdxInfo[]>([]);
  const [storageSense, setStorageSense] = useState<StorageSenseItem[]>([]);
  const [treemap, setTreemap] = useState<DiskTreemapNode | null>(null);
  const [duplicates, setDuplicates] = useState<DuplicateGroup[]>([]);

  const [activeScanKind, setActiveScanKind] = useState<'idle' | 'cleanup' | 'treemap' | 'dedup'>('idle');
  const [scanProgress, setScanProgress] = useState<ScanProgress>(EMPTY_PROGRESS);
  const [updateState, setUpdateState] = useState<UpdateStatePayload>({ state: 'idle' });

  const [ramHistory, setRamHistory] = useState<number[]>([]);
  const [vramHistory, setVramHistory] = useState<number[]>([]);
  const [availHistory, setAvailHistory] = useState<number[]>([]);

  const [activeTab, setActiveTab] = useState<NavTab>('dashboard');
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [toast, setToast] = useState<{ id: number; text: string } | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);

  const toastTimerRef = useRef<number | null>(null);

  const notify = useCallback((text: string) => {
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    setToast({ id: Date.now(), text });
    toastTimerRef.current = window.setTimeout(() => setToast(null), 3200);
  }, []);

  const pushTelemetryPoint = useCallback((st: SystemStatusSummary) => {
    const usedGib = Number((st.memory.used_physical_bytes / GIB).toFixed(2));
    const vramGib = Number((st.total_gpu_vram_used_bytes / GIB).toFixed(2));
    const availGib = Number((st.memory.available_physical_bytes / GIB).toFixed(2));
    setRamHistory((prev) => [...prev.slice(-17), usedGib]);
    setVramHistory((prev) => [...prev.slice(-17), vramGib]);
    setAvailHistory((prev) => [...prev.slice(-17), availGib]);
  }, []);

  const refreshTelemetry = useCallback(async () => {
    setRefreshing(true);
    try {
      const data = await backend.refreshTelemetry();
      setStatus(data.status);
      setProcesses(data.processes);
      setShadows(data.shadows);
      if (data.drives.length > 0) setDrives(data.drives);
      pushTelemetryPoint(data.status);
    } catch (err) {
      console.error('refreshTelemetry failed:', err);
    } finally {
      setRefreshing(false);
    }
  }, [pushTelemetryPoint]);

  const refreshAuditLogs = useCallback(async () => {
    try {
      const logs = await backend.getAuditLogs(150);
      setAuditLogs(logs);
    } catch {
      // ignore transient error
    }
  }, []);

  // Initial bootstrap
  useEffect(() => {
    let cancelled = false;
    backend
      .getBootstrap()
      .then((boot) => {
        if (cancelled) return;
        setStatus(boot.status);
        setConfig(boot.config);
        setDrives(boot.drives);
        setProcesses(boot.processes);
        setShadows(boot.shadows);
        setAuditLogs(boot.audit_logs);
        setScanProgress(boot.scan_progress);
        setActiveScanKind(boot.active_scan_kind);
        setUpdateState(boot.update_state);

        // Seed smooth sparkline history around live initial point
        const u = Number((boot.status.memory.used_physical_bytes / GIB).toFixed(2));
        const v = Number((boot.status.total_gpu_vram_used_bytes / GIB).toFixed(2));
        const a = Number((boot.status.memory.available_physical_bytes / GIB).toFixed(2));
        setRamHistory(Array.from({ length: 8 }, (_, i) => Number((u + Math.sin(i * 0.7) * 0.12).toFixed(2))));
        setVramHistory(Array.from({ length: 8 }, (_, i) => Number(Math.max(0, v + Math.cos(i * 0.6) * 0.05).toFixed(2))));
        setAvailHistory(Array.from({ length: 8 }, (_, i) => Number(Math.max(0, a - Math.sin(i * 0.7) * 0.12).toFixed(2))));
      })
      .catch((err) => {
        if (!cancelled) setBootError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Periodic live telemetry polling (pauses automatically when hidden)
  useEffect(() => {
    if (!status) return;
    const id = window.setInterval(() => {
      if (!document.hidden) {
        void refreshTelemetry();
      }
    }, 3000);
    return () => window.clearInterval(id);
  }, [status !== null, refreshTelemetry]);

  // Subscribe to streaming Rust backend events
  useEffect(() => {
    const unsubs = [
      onBridgeEvent('scan_progress', ({ kind, progress }) => {
        setActiveScanKind(kind);
        setScanProgress(progress);
      }),
      onBridgeEvent('cleanup_scanned', (res) => {
        setActiveScanKind('idle');
        setCandidates(res.candidates);
        setWslVhdx(res.wsl_vhdx);
        setStorageSense(res.storage_sense);
        setScanProgress((prev) => ({ ...prev, cancelled: res.cancelled, paused: false }));
        const total = res.candidates.reduce((s, c) => s + c.estimated_bytes, 0);
        notify(
          res.cancelled
            ? `扫描已即时中止，已保留 ${res.candidates.length} 项结果 (${formatBytes(total)})`
            : `空间扫描完成：发现 ${res.candidates.length} 项，共 ${formatBytes(total)}`,
        );
      }),
      onBridgeEvent('treemap_scanned', (res) => {
        setActiveScanKind('idle');
        setTreemap(res.tree);
        setScanProgress((prev) => ({ ...prev, cancelled: res.cancelled, paused: false }));
        notify(
          res.cancelled
            ? `磁盘扫描已中止，保留已分析 ${formatBytes(res.tree.size_bytes)}`
            : `磁盘分析完成：${res.tree.path} 共 ${formatBytes(res.tree.size_bytes)}`,
        );
      }),
      onBridgeEvent('duplicates_found', (res) => {
        setActiveScanKind('idle');
        setDuplicates(res.groups);
        setScanProgress((prev) => ({ ...prev, cancelled: res.cancelled, paused: false }));
        const wasted = res.groups.reduce((s, g) => s + g.wasted_bytes, 0);
        notify(
          res.cancelled
            ? `重复文件扫描已中止，已找到 ${res.groups.length} 组`
            : `BLAKE3 扫描完成：${res.groups.length} 组重复文件，可省 ${formatBytes(wasted)}`,
        );
      }),
      onBridgeEvent('update_state', (st) => {
        setUpdateState(st);
        if (st.state === 'available') {
          notify(`发现新版本 ${st.release.tag_name}，可前往「设置」一键自动下载并安装`);
        }
      }),
      onBridgeEvent('navigate', ({ tab }) => {
        if (NAV_ITEMS.some((n) => n.id === tab)) {
          setActiveTab(tab as NavTab);
        }
      }),
    ];
    return () => unsubs.forEach((u) => u());
  }, [notify]);

  // Sync theme, perf-lite mode, and live Bézier curve to DOM
  useEffect(() => {
    if (!config) return;
    document.documentElement.dataset.theme = config.theme;
    document.body.classList.toggle('perf-lite', config.glass_mode === 'lite');
    const [x1, y1, x2, y2] = config.bezier_easing;
    document.documentElement.style.setProperty(
      '--ease-css',
      `cubic-bezier(${x1.toFixed(2)}, ${y1.toFixed(2)}, ${x2.toFixed(2)}, ${y2.toFixed(2)})`,
    );
  }, [config?.theme, config?.glass_mode, config?.bezier_easing]);

  const saveConfig = useCallback(
    async (next: KuguaGcConfig, silent = false) => {
      try {
        const saved = await backend.updateConfig(next);
        setConfig(saved);
        if (!silent) {
          notify(saved.language === 'zh_cn' ? '设置已保存并立即生效' : 'Settings saved');
        }
      } catch (err) {
        notify(String(err));
      }
    },
    [notify],
  );

  const patchConfig = useCallback(
    async (updater: (prev: KuguaGcConfig) => KuguaGcConfig, silent = false) => {
      if (!config) return;
      const next = updater(config);
      setConfig(next);
      await saveConfig(next, silent);
    },
    [config, saveConfig],
  );

  const handleTrimMemory = useCallback(
    async (mode: MemoryTrimMode, dryRun = false) => {
      try {
        const report = await backend.trimMemory(mode, dryRun);
        setTrimHistory((prev) => [report, ...prev].slice(0, 12));
        await Promise.all([refreshTelemetry(), refreshAuditLogs()]);
        notify(
          dryRun
            ? `预演完成：可修剪 ${report.trimmed_processes} 个进程`
            : `已释放物理内存 ${formatBytes(report.reclaimed_bytes)}（修剪 ${report.trimmed_processes} 个进程）`,
        );
      } catch (err) {
        notify(String(err));
      }
    },
    [notify, refreshTelemetry, refreshAuditLogs],
  );

  const handleTrimSingleProcess = useCallback(
    async (p: ProcessInfo) => {
      try {
        const rep = await backend.trimSingleProcess(
          {
            pid: p.pid,
            creation_time_100ns: p.creation_time_100ns,
            normalized_image_path: p.image_path,
          },
          p.name,
        );
        await Promise.all([refreshTelemetry(), refreshAuditLogs()]);
        notify(
          rep.succeeded > 0
            ? `已修剪 ${p.name} 工作集，释放约 ${formatBytes(rep.total_bytes_reclaimed)}`
            : rep.results[0]?.error || `未能修剪 ${p.name}`,
        );
      } catch (err) {
        notify(String(err));
      }
    },
    [notify, refreshTelemetry, refreshAuditLogs],
  );

  const handleToggleEcoQoS = useCallback(
    async (enabled: boolean) => {
      if (!config) return;
      setConfig((prev) =>
        prev ? { ...prev, governor: { ...prev.governor, auto_eco_qos_enabled: enabled } } : prev,
      );
      try {
        const res = await backend.setEcoQoSEnabled(enabled);
        await refreshTelemetry();
        notify(res.message);
      } catch (err) {
        notify(String(err));
      }
    },
    [config, notify, refreshTelemetry],
  );

  const handleAddWhitelist = useCallback(
    async (procName: string) => {
      await patchConfig((prev) => ({
        ...prev,
        whitelist: {
          ...prev.whitelist,
          excluded_processes: prev.whitelist.excluded_processes.includes(procName)
            ? prev.whitelist.excluded_processes
            : [...prev.whitelist.excluded_processes, procName],
        },
      }));
    },
    [patchConfig],
  );

  const handleIntensityChange = useCallback(
    (next: ScanIntensity) => {
      void patchConfig((prev) => ({ ...prev, scan_intensity: next }), true);
      if (activeScanKind !== 'idle') {
        void backend.scanControl('set_intensity', next);
      }
    },
    [patchConfig, activeScanKind],
  );

  const handlePauseToggle = useCallback(async () => {
    const action = scanProgress.paused ? 'resume' : 'pause';
    await backend.scanControl(action);
    setScanProgress((prev) => ({ ...prev, paused: !prev.paused }));
  }, [scanProgress.paused]);

  const handleCancelScan = useCallback(async () => {
    await backend.scanControl('cancel');
    notify(config?.language === 'en_us' ? 'Stopping scan immediately…' : '正在立即中止扫描并释放 I/O 队列…');
  }, [config?.language, notify]);

  if (bootError) {
    return (
      <div className="w-full h-full flex items-center justify-center p-6 bg-[#EBF2FC] text-slate-900">
        <div className="liquid-glass p-6 max-w-md space-y-3 text-center">
          <AlertTriangle size={28} className="mx-auto text-rose-500" />
          <div className="font-bold text-base">无法连接 KuguaGC Rust 内核</div>
          <div className="text-xs font-mono text-slate-600 break-all">{bootError}</div>
        </div>
      </div>
    );
  }

  if (!status || !config) {
    return (
      <div className="w-full h-full flex items-center justify-center bg-[#EBF2FC] text-slate-700">
        <div className="flex flex-col items-center gap-3">
          <img src="./avatar.png" alt="KuguaGC" className="w-12 h-12 rounded-2xl shadow-md" />
          <div className="text-sm font-semibold">正在唤醒 KuguaGC Rust 安全内核…</div>
        </div>
      </div>
    );
  }

  const lang = config.language;
  const s = getStrings(lang);
  const cleanupFoundBytes = candidates.reduce((acc, c) => acc + c.estimated_bytes, 0);

  return (
    <MotionConfig reducedMotion="user">
      <div className="relative w-full h-full flex flex-col overflow-hidden">
        <LiquidGlassBackdrop theme={config.theme} lite={config.glass_mode === 'lite'} />

        {/* Frameless Windows 11 Titlebar (ZERO duplicate avatar, ZERO EN/About/Update clutter) */}
        <header
          onMouseDown={(e) => {
            if (e.button === 0 && isWebViewIpc() && !(e.target as HTMLElement).closest('button, input')) {
              void backend.windowAction('drag');
            }
          }}
          className="relative z-30 h-12 px-4 flex items-center justify-between shrink-0 border-b backdrop-blur-xl"
          style={{
            background: 'var(--titlebar-bg)',
            borderColor: 'var(--titlebar-border)',
          }}
        >
          <div className="flex items-center gap-2.5">
            <img
              src="./avatar.png"
              alt="KuguaGC"
              className="w-7 h-7 rounded-xl object-cover shadow-sm border border-white/60"
            />
            <span className="text-sm font-bold tracking-tight t1">KuguaGC</span>
            <span
              className="px-2 py-0.5 rounded-full text-[10.5px] font-medium glass-sub"
              style={{ color: status.safe_read_only_mode ? 'var(--accent-rose)' : 'var(--accent-blue)' }}
            >
              {status.mode === 'service' ? s.serviceRunning : s.portableRunning}
            </span>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={(e) => {
                const nextTheme = config.theme === 'light' ? 'dark' : 'light';
                fireClickSpark(e.clientX, e.clientY, nextTheme);
                void patchConfig((prev) => ({ ...prev, theme: nextTheme }), true);
              }}
              className="btn-glass h-8 px-2.5 rounded-xl text-xs font-medium flex items-center gap-1.5"
              title={lang === 'zh_cn' ? '切换浅色/深色液态玻璃主题' : 'Toggle Light/Dark Liquid Glass'}
            >
              {config.theme === 'light' ? <Sun size={13} className="text-amber-500" /> : <Moon size={13} className="text-sky-300" />}
              <span className="hidden sm:inline">{config.theme === 'light' ? s.themeLight : s.themeDark}</span>
            </button>

            <button
              type="button"
              onClick={() => setSidebarCollapsed((c) => !c)}
              className="btn-glass h-8 px-2.5 rounded-xl text-xs font-medium flex items-center gap-1.5"
              title={sidebarCollapsed ? s.expandSidebar : s.collapseSidebar}
            >
              {sidebarCollapsed ? <PanelLeftOpen size={14} /> : <PanelLeftClose size={14} />}
              <span className="hidden md:inline">{sidebarCollapsed ? s.expandSidebar : s.collapseSidebar}</span>
            </button>

            {isWebViewIpc() && (
              <div className="flex items-center gap-1 ml-2 pl-2 border-l" style={{ borderColor: 'var(--glass-border)' }}>
                <button
                  type="button"
                  onClick={() => void backend.windowAction('minimize')}
                  className="w-8 h-7 rounded-lg flex items-center justify-center t2 hover:bg-black/10 dark:hover:bg-white/10 cursor-pointer"
                  aria-label="Minimize"
                >
                  <Minus size={14} />
                </button>
                <button
                  type="button"
                  onClick={() => void backend.windowAction('toggle_maximize')}
                  className="w-8 h-7 rounded-lg flex items-center justify-center t2 hover:bg-black/10 dark:hover:bg-white/10 cursor-pointer"
                  aria-label="Maximize"
                >
                  <Square size={12} />
                </button>
                <button
                  type="button"
                  onClick={() => void backend.windowAction('close_to_tray')}
                  className="w-8 h-7 rounded-lg flex items-center justify-center t2 hover:bg-rose-500 hover:text-white cursor-pointer"
                  aria-label="Close to Tray"
                  title={lang === 'zh_cn' ? '最小化到系统托盘' : 'Minimize to System Tray'}
                >
                  <X size={14} />
                </button>
              </div>
            )}
          </div>
        </header>

        {/* Main Floating Glass Shell */}
        <div className="relative z-10 flex-1 flex gap-3.5 p-3.5 min-h-0 overflow-hidden">
          {/* Detached Floating Liquid Glass Sidebar */}
          <motion.aside
            animate={{ width: sidebarCollapsed ? 74 : 214 }}
            transition={{ type: 'spring', stiffness: 360, damping: 32 }}
            className="liquid-glass liquid-glass-sidebar shrink-0 flex flex-col justify-between p-2.5"
          >
            <nav className="relative z-10 space-y-1">
              {NAV_ITEMS.map(({ id, icon: Icon }) => {
                const active = activeTab === id;
                const badge =
                  id === 'shadow' && shadows.length > 0
                    ? shadows.length
                    : id === 'cleaner' && candidates.length > 0
                      ? candidates.length
                      : null;
                const hasUpdateDot = id === 'settings' && updateState.state === 'available';

                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => setActiveTab(id)}
                    title={sidebarCollapsed ? s.nav[id].label : undefined}
                    className={`relative w-full h-10 px-3 rounded-[14px] flex items-center gap-3 text-[13px] font-medium cursor-pointer transition-colors ${
                      sidebarCollapsed ? 'justify-center px-0' : ''
                    }`}
                    style={{ color: active ? 'var(--text-1)' : 'var(--text-2)' }}
                  >
                    {active && (
                      <motion.div
                        layoutId="nav-active-pill"
                        className="absolute inset-0 rounded-[14px] lens-refract-pill -z-10"
                        transition={{ type: 'spring', stiffness: 410, damping: 32 }}
                      />
                    )}
                    <Icon
                      size={17}
                      className="shrink-0"
                      style={{ color: active ? 'var(--accent-blue)' : undefined }}
                    />
                    {!sidebarCollapsed && (
                      <>
                        <span className="truncate flex-1 text-left font-semibold">{s.nav[id].label}</span>
                        {badge !== null && (
                          <span
                            className="px-1.5 py-0.5 rounded-full text-[10px] font-mono font-bold bg-amber-500/20 border border-amber-500/40"
                            style={{ color: 'var(--accent-amber)' }}
                          >
                            {badge}
                          </span>
                        )}
                        {hasUpdateDot && (
                          <span className="w-2 h-2 rounded-full bg-sky-400 shadow-[0_0_8px_#38BDF8]" />
                        )}
                      </>
                    )}
                  </button>
                );
              })}
            </nav>

            {/* Clean Sidebar Footer (Status Only — No Duplicate Avatar!) */}
            <div className="relative z-10 pt-2 border-t" style={{ borderColor: 'var(--glass-border)' }}>
              <div
                className={`glass-sub rounded-2xl p-2.5 flex items-center gap-2.5 ${
                  sidebarCollapsed ? 'justify-center' : ''
                }`}
              >
                <span
                  className="w-2.5 h-2.5 rounded-full shrink-0"
                  style={{
                    background: status.etw_active ? '#10B981' : '#38BDF8',
                    boxShadow: status.etw_active ? '0 0 10px #10B981' : '0 0 10px #38BDF8',
                  }}
                />
                {!sidebarCollapsed && (
                  <div className="min-w-0">
                    <div className="text-[11px] font-semibold t1 truncate">
                      {status.etw_active ? s.etwActive : s.snapshotMode}
                    </div>
                    <div className="text-[10px] font-mono t3 truncate">
                      v{status.version} · {status.is_elevated ? 'Admin' : 'User'}
                    </div>
                  </div>
                )}
              </div>
            </div>
          </motion.aside>

          {/* Main Scrollable Stage */}
          <main className="flex-1 min-w-0 overflow-y-auto pr-1 pb-6 space-y-4">
            {/* Page Title Row (Clean & Focused — Zero EN/About/Update Clutter!) */}
            <div className="flex flex-wrap items-end justify-between gap-3 px-1">
              <div>
                <SplitTitle text={s.nav[activeTab].label} bezier={config.bezier_easing} />
                <p className="text-xs t3 mt-0.5">{s.nav[activeTab].sub}</p>
              </div>
              <div className="flex items-center gap-2">
                {status.safe_read_only_mode && activeTab !== 'settings' && (
                  <button
                    type="button"
                    onClick={() => setActiveTab('settings')}
                    className="btn-danger px-3 py-1.5 rounded-xl text-xs font-semibold flex items-center gap-1.5"
                  >
                    <AlertTriangle size={13} />
                    <span>{s.safeModeBanner}</span>
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => void refreshTelemetry()}
                  className="btn-glass h-8 px-3 rounded-xl text-xs font-medium flex items-center gap-1.5"
                >
                  <RefreshCw size={12} className={refreshing ? 'animate-spin' : ''} />
                  <span>{s.refreshNow}</span>
                </button>
              </div>
            </div>

            {/* Active Page View */}
            <AnimatePresence mode="wait">
              <motion.div
                key={activeTab}
                initial={{ opacity: 0, y: 10 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -6 }}
                transition={{ duration: 0.24, ease: config.bezier_easing }}
              >
                {activeTab === 'dashboard' && (
                  <DashboardPage
                    status={status}
                    config={config}
                    processes={processes}
                    ramHistory={ramHistory}
                    vramHistory={vramHistory}
                    availHistory={availHistory}
                    cleanupFoundBytes={cleanupFoundBytes}
                    theme={config.theme}
                    onNavigate={setActiveTab}
                    onTrimMemory={(mode) => handleTrimMemory(mode, false)}
                    onTrimSingleProcess={handleTrimSingleProcess}
                    onToggleEcoQoS={handleToggleEcoQoS}
                    onPatchConfig={(fn) => patchConfig(fn, true)}
                  />
                )}

                {activeTab === 'memory' && (
                  <MemoryPage
                    status={status}
                    config={config}
                    processes={processes}
                    trimHistory={trimHistory}
                    theme={config.theme}
                    onTrimMemory={handleTrimMemory}
                    onTrimSingleProcess={handleTrimSingleProcess}
                    onPatchConfig={(fn) => patchConfig(fn, true)}
                    onElevate={async () => {
                      try {
                        await backend.relaunchElevated();
                        notify(lang === 'zh_cn' ? '正在请求管理员 UAC 提权重启…' : 'Requesting UAC elevation…');
                      } catch (err) {
                        notify(String(err));
                      }
                    }}
                  />
                )}

                {activeTab === 'processes' && (
                  <ProcessesPage
                    status={status}
                    config={config}
                    processes={processes}
                    theme={config.theme}
                    onRestoreAll={async () => {
                      const res = await backend.restoreAllProcesses();
                      await refreshTelemetry();
                      notify(
                        lang === 'zh_cn'
                          ? `已恢复 ${res.restored} 个进程的原始优先级与状态`
                          : `Restored ${res.restored} process(es)`,
                      );
                    }}
                    onFreeze={async (p) => {
                      const res = await backend.freezeProcess(
                        {
                          pid: p.pid,
                          creation_time_100ns: p.creation_time_100ns,
                          normalized_image_path: p.image_path,
                        },
                        p.name,
                        true,
                      );
                      await Promise.all([refreshTelemetry(), refreshAuditLogs()]);
                      notify(res.message);
                    }}
                    onThaw={async (p) => {
                      const res = await backend.thawProcess(
                        {
                          pid: p.pid,
                          creation_time_100ns: p.creation_time_100ns,
                          normalized_image_path: p.image_path,
                        },
                        p.name,
                      );
                      await Promise.all([refreshTelemetry(), refreshAuditLogs()]);
                      notify(res.message);
                    }}
                    onTrimSingle={handleTrimSingleProcess}
                    onAddWhitelist={handleAddWhitelist}
                    onCopied={() => notify(s.copied)}
                  />
                )}

                {activeTab === 'shadow' && (
                  <ShadowRadarPage
                    config={config}
                    shadows={shadows}
                    theme={config.theme}
                    onReap={async (targets) => {
                      const rep = await backend.reapShadowProcesses(targets);
                      await Promise.all([refreshTelemetry(), refreshAuditLogs()]);
                      notify(
                        lang === 'zh_cn'
                          ? `安全收割完成：成功 ${rep.succeeded}，拦阻/跳过 ${rep.blocked + rep.failed}`
                          : `Reap complete: ${rep.succeeded} ended, ${rep.blocked + rep.failed} skipped`,
                      );
                    }}
                    onAddWhitelist={handleAddWhitelist}
                    onCopied={() => notify(s.copied)}
                  />
                )}

                {activeTab === 'cleaner' && (
                  <CleanerPage
                    config={config}
                    candidates={candidates}
                    wslVhdx={wslVhdx}
                    storageSense={storageSense}
                    scanning={activeScanKind === 'cleanup'}
                    scanProgress={scanProgress}
                    theme={config.theme}
                    onIntensityChange={handleIntensityChange}
                    onStartScan={async (intensity) => {
                      setActiveScanKind('cleanup');
                      await backend.startCleanupScan(intensity);
                    }}
                    onPauseToggle={handlePauseToggle}
                    onCancelScan={handleCancelScan}
                    onExecuteCleanup={async (items, dryRun) => {
                      const rep = await backend.executeCleanup(items, dryRun, false);
                      await refreshAuditLogs();
                      if (!dryRun && rep.succeeded > 0) {
                        const cleanedIds = new Set(items.map((x) => x.id));
                        setCandidates((prev) => prev.filter((c) => !cleanedIds.has(c.id)));
                      }
                      notify(
                        dryRun
                          ? `预演完成：将清理 ${items.length} 项，预计释放 ${formatBytes(rep.total_bytes_reclaimed)}`
                          : `已安全清理 ${rep.succeeded} 项，释放 ${formatBytes(rep.total_bytes_reclaimed)}`,
                      );
                    }}
                    onRunStorageSense={async (item) => {
                      const rep = await backend.runStorageSense(item.handler_id, item.display_name);
                      await refreshAuditLogs();
                      notify(
                        rep.succeeded > 0
                          ? `已执行 ${item.display_name}，释放 ${formatBytes(rep.total_bytes_reclaimed)}`
                          : rep.results[0]?.error || `执行失败`,
                      );
                    }}
                    onCopied={() => notify(s.copied)}
                  />
                )}

                {activeTab === 'diskmap' && (
                  <DiskMapPage
                    config={config}
                    drives={drives}
                    treemap={treemap}
                    duplicates={duplicates}
                    activeScanKind={activeScanKind}
                    scanProgress={scanProgress}
                    theme={config.theme}
                    onIntensityChange={handleIntensityChange}
                    onStartTreemap={async (root, intensity) => {
                      setActiveScanKind('treemap');
                      await backend.startTreemapScan(root, intensity);
                    }}
                    onStartDedup={async (root, minBytes, intensity) => {
                      setActiveScanKind('dedup');
                      await backend.startDuplicateScan(root, minBytes, intensity);
                    }}
                    onPauseToggle={handlePauseToggle}
                    onCancelScan={handleCancelScan}
                    onRecyclePaths={async (paths, ruleId) => {
                      const rep = await backend.recyclePaths(paths, ruleId);
                      await refreshAuditLogs();
                      if (rep.succeeded > 0 && ruleId === 'blake3-dedup') {
                        const removed = new Set(paths);
                        setDuplicates((prev) =>
                          prev
                            .map((g) => ({ ...g, paths: g.paths.filter((p) => !removed.has(p)) }))
                            .filter((g) => g.paths.length > 1),
                        );
                      }
                      notify(
                        rep.succeeded > 0
                          ? `已移入回收站 ${rep.succeeded} 项，释放 ${formatBytes(rep.total_bytes_reclaimed)}`
                          : rep.results[0]?.error || '回收站移动受安全规则拦截',
                      );
                    }}
                    onVacuumSqlite={async (path) => {
                      const rep = await backend.vacuumSqlite(path);
                      await refreshAuditLogs();
                      notify(
                        rep.succeeded > 0
                          ? `SQLite 无损压缩完成，释放 ${formatBytes(rep.total_bytes_reclaimed)}`
                          : rep.results[0]?.error || '数据库被占用或无法压缩',
                      );
                    }}
                    onCopied={() => notify(s.copied)}
                    onNotify={notify}
                  />
                )}

                {activeTab === 'audit' && (
                  <AuditPage
                    config={config}
                    auditLogs={auditLogs}
                    onRefresh={refreshAuditLogs}
                    onCopied={() => notify(s.copied)}
                  />
                )}

                {activeTab === 'settings' && (
                  <SettingsPage
                    status={status}
                    config={config}
                    updateState={updateState}
                    onSaveConfig={(next) => saveConfig(next, false)}
                    onRecoverFailClosed={async (next) => {
                      const recovered = await backend.recoverFailClosed(next);
                      setConfig(recovered);
                      await refreshTelemetry();
                      notify(lang === 'zh_cn' ? '已写入安全配置并退出 Fail-Closed 只读模式' : 'Recovered from Fail-Closed mode');
                    }}
                    onCheckUpdates={async () => {
                      setUpdateState({ state: 'checking' });
                      await backend.checkUpdates(true);
                    }}
                    onDownloadAndInstallUpdate={async () => {
                      try {
                        await backend.downloadAndInstallUpdate();
                      } catch (err) {
                        notify(String(err));
                      }
                    }}
                    onCancelUpdateDownload={async () => {
                      try {
                        await backend.cancelUpdateDownload();
                      } catch (err) {
                        notify(String(err));
                      }
                    }}
                    onOpenReleaseUrl={async (url) => {
                      await backend.openReleaseUrl(url);
                    }}
                    onLivePreviewPatch={(patch) => {
                      setConfig((prev) => (prev ? { ...prev, ...patch } : prev));
                    }}
                  />
                )}
              </motion.div>
            </AnimatePresence>
          </main>
        </div>

        {/* Floating Liquid Glass Toast */}
        <AnimatePresence>
          {toast && (
            <motion.div
              key={toast.id}
              initial={{ opacity: 0, y: 20, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 12, scale: 0.96 }}
              transition={{ type: 'spring', stiffness: 400, damping: 30 }}
              className="fixed bottom-5 right-5 z-50 max-w-md pointer-events-none"
            >
              <div className="liquid-glass px-4 py-2.5 text-xs font-semibold t1 shadow-xl">
                <span className="relative z-10">{toast.text}</span>
              </div>
            </motion.div>
          )}
        </AnimatePresence>
      </div>
    </MotionConfig>
  );
}
