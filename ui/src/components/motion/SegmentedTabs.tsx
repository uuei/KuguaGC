import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { cn } from '../../lib/cn';

export interface SegmentedOption<T extends string> {
  value: T;
  label: ReactNode;
  badge?: number;
}

interface SegmentedTabsProps<T extends string> {
  id: string;
  options: Array<SegmentedOption<T>>;
  value: T;
  onChange: (value: T) => void;
  variant?: 'pill' | 'underline';
  size?: 'sm' | 'md';
  className?: string;
}

/**
 * Quarra Labs / Linear style flat architectural segmented control with Motion layoutId spring indicator.
 */
export function SegmentedTabs<T extends string>({
  id,
  options,
  value,
  onChange,
  variant = 'pill',
  size = 'sm',
  className,
}: SegmentedTabsProps<T>) {
  if (variant === 'underline') {
    return (
      <div className={cn('inline-flex items-center gap-5 border-b border-[var(--line)]', className)}>
        {options.map((opt) => {
          const active = opt.value === value;
          return (
            <button
              key={opt.value}
              type="button"
              onClick={() => onChange(opt.value)}
              className={cn(
                'relative cursor-pointer pb-2.5 pt-1 text-[12.5px] font-medium transition-colors',
                active ? 'text-[var(--ink-1)]' : 'text-[var(--ink-3)] hover:text-[var(--ink-2)]',
              )}
            >
              <span className="flex items-center gap-1.5">
                {opt.label}
                {typeof opt.badge === 'number' && opt.badge > 0 && (
                  <span className="tabular-nums rounded bg-[var(--accent-dim)] px-1.5 py-[1px] font-mono text-[10px] font-semibold text-[var(--accent-bright)]">
                    {opt.badge}
                  </span>
                )}
              </span>
              {active && (
                <motion.span
                  layoutId={`qc-ul-${id}`}
                  transition={{ type: 'spring', stiffness: 480, damping: 36 }}
                  className="absolute right-0 bottom-0 left-0 h-[2px] bg-[var(--accent)]"
                />
              )}
            </button>
          );
        })}
      </div>
    );
  }

  return (
    <div
      className={cn(
        'inline-flex items-center rounded-[8px] border border-[var(--line)] bg-[var(--bg-input)] p-[2px]',
        className,
      )}
    >
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            onClick={() => onChange(opt.value)}
            className={cn(
              'relative z-[1] cursor-pointer rounded-[6px] font-medium transition-colors',
              size === 'sm' ? 'px-2.5 py-1 text-[11.5px]' : 'px-3 py-1.5 text-[12.5px]',
              active ? 'text-[var(--active-ink)]' : 'text-[var(--ink-3)] hover:text-[var(--ink-2)]',
            )}
          >
            {active && (
              <motion.span
                layoutId={`qc-seg-${id}`}
                transition={{ type: 'spring', stiffness: 520, damping: 36 }}
                className="absolute inset-0 -z-[1] rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-active)]"
              />
            )}
            <span className="flex items-center gap-1.5">
              {opt.label}
              {typeof opt.badge === 'number' && opt.badge > 0 && (
                <span
                  className={cn(
                    'tabular-nums rounded px-1 font-mono text-[10px] font-semibold',
                    active
                      ? 'bg-white/20 text-[var(--active-ink)]'
                      : 'bg-[var(--accent-dim)] text-[var(--accent-bright)]',
                  )}
                >
                  {opt.badge}
                </span>
              )}
            </span>
          </button>
        );
      })}
    </div>
  );
}
