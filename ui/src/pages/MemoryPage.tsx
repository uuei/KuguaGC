import { useState } from 'react';
import NumberFlow from '@number-flow/react';
import { Loader2, ShieldAlert, Zap } from 'lucide-react';
import { LiquidGlassCard, SegmentedControl } from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { formatBytes } from '../lib/bridge';
import type {
  MemoryTrimMode,
  MemoryTrimReport,
  ProcessInfo,
  SystemStatusSummary,
  UiTheme,
  UueiPulseConfig,
} from '../types/api';

const GIB = 1024 ** 3;

export function MemoryPage({
  status,
  config,
  processes,
  trimHistory,
  theme,
  onTrimMemory,
  onTrimSingleProcess,
  onPatchConfig,
  onElevate,
}: {
  status: SystemStatusSummary;
  config: UueiPulseConfig;
  processes: ProcessInfo[];
  trimHistory: MemoryTrimReport[];
  theme: UiTheme;
  onTrimMemory: (mode: MemoryTrimMode, dryRun: boolean) => Promise<void>;
  onTrimSingleProcess: (p: ProcessInfo) => Promise<void>;
  onPatchConfig: (patch: (prev: UueiPulseConfig) => UueiPulseConfig) => Promise<void>;
  onElevate: () => Promise<void>;
}) {
  const lang = config.language;
  const [mode, setMode] = useState<MemoryTrimMode>(config.memory.mode);
  const [busy, setBusy] = useState(false);

  const mem = status.memory;
  const totalGib = Number((mem.total_physical_bytes / GIB).toFixed(1));
  const usedGib = Number((mem.used_physical_bytes / GIB).toFixed(1));
  const availGib = Number((mem.available_physical_bytes / GIB).toFixed(1));
  const commitGib = Number((mem.used_commit_bytes / GIB).toFixed(1));
  const loadPct =
    mem.total_physical_bytes > 0
      ? Number(((mem.used_physical_bytes / mem.total_physical_bytes) * 100).toFixed(1))
      : mem.memory_load_percent;

  const circ = 2 * Math.PI * 52;
  const usedPct = Math.max(8, Math.min(95, Math.round(loadPct)));
  const availPct = Math.max(5, 100 - usedPct);
  const topApps = processes.filter((p) => !p.is_protected).slice(0, 8);

  const runTrim = async (dryRun: boolean, e: React.MouseEvent) => {
    if (busy) return;
    fireClickSpark(e.clientX, e.clientY, theme);
    setBusy(true);
    try {
      await onTrimMemory(mode, dryRun);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-4">
      {/* Mode Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <SegmentedControl<MemoryTrimMode>
          id="mem-mode-seg"
          value={mode}
          onChange={(next) => {
            setMode(next);
            void onPatchConfig((prev) => ({ ...prev, memory: { ...prev.memory, mode: next } }));
          }}
          options={[
            { value: 'gentle', label: lang === 'zh_cn' ? '温和瘦身（保护前台零卡顿）' : 'Gentle Trim (Zero Stutter)' },
            { value: 'deep', label: lang === 'zh_cn' ? '强力直清（含 Standby 待机列表）' : 'Deep Purge (+ Standby List)' },
          ]}
        />
        {!status.is_elevated && (
          <button
            type="button"
            onClick={() => void onElevate()}
            className="btn-glass px-3 py-1.5 rounded-xl text-xs font-medium flex items-center gap-1.5"
            style={{ color: 'var(--accent-amber)' }}
          >
            <ShieldAlert size={14} />
            <span>
              {lang === 'zh_cn'
                ? '当前非管理员 · 点此提权可解锁清空 Standby 缓存'
                : 'Non-elevated · Elevate to purge Standby List'}
            </span>
          </button>
        )}
      </div>

      {/* Top Row: Ring Breakdown + Action Card */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard beam className="lg:col-span-8 p-5 flex flex-col sm:flex-row items-center gap-6">
          <div className="relative z-10 w-[126px] h-[126px] flex items-center justify-center shrink-0">
            <svg className="w-full h-full -rotate-90" viewBox="0 0 124 124">
              <circle cx="62" cy="62" r="52" fill="none" stroke="var(--ring-track)" strokeWidth="10" />
              <circle
                cx="62"
                cy="62"
                r="52"
                fill="none"
                stroke="#38BDF8"
                strokeWidth="10"
                strokeLinecap="round"
                strokeDasharray={circ}
                strokeDashoffset={circ * (1 - Math.min(100, loadPct) / 100)}
                style={{ transition: 'stroke-dashoffset 0.8s var(--ease-css)' }}
              />
            </svg>
            <div className="absolute inset-0 flex flex-col items-center justify-center">
              <div className="text-[22px] font-bold t1 font-mono flex items-baseline">
                <NumberFlow value={loadPct} format={{ minimumFractionDigits: 1, maximumFractionDigits: 1 }} />
                <span className="text-sm ml-0.5">%</span>
              </div>
              <div className="text-[11px] t3 font-mono">{totalGib} GiB</div>
            </div>
          </div>

          <div className="relative z-10 flex-1 w-full space-y-3">
            <div className="flex items-center justify-between">
              <span className="text-sm font-semibold t1">
                {lang === 'zh_cn' ? '物理内存实时结构' : 'Physical Memory Breakdown'}
              </span>
              <span className="text-xs t3 font-mono">
                {usedGib} / {totalGib} GiB
              </span>
            </div>

            <div className="h-3 rounded-full overflow-hidden flex gap-0.5 p-0.5" style={{ background: 'var(--track-bg)' }}>
              <div style={{ width: `${usedPct}%` }} className="bg-gradient-to-r from-blue-500 to-sky-400 rounded-l-full" />
              <div style={{ width: `${availPct}%` }} className="bg-emerald-500 rounded-r-full" />
            </div>

            <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5 text-xs">
              <div className="glass-sub p-2.5 rounded-xl">
                <div className="t3">{lang === 'zh_cn' ? '已用物理内存' : 'Used Physical'}</div>
                <div className="font-bold font-mono t1 mt-0.5">{usedGib} GiB</div>
              </div>
              <div className="glass-sub p-2.5 rounded-xl">
                <div className="t3">{lang === 'zh_cn' ? '立即可用余量' : 'Available'}</div>
                <div className="font-bold font-mono mt-0.5" style={{ color: 'var(--accent-emerald)' }}>
                  {availGib} GiB
                </div>
              </div>
              <div className="glass-sub p-2.5 rounded-xl">
                <div className="t3">{lang === 'zh_cn' ? '总提交电荷' : 'Commit Charge'}</div>
                <div className="font-bold font-mono mt-0.5" style={{ color: 'var(--accent-violet)' }}>
                  {commitGib} GiB
                </div>
              </div>
              <div className="glass-sub p-2.5 rounded-xl">
                <div className="t3">{lang === 'zh_cn' ? '特权 Standby 清理' : 'Standby Purge'}</div>
                <div
                  className="font-bold font-mono mt-0.5"
                  style={{ color: status.is_elevated ? 'var(--accent-emerald)' : 'var(--accent-amber)' }}
                >
                  {status.is_elevated
                    ? lang === 'zh_cn'
                      ? '已就绪'
                      : 'Ready'
                    : lang === 'zh_cn'
                      ? '需提权'
                      : 'Elevate'}
                </div>
              </div>
            </div>
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-4 p-5 flex flex-col justify-between gap-3">
          <div className="relative z-10">
            <div className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '直接释放物理内存' : 'Direct Memory Release'}
            </div>
            <div className="text-xs t3 mt-1 leading-relaxed">
              {mode === 'deep'
                ? lang === 'zh_cn'
                  ? '修剪进程工作集并调用 NtSetSystemInformation 清空 Standby 待机列表、修改页与系统文件缓存。'
                  : 'Trims working sets and invokes NtSetSystemInformation to purge Standby, Modified & File Cache lists.'
                : lang === 'zh_cn'
                  ? '仅温和修剪非前台后台进程工作集，100% 豁免当前活跃窗口与系统关键进程。'
                  : 'Gently trims idle background working sets while strictly protecting foreground & system processes.'}
            </div>
          </div>
          <div className="relative z-10 space-y-2">
            <button
              type="button"
              disabled={busy}
              onClick={(e) => void runTrim(false, e)}
              className="btn-primary shimmer-bar w-full h-11 rounded-2xl text-sm font-semibold flex items-center justify-center gap-2"
            >
              {busy ? <Loader2 size={16} className="animate-spin" /> : <Zap size={16} fill="white" />}
              <span>
                {mode === 'deep'
                  ? lang === 'zh_cn'
                    ? '立即强力释放（含 Standby）'
                    : 'Deep Purge Memory Now'
                  : lang === 'zh_cn'
                    ? '一键温和释放内存'
                    : 'Gentle Trim Now'}
              </span>
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={(e) => void runTrim(true, e)}
              className="btn-glass w-full h-9 rounded-xl text-xs font-medium"
            >
              {lang === 'zh_cn' ? '预演估算可修剪进程（只读）' : 'Dry-Run Estimate (Read-Only)'}
            </button>
          </div>
        </LiquidGlassCard>
      </div>

      {/* Bottom Row: Direct Per-App Trim + Auto Watermark & Trim History */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard className="lg:col-span-7 p-5">
          <div className="relative z-10 flex items-center justify-between mb-3">
            <span className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '高内存应用（支持单项直接释放）' : 'Top RAM Apps (Direct Single Trim)'}
            </span>
            <span className="text-xs t3">
              {lang === 'zh_cn' ? '已自动过滤系统核心进程' : 'System processes protected'}
            </span>
          </div>
          <div className="relative z-10 space-y-2">
            {topApps.map((p) => (
              <div
                key={`${p.pid}-${p.creation_time_100ns}`}
                className="glass-sub px-3.5 py-2.5 rounded-2xl flex items-center justify-between gap-2"
              >
                <div className="flex items-center gap-3 min-w-0">
                  <div
                    className="w-8 h-8 rounded-xl bg-sky-500/15 border border-sky-400/30 flex items-center justify-center text-xs font-bold shrink-0"
                    style={{ color: 'var(--accent-blue)' }}
                  >
                    {(p.name[0] || '?').toUpperCase()}
                  </div>
                  <div className="min-w-0">
                    <div className="text-[13px] font-semibold t1 truncate">{p.name}</div>
                    <div className="text-[11px] t3 font-mono">PID {p.pid}</div>
                  </div>
                </div>
                <div className="flex items-center gap-3 shrink-0">
                  <span className="text-xs font-bold font-mono t1">
                    {formatBytes(p.private_working_set_bytes)}
                  </span>
                  <button
                    type="button"
                    onClick={(e) => {
                      fireClickSpark(e.clientX, e.clientY, theme);
                      void onTrimSingleProcess(p);
                    }}
                    className="btn-glass px-3 py-1 rounded-xl text-xs font-medium"
                  >
                    {lang === 'zh_cn' ? '直接释放' : 'Release'}
                  </button>
                </div>
              </div>
            ))}
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-5 p-5 flex flex-col justify-between gap-4">
          <div className="relative z-10 space-y-3">
            <div className="text-sm font-semibold t1">
              {lang === 'zh_cn' ? '自动高水位策略' : 'Auto High-Watermark Policy'}
            </div>
            <div className="glass-sub p-4 rounded-2xl space-y-3">
              <div className="flex justify-between text-xs">
                <span className="t2">{lang === 'zh_cn' ? '触发高水位阈值' : 'Trigger Threshold'}</span>
                <span className="font-bold font-mono" style={{ color: 'var(--accent-blue)' }}>
                  {config.memory.high_watermark_percent}%
                </span>
              </div>
              <input
                type="range"
                min={55}
                max={95}
                value={config.memory.high_watermark_percent}
                onChange={(e) => {
                  const val = Number(e.target.value);
                  void onPatchConfig((prev) => ({
                    ...prev,
                    memory: { ...prev.memory, high_watermark_percent: val },
                  }));
                }}
                className="w-full accent-sky-500 cursor-pointer"
              />
              <div className="flex justify-between text-[11px] t3">
                <span>
                  {lang === 'zh_cn' ? '防抖冷却' : 'Cooldown'}: {config.memory.cooldown_seconds}s
                </span>
                <span style={{ color: 'var(--accent-emerald)' }}>
                  {lang === 'zh_cn' ? '前台窗口自动豁免' : 'Foreground exempted'}
                </span>
              </div>
            </div>
          </div>

          <div className="relative z-10 space-y-2">
            <div className="text-xs font-semibold t2">
              {lang === 'zh_cn' ? '本次会话释放记录' : 'Recent Trim Reports'}
            </div>
            {trimHistory.length === 0 ? (
              <div className="glass-sub px-3.5 py-3 rounded-xl text-xs t3 text-center">
                {lang === 'zh_cn' ? '暂无本次会话释放记录，点击上方按钮立即体验' : 'No trims yet in this session'}
              </div>
            ) : (
              trimHistory.slice(0, 4).map((r, i) => (
                <div
                  key={`${r.timestamp}-${i}`}
                  className="glass-sub px-3.5 py-2 rounded-xl flex items-center justify-between text-xs gap-2"
                >
                  <span className="t2 truncate">
                    {r.mode === 'deep' ? (lang === 'zh_cn' ? '强力直清' : 'Deep') : (lang === 'zh_cn' ? '温和瘦身' : 'Gentle')}{' '}
                    · {r.trimmed_processes} {lang === 'zh_cn' ? '进程' : 'procs'}
                  </span>
                  <span className="font-bold font-mono shrink-0" style={{ color: 'var(--accent-emerald)' }}>
                    +{formatBytes(r.reclaimed_bytes)}
                  </span>
                </div>
              ))
            )}
          </div>
        </LiquidGlassCard>
      </div>
    </div>
  );
}
