import { useState, type ReactNode } from 'react';
import { motion } from 'motion/react';
import { Check, Copy, Pause, Play, Square, Leaf, Scale, Zap } from 'lucide-react';
import type { Language, ScanIntensity, ScanProgress } from '../types/api';
import { getStrings } from '../lib/i18n';

export function LiquidGlassCard({
  children,
  className = '',
  beam = false,
  layout = false,
}: {
  children: ReactNode;
  className?: string;
  beam?: boolean;
  layout?: boolean;
}) {
  return (
    <motion.div
      layout={layout}
      className={`liquid-glass ${className}`}
      transition={{ type: 'spring', stiffness: 360, damping: 32 }}
    >
      {beam && <div className="border-beam-ring" />}
      {children}
    </motion.div>
  );
}

/** React Bits style staggered SplitText title using real motion/react + live cubic-bezier easing. */
export function SplitTitle({
  text,
  bezier,
}: {
  text: string;
  bezier: [number, number, number, number];
}) {
  return (
    <h1 className="text-[24px] font-bold tracking-tight t1 flex flex-wrap">
      {text.split('').map((ch, idx) => (
        <motion.span
          key={`${text}-${idx}`}
          initial={{ opacity: 0, y: 10, filter: 'blur(4px)' }}
          animate={{ opacity: 1, y: 0, filter: 'blur(0px)' }}
          transition={{
            duration: 0.42,
            delay: idx * 0.025,
            ease: bezier,
          }}
          className="inline-block"
        >
          {ch === ' ' ? '\u00A0' : ch}
        </motion.span>
      ))}
    </h1>
  );
}

/** Motion shared-element `layoutId` spring SegmentedControl. */
export function SegmentedControl<T extends string>({
  id,
  value,
  options,
  onChange,
}: {
  id: string;
  value: T;
  options: Array<{ value: T; label: ReactNode }>;
  onChange: (next: T) => void;
}) {
  return (
    <div
      className="relative inline-flex items-center p-[3px] rounded-full border backdrop-blur-xl"
      style={{ background: 'var(--seg-bg)', borderColor: 'var(--seg-border)' }}
    >
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange(opt.value)}
            className="relative z-10 px-3 py-1 text-xs font-medium rounded-full cursor-pointer whitespace-nowrap transition-colors flex items-center gap-1.5"
            style={{ color: active ? 'var(--seg-text-active)' : 'var(--seg-text)' }}
          >
            {active && (
              <motion.span
                layoutId={`seg-pill-${id}`}
                className="absolute inset-0 rounded-full -z-10"
                style={{ background: 'var(--seg-pill-bg)', boxShadow: 'var(--seg-pill-shadow)' }}
                transition={{ type: 'spring', stiffness: 420, damping: 32 }}
              />
            )}
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/** Animate UI gel-stretch spring switch. */
export function GelSwitch({
  checked,
  onChange,
  variant = 'blue',
  disabled = false,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  variant?: 'blue' | 'emerald';
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      disabled={disabled}
      data-checked={String(checked)}
      data-variant={variant}
      onClick={(e) => {
        e.stopPropagation();
        if (!disabled) onChange(!checked);
      }}
      className="aui-switch"
    >
      <span className="aui-switch-thumb" />
    </button>
  );
}

/** Magic UI / Animate UI animated Copy-to-Check micro-interaction button. */
export function CopyButton({
  text,
  lang,
  onCopied,
}: {
  text: string;
  lang: Language;
  onCopied?: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const s = getStrings(lang);

  return (
    <button
      type="button"
      onClick={(e) => {
        e.stopPropagation();
        navigator.clipboard?.writeText(text).catch(() => {});
        setCopied(true);
        onCopied?.();
        window.setTimeout(() => setCopied(false), 1600);
      }}
      className="btn-glass px-2 py-0.5 rounded-lg text-[11px] font-medium flex items-center gap-1 shrink-0"
    >
      {copied ? (
        <>
          <Check size={12} style={{ color: 'var(--accent-emerald)' }} />
          <span style={{ color: 'var(--accent-emerald)' }}>{s.copied}</span>
        </>
      ) : (
        <>
          <Copy size={12} />
          <span>{s.copy}</span>
        </>
      )}
    </button>
  );
}

/** Smooth auto-scaled dual-curve SVG area sparkline matching the Banana 3 aesthetic. */
export function SparklineChart({
  values,
  stroke,
  fillId,
  secondValues,
  secondStroke = '#10B981',
}: {
  values: number[];
  stroke: string;
  fillId: string;
  secondValues?: number[];
  secondStroke?: string;
}) {
  const safeVals = values.length >= 2 ? values : [0, values[0] ?? 0];
  const safeSecond = secondValues && secondValues.length >= 2 ? secondValues : undefined;
  const all = safeSecond ? safeVals.concat(safeSecond) : safeVals;
  const minV = Math.min(...all);
  const maxV = Math.max(...all);
  const span = Math.max(4, maxV - minV);
  const lo = minV - span * 0.4;
  const hi = maxV + span * 0.3;
  const w = 280;
  const h = 84;

  const build = (arr: number[]) => {
    const step = w / Math.max(1, arr.length - 1);
    const pts = arr.map((v, i) => [i * step, h - 10 - ((v - lo) / (hi - lo)) * (h - 22)]);
    let d = `M ${pts[0][0]},${pts[0][1]}`;
    for (let i = 0; i < pts.length - 1; i++) {
      const [x1, y1] = pts[i];
      const [x2, y2] = pts[i + 1];
      const cx = (x1 + x2) / 2;
      d += ` C ${cx},${y1} ${cx},${y2} ${x2},${y2}`;
    }
    return { d, area: `${d} L ${w},${h} L 0,${h} Z`, last: pts[pts.length - 1] };
  };

  const c1 = build(safeVals);
  const c2 = safeSecond ? build(safeSecond) : null;

  return (
    <svg viewBox={`0 0 ${w} ${h}`} className="w-full h-[84px] overflow-visible">
      <defs>
        <linearGradient id={fillId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={stroke} stopOpacity="0.34" />
          <stop offset="100%" stopColor={stroke} stopOpacity="0" />
        </linearGradient>
        {c2 && (
          <linearGradient id={`${fillId}-2`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={secondStroke} stopOpacity="0.28" />
            <stop offset="100%" stopColor={secondStroke} stopOpacity="0" />
          </linearGradient>
        )}
      </defs>
      <line x1="0" y1="22" x2={w} y2="22" stroke="currentColor" opacity="0.08" strokeDasharray="3 4" />
      <line x1="0" y1="52" x2={w} y2="52" stroke="currentColor" opacity="0.07" strokeDasharray="3 4" />
      {c2 && (
        <>
          <path d={c2.area} fill={`url(#${fillId}-2)`} />
          <path d={c2.d} fill="none" stroke={secondStroke} strokeWidth="2" strokeLinecap="round" />
        </>
      )}
      <path d={c1.area} fill={`url(#${fillId})`} />
      <path
        d={c1.d}
        fill="none"
        stroke={stroke}
        strokeWidth="2.5"
        strokeLinecap="round"
        style={{ filter: `drop-shadow(0 0 6px ${stroke}88)` }}
      />
      <circle cx={c1.last[0]} cy={c1.last[1]} r="6" fill={stroke} opacity="0.24" />
      <circle cx={c1.last[0]} cy={c1.last[1]} r="3.4" fill={stroke} stroke="#FFFFFF" strokeWidth="1.6" />
    </svg>
  );
}

/** Shared controllable scan intensity + live streaming progress + pause/stop bar across all scanners! */
export function ScanControlBar({
  id,
  lang,
  intensity,
  running,
  progress,
  idleHint,
  onIntensityChange,
  onPauseToggle,
  onCancel,
}: {
  id: string;
  lang: Language;
  intensity: ScanIntensity;
  running: boolean;
  progress: ScanProgress;
  idleHint: string;
  onIntensityChange: (next: ScanIntensity) => void;
  onPauseToggle: () => void;
  onCancel: () => void;
}) {
  const s = getStrings(lang);
  const pct =
    running && progress.total_rules > 0
      ? Math.max(2, Math.min(99, Math.round((progress.completed_rules / progress.total_rules) * 100)))
      : running
        ? 10
        : 100;

  return (
    <div className="relative z-10 space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <SegmentedControl<ScanIntensity>
            id={id}
            value={intensity}
            onChange={onIntensityChange}
            options={[
              {
                value: 'quiet',
                label: (
                  <>
                    <Leaf size={12} />
                    {s.scanProfiles.quiet.label}
                  </>
                ),
              },
              {
                value: 'balanced',
                label: (
                  <>
                    <Scale size={12} />
                    {s.scanProfiles.balanced.label}
                  </>
                ),
              },
              {
                value: 'turbo',
                label: (
                  <>
                    <Zap size={12} />
                    {s.scanProfiles.turbo.label}
                  </>
                ),
              },
            ]}
          />
          <span className="text-[11px] t3">{s.scanProfiles[intensity].meta}</span>
        </div>

        <div className="flex items-center gap-2">
          <span className="text-xs font-bold font-mono" style={{ color: 'var(--accent-blue)' }}>
            {running ? `${pct}%` : progress.cancelled ? (lang === 'zh_cn' ? '已中止' : 'Cancelled') : '100%'}
          </span>
          {running && (
            <>
              <button
                type="button"
                onClick={onPauseToggle}
                className="btn-glass px-2.5 py-1 rounded-xl text-xs font-medium flex items-center gap-1"
              >
                {progress.paused ? <Play size={12} /> : <Pause size={12} />}
                <span>{progress.paused ? s.resume : s.pause}</span>
              </button>
              <button
                type="button"
                onClick={onCancel}
                className="btn-danger px-2.5 py-1 rounded-xl text-xs font-semibold flex items-center gap-1"
              >
                <Square size={11} />
                <span>{s.stopNow}</span>
              </button>
            </>
          )}
        </div>
      </div>

      <div className="h-2 rounded-full overflow-hidden" style={{ background: 'var(--track-bg)' }}>
        <div
          className={`h-full rounded-full bg-gradient-to-r from-blue-500 via-sky-400 to-emerald-400 ${
            running && !progress.paused ? 'shimmer-bar' : ''
          }`}
          style={{ width: `${pct}%`, transition: 'width 0.25s ease' }}
        />
      </div>

      <div className="text-[11px] font-mono t3 truncate">
        {running
          ? progress.paused
            ? lang === 'zh_cn'
              ? '已暂停扫描 · 磁盘 I/O 与 CPU 队列已释放'
              : 'Paused · Disk I/O & CPU queues released'
            : `${lang === 'zh_cn' ? progress.current_label_zh : progress.current_label_en} · ${
                progress.current_path || '...'
              } · ${progress.files_scanned.toLocaleString()} ${lang === 'zh_cn' ? '文件' : 'files'}`
          : idleHint}
      </div>
    </div>
  );
}
