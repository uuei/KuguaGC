import { useMemo, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { RotateCcw, Shield, Snowflake, Sun, X } from 'lucide-react';
import { CopyButton, GelSwitch, LiquidGlassCard, SegmentedControl } from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { formatBytes } from '../lib/bridge';
import type { ProcessInfo, SystemStatusSummary, UiTheme, UueiPulseConfig } from '../types/api';

type ProcFilter = 'apps' | 'ai' | 'eco' | 'all';

const AI_DEV_KEYWORDS = ['cursor', 'claude', 'code', 'node', 'python', 'ollama', 'llama', 'uv', 'windsurf', 'antigravity', 'cargo', 'rustc', 'playwright', 'language_server'];

export function ProcessesPage({
  status,
  config,
  processes,
  theme,
  onRestoreAll,
  onFreeze,
  onThaw,
  onTrimSingle,
  onAddWhitelist,
  onCopied,
}: {
  status: SystemStatusSummary;
  config: UueiPulseConfig;
  processes: ProcessInfo[];
  theme: UiTheme;
  onRestoreAll: () => Promise<void>;
  onFreeze: (p: ProcessInfo) => Promise<void>;
  onThaw: (p: ProcessInfo) => Promise<void>;
  onTrimSingle: (p: ProcessInfo) => Promise<void>;
  onAddWhitelist: (procName: string) => Promise<void>;
  onCopied: () => void;
}) {
  const lang = config.language;
  const [filter, setFilter] = useState<ProcFilter>('apps');
  const [hideSystem, setHideSystem] = useState(true);
  const [search, setSearch] = useState('');
  const [selectedPid, setSelectedPid] = useState<number | null>(null);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return processes
      .filter((p) => {
        if (hideSystem && p.is_protected) return false;
        if (filter === 'ai') {
          const lower = `${p.name} ${p.cmdline}`.toLowerCase();
          if (!AI_DEV_KEYWORDS.some((kw) => lower.includes(kw))) return false;
        }
        if (filter === 'eco' && !p.eco_qos_enabled && !p.is_suspended) return false;
        if (q && !p.name.toLowerCase().includes(q) && !p.cmdline.toLowerCase().includes(q)) {
          return false;
        }
        return true;
      })
      .slice(0, 80);
  }, [processes, hideSystem, filter, search]);

  const selected = useMemo(
    () => processes.find((p) => p.pid === selectedPid) ?? null,
    [processes, selectedPid],
  );

  const statusPill = (p: ProcessInfo) => {
    if (p.is_protected) {
      return (
        <span
          className="px-2 py-0.5 rounded-full text-[11px] font-medium bg-emerald-500/15 border border-emerald-500/35"
          style={{ color: 'var(--accent-emerald)' }}
        >
          {lang === 'zh_cn' ? '系统保护' : 'Protected'}
        </span>
      );
    }
    if (p.is_suspended) {
      return (
        <span
          className="px-2 py-0.5 rounded-full text-[11px] font-medium bg-violet-500/15 border border-violet-500/35"
          style={{ color: 'var(--accent-violet)' }}
        >
          {lang === 'zh_cn' ? '已冻结' : 'Frozen'}
        </span>
      );
    }
    if (status.foreground_pid === p.pid) {
      return (
        <span
          className="px-2 py-0.5 rounded-full text-[11px] font-medium bg-sky-500/15 border border-sky-500/35"
          style={{ color: 'var(--accent-blue)' }}
        >
          {lang === 'zh_cn' ? '前台活跃' : 'Foreground'}
        </span>
      );
    }
    if (p.eco_qos_enabled) {
      return (
        <span
          className="px-2 py-0.5 rounded-full text-[11px] font-medium bg-emerald-500/15 border border-emerald-500/35"
          style={{ color: 'var(--accent-emerald)' }}
        >
          {lang === 'zh_cn' ? '能效中' : 'EcoQoS'}
        </span>
      );
    }
    return (
      <span className="px-2 py-0.5 rounded-full text-[11px] font-medium glass-sub t3">
        {lang === 'zh_cn' ? '运行中' : 'Running'}
      </span>
    );
  };

  return (
    <div className="space-y-3.5">
      {/* KPI Row */}
      <div className="grid grid-cols-2 lg:grid-cols-4 gap-3.5">
        {[
          { k: lang === 'zh_cn' ? '活跃进程' : 'Active Processes', v: String(status.process_count), col: 'var(--text-1)' },
          { k: lang === 'zh_cn' ? '真实物理内存' : 'Physical RAM Used', v: formatBytes(status.memory.used_physical_bytes), col: 'var(--accent-blue)' },
          { k: lang === 'zh_cn' ? '能效降权 (EcoQoS)' : 'EcoQoS Managed', v: String(status.managed_eco_qos_count), col: 'var(--accent-emerald)' },
          { k: lang === 'zh_cn' ? '已冰冻挂起' : 'Suspended', v: String(status.suspended_count), col: 'var(--accent-amber)' },
        ].map((m) => (
          <LiquidGlassCard key={m.k} className="px-4 py-3.5">
            <div className="relative z-10 text-xs t3">{m.k}</div>
            <div className="relative z-10 text-xl font-bold font-mono mt-0.5" style={{ color: m.col }}>
              {m.v}
            </div>
          </LiquidGlassCard>
        ))}
      </div>

      {/* Filter Bar */}
      <LiquidGlassCard className="p-3 flex flex-wrap items-center justify-between gap-3">
        <div className="relative z-10 flex items-center gap-2.5 flex-wrap">
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={lang === 'zh_cn' ? '搜索进程名或命令行…' : 'Search process or cmdline…'}
            className="glass-input h-8 w-56 px-3 rounded-xl text-xs"
          />
          <SegmentedControl<ProcFilter>
            id="proc-filter-seg"
            value={filter}
            onChange={setFilter}
            options={[
              { value: 'apps', label: lang === 'zh_cn' ? '用户应用' : 'Apps' },
              { value: 'ai', label: lang === 'zh_cn' ? 'AI 与开发' : 'AI & Dev' },
              { value: 'eco', label: lang === 'zh_cn' ? '能效 / 冻结' : 'Eco / Frozen' },
              { value: 'all', label: lang === 'zh_cn' ? '全部' : 'All' },
            ]}
          />
        </div>
        <div className="relative z-10 flex items-center gap-3">
          <div className="flex items-center gap-2 text-xs t2">
            <span>{lang === 'zh_cn' ? '隐藏系统核心进程' : 'Hide System'}</span>
            <GelSwitch checked={hideSystem} onChange={setHideSystem} />
          </div>
          <button
            type="button"
            onClick={() => void onRestoreAll()}
            className="btn-glass h-8 px-3 rounded-xl text-xs font-medium flex items-center gap-1.5"
          >
            <RotateCcw size={13} />
            <span>{lang === 'zh_cn' ? '恢复全部优先级' : 'Restore All'}</span>
          </button>
        </div>
      </LiquidGlassCard>

      {/* Motion Split Layout: Table smoothly compresses while Inspector Drawer slides in! */}
      <div className="flex items-start gap-3.5">
        <motion.div layout className="flex-1 min-w-0 liquid-glass p-3.5" transition={{ type: 'spring', stiffness: 360, damping: 34 }}>
          <div
            className="relative z-10 grid grid-cols-12 px-3 pb-2 text-[11px] font-medium t3 border-b"
            style={{ borderColor: 'var(--glass-border)' }}
          >
            <div className="col-span-5">
              {lang === 'zh_cn' ? '进程 · 点击行展开右侧血缘检视' : 'Process · Click row for lineage inspector'}
            </div>
            <div className="col-span-2 text-right">{lang === 'zh_cn' ? '真实内存' : 'Physical RAM'}</div>
            <div className="col-span-1 text-right">CPU</div>
            <div className="col-span-2 text-center">{lang === 'zh_cn' ? '状态' : 'State'}</div>
            <div className="col-span-2 text-right">{lang === 'zh_cn' ? '操作' : 'Action'}</div>
          </div>

          <div className="relative z-10 space-y-1.5 pt-2 max-h-[470px] overflow-y-auto pr-0.5">
            {filtered.map((p) => {
              const isSel = selectedPid === p.pid;
              return (
                <div
                  key={`${p.pid}-${p.creation_time_100ns}`}
                  onClick={() => setSelectedPid(isSel ? null : p.pid)}
                  className={`grid grid-cols-12 items-center px-3 py-2.5 rounded-2xl cursor-pointer transition ${
                    isSel
                      ? 'bg-sky-500/15 ring-1 ring-sky-400/55 border border-transparent'
                      : 'glass-sub'
                  }`}
                >
                  <div className="col-span-5 flex items-center gap-2.5 min-w-0">
                    <div
                      className="w-7 h-7 rounded-lg bg-sky-500/15 border border-sky-400/30 flex items-center justify-center text-xs font-bold shrink-0"
                      style={{ color: 'var(--accent-blue)' }}
                    >
                      {(p.name[0] || '?').toUpperCase()}
                    </div>
                    <div className="min-w-0">
                      <div className="text-[13px] font-semibold t1 truncate">{p.name}</div>
                      <div className="text-[11px] t3 font-mono">PID {p.pid}</div>
                    </div>
                  </div>
                  <div className="col-span-2 text-right text-xs font-bold font-mono t1">
                    {formatBytes(p.private_working_set_bytes)}
                  </div>
                  <div className="col-span-1 text-right text-xs font-mono t3">
                    {p.cpu_percent.toFixed(1)}%
                  </div>
                  <div className="col-span-2 flex justify-center">{statusPill(p)}</div>
                  <div
                    className="col-span-2 flex justify-end"
                    onClick={(e) => e.stopPropagation()}
                  >
                    {p.is_protected ? (
                      <span
                        className="text-[11px] font-medium flex items-center gap-1"
                        style={{ color: 'var(--accent-emerald)' }}
                      >
                        <Shield size={12} />
                        {lang === 'zh_cn' ? '受保护' : 'Shielded'}
                      </span>
                    ) : p.is_suspended ? (
                      <button
                        type="button"
                        onClick={(e) => {
                          fireClickSpark(e.clientX, e.clientY, theme);
                          void onThaw(p);
                        }}
                        className="btn-primary px-2.5 py-1 rounded-lg text-[11px] font-medium flex items-center gap-1"
                      >
                        <Sun size={11} />
                        {lang === 'zh_cn' ? '解冻' : 'Thaw'}
                      </button>
                    ) : (
                      <button
                        type="button"
                        onClick={(e) => {
                          fireClickSpark(e.clientX, e.clientY, theme);
                          void onFreeze(p);
                        }}
                        className="btn-glass px-2.5 py-1 rounded-lg text-[11px] font-medium flex items-center gap-1"
                      >
                        <Snowflake size={11} />
                        {lang === 'zh_cn' ? '冻结' : 'Freeze'}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </motion.div>

        <AnimatePresence initial={false}>
          {selected && (
            <motion.aside
              key="proc-drawer"
              initial={{ width: 0, opacity: 0, x: 24 }}
              animate={{ width: 344, opacity: 1, x: 0 }}
              exit={{ width: 0, opacity: 0, x: 24 }}
              transition={{ type: 'spring', stiffness: 360, damping: 34 }}
              className="shrink-0 overflow-hidden"
            >
              <div className="liquid-glass p-4 space-y-3.5 w-[344px]">
                <div className="relative z-10 flex items-center justify-between gap-2">
                  <div className="min-w-0">
                    <div className="text-sm font-bold t1 truncate">{selected.name}</div>
                    <div className="text-xs font-mono t3">
                      PID {selected.pid} · PPID {selected.ppid}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => setSelectedPid(null)}
                    className="btn-glass w-7 h-7 rounded-lg flex items-center justify-center shrink-0"
                  >
                    <X size={13} />
                  </button>
                </div>

                <div className="relative z-10 glass-sub p-3 rounded-xl space-y-1.5 text-xs">
                  <div className="text-[11px] t3">
                    {lang === 'zh_cn' ? 'ETW 进程血缘链' : 'ETW Process Lineage'}
                  </div>
                  <div className="t2">
                    ↳ {selected.parent_name || `PPID ${selected.ppid}`}
                  </div>
                  <div className="pl-3 font-semibold" style={{ color: 'var(--accent-blue)' }}>
                    ↳ {selected.name} ({formatBytes(selected.private_working_set_bytes)})
                  </div>
                </div>

                <div className="relative z-10 code-box p-3 rounded-xl space-y-1.5">
                  <div className="flex items-center justify-between">
                    <span className="text-[11px] t3">
                      {lang === 'zh_cn' ? '命令行参数' : 'Command Line'}
                    </span>
                    <CopyButton
                      text={selected.cmdline || selected.image_path || selected.name}
                      lang={lang}
                      onCopied={onCopied}
                    />
                  </div>
                  <div className="text-[11px] font-mono break-all leading-relaxed selectable max-h-28 overflow-y-auto">
                    {selected.cmdline || selected.image_path || (lang === 'zh_cn' ? '（受权限隔离保护）' : '(Redacted by privilege boundary)')}
                  </div>
                </div>

                {selected.is_protected ? (
                  <div
                    className="relative z-10 text-xs p-2.5 rounded-xl bg-emerald-500/12 border border-emerald-500/30"
                    style={{ color: 'var(--accent-emerald)' }}
                  >
                    {lang === 'zh_cn'
                      ? '系统关键受保护进程：UueiPulse 安全内核禁止对其进行修剪、降权、冻结或终止。'
                      : 'System-critical protected process: UueiPulse safety laws forbid trimming, throttling, or suspending it.'}
                  </div>
                ) : (
                  <div className="relative z-10 space-y-2 pt-1">
                    <div className="flex gap-2">
                      <button
                        type="button"
                        onClick={(e) => {
                          fireClickSpark(e.clientX, e.clientY, theme);
                          void onTrimSingle(selected);
                        }}
                        className="btn-glass flex-1 h-9 rounded-xl text-xs font-medium"
                      >
                        {lang === 'zh_cn' ? '释放内存' : 'Trim RAM'}
                      </button>
                      <button
                        type="button"
                        onClick={(e) => {
                          fireClickSpark(e.clientX, e.clientY, theme);
                          if (selected.is_suspended) void onThaw(selected);
                          else void onFreeze(selected);
                        }}
                        className="btn-primary flex-1 h-9 rounded-xl text-xs font-semibold"
                      >
                        {selected.is_suspended
                          ? lang === 'zh_cn'
                            ? '解冻恢复'
                            : 'Thaw'
                          : lang === 'zh_cn'
                            ? '冰冻挂起'
                            : 'Freeze'}
                      </button>
                    </div>
                    <button
                      type="button"
                      onClick={() => void onAddWhitelist(selected.name)}
                      className="btn-glass w-full h-8 rounded-xl text-xs font-medium"
                    >
                      {lang === 'zh_cn' ? '+ 加入安全白名单' : '+ Add to Whitelist'}
                    </button>
                  </div>
                )}
              </div>
            </motion.aside>
          )}
        </AnimatePresence>
      </div>
    </div>
  );
}
