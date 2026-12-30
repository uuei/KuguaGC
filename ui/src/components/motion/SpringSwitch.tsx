import { motion } from 'motion/react';
import { useState } from 'react';
import { cn } from '../../lib/cn';

interface SpringSwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  tone?: 'accent' | 'ok';
  disabled?: boolean;
  ariaLabel?: string;
}

/**
 * Tactile Animate UI + 1.mp4 elastic spring toggle:
 * thumb horizontally stretches mid-flight while snapping across the track.
 */
export function SpringSwitch({
  checked,
  onChange,
  tone = 'accent',
  disabled = false,
  ariaLabel,
}: SpringSwitchProps) {
  const [stretching, setStretching] = useState(false);
  const activeColor = tone === 'ok' ? 'var(--ok)' : 'var(--accent)';

  return (
    <motion.button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      disabled={disabled}
      onClick={(e) => {
        e.stopPropagation();
        if (disabled) return;
        setStretching(true);
        onChange(!checked);
        window.setTimeout(() => setStretching(false), 160);
      }}
      whileTap={disabled ? undefined : { scale: 0.94 }}
      className={cn(
        'relative inline-flex h-[20px] w-[38px] shrink-0 cursor-pointer items-center rounded-full p-[2px] transition-colors duration-200 outline-none',
        disabled && 'cursor-not-allowed opacity-40',
      )}
      style={{
        background: checked ? activeColor : 'var(--bg-track)',
        border: checked ? '1px solid transparent' : '1px solid var(--line-strong)',
      }}
    >
      <motion.span
        layout
        animate={{ width: stretching ? 20 : 14 }}
        transition={{
          layout: { type: 'spring', stiffness: 520, damping: 28, mass: 0.72 },
          width: { duration: 0.14, ease: [0.22, 1, 0.36, 1] },
        }}
        className="block h-[14px] rounded-full bg-white shadow-sm"
        style={{
          marginLeft: checked ? 'auto' : 0,
          marginRight: checked ? 0 : 'auto',
        }}
      />
    </motion.button>
  );
}
