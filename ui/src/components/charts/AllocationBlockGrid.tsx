import { motion } from 'motion/react';
import { cn } from '../../lib/cn';

interface AllocationBlockGridProps {
  /** Fraction filled from 0..1 (e.g. RAM used ratio) */
  ratio: number;
  cols?: number;
  rows?: number;
  className?: string;
}

/**
 * Exact 8x7 rounded-square dot-matrix allocation grid from Quarra Labs (图2 right panel):
 * lit electric periwinkle squares represent allocated blocks; crisp empty bordered squares show free headroom.
 */
export function AllocationBlockGrid({
  ratio,
  cols = 8,
  rows = 7,
  className,
}: AllocationBlockGridProps) {
  const total = cols * rows;
  const filled = Math.max(0, Math.min(total, Math.round(ratio * total)));

  return (
    <div
      className={cn('grid gap-[5px]', className)}
      style={{ gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))` }}
      aria-label={`${filled} of ${total} memory blocks allocated`}
    >
      {Array.from({ length: total }).map((_, idx) => {
        const active = idx < filled;
        const col = idx % cols;
        const row = Math.floor(idx / cols);
        // Subtle diagonal luminance progression matching Quarra Labs block sheen
        const tint = active
          ? row + col > 7
            ? '#b4a8ff'
            : row + col > 4
              ? '#9d8eff'
              : '#8676ff'
          : 'transparent';
        return (
          <motion.span
            key={idx}
            initial={false}
            animate={{
              backgroundColor: tint,
              scale: active ? 1 : 0.96,
              opacity: active ? 1 : 0.85,
            }}
            transition={{
              duration: 0.24,
              delay: (idx % 8) * 0.012,
              ease: [0.22, 1, 0.36, 1],
            }}
            className={cn(
              'block aspect-square w-[14px] rounded-[3.5px]',
              active
                ? 'border border-white/15'
                : 'border border-[var(--line-strong)] bg-transparent',
            )}
          />
        );
      })}
    </div>
  );
}
