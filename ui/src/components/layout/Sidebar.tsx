import {
  ChevronLeft,
  ChevronRight,
  Cpu,
  HardDrive,
  LayoutGrid,
  Layers,
  Radar,
  ScrollText,
  Search,
  Settings,
  Sparkles,
} from 'lucide-react';
import { motion } from 'motion/react';
import { formatBytes } from '../../lib/bridge';
import { cn } from '../../lib/cn';
import { getStrings } from '../../lib/i18n';
import { useKuguaStore } from '../../stores/useKuguaStore';
import type { NavTab } from '../../types/api';

const NAV_ITEMS: Array<{ id: NavTab; icon: typeof LayoutGrid }> = [
  { id: 'dashboard', icon: LayoutGrid },
  { id: 'memory', icon: Cpu },
  { id: 'processes', icon: Layers },
  { id: 'shadow', icon: Radar },
  { id: 'cleaner', icon: Sparkles },
  { id: 'diskmap', icon: HardDrive },
  { id: 'audit', icon: ScrollText },
  { id: 'settings', icon: Settings },
];

interface SidebarProps {
  onOpenCommandPalette: () => void;
}

/**
 * Flush architectural sidebar matching Quarra Labs (图2):
 * compact brand row, ⌘K command launcher, crisp hairline active nav items, live resource pools list,
 * and minimal bottom reclaimed-space progress card.
 */
export function Sidebar({ onOpenCommandPalette }: SidebarProps) {
  const activeTab = useKuguaStore((s) => s.activeTab);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);
  const collapsed = useKuguaStore((s) => s.sidebarCollapsed);
  const toggleSidebar = useKuguaStore((s) => s.toggleSidebar);
  const config = useKuguaStore((s) => s.config);
  const status = useKuguaStore((s) => s.status);
  const processes = useKuguaStore((s) => s.processes);
  const shadows = useKuguaStore((s) => s.shadows);
  const drives = useKuguaStore((s) => s.drives);
  const auditLogs = useKuguaStore((s) => s.auditLogs);
  const trimHistory = useKuguaStore((s) => s.trimHistory);
  const updateState = useKuguaStore((s) => s.updateState);
  const windowAction = useKuguaStore((s) => s.windowAction);

  const lang = config?.language ?? 'zh_cn';
  const isZh = lang !== 'en_us';
  const strings = getStrings(lang);

  const usedRam = status?.memory.used_physical_bytes ?? 0;
  const totalRam = Math.max(1, status?.memory.total_physical_bytes ?? 1);
  const standbyBytes = Math.round(usedRam * 0.30);
  const vramBytes = status?.total_gpu_vram_used_bytes ?? 0;

  const reclaimedTotal =
    auditLogs.reduce((sum, r) => (r.success ? sum + r.bytes_reclaimed : sum), 0) +
    trimHistory.reduce((sum, r) => sum + r.reclaimed_bytes, 0);

  const hasUpdate =
    updateState.state === 'available' ||
    updateState.state === 'downloading' ||
    updateState.state === 'verifying' ||
    updateState.state === 'installing';

  const progressRatio = Math.min(100, Math.max(14, Math.round((usedRam / totalRam) * 100)));

  return (
    <motion.aside
      layout
      initial={false}
      animate={{ width: collapsed ? 58 : 220 }}
      transition={{ type: 'spring', stiffness: 420, damping: 36 }}
      className="flex h-full shrink-0 flex-col border-r border-[var(--line)] bg-[var(--bg-sidebar)]"
    >
      {/* Top Brand Header (drag region) */}
      <div
        onMouseDown={(e) => {
          if (e.button === 0 && !(e.target as HTMLElement).closest('button')) {
            void windowAction('drag');
          }
        }}
        className={cn(
          'flex h-12 shrink-0 items-center justify-between border-b border-[var(--line)] px-3',
          collapsed && 'justify-center px-0',
        )}
      >
        <div className="flex min-w-0 items-center gap-2">
          <img
            src="./avatar.png"
            alt="KuguaGC"
            draggable={false}
            className="h-5 w-5 shrink-0 rounded-[5px] object-cover ring-1 ring-white/15"
          />
          {!collapsed && (
            <span className="truncate text-[13.5px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
              KuguaGC
            </span>
          )}
        </div>
        {!collapsed && (
          <button
            type="button"
            onClick={toggleSidebar}
            title={strings.collapseSidebar}
            className="flex h-6 w-6 cursor-pointer items-center justify-center rounded-[5px] text-[var(--ink-3)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
          </button>
        )}
      </div>

      {/* Quick Jump Command Search (⌘K) */}
      <div className={cn('px-2.5 pt-2.5 pb-1.5', collapsed && 'px-2')}>
        <button
          type="button"
          onClick={collapsed ? toggleSidebar : onOpenCommandPalette}
          title={collapsed ? strings.expandSidebar : 'Jump to... (Ctrl+K)'}
          className={cn(
            'flex h-8 w-full cursor-pointer items-center rounded-[7px] border border-[var(--line)] bg-[var(--bg-input)] text-[12px] text-[var(--ink-3)] transition-colors hover:border-[var(--line-strong)] hover:text-[var(--ink-2)]',
            collapsed ? 'justify-center px-0' : 'justify-between px-2.5',
          )}
        >
          {collapsed ? (
            <ChevronRight className="h-3.5 w-3.5" />
          ) : (
            <>
              <span className="flex items-center gap-2">
                <Search className="h-3.5 w-3.5" />
                <span>{isZh ? '快速跳转' : 'Jump to'}</span>
              </span>
              <kbd className="rounded border border-[var(--line)] bg-[var(--bg-elevated)] px-1.5 py-[1px] font-mono text-[10px] text-[var(--ink-3)]">
                ⌘K
              </kbd>
            </>
          )}
        </button>
      </div>

      {/* Main Navigation List */}
      <nav className="flex flex-col gap-0.5 px-2 py-1">
        {NAV_ITEMS.map(({ id, icon: Icon }) => {
          const active = activeTab === id;
          const count =
            id === 'processes'
              ? status?.process_count ?? processes.length
              : id === 'shadow'
                ? shadows.length
                : null;
          const isShadowAlert = id === 'shadow' && shadows.length > 0;

          return (
            <button
              key={id}
              type="button"
              onClick={() => setActiveTab(id)}
              title={collapsed ? strings.nav[id].label : undefined}
              className={cn(
                'group relative flex h-8 w-full cursor-pointer items-center rounded-[7px] text-[12.5px] font-medium transition-colors outline-none',
                collapsed ? 'justify-center px-0' : 'gap-2.5 px-2.5',
                active
                  ? 'border border-[var(--line-strong)] bg-[var(--bg-active)] text-[var(--active-ink)]'
                  : 'border border-transparent text-[var(--ink-2)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]',
              )}
            >
              <Icon
                className={cn(
                  'h-[15px] w-[15px] shrink-0',
                  active ? 'text-[var(--active-ink)]' : 'text-[var(--ink-3)] group-hover:text-[var(--ink-2)]',
                )}
              />
              {!collapsed && <span className="flex-1 truncate text-left">{strings.nav[id].label}</span>}

              {!collapsed && isShadowAlert && (
                <span
                  className={cn(
                    'tabular-nums rounded-[5px] px-1.5 py-[1px] font-mono text-[10.5px] font-semibold',
                    active
                      ? 'bg-white/18 text-[var(--active-ink)]'
                      : 'bg-[var(--accent-dim)] text-[var(--accent-bright)]',
                  )}
                >
                  {shadows.length}
                </span>
              )}

              {!collapsed && !isShadowAlert && count !== null && count > 0 && (
                <span
                  className={cn(
                    'tabular-nums font-mono text-[11px]',
                    active ? 'text-[var(--active-ink)] opacity-75' : 'text-[var(--ink-3)]',
                  )}
                >
                  {count}
                </span>
              )}

              {id === 'settings' && hasUpdate && (
                <span
                  className={cn(
                    'h-1.5 w-1.5 rounded-full bg-[var(--ok)]',
                    collapsed && 'absolute top-1.5 right-1.5',
                  )}
                />
              )}
            </button>
          );
        })}
      </nav>

      {/* Live Resource Pools Section (exact Quarra Labs "Clusters" sidebar list) */}
      {!collapsed && (
        <div className="mt-3 flex-1 overflow-y-auto border-t border-[var(--line)] px-3 pt-3">
          <div className="mb-2 text-[10.5px] font-medium tracking-wide text-[var(--ink-3)]">
            {isZh ? '系统资源节点' : 'Resource Nodes'}
          </div>
          <div className="space-y-0.5">
            <button
              type="button"
              onClick={() => setActiveTab('memory')}
              className="flex h-7 w-full cursor-pointer items-center justify-between rounded-[6px] px-1.5 text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
            >
              <span className="flex items-center gap-2 text-[var(--ink-1)]">
                <span className="h-1.5 w-1.5 rounded-full bg-[var(--accent-bright)]" />
                <span>{isZh ? '物理内存' : 'Physical RAM'}</span>
              </span>
              <span className="tabular-nums font-mono text-[11px] text-[var(--ink-2)]">
                {formatBytes(usedRam)}
              </span>
            </button>

            <button
              type="button"
              onClick={() => setActiveTab('memory')}
              className="flex h-7 w-full cursor-pointer items-center justify-between rounded-[6px] px-1.5 text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
            >
              <span className="flex items-center gap-2 text-[var(--ink-2)]">
                <span className="h-1.5 w-1.5 rounded-full bg-[var(--ink-muted)]" />
                <span>{isZh ? '待机缓存' : 'Standby'}</span>
              </span>
              <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                {formatBytes(standbyBytes)}
              </span>
            </button>

            <button
              type="button"
              onClick={() => setActiveTab('processes')}
              className="flex h-7 w-full cursor-pointer items-center justify-between rounded-[6px] px-1.5 text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
            >
              <span className="flex items-center gap-2 text-[var(--ink-2)]">
                <span className="h-1.5 w-1.5 rounded-full bg-[var(--ink-muted)]" />
                <span>{isZh ? 'GPU 显存' : 'GPU VRAM'}</span>
              </span>
              <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                {formatBytes(vramBytes)}
              </span>
            </button>

            {drives.slice(0, 3).map((d) => (
              <button
                key={d.root}
                type="button"
                onClick={() => setActiveTab('diskmap')}
                className="flex h-7 w-full cursor-pointer items-center justify-between rounded-[6px] px-1.5 text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
              >
                <span className="flex min-w-0 items-center gap-2 text-[var(--ink-2)]">
                  <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--ink-muted)]" />
                  <span className="truncate">{d.root}</span>
                </span>
                <span className="tabular-nums shrink-0 font-mono text-[11px] text-[var(--ink-3)]">
                  {formatBytes(d.used_bytes)}
                </span>
              </button>
            ))}
          </div>
        </div>
      )}

      {/* Bottom Reclaimed Summary Footer (exact Quarra Labs "Backfilled this month" block) */}
      {!collapsed && (
        <div className="p-2.5">
          <div className="rounded-[9px] border border-[var(--line)] bg-[var(--bg-panel)] p-3">
            <div className="flex items-center justify-between text-[11px] text-[var(--ink-3)]">
              <span>{isZh ? '累计安全回收' : 'Safe reclaimed'}</span>
              <span className="font-mono">v{status?.version ?? '2.2.3'}</span>
            </div>
            <div className="mt-1.5 flex items-baseline gap-1.5">
              <span className="tabular-nums text-[14px] font-semibold text-[var(--ink-1)]">
                {reclaimedTotal > 0 ? formatBytes(reclaimedTotal) : formatBytes(standbyBytes)}
              </span>
              <span className="text-[11px] text-[var(--ink-3)]">
                {reclaimedTotal > 0
                  ? isZh
                    ? '已释放'
                    : 'reclaimed'
                  : isZh
                    ? '可回收待机'
                    : 'reclaimable'}
              </span>
            </div>
            <div className="mt-2.5 h-[3px] w-full overflow-hidden rounded-full bg-[var(--bg-track)]">
              <div
                className="h-full rounded-full bg-[var(--accent)] transition-[width] duration-500"
                style={{ width: `${progressRatio}%` }}
              />
            </div>
          </div>
        </div>
      )}
    </motion.aside>
  );
}
