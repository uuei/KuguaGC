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
  className?: string;
}

/**
 * 1:1 recreation of the top-center floating ceramic nav capsule from 1.mp4 (`f_01`, `f_07`, `f_19`):
 * dark-pine circular pill glides smoothly with elastic spring stretch and inverts active icon to crisp white.
 */
export function GooeyNavPill<T extends string>({
  id,
  items,
  value,
  onChange,
  className,
}: GooeyNavPillProps<T>) {
  return (
    <div
      className={cn(
        'inline-flex items-center gap-1 rounded-full bg-[#fcfcfa] p-1.5 shadow-[0_10px_28px_-8px_rgba(18,39,34,0.12),inset_0_1px_0_#ffffff]',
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
              'relative z-[1] flex h-10 w-11 cursor-pointer items-center justify-center rounded-full transition-colors duration-200 outline-none',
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
                className="absolute inset-0 -z-[1] rounded-full bg-[#122722] shadow-[0_6px_16px_-4px_rgba(18,39,34,0.45)]"
              />
            )}
            {item.icon}
          </button>
        );
      })}
    </div>
  );
}
