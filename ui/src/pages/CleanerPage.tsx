import {
  Check,
  ChevronDown,
  ChevronUp,
  Eye,
  HardDrive,
  ListChecks,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { AppBrandIcon } from '../components/icons/AppBrandIcon';
import { AnimatedCopyButton } from '../components/motion/AnimatedCopyButton';
import { SegmentedTabs } from '../components/motion/SegmentedTabs';
import { ScanThrottleBar } from '../components/shared/ScanThrottleBar';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { CleanupCandidate, ScanIntensity } from '../types/api';

type CleanFilter = 'all' | 'ai_ide' | 'dev' | 'system' | 'review';

export function CleanerPage() {
  const config = useKuguaStore((s) => s.config);
  const candidates = useKuguaStore((s) => s.candidates);
  const wslVhdx = useKuguaStore((s) => s.wslVhdx);
  const storageSense = useKuguaStore((s) => s.storageSense);
  const activeScanKind = useKuguaStore((s) => s.activeScanKind);
  const scanProgress = useKuguaStore((s) => s.scanProgress);

  const startCleanupScan = useKuguaStore((s) => s.startCleanupScan);
  const executeCleanup = useKuguaStore((s) => s.executeCleanup);
  const runStorageSense = useKuguaStore((s) => s.runStorageSense);
  const scanControl = useKuguaStore((s) => s.scanControl);

  const [filter, setFilter] = useState<CleanFilter>('all');
  const [deselected, setDeselected] = useState<Record<string, boolean>>({});
  const [selectedExtra, setSelectedExtra] = useState<Record<string, boolean>>({});
  const [cleanState, setCleanState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [previewState, setPreviewState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [cleaningId, setCleaningId] = useState<string | null>(null);
  const [wslOpen, setWslOpen] = useState(false);

  const lang = config?.language ?? 'zh_cn';
  const isZh = lang !== 'en_us';
  const intensity: ScanIntensity = config?.scan_intensity ?? 'balanced';
  const scanning = activeScanKind === 'cleanup';

  const isSelected = (c: CleanupCandidate) => {
    if (c.id in deselected) return false;
    if (c.id in selectedExtra) return true;
    return c.selected_by_default;
  };

  const toggleCandidate = (c: CleanupCandidate) => {
    if (isSelected(c)) {
      setDeselected((prev) => ({ ...prev, [c.id]: true }));
      setSelectedExtra((prev) => {
        const next = { ...prev };
        delete next[c.id];
        return next;
      });
    } else {
      setSelectedExtra((prev) => ({ ...prev, [c.id]: true }));
      setDeselected((prev) => {
        const next = { ...prev };
        delete next[c.id];
        return next;
      });
    }
  };

  const filtered = useMemo(
    () =>
      candidates.filter((c) => {
        if (filter === 'ai_ide') return ['ai_cache', 'ai_model', 'ai_ide'].includes(c.category);
        if (filter === 'dev') return ['dev_cache', 'dev_artifacts', 'sqlite_vacuum'].includes(c.category);
        if (filter === 'system') return ['system_temp', 'winapp2', 'storage_sense'].includes(c.category);
        if (filter === 'review') return c.risk === 'review';
        return true;
      }),
    [candidates, filter],
  );

  const selectedItems = useMemo(
    () => candidates.filter((c) => isSelected(c)),
    [candidates, deselected, selectedExtra],
  );

  const totalBytes = candidates.reduce((acc, c) => acc + c.estimated_bytes, 0);
  const selectedBytes = selectedItems.reduce((acc, c) => acc + c.estimated_bytes, 0);

  const buckets = useMemo(() => {
    let ai = 0;
    let ide = 0;
    let dev = 0;
    let sys = 0;
    for (const c of candidates) {
      if (c.category === 'ai_model' || c.category === 'ai_cache') ai += c.estimated_bytes;
      else if (c.category === 'ai_ide') ide += c.estimated_bytes;
      else if (c.category === 'dev_cache' || c.category === 'dev_artifacts') dev += c.estimated_bytes;
      else sys += c.estimated_bytes;
    }
    const denom = Math.max(1, ai + ide + dev + sys);
    return {
      ai,
      ide,
      dev,
      sys,
      aiPct: (ai / denom) * 100,
      idePct: (ide / denom) * 100,
      devPct: (dev / denom) * 100,
      sysPct: (sys / denom) * 100,
    };
  }, [candidates]);

  const wslScript =
    wslVhdx[0]?.recommended_commands.join('\n') || 'wsl --shutdown\ndiskpart /s compact_vhdx.txt';

  return (
    <div className="space-y-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? '智能空间清理' : 'Smart Storage Cleaner'}
          </h1>
          <p className="mt-0.5 text-[12px] text-[var(--ink-3)]">
            {isZh
              ? '可控三档限速扫描 · 防符号链接与未提交 Git 保护 · 回收站优先回滚'
              : 'Throttled 3-tier scanning · Reparse & dirty Git protection · Recycle Bin first'}
          </p>
        </div>

        <span className="qc-badge qc-badge-ok">
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
          {config?.cleanup.recycle_bin_first
            ? isZh
              ? '回收站优先保护中'
              : 'Recycle Bin Protected'
            : isZh
              ? '零信任路径保护中'
              : 'Reparse-Safe Active'}
        </span>
      </div>

      {/* Hero Summary Panel */}
      <section className="qc-panel grid grid-cols-1 gap-5 p-4 lg:grid-cols-12">
        <div className="space-y-4 lg:col-span-8">
          <div>
            <div className="tabular-nums font-mono text-[32px] leading-none font-semibold tracking-[-0.03em] text-[var(--ink-1)]">
              {formatBytes(totalBytes)}
            </div>
            <div className="mt-1 text-[12px] text-[var(--ink-3)]">
              {candidates.length > 0
                ? isZh
                  ? `可安全释放 · 已选 ${selectedItems.length} 项 (${formatBytes(selectedBytes)})`
                  : `Safely reclaimable · ${selectedItems.length} selected (${formatBytes(selectedBytes)})`
                : isZh
                  ? '点击右侧开始扫描，识别 AI 模型缓存、IDE 缓存、开发包与系统临时冗余'
                  : 'Click Scan to discover AI, IDE, package, and temp caches'}
            </div>
          </div>

          <div className="flex h-2 w-full gap-0.5 overflow-hidden rounded-full bg-[var(--bg-track)]">
            <div className="h-full bg-[var(--accent)]" style={{ width: `${Math.max(candidates.length ? buckets.aiPct : 28, 3)}%` }} />
            <div className="h-full bg-[var(--ink-1)]/75" style={{ width: `${Math.max(candidates.length ? buckets.idePct : 24, 3)}%` }} />
            <div className="h-full bg-[var(--bar-muted-hi)]" style={{ width: `${Math.max(candidates.length ? buckets.devPct : 30, 3)}%` }} />
            <div className="h-full bg-[var(--ok)]/80" style={{ width: `${Math.max(candidates.length ? buckets.sysPct : 18, 3)}%` }} />
          </div>

          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            {[
              { dot: 'var(--accent)', label: isZh ? 'AI 模型与缓存' : 'AI Models', val: buckets.ai },
              { dot: 'var(--ink-1)', label: isZh ? 'IDE 日志缓存' : 'IDE Caches', val: buckets.ide },
              { dot: 'var(--bar-muted-hi)', label: isZh ? '开发包缓存' : 'Dev Caches', val: buckets.dev },
              { dot: 'var(--ok)', label: isZh ? '系统临时文件' : 'System Temp', val: buckets.sys },
            ].map((b) => (
              <div key={b.label}>
                <div className="flex items-center gap-1.5 text-[11px] text-[var(--ink-3)]">
                  <span className="h-1.5 w-1.5 rounded-[2px]" style={{ background: b.dot }} />
                  <span className="truncate">{b.label}</span>
                </div>
                <div className="tabular-nums mt-0.5 pl-3 font-mono text-[13px] font-semibold text-[var(--ink-1)]">
                  {formatBytes(b.val)}
                </div>
              </div>
            ))}
          </div>

          <div className="border-t border-[var(--line)] pt-3">
            <ScanThrottleBar
              id="cleaner-intensity-qc"
              lang={lang}
              intensity={intensity}
              onIntensityChange={(next) => void scanControl('set_intensity', next)}
              scanning={scanning}
              progress={scanProgress}
              onPauseResume={() => void scanControl(scanProgress?.paused ? 'resume' : 'pause')}
              onCancel={() => void scanControl('cancel')}
            />
          </div>
        </div>

        <div className="flex flex-col justify-center gap-2 border-t border-[var(--line)] pt-4 lg:col-span-4 lg:border-t-0 lg:border-l lg:pt-0 lg:pl-5">
          <ActionButton
            variant="subtle"
            size="md"
            fullWidth
            state={scanning ? 'loading' : 'idle'}
            icon={<RefreshCw className="h-3.5 w-3.5" />}
            onClick={() => void startCleanupScan(intensity)}
          >
            {candidates.length > 0
              ? isZh
                ? '重新扫描'
                : 'Rescan Storage'
              : isZh
                ? '开始安全扫描'
                : 'Start Smart Scan'}
          </ActionButton>
          <ActionButton
            variant="subtle"
            size="md"
            fullWidth
            disabled={selectedItems.length === 0}
            state={previewState}
            icon={<ListChecks className="h-3.5 w-3.5" />}
            onClick={async () => {
              setPreviewState('loading');
              const r = await executeCleanup(selectedItems, true);
              setPreviewState(r ? 'done' : 'idle');
              window.setTimeout(() => setPreviewState('idle'), 1300);
            }}
          >
            {isZh ? '预演清理清单' : 'Dry-Run Preview'}
          </ActionButton>
          <ActionButton
            variant="stark"
            size="lg"
            fullWidth
            disabled={selectedItems.length === 0}
            state={cleanState}
            icon={<ShieldCheck className="h-3.5 w-3.5" />}
            onClick={async () => {
              setCleanState('loading');
              const r = await executeCleanup(selectedItems, false);
              setCleanState(r ? 'done' : 'idle');
              window.setTimeout(() => setCleanState('idle'), 1500);
            }}
          >
            {isZh
              ? `立即安全清理 (${formatBytes(selectedBytes)})`
              : `Clean Safely (${formatBytes(selectedBytes)})`}
          </ActionButton>
        </div>
      </section>

      {/* Filter Bar */}
      <SegmentedTabs<CleanFilter>
        id="clean-filter-qc"
        size="sm"
        value={filter}
        onChange={setFilter}
        options={[
          { value: 'all', label: isZh ? '全部' : 'All', badge: candidates.length },
          { value: 'ai_ide', label: isZh ? 'AI 与 IDE' : 'AI & IDE' },
          { value: 'dev', label: isZh ? '开发包缓存' : 'Dev Caches' },
          { value: 'system', label: isZh ? '系统临时' : 'System Temp' },
          { value: 'review', label: isZh ? '需确认' : 'Review' },
        ]}
      />

      {/* Candidate Hairline Table */}
      {filtered.length === 0 ? (
        <section className="qc-panel p-8 text-center">
          <Sparkles className="mx-auto mb-2 h-6 w-6 text-[var(--accent-bright)]" />
          <div className="text-[13px] font-semibold text-[var(--ink-1)]">
            {scanning
              ? isZh
                ? '正在按选定档位增量扫描，可随时暂停或立即停止...'
                : 'Scanning storage cleanly...'
              : isZh
                ? '暂无待清理项 — 点击上方「开始安全扫描」'
                : 'No cleanup items yet — click Start Smart Scan'}
          </div>
          <p className="mt-1 text-[11.5px] text-[var(--ink-3)]">
            {isZh
              ? '自动跳过 .ssh / 凭据 / 符号链接 / 未提交 Git 仓库，所有清理优先进入回收站。'
              : 'Automatically skips .ssh, credentials, symlinks, and dirty Git repos.'}
          </p>
        </section>
      ) : (
        <section className="qc-panel divide-y divide-[var(--line-subtle)] overflow-hidden">
          {filtered.map((item) => {
            const checked = isSelected(item);
            return (
              <div
                key={item.id}
                className={cn(
                  'flex items-center justify-between gap-4 px-4 py-3 transition-colors hover:bg-[var(--bg-hover)]',
                  checked && 'bg-[var(--accent-dim)]/40',
                )}
              >
                <div className="flex min-w-0 flex-1 items-center gap-3">
                  <button
                    type="button"
                    onClick={() => toggleCandidate(item)}
                    className={cn(
                      'flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded-[4px] border transition-colors',
                      checked
                        ? 'border-[var(--accent)] bg-[var(--accent)] text-white'
                        : 'border-[var(--line-strong)] bg-[var(--bg-input)]',
                    )}
                  >
                    {checked && <Check className="h-3 w-3 stroke-[3]" />}
                  </button>

                  <AppBrandIcon name={`${item.category} ${item.title_en}`} size="sm" />

                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="truncate text-[13px] font-medium text-[var(--ink-1)]">
                        {isZh ? item.title_zh : item.title_en}
                      </span>
                      <span className={cn('qc-badge', item.risk === 'safe' ? 'qc-badge-ok' : 'qc-badge-warn')}>
                        {item.risk === 'safe' ? (isZh ? '安全可清' : 'Safe') : isZh ? '需确认' : 'Review'}
                      </span>
                    </div>
                    <div className="mt-0.5 truncate font-mono text-[11px] text-[var(--ink-3)]">
                      {isZh
                        ? `闲置 ${item.idle_days} 天 · ${item.matched_file_count ?? (item.matched_files.length || 1)} 项 · ${item.path}`
                        : `Idle ${item.idle_days}d · ${item.matched_file_count ?? (item.matched_files.length || 1)} targets · ${item.path}`}
                    </div>
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-3">
                  <span className="tabular-nums font-mono text-[13.5px] font-semibold text-[var(--accent-bright)]">
                    {formatBytes(item.estimated_bytes)}
                  </span>
                  <ActionButton
                    size="xs"
                    variant="subtle"
                    state={cleaningId === item.id ? 'loading' : 'idle'}
                    icon={<Trash2 className="h-3 w-3" />}
                    onClick={async () => {
                      setCleaningId(item.id);
                      await executeCleanup([item], false);
                      setCleaningId(null);
                    }}
                  >
                    {isZh ? '直清' : 'Clean'}
                  </ActionButton>
                </div>
              </div>
            );
          })}
        </section>
      )}

      {/* Collapsible WSL2 / Docker & Storage Sense Bar */}
      <section className="qc-panel overflow-hidden">
        <div
          onClick={() => setWslOpen((v) => !v)}
          className="flex cursor-pointer flex-wrap items-center justify-between gap-3 px-4 py-3 hover:bg-[var(--bg-hover)]"
        >
          <span className="flex items-center gap-2 text-[12.5px] font-medium text-[var(--ink-1)]">
            <HardDrive className="h-3.5 w-3.5 text-[var(--ink-3)]" />
            {isZh ? 'WSL2 / Docker 虚拟磁盘压缩向导 & Storage Sense' : 'WSL2 / Docker VHDX & Storage Sense'}
          </span>
          <div className="flex items-center gap-2.5" onClick={(e) => e.stopPropagation()}>
            {wslVhdx[0] && (
              <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                {wslVhdx[0].distro_hint} · {formatBytes(wslVhdx[0].size_bytes)}
              </span>
            )}
            <AnimatedCopyButton
              text={wslScript}
              label={isZh ? '复制脚本' : 'Copy Script'}
              copiedLabel={isZh ? '已复制' : 'Copied'}
            />
            <button
              type="button"
              onClick={() => setWslOpen((v) => !v)}
              className="flex h-6 w-6 cursor-pointer items-center justify-center rounded text-[var(--ink-3)] hover:text-[var(--ink-1)]"
            >
              {wslOpen ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
            </button>
          </div>
        </div>

        {wslOpen && (
          <div className="space-y-3 border-t border-[var(--line)] p-4">
            <pre className="selectable m-0 overflow-x-auto rounded-[8px] border border-[var(--line)] bg-[var(--bg-code)] p-3 font-mono text-[11px] text-[var(--ink-2)]">
              {wslScript}
            </pre>
            {storageSense.length > 0 && (
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                {storageSense.map((item) => (
                  <div key={item.handler_id} className="qc-inset flex items-center justify-between gap-2 px-3 py-2">
                    <div className="min-w-0">
                      <div className="truncate text-[12px] font-medium text-[var(--ink-1)]">{item.display_name}</div>
                      <div className="font-mono text-[10.5px] text-[var(--ink-3)]">{formatBytes(item.estimated_bytes)}</div>
                    </div>
                    <ActionButton size="xs" variant="subtle" icon={<Eye className="h-3 w-3" />} onClick={() => void runStorageSense(item)}>
                      {isZh ? '执行' : 'Run'}
                    </ActionButton>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </section>
    </div>
  );
}
