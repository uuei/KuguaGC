import { AlertTriangle, Loader2 } from 'lucide-react';
import { AnimatePresence, motion, MotionConfig } from 'motion/react';
import { useEffect, useState } from 'react';
import { CommandPalette } from './components/layout/CommandPalette';
import { Sidebar } from './components/layout/Sidebar';
import { ToastLayer } from './components/layout/ToastLayer';
import { TopHeader, type TimeRange } from './components/layout/TopHeader';
import { ActionButton } from './components/ui/ActionButton';
import { getStrings } from './lib/i18n';
import { AuditPage } from './pages/AuditPage';
import { CleanerPage } from './pages/CleanerPage';
import { DashboardPage } from './pages/DashboardPage';
import { DiskMapPage } from './pages/DiskMapPage';
import { MemoryPage } from './pages/MemoryPage';
import { ProcessesPage } from './pages/ProcessesPage';
import { SettingsPage } from './pages/SettingsPage';
import { ShadowRadarPage } from './pages/ShadowRadarPage';
import { useKuguaStore } from './stores/useKuguaStore';

export default function App() {
  const init = useKuguaStore((s) => s.init);
  const booted = useKuguaStore((s) => s.booted);
  const bootError = useKuguaStore((s) => s.bootError);
  const activeTab = useKuguaStore((s) => s.activeTab);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);

  const [cmdOpen, setCmdOpen] = useState(false);
  const [timeRange, setTimeRange] = useState<TimeRange>('24h');

  useEffect(() => init(), [init]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setCmdOpen((v) => !v);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const bezier = config?.bezier_easing ?? [0.22, 1, 0.36, 1];
  const lang = config?.language ?? 'zh_cn';
  const strings = getStrings(lang);

  const renderPage = () => {
    switch (activeTab) {
      case 'dashboard':
        return <DashboardPage timeRange={timeRange} />;
      case 'memory':
        return <MemoryPage />;
      case 'processes':
        return <ProcessesPage />;
      case 'shadow':
        return <ShadowRadarPage />;
      case 'cleaner':
        return <CleanerPage />;
      case 'diskmap':
        return <DiskMapPage />;
      case 'audit':
        return <AuditPage />;
      case 'settings':
        return <SettingsPage />;
      default:
        return <DashboardPage timeRange={timeRange} />;
    }
  };

  return (
    <MotionConfig reducedMotion="user">
      <div className="kugua-stage flex h-screen w-screen overflow-hidden bg-[var(--bg-canvas)] text-[var(--ink-1)]">
        {/* Flush Architectural Sidebar (Quarra Labs layout) */}
        <Sidebar onOpenCommandPalette={() => setCmdOpen(true)} />

        {/* Main Workspace Stage */}
        <div className="flex min-w-0 flex-1 flex-col">
          <TopHeader timeRange={timeRange} onTimeRangeChange={setTimeRange} />

          {status?.safe_read_only_mode && (
            <div className="flex items-center justify-between gap-3 border-b border-[var(--warn-border)] bg-[var(--warn-dim)] px-5 py-2 text-[12px] font-medium text-[var(--warn)]">
              <div className="flex items-center gap-2">
                <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                <span>{strings.safeModeBanner}</span>
              </div>
              <ActionButton size="xs" variant="warn" onClick={() => setActiveTab('settings')}>
                {lang === 'en_us' ? 'Recover' : '前往恢复'}
              </ActionButton>
            </div>
          )}

          <main className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden p-4">
            {!booted ? (
              <div className="flex h-full items-center justify-center">
                <div className="qc-panel flex items-center gap-2.5 px-5 py-3.5 text-[12.5px] text-[var(--ink-2)]">
                  <Loader2 className="h-4 w-4 animate-spin text-[var(--accent)]" />
                  <span>{lang === 'en_us' ? 'Connecting to KuguaGC Rust engine...' : '正在连接 KuguaGC 引擎...'}</span>
                </div>
              </div>
            ) : bootError ? (
              <div className="flex h-full items-center justify-center">
                <div className="qc-panel max-w-md space-y-3 p-6 text-center">
                  <AlertTriangle className="mx-auto h-6 w-6 text-[var(--warn)]" />
                  <div className="text-[14px] font-semibold">
                    {lang === 'en_us' ? 'Engine Bridge Disconnected' : '引擎桥接未就绪'}
                  </div>
                  <p className="text-[12px] text-[var(--ink-3)]">{bootError}</p>
                  <ActionButton variant="stark" size="sm" onClick={() => window.location.reload()}>
                    {lang === 'en_us' ? 'Reconnect' : '重新连接'}
                  </ActionButton>
                </div>
              </div>
            ) : (
              <AnimatePresence mode="wait" initial={false}>
                <motion.div
                  key={activeTab}
                  initial={{ opacity: 0, y: 6 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0, y: -4 }}
                  transition={{ duration: 0.18, ease: bezier }}
                  className="mx-auto max-w-[1440px]"
                >
                  {renderPage()}
                </motion.div>
              </AnimatePresence>
            )}
          </main>
        </div>

        <CommandPalette open={cmdOpen} onClose={() => setCmdOpen(false)} />
        <ToastLayer />
      </div>
    </MotionConfig>
  );
}
