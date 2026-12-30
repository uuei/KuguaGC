import { AlertTriangle, CheckCircle2, Info, ShieldAlert, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useKuguaStore } from '../../stores/useKuguaStore';

export function ToastLayer() {
  const toast = useKuguaStore((s) => s.toast);
  const config = useKuguaStore((s) => s.config);
  const clearToast = useKuguaStore((s) => s.clearToast);
  const relaunchElevated = useKuguaStore((s) => s.relaunchElevated);
  const isZh = config?.language !== 'en_us';

  return (
    <div className="pointer-events-none fixed right-5 bottom-5 z-[85] flex max-w-md flex-col items-end gap-2">
      <AnimatePresence>
        {toast && (
          <motion.div
            key={toast.id}
            initial={{ opacity: 0, y: 12, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 8, scale: 0.97 }}
            transition={{ duration: 0.18, ease: [0.22, 1, 0.36, 1] }}
            className="pointer-events-auto flex items-center gap-2.5 rounded-[10px] border border-[var(--line-strong)] bg-[var(--bg-elevated)] px-3.5 py-2.5 text-[12.5px] font-medium text-[var(--ink-1)] shadow-2xl"
          >
            {toast.tone === 'success' ? (
              <CheckCircle2 className="h-4 w-4 shrink-0 text-[var(--ok)]" />
            ) : toast.tone === 'warn' ? (
              <AlertTriangle className="h-4 w-4 shrink-0 text-[var(--warn)]" />
            ) : (
              <Info className="h-4 w-4 shrink-0 text-[var(--accent-bright)]" />
            )}
            <span className="leading-snug">{toast.message}</span>
            {toast.needsElevation && (
              <button
                type="button"
                onClick={() => {
                  clearToast();
                  void relaunchElevated();
                }}
                className="ml-1 inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-[6px] bg-[var(--accent)] px-2.5 py-1 text-[11px] font-semibold text-white hover:bg-[var(--accent-bright)]"
              >
                <ShieldAlert className="h-3 w-3" />
                {isZh ? '管理员重启' : 'Elevate'}
              </button>
            )}
            <button
              type="button"
              onClick={clearToast}
              className="ml-1 inline-flex h-5 w-5 shrink-0 cursor-pointer items-center justify-center rounded text-[var(--ink-3)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
