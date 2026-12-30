import { Check, Copy } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState } from 'react';
import { cn } from '../../lib/cn';

interface AnimatedCopyButtonProps {
  text: string;
  label?: string;
  copiedLabel?: string;
  iconOnly?: boolean;
  className?: string;
}

export function AnimatedCopyButton({
  text,
  label,
  copiedLabel,
  iconOnly = false,
  className,
}: AnimatedCopyButtonProps) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      document.body.removeChild(ta);
    }
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  return (
    <motion.button
      type="button"
      whileTap={{ scale: 0.93 }}
      onClick={(e) => {
        e.stopPropagation();
        void handleCopy();
      }}
      title={copied ? (copiedLabel ?? '已复制') : (label ?? '复制')}
      className={cn(
        'inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-elevated)] text-[11px] font-medium text-[var(--ink-2)] transition-colors hover:border-[var(--ink-muted)] hover:text-[var(--ink-1)]',
        iconOnly ? 'h-6 w-6 p-0' : 'h-7 px-2.5',
        copied && 'border-[var(--ok-border)] bg-[var(--ok-dim)] text-[var(--ok)]',
        className,
      )}
    >
      <AnimatePresence mode="wait" initial={false}>
        {copied ? (
          <motion.span
            key="ok"
            initial={{ opacity: 0, scale: 0.5 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.5 }}
            transition={{ type: 'spring', stiffness: 520, damping: 24 }}
            className="flex items-center gap-1"
          >
            <Check className="h-3 w-3 stroke-[2.6]" />
            {!iconOnly && copiedLabel && <span>{copiedLabel}</span>}
          </motion.span>
        ) : (
          <motion.span
            key="copy"
            initial={{ opacity: 0, scale: 0.7 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.7 }}
            transition={{ duration: 0.12 }}
            className="flex items-center gap-1"
          >
            <Copy className="h-3 w-3" />
            {!iconOnly && label && <span>{label}</span>}
          </motion.span>
        )}
      </AnimatePresence>
    </motion.button>
  );
}
