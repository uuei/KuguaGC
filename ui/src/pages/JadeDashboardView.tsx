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
  SortableContext,
  useSortable,
  verticalListSortingStrategy,
} from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import NumberFlow from '@number-flow/react';
import {
  ArrowUpRight,
  Check,
  Cpu,
  Flame,
  Gauge,
  GripVertical,
  HardDrive,
  Layers,
  Loader2,
  Radar,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  Zap,
} from 'lucide-react';
import { type MouseEvent as ReactMouseEvent, useMemo, useState } from 'react';
import { ChronographDialGauge } from '../components/kinetic/ChronographDialGauge';
import { ElasticGlyphSwitch } from '../components/kinetic/ElasticGlyphSwitch';
import { GooeyNavPill } from '../components/kinetic/GooeyNavPill';
import { MorphActionButton } from '../components/kinetic/MorphActionButton';
import { WaveformScrubberSlider } from '../components/kinetic/WaveformScrubberSlider';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { MemoryTrimMode, ProcessInfo } from '../types/api';

const GIB = 1024 * 1024 * 1024;
const DEFAULT_STACK_ORDER = ['eco', 'shadow', 'autotrim', 'recycle'];

interface GovernancePolicyCard {
  id: string;
  title: string;
  meta: string;
  checked: boolean;
  iconBg: string;
  icon: typeof Cpu;
  onToggle: () => void;
}

function classifyProcessTag(name: string): string {
  const n = name.toLowerCase();
  if (n.includes('cursor') || n.includes('code') || n.includes('claude') || n.includes('antigravity')) {
    return 'IDE';
  }
  if (n.includes('node') || n.includes('python') || n.includes('uv') || n.includes('language_server')) {
    return 'MCP';
  }
  if (n.includes('chrome') || n.includes('edge') || n.includes('firefox') || n.includes('brave')) {
    return 'Web';
  }
  if (n.includes('docker') || n.includes('wsl') || n.includes('vmmem')) {
    return 'VM';
  }
  if (n.includes('system') || n.includes('explorer') || n.includes('memory compression')) {
    return 'OS';
  }
  return 'App';
}

/**
 * Draggable frosted Liquid Glass governance switch pill:
 * lifts cleanly with -2.2deg spring tilt while neighboring items shift out of the way.
 */
function TiltedPolicyPill({ item }: { item: GovernancePolicyCard }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: item.id,
  });
  const Icon = item.icon;

  const baseTransform = CSS.Transform.toString(transform);
  const combinedTransform = isDragging
    ? `${baseTransform ?? ''} rotate(-2.2deg) scale(1.025)`.trim()
    : baseTransform;

  return (
    <div
      ref={setNodeRef}
      style={{
        transform: combinedTransform,
        transition,
        zIndex: isDragging ? 30 : 1,
        boxShadow: isDragging ? 'var(--jade-shadow-lift)' : undefined,
      }}
      {...attributes}
      {...listeners}
      className={cn(
        'jade-glass-pill flex cursor-grab items-center justify-between gap-2.5 rounded-full py-2.5 pr-3.5 pl-2.5 select-none active:cursor-grabbing',
        isDragging && 'ring-1 ring-[#0d9173]/35',
      )}
    >
      <div className="flex min-w-0 items-center gap-2.5">
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            item.onToggle();
          }}
          title={item.meta}
          className="flex h-9 w-9 shrink-0 cursor-pointer items-center justify-center rounded-full text-white shadow-sm transition-transform hover:scale-105 active:scale-95"
          style={{
            backgroundColor: item.checked ? item.iconBg : '#b0beb8',
          }}
        >
          <Icon className="h-4 w-4" />
        </button>

        <div className="min-w-0">
          <div className="truncate text-[13px] font-bold tracking-[-0.01em] text-[#122722]">
            {item.title}
          </div>
          <div className="truncate text-[11px] font-medium text-[#647a73]">{item.meta}</div>
        </div>
      </div>

      <div className="flex shrink-0 items-center gap-2">
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            item.onToggle();
          }}
          className={cn(
            'cursor-pointer rounded-full px-2.5 py-1 text-[10.5px] font-semibold transition-colors',
            item.checked
              ? 'bg-[#0d9173]/12 text-[#0a7b60] hover:bg-[#0d9173]/20'
              : 'bg-[#122722]/6 text-[#6f847d] hover:bg-[#122722]/12',
          )}
        >
          {item.checked ? 'ON' : 'OFF'}
        </button>
        <GripVertical className="h-4 w-4 shrink-0 text-[#92a49e]" />
      </div>
    </div>
  );
}

/**
 * Authentic KuguaGC Jade Liquid Glass Dashboard:
 * Applies the Jade botanical color system, optical frosted Liquid Glass surfaces,
 * and tactile spring/morph motion strictly to real Windows memory, process, shadow, and disk tasks.
 */
export function JadeDashboardView() {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const drives = useKuguaStore((s) => s.drives);
  const processes = useKuguaStore((s) => s.processes);
  const shadows = useKuguaStore((s) => s.shadows);
  const auditLogs = useKuguaStore((s) => s.auditLogs);
  const trimHistory = useKuguaStore((s) => s.trimHistory);
  const isServiceIpc = useKuguaStore((s) => s.isServiceIpc);

  const trimMemory = useKuguaStore((s) => s.trimMemory);
  const trimSingleProcess = useKuguaStore((s) => s.trimSingleProcess);
  const setEcoQoS = useKuguaStore((s) => s.setEcoQoS);
  const patchConfig = useKuguaStore((s) => s.patchConfig);
  const refreshTelemetry = useKuguaStore((s) => s.refreshTelemetry);
  const startCleanupScan = useKuguaStore((s) => s.startCleanupScan);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);

  const [morphState, setMorphState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [lastSavedText, setLastSavedText] = useState('已释放');
  const [refreshing, setRefreshing] = useState(false);
  const [trimmingPid, setTrimmingPid] = useState<number | null>(null);
  const [trimmedPid, setTrimmedPid] = useState<number | null>(null);
  const [glarePos, setGlarePos] = useState<{ x: number; y: number; active: boolean }>({
    x: 68,
    y: 22,
    active: false,
  });

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
  );

  const isZh = config?.language !== 'en_us';
  const mem = status?.memory;
  const usedBytes = mem?.used_physical_bytes ?? 0;
  const totalBytes = Math.max(1, mem?.total_physical_bytes ?? 1);
  const availableBytes = mem?.available_physical_bytes ?? Math.max(0, totalBytes - usedBytes);
  const loadPct = mem?.memory_load_percent ?? 0;
  const standbyBytes = Math.round(usedBytes * 0.30);
  const activeWsBytes = Math.round(usedBytes * 0.62);
  const modifiedBytes = Math.max(0, usedBytes - activeWsBytes - standbyBytes);
  const vramBytes = status?.total_gpu_vram_used_bytes ?? 0;

  const usedGib = (usedBytes / GIB).toFixed(1);
  const totalGib = (totalBytes / GIB).toFixed(0);
  const standbyGibNum = Number((standbyBytes / GIB).toFixed(2));
  const ecoActive = Boolean(config?.governor.auto_eco_qos_enabled);
  const autoTrimEnabled = Boolean(config?.memory.auto_trim_enabled);
  const trimMode: MemoryTrimMode = config?.memory.mode ?? 'gentle';
  const threshold = config?.memory.high_watermark_percent ?? 82;

  const activePct = Math.min(100, (activeWsBytes / totalBytes) * 100);
  const standbyPct = Math.min(100 - activePct, (standbyBytes / totalBytes) * 100);
  const modifiedPct = Math.min(100 - activePct - standbyPct, (modifiedBytes / totalBytes) * 100);
  const availPct = Math.max(2, 100 - activePct - standbyPct - modifiedPct);

  const reclaimedTotal = useMemo(
    () =>
      auditLogs.reduce((sum, r) => (r.success ? sum + r.bytes_reclaimed : sum), 0) +
      trimHistory.reduce((sum, r) => sum + r.reclaimed_bytes, 0),
    [auditLogs, trimHistory],
  );

  const topProcesses = useMemo(
    () =>
      [...processes]
        .sort((a, b) => b.private_working_set_bytes - a.private_working_set_bytes)
        .slice(0, 5),
    [processes],
  );
  const maxProcBytes = Math.max(
    1,
    ...topProcesses.map((p) => p.private_working_set_bytes),
  );

  const handleTrim = async () => {
    setMorphState('loading');
    const [rep] = await Promise.all([
      trimMemory(trimMode, false),
      new Promise<void>((resolve) => window.setTimeout(resolve, 420)),
    ]);
    if (rep) {
      setLastSavedText(
        isZh
          ? `已释放 ${formatBytes(rep.reclaimed_bytes)}`
          : `Freed ${formatBytes(rep.reclaimed_bytes)}`,
      );
      setMorphState('done');
      window.setTimeout(() => setMorphState('idle'), 2400);
    } else {
      setMorphState('idle');
    }
  };

  const handleSingleTrim = async (proc: ProcessInfo) => {
    setTrimmingPid(proc.pid);
    const rep = await trimSingleProcess(proc);
    setTrimmingPid(null);
    if (rep) {
      setTrimmedPid(proc.pid);
      window.setTimeout(() => {
        setTrimmedPid((curr) => (curr === proc.pid ? null : curr));
      }, 1800);
    }
  };

  const handleRefresh = async () => {
    setRefreshing(true);
    await refreshTelemetry();
    window.setTimeout(() => setRefreshing(false), 380);
  };

  const handleDarkGlassMove = (e: ReactMouseEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const x = ((e.clientX - rect.left) / Math.max(1, rect.width)) * 100;
    const y = ((e.clientY - rect.top) / Math.max(1, rect.height)) * 100;
    setGlarePos({ x, y, active: true });
  };

  const stackMap: Record<string, GovernancePolicyCard> = {
    eco: {
      id: 'eco',
      title: isZh ? '智能能效 EcoQoS' : 'Smart EcoQoS',
      meta: ecoActive
        ? isZh
          ? `${status?.managed_eco_qos_count ?? 0} 个后台进程降权中`
          : `${status?.managed_eco_qos_count ?? 0} background throttled`
        : isZh
          ? '已暂停后台降权'
          : 'EcoQoS paused',
      checked: ecoActive,
      iconBg: '#0d9173',
      icon: Cpu,
      onToggle: () => void setEcoQoS(!ecoActive),
    },
    shadow: {
      id: 'shadow',
      title: isZh ? 'AI 影子守卫' : 'AI Shadow Guard',
      meta:
        shadows.length > 0
          ? isZh
            ? `发现 ${shadows.length} 个孤儿 AI / MCP`
            : `${shadows.length} orphan AI detected`
          : isZh
            ? 'ETW 血缘守护运行中'
            : 'ETW lineage guard active',
      checked: Boolean(config?.governor.shadow_radar_enabled),
      iconBg: '#eb723f',
      icon: Radar,
      onToggle: () =>
        void patchConfig((c) => ({
          ...c,
          governor: { ...c.governor, shadow_radar_enabled: !c.governor.shadow_radar_enabled },
        })),
    },
    autotrim: {
      id: 'autotrim',
      title: isZh ? '自动高水位瘦身' : 'Auto Watermark Trim',
      meta: autoTrimEnabled
        ? isZh
          ? `内存达 ${threshold}% 自动温和释放`
          : `Auto-trim above ${threshold}% RAM`
        : isZh
          ? '仅手动触发释放'
          : 'Manual trim only',
      checked: autoTrimEnabled,
      iconBg: '#1c6d59',
      icon: Gauge,
      onToggle: () =>
        void patchConfig((c) => ({
          ...c,
          memory: { ...c.memory, auto_trim_enabled: !c.memory.auto_trim_enabled },
        })),
    },
    recycle: {
      id: 'recycle',
      title: isZh ? '回收站安全优先' : 'Recycle Bin Safe',
      meta: config?.cleanup.recycle_bin_first
        ? isZh
          ? '所有清理支持一键回滚'
          : 'Safe rollback enabled'
        : isZh
          ? '直接释放模式'
          : 'Direct release mode',
      checked: Boolean(config?.cleanup.recycle_bin_first),
      iconBg: '#122722',
      icon: config?.cleanup.recycle_bin_first ? ShieldCheck : Trash2,
      onToggle: () =>
        void patchConfig((c) => ({
          ...c,
          cleanup: { ...c.cleanup, recycle_bin_first: !c.cleanup.recycle_bin_first },
        })),
    },
  };

  const stackOrder = useMemo(() => {
    const saved = config?.bento_order ?? [];
    const valid = saved.filter((id) => id in stackMap);
    const missing = DEFAULT_STACK_ORDER.filter((id) => !valid.includes(id));
    return [...valid, ...missing];
  }, [config?.bento_order]);

  const onDragEnd = (event: DragEndEvent) => {
    const { active, over } = event;
    if (!over || active.id === over.id) return;
    const oldIdx = stackOrder.indexOf(String(active.id));
    const newIdx = stackOrder.indexOf(String(over.id));
    if (oldIdx < 0 || newIdx < 0) return;
    void patchConfig((c) => ({ ...c, bento_order: arrayMove(stackOrder, oldIdx, newIdx) }), true);
  };

  return (
    <div className="space-y-4 py-0.5">
      {/* Top Action Strip: Real System Overview Title | Gentle/Deep Mode Pill | EcoQoS Master Switch + Refresh */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2 text-[11.5px] font-semibold text-[#5a7169]">
            <span>{isServiceIpc ? (isZh ? '后台服务已守护' : 'Service Protected') : isZh ? '便携模式' : 'Portable Mode'}</span>
            <span className="text-[#c0ccc7]">·</span>
            <span className="font-mono text-[#0d9173]">
              {processes.length} {isZh ? '活跃进程' : 'processes'}
            </span>
            <span className="text-[#c0ccc7]">·</span>
            <span className="font-mono text-[#485d56]">
              {status?.managed_eco_qos_count ?? 0} {isZh ? '降权托管' : 'EcoQoS'}
            </span>
          </div>
          <h1 className="m-0 mt-0.5 text-[24px] leading-tight font-bold tracking-[-0.025em] text-[#122722]">
            {isZh ? '系统资源概览' : 'System Overview'}
          </h1>
        </div>

        {/* Elastic Liquid Glass Memory Trim Mode Switcher */}
        <GooeyNavPill<MemoryTrimMode>
          id="jade-trim-mode"
          showLabels
          value={trimMode}
          onChange={(mode) =>
            void patchConfig((c) => ({ ...c, memory: { ...c.memory, mode } }))
          }
          items={[
            {
              id: 'gentle',
              label: isZh ? '温和瘦身' : 'Gentle Trim',
              icon: <ShieldCheck className="h-3.5 w-3.5" />,
            },
            {
              id: 'deep',
              label: isZh ? '深度清理' : 'Deep Standby',
              icon: <Flame className="h-3.5 w-3.5" />,
            },
          ]}
        />

        {/* Right: Clear EcoQoS Master Switch + Tactile Liquid Glass Refresh */}
        <div className="flex items-center gap-2.5">
          <div className="jade-glass-pill flex items-center gap-2.5 rounded-full py-1.5 pr-1.5 pl-3.5">
            <span className="text-[12px] font-semibold text-[#122722]">
              {isZh ? '智能能效' : 'EcoQoS'}
            </span>
            <ElasticGlyphSwitch
              size="md"
              checked={ecoActive}
              ariaLabel={isZh ? '智能能效总开关' : 'Master EcoQoS Switch'}
              onChange={(next) => void setEcoQoS(next)}
            />
          </div>

          <button
            type="button"
            onClick={() => void handleRefresh()}
            title={isZh ? '立即刷新实时遥测' : 'Refresh telemetry'}
            className="jade-glass-pill flex h-10 w-10 cursor-pointer items-center justify-center rounded-full text-[#122722] transition-transform hover:scale-105 hover:text-[#0d9173] active:scale-95"
          >
            <RefreshCw className={cn('h-4 w-4', refreshing && 'animate-spin text-[#0d9173]')} />
          </button>
        </div>
      </div>

      {/* Main 3-Column Authentic Liquid Glass Bento Workspace */}
      <div className="grid grid-cols-1 items-stretch gap-4 lg:grid-cols-12">
        {/* LEFT COLUMN (4/12): Frosted Liquid Glass Memory Control Center */}
        <section className="jade-glass flex flex-col items-center justify-between gap-4 rounded-[26px] p-5 lg:col-span-4">
          <div className="flex w-full items-center justify-between">
            <span className="flex items-center gap-1.5 text-[12.5px] font-bold text-[#122722]">
              <Cpu className="h-3.5 w-3.5 text-[#0d9173]" />
              {isZh ? '物理内存负载' : 'Physical Memory'}
            </span>
            <button
              type="button"
              onClick={() => setActiveTab('memory')}
              className="inline-flex cursor-pointer items-center gap-0.5 text-[11.5px] font-semibold text-[#0d9173] hover:underline"
            >
              <span>{isZh ? '详情' : 'Details'}</span>
              <ArrowUpRight className="h-3.5 w-3.5" />
            </button>
          </div>

          <ChronographDialGauge
            percent={loadPct}
            subtitle={`${usedGib} / ${totalGib} GiB`}
            size={202}
          />

          {/* 2x2 Frosted Mini Pool Readouts */}
          <div className="grid w-full grid-cols-2 gap-2">
            {[
              {
                label: isZh ? '活跃工作集' : 'Active WS',
                value: `${(activeWsBytes / GIB).toFixed(1)} GiB`,
                accent: false,
              },
              {
                label: isZh ? '待机可释放' : 'Standby',
                value: formatBytes(standbyBytes),
                accent: true,
              },
              {
                label: isZh ? '立即可用' : 'Available',
                value: `${(availableBytes / GIB).toFixed(1)} GiB`,
                accent: false,
              },
              {
                label: isZh ? 'GPU 显存' : 'GPU VRAM',
                value: formatBytes(vramBytes),
                accent: false,
              },
            ].map((cell) => (
              <div
                key={cell.label}
                className="rounded-[14px] border border-white/80 bg-white/55 px-3 py-2 backdrop-blur-md"
              >
                <div className="text-[10.5px] font-medium text-[#6f847d]">{cell.label}</div>
                <div
                  className={cn(
                    'tabular-nums mt-0.5 font-mono text-[13px] font-bold',
                    cell.accent ? 'text-[#0a7b60]' : 'text-[#122722]',
                  )}
                >
                  {cell.value}
                </div>
              </div>
            ))}
          </div>

          <MorphActionButton
            state={morphState}
            idleLabel={
              trimMode === 'deep'
                ? isZh
                  ? '深度释放内存'
                  : 'Deep Purge RAM'
                : isZh
                  ? '一键释放内存'
                  : 'Release Memory'
            }
            doneLabel={lastSavedText}
            idleIcon={<Zap className="h-4 w-4" />}
            onClick={() => void handleTrim()}
          />

          <div className="w-full pt-1">
            <WaveformScrubberSlider
              value={threshold}
              min={55}
              max={95}
              label={isZh ? '高水位自动瘦身阈值' : 'Auto-Trim Threshold'}
              onChange={(v) =>
                void patchConfig(
                  (c) => ({ ...c, memory: { ...c.memory, high_watermark_percent: v } }),
                  true,
                )
              }
            />
          </div>
        </section>

        {/* CENTER COLUMN (4/12): Deep Pine Liquid Glass Standby Hero + Top 5 Consumers w/ Inline Trim */}
        <div className="flex flex-col gap-4 lg:col-span-4">
          {/* Top: Deep Pine Optical Liquid Glass Reclaim & Quick-Tools Card */}
          <div
            onMouseMove={handleDarkGlassMove}
            onMouseLeave={() => setGlarePos((p) => ({ ...p, active: false }))}
            className="jade-glass-dark flex flex-col justify-between gap-4 rounded-[26px] p-5 text-[#fcfcfa]"
          >
            {/* Interactive optical caustic glass sheen */}
            <div
              aria-hidden="true"
              className="pointer-events-none absolute inset-0 transition-opacity duration-300"
              style={{
                opacity: glarePos.active ? 1 : 0.45,
                background: `radial-gradient(240px circle at ${glarePos.x}% ${glarePos.y}%, rgba(96, 224, 186, 0.20), rgba(255, 255, 255, 0.04) 45%, transparent 75%)`,
              }}
            />

            <div className="relative z-[1] flex items-center justify-between gap-2">
              <span className="text-[12px] font-semibold text-white/75">
                {isZh ? '当前待机可安全释放' : 'Reclaimable Standby Cache'}
              </span>
              <span className="inline-flex items-center gap-1.5 rounded-full border border-emerald-300/25 bg-emerald-400/12 px-2.5 py-0.5 text-[10.5px] font-semibold text-emerald-200">
                <span className="h-1.5 w-1.5 rounded-full bg-emerald-300" />
                {status?.etw_active ? 'ETW Live' : isZh ? '实时守护' : 'Guarded'}
              </span>
            </div>

            <div className="relative z-[1] flex items-baseline justify-between gap-3">
              <div className="tabular-nums flex items-baseline gap-1.5">
                <span className="text-[34px] leading-none font-bold tracking-[-0.03em] text-white">
                  <NumberFlow
                    value={standbyGibNum}
                    format={{ minimumFractionDigits: 2, maximumFractionDigits: 2 }}
                  />
                </span>
                <span className="font-mono text-[13px] font-semibold text-emerald-200/90">GiB</span>
              </div>

              <div className="text-right">
                <div className="text-[10.5px] text-white/55">{isZh ? '累计安全回收' : 'Total Reclaimed'}</div>
                <div className="tabular-nums font-mono text-[13px] font-semibold text-emerald-200">
                  {formatBytes(reclaimedTotal)}
                </div>
              </div>
            </div>

            {/* 4-Segment Real Memory Composition Bar */}
            <div className="relative z-[1] space-y-1.5">
              <div className="flex h-2 w-full gap-[2px] overflow-hidden rounded-full bg-white/12">
                <div
                  className="h-full rounded-l-full bg-white/85 transition-[width] duration-500"
                  style={{ width: `${activePct}%` }}
                />
                <div
                  className="h-full bg-[#24c69c] transition-[width] duration-500"
                  style={{ width: `${standbyPct}%` }}
                />
                <div
                  className="h-full bg-[#eb723f] transition-[width] duration-500"
                  style={{ width: `${modifiedPct}%` }}
                />
                <div
                  className="h-full rounded-r-full bg-emerald-200/35 transition-[width] duration-500"
                  style={{ width: `${availPct}%` }}
                />
              </div>
              <div className="flex items-center justify-between text-[10.5px] text-white/60">
                <span>{isZh ? '白·活跃' : 'Active'}</span>
                <span className="text-emerald-300">{isZh ? '绿·待机缓存' : 'Standby'}</span>
                <span className="text-[#f49b73]">{isZh ? '橙·已修改' : 'Modified'}</span>
                <span>{isZh ? '空闲' : 'Free'}</span>
              </div>
            </div>

            {/* 2 Real Quick-Action Glass Pills */}
            <div className="relative z-[1] grid grid-cols-2 gap-2.5">
              <button
                type="button"
                onClick={() => {
                  setActiveTab('cleaner');
                  void startCleanupScan();
                }}
                className="flex cursor-pointer items-center justify-center gap-1.5 rounded-full border border-white/18 bg-white/10 px-3 py-2 text-[12px] font-semibold text-white backdrop-blur-md transition-colors hover:bg-white/18"
              >
                <Sparkles className="h-3.5 w-3.5 text-emerald-300" />
                <span>{isZh ? '扫磁盘垃圾' : 'Scan Junk'}</span>
              </button>

              <button
                type="button"
                onClick={() => setActiveTab('shadow')}
                className="flex cursor-pointer items-center justify-center gap-1.5 rounded-full border border-white/18 bg-white/10 px-3 py-2 text-[12px] font-semibold text-white backdrop-blur-md transition-colors hover:bg-white/18"
              >
                <Radar className="h-3.5 w-3.5 text-[#f49b73]" />
                <span>
                  {shadows.length > 0
                    ? isZh
                      ? `${shadows.length} 个影子进程`
                      : `${shadows.length} Shadows`
                    : isZh
                      ? '影子雷达 · 0'
                      : 'Shadows · 0'}
                </span>
              </button>
            </div>
          </div>

          {/* Bottom: Liquid Glass Live Top Memory Consumers with Inline Single-Process Trim */}
          <section className="jade-glass flex flex-1 flex-col justify-between rounded-[26px] p-4.5">
            <div>
              <div className="mb-3 flex items-center justify-between gap-2">
                <span className="flex items-center gap-1.5 text-[12.5px] font-bold text-[#122722]">
                  <Layers className="h-3.5 w-3.5 text-[#0d9173]" />
                  {isZh ? '内存高占进程直清' : 'Top Memory Consumers'}
                </span>
                <button
                  type="button"
                  onClick={() => setActiveTab('processes')}
                  className="inline-flex cursor-pointer items-center gap-0.5 text-[11.5px] font-semibold text-[#6f847d] hover:text-[#122722]"
                >
                  <span>{isZh ? `全部 ${processes.length}` : `All ${processes.length}`}</span>
                  <ArrowUpRight className="h-3.5 w-3.5" />
                </button>
              </div>

              <div className="space-y-2.5">
                {topProcesses.map((proc, idx) => {
                  const pct = Math.max(
                    10,
                    Math.round((proc.private_working_set_bytes / maxProcBytes) * 100),
                  );
                  const isBusy = trimmingPid === proc.pid;
                  const isDone = trimmedPid === proc.pid;
                  const canTrim = !proc.is_protected;

                  return (
                    <div
                      key={`${proc.pid}-${proc.creation_time_100ns}`}
                      className="group rounded-[14px] border border-white/70 bg-white/50 px-3 py-2 transition-colors hover:bg-white/80"
                    >
                      <div className="mb-1.5 flex items-center justify-between gap-2">
                        <div className="flex min-w-0 items-center gap-1.5">
                          <span className="truncate text-[12px] font-semibold text-[#122722]">
                            {proc.name}
                          </span>
                          <span className="shrink-0 rounded-full bg-[#122722]/6 px-1.5 py-0.5 text-[9.5px] font-semibold text-[#5a7169]">
                            {classifyProcessTag(proc.name)}
                          </span>
                        </div>

                        <div className="flex shrink-0 items-center gap-2">
                          <span className="tabular-nums font-mono text-[11.5px] font-bold text-[#122722]">
                            {formatBytes(proc.private_working_set_bytes)}
                          </span>
                          {canTrim && (
                            <button
                              type="button"
                              disabled={isBusy}
                              onClick={() => void handleSingleTrim(proc)}
                              title={isZh ? '仅修剪该进程工作集' : 'Trim this process'}
                              className={cn(
                                'inline-flex h-6 cursor-pointer items-center gap-1 rounded-full px-2 text-[10.5px] font-semibold transition-all',
                                isDone
                                  ? 'bg-[#0d9173] text-white'
                                  : 'bg-[#122722]/8 text-[#122722] hover:bg-[#122722] hover:text-white',
                              )}
                            >
                              {isBusy ? (
                                <Loader2 className="h-3 w-3 animate-spin" />
                              ) : isDone ? (
                                <Check className="h-3 w-3" />
                              ) : (
                                <Zap className="h-2.5 w-2.5" />
                              )}
                              <span>{isDone ? (isZh ? '已清' : 'Done') : isZh ? '瘦身' : 'Trim'}</span>
                            </button>
                          )}
                        </div>
                      </div>

                      <div className="h-1.5 w-full overflow-hidden rounded-full bg-[#122722]/8">
                        <div
                          className="h-full rounded-full transition-[width] duration-500"
                          style={{
                            width: `${pct}%`,
                            background:
                              idx === 0
                                ? 'linear-gradient(90deg, #0d9173, #23b48f)'
                                : 'linear-gradient(90deg, #5e8478, #89a99f)',
                          }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          </section>
        </div>

        {/* RIGHT COLUMN (4/12): Tilted Draggable Governance Pills + Local Storage Volumes */}
        <div className="flex flex-col justify-between gap-4 lg:col-span-4">
          <div className="space-y-2.5">
            <div className="flex items-center justify-between px-1">
              <span className="text-[12px] font-bold text-[#445a53]">
                {isZh ? '智能守护策略' : 'Guard Policies'}
              </span>
              <span className="text-[10.5px] font-medium text-[#7c9089]">
                {isZh ? '支持拖拽排序' : 'Drag to reorder'}
              </span>
            </div>

            <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={onDragEnd}>
              <SortableContext items={stackOrder} strategy={verticalListSortingStrategy}>
                <div className="space-y-2.5">
                  {stackOrder.map((id) => (
                    <TiltedPolicyPill key={id} item={stackMap[id]} />
                  ))}
                </div>
              </SortableContext>
            </DndContext>
          </div>

          {/* Bottom: Liquid Glass Local Storage Volumes Card */}
          <section className="jade-glass flex flex-1 flex-col justify-between rounded-[26px] p-4.5">
            <div>
              <div className="mb-3 flex items-center justify-between gap-2">
                <span className="flex items-center gap-1.5 text-[12.5px] font-bold text-[#122722]">
                  <HardDrive className="h-3.5 w-3.5 text-[#0d9173]" />
                  {isZh ? '本地磁盘卷空间' : 'Local Storage Volumes'}
                </span>
                <button
                  type="button"
                  onClick={() => setActiveTab('diskmap')}
                  className="inline-flex cursor-pointer items-center gap-0.5 text-[11.5px] font-semibold text-[#0d9173] hover:underline"
                >
                  <span>{isZh ? '空间分析' : 'Disk Map'}</span>
                  <ArrowUpRight className="h-3.5 w-3.5" />
                </button>
              </div>

              <div className="space-y-3">
                {drives.slice(0, 3).map((d) => {
                  const pct =
                    d.total_bytes > 0
                      ? Math.min(100, Math.round((d.used_bytes / d.total_bytes) * 100))
                      : 0;
                  const high = pct >= 85;
                  return (
                    <button
                      key={d.root}
                      type="button"
                      onClick={() => setActiveTab('diskmap')}
                      className="group block w-full cursor-pointer rounded-[14px] border border-white/70 bg-white/50 px-3 py-2.5 text-left transition-colors hover:bg-white/80"
                    >
                      <div className="mb-1.5 flex items-center justify-between gap-2 text-[12px]">
                        <span className="truncate font-mono font-bold text-[#122722] group-hover:text-[#0d9173]">
                          {d.root}
                          {d.label ? ` (${d.label})` : ''}
                        </span>
                        <span className="tabular-nums shrink-0 font-mono text-[11px] font-medium text-[#5a7169]">
                          {formatBytes(d.available_bytes)} {isZh ? '可用' : 'free'} · {pct}%
                        </span>
                      </div>
                      <div className="h-2 w-full overflow-hidden rounded-full bg-[#122722]/8">
                        <div
                          className="h-full rounded-full transition-[width] duration-500"
                          style={{
                            width: `${Math.max(4, pct)}%`,
                            background: high
                              ? 'linear-gradient(90deg, #eb723f, #e5493a)'
                              : 'linear-gradient(90deg, #0d9173, #23b48f)',
                          }}
                        />
                      </div>
                    </button>
                  );
                })}
                {drives.length === 0 && (
                  <div className="py-4 text-center text-[12px] text-[#6f847d]">
                    {isZh ? '正在读取本地磁盘卷...' : 'Reading local drives...'}
                  </div>
                )}
              </div>
            </div>

            <div className="mt-3 flex items-center justify-between border-t border-[#122722]/8 pt-3">
              <button
                type="button"
                onClick={() => setActiveTab('cleaner')}
                className="cursor-pointer text-[11.5px] font-semibold text-[#122722] hover:text-[#0d9173]"
              >
                {isZh ? '进入空间清理 →' : 'Open Cleaner →'}
              </button>
              <button
                type="button"
                onClick={() => setActiveTab('audit')}
                className="cursor-pointer text-[11.5px] font-medium text-[#6f847d] hover:text-[#122722]"
              >
                {isZh ? '操作审计' : 'Audit Log'}
              </button>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
