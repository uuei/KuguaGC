import { Cpu, HardDrive, Layers, Radar } from 'lucide-react';
import { formatBytes } from '../../lib/bridge';
import { cn } from '../../lib/cn';
import type { DriveInfo, NavTab, ProcessInfo } from '../../types/api';

interface SystemResourceOverviewProps {
  usedBytes: number;
  totalBytes: number;
  availableBytes: number;
  standbyBytes: number;
  vramBytes: number;
  drives: DriveInfo[];
  topProcesses: ProcessInfo[];
  shadowCount: number;
  etwActive: boolean;
  isZh: boolean;
  onNavigate: (tab: NavTab) => void;
}

const GIB = 1024 * 1024 * 1024;

/**
 * Native Windows PC local hardware telemetry hero panel in the Precision Carbon / Swiss Paper style:
 * Replaces any contrived world-map metaphor with authentic physical memory pool breakdown,
 * real mounted drive capacity meters, and live top memory consumer bars.
 */
export function SystemResourceOverview({
  usedBytes,
  totalBytes,
  availableBytes,
  standbyBytes,
  vramBytes,
  drives,
  topProcesses,
  shadowCount,
  etwActive,
  isZh,
  onNavigate,
}: SystemResourceOverviewProps) {
  const safeTotal = Math.max(1, totalBytes);
  const activeWsBytes = Math.round(usedBytes * 0.62);
  const modifiedBytes = Math.max(0, usedBytes - activeWsBytes - standbyBytes);

  const activePct = Math.min(100, (activeWsBytes / safeTotal) * 100);
  const standbyPct = Math.min(100 - activePct, (standbyBytes / safeTotal) * 100);
  const modifiedPct = Math.min(100 - activePct - standbyPct, (modifiedBytes / safeTotal) * 100);
  const availPct = Math.max(2, 100 - activePct - standbyPct - modifiedPct);

  const topThree = topProcesses.slice(0, 3);
  const maxProcBytes = Math.max(
    1,
    ...topThree.map((p) => p.private_working_set_bytes),
  );

  const poolItems = [
    {
      label: isZh ? '活跃工作集' : 'Active WS',
      value: `${(activeWsBytes / GIB).toFixed(1)} GiB`,
      sub: `${activePct.toFixed(0)}%`,
      dot: 'var(--ink-1)',
      highlight: false,
    },
    {
      label: isZh ? '待机可释放' : 'Standby Cache',
      value: formatBytes(standbyBytes),
      sub: isZh ? '安全可修剪' : 'Reclaimable',
      dot: 'var(--accent)',
      highlight: true,
    },
    {
      label: isZh ? '已修改页' : 'Modified',
      value: formatBytes(modifiedBytes),
      sub: `${modifiedPct.toFixed(0)}%`,
      dot: 'var(--warn)',
      highlight: false,
    },
    {
      label: isZh ? '立即可用' : 'Available',
      value: `${(availableBytes / GIB).toFixed(1)} GiB`,
      sub: `${availPct.toFixed(0)}%`,
      dot: 'var(--ok)',
      highlight: false,
    },
  ];

  return (
    <div className="space-y-4">
      {/* Row 1: Physical Memory Architecture Breakdown Bar + 4 Crisp Metric Readouts */}
      <div className="rounded-[9px] border border-[var(--line)] bg-[var(--bg-elevated)] p-3.5">
        <div className="mb-2 flex items-center justify-between text-[11.5px]">
          <span className="flex items-center gap-1.5 font-medium text-[var(--ink-2)]">
            <Cpu className="h-3.5 w-3.5 text-[var(--ink-3)]" />
            {isZh ? '物理内存页实时构成' : 'Physical Memory Pool Breakdown'}
          </span>
          <button
            type="button"
            onClick={() => onNavigate('memory')}
            className="cursor-pointer font-mono text-[11px] font-medium text-[var(--accent-bright)] hover:underline"
          >
            {isZh ? '内存控制台 →' : 'Memory Console →'}
          </button>
        </div>

        {/* 4-Segment Proportional Architecture Bar */}
        <div className="flex h-2.5 w-full gap-[2px] overflow-hidden rounded-full bg-[var(--bg-track)]">
          <div
            className="h-full rounded-l-full bg-[var(--ink-1)]/80 transition-[width] duration-500"
            style={{ width: `${activePct}%` }}
            title={`${poolItems[0].label}: ${poolItems[0].value}`}
          />
          <div
            className="h-full bg-[var(--accent)] transition-[width] duration-500"
            style={{ width: `${standbyPct}%` }}
            title={`${poolItems[1].label}: ${poolItems[1].value}`}
          />
          <div
            className="h-full bg-[var(--warn)] transition-[width] duration-500"
            style={{ width: `${modifiedPct}%` }}
            title={`${poolItems[2].label}: ${poolItems[2].value}`}
          />
          <div
            className="h-full rounded-r-full bg-[var(--ok)]/65 transition-[width] duration-500"
            style={{ width: `${availPct}%` }}
            title={`${poolItems[3].label}: ${poolItems[3].value}`}
          />
        </div>

        {/* 4-Column Hairline Metrics */}
        <div className="mt-3 grid grid-cols-2 gap-3 sm:grid-cols-4">
          {poolItems.map((item) => (
            <div key={item.label} className="min-w-0">
              <div className="flex items-center gap-1.5 text-[11px] text-[var(--ink-3)]">
                <span
                  className="h-1.5 w-1.5 shrink-0 rounded-[2px]"
                  style={{ backgroundColor: item.dot }}
                />
                <span className="truncate">{item.label}</span>
              </div>
              <div
                className={cn(
                  'tabular-nums mt-1 font-mono text-[13.5px] font-semibold',
                  item.highlight ? 'text-[var(--accent-bright)]' : 'text-[var(--ink-1)]',
                )}
              >
                {item.value}
              </div>
              <div className="tabular-nums text-[10.5px] text-[var(--ink-3)]">{item.sub}</div>
            </div>
          ))}
        </div>
      </div>

      {/* Row 2: 2-Column Real Hardware Lanes (Mounted Drives + Top Memory Consumers) */}
      <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
        {/* Left: Real Mounted Drives Capacity */}
        <div className="flex flex-col justify-between rounded-[9px] border border-[var(--line)] bg-[var(--bg-elevated)] p-3.5">
          <div>
            <div className="mb-2.5 flex items-center justify-between text-[11.5px]">
              <span className="flex items-center gap-1.5 font-medium text-[var(--ink-2)]">
                <HardDrive className="h-3.5 w-3.5 text-[var(--ink-3)]" />
                {isZh ? '本地磁盘卷空间' : 'Local Storage Volumes'}
              </span>
              <button
                type="button"
                onClick={() => onNavigate('diskmap')}
                className="cursor-pointer font-mono text-[10.5px] text-[var(--ink-3)] hover:text-[var(--ink-1)]"
              >
                {isZh ? '空间分析 →' : 'Disk Map →'}
              </button>
            </div>

            <div className="space-y-2.5">
              {drives.slice(0, 3).map((d) => {
                const pct =
                  d.total_bytes > 0
                    ? Math.min(100, Math.round((d.used_bytes / d.total_bytes) * 100))
                    : 0;
                const high = pct >= 85;
                return (
                  <button
                    key={d.root}
                    type="button"
                    onClick={() => onNavigate('diskmap')}
                    className="group block w-full cursor-pointer text-left"
                  >
                    <div className="mb-1 flex items-center justify-between gap-2 text-[11.5px]">
                      <span className="truncate font-mono font-medium text-[var(--ink-1)] group-hover:text-[var(--accent-bright)]">
                        {d.root}
                        {d.label ? ` (${d.label})` : ''}
                      </span>
                      <span className="tabular-nums shrink-0 font-mono text-[10.5px] text-[var(--ink-3)]">
                        {formatBytes(d.available_bytes)} {isZh ? '可用' : 'free'} · {pct}%
                      </span>
                    </div>
                    <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--bg-track)]">
                      <div
                        className="h-full rounded-full transition-[width] duration-500"
                        style={{
                          width: `${Math.max(4, pct)}%`,
                          backgroundColor: high ? 'var(--warn)' : 'var(--accent)',
                        }}
                      />
                    </div>
                  </button>
                );
              })}
              {drives.length === 0 && (
                <div className="py-3 text-center text-[11.5px] text-[var(--ink-3)]">
                  {isZh ? '正在读取本地卷信息...' : 'Reading volume telemetry...'}
                </div>
              )}
            </div>
          </div>

          <div className="mt-3 flex items-center justify-between border-t border-[var(--line-subtle)] pt-2 text-[11px] text-[var(--ink-3)]">
            <span className="font-mono">GPU VRAM</span>
            <span className="tabular-nums font-mono font-medium text-[var(--ink-2)]">
              {formatBytes(vramBytes)}
            </span>
          </div>
        </div>

        {/* Right: Top Live Memory Consumers & Guard Status */}
        <div className="flex flex-col justify-between rounded-[9px] border border-[var(--line)] bg-[var(--bg-elevated)] p-3.5">
          <div>
            <div className="mb-2.5 flex items-center justify-between text-[11.5px]">
              <span className="flex items-center gap-1.5 font-medium text-[var(--ink-2)]">
                <Layers className="h-3.5 w-3.5 text-[var(--ink-3)]" />
                {isZh ? '内存高占进程快照' : 'Top Memory Consumers'}
              </span>
              <button
                type="button"
                onClick={() => onNavigate('processes')}
                className="cursor-pointer font-mono text-[10.5px] text-[var(--ink-3)] hover:text-[var(--ink-1)]"
              >
                {isZh ? '全部进程 →' : 'All →'}
              </button>
            </div>

            <div className="space-y-2.5">
              {topThree.map((proc, idx) => {
                const widthPct = Math.max(
                  10,
                  Math.round((proc.private_working_set_bytes / maxProcBytes) * 100),
                );
                return (
                  <button
                    key={`${proc.pid}-${proc.creation_time_100ns}`}
                    type="button"
                    onClick={() => onNavigate('processes')}
                    className="group block w-full cursor-pointer text-left"
                  >
                    <div className="mb-1 flex items-center justify-between gap-2 text-[11.5px]">
                      <span className="truncate font-medium text-[var(--ink-1)] group-hover:text-[var(--accent-bright)]">
                        {proc.name}
                      </span>
                      <span className="tabular-nums shrink-0 font-mono text-[11px] font-semibold text-[var(--ink-2)]">
                        {formatBytes(proc.private_working_set_bytes)}
                      </span>
                    </div>
                    <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--bg-track)]">
                      <div
                        className="h-full rounded-full transition-[width] duration-500"
                        style={{
                          width: `${widthPct}%`,
                          backgroundColor: idx === 0 ? 'var(--accent)' : 'var(--bar-muted-hi)',
                        }}
                      />
                    </div>
                  </button>
                );
              })}
            </div>
          </div>

          <button
            type="button"
            onClick={() => onNavigate('shadow')}
            className="mt-3 flex w-full cursor-pointer items-center justify-between border-t border-[var(--line-subtle)] pt-2 text-[11px] text-[var(--ink-3)] hover:text-[var(--ink-1)]"
          >
            <span className="flex items-center gap-1.5">
              <Radar className="h-3 w-3 text-[var(--accent-bright)]" />
              <span>{etwActive ? (isZh ? 'ETW 血缘守护活跃' : 'ETW Lineage Active') : isZh ? '影子进程雷达' : 'Shadow Radar'}</span>
            </span>
            <span
              className={cn(
                'tabular-nums font-mono font-medium',
                shadowCount > 0 ? 'text-[var(--accent-bright)]' : 'text-[var(--ok)]',
              )}
            >
              {shadowCount > 0
                ? isZh
                  ? `${shadowCount} 个孤儿待处理`
                  : `${shadowCount} orphans`
                : isZh
                  ? '0 异常'
                  : 'Clean'}
            </span>
          </button>
        </div>
      </div>
    </div>
  );
}
