import { cva, type VariantProps } from 'class-variance-authority';
import { Check, Loader2 } from 'lucide-react';
import { AnimatePresence, motion, type HTMLMotionProps } from 'motion/react';
import type { ReactNode } from 'react';
import { cn } from '../../lib/cn';

const actionButtonVariants = cva('qc-btn', {
  variants: {
    variant: {
      stark: 'qc-btn-stark',
      accent: 'qc-btn-accent',
      subtle: 'qc-btn-subtle',
      warn: 'qc-btn-warn',
      danger: 'qc-btn-danger',
    },
    size: {
      xs: 'h-7 px-2.5 text-[11.5px] rounded-[6px]',
      sm: 'h-8 px-3 text-[12px] rounded-[7px]',
      md: 'h-9 px-3.5 text-[12.5px] rounded-[8px]',
      lg: 'h-10 px-4 text-[13px] rounded-[8px]',
    },
    fullWidth: {
      true: 'w-full',
      false: '',
    },
  },
  defaultVariants: {
    variant: 'subtle',
    size: 'sm',
    fullWidth: false,
  },
});

export interface ActionButtonProps
  extends Omit<HTMLMotionProps<'button'>, 'children'>,
    VariantProps<typeof actionButtonVariants> {
  icon?: ReactNode;
  state?: 'idle' | 'loading' | 'done';
  children?: ReactNode;
}

/**
 * Animate UI 3-state micro-interaction button styled in Quarra Labs / Linear crisp precision.
 */
export function ActionButton({
  className,
  variant,
  size,
  fullWidth,
  icon,
  state = 'idle',
  disabled,
  children,
  ...rest
}: ActionButtonProps) {
  const isDisabled = disabled || state === 'loading';

  return (
    <motion.button
      type="button"
      whileTap={isDisabled ? undefined : { scale: 0.97 }}
      transition={{ type: 'spring', stiffness: 540, damping: 34 }}
      disabled={isDisabled}
      className={cn(actionButtonVariants({ variant, size, fullWidth }), className)}
      {...rest}
    >
      {(icon || state !== 'idle') && (
        <span className="relative flex h-3.5 w-3.5 shrink-0 items-center justify-center">
          <AnimatePresence mode="wait" initial={false}>
            {state === 'loading' ? (
              <motion.span
                key="loading"
                initial={{ opacity: 0, scale: 0.6 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.6 }}
                transition={{ duration: 0.14 }}
                className="flex items-center justify-center"
              >
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              </motion.span>
            ) : state === 'done' ? (
              <motion.span
                key="done"
                initial={{ opacity: 0, scale: 0.45 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.6 }}
                transition={{ type: 'spring', stiffness: 500, damping: 24 }}
                className="flex items-center justify-center text-[var(--ok)]"
              >
                <Check className="h-3.5 w-3.5 stroke-[2.7]" />
              </motion.span>
            ) : (
              <motion.span
                key="idle"
                initial={{ opacity: 0, scale: 0.7 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.7 }}
                transition={{ duration: 0.12 }}
                className="flex items-center justify-center"
              >
                {icon}
              </motion.span>
            )}
          </AnimatePresence>
        </span>
      )}
      {children && <span>{children}</span>}
    </motion.button>
  );
}
