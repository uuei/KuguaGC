import {
  Cpu,
  HardDrive,
  LayoutGrid,
  Layers,
  Moon,
  Radar,
  ScrollText,
  Search,
  Settings,
  Sparkles,
  Sun,
  Zap,
} from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useMemo, useState } from 'react';
import { useKuguaStore } from '../../stores/useKuguaStore';
import type { NavTab } from '../../types/api';

interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
}

export function CommandPalette({ open, onClose }: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const config = useKuguaStore((s) => s.config);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);
  const trimMemory = useKuguaStore((s) => s.trimMemory);
  const startCleanupScan = useKuguaStore((s) => s.startCleanupScan);
  const patchConfig = useKuguaStore((s) => s.patchConfig);

  const isZh = config?.language !== 'en_us';
  const theme = config?.theme ?? 'dark';

  useEffect(() => {
    if (!open) setQuery('');
  }, [open]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && open) onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  const actions = useMemo(() => {
    const go = (tab: NavTab) => () => {
      setActiveTab(tab);
      onClose();
    };
    return [
      {
        id: 'trim',
        label: isZh ? '立即执行一键内存瘦身' : 'Run Quick Memory Trim',
        group: isZh ? '快捷操作' : 'Actions',
        icon: Zap,
        run: () => {
          void trimMemory(config?.memory.mode ?? 'gentle', false);
          onClose();
        },
      },
      {
        id: 'scan',
        label: isZh ? '跳转到空间清理并开始扫描' : 'Open Cleaner & Start Scan',
        group: isZh ? '快捷操作' : 'Actions',
        icon: Sparkles,
        run: () => {
          setActiveTab('cleaner');
          void startCleanupScan();
          onClose();
        },
      },
      ...(theme !== 'jade'
        ? [
            {
              id: 'theme-jade',
              label: isZh ? '切换至翡翠动效主题（视频同款）' : 'Switch to Jade Studio Kinetic Theme',
              group: isZh ? '快捷操作' : 'Actions',
              icon: Sparkles,
              run: () => {
                void patchConfig((c) => ({ ...c, theme: 'jade' }), true);
                onClose();
              },
            },
          ]
        : []),
      ...(theme !== 'dark'
        ? [
            {
              id: 'theme-dark',
              label: isZh ? '切换至深色碳素主题（图2风格）' : 'Switch to Obsidian Dark Theme',
              group: isZh ? '快捷操作' : 'Actions',
              icon: Moon,
              run: () => {
                void patchConfig((c) => ({ ...c, theme: 'dark' }), true);
                onClose();
              },
            },
          ]
        : []),
      ...(theme !== 'light'
        ? [
            {
              id: 'theme-light',
              label: isZh ? '切换至浅色纸感主题' : 'Switch to Swiss Paper Light Theme',
              group: isZh ? '快捷操作' : 'Actions',
              icon: Sun,
              run: () => {
                void patchConfig((c) => ({ ...c, theme: 'light' }), true);
                onClose();
              },
            },
          ]
        : []),
      { id: 'nav-dashboard', label: isZh ? '仪表盘 (Overview)' : 'Dashboard', group: isZh ? '导航' : 'Navigate', icon: LayoutGrid, run: go('dashboard') },
      { id: 'nav-memory', label: isZh ? '内存优化 (Memory)' : 'Memory Optimization', group: isZh ? '导航' : 'Navigate', icon: Cpu, run: go('memory') },
      { id: 'nav-processes', label: isZh ? '进程管理 (Processes)' : 'Process Manager', group: isZh ? '导航' : 'Navigate', icon: Layers, run: go('processes') },
      { id: 'nav-shadow', label: isZh ? '影子雷达 (Shadow Radar)' : 'Shadow Radar', group: isZh ? '导航' : 'Navigate', icon: Radar, run: go('shadow') },
      { id: 'nav-cleaner', label: isZh ? '空间清理 (Cleaner)' : 'Storage Cleaner', group: isZh ? '导航' : 'Navigate', icon: Sparkles, run: go('cleaner') },
      { id: 'nav-diskmap', label: isZh ? '磁盘分析 (Disk Map)' : 'Disk Space Map', group: isZh ? '导航' : 'Navigate', icon: HardDrive, run: go('diskmap') },
      { id: 'nav-audit', label: isZh ? '操作日志 (Audit Log)' : 'Audit Log', group: isZh ? '导航' : 'Navigate', icon: ScrollText, run: go('audit') },
      { id: 'nav-settings', label: isZh ? '设置 (Settings)' : 'Settings', group: isZh ? '导航' : 'Navigate', icon: Settings, run: go('settings') },
    ];
  }, [config?.memory.mode, isZh, onClose, patchConfig, setActiveTab, startCleanupScan, theme, trimMemory]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return actions;
    return actions.filter((a) => `${a.label} ${a.group}`.toLowerCase().includes(q));
  }, [actions, query]);

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.14 }}
          onClick={onClose}
          className="fixed inset-0 z-[90] flex items-start justify-center bg-black/55 pt-[14vh] backdrop-blur-[2px]"
        >
          <motion.div
            initial={{ opacity: 0, y: -8, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: -6, scale: 0.98 }}
            transition={{ duration: 0.16, ease: [0.22, 1, 0.36, 1] }}
            onClick={(e) => e.stopPropagation()}
            className="w-full max-w-[480px] overflow-hidden rounded-[12px] border border-[var(--line-strong)] bg-[var(--bg-panel)] shadow-2xl"
          >
            <div className="flex items-center gap-2.5 border-b border-[var(--line)] px-3.5 py-2.5">
              <Search className="h-4 w-4 text-[var(--ink-3)]" />
              <input
                id="command-palette-input"
                name="commandSearch"
                autoFocus
                type="text"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && filtered[0]) filtered[0].run();
                }}
                placeholder={isZh ? '输入页面名称或快捷指令...' : 'Type a command or page...'}
                className="w-full bg-transparent text-[13px] text-[var(--ink-1)] outline-none placeholder:text-[var(--ink-muted)]"
              />
              <kbd className="rounded border border-[var(--line)] bg-[var(--bg-elevated)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--ink-3)]">
                ESC
              </kbd>
            </div>

            <div className="max-h-[320px] overflow-y-auto p-1.5">
              {filtered.length === 0 ? (
                <div className="py-8 text-center text-[12px] text-[var(--ink-3)]">
                  {isZh ? '无匹配指令' : 'No matching commands'}
                </div>
              ) : (
                filtered.map((item) => {
                  const Icon = item.icon;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      onClick={item.run}
                      className="flex w-full cursor-pointer items-center justify-between rounded-[7px] px-3 py-2 text-left text-[12.5px] text-[var(--ink-1)] transition-colors hover:bg-[var(--bg-hover)]"
                    >
                      <span className="flex items-center gap-2.5">
                        <Icon className="h-3.5 w-3.5 text-[var(--accent-bright)]" />
                        <span>{item.label}</span>
                      </span>
                      <span className="text-[10.5px] text-[var(--ink-3)]">{item.group}</span>
                    </button>
                  );
                })
              )}
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
