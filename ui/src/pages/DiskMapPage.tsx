import {
  ChevronRight,
  Clock,
  Database,
  FolderOpen,
  HardDrive,
  Lock,
  RefreshCw,
  Search,
  Shield,
  Trash2,
  Upload,
  Zap,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { SegmentedTabs } from '../components/motion/SegmentedTabs';
import { ScanThrottleBar } from '../components/shared/ScanThrottleBar';
import { ActionButton } from '../components/ui/ActionButton';
import { backend, formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type {
  CachedTreemapSnapshot,
  DiskTreemapNode,
  FileLockHolder,
  ScanIntensity,
} from '../types/api';

type DockTab = 'dedup' | 'locks' | 'sqlite';

/** Restrained architectural carbon/violet treemap palette — zero neon rainbow slop */
const TILE_STYLES = [
  { bg: 'rgba(139, 124, 255, 0.16)', border: 'rgba(139, 124, 255, 0.42)', text: 'var(--accent-bright)', bar: 'var(--accent)' },
  { bg: 'rgba(139, 124, 255, 0.09)', border: 'var(--line-strong)', text: 'var(--ink-1)', bar: '#9d8eff' },
  { bg: 'var(--bg-elevated)', border: 'var(--line-strong)', text: 'var(--ink-1)', bar: 'var(--bar-muted-hi)' },
  { bg: 'var(--bg-elevated)', border: 'var(--line)', text: 'var(--ink-2)', bar: 'var(--bar-muted)' },
  { bg: 'var(--bg-code)', border: 'var(--line)', text: 'var(--ink-2)', bar: 'var(--bar-muted)' },
  { bg: 'var(--bg-code)', border: 'var(--line)', text: 'var(--ink-3)', bar: 'var(--bar-muted)' },
];

function isProtectedOsPath(path: string): boolean {
  const norm = path.replace(/\//g, '\\').toLowerCase().trim();
  return (
    norm.endsWith(':\\') ||
    norm.includes('\\windows') ||
    norm.includes('\\program files') ||
    norm === '/' ||
    norm.startsWith('/usr') ||
    norm.startsWith('/etc')
  );
}

function normalizeRootKey(root: string): string {
  const trimmed = root.trim().replace(/\//g, '\\').toLowerCase();
  if (trimmed.length === 2 && trimmed[1] === ':') return `${trimmed}\\`;
  if (trimmed.length === 3 && trimmed[1] === ':' && trimmed[2] === '\\') return trimmed;
  const noTrail = trimmed.replace(/\\+$/, '');
  if (!noTrail) return '/';
  if (noTrail.length === 2 && noTrail[1] === ':') return `${noTrail}\\`;
  return noTrail;
}

function formatDurationMs(ms: number): string {
  if (ms < 1000) return `${Math.max(1, Math.round(ms))}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

function formatRelativeAge(iso: string, isZh: boolean): string {
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return isZh ? '刚刚' : 'just now';
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return isZh ? `${mins} 分钟前` : `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return isZh ? `${hrs} 小时前` : `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  return isZh ? `${days} 天前` : `${days}d ago`;
}

function engineDisplayName(engine: string, isZh: boolean): string {
  if (engine === 'ntfs_mft') return 'NTFS $MFT';
  if (engine === 'parallel_fs') return isZh ? '多线程并行' : 'Parallel Scan';
  return isZh ? '低扰静音' : 'Quiet Scan';
}

export function DiskMapPage() {
  const config = useKuguaStore((s) => s.config);
  const drives = useKuguaStore((s) => s.drives);
  const treemap = useKuguaStore((s) => s.treemap);
  const treemapSnapshot = useKuguaStore((s) => s.treemapSnapshot);
  const treemapSnapshots = useKuguaStore((s) => s.treemapSnapshots);
  const mftAvailable = useKuguaStore((s) => s.mftAvailable);
  const duplicates = useKuguaStore((s) => s.duplicates);
  const activeScanKind = useKuguaStore((s) => s.activeScanKind);
  const scanProgress = useKuguaStore((s) => s.scanProgress);

  const startTreemapScan = useKuguaStore((s) => s.startTreemapScan);
  const selectCachedTreemap = useKuguaStore((s) => s.selectCachedTreemap);
  const startDuplicateScan = useKuguaStore((s) => s.startDuplicateScan);
  const recyclePaths = useKuguaStore((s) => s.recyclePaths);
  const scanControl = useKuguaStore((s) => s.scanControl);
  const pickFolder = useKuguaStore((s) => s.pickFolder);
  const relaunchElevated = useKuguaStore((s) => s.relaunchElevated);
  const showToast = useKuguaStore((s) => s.showToast);

  const [drillStack, setDrillStack] = useState<DiskTreemapNode[]>([]);
  const [dockTab, setDockTab] = useState<DockTab>('dedup');
  const [lockPath, setLockPath] = useState('');
  const [locks, setLocks] = useState<FileLockHolder[]>([]);
  const [lockBusy, setLockBusy] = useState(false);
  const [sqlitePath, setSqlitePath] = useState('');
  const [sqliteBusy, setSqliteBusy] = useState(false);
  const [expandedDup, setExpandedDup] = useState<string | null>(null);

  const lang = config?.language ?? 'zh_cn';
  const isZh = lang !== 'en_us';
  const intensity: ScanIntensity = config?.scan_intensity ?? 'balanced';
  const scanning = activeScanKind === 'treemap' || activeScanKind === 'dedup';

  const currentNode = drillStack.length > 0 ? drillStack[drillStack.length - 1] : treemap;
  const sortedChildren = useMemo(
    () => (currentNode ? [...currentNode.children].sort((a, b) => b.size_bytes - a.size_bytes) : []),
    [currentNode],
  );
  const topFive = sortedChildren.slice(0, 5);
  const totalNodeBytes = Math.max(1, currentNode?.size_bytes ?? 1);
  const breadcrumbs = useMemo(() => (treemap ? [treemap, ...drillStack] : []), [treemap, drillStack]);

  const snapshotByRoot = useMemo(() => {
    const map = new Map<string, CachedTreemapSnapshot>();
    for (const snap of treemapSnapshots) {
      map.set(normalizeRootKey(snap.root), snap);
    }
    return map;
  }, [treemapSnapshots]);

  const activeRootKey = treemapSnapshot ? normalizeRootKey(treemapSnapshot.root) : null;

  const handleAnalyzeRoot = async (root: string) => {
    setDrillStack([]);
    await startTreemapScan(root, intensity);
  };

  const handleSelectSnapshot = (snap: CachedTreemapSnapshot) => {
    setDrillStack([]);
    selectCachedTreemap(snap);
  };

  const handleBrowseCustom = async () => {
    const picked = await pickFolder(isZh ? '选择要分析的目录' : 'Select Folder');
    if (picked) await handleAnalyzeRoot(picked);
  };

  const handleBrowseDedup = async () => {
    const picked = await pickFolder(isZh ? '选择去重扫描目录' : 'Select Folder for BLAKE3 Dedup');
    if (picked) await startDuplicateScan(picked, 1024 * 1024, intensity);
  };

  return (
    <div className="space-y-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? '磁盘空间热力分析' : 'Disk Space Analysis'}
          </h1>
          <p className="mt-0.5 text-[12px] text-[var(--ink-3)]">
            {isZh
              ? '本地快照秒开 · 可控并行扫描 · BLAKE3 去重、文件占用雷达与 SQLite 压缩'
              : 'Instant cached snapshots · Parallel throttled scan · BLAKE3 dedup, locks & SQLite vacuum'}
          </p>
        </div>

        {mftAvailable ? (
          <span className="qc-badge qc-badge-ok">
            <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
            {isZh ? 'NTFS $MFT 秒扫引擎已就绪' : 'NTFS $MFT Engine Ready'}
          </span>
        ) : (
          <button
            type="button"
            onClick={() => void relaunchElevated()}
            title={
              isZh
                ? '以管理员权限重启以直读 NTFS $MFT 主文件表（整盘 3～6 秒）'
                : 'Relaunch as Administrator for direct 3-6s NTFS $MFT volume scanning'
            }
            className="qc-badge qc-badge-warn cursor-pointer transition-opacity hover:opacity-90"
          >
            <Zap className="h-3 w-3" />
            {isZh ? '标准并行引擎 · 点此提权开启 $MFT 秒扫' : 'Standard Engine · Elevate for $MFT Turbo'}
          </button>
        )}
      </div>

      {/* Unified 3-Col Drive Strip */}
      <section className="qc-panel grid grid-cols-1 divide-y divide-[var(--line)] overflow-hidden md:grid-cols-3 md:divide-x md:divide-y-0">
        {drives.slice(0, 2).map((drv, idx) => {
          const usedPct = drv.total_bytes > 0 ? Math.round((drv.used_bytes / drv.total_bytes) * 100) : 0;
          const cached = snapshotByRoot.get(normalizeRootKey(drv.root));
          const isCurrent = activeRootKey !== null && activeRootKey === normalizeRootKey(drv.root);
          return (
            <div key={drv.root} className="flex flex-col justify-between gap-3 p-4">
              <div className="flex items-center justify-between gap-2">
                <span className="flex min-w-0 items-center gap-2 text-[12.5px] font-semibold text-[var(--ink-1)]">
                  <HardDrive className="h-3.5 w-3.5 shrink-0 text-[var(--ink-3)]" />
                  <span className="truncate">{drv.root}</span>
                  {cached && (
                    <span className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 font-mono text-[10px] font-normal text-[var(--ink-3)]">
                      {formatRelativeAge(cached.scanned_at, isZh)} · {formatDurationMs(cached.elapsed_ms)}
                    </span>
                  )}
                </span>
                <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                  {usedPct}% · {drv.file_system}
                </span>
              </div>

              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="tabular-nums font-mono text-[13px] font-semibold text-[var(--ink-1)]">
                    {formatBytes(drv.used_bytes)} <span className="text-[var(--ink-3)]">/ {formatBytes(drv.total_bytes)}</span>
                  </span>
                  <div className="flex items-center gap-1.5">
                    {cached && !isCurrent && (
                      <ActionButton
                        variant="subtle"
                        size="xs"
                        onClick={() => handleSelectSnapshot(cached)}
                      >
                        {isZh ? '秒开' : 'Open'}
                      </ActionButton>
                    )}
                    <ActionButton
                      variant={idx === 0 && !cached ? 'stark' : 'subtle'}
                      size="xs"
                      icon={cached ? <RefreshCw className="h-3 w-3" /> : undefined}
                      onClick={() => void handleAnalyzeRoot(drv.root)}
                    >
                      {cached
                        ? isZh
                          ? '刷新'
                          : 'Rescan'
                        : idx === 0
                          ? isZh
                            ? '一键分析'
                            : 'Analyze'
                          : isZh
                            ? '扫描'
                            : 'Scan'}
                    </ActionButton>
                  </div>
                </div>
                <div className="h-[4px] w-full overflow-hidden rounded-full bg-[var(--bg-track)]">
                  <div
                    className="h-full rounded-full"
                    style={{
                      width: `${usedPct}%`,
                      background: isCurrent || idx === 0 ? 'var(--accent)' : 'var(--bar-muted-hi)',
                    }}
                  />
                </div>
              </div>
            </div>
          );
        })}

        <div className="flex flex-col justify-between gap-3 p-4">
          <div className="flex items-center gap-2 text-[12.5px] font-semibold text-[var(--ink-1)]">
            <FolderOpen className="h-3.5 w-3.5 text-[var(--ink-3)]" />
            <span>{isZh ? '自定义目录分析' : 'Custom Folder'}</span>
          </div>
          <div className="flex items-center justify-between gap-3">
            <span className="text-[11.5px] text-[var(--ink-3)]">
              {isZh ? '选择任意文件夹按需定位大文件' : 'Inspect any directory on demand'}
            </span>
            <ActionButton
              variant="subtle"
              size="xs"
              icon={<FolderOpen className="h-3 w-3" />}
              onClick={() => void handleBrowseCustom()}
            >
              {isZh ? '浏览目录' : 'Browse'}
            </ActionButton>
          </div>
        </div>
      </section>

      {/* Throttle Control */}
      <section className="qc-panel px-4 py-2.5">
        <ScanThrottleBar
          id="diskmap-intensity-qc"
          lang={lang}
          intensity={intensity}
          onIntensityChange={(next) => void scanControl('set_intensity', next)}
          scanning={scanning}
          progress={scanProgress}
          onPauseResume={() => void scanControl(scanProgress?.paused ? 'resume' : 'pause')}
          onCancel={() => void scanControl('cancel')}
        />
      </section>

      {/* Middle Split: Treemap Matrix + Top 5 Directories */}
      <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-12">
        <section className="qc-panel p-4 lg:col-span-7">
          {treemapSnapshot && (
            <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-[var(--ink-3)]">
              <div className="flex flex-wrap items-center gap-2">
                <span className="inline-flex items-center gap-1 rounded-[5px] border border-[var(--line)] bg-[var(--bg-elevated)] px-2 py-0.5 font-mono text-[10.5px] text-[var(--ink-2)]">
                  <Clock className="h-3 w-3 text-[var(--accent-bright)]" />
                  {isZh ? '上次扫描' : 'Cached'} {formatRelativeAge(treemapSnapshot.scanned_at, isZh)} ·{' '}
                  {engineDisplayName(treemapSnapshot.engine, isZh)} ({formatDurationMs(treemapSnapshot.elapsed_ms)})
                </span>
                {treemapSnapshots.length > 1 && (
                  <div className="flex flex-wrap items-center gap-1">
                    {treemapSnapshots.slice(0, 4).map((snap) => {
                      const active = normalizeRootKey(snap.root) === activeRootKey;
                      return (
                        <button
                          key={snap.root}
                          type="button"
                          onClick={() => handleSelectSnapshot(snap)}
                          className={cn(
                            'cursor-pointer rounded-[5px] border px-1.5 py-0.5 font-mono text-[10px] transition-colors',
                            active
                              ? 'border-[var(--accent)] bg-[var(--accent-soft)] text-[var(--accent-bright)]'
                              : 'border-[var(--line)] bg-[var(--bg-code)] text-[var(--ink-3)] hover:text-[var(--ink-1)]',
                          )}
                        >
                          {snap.tree.name}
                        </button>
                      );
                    })}
                  </div>
                )}
              </div>
              <button
                type="button"
                disabled={scanning}
                onClick={() => void handleAnalyzeRoot(treemapSnapshot.root)}
                className="inline-flex cursor-pointer items-center gap-1 rounded-[5px] border border-[var(--line)] bg-[var(--bg-elevated)] px-2 py-0.5 text-[11px] text-[var(--ink-2)] transition-colors hover:border-[var(--accent)] hover:text-[var(--ink-1)] disabled:opacity-50"
              >
                <RefreshCw className={cn('h-3 w-3', scanning && 'animate-spin')} />
                {isZh ? '重新扫描' : 'Rescan'}
              </button>
            </div>
          )}

          <div className="mb-3 flex flex-wrap items-center gap-1 rounded-[7px] border border-[var(--line)] bg-[var(--bg-code)] px-3 py-1.5 font-mono text-[11.5px]">
            {breadcrumbs.length === 0 ? (
              <span className="text-[var(--ink-3)]">
                {isZh ? '点击上方磁盘「一键分析」或浏览文件夹生成空间分布矩阵（扫描后自动缓存秒开）' : 'Click Analyze above to build space matrix (auto-cached for instant reopen)'}
              </span>
            ) : (
              breadcrumbs.map((node, idx) => (
                <button
                  key={`${node.path}-${idx}`}
                  type="button"
                  onClick={() => setDrillStack(idx === 0 ? [] : drillStack.slice(0, idx))}
                  className={cn(
                    'inline-flex cursor-pointer items-center gap-1 transition-colors',
                    idx === breadcrumbs.length - 1
                      ? 'font-semibold text-[var(--ink-1)]'
                      : 'text-[var(--ink-3)] hover:text-[var(--accent-bright)]',
                  )}
                >
                  {idx > 0 && <ChevronRight className="h-3 w-3 text-[var(--ink-muted)]" />}
                  <span>{node.name}</span>
                </button>
              ))
            )}
          </div>

          {sortedChildren.length === 0 ? (
            <div className="flex h-[264px] flex-col items-center justify-center rounded-[8px] border border-dashed border-[var(--line)] bg-[var(--bg-code)] p-6 text-center">
              <HardDrive className="mb-2 h-6 w-6 text-[var(--ink-3)]" />
              <div className="text-[13px] font-medium text-[var(--ink-1)]">
                {isZh ? '等待空间扫描' : 'Ready to Analyze'}
              </div>
              {drives[0] && (
                <div className="mt-3">
                  <ActionButton variant="stark" size="sm" onClick={() => void handleAnalyzeRoot(drives[0].root)}>
                    {isZh ? `分析 ${drives[0].root}` : `Analyze ${drives[0].root}`}
                  </ActionButton>
                </div>
              )}
            </div>
          ) : (
            <div className="grid h-[264px] grid-cols-12 grid-rows-6 gap-2">
              {sortedChildren.slice(0, 6).map((child, idx) => {
                const st = TILE_STYLES[idx % TILE_STYLES.length];
                const span =
                  idx === 0
                    ? 'col-span-5 row-span-6'
                    : idx === 1
                      ? 'col-span-4 row-span-3'
                      : idx === 2
                        ? 'col-span-3 row-span-3'
                        : idx === 3
                          ? 'col-span-3 row-span-3'
                          : idx === 4
                            ? 'col-span-2 row-span-3'
                            : 'col-span-2 row-span-3';
                const canDrill = child.is_dir && child.children.length > 0;
                return (
                  <button
                    key={child.path}
                    type="button"
                    onClick={() => {
                      if (canDrill) setDrillStack((s) => [...s, child]);
                    }}
                    className={cn(
                      'flex flex-col justify-between overflow-hidden rounded-[8px] p-3 text-left transition-colors hover:border-[var(--accent)]',
                      span,
                      canDrill ? 'cursor-pointer' : 'cursor-default',
                    )}
                    style={{ background: st.bg, border: `1px solid ${st.border}` }}
                  >
                    <div className="min-w-0">
                      <div className="truncate text-[12.5px] font-semibold text-[var(--ink-1)]">
                        {child.name}
                      </div>
                      <div className="tabular-nums mt-0.5 font-mono text-[13px] font-semibold" style={{ color: st.text }}>
                        {formatBytes(child.size_bytes)}
                      </div>
                    </div>
                    <div className="truncate font-mono text-[10px] text-[var(--ink-3)]">
                      {child.file_count.toLocaleString()} {isZh ? '文件' : 'files'}
                    </div>
                  </button>
                );
              })}
            </div>
          )}
        </section>

        <section className="qc-panel p-4 lg:col-span-5">
          <div className="mb-3 text-[12.5px] font-semibold text-[var(--ink-1)]">
            {isZh ? '高占用目录排行 Top 5' : 'Top 5 Space Consumers'}
          </div>

          {topFive.length === 0 ? (
            <div className="flex h-[256px] items-center justify-center text-[12px] text-[var(--ink-3)]">
              {isZh ? '分析完成后在此列出 Top 5 高占用目录' : 'Top 5 folders appear after analysis'}
            </div>
          ) : (
            <div className="space-y-3">
              {topFive.map((item, idx) => {
                const st = TILE_STYLES[idx % TILE_STYLES.length];
                const pct = Math.min(100, (item.size_bytes / totalNodeBytes) * 100);
                const locked = isProtectedOsPath(item.path);
                return (
                  <div key={item.path} className="space-y-1.5">
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                          0{idx + 1}
                        </span>
                        <span title={item.path} className="truncate font-mono text-[11.5px] text-[var(--ink-1)]">
                          {item.path}
                        </span>
                      </div>
                      <div className="flex shrink-0 items-center gap-2">
                        <span className="tabular-nums font-mono text-[11.5px] font-semibold text-[var(--ink-1)]">
                          {formatBytes(item.size_bytes)}
                        </span>
                        {locked ? (
                          <Shield className="h-3.5 w-3.5 text-[var(--ink-muted)]" />
                        ) : (
                          <button
                            type="button"
                            title={isZh ? '安全移入回收站' : 'Send to Recycle Bin'}
                            onClick={() => void recyclePaths([item.path], 'diskmap.direct_recycle')}
                            className="flex h-6 w-6 cursor-pointer items-center justify-center rounded-[5px] border border-[var(--line)] bg-[var(--bg-elevated)] text-[var(--ink-3)] hover:border-[var(--danger-border)] hover:text-[var(--danger)]"
                          >
                            <Trash2 className="h-3 w-3" />
                          </button>
                        )}
                      </div>
                    </div>
                    <div className="flex items-center gap-2 pl-6">
                      <div className="h-[4px] flex-1 overflow-hidden rounded-full bg-[var(--bg-track)]">
                        <div className="h-full rounded-full" style={{ width: `${Math.max(4, pct)}%`, background: st.bar }} />
                      </div>
                      <span className="tabular-nums w-9 text-right font-mono text-[10.5px] text-[var(--ink-3)]">
                        {pct.toFixed(1)}%
                      </span>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      </div>

      {/* Bottom Tool Dock */}
      <section className="qc-panel p-4">
        <SegmentedTabs<DockTab>
          id="diskmap-dock-qc"
          variant="underline"
          value={dockTab}
          onChange={setDockTab}
          options={[
            { value: 'dedup', label: isZh ? 'BLAKE3 重复文件查找' : 'BLAKE3 Duplicates', badge: duplicates.length },
            { value: 'locks', label: isZh ? '文件占用雷达' : 'File Lock Radar' },
            { value: 'sqlite', label: isZh ? 'SQLite 无损压缩' : 'SQLite Vacuum' },
          ]}
        />

        <div className="mt-3.5">
          {dockTab === 'dedup' && (
            <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-12">
              <button
                type="button"
                onClick={() => void handleBrowseDedup()}
                className="flex cursor-pointer flex-col items-center justify-center gap-1.5 rounded-[9px] border border-dashed border-[var(--line-strong)] bg-[var(--bg-code)] p-4 text-center transition-colors hover:border-[var(--accent)] lg:col-span-4"
              >
                <Upload className="h-5 w-5 text-[var(--accent-bright)]" />
                <div className="text-[12.5px] font-medium text-[var(--ink-1)]">
                  {isZh ? '选择目录执行 BLAKE3 去重' : 'Select Folder for BLAKE3 Dedup'}
                </div>
                <div className="text-[11px] text-[var(--ink-3)]">
                  {isZh ? '大小预筛 + BLAKE3 哈希零误删比对' : 'Size pre-filter + BLAKE3 hash verification'}
                </div>
              </button>

              <div className="space-y-2 lg:col-span-8">
                {duplicates.length === 0 ? (
                  <div className="flex h-full min-h-[96px] items-center justify-center rounded-[9px] border border-[var(--line)] bg-[var(--bg-code)] px-4 text-[12px] text-[var(--ink-3)]">
                    {isZh ? '选择下载、模型或项目目录查找完全一致的重复大文件，保留 1 份回收其余副本' : 'Scan folders for identical duplicate files'}
                  </div>
                ) : (
                  duplicates.slice(0, 6).map((grp) => {
                    const firstName = grp.paths[0]?.split(/[\\/]/).pop() ?? grp.hash_hex.slice(0, 10);
                    const open = expandedDup === grp.hash_hex;
                    return (
                      <div key={grp.hash_hex} className="qc-inset px-3.5 py-2.5">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="min-w-0 flex-1 text-[12.5px]">
                            <span className="font-medium text-[var(--ink-1)]">{firstName}</span>
                            <span className="tabular-nums mx-2 font-mono text-[11.5px] font-semibold text-[var(--accent-bright)]">
                              {formatBytes(grp.wasted_bytes)}
                            </span>
                            <span className="text-[11px] text-[var(--ink-3)]">
                              {grp.paths.length} {isZh ? '份' : 'copies'}
                            </span>
                          </div>
                          <div className="flex items-center gap-1.5">
                            <ActionButton
                              size="xs"
                              variant="subtle"
                              icon={<Trash2 className="h-3 w-3" />}
                              onClick={() => void recyclePaths(grp.paths.slice(1), 'dedup.blake3_keep_one')}
                            >
                              {isZh ? '保留 1 份' : 'Keep 1'}
                            </ActionButton>
                            <ActionButton
                              size="xs"
                              variant="subtle"
                              onClick={() => setExpandedDup(open ? null : grp.hash_hex)}
                            >
                              {open ? (isZh ? '收起' : 'Hide') : isZh ? '路径' : 'Paths'}
                            </ActionButton>
                          </div>
                        </div>
                        {open && (
                          <div className="mt-2 space-y-1 border-t border-[var(--line)] pt-2 font-mono text-[10.5px] text-[var(--ink-3)]">
                            {grp.paths.map((p, idx) => (
                              <div key={p} className="truncate">
                                {idx === 0 ? '[KEEP] ' : '[DUP]  '}
                                {p}
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  })
                )}
              </div>
            </div>
          )}

          {dockTab === 'locks' && (
            <div className="space-y-3">
              <div className="flex flex-wrap gap-2">
                <input
                  id="diskmap-lock-path"
                  name="lockPath"
                  type="text"
                  value={lockPath}
                  onChange={(e) => setLockPath(e.target.value)}
                  placeholder={isZh ? '输入被占用的文件完整路径...' : 'Enter full path of locked file...'}
                  className="qc-input h-8 flex-1 px-3"
                />
                <ActionButton
                  variant="stark"
                  size="sm"
                  state={lockBusy ? 'loading' : 'idle'}
                  icon={<Search className="h-3.5 w-3.5" />}
                  onClick={async () => {
                    if (!lockPath.trim()) return;
                    setLockBusy(true);
                    try {
                      const res = await backend.findFileLocks(lockPath.trim());
                      setLocks(res);
                      showToast(
                        res.length
                          ? isZh
                            ? `发现 ${res.length} 个占用进程`
                            : `Found ${res.length} lock holders`
                          : isZh
                            ? '未发现占用进程'
                            : 'No locks found',
                        'info',
                      );
                    } catch (err) {
                      showToast(String(err), 'warn');
                    } finally {
                      setLockBusy(false);
                    }
                  }}
                >
                  {isZh ? '查找占用进程' : 'Find Locks'}
                </ActionButton>
              </div>
              {locks.length > 0 && (
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {locks.map((l) => (
                    <div key={l.pid} className="qc-inset flex items-center justify-between px-3 py-2 text-[12px]">
                      <span className="flex items-center gap-2 font-medium text-[var(--ink-1)]">
                        <Lock className="h-3.5 w-3.5 text-[var(--warn)]" />
                        {l.process_name} (PID {l.pid})
                      </span>
                      <span className="font-mono text-[11px] text-[var(--ink-3)]">{l.app_type}</span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}

          {dockTab === 'sqlite' && (
            <div className="flex flex-wrap gap-2">
              <input
                id="diskmap-sqlite-path"
                name="sqlitePath"
                type="text"
                value={sqlitePath}
                onChange={(e) => setSqlitePath(e.target.value)}
                placeholder={isZh ? '输入 SQLite 数据库路径（如 History / state.vscdb）...' : 'Enter SQLite path...'}
                className="qc-input h-8 flex-1 px-3"
              />
              <ActionButton
                variant="stark"
                size="sm"
                state={sqliteBusy ? 'loading' : 'idle'}
                icon={<Database className="h-3.5 w-3.5" />}
                onClick={async () => {
                  if (!sqlitePath.trim()) return;
                  setSqliteBusy(true);
                  try {
                    const rep = await backend.vacuumSqlite(sqlitePath.trim());
                    showToast(
                      isZh
                        ? `SQLite VACUUM 完成，无损回收 ${formatBytes(rep.total_bytes_reclaimed)}`
                        : `Reclaimed ${formatBytes(rep.total_bytes_reclaimed)}`,
                      'success',
                    );
                  } catch (err) {
                    showToast(String(err), 'warn');
                  } finally {
                    setSqliteBusy(false);
                  }
                }}
              >
                {isZh ? '无损 VACUUM' : 'Lossless VACUUM'}
              </ActionButton>
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
