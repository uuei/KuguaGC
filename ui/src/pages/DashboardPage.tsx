import { useState } from 'react';
import NumberFlow from '@number-flow/react';
import {
  DndContext,
  PointerSensor,
  closestCenter,
  useSensor,
  useSensors,
  type DragEndEvent,
} from '@dnd-kit/core';
import {
  SortableContext,
  arrayMove,
  horizontalListSortingStrategy,
  useSortable,
} from '@dnd-kit/sortable';
import { CSS } from '@dnd-kit/utilities';
import { Check, GripVertical, Loader2, ShieldCheck, Zap } from 'lucide-react';
import { GelSwitch, LiquidGlassCard, SparklineChart } from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { formatBytes } from '../lib/bridge';
import type {
  Language,
  NavTab,
  ProcessInfo,
  SystemStatusSummary,
  UiTheme,
  UueiPulseConfig,
} from '../types/api';

const GIB = 1024 ** 3;

interface BentoItemDef {
  id: string;
  labelZh: string;
  labelEn: string;
  subZh: string;
  subEn: string;
  checked: boolean;
  variant: 'blue' | 'emerald';
  onToggle: (next: boolean) => void;
}

function SortableBentoCard({ item, lang }: { item: BentoItemDef; lang: Language }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: item.id,
  });

  const style: React.CSSProperties = {
    transform: CSS.Transform.toString(transform),
    transition,
    zIndex: isDragging ? 40 : undefined,
    scale: isDragging ? '1.03' : undefined,
    boxShadow: isDragging
      ? '0 26px 56px rgba(15, 23, 42, 0.28), 0 0 0 2px rgba(56, 189, 248, 0.72)'
      : undefined,
  };

  return (
    <div
      ref={setNodeRef}
      style={style}
      {...attributes}
      {...listeners}
      className="liquid-glass px-4 py-3.5 flex items-center justify-between gap-3 cursor-grab active:cursor-grabbing touch-none"
    >
      <div className="relative z-10 flex items-center gap-2.5 min-w-0">
        <GripVertical size={15} className="t3 opacity-55 shrink-0" />
        <div className="min-w-0">
          <div className="text-[13.5px] font-semibold t1 truncate">
            {lang === 'zh_cn' ? item.labelZh : item.labelEn}
          </div>
          <div className="text-[11px] t3 truncate">
            {lang === 'zh_cn' ? item.subZh : item.subEn}
          </div>
        </div>
      </div>
      <div
        className="relative z-10"
        onPointerDown={(e) => e.stopPropagation()}
      >
        <GelSwitch checked={item.checked} variant={item.variant} onChange={item.onToggle} />
      </div>
    </div>
  );
}

export function DashboardPage({
  status,
  config,
  processes,
  ramHistory,
  vramHistory,
  availHistory,
  cleanupFoundBytes,
  theme,
  onNavigate,
  onTrimMemory,
  onTrimSingleProcess,
  onToggleEcoQoS,
  onPatchConfig,
}: {
  status: SystemStatusSummary;
  config: UueiPulseConfig;
  processes: ProcessInfo[];
  ramHistory: number[];
  vramHistory: number[];
  availHistory: number[];
  cleanupFoundBytes: number;
  theme: UiTheme;
  onNavigate: (tab: NavTab) => void;
  onTrimMemory: (mode: 'gentle' | 'deep') => Promise<void>;
  onTrimSingleProcess: (p: ProcessInfo) => Promise<void>;
  onToggleEcoQoS: (next: boolean) => Promise<void>;
  onPatchConfig: (patch: (prev: UueiPulseConfig) => UueiPulseConfig) => Promise<void>;
}) {
  const lang = config.language;
  const [orbState, setOrbState] = useState<'idle' | 'busy' | 'done'>('idle');
  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 6 } }));

  const mem = status.memory;
  const loadPct =
    mem.total_physical_bytes > 0
      ? Number(((mem.used_physical_bytes / mem.total_physical_bytes) * 100).toFixed(1))
      : mem.memory_load_percent;
  const usedGib = Number((mem.used_physical_bytes / GIB).toFixed(1));
  const totalGib = Number((mem.total_physical_bytes / GIB).toFixed(1));
  const availGib = Number((mem.available_physical_bytes / GIB).toFixed(1));
  const vramGib = Number((status.total_gpu_vram_used_bytes / GIB).toFixed(1));
  const circ = 2 * Math.PI * 52;
  const dashOffset = circ * (1 - Math.min(100, loadPct) / 100);

  const toggleMap: Record<string, BentoItemDef> = {
    eco: {
      id: 'eco',
      labelZh: '智能能效 EcoQoS',
      labelEn: 'Smart EcoQoS',
      subZh: '后台自动节能降权',
      subEn: 'Throttle idle background apps',
      checked: config.governor.auto_eco_qos_enabled,
      variant: 'blue',
      onToggle: (v) => void onToggleEcoQoS(v),
    },
    autotrim: {
      id: 'autotrim',
      labelZh: '高水位自动瘦身',
      labelEn: 'Auto High-Watermark',
      subZh: `阈值 ${config.memory.high_watermark_percent}% · 零卡顿`,
      subEn: `Threshold ${config.memory.high_watermark_percent}% · Zero stutter`,
      checked: config.memory.auto_trim_enabled,
      variant: 'blue',
      onToggle: (v) =>
        void onPatchConfig((prev) => ({
          ...prev,
          memory: { ...prev.memory, auto_trim_enabled: v },
        })),
    },
    recycle: {
      id: 'recycle',
      labelZh: '回收站优先',
      labelEn: 'Recycle Bin First',
      subZh: '删除一律可随时还原',
      subEn: 'Always reversible via Recycle Bin',
      checked: config.cleanup.recycle_bin_first,
      variant: 'emerald',
      onToggle: (v) =>
        void onPatchConfig((prev) => ({
          ...prev,
          cleanup: { ...prev.cleanup, recycle_bin_first: v },
        })),
    },
    shadow: {
      id: 'shadow',
      labelZh: 'AI 影子守卫',
      labelEn: 'AI Shadow Guard',
      subZh: '4 维血缘实时追踪',
      subEn: '4-dim orphan lineage radar',
      checked: config.governor.shadow_radar_enabled,
      variant: 'blue',
      onToggle: (v) =>
        void onPatchConfig((prev) => ({
          ...prev,
          governor: { ...prev.governor, shadow_radar_enabled: v },
        })),
    },
  };

  const validOrder = (config.bento_order || []).filter((id) => Boolean(toggleMap[id]));
  for (const k of ['eco', 'autotrim', 'recycle', 'shadow']) {
    if (!validOrder.includes(k)) validOrder.push(k);
  }

  const onDragEnd = (event: DragEndEvent) => {
    const { active, over } = event;
    if (!over || active.id === over.id) return;
    const oldIndex = validOrder.indexOf(String(active.id));
    const newIndex = validOrder.indexOf(String(over.id));
    if (oldIndex === -1 || newIndex === -1) return;
    const nextOrder = arrayMove(validOrder, oldIndex, newIndex);
    void onPatchConfig((prev) => ({ ...prev, bento_order: nextOrder }));
  };

  const handleOrbClick = async (e: React.MouseEvent) => {
    if (orbState === 'busy') return;
    fireClickSpark(e.clientX, e.clientY, theme);
    setOrbState('busy');
    try {
      await onTrimMemory('gentle');
      setOrbState('done');
      window.setTimeout(() => setOrbState('idle'), 1400);
    } catch {
      setOrbState('idle');
    }
  };

  const topApps = processes.filter((p) => !p.is_protected).slice(0, 4);

  return (
    <div className="space-y-4">
      {/* Row 1: 3 Translucent Liquid Glass Hero Cards */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard beam className="lg:col-span-4 p-5 flex flex-col justify-between">
          <div className="relative z-10 flex items-center justify-between mb-2">
            <span className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '内存使用率' : 'Memory Load'}
            </span>
            <span className="text-[11px] t3">
              {status.mode === 'service'
                ? lang === 'zh_cn'
                  ? '服务模式 · 可直清'
                  : 'Service Mode'
                : lang === 'zh_cn'
                  ? '便携模式 · 本地核心'
                  : 'Portable Mode'}
            </span>
          </div>
          <div className="relative z-10 flex items-center justify-around gap-3 py-1">
            <div className="relative w-[124px] h-[124px] flex items-center justify-center shrink-0">
              <svg className="w-full h-full -rotate-90" viewBox="0 0 124 124">
                <defs>
                  <linearGradient id="dashRingGrad" x1="0" y1="0" x2="1" y2="1">
                    <stop offset="0%" stopColor="#38BDF8" />
                    <stop offset="100%" stopColor="#2563EB" />
                  </linearGradient>
                </defs>
                <circle cx="62" cy="62" r="52" fill="none" stroke="var(--ring-track)" strokeWidth="10" />
                <circle
                  cx="62"
                  cy="62"
                  r="52"
                  fill="none"
                  stroke="url(#dashRingGrad)"
                  strokeWidth="10"
                  strokeLinecap="round"
                  strokeDasharray={circ}
                  strokeDashoffset={dashOffset}
                  style={{
                    transition: 'stroke-dashoffset 0.8s var(--ease-css)',
                    filter: 'drop-shadow(0 0 9px rgba(56,189,248,0.55))',
                  }}
                />
              </svg>
              <div className="absolute inset-0 flex flex-col items-center justify-center">
                <div className="text-[22px] font-bold t1 font-mono flex items-baseline">
                  <NumberFlow value={loadPct} format={{ minimumFractionDigits: 1, maximumFractionDigits: 1 }} />
                  <span className="text-sm ml-0.5">%</span>
                </div>
                <div className="text-[11px] t3 mt-0.5 font-mono">
                  {usedGib} / {totalGib} GiB
                </div>
              </div>
            </div>

            <div className="flex flex-col items-center gap-2">
              <button
                type="button"
                onClick={handleOrbClick}
                className="hero-orb"
                title={lang === 'zh_cn' ? '一键温和释放物理内存' : 'One-click gentle memory trim'}
              >
                {orbState === 'busy' ? (
                  <Loader2 size={26} className="text-white animate-spin relative z-10" />
                ) : orbState === 'done' ? (
                  <Check size={28} className="text-white relative z-10" strokeWidth={2.8} />
                ) : (
                  <Zap
                    size={26}
                    fill="#FFFFFF"
                    className="text-white relative z-10 drop-shadow-[0_0_8px_rgba(56,189,248,0.9)]"
                  />
                )}
              </button>
              <span className="text-xs font-medium t2">
                {lang === 'zh_cn' ? '一键清内存' : 'Trim RAM'}
              </span>
            </div>
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-4 p-5 flex flex-col justify-between">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '物理内存趋势' : 'Physical RAM Trend'}
            </span>
            <span className="text-xs t3 font-mono">
              {lang === 'zh_cn' ? '活跃进程' : 'Procs'} {status.process_count}
            </span>
          </div>
          <div className="relative z-10 my-2">
            <SparklineChart values={ramHistory} stroke="#38BDF8" fillId="dash-ram-fill" />
          </div>
          <div className="relative z-10 flex items-center justify-between text-xs">
            <span className="t3">
              {lang === 'zh_cn' ? '能效降权' : 'EcoQoS'} {status.managed_eco_qos_count} ·{' '}
              {lang === 'zh_cn' ? '已冻结' : 'Frozen'} {status.suspended_count}
            </span>
            <span className="font-semibold font-mono t1 flex items-baseline gap-1">
              <span>{lang === 'zh_cn' ? '已用' : 'Used'}</span>
              <NumberFlow value={usedGib} format={{ minimumFractionDigits: 1, maximumFractionDigits: 1 }} />
              <span>GiB</span>
            </span>
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-4 p-5 flex flex-col justify-between">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? 'GPU 显存与可用余量' : 'GPU VRAM & Available'}
            </span>
            <span className="text-xs font-medium" style={{ color: 'var(--accent-blue)' }}>
              {lang === 'zh_cn' ? '双曲线监控' : 'Dual Curve'}
            </span>
          </div>
          <div className="relative z-10 my-2">
            <SparklineChart
              values={vramHistory}
              stroke="#6366F1"
              fillId="dash-vram-fill"
              secondValues={availHistory}
              secondStroke="#10B981"
            />
          </div>
          <div className="relative z-10 flex items-center justify-between text-xs">
            <span className="font-mono t2">VRAM {vramGib} GiB</span>
            <span
              className="font-semibold font-mono flex items-baseline gap-1"
              style={{ color: 'var(--accent-emerald)' }}
            >
              <span>{lang === 'zh_cn' ? '可用' : 'Free'}</span>
              <NumberFlow value={availGib} format={{ minimumFractionDigits: 1, maximumFractionDigits: 1 }} />
              <span>GiB</span>
            </span>
          </div>
        </LiquidGlassCard>
      </div>

      {/* Row 2: Real dnd-kit Sortable 4-Card Governance Switch Row */}
      <div>
        <div className="flex items-center justify-between mb-2 px-1">
          <span className="text-xs t3">
            {lang === 'zh_cn' ? (
              <>
                快捷治理开关 · <span style={{ color: 'var(--accent-blue)' }}>按住任意卡片拖拽可排序（自动保存布局）</span>
              </>
            ) : (
              <>
                Quick Governance · <span style={{ color: 'var(--accent-blue)' }}>Drag any card to reorder (persisted)</span>
              </>
            )}
          </span>
        </div>
        <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={onDragEnd}>
          <SortableContext items={validOrder} strategy={horizontalListSortingStrategy}>
            <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3.5">
              {validOrder.map((id) => (
                <SortableBentoCard key={id} item={toggleMap[id]} lang={lang} />
              ))}
            </div>
          </SortableContext>
        </DndContext>
      </div>

      {/* Row 3: Top Real-RAM Apps + Core Security Engine 2x2 */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard className="lg:col-span-6 p-5">
          <div className="relative z-10 flex items-center justify-between mb-3.5">
            <span className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '实时高内存应用（真实物理工作集）' : 'Top Physical RAM Apps'}
            </span>
            <button
              type="button"
              onClick={() => onNavigate('processes')}
              className="text-xs font-medium hover:underline cursor-pointer"
              style={{ color: 'var(--accent-blue)' }}
            >
              {lang === 'zh_cn' ? '管理全部 →' : 'Manage all →'}
            </button>
          </div>
          <div className="relative z-10 space-y-2">
            {topApps.length === 0 ? (
              <div className="text-xs t3 py-6 text-center">
                {lang === 'zh_cn' ? '正在采集活跃进程…' : 'Sampling active processes…'}
              </div>
            ) : (
              topApps.map((p) => (
                <div
                  key={`${p.pid}-${p.creation_time_100ns}`}
                  className="glass-sub px-3.5 py-2.5 rounded-2xl flex items-center justify-between gap-2"
                >
                  <div className="flex items-center gap-3 min-w-0">
                    <div
                      className="w-8 h-8 rounded-xl bg-gradient-to-br from-sky-500/20 to-indigo-500/20 border border-sky-400/30 flex items-center justify-center text-xs font-bold shrink-0"
                      style={{ color: 'var(--accent-blue)' }}
                    >
                      {(p.name[0] || '?').toUpperCase()}
                    </div>
                    <div className="min-w-0">
                      <div className="text-[13px] font-semibold t1 truncate">{p.name}</div>
                      <div className="text-[11px] t3 font-mono">
                        PID {p.pid} · CPU {p.cpu_percent.toFixed(1)}%
                      </div>
                    </div>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <span className="text-xs font-bold font-mono t1">
                      {formatBytes(p.private_working_set_bytes)}
                    </span>
                    <button
                      type="button"
                      onClick={(e) => {
                        fireClickSpark(e.clientX, e.clientY, theme);
                        void onTrimSingleProcess(p);
                      }}
                      className="btn-glass px-2.5 py-1 rounded-xl text-[11px] font-medium"
                    >
                      {lang === 'zh_cn' ? '清内存' : 'Trim'}
                    </button>
                  </div>
                </div>
              ))
            )}
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-6 p-5 flex flex-col justify-between">
          <div className="relative z-10 flex items-center justify-between mb-3.5">
            <span className="text-sm font-semibold t1 flex items-center gap-1.5">
              <ShieldCheck size={16} style={{ color: 'var(--accent-emerald)' }} />
              {lang === 'zh_cn' ? '核心安全引擎' : 'Core Safety Engine'}
            </span>
            <span
              className="px-2.5 py-0.5 rounded-full text-xs font-medium bg-emerald-500/15 border border-emerald-500/35"
              style={{ color: status.safe_read_only_mode ? 'var(--accent-rose)' : 'var(--accent-emerald)' }}
            >
              {status.safe_read_only_mode
                ? lang === 'zh_cn'
                  ? '安全熔断中'
                  : 'Fail-Closed'
                : lang === 'zh_cn'
                  ? '全部健康'
                  : 'Healthy'}
            </span>
          </div>
          <div className="relative z-10 grid grid-cols-2 gap-3 flex-1">
            {[
              {
                title: lang === 'zh_cn' ? 'Fail-Closed 熔断' : 'Fail-Closed Gate',
                val: status.safe_read_only_mode ? (lang === 'zh_cn' ? '只读保护' : 'Read-Only') : '100%',
                sub: lang === 'zh_cn' ? '五道安全律与白名单正常' : 'Five Safety Laws verified',
                col: status.safe_read_only_mode ? 'var(--accent-rose)' : 'var(--accent-emerald)',
                jump: 'audit' as NavTab,
              },
              {
                title: lang === 'zh_cn' ? 'AI 影子雷达' : 'AI Shadow Radar',
                val: `${status.shadow_process_count} ${lang === 'zh_cn' ? '个孤儿' : 'orphans'}`,
                sub: lang === 'zh_cn' ? '4 维血缘实时评分' : '4-dim lineage scoring',
                col: status.shadow_process_count > 0 ? 'var(--accent-amber)' : 'var(--accent-emerald)',
                jump: 'shadow' as NavTab,
              },
              {
                title: lang === 'zh_cn' ? '回收站防误删' : 'Recycle Protection',
                val: config.cleanup.recycle_bin_first
                  ? lang === 'zh_cn'
                    ? '已开启'
                    : 'Active'
                  : lang === 'zh_cn'
                    ? '自定义'
                    : 'Custom',
                sub: lang === 'zh_cn' ? '符号链接 / 越权阻断' : 'Symlink & TOCTOU blocked',
                col: 'var(--accent-emerald)',
                jump: 'audit' as NavTab,
              },
              {
                title: lang === 'zh_cn' ? '可控空间清理' : 'Throttled Cleaner',
                val: cleanupFoundBytes > 0 ? formatBytes(cleanupFoundBytes) : lang === 'zh_cn' ? '待扫描' : 'Ready',
                sub: lang === 'zh_cn' ? '支持低扰静音 + 秒停' : 'Low-IO & instant cancel',
                col: 'var(--accent-blue)',
                jump: 'cleaner' as NavTab,
              },
            ].map((item) => (
              <button
                key={item.title}
                type="button"
                onClick={() => onNavigate(item.jump)}
                className="glass-sub text-left p-4 rounded-2xl flex flex-col justify-between cursor-pointer"
              >
                <div className="flex items-center gap-2">
                  <span
                    className="w-2 h-2 rounded-full"
                    style={{ background: item.col, boxShadow: `0 0 8px ${item.col}` }}
                  />
                  <span className="text-xs font-semibold t1">{item.title}</span>
                </div>
                <div className="text-xl font-bold font-mono my-1.5" style={{ color: item.col }}>
                  {item.val}
                </div>
                <div className="text-[11px] t3">{item.sub}</div>
              </button>
            ))}
          </div>
        </LiquidGlassCard>
      </div>
    </div>
  );
}
