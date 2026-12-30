import { Minus, Plus } from 'lucide-react';
import { useMemo, useState } from 'react';
import { formatBytes } from '../../lib/bridge';
import { cn } from '../../lib/cn';
import type { NavTab, ProcessInfo } from '../../types/api';

interface TopologyMatrixMapProps {
  usedBytes: number;
  totalBytes: number;
  standbyBytes: number;
  vramBytes: number;
  topProcesses: ProcessInfo[];
  shadowCount: number;
  isZh: boolean;
  onNavigate: (tab: NavTab) => void;
}

/**
 * Generates an organic halftone dot-matrix silhouette (inspired by Quarra Labs Backfill Map)
 * representing hardware compute/memory/storage clusters on a matte obsidian canvas.
 */
function generateClusterDots(): Array<{ x: number; y: number; hi: boolean }> {
  const dots: Array<{ x: number; y: number; hi: boolean }> = [];
  const centers = [
    { cx: 118, cy: 108, rx: 92, ry: 68 }, // Left process cluster
    { cx: 282, cy: 146, rx: 105, ry: 72 }, // Central RAM pool hub
    { cx: 468, cy: 96, rx: 96, ry: 64 }, // Right cache/storage cluster
    { cx: 416, cy: 184, rx: 64, ry: 42 }, // Lower GPU/Recycle cluster
  ];

  for (let y = 14; y <= 238; y += 6) {
    for (let x = 14; x <= 586; x += 6) {
      let density = 0;
      for (const c of centers) {
        const dx = (x - c.cx) / c.rx;
        const dy = (y - c.cy) / c.ry;
        const d2 = dx * dx + dy * dy;
        if (d2 < 1.18) {
          density = Math.max(density, 1 - d2 / 1.18);
        }
      }
      const noise = Math.sin(x * 0.045) * Math.cos(y * 0.055) * 0.24 + Math.sin((x + y) * 0.025) * 0.16;
      if (density + noise > 0.22) {
        dots.push({ x, y, hi: density > 0.54 });
      }
    }
  }
  return dots;
}

/**
 * Quarra Labs "Backfill map" style high-precision halftone dot-matrix system topology:
 * matte obsidian dot field + branching electric-violet memory flow traces + crisp interactive node tags.
 */
export function TopologyMatrixMap({
  usedBytes,
  totalBytes,
  standbyBytes,
  vramBytes,
  topProcesses,
  shadowCount,
  isZh,
  onNavigate,
}: TopologyMatrixMapProps) {
  const [zoom, setZoom] = useState(1);
  const dots = useMemo(() => generateClusterDots(), []);

  const p0 = topProcesses[0];
  const p1 = topProcesses[1];
  const p2 = topProcesses[2];

  const usedGib = (usedBytes / (1024 ** 3)).toFixed(1);
  const totalGib = (totalBytes / (1024 ** 3)).toFixed(0);

  return (
    <div className="relative h-[232px] w-full overflow-hidden rounded-[8px] bg-[var(--bg-code)]">
      <svg
        viewBox="0 0 600 256"
        className="h-full w-full transition-transform duration-300"
        style={{ transform: `scale(${zoom})`, transformOrigin: '50% 50%' }}
      >
        <defs>
          <filter id="qc-trace-glow" x="-25%" y="-25%" width="150%" height="150%">
            <feGaussianBlur stdDeviation="2.4" result="b" />
            <feMerge>
              <feMergeNode in="b" />
              <feMergeNode in="SourceGraphic" />
            </feMerge>
          </filter>
          <linearGradient id="qc-trace-grad" x1="0%" y1="50%" x2="100%" y2="50%">
            <stop offset="0%" stopColor="#8b7cff" stopOpacity="0.48" />
            <stop offset="45%" stopColor="#e5e0ff" stopOpacity="0.98" />
            <stop offset="100%" stopColor="#8b7cff" stopOpacity="0.58" />
          </linearGradient>
        </defs>

        {/* Halftone Dot-Matrix Silhouette */}
        <g>
          {dots.map((d, i) => (
            <circle
              key={i}
              cx={d.x}
              cy={d.y}
              r={d.hi ? 1.35 : 1.05}
              fill="var(--dot-dim)"
              opacity={d.hi ? 1 : 0.68}
            />
          ))}
        </g>

        {/* Subtle Secondary Traffic Traces */}
        <g fill="none" stroke="var(--line-strong)" strokeWidth="1" opacity="0.65">
          <path d="M 96 116 C 148 118, 174 166, 232 162 C 296 158, 355 128, 466 84" />
          <path d="M 96 116 C 156 144, 198 184, 248 176 C 320 165, 386 164, 488 156" />
        </g>

        {/* Primary Electric-Violet Reclamation Flow Traces (Quarra Labs signature lightning paths) */}
        <g fill="none" filter="url(#qc-trace-glow)">
          <path
            d="M 92 114 Q 134 126, 158 144 T 222 158 T 292 128 T 376 106 T 456 96"
            stroke="url(#qc-trace-grad)"
            strokeWidth="2.1"
            strokeLinecap="round"
          />
          <path
            d="M 222 158 Q 272 150, 312 122 T 420 112 T 492 146"
            stroke="#9d8eff"
            strokeWidth="1.25"
            strokeLinecap="round"
            opacity="0.72"
          />
          <path
            d="M 158 144 Q 204 176, 258 170 T 346 130"
            stroke="#c9c0ff"
            strokeWidth="1"
            strokeLinecap="round"
            opacity="0.55"
          />
        </g>

        {/* Crisp Live Nodes on Trace Endpoints */}
        {[
          { x: 92, y: 114, r: 3.5, active: false },
          { x: 222, y: 158, r: 4.5, active: true },
          { x: 376, y: 106, r: 3.5, active: false },
          { x: 456, y: 96, r: 3, active: false },
          { x: 492, y: 146, r: 3, active: false },
        ].map((n, idx) => (
          <g key={idx}>
            {n.active && (
              <circle
                cx={n.x}
                cy={n.y}
                r="8.5"
                fill="none"
                stroke="#8b7cff"
                strokeWidth="1.2"
                opacity="0.55"
              />
            )}
            <circle
              cx={n.x}
              cy={n.y}
              r={n.r}
              fill={n.active ? '#ffffff' : '#14141a'}
              stroke={n.active ? '#8b7cff' : '#a698ff'}
              strokeWidth="1.6"
            />
          </g>
        ))}
      </svg>

      {/* Interactive Matte Floating Node Tags (exact Quarra Labs floating badges) */}
      <button
        type="button"
        onClick={() => onNavigate('processes')}
        className="absolute top-[41%] left-[4%] inline-flex cursor-pointer items-center gap-1.5 rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-panel)]/95 px-2.5 py-1 text-[11px] font-medium text-[var(--ink-2)] shadow-md transition-colors hover:border-[var(--accent)] hover:text-[var(--ink-1)]"
      >
        <span>{p0?.name ?? 'Cursor.exe'}</span>
        <strong className="tabular-nums font-semibold text-[var(--ink-1)]">
          {p0 ? formatBytes(p0.private_working_set_bytes) : '950 MiB'}
        </strong>
      </button>

      <button
        type="button"
        onClick={() => onNavigate('memory')}
        className="absolute bottom-[18%] left-[31%] inline-flex cursor-pointer items-center gap-1.5 rounded-[7px] border border-[var(--accent-border)] bg-[var(--accent-callout-bg)]/95 px-3 py-1.5 text-[11.5px] font-medium text-[var(--ink-1)] shadow-lg transition-colors hover:border-[var(--accent)]"
      >
        <span className="h-2 w-2 rounded-full bg-[var(--accent-bright)]" />
        <span>
          {isZh ? '物理内存池' : 'Physical RAM'} ·{' '}
          <strong className="tabular-nums font-semibold">
            {usedGib} / {totalGib} GiB
          </strong>
        </span>
      </button>

      <button
        type="button"
        onClick={() => onNavigate('memory')}
        className="absolute top-[33%] left-[54%] inline-flex cursor-pointer items-center gap-1.5 rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-panel)]/95 px-2.5 py-1 text-[11px] font-medium text-[var(--ink-2)] shadow-md transition-colors hover:border-[var(--accent)] hover:text-[var(--ink-1)]"
      >
        <span>{isZh ? '待机缓存' : 'Standby'}</span>
        <strong className="tabular-nums font-semibold text-[var(--ink-1)]">
          {formatBytes(standbyBytes)}
        </strong>
      </button>

      <button
        type="button"
        onClick={() => onNavigate('shadow')}
        className="absolute top-[18%] right-[6%] inline-flex cursor-pointer items-center gap-1.5 rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-panel)]/95 px-2.5 py-1 text-[11px] font-medium text-[var(--ink-2)] shadow-md transition-colors hover:border-[var(--accent)] hover:text-[var(--ink-1)]"
      >
        <span>{p1?.name ?? 'AI / MCP'}</span>
        <strong className="tabular-nums font-semibold text-[var(--accent-bright)]">
          {shadowCount > 0 ? `${shadowCount} ${isZh ? '孤儿' : 'orphan'}` : formatBytes(p1?.private_working_set_bytes ?? 0)}
        </strong>
      </button>

      <button
        type="button"
        onClick={() => onNavigate('processes')}
        className="absolute right-[4%] bottom-[28%] inline-flex cursor-pointer items-center gap-1.5 rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-panel)]/95 px-2.5 py-1 text-[11px] font-medium text-[var(--ink-2)] shadow-md transition-colors hover:border-[var(--accent)] hover:text-[var(--ink-1)]"
      >
        <span>{p2?.name ?? 'GPU VRAM'}</span>
        <strong className="tabular-nums font-semibold text-[var(--ink-1)]">
          {vramBytes > 0 ? formatBytes(vramBytes) : formatBytes(p2?.private_working_set_bytes ?? 0)}
        </strong>
      </button>

      {/* Bottom Legend & Compact + / - Zoom Controls (exact Quarra Labs footer) */}
      <div className="pointer-events-none absolute right-3 bottom-2.5 left-3 flex items-center justify-between">
        <div className="flex items-center gap-4 text-[10.5px] text-[var(--ink-3)]">
          <span className="inline-flex items-center gap-1.5">
            <span className="h-[2px] w-3 rounded-full bg-[var(--accent-bright)]" />
            {isZh ? '活跃回收链路' : 'Reclaim path'}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="h-[1.5px] w-3 rounded-full bg-[var(--bar-muted)]" />
            {isZh ? '后台能效' : 'Background QoS'}
          </span>
          <span className="inline-flex items-center gap-1.5">
            <span className="h-2 w-2 rounded-full border border-[var(--ink-3)]" />
            {isZh ? '系统节点' : 'Node'}
          </span>
        </div>

        <div className="pointer-events-auto flex flex-col overflow-hidden rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-panel)]/95">
          <button
            type="button"
            onClick={() => setZoom((z) => Math.min(1.25, Number((z + 0.1).toFixed(2))))}
            aria-label="Zoom in"
            className={cn(
              'flex h-6 w-6 cursor-pointer items-center justify-center border-b border-[var(--line)] text-[var(--ink-2)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]',
            )}
          >
            <Plus className="h-3 w-3" />
          </button>
          <button
            type="button"
            onClick={() => setZoom((z) => Math.max(0.85, Number((z - 0.1).toFixed(2))))}
            aria-label="Zoom out"
            className="flex h-6 w-6 cursor-pointer items-center justify-center text-[var(--ink-2)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]"
          >
            <Minus className="h-3 w-3" />
          </button>
        </div>
      </div>
    </div>
  );
}
