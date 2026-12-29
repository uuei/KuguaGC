import { useMemo, useState } from 'react';
import NumberFlow from '@number-flow/react';
import { RefreshCw, RotateCcw, ShieldCheck } from 'lucide-react';
import { CopyButton, LiquidGlassCard, SegmentedControl } from '../components/MotionPrimitives';
import { formatBytes } from '../lib/bridge';
import type { AuditRecord, UueiPulseConfig } from '../types/api';

type AuditFilter = 'all' | 'cleanup' | 'memory' | 'process' | 'blocked';

const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

function classifyAudit(rec: AuditRecord): Exclude<AuditFilter, 'all'> {
  if (!rec.success) return 'blocked';
  const a = rec.action.toLowerCase();
  if (a.includes('mem') || a.includes('trim')) return 'memory';
  if (a.includes('clean') || a.includes('recycle') || a.includes('delete') || a.includes('vacuum') || a.includes('storage')) {
    return 'cleanup';
  }
  return 'process';
}

export function AuditPage({
  config,
  auditLogs,
  onRefresh,
  onCopied,
}: {
  config: UueiPulseConfig;
  auditLogs: AuditRecord[];
  onRefresh: () => Promise<void>;
  onCopied: () => void;
}) {
  const lang = config.language;
  const [filter, setFilter] = useState<AuditFilter>('all');
  const [query, setQuery] = useState('');

  const stats = useMemo(() => {
    let reclaimed = 0;
    let blocked = 0;
    let restorable = 0;
    for (const r of auditLogs) {
      if (!r.dry_run && r.success) reclaimed += r.bytes_reclaimed;
      if (!r.success || r.dry_run) blocked += 1;
      if (r.restore_hint) restorable += 1;
    }
    return { reclaimed, total: auditLogs.length, blocked, restorable };
  }, [auditLogs]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return auditLogs.filter((r) => {
      if (filter !== 'all' && classifyAudit(r) !== filter) return false;
      if (
        q &&
        !r.action.toLowerCase().includes(q) &&
        !r.target.toLowerCase().includes(q) &&
        !(r.rule_id || '').toLowerCase().includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [auditLogs, filter, query]);

  const useGib = stats.reclaimed >= GIB;
  const reclaimedVal = Number((stats.reclaimed / (useGib ? GIB : MIB)).toFixed(useGib ? 2 : 1));

  return (
    <div className="space-y-4">
      {/* Row 1: 4 Audit KPI Cards */}
      <div className="grid grid-cols-2 lg:grid-cols-4 gap-3.5">
        <LiquidGlassCard className="px-4 py-3.5">
          <div className="relative z-10 text-xs t3">
            {lang === 'zh_cn' ? '累计真实释放空间' : 'Total Reclaimed'}
          </div>
          <div
            className="relative z-10 text-xl font-bold font-mono mt-0.5 flex items-baseline gap-1"
            style={{ color: 'var(--accent-emerald)' }}
          >
            <NumberFlow value={reclaimedVal} format={{ minimumFractionDigits: 1, maximumFractionDigits: 2 }} />
            <span className="text-xs">{useGib ? 'GiB' : 'MiB'}</span>
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="px-4 py-3.5">
          <div className="relative z-10 text-xs t3">{lang === 'zh_cn' ? '审计事件总数' : 'Total Events'}</div>
          <div className="relative z-10 text-xl font-bold font-mono mt-0.5 t1">
            <NumberFlow value={stats.total} />
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="px-4 py-3.5">
          <div className="relative z-10 text-xs t3">
            {lang === 'zh_cn' ? '预演 / 安全拦阻' : 'Dry-Runs / Blocked'}
          </div>
          <div
            className="relative z-10 text-xl font-bold font-mono mt-0.5"
            style={{ color: 'var(--accent-amber)' }}
          >
            <NumberFlow value={stats.blocked} />
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="px-4 py-3.5">
          <div className="relative z-10 text-xs t3">
            {lang === 'zh_cn' ? '回收站可还原项' : 'Restorable Items'}
          </div>
          <div
            className="relative z-10 text-xl font-bold font-mono mt-0.5"
            style={{ color: 'var(--accent-blue)' }}
          >
            <NumberFlow value={stats.restorable} />
          </div>
        </LiquidGlassCard>
      </div>

      {/* Filter Bar */}
      <LiquidGlassCard className="p-3 flex flex-wrap items-center justify-between gap-3">
        <div className="relative z-10 flex flex-wrap items-center gap-2.5">
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={lang === 'zh_cn' ? '筛选操作、路径或规则 ID…' : 'Filter action, path or rule…'}
            className="glass-input h-8 w-56 px-3 rounded-xl text-xs"
          />
          <SegmentedControl<AuditFilter>
            id="audit-filter-seg"
            value={filter}
            onChange={setFilter}
            options={[
              { value: 'all', label: lang === 'zh_cn' ? '全部' : 'All' },
              { value: 'cleanup', label: lang === 'zh_cn' ? '空间清理' : 'Cleanup' },
              { value: 'memory', label: lang === 'zh_cn' ? '内存释放' : 'Memory' },
              { value: 'process', label: lang === 'zh_cn' ? '进程 / 影子' : 'Process' },
              { value: 'blocked', label: lang === 'zh_cn' ? '安全拦截' : 'Blocked' },
            ]}
          />
        </div>
        <button
          type="button"
          onClick={() => void onRefresh()}
          className="relative z-10 btn-glass h-8 px-3 rounded-xl text-xs font-medium flex items-center gap-1.5"
        >
          <RefreshCw size={12} />
          <span>{lang === 'zh_cn' ? '刷新日志' : 'Refresh'}</span>
        </button>
      </LiquidGlassCard>

      {/* Glowing Vertical Timeline Rail (Dots rendered outside .liquid-glass overflow:hidden so they never clip!) */}
      {filtered.length === 0 ? (
        <LiquidGlassCard className="p-10 text-center space-y-2">
          <ShieldCheck size={24} className="mx-auto" style={{ color: 'var(--accent-emerald)' }} />
          <div className="text-sm font-semibold t1">
            {lang === 'zh_cn' ? '暂无匹配的操作审计记录' : 'No matching audit entries'}
          </div>
          <div className="text-xs t3">
            {lang === 'zh_cn'
              ? '所有内存释放、进程治理与空间清理动作都会以 JSONL 原子日志持久化，确保每一步可追溯、可还原。'
              : 'Every trim, governance action, and cleanup is logged atomically in JSONL with full restore hints.'}
          </div>
        </LiquidGlassCard>
      ) : (
        <div className="relative pl-7 space-y-3">
          <div
            className="absolute left-[11px] top-3 bottom-3 w-[2px] rounded-full"
            style={{
              background:
                'linear-gradient(180deg, rgba(56,189,248,0.85) 0%, rgba(99,102,241,0.55) 55%, rgba(16,185,129,0.25) 100%)',
            }}
          />
          {filtered.map((rec, idx) => {
            const dotColor = !rec.success
              ? '#F43F5E'
              : rec.dry_run
                ? '#F59E0B'
                : '#10B981';
            return (
              <div key={`${rec.timestamp}-${rec.plan_id}-${idx}`} className="relative">
                <span
                  className="absolute -left-[23px] top-4 w-3.5 h-3.5 rounded-full border-2"
                  style={{
                    background: dotColor,
                    borderColor: 'var(--timeline-ring)',
                    boxShadow: `0 0 12px ${dotColor}`,
                  }}
                />
                <LiquidGlassCard className="p-4 space-y-2">
                  <div className="relative z-10 flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-[13px] font-bold t1">{rec.action}</span>
                      <span
                        className="px-2 py-0.5 rounded-full text-[10px] font-semibold border"
                        style={{
                          color: dotColor,
                          borderColor: `${dotColor}55`,
                          background: `${dotColor}1A`,
                        }}
                      >
                        {!rec.success
                          ? lang === 'zh_cn'
                            ? '已拦截 / 失败'
                            : 'Blocked / Failed'
                          : rec.dry_run
                            ? lang === 'zh_cn'
                              ? '只读预演'
                              : 'Dry-Run'
                            : lang === 'zh_cn'
                              ? '执行成功'
                              : 'Succeeded'}
                      </span>
                      {rec.rule_id && (
                        <span className="text-[10px] font-mono glass-sub px-2 py-0.5 rounded-md t3">
                          {rec.rule_id}
                        </span>
                      )}
                    </div>
                    <div className="flex items-center gap-3 text-xs font-mono">
                      {rec.bytes_reclaimed > 0 && (
                        <span className="font-bold" style={{ color: 'var(--accent-emerald)' }}>
                          +{formatBytes(rec.bytes_reclaimed)}
                        </span>
                      )}
                      <span className="t3">{rec.timestamp.replace('T', ' ').slice(0, 19)}</span>
                    </div>
                  </div>

                  <div className="relative z-10 flex items-center justify-between gap-2 code-box px-3 py-1.5 rounded-xl">
                    <span className="text-[11px] font-mono truncate selectable">{rec.target}</span>
                    <CopyButton text={rec.target} lang={lang} onCopied={onCopied} />
                  </div>

                  {(rec.restore_hint || rec.error) && (
                    <div className="relative z-10 flex items-center gap-1.5 text-[11px]">
                      {rec.error ? (
                        <span style={{ color: 'var(--accent-rose)' }}>{rec.error}</span>
                      ) : (
                        <span className="flex items-center gap-1" style={{ color: 'var(--accent-blue)' }}>
                          <RotateCcw size={11} />
                          {rec.restore_hint}
                        </span>
                      )}
                    </div>
                  )}
                </LiquidGlassCard>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
