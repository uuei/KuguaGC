import NumberFlow from '@number-flow/react';
import { Download, RefreshCw, Search } from 'lucide-react';
import { useMemo, useState } from 'react';
import { SegmentedTabs } from '../components/motion/SegmentedTabs';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { AuditRecord } from '../types/api';

type AuditFilter = 'all' | 'cleanup' | 'memory' | 'process' | 'blocked';

function classifyAudit(rec: AuditRecord): {
  kind: Exclude<AuditFilter, 'all'>;
  dot: string;
  badgeClass: string;
  labelZh: string;
  labelEn: string;
} {
  if (!rec.success) {
    return {
      kind: 'blocked',
      dot: 'var(--danger)',
      badgeClass: 'qc-badge-danger',
      labelZh: '安全拦截',
      labelEn: 'Blocked',
    };
  }
  const act = `${rec.action} ${rec.rule_id ?? ''}`.toLowerCase();
  if (act.includes('trim') || act.includes('memory') || act.includes('standby')) {
    return {
      kind: 'memory',
      dot: 'var(--accent)',
      badgeClass: 'qc-badge-accent',
      labelZh: '内存优化',
      labelEn: 'Memory',
    };
  }
  if (act.includes('shadow') || act.includes('freeze') || act.includes('thaw') || act.includes('eco') || act.includes('restore')) {
    return {
      kind: 'process',
      dot: 'var(--warn)',
      badgeClass: 'qc-badge-warn',
      labelZh: '进程治理',
      labelEn: 'Process',
    };
  }
  return {
    kind: 'cleanup',
    dot: 'var(--ok)',
    badgeClass: 'qc-badge-ok',
    labelZh: '安全操作',
    labelEn: 'Cleanup',
  };
}

export function AuditPage() {
  const config = useKuguaStore((s) => s.config);
  const auditLogs = useKuguaStore((s) => s.auditLogs);
  const refreshAuditLogs = useKuguaStore((s) => s.refreshAuditLogs);
  const showToast = useKuguaStore((s) => s.showToast);

  const [filter, setFilter] = useState<AuditFilter>('all');
  const [query, setQuery] = useState('');
  const [refreshing, setRefreshing] = useState<'idle' | 'loading' | 'done'>('idle');

  const isZh = config?.language !== 'en_us';

  const stats = useMemo(() => {
    let reclaimed = 0;
    let succeeded = 0;
    let blocked = 0;
    let restorable = 0;
    for (const r of auditLogs) {
      if (r.success) {
        succeeded += 1;
        reclaimed += r.bytes_reclaimed;
      } else {
        blocked += 1;
      }
      if (r.restore_hint) restorable += 1;
    }
    return { reclaimed, succeeded, blocked, restorable };
  }, [auditLogs]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return auditLogs.filter((rec) => {
      const meta = classifyAudit(rec);
      if (filter !== 'all' && meta.kind !== filter) return false;
      if (q && !`${rec.action} ${rec.target} ${rec.rule_id ?? ''} ${rec.error ?? ''}`.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [auditLogs, filter, query]);

  const handleExportJsonl = () => {
    const jsonl = auditLogs.map((r) => JSON.stringify(r)).join('\n');
    const blob = new Blob([jsonl], { type: 'application/x-ndjson;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `kuguagc-audit-${new Date().toISOString().slice(0, 10)}.jsonl`;
    a.click();
    URL.revokeObjectURL(url);
    showToast(isZh ? '已导出安全审计 JSONL' : 'Exported audit JSONL', 'success');
  };

  return (
    <div className="space-y-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? '安全操作审计日志' : 'Security Audit Journal'}
          </h1>
          <p className="mt-0.5 font-mono text-[11.5px] text-[var(--ink-3)]">
            {auditLogs.length} {isZh ? '条不可篡改原子审计记录' : 'atomic JSONL audit entries'}
          </p>
        </div>

        <div className="flex items-center gap-2">
          <ActionButton
            variant="subtle"
            size="sm"
            state={refreshing}
            icon={<RefreshCw className="h-3.5 w-3.5" />}
            onClick={async () => {
              setRefreshing('loading');
              await refreshAuditLogs();
              setRefreshing('done');
              window.setTimeout(() => setRefreshing('idle'), 1000);
            }}
          >
            {isZh ? '刷新记录' : 'Refresh'}
          </ActionButton>
          <ActionButton variant="subtle" size="sm" icon={<Download className="h-3.5 w-3.5" />} onClick={handleExportJsonl}>
            {isZh ? '导出 JSONL' : 'Export JSONL'}
          </ActionButton>
        </div>
      </div>

      {/* Unified 4-Col Hairline KPI Strip */}
      <section className="qc-panel grid grid-cols-2 divide-y divide-[var(--line)] overflow-hidden lg:grid-cols-4 lg:divide-x lg:divide-y-0">
        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? '累计释放空间' : 'Total Reclaimed'}</div>
          <div className="tabular-nums mt-1.5 font-mono text-[22px] leading-none font-semibold text-[var(--ok)]">
            {formatBytes(stats.reclaimed)}
          </div>
        </div>
        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? '安全执行操作' : 'Safe Operations'}</div>
          <div className="tabular-nums mt-1.5 text-[22px] leading-none font-semibold text-[var(--ink-1)]">
            <NumberFlow value={stats.succeeded} />
          </div>
        </div>
        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? '安全熔断拦截' : 'Safety Blocked'}</div>
          <div className="tabular-nums mt-1.5 text-[22px] leading-none font-semibold text-[var(--danger)]">
            <NumberFlow value={stats.blocked} />
          </div>
        </div>
        <div className="p-3.5">
          <div className="text-[11px] text-[var(--ink-3)]">{isZh ? '回收站可还原' : 'Restorable'}</div>
          <div className="tabular-nums mt-1.5 text-[22px] leading-none font-semibold text-[var(--accent-bright)]">
            <NumberFlow value={stats.restorable} />
          </div>
        </div>
      </section>

      {/* Filter + Search */}
      <section className="qc-panel flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5">
        <SegmentedTabs<AuditFilter>
          id="audit-filter-qc"
          size="sm"
          value={filter}
          onChange={setFilter}
          options={[
            { value: 'all', label: isZh ? '全部' : 'All' },
            { value: 'cleanup', label: isZh ? '空间清理' : 'Cleanup' },
            { value: 'memory', label: isZh ? '内存优化' : 'Memory' },
            { value: 'process', label: isZh ? '进程治理' : 'Process' },
            { value: 'blocked', label: isZh ? '安全拦截' : 'Blocked' },
          ]}
        />
        <div className="relative min-w-[200px] flex-1 max-w-xs">
          <Search className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-[var(--ink-muted)]" />
          <input
            id="audit-search"
            name="auditSearch"
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={isZh ? '搜索目标路径或规则 ID...' : 'Search path or rule ID...'}
            className="qc-input h-8 pr-3 pl-8"
          />
        </div>
      </section>

      {/* Architectural Hairline Audit Log Table */}
      <section className="qc-panel divide-y divide-[var(--line-subtle)] overflow-hidden">
        {filtered.length === 0 ? (
          <div className="py-10 text-center text-[12px] text-[var(--ink-3)]">
            {isZh ? '暂无匹配的审计日志记录' : 'No matching audit entries'}
          </div>
        ) : (
          filtered.slice(0, 60).map((rec, idx) => {
            const meta = classifyAudit(rec);
            const timeLabel = rec.timestamp.length >= 19 ? rec.timestamp.slice(11, 19) : rec.timestamp;
            return (
              <div
                key={`${rec.timestamp}-${idx}`}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3 transition-colors hover:bg-[var(--bg-hover)]"
              >
                <div className="flex min-w-0 flex-1 items-center gap-3">
                  <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: meta.dot }} />
                  <span className="tabular-nums shrink-0 font-mono text-[11.5px] text-[var(--ink-3)]">
                    {timeLabel}
                  </span>
                  <span className={cn('qc-badge shrink-0', meta.badgeClass)}>
                    {isZh ? meta.labelZh : meta.labelEn}
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[12.5px] font-medium text-[var(--ink-1)]">
                      {rec.action}
                      {rec.target ? (
                        <span className="ml-2 font-mono text-[11.5px] font-normal text-[var(--ink-3)]">
                          {rec.target}
                        </span>
                      ) : null}
                    </div>
                    {(rec.restore_hint || rec.error) && (
                      <div className="truncate text-[11px] text-[var(--ink-3)]">
                        {rec.error || rec.restore_hint}
                      </div>
                    )}
                  </div>
                </div>

                <div className="shrink-0">
                  {!rec.success ? (
                    <span className="qc-badge qc-badge-danger">{isZh ? '已阻断' : 'Blocked'}</span>
                  ) : rec.bytes_reclaimed > 0 ? (
                    <span className="qc-badge qc-badge-ok tabular-nums font-mono">
                      +{formatBytes(rec.bytes_reclaimed)}
                    </span>
                  ) : (
                    <span className="qc-badge qc-badge-neutral">{isZh ? '已完成' : 'Done'}</span>
                  )}
                </div>
              </div>
            );
          })
        )}
      </section>
    </div>
  );
}
