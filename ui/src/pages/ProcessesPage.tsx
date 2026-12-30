import NumberFlow from '@number-flow/react';
import {
  CheckCircle2,
  CornerDownRight,
  Lock,
  Plus,
  RotateCcw,
  Scissors,
  Search,
  Shield,
  ShieldAlert,
  Snowflake,
  Sun,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { MicroBarSpark } from '../components/charts/MicroBarSpark';
import { AppBrandIcon } from '../components/icons/AppBrandIcon';
import { AnimatedCopyButton } from '../components/motion/AnimatedCopyButton';
import { SegmentedTabs } from '../components/motion/SegmentedTabs';
import { SpringSwitch } from '../components/motion/SpringSwitch';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { ProcessInfo } from '../types/api';

type ProcessFilter = 'user' | 'ai_dev' | 'governed' | 'all';
const AI_DEV_RE = /(cursor|code|claude|windsurf|node|python|uv|rustc|cargo|docker|ollama|mcp|chrome|msedge)/i;

function buildSpark(seed: number, cur: number, scale = 0.25): number[] {
  const base = Math.max(0.5, cur);
  return Array.from({ length: 12 }, (_, i) =>
    Number(Math.max(0.1, base * (1 + (Math.sin(i * 0.9 + seed) * 0.6 + Math.cos(i * 1.3 + seed) * 0.4) * scale)).toFixed(2)),
  );
}

export function ProcessesPage() {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const processes = useKuguaStore((s) => s.processes);
  const shadows = useKuguaStore((s) => s.shadows);
  const restoreAllProcesses = useKuguaStore((s) => s.restoreAllProcesses);
  const freezeProcess = useKuguaStore((s) => s.freezeProcess);
  const thawProcess = useKuguaStore((s) => s.thawProcess);
  const trimSingleProcess = useKuguaStore((s) => s.trimSingleProcess);
  const patchConfig = useKuguaStore((s) => s.patchConfig);

  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState<ProcessFilter>('user');
  const [hideSystem, setHideSystem] = useState(true);
  const [selectedPid, setSelectedPid] = useState<number | null>(null);
  const [restoring, setRestoring] = useState<'idle' | 'loading' | 'done'>('idle');

  const isZh = config?.language !== 'en_us';
  const shadowPidSet = useMemo(() => new Set(shadows.map((sh) => sh.identity.pid)), [shadows]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return [...processes]
      .filter((p) => {
        if (hideSystem && p.is_protected && filter !== 'all') return false;
        if (filter === 'ai_dev' && !AI_DEV_RE.test(`${p.name} ${p.cmdline}`)) return false;
        if (filter === 'governed' && !p.eco_qos_enabled && !p.is_suspended) return false;
        if (q && !`${p.name} ${p.cmdline} ${p.pid}`.toLowerCase().includes(q)) return false;
        return true;
      })
      .sort((a, b) => b.private_working_set_bytes - a.private_working_set_bytes);
  }, [processes, query, filter, hideSystem]);

  const selected: ProcessInfo | null = useMemo(() => {
    if (filtered.length === 0) return null;
    return filtered.find((p) => p.pid === selectedPid) ?? filtered[0];
  }, [filtered, selectedPid]);

  const totalPrivateBytes = useMemo(
    () => processes.reduce((s, p) => s + p.private_working_set_bytes, 0),
    [processes],
  );

  const cpuSpark = useMemo(
    () => (selected ? buildSpark(selected.pid % 11, Math.max(1, selected.cpu_percent), 0.4) : []),
    [selected],
  );
  const ramSpark = useMemo(
    () =>
      selected
        ? buildSpark((selected.pid % 7) + 2, selected.private_working_set_bytes / (1024 * 1024), 0.14)
        : [],
    [selected],
  );

  const handleRestoreAll = async () => {
    setRestoring('loading');
    await restoreAllProcesses();
    setRestoring('done');
    window.setTimeout(() => setRestoring('idle'), 1400);
  };

  const handleAddWhitelist = async (proc: ProcessInfo) => {
    const name = proc.name.toLowerCase();
    await patchConfig((c) => {
      if (c.whitelist.excluded_processes.some((x) => x.toLowerCase() === name)) return c;
      return {
        ...c,
        whitelist: { ...c.whitelist, excluded_processes: [...c.whitelist.excluded_processes, proc.name] },
      };
    });
  };

  return (
    <div className="space-y-3.5">
      {/* Header + 4-Cell Unified Hairline KPI Strip */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? '进程治理与血缘检视' : 'Process Governance & Lineage'}
          </h1>
          <p className="mt-0.5 text-[12px] text-[var(--ink-3)]">
            {isZh ? '真实私有物理工作集 · EcoQoS 能效降权与安全挂起' : 'True private working set · EcoQoS & freeze control'}
          </p>
        </div>

        <ActionButton
          variant="subtle"
          size="sm"
          state={restoring}
          icon={<RotateCcw className="h-3.5 w-3.5" />}
          onClick={() => void handleRestoreAll()}
        >
          {isZh ? '恢复全部优先级' : 'Restore All Priorities'}
        </ActionButton>
      </div>

      {/* Unified 4-Col Hairline KPI Strip */}
      <section className="qc-panel grid grid-cols-2 divide-y divide-[var(--line)] overflow-hidden lg:grid-cols-4 lg:divide-x lg:divide-y-0">
        <div className="p-3.5">
          <div className="flex items-center justify-between text-[11px] text-[var(--ink-3)]">
            <span>{isZh ? '活跃进程' : 'Active Processes'}</span>
            <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
          </div>
          <div className="tabular-nums mt-1.5 text-[24px] leading-none font-semibold text-[var(--ink-1)]">
            <NumberFlow value={status?.process_count ?? processes.length} />
          </div>
        </div>

        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? '物理内存占用' : 'Physical RAM'}</div>
          <div className="tabular-nums mt-1.5 font-mono text-[22px] leading-none font-semibold text-[var(--ink-1)]">
            {formatBytes(status?.memory.used_physical_bytes ?? totalPrivateBytes)}
          </div>
        </div>

        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? 'EcoQoS 能效降权' : 'EcoQoS Governed'}</div>
          <div className="tabular-nums mt-1.5 text-[24px] leading-none font-semibold text-[var(--accent-bright)]">
            <NumberFlow value={status?.managed_eco_qos_count ?? 0} />
          </div>
        </div>

        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? '已冻结挂起' : 'Frozen'}</div>
          <div className="tabular-nums mt-1.5 text-[24px] leading-none font-semibold text-[var(--ink-1)]">
            <NumberFlow value={status?.suspended_count ?? 0} />
          </div>
        </div>
      </section>

      {/* Filter Toolbar */}
      <section className="qc-panel flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
        <div className="relative min-w-[200px] flex-1 max-w-xs">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-[var(--ink-muted)]" />
          <input
            id="process-search"
            name="processSearch"
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={isZh ? '搜索进程名、PID 或命令行...' : 'Search process, PID, or cmdline...'}
            className="qc-input h-8 pr-3 pl-8"
          />
        </div>

        <SegmentedTabs<ProcessFilter>
          id="proc-filter-qc"
          size="sm"
          value={filter}
          onChange={setFilter}
          options={[
            { value: 'user', label: isZh ? '用户应用' : 'User Apps' },
            { value: 'ai_dev', label: isZh ? 'AI 与开发' : 'AI & Dev' },
            { value: 'governed', label: isZh ? '能效/冻结' : 'Governed' },
            { value: 'all', label: isZh ? '全部' : 'All' },
          ]}
        />

        <div className="flex items-center gap-2 text-[12px] text-[var(--ink-2)]">
          <span>{isZh ? '隐藏系统进程' : 'Hide System'}</span>
          <SpringSwitch checked={hideSystem} onChange={setHideSystem} />
        </div>
      </section>

      {/* Main Split: Process Table (8/12) + Lineage Inspector (4/12) */}
      <div className="grid grid-cols-1 gap-3.5 xl:grid-cols-12">
        <section className="qc-panel overflow-hidden xl:col-span-8">
          <div className="grid grid-cols-[minmax(160px,2.2fr)_90px_62px_78px_88px_118px] items-center gap-2 border-b border-[var(--line)] px-4 py-2.5 text-[11px] font-medium text-[var(--ink-3)]">
            <span>{isZh ? '进程' : 'Process'}</span>
            <span className="text-right">{isZh ? '私有内存' : 'Memory'}</span>
            <span className="text-right">CPU</span>
            <span className="text-right">{isZh ? '显存' : 'VRAM'}</span>
            <span className="text-center">{isZh ? '状态' : 'State'}</span>
            <span className="text-right">{isZh ? '操作' : 'Action'}</span>
          </div>

          <div className="max-h-[430px] divide-y divide-[var(--line-subtle)] overflow-y-auto">
            {filtered.map((proc) => {
              const isSelected = selected?.pid === proc.pid;
              const isShadow = shadowPidSet.has(proc.pid);
              const isFg = status?.foreground_pid === proc.pid;

              return (
                <div
                  key={`${proc.pid}-${proc.creation_time_100ns}`}
                  onClick={() => setSelectedPid(proc.pid)}
                  className={cn(
                    'grid cursor-pointer grid-cols-[minmax(160px,2.2fr)_90px_62px_78px_88px_118px] items-center gap-2 px-4 py-2.5 text-[12px] transition-colors',
                    isSelected
                      ? 'bg-[var(--accent-dim)]'
                      : 'hover:bg-[var(--bg-hover)]',
                  )}
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    <AppBrandIcon name={proc.name} size="sm" />
                    <div className="min-w-0">
                      <div className="truncate font-medium text-[var(--ink-1)]">{proc.name}</div>
                      <div className="tabular-nums font-mono text-[10.5px] text-[var(--ink-3)]">
                        PID {proc.pid}
                      </div>
                    </div>
                  </div>

                  <span className="tabular-nums text-right font-mono font-medium text-[var(--ink-1)]">
                    {formatBytes(proc.private_working_set_bytes)}
                  </span>

                  <span className="tabular-nums text-right font-mono text-[var(--ink-2)]">
                    {proc.cpu_percent.toFixed(1)}%
                  </span>

                  <span className="tabular-nums text-right font-mono text-[var(--ink-3)]">
                    {proc.vram_bytes > 0 ? formatBytes(proc.vram_bytes) : '—'}
                  </span>

                  <div className="flex justify-center">
                    {proc.is_protected ? (
                      <span className="qc-badge qc-badge-neutral">
                        <Lock className="h-2.5 w-2.5" />
                        {isZh ? '保护' : 'Safe'}
                      </span>
                    ) : proc.is_suspended ? (
                      <span className="qc-badge qc-badge-accent">{isZh ? '已冻结' : 'Frozen'}</span>
                    ) : isShadow ? (
                      <span className="qc-badge qc-badge-warn">{isZh ? '疑似孤儿' : 'Orphan'}</span>
                    ) : isFg ? (
                      <span className="qc-badge qc-badge-ok">{isZh ? '前台' : 'Active'}</span>
                    ) : proc.eco_qos_enabled ? (
                      <span className="qc-badge qc-badge-accent">EcoQoS</span>
                    ) : (
                      <span className="qc-badge qc-badge-neutral">{isZh ? '正常' : 'Normal'}</span>
                    )}
                  </div>

                  <div
                    className="flex items-center justify-end gap-1"
                    onClick={(e) => e.stopPropagation()}
                  >
                    {!proc.is_protected && (
                      <>
                        <button
                          type="button"
                          onClick={() => void trimSingleProcess(proc)}
                          title={isZh ? '修剪工作集' : 'Trim working set'}
                          className="flex h-6 w-6 cursor-pointer items-center justify-center rounded-[5px] border border-[var(--line-strong)] bg-[var(--bg-elevated)] text-[var(--ink-2)] hover:text-[var(--ink-1)]"
                        >
                          <Scissors className="h-3 w-3" />
                        </button>
                        <ActionButton
                          size="xs"
                          variant="subtle"
                          icon={
                            proc.is_suspended ? (
                              <Sun className="h-3 w-3 text-[var(--warn)]" />
                            ) : (
                              <Snowflake className="h-3 w-3 text-[var(--accent-bright)]" />
                            )
                          }
                          onClick={() =>
                            void (proc.is_suspended ? thawProcess(proc) : freezeProcess(proc))
                          }
                        >
                          {proc.is_suspended ? (isZh ? '解冻' : 'Thaw') : isZh ? '冻结' : 'Freeze'}
                        </ActionButton>
                      </>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        {/* Right: Process Lineage Inspector */}
        <section className="qc-panel flex flex-col justify-between gap-4 p-4 xl:col-span-4">
          {selected ? (
            <>
              <div className="space-y-3.5">
                <div className="flex items-center justify-between gap-2 border-b border-[var(--line)] pb-3">
                  <span className="truncate text-[13.5px] font-semibold text-[var(--ink-1)]">
                    {selected.name}
                  </span>
                  <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                    PID {selected.pid}
                  </span>
                </div>

                {/* Parent -> Child Lineage Box */}
                <div className="qc-inset space-y-2 p-3">
                  <div className="flex items-center gap-2 text-[12px]">
                    <AppBrandIcon name={selected.parent_name || 'system'} size="sm" />
                    <span className="truncate font-medium text-[var(--ink-1)]">
                      {selected.parent_name || `Parent PID ${selected.ppid}`}
                    </span>
                    <span className="qc-badge qc-badge-neutral ml-auto">
                      {shadowPidSet.has(selected.pid)
                        ? isZh
                          ? '已退出'
                          : 'Exited'
                        : isZh
                          ? '父进程'
                          : 'Parent'}
                    </span>
                  </div>
                  <div className="flex items-center gap-2 pl-4 text-[12px]">
                    <CornerDownRight className="h-3.5 w-3.5 shrink-0 text-[var(--accent-bright)]" />
                    <span className="truncate font-medium text-[var(--ink-1)]">{selected.name}</span>
                    {shadowPidSet.has(selected.pid) && (
                      <span className="qc-badge qc-badge-accent">MCP</span>
                    )}
                  </div>
                </div>

                {/* Command Line */}
                <div className="space-y-1.5">
                  <div className="flex items-center justify-between text-[11px] text-[var(--ink-3)]">
                    <span>{isZh ? '命令行参数' : 'Command Line'}</span>
                    <AnimatedCopyButton
                      text={selected.cmdline || selected.image_path || selected.name}
                      iconOnly
                    />
                  </div>
                  <pre className="selectable m-0 max-h-[82px] overflow-auto rounded-[8px] border border-[var(--line)] bg-[var(--bg-code)] p-2.5 font-mono text-[11px] leading-relaxed break-all whitespace-pre-wrap text-[var(--ink-2)]">
                    {selected.cmdline || selected.image_path || selected.name}
                  </pre>
                </div>

                {/* Signature Status */}
                <div>
                  {selected.signature_status === 'signed_trusted' ? (
                    <span className="qc-badge qc-badge-ok">
                      <CheckCircle2 className="h-3 w-3" />
                      {isZh ? '开发者签名 · 已验证' : 'Signed & Verified'}
                    </span>
                  ) : selected.is_protected ? (
                    <span className="qc-badge qc-badge-neutral">
                      <Shield className="h-3 w-3" />
                      {isZh ? '系统核心保护' : 'OS Protected'}
                    </span>
                  ) : (
                    <span className="qc-badge qc-badge-warn">
                      <ShieldAlert className="h-3 w-3" />
                      {isZh ? '未签名 / 本地脚本' : 'Unsigned / Local'}
                    </span>
                  )}
                </div>

                {/* Dual Micro-Bar Telemetry */}
                <div className="qc-inset grid grid-cols-2 divide-x divide-[var(--line)] p-3">
                  <div className="pr-3">
                    <div className="mb-2 flex items-center justify-between text-[10.5px] text-[var(--ink-3)]">
                      <span>CPU</span>
                      <span className="tabular-nums font-mono text-[var(--ink-1)]">
                        {selected.cpu_percent.toFixed(1)}%
                      </span>
                    </div>
                    <MicroBarSpark data={cpuSpark} />
                  </div>
                  <div className="pl-3">
                    <div className="mb-2 flex items-center justify-between text-[10.5px] text-[var(--ink-3)]">
                      <span>RAM</span>
                      <span className="tabular-nums font-mono text-[var(--accent-bright)]">
                        {formatBytes(selected.private_working_set_bytes)}
                      </span>
                    </div>
                    <MicroBarSpark data={ramSpark} tone="accent" />
                  </div>
                </div>
              </div>

              <div className="grid grid-cols-2 gap-2 pt-1">
                <ActionButton
                  variant="subtle"
                  size="md"
                  icon={<Plus className="h-3.5 w-3.5" />}
                  onClick={() => void handleAddWhitelist(selected)}
                >
                  {isZh ? '加入白名单' : 'Whitelist'}
                </ActionButton>
                <ActionButton
                  variant="accent"
                  size="md"
                  disabled={selected.is_protected}
                  icon={selected.is_suspended ? <Sun className="h-3.5 w-3.5" /> : <Snowflake className="h-3.5 w-3.5" />}
                  onClick={() =>
                    void (selected.is_suspended ? thawProcess(selected) : freezeProcess(selected))
                  }
                >
                  {selected.is_suspended
                    ? isZh
                      ? '解冻唤醒'
                      : 'Thaw'
                    : isZh
                      ? '冰冻挂起'
                      : 'Freeze'}
                </ActionButton>
              </div>
            </>
          ) : (
            <div className="flex h-full items-center justify-center text-[12px] text-[var(--ink-3)]">
              {isZh ? '点击左侧任意进程查看血缘详情' : 'Select a process to inspect'}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
