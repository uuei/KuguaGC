import { useEffect, useMemo, useState } from 'react';
import NumberFlow from '@number-flow/react';
import { motion } from 'motion/react';
import {
  ChevronRight,
  Database,
  Files,
  FolderOpen,
  HardDrive,
  Lock,
  Search,
  Shield,
  Trash2,
} from 'lucide-react';
import {
  CopyButton,
  LiquidGlassCard,
  ScanControlBar,
  SegmentedControl,
} from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { backend, formatBytes } from '../lib/bridge';
import type {
  DiskTreemapNode,
  DriveInfo,
  DuplicateGroup,
  FileLockHolder,
  ScanIntensity,
  ScanProgress,
  UiTheme,
  UueiPulseConfig,
} from '../types/api';

type UtilityTab = 'dedup' | 'locks' | 'sqlite';

const TREEMAP_PALETTE = [
  'linear-gradient(135deg, rgba(14,165,233,0.38), rgba(37,99,235,0.28))',
  'linear-gradient(135deg, rgba(99,102,241,0.38), rgba(139,92,246,0.28))',
  'linear-gradient(135deg, rgba(16,185,129,0.36), rgba(20,184,166,0.26))',
  'linear-gradient(135deg, rgba(245,158,11,0.36), rgba(249,115,22,0.26))',
  'linear-gradient(135deg, rgba(236,72,153,0.32), rgba(168,85,247,0.24))',
  'linear-gradient(135deg, rgba(56,189,248,0.30), rgba(14,116,144,0.24))',
];

function isProtectedPath(path: string): boolean {
  const norm = path.replace(/\\/g, '/').toLowerCase().replace(/\/+$/, '');
  const protectedPrefixes = [
    'c:/windows',
    'c:/program files',
    'c:/program files (x86)',
    'c:/programdata',
    'c:/$recycle.bin',
    'c:/system volume information',
    'c:/recovery',
    '/usr',
    '/etc',
    '/bin',
    '/sbin',
    '/lib',
    '/lib64',
    '/sys',
    '/proc',
    '/boot',
    '/dev',
  ];
  if (norm === '' || norm === '/' || /^[a-z]:$/.test(norm)) return true;
  return protectedPrefixes.some((p) => norm === p || norm.startsWith(`${p}/`));
}

export function DiskMapPage({
  config,
  drives,
  treemap,
  duplicates,
  activeScanKind,
  scanProgress,
  theme,
  onIntensityChange,
  onStartTreemap,
  onStartDedup,
  onPauseToggle,
  onCancelScan,
  onRecyclePaths,
  onVacuumSqlite,
  onCopied,
  onNotify,
}: {
  config: UueiPulseConfig;
  drives: DriveInfo[];
  treemap: DiskTreemapNode | null;
  duplicates: DuplicateGroup[];
  activeScanKind: 'idle' | 'cleanup' | 'treemap' | 'dedup';
  scanProgress: ScanProgress;
  theme: UiTheme;
  onIntensityChange: (next: ScanIntensity) => void;
  onStartTreemap: (root: string, intensity: ScanIntensity) => Promise<void>;
  onStartDedup: (root: string, minBytes: number, intensity: ScanIntensity) => Promise<void>;
  onPauseToggle: () => Promise<void>;
  onCancelScan: () => Promise<void>;
  onRecyclePaths: (paths: string[], ruleId: string) => Promise<void>;
  onVacuumSqlite: (path: string) => Promise<void>;
  onCopied: () => void;
  onNotify: (msg: string) => void;
}) {
  const lang = config.language;
  const [scanRoot, setScanRoot] = useState<string>(drives[0]?.root || 'C:\\');
  const [drillPath, setDrillPath] = useState<string[]>([]);
  const [utilTab, setUtilTab] = useState<UtilityTab>('dedup');
  const [minDedupMb, setMinDedupMb] = useState<number>(10);
  const [lockTarget, setLockTarget] = useState('');
  const [locks, setLocks] = useState<FileLockHolder[]>([]);
  const [checkingLocks, setCheckingLocks] = useState(false);
  const [sqliteTarget, setSqliteTarget] = useState('');
  const [vacuuming, setVacuuming] = useState(false);

  useEffect(() => {
    if (drives.length > 0 && (!scanRoot || scanRoot === 'C:\\')) {
      setScanRoot(drives[0].root);
    }
  }, [drives]);

  useEffect(() => {
    setDrillPath([]);
  }, [treemap]);

  const currentNode = useMemo(() => {
    if (!treemap) return null;
    let node = treemap;
    for (const seg of drillPath) {
      const child = node.children.find((c) => c.path === seg);
      if (!child) break;
      node = child;
    }
    return node;
  }, [treemap, drillPath]);

  const sortedChildren = useMemo(() => {
    if (!currentNode) return [];
    return [...currentNode.children].sort((a, b) => b.size_bytes - a.size_bytes);
  }, [currentNode]);

  const treemapScanning = activeScanKind === 'treemap';
  const dedupScanning = activeScanKind === 'dedup';
  const totalWastedBytes = useMemo(
    () => duplicates.reduce((s, g) => s + g.wasted_bytes, 0),
    [duplicates],
  );

  const pickRootFolder = async () => {
    try {
      const res = await backend.pickFolder(
        lang === 'zh_cn' ? '选择要分析的磁盘或文件夹' : 'Select drive or folder to analyze',
      );
      if (res.path) setScanRoot(res.path);
    } catch {
      onNotify(lang === 'zh_cn' ? '当前环境暂不支持原生目录弹窗，可直接输入路径' : 'Type a path directly in preview mode');
    }
  };

  const runLockCheck = async () => {
    if (!lockTarget.trim()) return;
    setCheckingLocks(true);
    try {
      const list = await backend.findFileLocks(lockTarget.trim());
      setLocks(list);
      if (list.length === 0) {
        onNotify(lang === 'zh_cn' ? '未检测到占用该文件的活跃进程' : 'No active processes locking this file');
      }
    } catch (e) {
      onNotify(String(e));
    } finally {
      setCheckingLocks(false);
    }
  };

  const runSqliteVacuum = async () => {
    if (!sqliteTarget.trim()) return;
    setVacuuming(true);
    try {
      await onVacuumSqlite(sqliteTarget.trim());
    } finally {
      setVacuuming(false);
    }
  };

  return (
    <div className="space-y-4">
      {/* Row 1: Local Drives Overview Cards */}
      {drives.length > 0 && (
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3.5">
          {drives.map((d) => {
            const pct = d.total_bytes > 0 ? Math.round((d.used_bytes / d.total_bytes) * 100) : 0;
            const active = scanRoot.toLowerCase() === d.root.toLowerCase();
            const r = 20;
            const circ = 2 * Math.PI * r;
            const ringColor = pct > 88 ? '#F43F5E' : pct > 72 ? '#F59E0B' : '#38BDF8';
            return (
              <button
                key={d.root}
                type="button"
                onClick={() => {
                  setScanRoot(d.root);
                  void onStartTreemap(d.root, config.scan_intensity);
                }}
                className={`liquid-glass p-3.5 text-left flex items-center gap-3 cursor-pointer ${
                  active ? 'ring-1 ring-sky-400/65' : ''
                }`}
              >
                <div className="relative z-10 w-12 h-12 shrink-0 flex items-center justify-center">
                  <svg viewBox="0 0 48 48" className="w-full h-full -rotate-90">
                    <circle cx="24" cy="24" r={r} fill="none" stroke="var(--ring-track)" strokeWidth="4.5" />
                    <circle
                      cx="24"
                      cy="24"
                      r={r}
                      fill="none"
                      stroke={ringColor}
                      strokeWidth="4.5"
                      strokeLinecap="round"
                      strokeDasharray={circ}
                      strokeDashoffset={circ * (1 - pct / 100)}
                    />
                  </svg>
                  <span className="absolute text-[10px] font-bold font-mono t1">{pct}%</span>
                </div>
                <div className="relative z-10 min-w-0 flex-1">
                  <div className="flex items-center justify-between gap-1">
                    <span className="text-sm font-bold t1 truncate">
                      {d.root} {d.label ? `(${d.label})` : ''}
                    </span>
                    <span className="text-[10px] font-mono t3 uppercase">{d.file_system}</span>
                  </div>
                  <div className="text-[11px] t2 font-mono mt-0.5">
                    {formatBytes(d.used_bytes)} / {formatBytes(d.total_bytes)}
                  </div>
                  <div className="text-[10px] font-mono" style={{ color: 'var(--accent-emerald)' }}>
                    {lang === 'zh_cn' ? '可用' : 'Free'} {formatBytes(d.available_bytes)}
                  </div>
                </div>
              </button>
            );
          })}
        </div>
      )}

      {/* Row 2: Controllable Path + Intensity + Progress Bar */}
      <LiquidGlassCard className="p-4 space-y-3.5">
        <div className="relative z-10 flex flex-wrap items-center gap-2.5">
          <div className="flex items-center gap-2 flex-1 min-w-[240px]">
            <HardDrive size={16} style={{ color: 'var(--accent-blue)' }} className="shrink-0" />
            <input
              value={scanRoot}
              onChange={(e) => setScanRoot(e.target.value)}
              placeholder={lang === 'zh_cn' ? '输入盘符或目录路径，例如 C:\\Users' : 'Drive or directory path…'}
              className="glass-input h-9 flex-1 px-3 rounded-xl text-xs font-mono"
            />
          </div>
          <button
            type="button"
            onClick={() => void pickRootFolder()}
            className="btn-glass h-9 px-3 rounded-xl text-xs font-medium flex items-center gap-1.5"
          >
            <FolderOpen size={14} />
            <span>{lang === 'zh_cn' ? '浏览目录…' : 'Browse…'}</span>
          </button>
          <button
            type="button"
            disabled={treemapScanning || dedupScanning || !scanRoot.trim()}
            onClick={(e) => {
              fireClickSpark(e.clientX, e.clientY, theme);
              void onStartTreemap(scanRoot.trim(), config.scan_intensity);
            }}
            className="btn-primary shimmer-bar h-9 px-4 rounded-xl text-xs font-semibold flex items-center gap-1.5"
          >
            <Search size={14} />
            <span>{treemapScanning ? (lang === 'zh_cn' ? '分析中…' : 'Analyzing…') : lang === 'zh_cn' ? '可控分析空间' : 'Analyze Space'}</span>
          </button>
        </div>

        <ScanControlBar
          id="diskmap-scan-intensity"
          lang={lang}
          intensity={config.scan_intensity}
          running={treemapScanning}
          progress={scanProgress}
          idleHint={
            treemap
              ? lang === 'zh_cn'
                ? `已分析 ${treemap.path} · 共 ${formatBytes(treemap.size_bytes)}（${treemap.file_count.toLocaleString()} 个文件）· 自动跳过 WinSxS 硬链接黑洞`
                : `Analyzed ${treemap.path} · ${formatBytes(treemap.size_bytes)} (${treemap.file_count.toLocaleString()} files)`
              : lang === 'zh_cn'
                ? '点击上方磁盘卡片或「可控分析空间」· 随时可暂停或立即停止，停止后自动保留已扫描结果'
                : 'Click a drive card or Analyze Space — pause or stop anytime with partial results preserved'
          }
          onIntensityChange={onIntensityChange}
          onPauseToggle={() => void onPauseToggle()}
          onCancel={() => void onCancelScan()}
        />
      </LiquidGlassCard>

      {/* Row 3: Interactive Drill-Down Treemap + Top Folders Direct Recycle */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard className="lg:col-span-7 p-4 space-y-3">
          <div className="relative z-10 flex items-center justify-between gap-2">
            <div className="flex items-center gap-1 text-xs flex-wrap">
              <button
                type="button"
                onClick={() => setDrillPath([])}
                className="font-semibold hover:underline cursor-pointer"
                style={{ color: 'var(--accent-blue)' }}
              >
                {treemap?.name || (lang === 'zh_cn' ? '空间分布热力图' : 'Space Treemap')}
              </button>
              {drillPath.map((p, idx) => {
                const segName = p.split(/[\\/]/).filter(Boolean).pop() || p;
                return (
                  <span key={p} className="flex items-center gap-1 t2">
                    <ChevronRight size={12} className="t3" />
                    <button
                      type="button"
                      onClick={() => setDrillPath(drillPath.slice(0, idx + 1))}
                      className="hover:underline cursor-pointer"
                    >
                      {segName}
                    </button>
                  </span>
                );
              })}
            </div>
            {currentNode && (
              <span className="text-xs font-mono font-bold t1 shrink-0">
                {formatBytes(currentNode.size_bytes)}
              </span>
            )}
          </div>

          <div className="relative z-10">
            {!currentNode || sortedChildren.length === 0 ? (
              <div className="glass-sub h-[270px] rounded-2xl flex flex-col items-center justify-center text-center p-6 gap-2">
                <HardDrive size={26} style={{ color: 'var(--accent-blue)' }} />
                <div className="text-sm font-semibold t1">
                  {lang === 'zh_cn' ? '交互式磁盘空间热力图' : 'Interactive Disk Space Treemap'}
                </div>
                <div className="text-xs t3 max-w-sm">
                  {lang === 'zh_cn'
                    ? '选择任意本地磁盘或目录开始可控扫描，支持逐层下钻查看大目录占用，并对非系统目录直接安全移入回收站。'
                    : 'Scan any drive or directory to drill down interactively and recycle bloated folders safely.'}
                </div>
              </div>
            ) : (
              <div className="grid grid-cols-12 auto-rows-[78px] gap-2 min-h-[270px]">
                {sortedChildren.slice(0, 9).map((child, idx) => {
                  const share =
                    currentNode.size_bytes > 0
                      ? Math.max(1, Math.round((child.size_bytes / currentNode.size_bytes) * 100))
                      : 0;
                  const spanCls =
                    idx === 0
                      ? 'col-span-6 row-span-2'
                      : idx === 1
                        ? 'col-span-6 row-span-2'
                        : idx < 5
                          ? 'col-span-4 row-span-1'
                          : 'col-span-3 row-span-1';
                  return (
                    <motion.button
                      key={child.path}
                      layout
                      type="button"
                      onClick={() => {
                        if (child.is_dir && child.children.length > 0) {
                          setDrillPath((prev) => [...prev, child.path]);
                        }
                      }}
                      style={{
                        background: TREEMAP_PALETTE[idx % TREEMAP_PALETTE.length],
                        borderColor: 'var(--glass-border)',
                      }}
                      className={`${spanCls} rounded-2xl border p-3 text-left flex flex-col justify-between overflow-hidden transition hover:brightness-110 ${
                        child.is_dir && child.children.length > 0 ? 'cursor-pointer' : 'cursor-default'
                      }`}
                    >
                      <div className="flex items-start justify-between gap-1">
                        <span className="text-xs font-bold t1 truncate">{child.name}</span>
                        <span className="text-[10px] font-mono t2 shrink-0">{share}%</span>
                      </div>
                      <div className="flex items-baseline justify-between gap-1">
                        <span className="text-sm font-bold font-mono t1">
                          {formatBytes(child.size_bytes)}
                        </span>
                        {child.is_dir && child.children.length > 0 && (
                          <span className="text-[10px] t2">
                            {lang === 'zh_cn' ? '点击下钻' : 'Drill →'}
                          </span>
                        )}
                      </div>
                    </motion.button>
                  );
                })}
              </div>
            )}
          </div>
        </LiquidGlassCard>

        {/* Top Folders with Direct Safe Recycle Bin Action */}
        <LiquidGlassCard className="lg:col-span-5 p-4 space-y-3">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '大目录排行（支持直接清存储）' : 'Top Folders (Direct Recycle)'}
            </span>
            <span className="text-[11px] t3">
              {lang === 'zh_cn' ? '系统核心目录自动上锁' : 'OS dirs locked'}
            </span>
          </div>

          <div className="relative z-10 space-y-2 max-h-[270px] overflow-y-auto pr-1">
            {sortedChildren.length === 0 ? (
              <div className="glass-sub p-6 rounded-2xl text-center text-xs t3">
                {lang === 'zh_cn' ? '扫描完成后在此列出最大目录与一键移入回收站按钮' : 'Top directories appear here after analysis'}
              </div>
            ) : (
              sortedChildren.slice(0, 12).map((child) => {
                const locked = isProtectedPath(child.path);
                const share =
                  currentNode && currentNode.size_bytes > 0
                    ? Math.min(100, (child.size_bytes / currentNode.size_bytes) * 100)
                    : 0;
                return (
                  <div key={child.path} className="glass-sub p-2.5 rounded-xl space-y-1.5">
                    <div className="flex items-center justify-between gap-2">
                      <div className="min-w-0 flex-1">
                        <div className="text-xs font-semibold t1 truncate">{child.name}</div>
                        <div className="text-[10px] font-mono t3 truncate">{child.path}</div>
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <span className="text-xs font-bold font-mono t1">
                          {formatBytes(child.size_bytes)}
                        </span>
                        {locked ? (
                          <span
                            className="px-2 py-0.5 rounded-lg text-[10px] font-medium bg-emerald-500/15 border border-emerald-500/35 flex items-center gap-1"
                            style={{ color: 'var(--accent-emerald)' }}
                          >
                            <Shield size={10} />
                            {lang === 'zh_cn' ? '系统保护' : 'Protected'}
                          </span>
                        ) : (
                          <button
                            type="button"
                            onClick={(e) => {
                              fireClickSpark(e.clientX, e.clientY, theme);
                              void onRecyclePaths([child.path], 'diskmap-direct-recycle');
                            }}
                            className="btn-danger px-2 py-0.5 rounded-lg text-[10px] font-semibold flex items-center gap-1"
                          >
                            <Trash2 size={10} />
                            <span>{lang === 'zh_cn' ? '回收站' : 'Recycle'}</span>
                          </button>
                        )}
                      </div>
                    </div>
                    <div className="h-1.5 rounded-full overflow-hidden" style={{ background: 'var(--track-bg)' }}>
                      <div
                        className="h-full rounded-full bg-gradient-to-r from-sky-500 to-indigo-500"
                        style={{ width: `${Math.max(3, share)}%` }}
                      />
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </LiquidGlassCard>
      </div>

      {/* Row 4: 3-Tab Utility Dock (BLAKE3 Dedup, File Lock Radar, SQLite VACUUM) */}
      <LiquidGlassCard className="p-4 space-y-3.5">
        <div className="relative z-10 flex flex-wrap items-center justify-between gap-3">
          <SegmentedControl<UtilityTab>
            id="diskmap-utility-dock"
            value={utilTab}
            onChange={setUtilTab}
            options={[
              {
                value: 'dedup',
                label: (
                  <>
                    <Files size={12} />
                    {lang === 'zh_cn' ? 'BLAKE3 重复文件猎手' : 'BLAKE3 Duplicates'}
                  </>
                ),
              },
              {
                value: 'locks',
                label: (
                  <>
                    <Lock size={12} />
                    {lang === 'zh_cn' ? '文件占用解锁雷达' : 'File Lock Radar'}
                  </>
                ),
              },
              {
                value: 'sqlite',
                label: (
                  <>
                    <Database size={12} />
                    {lang === 'zh_cn' ? 'SQLite 无损压缩' : 'SQLite VACUUM'}
                  </>
                ),
              },
            ]}
          />
          {utilTab === 'dedup' && duplicates.length > 0 && (
            <div className="text-xs font-mono font-bold flex items-baseline gap-1" style={{ color: 'var(--accent-amber)' }}>
              <span>{lang === 'zh_cn' ? '可省重复空间' : 'Wasted'}</span>
              <NumberFlow value={Number((totalWastedBytes / (1024 ** 2)).toFixed(1))} />
              <span>MiB ({duplicates.length})</span>
            </div>
          )}
        </div>

        {utilTab === 'dedup' && (
          <div className="relative z-10 space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2.5">
              <div className="flex items-center gap-2 text-xs t2">
                <span>{lang === 'zh_cn' ? '最小检测体积' : 'Min file size'}:</span>
                <SegmentedControl<string>
                  id="dedup-min-size"
                  value={String(minDedupMb)}
                  onChange={(v) => setMinDedupMb(Number(v))}
                  options={[
                    { value: '1', label: '1 MiB' },
                    { value: '10', label: '10 MiB' },
                    { value: '50', label: '50 MiB' },
                  ]}
                />
              </div>
              <button
                type="button"
                disabled={dedupScanning || treemapScanning || !scanRoot.trim()}
                onClick={(e) => {
                  fireClickSpark(e.clientX, e.clientY, theme);
                  void onStartDedup(scanRoot.trim(), minDedupMb * 1024 * 1024, config.scan_intensity);
                }}
                className="btn-primary h-9 px-4 rounded-xl text-xs font-semibold"
              >
                {dedupScanning
                  ? lang === 'zh_cn'
                    ? 'BLAKE3 哈希比对中…'
                    : 'Hashing with BLAKE3…'
                  : lang === 'zh_cn'
                    ? `扫描 ${scanRoot} 重复大文件`
                    : `Find Duplicates in ${scanRoot}`}
              </button>
            </div>

            {dedupScanning && (
              <ScanControlBar
                id="dedup-scan-intensity"
                lang={lang}
                intensity={config.scan_intensity}
                running={dedupScanning}
                progress={scanProgress}
                idleHint=""
                onIntensityChange={onIntensityChange}
                onPauseToggle={() => void onPauseToggle()}
                onCancel={() => void onCancelScan()}
              />
            )}

            <div className="space-y-2 max-h-[240px] overflow-y-auto pr-1">
              {duplicates.length === 0 ? (
                <div className="glass-sub p-4 rounded-xl text-xs t3 text-center">
                  {lang === 'zh_cn'
                    ? '采用「按体积初筛 → 首尾 4KB 采样 → 完整 BLAKE3 流式哈希」三段式验证，绝不误判，且受低扰扫描强度控制。'
                    : '3-stage verification (size → 4KB edge hash → full BLAKE3 streaming) with controllable I/O throttling.'}
                </div>
              ) : (
                duplicates.map((g) => (
                  <div key={g.hash_hex} className="glass-sub p-3 rounded-xl space-y-2">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2 text-xs">
                        <span className="font-mono font-bold t1">
                          {formatBytes(g.file_size_bytes)} × {g.paths.length}
                        </span>
                        <span className="font-mono text-[11px]" style={{ color: 'var(--accent-amber)' }}>
                          {lang === 'zh_cn' ? `浪费 ${formatBytes(g.wasted_bytes)}` : `Wastes ${formatBytes(g.wasted_bytes)}`}
                        </span>
                        <span className="text-[10px] font-mono t3">#{g.hash_hex.slice(0, 12)}</span>
                      </div>
                      <button
                        type="button"
                        onClick={(e) => {
                          fireClickSpark(e.clientX, e.clientY, theme);
                          const extras = g.paths.slice(1).filter((p) => !isProtectedPath(p));
                          if (extras.length > 0) {
                            void onRecyclePaths(extras, 'blake3-dedup');
                          }
                        }}
                        className="btn-danger px-2.5 py-1 rounded-lg text-[11px] font-semibold flex items-center gap-1"
                      >
                        <Trash2 size={11} />
                        <span>
                          {lang === 'zh_cn'
                            ? `保留第 1 份，清理其余 (${g.paths.length - 1})`
                            : `Keep 1, Recycle ${g.paths.length - 1}`}
                        </span>
                      </button>
                    </div>
                    <div className="space-y-1">
                      {g.paths.map((p, idx) => (
                        <div key={p} className="flex items-center justify-between gap-2 text-[11px]">
                          <span className="font-mono t2 truncate selectable">
                            {idx === 0 ? '★ ' : '• '}
                            {p}
                          </span>
                          <CopyButton text={p} lang={lang} onCopied={onCopied} />
                        </div>
                      ))}
                    </div>
                  </div>
                ))
              )}
            </div>
          </div>
        )}

        {utilTab === 'locks' && (
          <div className="relative z-10 space-y-3">
            <div className="flex gap-2">
              <input
                value={lockTarget}
                onChange={(e) => setLockTarget(e.target.value)}
                placeholder={lang === 'zh_cn' ? '粘贴被占用无法删除的文件路径…' : 'Paste locked file path…'}
                className="glass-input h-9 flex-1 px-3 rounded-xl text-xs font-mono"
              />
              <button
                type="button"
                disabled={checkingLocks || !lockTarget.trim()}
                onClick={() => void runLockCheck()}
                className="btn-primary h-9 px-4 rounded-xl text-xs font-semibold"
              >
                {checkingLocks ? (lang === 'zh_cn' ? '探测中…' : 'Checking…') : lang === 'zh_cn' ? '探测占用进程' : 'Find Lock Holders'}
              </button>
            </div>
            {locks.length > 0 && (
              <div className="space-y-1.5">
                {locks.map((h) => (
                  <div
                    key={`${h.pid}-${h.process_name}`}
                    className="glass-sub px-3 py-2 rounded-xl flex items-center justify-between text-xs"
                  >
                    <span className="font-semibold t1">
                      {h.process_name} <span className="font-mono t3">PID {h.pid}</span>
                    </span>
                    <span className="t3">{h.app_type}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {utilTab === 'sqlite' && (
          <div className="relative z-10 space-y-3">
            <div className="text-xs t2">
              {lang === 'zh_cn'
                ? '对闲置的 Chrome / VS Code / Cursor / 应用本地 SQLite 数据库先检查文件占用，再执行无损 VACUUM 瘦身，绝不破坏正在写入的库。'
                : 'Checks file locks first and performs lossless SQLite VACUUM compaction on idle databases.'}
            </div>
            <div className="flex gap-2">
              <input
                value={sqliteTarget}
                onChange={(e) => setSqliteTarget(e.target.value)}
                placeholder={lang === 'zh_cn' ? '输入 .db / .sqlite 文件完整路径…' : 'Full path to .db / .sqlite file…'}
                className="glass-input h-9 flex-1 px-3 rounded-xl text-xs font-mono"
              />
              <button
                type="button"
                disabled={vacuuming || !sqliteTarget.trim()}
                onClick={() => void runSqliteVacuum()}
                className="btn-primary h-9 px-4 rounded-xl text-xs font-semibold"
              >
                {vacuuming ? (lang === 'zh_cn' ? '压缩中…' : 'Compacting…') : lang === 'zh_cn' ? '安全无损压缩' : 'Lossless VACUUM'}
              </button>
            </div>
          </div>
        )}
      </LiquidGlassCard>
    </div>
  );
}
