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
import {
  Cpu,
  GripVertical,
  Home,
  Layers,
  Radar,
  ShieldCheck,
  Sparkles,
  Trash2,
  Zap,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { ChronographDialGauge } from '../components/kinetic/ChronographDialGauge';
import { ElasticGlyphSwitch } from '../components/kinetic/ElasticGlyphSwitch';
import { EngineTurbineCard } from '../components/kinetic/EngineTurbineCard';
import { GooeyNavPill } from '../components/kinetic/GooeyNavPill';
import { LiquidDropletHero } from '../components/kinetic/LiquidDropletHero';
import { LiveDotEasingCard } from '../components/kinetic/LiveDotEasingCard';
import { MorphActionButton } from '../components/kinetic/MorphActionButton';
import { ParticleHeartButton } from '../components/kinetic/ParticleHeartButton';
import { WaveformScrubberSlider } from '../components/kinetic/WaveformScrubberSlider';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { NavTab } from '../types/api';

const GIB = 1024 * 1024 * 1024;
const DEFAULT_STACK_ORDER = ['eco', 'shadow', 'recycle'];

interface KineticStackItem {
  id: string;
  title: string;
  meta: string;
  checked: boolean;
  iconBg: string;
  icon: typeof Cpu;
  onToggle: () => void;
}

/**
 * 1:1 recreation of the right-top draggable white ceramic card stack in 1.mp4 (`f_01`, `f_09`, `f_19`):
 * lifting tilts smoothly by -2.2deg with soft studio elevation shadow while adjacent cards make room.
 */
function TiltedSortableCard({ item }: { item: KineticStackItem }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({
    id: item.id,
  });
  const Icon = item.icon;

  const baseTransform = CSS.Transform.toString(transform);
  const combinedTransform = isDragging
    ? `${baseTransform ?? ''} rotate(-2.2deg) scale(1.03)`.trim()
    : baseTransform;

  return (
    <div
      ref={setNodeRef}
      style={{
        transform: combinedTransform,
        transition,
        zIndex: isDragging ? 30 : 1,
        boxShadow: isDragging ? 'var(--jade-shadow-lift)' : 'var(--jade-shadow)',
      }}
      {...attributes}
      {...listeners}
      className={cn(
        'flex cursor-grab items-center justify-between gap-3 rounded-full bg-[#fcfcfa] py-2.5 pr-4 pl-3 select-none active:cursor-grabbing',
        isDragging && 'ring-1 ring-[#0d9173]/30',
      )}
    >
      <div className="flex min-w-0 items-center gap-3">
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            item.onToggle();
          }}
          title={item.meta}
          className="flex h-9 w-9 shrink-0 cursor-pointer items-center justify-center rounded-full text-white transition-transform hover:scale-105"
          style={{
            backgroundColor: item.checked ? item.iconBg : '#b5c1bc',
          }}
        >
          <Icon className="h-4 w-4" />
        </button>

        <div className="min-w-0">
          <div className="truncate text-[13.5px] font-bold tracking-[-0.01em] text-[#122722]">
            {item.title}
          </div>
          <div className="truncate text-[11px] font-medium text-[#758881]">{item.meta}</div>
        </div>
      </div>

      <GripVertical className="h-4 w-4 shrink-0 text-[#9aa9a3]" />
    </div>
  );
}

/**
 * 1:1 Jade Studio Dashboard matching every single frame & motion element of `1.mp4`,
 * backed by live Rust telemetry, real memory trimming, EcoQoS toggling, and Bézier curve sync.
 */
export function JadeDashboardView() {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const processes = useKuguaStore((s) => s.processes);
  const shadows = useKuguaStore((s) => s.shadows);

  const trimMemory = useKuguaStore((s) => s.trimMemory);
  const setEcoQoS = useKuguaStore((s) => s.setEcoQoS);
  const patchConfig = useKuguaStore((s) => s.patchConfig);
  const refreshTelemetry = useKuguaStore((s) => s.refreshTelemetry);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);

  const [morphState, setMorphState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [lastSavedText, setLastSavedText] = useState('已释放');
  const [dockTab, setDockTab] = useState<NavTab>('dashboard');
  const [liked, setLiked] = useState(false);

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
  );

  const isZh = config?.language !== 'en_us';
  const mem = status?.memory;
  const usedBytes = mem?.used_physical_bytes ?? 0;
  const totalBytes = Math.max(1, mem?.total_physical_bytes ?? 1);
  const loadPct = mem?.memory_load_percent ?? 0;
  const usedGib = (usedBytes / GIB).toFixed(1);
  const totalGib = (totalBytes / GIB).toFixed(0);
  const ecoActive = Boolean(config?.governor.auto_eco_qos_enabled);
  const trimMode = config?.memory.mode ?? 'gentle';
  const threshold = config?.memory.high_watermark_percent ?? 82;
  const bezier = config?.bezier_easing ?? [0.22, 1.0, 0.36, 1.0];

  const handleTrim = async () => {
    setMorphState('loading');
    const [rep] = await Promise.all([
      trimMemory(trimMode, false),
      new Promise<void>((resolve) => window.setTimeout(resolve, 440)),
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

  const stackMap: Record<string, KineticStackItem> = {
    eco: {
      id: 'eco',
      title: isZh ? '智能能效 EcoQoS' : 'Smart EcoQoS',
      meta: ecoActive
        ? isZh
          ? `${status?.managed_eco_qos_count ?? 0} 个后台进程降权中`
          : `${status?.managed_eco_qos_count ?? 0} background throttled`
        : isZh
          ? '已暂停能效降权'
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

  const toggleTrimMode = () => {
    const next = trimMode === 'gentle' ? 'deep' : 'gentle';
    void patchConfig((c) => ({ ...c, memory: { ...c.memory, mode: next } }));
  };

  return (
    <div className="space-y-5 py-1">
      {/* Top Studio Header Strip (1:1 1.mp4: Title left | GooeyNavPill center | Heart + Big I/O Switch right) */}
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div>
          <div className="flex items-center gap-2 text-[12px] font-semibold text-[#5a6f68]">
            <span>KuguaGC</span>
            <span className="text-[#c4cfc9]">|</span>
            <span className="font-mono text-[#0d9173]">
              {processes.length} {isZh ? '活跃进程' : 'processes'}
            </span>
          </div>
          <h1 className="m-0 mt-0.5 text-[28px] leading-tight font-extrabold tracking-[-0.03em] text-[#122722]">
            <span className="text-[#0d8a6b]">UI</span>{' '}
            {isZh ? '翡翠动效控制台' : 'Kinetic Console'}
          </h1>
        </div>

        {/* Elastic Floating Ceramic Nav Pill */}
        <GooeyNavPill<NavTab>
          id="jade-top-dock"
          value={dockTab}
          onChange={(tab) => {
            setDockTab(tab);
            if (tab !== 'dashboard') {
              window.setTimeout(() => setActiveTab(tab), 220);
            }
          }}
          items={[
            { id: 'dashboard', label: isZh ? '仪表盘' : 'Dashboard', icon: <Home className="h-[18px] w-[18px]" /> },
            { id: 'memory', label: isZh ? '内存优化' : 'Memory', icon: <Cpu className="h-[18px] w-[18px]" /> },
            { id: 'processes', label: isZh ? '进程管理' : 'Processes', icon: <Layers className="h-[18px] w-[18px]" /> },
            { id: 'cleaner', label: isZh ? '空间清理' : 'Cleaner', icon: <Sparkles className="h-[18px] w-[18px]" /> },
          ]}
        />

        {/* Right: Particle Heart Boost + Oversized Elastic I/O Switch */}
        <div className="flex items-center gap-3.5">
          <ParticleHeartButton
            active={liked}
            title={isZh ? '刷新实时状态并触发粒子反馈' : 'Refresh telemetry'}
            onClick={() => {
              setLiked((v) => !v);
              void refreshTelemetry();
            }}
          />
          <ElasticGlyphSwitch
            size="lg"
            checked={ecoActive}
            ariaLabel={isZh ? '智能能效总开关' : 'Master EcoQoS Switch'}
            onChange={(next) => void setEcoQoS(next)}
          />
        </div>
      </div>

      {/* Main 3-Column 1.mp4 Studio Bento Grid */}
      <div className="grid grid-cols-1 items-stretch gap-5 lg:grid-cols-12">
        {/* LEFT COLUMN (4/12): Liquid Glass Optical Droplet Card + Deep Pine Spinning Turbine Bar */}
        <div className="flex flex-col justify-between gap-4 lg:col-span-4">
          <LiquidDropletHero
            headlineTop="Liquid"
            headlineBottom="Glass"
            metaText={`${usedGib} / ${totalGib} GiB · ${trimMode === 'deep' ? (isZh ? '深度模式' : 'Deep') : isZh ? '温和模式' : 'Gentle'}`}
          />

          <EngineTurbineCard
            active={ecoActive}
            label={ecoActive ? (isZh ? 'EcoQoS 引擎运转中' : 'EcoQoS Active') : isZh ? 'EcoQoS 已暂停' : 'EcoQoS Paused'}
            sublabel={`${trimMode === 'deep' ? 'Deep Standby' : 'Gentle Trim'} · ${threshold}%`}
            onToggle={() => void setEcoQoS(!ecoActive)}
            onPrevMode={toggleTrimMode}
            onNextMode={toggleTrimMode}
          />
        </div>

        {/* CENTER COLUMN (4/12): 72-Tick Chronograph Dial + 3-Stage Width-Morphing Pill + Magnetic Waveform Scrubber */}
        <div className="flex flex-col items-center justify-between gap-6 py-2 lg:col-span-4">
          <ChronographDialGauge
            percent={loadPct}
            subtitle={`${usedGib} / ${totalGib} GiB`}
            size={228}
          />

          <MorphActionButton
            state={morphState}
            idleLabel={isZh ? '一键释放内存' : 'Release Memory'}
            doneLabel={lastSavedText}
            idleIcon={<Zap className="h-4 w-4" />}
            onClick={() => void handleTrim()}
          />

          <div className="w-full max-w-[310px]">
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
        </div>

        {/* RIGHT COLUMN (4/12): Tilted Drag-Reorder Stack + Live-Dot Bézier Easing Card */}
        <div className="flex flex-col justify-between gap-4 lg:col-span-4">
          <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={onDragEnd}>
            <SortableContext items={stackOrder} strategy={verticalListSortingStrategy}>
              <div className="space-y-3">
                {stackOrder.map((id) => (
                  <TiltedSortableCard key={id} item={stackMap[id]} />
                ))}
              </div>
            </SortableContext>
          </DndContext>

          <LiveDotEasingCard
            value={bezier}
            title="Easing"
            onChange={(next) =>
              void patchConfig((c) => ({ ...c, bezier_easing: next }), true)
            }
          />
        </div>
      </div>
    </div>
  );
}
