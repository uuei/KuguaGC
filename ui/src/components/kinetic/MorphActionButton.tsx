import { AnimatePresence, motion } from 'motion/react';
import type { ReactNode } from 'react';
import { cn } from '../../lib/cn';

interface MorphActionButtonProps {
  state: 'idle' | 'loading' | 'done';
  idleLabel: string;
  doneLabel: string;
  idleIcon?: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  className?: string;
}

/**
 * 1:1 recreation of the signature 3-stage width-morphing capsule button in 1.mp4:
 * - `idle`: Wide deep-pine capsule (`#122722`) with icon + label
 * - `loading`: Smoothly collapses horizontally into a tight circular pill with spinning white arc
 * - `done`: Expands smoothly into vibrant botanical emerald (`#0D8A6B`) with animated SVG checkmark stroke
 */
export function MorphActionButton({
  state,
  idleLabel,
  doneLabel,
  idleIcon,
  onClick,
  disabled = false,
  className,
}: MorphActionButtonProps) {
  const isLoading = state === 'loading';
  const isDone = state === 'done';

  return (
    <div className={cn('flex justify-center', className)}>
      <motion.button
        type="button"
        layout
        disabled={disabled || isLoading}
        onClick={onClick}
        whileHover={disabled || isLoading ? undefined : { scale: 1.02 }}
        whileTap={disabled || isLoading ? undefined : { scale: 0.96 }}
        animate={{
          width: isLoading ? 48 : 228,
          backgroundColor: isDone ? '#0d8a6b' : '#122722',
        }}
        transition={{
          width: { type: 'spring', stiffness: 420, damping: 28 },
          backgroundColor: { duration: 0.28, ease: [0.22, 1, 0.36, 1] },
        }}
        className="relative flex h-12 cursor-pointer items-center justify-center overflow-hidden rounded-full text-[14px] font-semibold text-[#fcfcfa] shadow-[0_12px_26px_-8px_rgba(18,39,34,0.36)] outline-none disabled:cursor-not-allowed disabled:opacity-55"
      >
        <AnimatePresence mode="wait" initial={false}>
          {isLoading ? (
            <motion.span
              key="loading"
              initial={{ opacity: 0, scale: 0.5, rotate: -45 }}
              animate={{ opacity: 1, scale: 1, rotate: 0 }}
              exit={{ opacity: 0, scale: 0.5 }}
              transition={{ duration: 0.16 }}
              className="flex items-center justify-center"
            >
              <svg width="22" height="22" viewBox="0 0 24 24" className="animate-spin">
                <circle
                  cx="12"
                  cy="12"
                  r="8.5"
                  fill="none"
                  stroke="rgba(255,255,255,0.2)"
                  strokeWidth="2.4"
                />
                <path
                  d="M 12 3.5 A 8.5 8.5 0 0 1 20.5 12"
                  fill="none"
                  stroke="#ffffff"
                  strokeWidth="2.4"
                  strokeLinecap="round"
                />
              </svg>
            </motion.span>
          ) : isDone ? (
            <motion.span
              key="done"
              initial={{ opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: -8 }}
              transition={{ duration: 0.22, ease: [0.22, 1, 0.36, 1] }}
              className="flex items-center gap-2 whitespace-nowrap px-5"
            >
              <svg width="18" height="18" viewBox="0 0 20 20" fill="none">
                <motion.path
                  d="M 4 10.5 L 8.2 14.7 L 16 6"
                  stroke="#ffffff"
                  strokeWidth="2.4"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  initial={{ pathLength: 0 }}
                  animate={{ pathLength: 1 }}
                  transition={{ duration: 0.32, ease: [0.22, 1, 0.36, 1] }}
                />
              </svg>
              <span>{doneLabel}</span>
            </motion.span>
          ) : (
            <motion.span
              key="idle"
              initial={{ opacity: 0, y: -6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: 6 }}
              transition={{ duration: 0.18 }}
              className="flex items-center gap-2 whitespace-nowrap px-5"
            >
              {idleIcon}
              <span>{idleLabel}</span>
            </motion.span>
          )}
        </AnimatePresence>
      </motion.button>
    </div>
  );
}
