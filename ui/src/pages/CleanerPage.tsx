import { useMemo, useState } from 'react';
import NumberFlow from '@number-flow/react';
import {
  CheckSquare,
  HardDrive,
  Loader2,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Square,
  Terminal,
  Trash2,
  AlertTriangle,
} from 'lucide-react';
import {
  CopyButton,
  LiquidGlassCard,
  ScanControlBar,
  SegmentedControl,
} from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { formatBytes } from '../lib/bridge';
import type {
  CleanupCandidate,
  CleanupCategory,
  ScanIntensity,
  ScanProgress,
  StorageSenseItem,
  UiTheme,
  UueiPulseConfig,
  WslVhdxInfo,
} from '../types/api';

type CatFilter = 'all' | 'ai' | 'dev' | 'sys' | 'other';

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;

function bucketOf(cat: CleanupCategory): Exclude<CatFilter, 'all'> {
  if (cat === 'ai_cache' || cat === 'ai_model' || cat === 'ai_ide') return 'ai';
  if (cat === 'dev_cache' || cat === 'dev_artifacts') return 'dev';
  if (cat === 'system_temp' || cat === 'storage_sense') return 'sys';
  return 'other';
}

export function CleanerPage({
  config,
  candidates,
  wslVhdx,
  storageSense,
  scanning,
  scanProgress,
  theme,
  onIntensityChange,
  onStartScan,
  onPauseToggle,
  onCancelScan,
  onExecuteCleanup,
  onRunStorageSense,
  onCopied,
}: {
  config: UueiPulseConfig;
  candidates: CleanupCandidate[];
  wslVhdx: WslVhdxInfo[];
  storageSense: StorageSenseItem[];
  scanning: boolean;
  scanProgress: ScanProgress;
  theme: UiTheme;
  onIntensityChange: (next: ScanIntensity) => void;
  onStartScan: (intensity: ScanIntensity) => Promise<void>;
  onPauseToggle: () => Promise<void>;
  onCancelScan: () => Promise<void>;
  onExecuteCleanup: (items: CleanupCandidate[], dryRun: boolean) => Promise<void>;
  onRunStorageSense: (item: StorageSenseItem) => Promise<void>;
  onCopied: () => void;
}) {
  const lang = config.language;
  const [catFilter, setCatFilter] = useState<CatFilter>('all');
  const [selectedMap, setSelectedMap] = useState<Record<string, boolean>>({});
  const [cleaning, setCleaning] = useState(false);

  const isSelected = (c: CleanupCandidate) =>
    selectedMap[c.id] !== undefined ? selectedMap[c.id] : c.selected_by_default;

  const filtered = useMemo(() => {
    if (catFilter === 'all') return candidates;
    return candidates.filter((c) => bucketOf(c.category) === catFilter);
  }, [candidates, catFilter]);

  const totals = useMemo(() => {
    let ai = 0;
    let dev = 0;
    let sys = 0;
    let other = 0;
    let selBytes = 0;
    let selCount = 0;
    for (const c of candidates) {
      const b = bucketOf(c.category);
      if (b === 'ai') ai += c.estimated_bytes;
      else if (b === 'dev') dev += c.estimated_bytes;
      else if (b === 'sys') sys += c.estimated_bytes;
      else other += c.estimated_bytes;
      if (isSelected(c)) {
        selBytes += c.estimated_bytes;
        selCount += 1;
      }
    }
    const all = ai + dev + sys + other;
    return { ai, dev, sys, other, all, selBytes, selCount };
  }, [candidates, selectedMap]);

  const selectedCandidates = useMemo(
    () => candidates.filter((c) => isSelected(c)),
    [candidates, selectedMap],
  );

  const toggleItem = (c: CleanupCandidate) => {
    const next = !isSelected(c);
    setSelectedMap((prev) => ({ ...prev, [c.id]: next }));
  };

  const selectAllSafe = () => {
    const next: Record<string, boolean> = {};
    for (const c of candidates) {
      next[c.id] = c.risk === 'safe' && !c.git_dirty;
    }
    setSelectedMap(next);
  };

  const clearSelection = () => {
    const next: Record<string, boolean> = {};
    for (const c of candidates) {
      next[c.id] = false;
    }
    setSelectedMap(next);
  };

  const runBatch = async (items: CleanupCandidate[], dryRun: boolean, e: React.MouseEvent) => {
    if (cleaning || items.length === 0) return;
    fireClickSpark(e.clientX, e.clientY, theme);
    setCleaning(true);
    try {
      await onExecuteCleanup(items, dryRun);
    } finally {
      setCleaning(false);
    }
  };

  const useGib = totals.selBytes >= GIB || totals.all >= GIB;
  const heroVal = Number((totals.selBytes / (useGib ? GIB : MIB)).toFixed(useGib ? 2 : 1));
  const heroUnit = useGib ? 'GiB' : 'MiB';
  const denom = Math.max(1, totals.all);

  return (
    <div className="space-y-4">
      {/* Top Hero: Reclaimable Total + 4-Category Bar + Controllable Scan Bar */}
      <LiquidGlassCard beam className="p-5 space-y-4">
        <div className="relative z-10 flex flex-col lg:flex-row lg:items-center justify-between gap-4">
          <div className="space-y-1">
            <div className="flex items-center gap-2 text-xs font-medium t3">
              <span>{lang === 'zh_cn' ? '已选可直接清理空间' : 'Selected Reclaimable Space'}</span>
              <span
                className="px-2 py-0.5 rounded-full text-[11px] bg-emerald-500/15 border border-emerald-500/35 flex items-center gap-1"
                style={{ color: 'var(--accent-emerald)' }}
              >
                <ShieldCheck size={11} />
                {config.cleanup.recycle_bin_first
                  ? lang === 'zh_cn'
                    ? '回收站优先 · 可随时还原'
                    : 'Recycle Bin First'
                  : lang === 'zh_cn'
                    ? '自定义清理策略'
                    : 'Custom Policy'}
              </span>
            </div>

            <div className="flex items-baseline gap-2.5">
              <div className="text-[36px] leading-none font-bold font-mono t1 flex items-baseline">
                <NumberFlow
                  value={heroVal}
                  format={{ minimumFractionDigits: useGib ? 2 : 1, maximumFractionDigits: useGib ? 2 : 1 }}
                />
                <span className="text-lg ml-1.5 font-semibold" style={{ color: 'var(--accent-blue)' }}>
                  {heroUnit}
                </span>
              </div>
              <span className="text-xs t3 font-mono">
                {lang === 'zh_cn'
                  ? `已选 ${totals.selCount} / ${candidates.length} 项 · 扫描总计 ${formatBytes(totals.all)}`
                  : `${totals.selCount} / ${candidates.length} selected · ${formatBytes(totals.all)} total`}
              </span>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              disabled={scanning}
              onClick={(e) => {
                fireClickSpark(e.clientX, e.clientY, theme);
                void onStartScan(config.scan_intensity);
              }}
              className="btn-glass h-10 px-3.5 rounded-xl text-xs font-semibold flex items-center gap-1.5"
            >
              <RefreshCw size={14} className={scanning ? 'animate-spin' : ''} />
              <span>{scanning ? (lang === 'zh_cn' ? '扫描中…' : 'Scanning…') : lang === 'zh_cn' ? '可控扫描' : 'Scan Now'}</span>
            </button>

            <button
              type="button"
              disabled={cleaning || selectedCandidates.length === 0}
              onClick={(e) => void runBatch(selectedCandidates, true, e)}
              className="btn-glass h-10 px-3.5 rounded-xl text-xs font-medium"
            >
              {lang === 'zh_cn' ? '预演 Dry-Run' : 'Dry-Run'}
            </button>

            <button
              type="button"
              disabled={cleaning || selectedCandidates.length === 0}
              onClick={(e) => void runBatch(selectedCandidates, false, e)}
              className="btn-primary shimmer-bar h-10 px-4 rounded-xl text-xs font-semibold flex items-center gap-1.5"
            >
              {cleaning ? <Loader2 size={14} className="animate-spin" /> : <Trash2 size={14} />}
              <span>
                {lang === 'zh_cn'
                  ? `立即清理已选 (${totals.selCount})`
                  : `Clean Selected (${totals.selCount})`}
              </span>
            </button>
          </div>
        </div>

        {/* 4-Category Visual Breakdown Bar */}
        <div className="relative z-10 space-y-2">
          <div className="h-2.5 rounded-full overflow-hidden flex gap-0.5 p-0.5" style={{ background: 'var(--track-bg)' }}>
            {totals.all === 0 ? (
              <div className="w-full rounded-full opacity-35 bg-sky-400" />
            ) : (
              <>
                {totals.ai > 0 && (
                  <div
                    style={{ width: `${(totals.ai / denom) * 100}%` }}
                    className="bg-gradient-to-r from-sky-500 to-blue-500 rounded-l-full"
                  />
                )}
                {totals.dev > 0 && (
                  <div
                    style={{ width: `${(totals.dev / denom) * 100}%` }}
                    className="bg-gradient-to-r from-indigo-500 to-violet-500"
                  />
                )}
                {totals.sys > 0 && (
                  <div
                    style={{ width: `${(totals.sys / denom) * 100}%` }}
                    className="bg-gradient-to-r from-emerald-500 to-teal-400"
                  />
                )}
                {totals.other > 0 && (
                  <div
                    style={{ width: `${(totals.other / denom) * 100}%` }}
                    className="bg-gradient-to-r from-amber-500 to-orange-400 rounded-r-full"
                  />
                )}
              </>
            )}
          </div>
          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2 text-[11px]">
            {[
              { label: lang === 'zh_cn' ? 'AI 与模型缓存' : 'AI & Models', bytes: totals.ai, dot: '#38BDF8' },
              { label: lang === 'zh_cn' ? '开发与依赖缓存' : 'Dev & Build', bytes: totals.dev, dot: '#818CF8' },
              { label: lang === 'zh_cn' ? '系统与临时目录' : 'System Temp', bytes: totals.sys, dot: '#10B981' },
              { label: lang === 'zh_cn' ? '容器 / 扩展规则' : 'WSL & Rules', bytes: totals.other, dot: '#F59E0B' },
            ].map((leg) => (
              <div key={leg.label} className="glass-sub px-2.5 py-1.5 rounded-xl flex items-center justify-between gap-2">
                <span className="flex items-center gap-1.5 t2 truncate">
                  <span className="w-2 h-2 rounded-full shrink-0" style={{ background: leg.dot }} />
                  <span className="truncate">{leg.label}</span>
                </span>
                <span className="font-mono font-semibold t1 shrink-0">{formatBytes(leg.bytes)}</span>
              </div>
            ))}
          </div>
        </div>

        {/* Shared Controllable Scan Intensity + Streaming Progress + Pause / Instant Cancel */}
        <div className="relative z-10 pt-2 border-t" style={{ borderColor: 'var(--glass-border)' }}>
          <ScanControlBar
            id="cleaner-scan-intensity"
            lang={lang}
            intensity={config.scan_intensity}
            running={scanning}
            progress={scanProgress}
            idleHint={
              candidates.length > 0
                ? lang === 'zh_cn'
                  ? `上次扫描发现 ${candidates.length} 个可安全清理目标 · 可随时切换低扰静音/平衡/极速强度并秒停`
                  : `Last scan found ${candidates.length} candidate(s) · Switch intensity or cancel instantly anytime`
                : lang === 'zh_cn'
                  ? '点击「可控扫描」启动低扰空间探测：默认 1 线程低 IO 优先级，绝不拉满 CPU 与硬盘'
                  : 'Click Scan Now to start low-IO cleanup discovery — 1 thread background I/O by default'
            }
            onIntensityChange={onIntensityChange}
            onPauseToggle={() => void onPauseToggle()}
            onCancel={() => void onCancelScan()}
          />
        </div>
      </LiquidGlassCard>

      {/* Filter & Candidate List */}
      <LiquidGlassCard className="p-4 space-y-3">
        <div className="relative z-10 flex flex-wrap items-center justify-between gap-2.5">
          <SegmentedControl<CatFilter>
            id="cleaner-cat-filter"
            value={catFilter}
            onChange={setCatFilter}
            options={[
              { value: 'all', label: `${lang === 'zh_cn' ? '全部' : 'All'} (${candidates.length})` },
              { value: 'ai', label: lang === 'zh_cn' ? 'AI / 模型' : 'AI & Models' },
              { value: 'dev', label: lang === 'zh_cn' ? '开发缓存' : 'Dev Cache' },
              { value: 'sys', label: lang === 'zh_cn' ? '系统临时' : 'System' },
              { value: 'other', label: lang === 'zh_cn' ? '其他规则' : 'Other' },
            ]}
          />
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={selectAllSafe}
              className="btn-glass px-2.5 py-1 rounded-xl text-xs font-medium flex items-center gap-1"
            >
              <CheckSquare size={12} />
              <span>{lang === 'zh_cn' ? '全选安全项' : 'Select Safe'}</span>
            </button>
            <button
              type="button"
              onClick={clearSelection}
              className="btn-glass px-2.5 py-1 rounded-xl text-xs font-medium flex items-center gap-1"
            >
              <Square size={12} />
              <span>{lang === 'zh_cn' ? '取消全选' : 'Clear'}</span>
            </button>
          </div>
        </div>

        <div className="relative z-10 space-y-2 max-h-[380px] overflow-y-auto pr-1">
          {filtered.length === 0 ? (
            <div className="glass-sub py-10 px-4 rounded-2xl text-center space-y-2">
              <Sparkles size={22} className="mx-auto" style={{ color: 'var(--accent-blue)' }} />
              <div className="text-sm font-semibold t1">
                {candidates.length === 0
                  ? lang === 'zh_cn'
                    ? '尚未扫描或当前无待清理缓存'
                    : 'No cleanup candidates yet'
                  : lang === 'zh_cn'
                    ? '该分类下暂无可清理项'
                    : 'No candidates in this category'}
              </div>
              <div className="text-xs t3">
                {lang === 'zh_cn'
                  ? '点击上方「可控扫描」按钮，按低扰静音模式安全探测 AI / 开发 / 系统缓存目录。'
                  : 'Click Scan Now above to safely discover AI, developer, and system caches.'}
              </div>
            </div>
          ) : (
            filtered.map((c) => {
              const checked = isSelected(c);
              return (
                <div
                  key={c.id}
                  onClick={() => toggleItem(c)}
                  className={`glass-sub p-3.5 rounded-2xl flex flex-col sm:flex-row sm:items-center justify-between gap-3 cursor-pointer transition ${
                    checked ? 'ring-1 ring-sky-400/50' : ''
                  }`}
                >
                  <div className="flex items-start gap-3 min-w-0 flex-1">
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => toggleItem(c)}
                      onClick={(e) => e.stopPropagation()}
                      className="mt-1 w-4 h-4 accent-sky-500 rounded cursor-pointer shrink-0"
                    />
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[13.5px] font-semibold t1">
                          {lang === 'zh_cn' ? c.title_zh : c.title_en}
                        </span>
                        <span
                          className={`px-2 py-0.5 rounded-full text-[10px] font-medium border ${
                            c.risk === 'safe'
                              ? 'bg-emerald-500/15 border-emerald-500/35'
                              : 'bg-amber-500/15 border-amber-500/35'
                          }`}
                          style={{
                            color: c.risk === 'safe' ? 'var(--accent-emerald)' : 'var(--accent-amber)',
                          }}
                        >
                          {c.risk === 'safe'
                            ? lang === 'zh_cn'
                              ? '安全推荐'
                              : 'Safe'
                            : lang === 'zh_cn'
                              ? '建议复核'
                              : 'Review'}
                        </span>
                        {c.git_dirty && (
                          <span
                            className="px-2 py-0.5 rounded-full text-[10px] font-medium bg-rose-500/15 border border-rose-500/35 flex items-center gap-1"
                            style={{ color: 'var(--accent-rose)' }}
                          >
                            <AlertTriangle size={10} />
                            {lang === 'zh_cn' ? 'Git 未提交改动' : 'Git Dirty'}
                          </span>
                        )}
                        {c.idle_days > 0 && (
                          <span className="text-[10px] t3 font-mono">
                            {lang === 'zh_cn' ? `静置 ${c.idle_days} 天` : `Idle ${c.idle_days}d`}
                          </span>
                        )}
                      </div>
                      <div className="text-xs t2 leading-relaxed">
                        {lang === 'zh_cn' ? c.reason_zh : c.reason_en}
                      </div>
                      <div className="flex items-center gap-2">
                        <span className="text-[11px] font-mono t3 truncate selectable">{c.path}</span>
                        <CopyButton text={c.path} lang={lang} onCopied={onCopied} />
                      </div>
                    </div>
                  </div>

                  <div
                    className="flex items-center justify-end gap-3 shrink-0 pl-7 sm:pl-0"
                    onClick={(e) => e.stopPropagation()}
                  >
                    <div className="text-right">
                      <div className="text-sm font-bold font-mono t1">{formatBytes(c.estimated_bytes)}</div>
                      <div className="text-[10px] t3">
                        {c.use_recycle_bin
                          ? lang === 'zh_cn'
                            ? '移入回收站'
                            : 'Recycle Bin'
                          : lang === 'zh_cn'
                            ? '直接删除'
                            : 'Direct'}
                      </div>
                    </div>
                    <button
                      type="button"
                      disabled={cleaning}
                      onClick={(e) => void runBatch([c], false, e)}
                      className="btn-glass px-3 py-1.5 rounded-xl text-xs font-semibold"
                    >
                      {lang === 'zh_cn' ? '单项直清' : 'Clean'}
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </LiquidGlassCard>

      {/* Bottom 2-Column Advisor Cards: WSL2 VHDX Read-Only Advisor & Storage Sense */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        <LiquidGlassCard className="p-4 space-y-3">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-semibold t1 flex items-center gap-1.5">
              <Terminal size={15} style={{ color: 'var(--accent-blue)' }} />
              {lang === 'zh_cn' ? 'WSL2 / Docker 虚拟磁盘 (.vhdx) 安全向导' : 'WSL2 / Docker .vhdx Advisor'}
            </span>
            <span className="text-[11px] t3">
              {lang === 'zh_cn' ? '只读建议 · 零镜像损坏风险' : 'Read-only safe guide'}
            </span>
          </div>
          <div className="relative z-10 space-y-2">
            {wslVhdx.length === 0 ? (
              <div className="glass-sub p-3.5 rounded-xl text-xs t3">
                {lang === 'zh_cn'
                  ? '扫描后若检测到体积膨胀的 ext4.vhdx / docker_data.vhdx，将自动生成官方稀疏压缩命令。'
                  : 'Detected bloated ext4.vhdx / docker_data.vhdx volumes appear here with safe compaction commands.'}
              </div>
            ) : (
              wslVhdx.map((v) => (
                <div key={v.path} className="glass-sub p-3 rounded-xl space-y-2">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-xs font-semibold t1 truncate">{v.distro_hint}</span>
                    <span className="text-xs font-bold font-mono" style={{ color: 'var(--accent-amber)' }}>
                      {formatBytes(v.size_bytes)}
                    </span>
                  </div>
                  <div className="text-[11px] font-mono t3 truncate selectable">{v.path}</div>
                  {v.recommended_commands.length > 0 && (
                    <div className="code-box p-2 rounded-lg flex items-center justify-between gap-2">
                      <code className="text-[11px] font-mono truncate selectable">
                        {v.recommended_commands.join(' && ')}
                      </code>
                      <CopyButton
                        text={v.recommended_commands.join('\n')}
                        lang={lang}
                        onCopied={onCopied}
                      />
                    </div>
                  )}
                </div>
              ))
            )}
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="p-4 space-y-3">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-semibold t1 flex items-center gap-1.5">
              <HardDrive size={15} style={{ color: 'var(--accent-emerald)' }} />
              {lang === 'zh_cn' ? 'Windows 系统存储感知接口' : 'Windows Storage Sense Handlers'}
            </span>
            <span className="text-[11px] t3">
              {lang === 'zh_cn' ? '官方安全组件' : 'Native OS APIs'}
            </span>
          </div>
          <div className="relative z-10 space-y-2">
            {storageSense.length === 0 ? (
              <div className="glass-sub p-3.5 rounded-xl text-xs t3">
                {lang === 'zh_cn'
                  ? '扫描完成后将列出 Windows 更新缓存、着色器缓存与回收站等系统官方清理接口。'
                  : 'Native Windows Disk Cleanup / Storage Sense handlers appear here after scanning.'}
              </div>
            ) : (
              storageSense.map((item) => (
                <div
                  key={item.handler_id}
                  className="glass-sub p-3 rounded-xl flex items-center justify-between gap-3"
                >
                  <div className="min-w-0">
                    <div className="text-xs font-semibold t1 truncate">{item.display_name}</div>
                    <div className="text-[11px] t3 truncate">{item.description}</div>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <span className="text-xs font-bold font-mono t1">
                      {formatBytes(item.estimated_bytes)}
                    </span>
                    <button
                      type="button"
                      onClick={(e) => {
                        fireClickSpark(e.clientX, e.clientY, theme);
                        void onRunStorageSense(item);
                      }}
                      className="btn-glass px-2.5 py-1 rounded-lg text-[11px] font-medium"
                    >
                      {lang === 'zh_cn' ? '执行' : 'Run'}
                    </button>
                  </div>
                </div>
              ))
            )}
          </div>
        </LiquidGlassCard>
      </div>
    </div>
  );
}
