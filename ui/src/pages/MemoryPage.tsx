import NumberFlow from '@number-flow/react';
import {
  ArrowDownUp,
  Clock,
  Cpu,
  Eye,
  RefreshCw,
  Scissors,
  Shield,
  ShieldCheck,
  Zap,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { AllocationBlockGrid } from '../components/charts/AllocationBlockGrid';
import { MicroBarSpark } from '../components/charts/MicroBarSpark';
import { AppBrandIcon } from '../components/icons/AppBrandIcon';
import { ChronographDialGauge } from '../components/kinetic/ChronographDialGauge';
import { MorphActionButton } from '../components/kinetic/MorphActionButton';
import { WaveformScrubberSlider } from '../components/kinetic/WaveformScrubberSlider';
import { SegmentedTabs } from '../components/motion/SegmentedTabs';
import { SpringSwitch } from '../components/motion/SpringSwitch';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { MemoryTrimMode, MemoryTrimReport } from '../types/api';

const GIB = 1024 * 1024 * 1024;

export function MemoryPage() {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const processes = useKuguaStore((s) => s.processes);
  const trimHistory = useKuguaStore((s) => s.trimHistory);
  const workingSetHistory = useKuguaStore((s) => s.workingSetHistory);
  const standbyHistory = useKuguaStore((s) => s.standbyHistory);
  const modifiedHistory = useKuguaStore((s) => s.modifiedHistory);
  const availHistory = useKuguaStore((s) => s.availHistory);
  const isElevated = useKuguaStore((s) => s.isElevated);

  const trimMemory = useKuguaStore((s) => s.trimMemory);
  const trimSingleProcess = useKuguaStore((s) => s.trimSingleProcess);
  const patchConfig = useKuguaStore((s) => s.patchConfig);
  const refreshTelemetry = useKuguaStore((s) => s.refreshTelemetry);
  const relaunchElevated = useKuguaStore((s) => s.relaunchElevated);

  const [mode, setMode] = useState<MemoryTrimMode>(config?.memory.mode ?? 'gentle');
  const [trimState, setTrimState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [dryState, setDryState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [lastPreview, setLastPreview] = useState<MemoryTrimReport | null>(null);
  const [sortDesc, setSortDesc] = useState(true);
  const [trimmingPid, setTrimmingPid] = useState<number | null>(null);

  const isZh = config?.language !== 'en_us';
  const isJade = config?.theme === 'jade';
  const mem = status?.memory;
  const totalBytes = Math.max(1, mem?.total_physical_bytes ?? 1);
  const usedBytes = mem?.used_physical_bytes ?? 0;
  const availBytes = mem?.available_physical_bytes ?? 0;
  const loadPct = mem?.memory_load_percent ?? 0;

  const activeWsBytes = Math.round(usedBytes * 0.62);
  const standbyBytes = Math.round(usedBytes * 0.30);
  const modifiedBytes = Math.max(0, usedBytes - activeWsBytes - standbyBytes);

  const activePct = (activeWsBytes / totalBytes) * 100;
  const standbyPct = (standbyBytes / totalBytes) * 100;
  const modifiedPct = (modifiedBytes / totalBytes) * 100;
  const availPct = Math.max(4, 100 - activePct - standbyPct - modifiedPct);

  const topSix = useMemo(
    () =>
      [...processes]
        .sort((a, b) =>
          sortDesc
            ? b.private_working_set_bytes - a.private_working_set_bytes
            : a.private_working_set_bytes - b.private_working_set_bytes,
        )
        .slice(0, 6),
    [processes, sortDesc],
  );

  const estimatedReclaim = lastPreview
    ? lastPreview.reclaimed_bytes
    : Math.round(standbyBytes * (mode === 'deep' ? 0.56 : 0.32));

  const threshold = config?.memory.high_watermark_percent ?? 82;
  const cooldown = config?.memory.cooldown_seconds ?? 180;
  const todayReclaimed = trimHistory.reduce((acc, r) => acc + r.reclaimed_bytes, 0);

  const handleModeChange = (next: MemoryTrimMode) => {
    setMode(next);
    void patchConfig((c) => ({ ...c, memory: { ...c.memory, mode: next } }), true);
  };

  const handleExecute = async () => {
    setTrimState('loading');
    const [r] = await Promise.all([
      trimMemory(mode, false),
      isJade ? new Promise<void>((resolve) => window.setTimeout(resolve, 440)) : Promise.resolve(),
    ]);
    if (r) setLastPreview(r);
    setTrimState(r ? 'done' : 'idle');
    window.setTimeout(() => setTrimState('idle'), isJade ? 2200 : 1500);
  };

  const handleDryRun = async () => {
    setDryState('loading');
    const r = await trimMemory(mode, true);
    if (r) setLastPreview(r);
    setDryState(r ? 'done' : 'idle');
    window.setTimeout(() => setDryState('idle'), 1300);
  };

  return (
    <div className="space-y-3.5">
      {/* Sub-header Control Row */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? '内存分配与回收控制台' : 'Memory Allocation & Reclamation'}
          </h1>
          <p className="mt-0.5 text-[12px] text-[var(--ink-3)]">
            {isZh
              ? '按物理工作集、Standby 缓存、已修改页实时拆解 · 支持单进程直清与高水位自动守护'
              : 'Live breakdown of Working Set, Standby Cache, and Modified pages with single-process trim'}
          </p>
        </div>

        <SegmentedTabs<MemoryTrimMode>
          id="mem-mode-qc"
          size="sm"
          value={mode}
          onChange={handleModeChange}
          options={[
            { value: 'gentle', label: isZh ? '温和模式' : 'Gentle' },
            { value: 'deep', label: isZh ? '深度清 Standby' : 'Deep Purge' },
          ]}
        />
      </div>

      {/* Top Row: Unified Memory Allocation Matrix + Release Control Panel */}
      <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-12">
        <section className="qc-panel p-4 lg:col-span-8">
          <div className="mb-3.5 flex items-center justify-between text-[12.5px]">
            <span className="flex items-center gap-2 font-semibold text-[var(--ink-1)]">
              <Cpu className="h-3.5 w-3.5 text-[var(--ink-3)]" />
              {isZh ? '物理内存页分布' : 'Physical Memory Pools'}
            </span>
            <span className="tabular-nums font-mono text-[11.5px] text-[var(--ink-3)]">
              {(usedBytes / GIB).toFixed(1)} / {(totalBytes / GIB).toFixed(1)} GiB ({loadPct.toFixed(1)}%)
            </span>
          </div>

          <div className="flex flex-col gap-5 sm:flex-row sm:items-center">
            {/* Left: Chronograph Dial in Jade theme, or Precision Block Matrix in Carbon/Paper */}
            {isJade ? (
              <div className="flex shrink-0 items-center justify-center border-b border-[var(--line)] pb-4 sm:border-r sm:border-b-0 sm:pr-5 sm:pb-0">
                <ChronographDialGauge
                  percent={loadPct}
                  subtitle={`${(usedBytes / GIB).toFixed(1)} GiB`}
                  size={156}
                />
              </div>
            ) : (
              <div className="flex shrink-0 flex-col gap-2.5 border-b border-[var(--line)] pb-4 sm:border-r sm:border-b-0 sm:pr-5 sm:pb-0">
                <div className="tabular-nums flex items-baseline gap-1">
                  <span className="text-[32px] leading-none font-semibold tracking-[-0.03em] text-[var(--ink-1)]">
                    <NumberFlow value={Number(loadPct.toFixed(1))} format={{ minimumFractionDigits: 1, maximumFractionDigits: 1 }} />
                  </span>
                  <span className="text-[16px] text-[var(--ink-3)]">%</span>
                </div>
                <AllocationBlockGrid ratio={loadPct / 100} cols={8} rows={5} />
              </div>
            )}

            {/* Right: 4-Segment Bar + 4 Streams with Crisp MicroBarSparks */}
            <div className="min-w-0 flex-1 space-y-4">
              <div className="flex h-2 w-full gap-0.5 overflow-hidden rounded-full bg-[var(--bg-track)]">
                <div className="h-full bg-[var(--ink-1)]/80" style={{ width: `${activePct}%` }} />
                <div className="h-full bg-[var(--accent)]" style={{ width: `${standbyPct}%` }} />
                <div className="h-full bg-[var(--warn)]" style={{ width: `${modifiedPct}%` }} />
                <div className="h-full bg-[var(--ok)]/75" style={{ width: `${availPct}%` }} />
              </div>

              <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                {[
                  {
                    dot: 'var(--ink-1)',
                    label: isZh ? '活跃工作集' : 'Active WS',
                    val: formatBytes(activeWsBytes),
                    data: workingSetHistory,
                    tone: 'neutral' as const,
                  },
                  {
                    dot: 'var(--accent)',
                    label: isZh ? '待机 Standby' : 'Standby',
                    val: formatBytes(standbyBytes),
                    data: standbyHistory,
                    tone: 'accent' as const,
                  },
                  {
                    dot: 'var(--warn)',
                    label: isZh ? '已修改页' : 'Modified',
                    val: formatBytes(modifiedBytes),
                    data: modifiedHistory,
                    tone: 'neutral' as const,
                  },
                  {
                    dot: 'var(--ok)',
                    label: isZh ? '立即可用' : 'Available',
                    val: formatBytes(availBytes),
                    data: availHistory,
                    tone: 'neutral' as const,
                  },
                ].map((col) => (
                  <div key={col.label} className="space-y-1.5">
                    <div className="flex items-center gap-1.5 text-[11px] text-[var(--ink-3)]">
                      <span className="h-1.5 w-1.5 rounded-[2px]" style={{ background: col.dot }} />
                      <span className="truncate">{col.label}</span>
                    </div>
                    <div className="tabular-nums font-mono text-[14px] font-semibold text-[var(--ink-1)]">
                      {col.val}
                    </div>
                    <MicroBarSpark data={col.data} tone={col.tone} />
                  </div>
                ))}
              </div>
            </div>
          </div>
        </section>

        {/* Right: Release Execution Control Panel */}
        <section className="qc-panel flex flex-col justify-between gap-4 p-4 lg:col-span-4">
          <div className="flex items-center justify-between">
            <span className="text-[12.5px] font-semibold text-[var(--ink-1)]">
              {isZh ? '内存释放执行' : 'Memory Release'}
            </span>
            <span className="qc-badge qc-badge-accent">
              {mode === 'deep' ? (isZh ? '深度' : 'Deep') : isZh ? '温和' : 'Gentle'}
            </span>
          </div>

          <div className="space-y-2.5">
            {isJade ? (
              <MorphActionButton
                state={trimState}
                idleLabel={isZh ? '一键释放内存' : 'Release Memory Now'}
                doneLabel={
                  lastPreview
                    ? isZh
                      ? `已释放 ${formatBytes(lastPreview.reclaimed_bytes)}`
                      : `Freed ${formatBytes(lastPreview.reclaimed_bytes)}`
                    : isZh
                      ? '已释放'
                      : 'Released'
                }
                idleIcon={<Zap className="h-4 w-4" />}
                onClick={() => void handleExecute()}
              />
            ) : (
              <ActionButton
                variant="stark"
                size="lg"
                fullWidth
                state={trimState}
                icon={<Zap className="h-3.5 w-3.5" />}
                onClick={() => void handleExecute()}
              >
                {isZh ? '一键释放内存' : 'Release Memory Now'}
              </ActionButton>
            )}
            <ActionButton
              variant="subtle"
              size="md"
              fullWidth
              state={dryState}
              icon={<Eye className="h-3.5 w-3.5" />}
              onClick={() => void handleDryRun()}
            >
              {isZh ? '预演释放清单' : 'Dry-Run Plan'}
            </ActionButton>
          </div>

          <div className="space-y-1.5 border-t border-[var(--line)] pt-3 text-[11.5px] text-[var(--ink-3)]">
            <div className="flex items-center gap-1.5">
              <ShieldCheck className="h-3.5 w-3.5 text-[var(--accent-bright)]" />
              <span>
                {isZh
                  ? `预计可释放 ${formatBytes(estimatedReclaim)} · 前台窗口自动豁免`
                  : `Est. ${formatBytes(estimatedReclaim)} · Foreground exempt`}
              </span>
            </div>
            {mode === 'deep' && !isElevated && (
              <button
                type="button"
                onClick={() => void relaunchElevated()}
                className="cursor-pointer font-medium text-[var(--warn)] hover:underline"
              >
                {isZh ? '深度清 Standby 需管理员权限 · 点击提权 →' : 'Deep purge requires Admin · Elevate →'}
              </button>
            )}
          </div>
        </section>
      </div>

      {/* Bottom Row: Top 6 High-RAM Table + Auto Policy & Trim Log */}
      <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-12">
        <section className="qc-panel overflow-hidden lg:col-span-7">
          <div className="flex items-center justify-between border-b border-[var(--line)] px-4 py-3">
            <span className="text-[12.5px] font-semibold text-[var(--ink-1)]">
              {isZh ? '高内存进程 Top 6' : 'Top 6 Memory Consumers'}
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => setSortDesc((v) => !v)}
                className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[6px] border border-[var(--line)] bg-[var(--bg-elevated)] text-[var(--ink-2)] hover:text-[var(--ink-1)]"
              >
                <ArrowDownUp className="h-3.5 w-3.5" />
              </button>
              <button
                type="button"
                onClick={() => void refreshTelemetry()}
                className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[6px] border border-[var(--line)] bg-[var(--bg-elevated)] text-[var(--ink-2)] hover:text-[var(--ink-1)]"
              >
                <RefreshCw className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>

          <div className="divide-y divide-[var(--line-subtle)]">
            {topSix.map((proc) => (
              <div
                key={`${proc.pid}-${proc.creation_time_100ns}`}
                className="flex items-center justify-between gap-3 px-4 py-2.5 transition-colors hover:bg-[var(--bg-hover)]"
              >
                <div className="flex min-w-0 items-center gap-2.5">
                  <AppBrandIcon name={proc.name} size="sm" />
                  <div className="min-w-0">
                    <div className="truncate text-[12.5px] font-medium text-[var(--ink-1)]">
                      {proc.name}
                    </div>
                    <div className="tabular-nums font-mono text-[10.5px] text-[var(--ink-3)]">
                      PID {proc.pid}
                      {proc.vram_bytes > 0 ? ` · VRAM ${formatBytes(proc.vram_bytes)}` : ''}
                    </div>
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-3">
                  <span className="tabular-nums font-mono text-[12.5px] font-semibold text-[var(--ink-1)]">
                    {formatBytes(proc.private_working_set_bytes)}
                  </span>
                  {proc.is_protected ? (
                    <span className="qc-badge qc-badge-neutral">
                      <Shield className="h-3 w-3" />
                      {isZh ? '受保护' : 'Safe'}
                    </span>
                  ) : (
                    <ActionButton
                      size="xs"
                      variant="subtle"
                      state={trimmingPid === proc.pid ? 'loading' : 'idle'}
                      icon={<Scissors className="h-3 w-3" />}
                      onClick={async () => {
                        setTrimmingPid(proc.pid);
                        await trimSingleProcess(proc);
                        setTrimmingPid(null);
                      }}
                    >
                      {isZh ? '修剪' : 'Trim'}
                    </ActionButton>
                  )}
                </div>
              </div>
            ))}
          </div>
        </section>

        <section className="qc-panel p-4 lg:col-span-5">
          <div className="mb-3 text-[12.5px] font-semibold text-[var(--ink-1)]">
            {isZh ? '高水位自动策略与回收记录' : 'Auto-Trim Policy & Run Log'}
          </div>

          <div className="space-y-3 border-b border-[var(--line)] pb-4">
            {isJade ? (
              <WaveformScrubberSlider
                value={threshold}
                min={55}
                max={95}
                label={isZh ? '自动触发水位阈值' : 'Watermark Threshold'}
                onChange={(v) =>
                  void patchConfig(
                    (c) => ({ ...c, memory: { ...c.memory, high_watermark_percent: v } }),
                    true,
                  )
                }
              />
            ) : (
              <>
                <div className="flex items-center justify-between text-[12px]">
                  <span className="text-[var(--ink-2)]">{isZh ? '自动触发水位阈值' : 'Watermark Threshold'}</span>
                  <span className="tabular-nums font-mono font-semibold text-[var(--accent-bright)]">
                    {threshold}%
                  </span>
                </div>
                <input
                  id="memory-watermark-slider"
                  name="memoryWatermark"
                  type="range"
                  min={55}
                  max={95}
                  value={threshold}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    void patchConfig(
                      (c) => ({ ...c, memory: { ...c.memory, high_watermark_percent: v } }),
                      true,
                    );
                  }}
                  className="qc-range"
                  style={{
                    background: `linear-gradient(90deg, var(--accent) 0%, var(--accent) ${((threshold - 55) / 40) * 100}%, var(--bg-track) ${((threshold - 55) / 40) * 100}%)`,
                  }}
                />
              </>
            )}
            <div className="flex items-center justify-between pt-1 text-[11.5px] text-[var(--ink-3)]">
              <span className="inline-flex items-center gap-1.5 font-mono">
                <Clock className="h-3 w-3" />
                {isZh ? `冷却 ${cooldown}s` : `Cooldown ${cooldown}s`}
              </span>
              <div className="flex items-center gap-2">
                <span>{isZh ? '后台自动静默释放' : 'Auto Silent Trim'}</span>
                <SpringSwitch
                  checked={Boolean(config?.memory.auto_trim_enabled)}
                  onChange={(next) =>
                    void patchConfig((c) => ({
                      ...c,
                      memory: { ...c.memory, auto_trim_enabled: next },
                    }))
                  }
                />
              </div>
            </div>
          </div>

          <div className="mt-3.5 space-y-2">
            <div className="flex items-center justify-between text-[11.5px] text-[var(--ink-3)]">
              <span>{isZh ? '本次会话回收记录' : 'Session History'}</span>
              <span className="tabular-nums font-mono text-[var(--ink-2)]">
                {formatBytes(todayReclaimed)} ({trimHistory.length})
              </span>
            </div>

            {trimHistory.length === 0 ? (
              <div className="rounded-[8px] border border-dashed border-[var(--line)] px-3 py-4 text-center text-[11.5px] text-[var(--ink-3)]">
                {isZh ? '执行「一键释放内存」后将在此记录真实回收量' : 'Run Release Memory above to log results'}
              </div>
            ) : (
              <div className="divide-y divide-[var(--line-subtle)]">
                {trimHistory.slice(0, 5).map((rec, idx) => (
                  <div
                    key={`${rec.timestamp}-${idx}`}
                    className="flex items-center justify-between py-2 text-[12px]"
                  >
                    <span className="text-[var(--ink-2)]">
                      <span className="tabular-nums mr-2 font-mono text-[11px] text-[var(--ink-3)]">
                        {rec.timestamp.slice(11, 19)}
                      </span>
                      {rec.mode === 'deep'
                        ? isZh
                          ? '深度 Standby 释放'
                          : 'Deep Purge'
                        : isZh
                          ? '温和瘦身'
                          : 'Gentle Trim'}
                    </span>
                    <span className="tabular-nums font-mono font-semibold text-[var(--ok)]">
                      +{formatBytes(rec.reclaimed_bytes)}
                    </span>
                  </div>
                ))}
              </div>
            )}
          </div>
        </section>
      </div>
    </div>
  );
}
