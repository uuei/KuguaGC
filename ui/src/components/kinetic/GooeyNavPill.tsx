import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { cn } from '../../lib/cn';

export interface GooeyNavItem<T extends string> {
  id: T;
  label: string;
  icon: ReactNode;
}

interface GooeyNavPillProps<T extends string> {
  id: string;
  items: Array<GooeyNavItem<T>>;
  value: T;
  onChange: (value: T) => void;
  showLabels?: boolean;
  className?: string;
}

/**
 * Elastic floating Liquid Glass segmented pill:
 * dark-pine spring capsule glides smoothly across modes and inverts active icon/label to crisp white.
 */
export function GooeyNavPill<T extends string>({
  id,
  items,
  value,
  onChange,
  showLabels = false,
  className,
}: GooeyNavPillProps<T>) {
  return (
    <div
      className={cn(
        'jade-glass-pill inline-flex items-center gap-1 rounded-full p-1',
        className,
      )}
    >
      {items.map((item) => {
        const active = item.id === value;
        return (
          <button
            key={item.id}
            type="button"
            title={item.label}
            onClick={() => onChange(item.id)}
            className={cn(
              'relative z-[1] flex cursor-pointer items-center justify-center gap-1.5 rounded-full transition-colors duration-200 outline-none',
              showLabels ? 'h-8 px-3.5 text-[12px] font-semibold' : 'h-9 w-10',
              active ? 'text-white' : 'text-[#203831] hover:text-[#0d9173]',
            )}
          >
            {active && (
              <motion.span
                layoutId={`gooey-nav-${id}`}
                transition={{
                  type: 'spring',
                  stiffness: 420,
                  damping: 26,
                  mass: 0.9,
                }}
                className="absolute inset-0 -z-[1] rounded-full bg-[#122722] shadow-[0_6px_16px_-4px_rgba(18,39,34,0.42)]"
              />
            )}
            {item.icon}
            {showLabels && <span className="whitespace-nowrap">{item.label}</span>}
          </button>
        );
      })}
    </div>
  );
}
