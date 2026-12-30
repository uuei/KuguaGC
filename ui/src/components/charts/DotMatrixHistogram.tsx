import { useMemo, useState } from 'react';
import { cn } from '../../lib/cn';

export interface HistogramBin {
  label: string;
  allocatedPct: number; // 0..100 total
  reclaimablePct: number; // top violet portion
  reclaimableLabel: string;
}

interface DotMatrixHistogramProps {
  bins: HistogramBin[];
  activeIndex?: number;
  legendAllocated: string;
  legendReclaimable: string;
  className?: string;
}

const ROWS = 18;

/**
 * Pixel-faithful recreation of Quarra Labs' bottom-left "Fleet allocation" dot-matrix stacked histogram:
 * crisp micro-blocks in neutral graphite + electric violet upper reclaimable caps, interactive hover
 * highlight column with floating tooltip and pinned violet time badge on the X-axis.
 */
export function DotMatrixHistogram({
  bins,
  legendAllocated,
  legendReclaimable,
  className,
}: DotMatrixHistogramProps) {
  const defaultIdx = Math.max(0, Math.floor(bins.length * 0.56));
  const [hoverIdx, setHoverIdx] = useState<number>(defaultIdx);

  const activeIdx = Math.min(bins.length - 1, Math.max(0, hoverIdx));
  const activeBin = bins[activeIdx];

  const xTicks = useMemo(() => {
    if (bins.length < 6) return [];
    return [
      { idx: Math.floor(bins.length * 0.14), label: bins[Math.floor(bins.length * 0.14)]?.label ?? '' },
      { idx: Math.floor(bins.length * 0.40), label: bins[Math.floor(bins.length * 0.40)]?.label ?? '' },
      { idx: Math.floor(bins.length * 0.66), label: bins[Math.floor(bins.length * 0.66)]?.label ?? '' },
      { idx: Math.floor(bins.length * 0.90), label: bins[Math.floor(bins.length * 0.90)]?.label ?? '' },
      { idx: bins.length - 1, label: 'Now' },
    ];
  }, [bins]);

  const activeLeftPct = bins.length > 1 ? (activeIdx / (bins.length - 1)) * 100 : 50;

  return (
    <div className={cn('relative select-none', className)}>
      {/* Floating Crisp Tooltip anchored near hovered bar */}
      {activeBin && (
        <div
          className="pointer-events-none relative mb-2 h-7"
        >
          <div
            className="absolute top-0 inline-flex -translate-x-1/2 items-center gap-2.5 rounded-[7px] border border-[var(--line-strong)] bg-[var(--bg-elevated)] px-2.5 py-1 text-[11px] shadow-md transition-[left] duration-150"
            style={{
              left: `${Math.max(22, Math.min(76, activeLeftPct))}%`,
            }}
          >
            <span className="tabular-nums font-mono text-[var(--ink-3)]">{activeBin.label}</span>
            <span className="text-[var(--ink-3)]">
              {legendAllocated}{' '}
              <strong className="tabular-nums font-semibold text-[var(--ink-1)]">
                {activeBin.allocatedPct.toFixed(1)}%
              </strong>
            </span>
            <span className="text-[var(--ink-3)]">
              {legendReclaimable}{' '}
              <strong className="tabular-nums font-semibold text-[var(--accent-bright)]">
                +{activeBin.reclaimableLabel}
              </strong>
            </span>
          </div>
        </div>
      )}

      {/* Matrix + Right Y-Axis */}
      <div className="flex items-stretch gap-3">
        <div className="relative flex-1">
          <div
            className="grid items-end gap-[3px]"
            style={{ gridTemplateColumns: `repeat(${bins.length}, minmax(0, 1fr))` }}
          >
            {bins.map((bin, colIdx) => {
              const isSelected = colIdx === activeIdx;
              // Map 25%..100% cleanly across 22 micro-rows so utilization differences are super legible
              const totalCells = Math.max(
                3,
                Math.min(ROWS, Math.round(((bin.allocatedPct - 20) / 80) * ROWS)),
              );
              const violetCells = Math.max(
                1,
                Math.min(totalCells - 1, Math.round((bin.reclaimablePct / 80) * ROWS)),
              );
              const baseCells = Math.max(1, totalCells - violetCells);

              return (
                <button
                  key={`${bin.label}-${colIdx}`}
                  type="button"
                  onMouseEnter={() => setHoverIdx(colIdx)}
                  onFocus={() => setHoverIdx(colIdx)}
                  className={cn(
                    'group relative flex cursor-pointer flex-col-reverse gap-[2.5px] rounded-[4px] py-1 transition-colors outline-none',
                    isSelected && 'bg-[var(--accent-dim)] ring-1 ring-[var(--accent-border)]',
                  )}
                >
                  {Array.from({ length: ROWS }).map((_, rowIdx) => {
                    const isBase = rowIdx < baseCells;
                    const isCap = rowIdx >= baseCells && rowIdx < totalCells;
                    let bg = 'transparent';
                    if (isCap) {
                      bg = isSelected ? '#c6bdff' : 'var(--accent)';
                    } else if (isBase) {
                      bg = isSelected ? '#d4d4df' : 'var(--bar-muted)';
                    }
                    return (
                      <span
                        key={rowIdx}
                        className="mx-auto block h-[2.5px] w-[72%] rounded-[1px]"
                        style={{
                          background: bg,
                          opacity: isCap ? 1 : isBase ? (isSelected ? 0.92 : 0.65) : 0,
                        }}
                      />
                    );
                  })}
                </button>
              );
            })}
          </div>

          {/* X-Axis Ticks + Pinned Violet Pill for Active Bin */}
          <div className="relative mt-2.5 flex h-5 items-center border-t border-[var(--line-subtle)] pt-2">
            {xTicks.map((t) => (
              <span
                key={`${t.label}-${t.idx}`}
                className="tabular-nums absolute -translate-x-1/2 font-mono text-[10.5px] text-[var(--ink-3)]"
                style={{ left: `${(t.idx / Math.max(1, bins.length - 1)) * 100}%` }}
              >
                {t.label}
              </span>
            ))}

            {activeBin && (
              <span
                className="tabular-nums absolute top-1 -translate-x-1/2 rounded-[5px] bg-[#7c6cff] px-2 py-[1px] font-mono text-[10.5px] font-semibold text-white shadow-sm transition-[left] duration-150"
                style={{ left: `${Math.max(5, Math.min(95, activeLeftPct))}%` }}
              >
                {activeBin.label}
              </span>
            )}
          </div>
        </div>

        {/* Right Y-Axis Percentage Scale */}
        <div className="tabular-nums flex w-8 shrink-0 flex-col justify-between pb-7 pt-1 text-right font-mono text-[10.5px] text-[var(--ink-3)]">
          <span>100%</span>
          <span>75%</span>
          <span>50%</span>
        </div>
      </div>
    </div>
  );
}
