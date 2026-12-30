import {
  AlertTriangle,
  CheckCircle2,
  CornerDownRight,
  Cpu,
  Plus,
  Trash2,
  Zap,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { AnimatedCopyButton } from '../components/motion/AnimatedCopyButton';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { cn } from '../lib/cn';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { ShadowProcessFinding } from '../types/api';

const IDE_SOURCES = [
  { id: 'all', label: '全部', labelEn: 'All' },
  { id: 'cursor', label: 'Cursor', labelEn: 'Cursor' },
  { id: 'claude', label: 'Claude', labelEn: 'Claude' },
  { id: 'vscode', label: 'VS Code', labelEn: 'VS Code' },
  { id: 'antigravity', label: 'Antigravity', labelEn: 'Antigravity' },
  { id: 'windsurf', label: 'Windsurf', labelEn: 'Windsurf' },
];

export function ShadowRadarPage() {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const shadows = useKuguaStore((s) => s.shadows);
  const reapShadows = useKuguaStore((s) => s.reapShadows);
  const patchConfig = useKuguaStore((s) => s.patchConfig);

  const [sourceFilter, setSourceFilter] = useState('all');
  const [reapAllState, setReapAllState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [reapingPid, setReapingPid] = useState<number | null>(null);

  const isZh = config?.language !== 'en_us';

  const visibleShadows = useMemo(() => {
    if (sourceFilter === 'all') return shadows;
    return shadows.filter((sh) =>
      `${sh.orphan_parent_name ?? ''} ${sh.cmdline} ${sh.signature_id}`
        .toLowerCase()
        .includes(sourceFilter),
    );
  }, [shadows, sourceFilter]);

  const totalRam = visibleShadows.reduce((acc, s) => acc + s.private_ram_bytes, 0);
  const totalVram = visibleShadows.reduce((acc, s) => acc + s.vram_bytes, 0);

  const radarNodes = useMemo(
    () =>
      visibleShadows.slice(0, 6).map((sh, i) => {
        const angle = (i * 124 - 132) * (Math.PI / 180);
        const radius = 42 + (i % 3) * 18;
        return {
          pid: sh.identity.pid,
          x: 110 + Math.cos(angle) * radius,
          y: 110 + Math.sin(angle) * radius,
        };
      }),
    [visibleShadows],
  );

  const handleReapAll = async () => {
    if (visibleShadows.length === 0) return;
    setReapAllState('loading');
    const r = await reapShadows(visibleShadows);
    setReapAllState(r ? 'done' : 'idle');
    window.setTimeout(() => setReapAllState('idle'), 1500);
  };

  const handleWhitelist = async (finding: ShadowProcessFinding) => {
    const name = finding.process_name.toLowerCase();
    await patchConfig((c) => {
      if (c.whitelist.excluded_processes.some((x) => x.toLowerCase() === name)) return c;
      return {
        ...c,
        whitelist: {
          ...c.whitelist,
          excluded_processes: [...c.whitelist.excluded_processes, finding.process_name],
        },
      };
    });
  };

  return (
    <div className="space-y-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? 'AI / MCP 影子雷达' : 'AI / MCP Shadow Radar'}
          </h1>
          <p className="mt-0.5 text-[12px] text-[var(--ink-3)]">
            {isZh
              ? '四维 100 分透明判定：父 IDE 退出 + AI/MCP 特征 + 无可见窗口 + 资源占用（PID+创建时间双锁防误杀）'
              : '4-dimension transparent scoring: Exited parent + AI/MCP signature + headless + footprint'}
          </p>
        </div>

        <span className="qc-badge qc-badge-ok">
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
          {status?.etw_active
            ? isZh
              ? 'ETW 血缘监控运行中'
              : 'ETW Lineage Active'
            : isZh
              ? '血缘快照监控中'
              : 'Lineage Snapshot Active'}
        </span>
      </div>

      {/* Hero Radar Matrix + Harvest Summary */}
      <section className="qc-panel grid grid-cols-1 overflow-hidden lg:grid-cols-12">
        <div className="flex items-center justify-center border-b border-[var(--line)] bg-[var(--bg-code)] p-5 lg:col-span-5 lg:border-r lg:border-b-0">
          <svg viewBox="0 0 220 220" className="h-[212px] w-[212px] overflow-visible">
            <defs>
              <linearGradient id="qc-radar-sweep-grad" x1="0%" y1="0%" x2="100%" y2="100%">
                <stop offset="0%" stopColor="#8b7cff" stopOpacity="0.45" />
                <stop offset="100%" stopColor="#8b7cff" stopOpacity="0" />
              </linearGradient>
            </defs>

            {[30, 70, 110, 150, 190].map((pos) => (
              <g key={pos} opacity="0.45">
                <line x1={pos} y1="12" x2={pos} y2="208" stroke="var(--line)" strokeWidth="0.7" />
                <line x1="12" y1={pos} x2="208" y2={pos} stroke="var(--line)" strokeWidth="0.7" />
              </g>
            ))}

            {[32, 60, 88].map((r) => (
              <circle
                key={r}
                cx="110"
                cy="110"
                r={r}
                fill="none"
                stroke="var(--line-strong)"
                strokeWidth={r === 88 ? '1.1' : '0.8'}
              />
            ))}

            <g className="qc-radar-spin">
              <path d="M 110 110 L 110 22 A 88 88 0 0 1 186 66 Z" fill="url(#qc-radar-sweep-grad)" />
              <line x1="110" y1="110" x2="110" y2="22" stroke="#a698ff" strokeWidth="1.4" />
            </g>

            <circle cx="110" cy="110" r="2.5" fill="#a698ff" />

            {radarNodes.map((node) => (
              <g key={node.pid}>
                <circle cx={node.x} cy={node.y} r="9" fill="none" stroke="#f59e0b" strokeWidth="1.2" className="qc-pulse" />
                <circle cx={node.x} cy={node.y} r="3.5" fill="#f59e0b" />
                <text
                  x={node.x}
                  y={node.y + 16}
                  textAnchor="middle"
                  fill="var(--ink-2)"
                  fontSize="9.5"
                  className="font-mono"
                >
                  PID:{node.pid}
                </text>
              </g>
            ))}
          </svg>
        </div>

        <div className="flex flex-col justify-between gap-4 p-5 lg:col-span-7">
          <div className="space-y-3">
            <div className="flex items-center gap-2 text-[13px] font-medium">
              {visibleShadows.length > 0 ? (
                <>
                  <AlertTriangle className="h-4 w-4 text-[var(--warn)]" />
                  <span className="text-[var(--warn)]">
                    {isZh
                      ? `检测到 ${visibleShadows.length} 个孤儿 AI / MCP 残留进程`
                      : `${visibleShadows.length} orphan AI / MCP process(es) detected`}
                  </span>
                </>
              ) : (
                <>
                  <CheckCircle2 className="h-4 w-4 text-[var(--ok)]" />
                  <span className="text-[var(--ok)]">
                    {isZh ? '进程血缘树健康，无孤儿残留' : 'No orphan AI / MCP processes'}
                  </span>
                </>
              )}
            </div>

            <div className="tabular-nums flex flex-wrap items-baseline gap-2.5 font-mono">
              <span className="text-[30px] leading-none font-semibold text-[var(--ink-1)]">
                {formatBytes(totalRam)}
              </span>
              <span className="text-[12px] text-[var(--ink-3)]">{isZh ? '内存' : 'RAM'}</span>
              <span className="text-[var(--line-strong)]">/</span>
              <span className="text-[24px] leading-none font-semibold text-[var(--ink-1)]">
                {formatBytes(totalVram)}
              </span>
              <span className="text-[12px] text-[var(--ink-3)]">{isZh ? '显存' : 'VRAM'}</span>
            </div>

            <div className="flex flex-wrap gap-1.5 pt-1">
              {IDE_SOURCES.map((src) => {
                const active = sourceFilter === src.id;
                return (
                  <button
                    key={src.id}
                    type="button"
                    onClick={() => setSourceFilter(src.id)}
                    className={cn(
                      'cursor-pointer rounded-[6px] border px-2.5 py-1 text-[11.5px] font-medium transition-colors',
                      active
                        ? 'border-[var(--accent-border)] bg-[var(--accent-dim)] text-[var(--accent-bright)]'
                        : 'border-[var(--line)] bg-[var(--bg-elevated)] text-[var(--ink-2)] hover:text-[var(--ink-1)]',
                    )}
                  >
                    {isZh ? src.label : src.labelEn}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="flex items-center justify-end border-t border-[var(--line)] pt-3.5">
            <ActionButton
              variant="accent"
              size="md"
              disabled={visibleShadows.length === 0}
              state={reapAllState}
              icon={<Zap className="h-3.5 w-3.5" />}
              onClick={() => void handleReapAll()}
            >
              {isZh ? '全部安全收割' : 'Safely Reap All'}
            </ActionButton>
          </div>
        </div>
      </section>

      {/* Bottom Finding Cards */}
      {visibleShadows.length === 0 ? (
        <section className="qc-panel p-8 text-center">
          <CheckCircle2 className="mx-auto mb-2 h-6 w-6 text-[var(--ok)]" />
          <div className="text-[13.5px] font-semibold text-[var(--ink-1)]">
            {isZh ? '当前无无主 AI / MCP 进程' : 'Process Tree is Clean'}
          </div>
        </section>
      ) : (
        <div className="grid grid-cols-1 gap-3.5 md:grid-cols-2 xl:grid-cols-3">
          {visibleShadows.map((sh) => (
            <section key={sh.identity.pid} className="qc-panel flex flex-col justify-between gap-3.5 p-4">
              <div className="space-y-3">
                <div className="flex items-start justify-between gap-3">
                  <div className="min-w-0">
                    <div className="truncate text-[13.5px] font-semibold text-[var(--ink-1)]">
                      {sh.process_name}{' '}
                      <span className="tabular-nums font-mono text-[11px] text-[var(--ink-3)]">
                        #{sh.identity.pid}
                      </span>
                    </div>
                    <div className="mt-0.5 line-clamp-1 text-[11.5px] text-[var(--ink-3)]">
                      {isZh ? sh.reason_zh : sh.reason_en}
                    </div>
                  </div>
                  <span className="tabular-nums shrink-0 rounded-[6px] border border-[var(--warn-border)] bg-[var(--warn-dim)] px-2 py-0.5 font-mono text-[12px] font-semibold text-[var(--warn)]">
                    {sh.score}/100
                  </span>
                </div>

                <div className="space-y-1 text-[11.5px] text-[var(--ink-2)]">
                  <div className="flex items-center gap-1.5 truncate">
                    <CornerDownRight className="h-3.5 w-3.5 shrink-0 text-[var(--accent-bright)]" />
                    <span className="truncate">
                      {sh.orphan_parent_name || 'IDE'} ({isZh ? '已退出' : 'exited'}) →{' '}
                      <strong className="text-[var(--ink-1)]">{sh.process_name}</strong>
                    </span>
                  </div>
                  <div className="tabular-nums flex items-center gap-1.5 font-mono text-[11px] text-[var(--ink-3)]">
                    <Cpu className="h-3 w-3" />
                    <span>
                      {formatBytes(sh.private_ram_bytes)} RAM
                      {sh.vram_bytes > 0 ? ` · ${formatBytes(sh.vram_bytes)} VRAM` : ''}
                    </span>
                  </div>
                </div>

                {/* 4-Dim Transparent Breakdown */}
                <div className="flex flex-wrap gap-1.5 font-mono">
                  <span className="qc-badge qc-badge-warn">
                    {isZh ? `孤儿 +${sh.score_orphan}` : `Orphan +${sh.score_orphan}`}
                  </span>
                  <span className="qc-badge qc-badge-accent">
                    {isZh ? `特征 +${sh.score_signature}` : `Sig +${sh.score_signature}`}
                  </span>
                  <span className="qc-badge qc-badge-neutral">
                    {isZh ? `无窗 +${sh.score_behavior}` : `Headless +${sh.score_behavior}`}
                  </span>
                  <span className="qc-badge qc-badge-neutral">
                    {isZh ? `资源 +${sh.score_resource}` : `Res +${sh.score_resource}`}
                  </span>
                </div>

                <div className="relative rounded-[7px] border border-[var(--line)] bg-[var(--bg-code)] p-2.5 pr-9">
                  <div className="selectable line-clamp-2 font-mono text-[11px] text-[var(--ink-2)]">
                    {sh.cmdline || sh.identity.normalized_image_path}
                  </div>
                  <div className="absolute top-2 right-2">
                    <AnimatedCopyButton text={sh.cmdline || sh.process_name} iconOnly />
                  </div>
                </div>
              </div>

              <div className="flex items-center justify-end gap-2 border-t border-[var(--line)] pt-3">
                <ActionButton
                  variant="subtle"
                  size="xs"
                  icon={<Plus className="h-3 w-3" />}
                  onClick={() => void handleWhitelist(sh)}
                >
                  {isZh ? '加入白名单' : 'Whitelist'}
                </ActionButton>
                <ActionButton
                  variant="warn"
                  size="xs"
                  state={reapingPid === sh.identity.pid ? 'loading' : 'idle'}
                  icon={<Trash2 className="h-3 w-3" />}
                  onClick={async () => {
                    setReapingPid(sh.identity.pid);
                    await reapShadows([sh]);
                    setReapingPid(null);
                  }}
                >
                  {isZh ? '安全结束' : 'Safe Stop'}
                </ActionButton>
              </div>
            </section>
          ))}
        </div>
      )}
    </div>
  );
}
