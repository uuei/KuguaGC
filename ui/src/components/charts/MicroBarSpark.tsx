import { cn } from '../../lib/cn';

interface MicroBarSparkProps {
  data: number[];
  tone?: 'neutral' | 'accent';
  className?: string;
}

/**
 * Exact 12-bar vertical micro-histogram seen in bottom-right corner of the 4 KPI cells
 * in Quarra Labs (图2): quiet graphite bars culminating in crisp bright tips.
 */
export function MicroBarSpark({ data, tone = 'neutral', className }: MicroBarSparkProps) {
  const safe = data.length >= 12 ? data.slice(-12) : [...Array(Math.max(0, 12 - data.length)).fill(data[0] ?? 1), ...data];
  const min = Math.min(...safe);
  const max = Math.max(...safe);
  const span = Math.max(max - min, Math.max(Math.abs(max) * 0.08, 0.1));

  return (
    <div className={cn('flex h-6 items-end gap-[2.5px]', className)} aria-hidden="true">
      {safe.map((v, i) => {
        const norm = (v - min) / span;
        const pct = Math.max(16, Math.min(100, Math.round(22 + norm * 78)));
        const isTail = i >= safe.length - 3;
        const bg =
          tone === 'accent'
            ? isTail
              ? 'var(--accent-bright)'
              : 'rgba(139, 124, 255, 0.34)'
            : isTail
              ? 'var(--ink-1)'
              : 'var(--bar-muted)';
        return (
          <span
            key={i}
            className="w-[2.5px] rounded-[1px] transition-[height] duration-300"
            style={{
              height: `${pct}%`,
              background: bg,
              opacity: isTail ? 0.95 : 0.45 + (i / safe.length) * 0.35,
            }}
          />
        );
      })}
    </div>
  );
}
