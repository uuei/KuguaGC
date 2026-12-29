import { CopyButton, LiquidGlassCard } from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { formatBytes } from '../lib/bridge';
import type { ShadowProcessFinding, UiTheme, UueiPulseConfig } from '../types/api';

export function ShadowRadarPage({
  config,
  shadows,
  theme,
  onReap,
  onAddWhitelist,
  onCopied,
}: {
  config: UueiPulseConfig;
  shadows: ShadowProcessFinding[];
  theme: UiTheme;
  onReap: (targets: ShadowProcessFinding[]) => Promise<void>;
  onAddWhitelist: (procName: string) => Promise<void>;
  onCopied: () => void;
}) {
  const lang = config.language;
  const totalRam = shadows.reduce((s, x) => s + x.private_ram_bytes, 0);
  const totalVram = shadows.reduce((s, x) => s + x.vram_bytes, 0);
  const reapable = shadows.filter((s) => s.grace_remaining_secs === 0);

  return (
    <div className="space-y-4">
      {/* Top Radar Hero */}
      <LiquidGlassCard beam className="p-5 flex flex-col md:flex-row items-center gap-6">
        <div className="relative z-10 w-[124px] h-[124px] shrink-0">
          <svg viewBox="0 0 128 128" className="w-full h-full">
            <defs>
              <linearGradient id="radarSweepGrad" x1="0" y1="0" x2="1" y2="1">
                <stop offset="0%" stopColor="#38BDF8" stopOpacity="0.55" />
                <stop offset="100%" stopColor="#38BDF8" stopOpacity="0" />
              </linearGradient>
            </defs>
            <circle cx="64" cy="64" r="56" fill="rgba(14,165,233,0.08)" stroke="rgba(56,189,248,0.35)" />
            <circle cx="64" cy="64" r="36" fill="none" stroke="rgba(56,189,248,0.22)" />
            <circle cx="64" cy="64" r="16" fill="none" stroke="rgba(56,189,248,0.22)" />
            <path className="radar-sweep" d="M64,64 L64,8 A56,56 0 0,1 112,92 Z" fill="url(#radarSweepGrad)" />
            {shadows.slice(0, 6).map((sh, i) => {
              const pts = [
                [42, 38],
                [88, 78],
                [48, 86],
                [82, 40],
                [36, 66],
                [76, 92],
              ];
              const [cx, cy] = pts[i % pts.length];
              return (
                <circle
                  key={sh.identity.pid}
                  cx={cx}
                  cy={cy}
                  r="5"
                  fill="#F59E0B"
                  style={{ filter: 'drop-shadow(0 0 8px #F59E0B)' }}
                />
              );
            })}
          </svg>
        </div>

        <div className="relative z-10 flex-1 space-y-2.5">
          <div className="text-xs font-semibold" style={{ color: 'var(--accent-amber)' }}>
            {lang === 'zh_cn'
              ? `四维评分 ≥ ${config.governor.shadow_min_score_to_flag} 自动告警 · 默认绝不偷偷误杀（含宽限期防误杀保护）`
              : `4-Dim Score ≥ ${config.governor.shadow_min_score_to_flag} alerts · Never auto-killed silently`}
          </div>
          <div className="text-2xl font-bold font-mono t1">
            {shadows.length === 0
              ? lang === 'zh_cn'
                ? '当前无孤儿 AI / MCP 影子进程'
                : 'No Orphaned AI / MCP Shadow Processes'
              : lang === 'zh_cn'
                ? `检测到 ${shadows.length} 个孤儿进程 · ${formatBytes(totalRam)} 内存${
                    totalVram > 0 ? ` · ${formatBytes(totalVram)} 显存` : ''
                  }`
                : `${shadows.length} orphaned process(es) · ${formatBytes(totalRam)} RAM`}
          </div>
          <div className="text-xs t2 leading-relaxed">
            {lang === 'zh_cn'
              ? '判断原理：基于 Windows ETW 与 100ns 精度 CreationTime 校验亲父进程是否已退出（防 PID 回收复用误认新爹），再叠加 AI/MCP 命令行特征、无窗口空转/闲置时长、内存显存占比进行四维透明打分。'
              : 'Detection engine: verifies exited parent via ETW + 100ns CreationTime (immune to Windows PID reuse), combined with AI/MCP cmdline signatures, headless spin/idle anomalies, and RAM/VRAM footprint.'}
          </div>
          {reapable.length > 0 && (
            <button
              type="button"
              onClick={(e) => {
                fireClickSpark(e.clientX, e.clientY, theme);
                void onReap(reapable);
              }}
              className="mt-1 px-4 py-2 rounded-xl bg-amber-500/20 hover:bg-amber-500/32 border border-amber-500/45 text-xs font-semibold transition cursor-pointer"
              style={{ color: 'var(--accent-amber)' }}
            >
              {lang === 'zh_cn'
                ? `安全收割全部已过宽限期的孤儿 (${reapable.length})`
                : `Gracefully Reap Eligible Orphans (${reapable.length})`}
            </button>
          )}
        </div>
      </LiquidGlassCard>

      {/* Transparent 4-Dim Scored Finding Cards */}
      <div className="grid grid-cols-1 lg:grid-cols-3 gap-4">
        {shadows.length === 0 ? (
          <LiquidGlassCard className="lg:col-span-3 p-10 text-center t2 text-sm">
            {lang === 'zh_cn'
              ? '系统非常干净：未检测到遗留的 MCP stdio 服务、无头 Playwright 浏览器或孤儿 AI 编程代理进程。'
              : 'All clean: no orphaned MCP servers, headless browsers, or stray AI agent children detected.'}
          </LiquidGlassCard>
        ) : (
          shadows.map((sh) => (
            <LiquidGlassCard key={`${sh.identity.pid}-${sh.identity.creation_time_100ns}`} className="p-4 flex flex-col justify-between gap-3">
              <div className="relative z-10 space-y-2.5">
                <div className="flex items-center gap-3">
                  <div className="w-11 h-11 rounded-full bg-amber-500/15 border-2 border-amber-500/65 flex flex-col items-center justify-center leading-none shrink-0">
                    <span className="text-sm font-bold font-mono" style={{ color: 'var(--accent-amber)' }}>
                      {sh.score}
                    </span>
                    <span className="text-[9px] t3">/100</span>
                  </div>
                  <div className="min-w-0">
                    <div className="text-sm font-bold t1 truncate">{sh.process_name}</div>
                    <div className="text-[11px] t3 font-mono truncate">
                      PID {sh.identity.pid} · {formatBytes(sh.private_ram_bytes)}
                    </div>
                  </div>
                </div>

                {/* Transparent 4-Dim Real Score Breakdown! */}
                <div className="grid grid-cols-2 gap-1.5 text-[11px]">
                  <div className="glass-sub px-2 py-1 rounded-lg flex justify-between">
                    <span className="t3">{lang === 'zh_cn' ? '① 孤儿血缘' : '① Orphan'}</span>
                    <span className="font-mono font-bold" style={{ color: 'var(--accent-amber)' }}>
                      +{sh.score_orphan}
                    </span>
                  </div>
                  <div className="glass-sub px-2 py-1 rounded-lg flex justify-between">
                    <span className="t3">{lang === 'zh_cn' ? '② AI/MCP特征' : '② AI Sig'}</span>
                    <span className="font-mono font-bold" style={{ color: 'var(--accent-blue)' }}>
                      +{sh.score_signature}
                    </span>
                  </div>
                  <div className="glass-sub px-2 py-1 rounded-lg flex justify-between">
                    <span className="t3">{lang === 'zh_cn' ? '③ 无窗异常' : '③ Behavior'}</span>
                    <span className="font-mono font-bold t1">+{sh.score_behavior}</span>
                  </div>
                  <div className="glass-sub px-2 py-1 rounded-lg flex justify-between">
                    <span className="t3">{lang === 'zh_cn' ? '④ 内存显存' : '④ Resource'}</span>
                    <span className="font-mono font-bold" style={{ color: 'var(--accent-violet)' }}>
                      +{sh.score_resource}
                    </span>
                  </div>
                </div>

                <div className="text-[11px] t2 leading-relaxed">
                  {lang === 'zh_cn' ? sh.reason_zh : sh.reason_en}
                </div>

                {sh.cmdline && (
                  <div className="code-box p-2.5 rounded-xl flex items-start justify-between gap-2">
                    <div className="text-[11px] font-mono break-all line-clamp-2 selectable">{sh.cmdline}</div>
                    <CopyButton text={sh.cmdline} lang={lang} onCopied={onCopied} />
                  </div>
                )}
              </div>

              <div className="relative z-10 flex gap-2 pt-1">
                <button
                  type="button"
                  onClick={() => void onAddWhitelist(sh.process_name)}
                  className="btn-glass flex-1 h-9 rounded-xl text-xs font-medium"
                >
                  {lang === 'zh_cn' ? '加入白名单' : 'Whitelist'}
                </button>
                <button
                  type="button"
                  disabled={sh.grace_remaining_secs > 0}
                  onClick={(e) => {
                    fireClickSpark(e.clientX, e.clientY, theme);
                    void onReap([sh]);
                  }}
                  className="flex-1 h-9 rounded-xl bg-amber-500/20 hover:bg-amber-500/32 disabled:opacity-50 border border-amber-500/45 text-xs font-semibold transition cursor-pointer"
                  style={{ color: 'var(--accent-amber)' }}
                >
                  {sh.grace_remaining_secs > 0
                    ? `${lang === 'zh_cn' ? '宽限' : 'Grace'} ${sh.grace_remaining_secs}s`
                    : lang === 'zh_cn'
                      ? '优雅安全结束'
                      : 'Graceful End'}
                </button>
              </div>
            </LiquidGlassCard>
          ))
        )}
      </div>
    </div>
  );
}
