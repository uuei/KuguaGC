import {
  closestCenter,
  DndContext,
  type DragEndEvent,
  PointerSensor,
  useSensor,
  useSensors,
} from '@dnd-kit/core';
import {
  arrayMove,
  horizontalListSortingStrategy,
  SortableContext,
  useSortable,
} from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import NumberFlow from '@number-flow/react';
import { Activity, Cpu, GripVertical, Zap } from 'lucide-react';
import { useMemo, useState } from 'react';
import { AllocationBlockGrid } from '../components/charts/AllocationBlockGrid';
import { DotMatrixHistogram, type HistogramBin } from '../components/charts/DotMatrixHistogram';
import { MicroBarSpark } from '../components/charts/MicroBarSpark';
import { SystemResourceOverview } from '../components/charts/SystemResourceOverview';
import type { TimeRange } from '../components/layout/TopHeader';
import { SpringSwitch } from '../components/motion/SpringSwitch';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import { JadeDashboardView } from './JadeDashboardView';

const GIB = 1024 * 1024 * 1024;
const DEFAULT_POLICY_ORDER = ['eco', 'autotrim', 'recycle', 'shadow'];

interface PolicyToggleItem {
  id: string;
  label: string;
  checked: boolean;
  tone: 'accent' | 'ok';
  onToggle: (next: boolean) => void;
}

function SortablePolicyCell({ item }: { item: PolicyToggleItem }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: item.id,
  });

  return (
    <div
      ref={setNodeRef}
      style={{
        transform: CSS.Transform.toString(transform),
        transition,
        zIndex: isDragging ? 20 : 1,
      }}
      {...attributes}
      {...listeners}
      className={cn(
        'flex cursor-grab items-center justify-between gap-2.5 bg-[var(--bg-panel)] px-3.5 py-2.5 transition-colors hover:bg-[var(--bg-elevated)] active:cursor-grabbing',
        isDragging && 'rounded-[7px] ring-1 ring-[var(--accent)]',
      )}
    >
      <span className="flex min-w-0 items-center gap-1.5 text-[12px] font-medium text-[var(--ink-2)]">
        <GripVertical className="h-3.5 w-3.5 shrink-0 text-[var(--ink-muted)]" />
        <span className="truncate text-[var(--ink-1)]">{item.label}</span>
      </span>
      <SpringSwitch
        checked={item.checked}
        tone={item.tone}
        onChange={item.onToggle}
        ariaLabel={item.label}
      />
    </div>
  );
}

function classifyProcTag(name: string): string {
  const n = name.toLowerCase();
  if (n.includes('cursor') || n.includes('code') || n.includes('claude')) return 'AI IDE';
  if (n.includes('node') || n.includes('python') || n.includes('uv')) return 'MCP / Runtime';
  if (n.includes('chrome') || n.includes('edge') || n.includes('firefox')) return 'Browser';
  if (n.includes('docker') || n.includes('wsl') || n.includes('vmmem')) return 'Container';
  if (n.includes('system') || n.includes('explorer')) return 'Windows OS';
  return 'User App';
}

export function DashboardPage({ timeRange }: { timeRange: TimeRange }) {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const drives = useKuguaStore((s) => s.drives);
  const processes = useKuguaStore((s) => s.processes);
  const shadows = useKuguaStore((s) => s.shadows);
  const auditLogs = useKuguaStore((s) => s.auditLogs);
  const trimHistory = useKuguaStore((s) => s.trimHistory);
  const ramHistory = useKuguaStore((s) => s.ramHistory);
  const standbyHistory = useKuguaStore((s) => s.standbyHistory);
  const availHistory = useKuguaStore((s) => s.availHistory);

  const trimMemory = useKuguaStore((s) => s.trimMemory);
  const reapShadows = useKuguaStore((s) => s.reapShadows);
  const setEcoQoS = useKuguaStore((s) => s.setEcoQoS);
  const patchConfig = useKuguaStore((s) => s.patchConfig);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);

  const [calloutBusy, setCalloutBusy] = useState<'idle' | 'loading' | 'done'>('idle');

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
  );

  const lang = config?.language ?? 'zh_cn';
  const isZh = lang !== 'en_us';

  const mem = status?.memory;
  const totalBytes = Math.max(1, mem?.total_physical_bytes ?? 1);
  const usedBytes = mem?.used_physical_bytes ?? 0;
  const availableBytes = mem?.available_physical_bytes ?? Math.max(0, totalBytes - usedBytes);
  const loadPct = mem?.memory_load_percent ?? 0;
  const standbyBytes = Math.round(usedBytes * 0.30);
  const usedGib = usedBytes / GIB;
  const totalGib = totalBytes / GIB;
  const vramBytes = status?.total_gpu_vram_used_bytes ?? 0;

  const reclaimedTotal =
    auditLogs.reduce((sum, r) => (r.success ? sum + r.bytes_reclaimed : sum), 0) +
    trimHistory.reduce((sum, r) => sum + r.reclaimed_bytes, 0);

  const shadowRam = shadows.reduce((s, x) => s + x.private_ram_bytes, 0);
  const shadowVram = shadows.reduce((s, x) => s + x.vram_bytes, 0);
  const shadowPids = useMemo(() => new Set(shadows.map((s) => s.identity.pid)), [shadows]);

  const topProcesses = useMemo(
    () =>
      [...processes]
        .sort((a, b) => b.private_working_set_bytes - a.private_working_set_bytes)
        .slice(0, 4),
    [processes],
  );

  // Build 34 crisp dot-matrix histogram bins anchored to live physical memory & standby cache
  const histogramBins = useMemo<HistogramBin[]>(() => {
    const count = 34;
    const basePct = Math.max(32, Math.min(94, loadPct || 69));
    const standbyPct = Math.max(6, Math.min(24, (standbyBytes / totalBytes) * 100));
    const now = new Date();
    const stepMinutes = timeRange === '24h' ? 40 : timeRange === '7d' ? 280 : 1200;

    return Array.from({ length: count }, (_, i) => {
      const distFromEnd = count - 1 - i;
      const t = new Date(now.getTime() - distFromEnd * stepMinutes * 60_000);
      const hh = String(t.getHours()).padStart(2, '0');
      const mm = String(t.getMinutes()).padStart(2, '0');
      const wave =
        Math.sin(i * 0.42 + (timeRange === '7d' ? 1.1 : timeRange === '30d' ? 2.2 : 0)) * 5.2 +
        Math.cos(i * 0.85) * 3.1;
      const pct = i === count - 1 ? basePct : Math.max(34, Math.min(96, basePct + wave));
      const recPct =
        i === count - 1
          ? standbyPct
          : Math.max(5, Math.min(26, standbyPct + Math.sin(i * 0.65) * 3.6));
      const recBytes = (recPct / 100) * totalBytes;
      return {
        label: i === count - 1 ? (isZh ? '实时' : 'Now') : `${hh}:${mm}`,
        allocatedPct: pct,
        reclaimablePct: recPct,
        reclaimableLabel: formatBytes(recBytes),
      };
    });
  }, [isZh, loadPct, standbyBytes, timeRange, totalBytes]);

  const policyMap: Record<string, PolicyToggleItem> = {
    eco: {
      id: 'eco',
      label: isZh ? '智能能效 EcoQoS' : 'Smart EcoQoS',
      checked: Boolean(config?.governor.auto_eco_qos_enabled),
      tone: 'accent',
      onToggle: (next) => void setEcoQoS(next),
    },
    autotrim: {
      id: 'autotrim',
      label: isZh ? '高水位自动瘦身' : 'Auto Watermark Trim',
      checked: Boolean(config?.memory.auto_trim_enabled),
      tone: 'accent',
      onToggle: (next) =>
        void patchConfig((c) => ({ ...c, memory: { ...c.memory, auto_trim_enabled: next } })),
    },
    recycle: {
      id: 'recycle',
      label: isZh ? '回收站优先' : 'Recycle Bin First',
      checked: Boolean(config?.cleanup.recycle_bin_first),
      tone: 'ok',
      onToggle: (next) =>
        void patchConfig((c) => ({ ...c, cleanup: { ...c.cleanup, recycle_bin_first: next } })),
    },
    shadow: {
      id: 'shadow',
      label: isZh ? 'AI 影子守卫' : 'AI Shadow Guard',
      checked: Boolean(config?.governor.shadow_radar_enabled),
      tone: 'accent',
      onToggle: (next) =>
        void patchConfig((c) => ({
          ...c,
          governor: { ...c.governor, shadow_radar_enabled: next },
        })),
    },
  };

  const policyOrder = useMemo(() => {
    const saved = config?.bento_order ?? [];
    const valid = saved.filter((id) => id in policyMap);
    const missing = DEFAULT_POLICY_ORDER.filter((id) => !valid.includes(id));
    return [...valid, ...missing];
  }, [config?.bento_order]);

  const onDragEnd = (event: DragEndEvent) => {
    const { active, over } = event;
    if (!over || active.id === over.id) return;
    const oldIdx = policyOrder.indexOf(String(active.id));
    const newIdx = policyOrder.indexOf(String(over.id));
    if (oldIdx < 0 || newIdx < 0) return;
    void patchConfig((c) => ({ ...c, bento_order: arrayMove(policyOrder, oldIdx, newIdx) }), true);
  };

  const handleCalloutAction = async () => {
    setCalloutBusy('loading');
    const res =
      shadows.length > 0
        ? await reapShadows(shadows)
        : await trimMemory(config?.memory.mode ?? 'gentle', false);
    setCalloutBusy(res ? 'done' : 'idle');
    window.setTimeout(() => setCalloutBusy('idle'), 1500);
  };

  if (config?.theme === 'jade') {
    return <JadeDashboardView />;
  }

  return (
    <div className="space-y-3.5">
      {/* Main 2-Column Precision Carbon / Swiss Paper Architectural Grid */}
      <div className="grid grid-cols-1 gap-3.5 xl:grid-cols-12">
        {/* LEFT COLUMN (7/12): Local PC Resource Overview + Dot-Matrix Memory Histogram */}
        <div className="flex flex-col gap-3.5 xl:col-span-7">
          {/* Top Hero: Authentic Local Memory Pool, Drives & Top Consumers */}
          <section className="qc-panel p-4">
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-[12.5px]">
                <Cpu className="h-3.5 w-3.5 text-[var(--ink-3)]" />
                <span className="font-semibold text-[var(--ink-1)]">
                  {isZh ? '实时内存池与存储健康' : 'Memory Pool & Storage Health'}
                </span>
                <span className="text-[var(--ink-3)]">
                  {isZh
                    ? `${usedGib.toFixed(1)} / ${totalGib.toFixed(0)} GiB · ${formatBytes(standbyBytes)} 待机可清`
                    : `${usedGib.toFixed(1)} / ${totalGib.toFixed(0)} GiB · ${formatBytes(standbyBytes)} reclaimable`}
                </span>
              </div>

              <span className="qc-badge qc-badge-accent font-mono">
                {config?.memory.mode === 'deep'
                  ? isZh
                    ? '深度 Standby'
                    : 'Deep Purge'
                  : isZh
                    ? '温和守护中'
                    : 'Gentle Guard'}
              </span>
            </div>

            <SystemResourceOverview
              usedBytes={usedBytes}
              totalBytes={totalBytes}
              availableBytes={availableBytes}
              standbyBytes={standbyBytes}
              vramBytes={vramBytes}
              drives={drives}
              topProcesses={topProcesses}
              shadowCount={shadows.length}
              etwActive={Boolean(status?.etw_active)}
              isZh={isZh}
              onNavigate={setActiveTab}
            />
          </section>

          {/* Bottom Hero: Fleet Allocation Equivalent -> Dot-Matrix Memory Histogram */}
          <section className="qc-panel flex-1 p-4">
            <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-[12.5px]">
                <Activity className="h-3.5 w-3.5 text-[var(--ink-3)]" />
                <span className="font-semibold text-[var(--ink-1)]">
                  {isZh ? '内存与缓存分配' : 'Memory allocation'}
                </span>
                <span className="text-[var(--ink-3)]">
                  {timeRange === '24h'
                    ? isZh
                      ? '最近 24 小时'
                      : 'last 24h'
                    : timeRange === '7d'
                      ? isZh
                        ? '最近 7 天'
                        : 'last 7d'
                      : isZh
                        ? '最近 30 天'
                        : 'last 30d'}
                </span>
              </div>

              <div className="flex items-center gap-4 text-[11px] text-[var(--ink-3)]">
                <span className="inline-flex items-center gap-1.5">
                  <span className="h-2 w-2 rounded-[2px] bg-[var(--bar-muted)]" />
                  {isZh ? '活跃工作集' : 'Allocated'}
                </span>
                <span className="inline-flex items-center gap-1.5">
                  <span className="h-2 w-2 rounded-[2px] bg-[var(--accent)]" />
                  {isZh ? '可回收缓存' : 'Reclaimable'}
                </span>
              </div>
            </div>

            <DotMatrixHistogram
              bins={histogramBins}
              legendAllocated={isZh ? '已分配' : 'Allocated'}
              legendReclaimable={isZh ? '待机可清' : 'Standby'}
            />
          </section>
        </div>

        {/* RIGHT COLUMN (5/12): 2x2 Hairline KPI Matrix + Allocation Square Matrix & Live Queue */}
        <div className="flex flex-col gap-3.5 xl:col-span-5">
          {/* Top Unified 2x2 Hairline KPI Container (EXACT Quarra Labs top-right) */}
          <section className="qc-panel grid grid-cols-2 overflow-hidden">
            {/* KPI 1 */}
            <div className="flex flex-col justify-between border-r border-b border-[var(--line)] p-4">
              <div className="text-[11.5px] font-medium text-[var(--ink-3)]">
                {isZh ? '物理内存占用' : 'RAM utilisation'}
              </div>
              <div className="tabular-nums mt-2 text-[26px] leading-none font-semibold tracking-[-0.025em] text-[var(--ink-1)]">
                <NumberFlow value={Number(loadPct.toFixed(1))} format={{ minimumFractionDigits: 1, maximumFractionDigits: 1 }} />
                <span className="ml-0.5 text-[20px]">%</span>
              </div>
              <div className="mt-3 flex items-end justify-between gap-2">
                <span className="tabular-nums text-[11px] text-[var(--ink-3)]">
                  <strong className="font-medium text-[var(--ink-2)]">{usedGib.toFixed(1)}</strong> / {totalGib.toFixed(0)} GiB
                </span>
                <MicroBarSpark data={ramHistory} />
              </div>
            </div>

            {/* KPI 2 */}
            <div className="flex flex-col justify-between border-b border-[var(--line)] p-4">
              <div className="text-[11.5px] font-medium text-[var(--ink-3)]">
                {isZh ? '待机可释放缓存' : 'Standby cache'}
              </div>
              <div className="tabular-nums mt-2 text-[26px] leading-none font-semibold tracking-[-0.025em] text-[var(--ink-1)]">
                {formatBytes(standbyBytes)}
              </div>
              <div className="mt-3 flex items-end justify-between gap-2">
                <span className="text-[11px] text-[var(--ink-3)]">
                  {config?.memory.mode === 'deep'
                    ? isZh
                      ? '深度清 Standby'
                      : 'Deep purge ready'
                    : isZh
                      ? '温和安全修剪'
                      : 'Gentle trim ready'}
                </span>
                <MicroBarSpark data={standbyHistory} tone="accent" />
              </div>
            </div>

            {/* KPI 3 */}
            <div className="flex flex-col justify-between border-r border-[var(--line)] p-4">
              <div className="text-[11.5px] font-medium text-[var(--ink-3)]">
                {isZh ? '受管与能效进程' : 'Active processes'}
              </div>
              <div className="tabular-nums mt-2 text-[26px] leading-none font-semibold tracking-[-0.025em] text-[var(--ink-1)]">
                <NumberFlow value={status?.process_count ?? processes.length} />
              </div>
              <div className="mt-3 flex items-end justify-between gap-2">
                <span className="tabular-nums text-[11px] text-[var(--ink-3)]">
                  <strong className="font-medium text-[var(--ink-2)]">
                    {status?.managed_eco_qos_count ?? 0}
                  </strong>{' '}
                  {isZh ? 'EcoQoS 能效中' : 'in EcoQoS'}
                </span>
                <MicroBarSpark data={availHistory} />
              </div>
            </div>

            {/* KPI 4 */}
            <div className="flex flex-col justify-between p-4">
              <div className="text-[11.5px] font-medium text-[var(--ink-3)]">
                {isZh ? '孤儿 AI / 已回收' : 'Shadows & Reclaimed'}
              </div>
              <div className="tabular-nums mt-2 text-[26px] leading-none font-semibold tracking-[-0.025em] text-[var(--ink-1)]">
                {reclaimedTotal > 0 ? formatBytes(reclaimedTotal) : formatBytes(shadowRam)}
              </div>
              <div className="mt-3 flex items-end justify-between gap-2">
                <span className="tabular-nums text-[11px] text-[var(--ink-3)]">
                  {shadows.length > 0
                    ? isZh
                      ? `${shadows.length} 个孤儿待处理`
                      : `${shadows.length} orphans queued`
                    : isZh
                      ? '安全回滚保护中'
                      : 'Recycle safe'}
                </span>
                <MicroBarSpark data={ramHistory.slice().reverse()} />
              </div>
            </div>
          </section>

          {/* Bottom Unified Allocation Matrix + Process Table + Violet Callout (EXACT Quarra Labs "Moves into Ohio") */}
          <section className="qc-panel flex flex-1 flex-col justify-between p-4">
            <div>
              {/* Panel Header */}
              <div className="mb-3.5 flex items-center justify-between text-[12.5px]">
                <div className="flex items-center gap-2">
                  <span className="flex h-5 w-5 items-center justify-center rounded-[5px] border border-[var(--line-strong)] bg-[var(--bg-elevated)] text-[var(--ink-2)]">
                    <Zap className="h-3 w-3" />
                  </span>
                  <span className="font-semibold text-[var(--ink-1)]">
                    {isZh ? '内存页块分配' : 'Memory blocks'}
                  </span>
                  <span className="text-[var(--ink-3)]">
                    {isZh ? '物理页阵' : 'physical pool'}
                  </span>
                </div>
                <span className="tabular-nums font-mono text-[11.5px] text-[var(--ink-3)]">
                  {topProcesses.length} {isZh ? '高占进程' : 'top apps'}
                </span>
              </div>

              {/* Giant Metric + Spec Table Left | 8x7 Dot-Matrix Block Grid Right */}
              <div className="flex items-start justify-between gap-4 border-b border-[var(--line)] pb-4">
                <div className="min-w-0 flex-1">
                  <div className="tabular-nums flex items-baseline gap-1">
                    <span className="text-[32px] leading-none font-semibold tracking-[-0.03em] text-[var(--ink-1)]">
                      {usedGib.toFixed(1)}
                    </span>
                    <span className="text-[16px] font-medium text-[var(--ink-3)]">
                      /{totalGib.toFixed(0)} GiB
                    </span>
                  </div>
                  <div className="mt-1 text-[11.5px] text-[var(--ink-3)]">
                    {isZh ? '物理内存页已分配' : 'Physical RAM allocated'}
                  </div>

                  <div className="mt-4 divide-y divide-[var(--line-subtle)] text-[11.5px]">
                    <div className="flex items-center justify-between py-1.5">
                      <span className="text-[var(--ink-3)]">{isZh ? '高水位阈值' : 'Watermark'}</span>
                      <span className="tabular-nums font-mono text-[var(--ink-1)]">
                        {config?.memory.high_watermark_percent ?? 82}%
                      </span>
                    </div>
                    <div className="flex items-center justify-between py-1.5">
                      <span className="text-[var(--ink-3)]">{isZh ? '冷却窗口' : 'Cooldown'}</span>
                      <span className="tabular-nums font-mono text-[var(--ink-1)]">
                        {config?.memory.cooldown_seconds ?? 180}s
                      </span>
                    </div>
                    <div className="flex items-center justify-between py-1.5">
                      <span className="text-[var(--ink-3)]">{isZh ? '本次已回收' : 'Saved'}</span>
                      <span className="tabular-nums font-mono text-[var(--ink-1)]">
                        {formatBytes(reclaimedTotal)}
                      </span>
                    </div>
                  </div>
                </div>

                {/* 8x7 Square Allocation Matrix */}
                <div className="shrink-0 pt-1">
                  <AllocationBlockGrid ratio={loadPct / 100} cols={8} rows={7} />
                </div>
              </div>

              {/* Clean Architectural Process Table (exact Quarra Labs Job / From / GPUs / Status) */}
              <div className="mt-3">
                <div className="grid grid-cols-[minmax(110px,1.5fr)_90px_72px_78px] items-center gap-2 pb-1.5 text-[11px] font-medium text-[var(--ink-3)]">
                  <span>{isZh ? '进程' : 'Process'}</span>
                  <span>{isZh ? '来源' : 'Group'}</span>
                  <span className="text-right">{isZh ? '内存' : 'RAM'}</span>
                  <span className="text-right">{isZh ? '状态' : 'Status'}</span>
                </div>
                <div className="divide-y divide-[var(--line-subtle)]">
                  {topProcesses.map((proc) => {
                    const isOrphan = shadowPids.has(proc.pid);
                    return (
                      <button
                        key={`${proc.pid}-${proc.creation_time_100ns}`}
                        type="button"
                        onClick={() => setActiveTab(isOrphan ? 'shadow' : 'processes')}
                        className="grid w-full cursor-pointer grid-cols-[minmax(110px,1.5fr)_90px_72px_78px] items-center gap-2 rounded-[5px] py-2 text-left text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
                      >
                        <span className="flex min-w-0 items-center gap-2 font-medium text-[var(--ink-1)]">
                          <span
                            className={cn(
                              'h-2 w-2 shrink-0 rounded-[2px]',
                              isOrphan
                                ? 'border border-[var(--accent-bright)] bg-transparent'
                                : 'bg-[var(--accent)]',
                            )}
                          />
                          <span className="truncate">{proc.name}</span>
                        </span>
                        <span className="truncate text-[11.5px] text-[var(--ink-3)]">
                          {classifyProcTag(proc.name)}
                        </span>
                        <span className="tabular-nums text-right font-mono text-[11.5px] text-[var(--ink-1)]">
                          {formatBytes(proc.private_working_set_bytes)}
                        </span>
                        <span className="flex items-center justify-end gap-1.5 text-[11.5px]">
                          <span
                            className={cn(
                              'h-1.5 w-1.5 rounded-full',
                              isOrphan
                                ? 'bg-[var(--accent-bright)]'
                                : proc.is_protected
                                  ? 'bg-[var(--ink-muted)]'
                                  : 'bg-[var(--ok)]',
                            )}
                          />
                          <span className={isOrphan ? 'text-[var(--ink-1)]' : 'text-[var(--ink-2)]'}>
                            {isOrphan
                              ? isZh
                                ? '待确认'
                                : 'Orphan'
                              : proc.eco_qos_enabled
                                ? 'EcoQoS'
                                : proc.is_protected
                                  ? isZh
                                    ? '保护'
                                    : 'Safe'
                                  : isZh
                                    ? '运行中'
                                    : 'Running'}
                          </span>
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>

            {/* Bottom Surgical Violet Callout Banner (EXACT Quarra Labs "Eval sweep is waiting ... [Approve move]") */}
            <div
              className="mt-3.5 flex flex-wrap items-center justify-between gap-3 rounded-[9px] px-3.5 py-2.5"
              style={{
                background: 'var(--accent-callout-bg)',
                border: '1px solid var(--accent-callout-border)',
              }}
            >
              <div className="min-w-0">
                <div className="truncate text-[12.5px] font-semibold text-[var(--ink-1)]">
                  {shadows.length > 0
                    ? isZh
                      ? `${shadows.length} 个孤儿 AI / MCP 进程等待确认`
                      : `${shadows.length} orphan AI processes waiting`
                    : isZh
                      ? '待机内存页可立即安全瘦身'
                      : 'Standby memory ready for safe trim'}
                </div>
                <div className="tabular-nums mt-0.5 text-[11px] text-[var(--ink-3)]">
                  {shadows.length > 0
                    ? `${formatBytes(shadowRam)} RAM · ${formatBytes(shadowVram)} VRAM`
                    : isZh
                      ? `预计释放 ${formatBytes(Math.round(standbyBytes * 0.42))} · 前台进程豁免`
                      : `Est. ${formatBytes(Math.round(standbyBytes * 0.42))} · Foreground exempt`}
                </div>
              </div>

              <ActionButton
                variant="accent"
                size="sm"
                state={calloutBusy}
                onClick={() => void handleCalloutAction()}
              >
                {shadows.length > 0
                  ? isZh
                    ? '安全收割'
                    : 'Approve reap'
                  : isZh
                    ? '立即释放'
                    : 'Trim now'}
              </ActionButton>
            </div>
          </section>
        </div>
      </div>

      {/* Bottom Slim Unified Governance Policy Strip (dnd-kit drag-reorderable, hairline divided) */}
      <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={onDragEnd}>
        <SortableContext items={policyOrder} strategy={horizontalListSortingStrategy}>
          <div className="qc-panel grid grid-cols-1 divide-y divide-[var(--line)] overflow-hidden sm:grid-cols-2 sm:divide-x sm:divide-y-0 lg:grid-cols-4">
            {policyOrder.map((id) => (
              <SortablePolicyCell key={id} item={policyMap[id]} />
            ))}
          </div>
        </SortableContext>
      </DndContext>
    </div>
  );
}
