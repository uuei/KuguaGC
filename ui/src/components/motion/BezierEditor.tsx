import BezierEasing from 'bezier-easing';
import { Play, RotateCcw } from 'lucide-react';
import { type PointerEvent as ReactPointerEvent, useMemo, useRef, useState } from 'react';
import type { Language } from '../../types/api';
import { ActionButton } from '../ui/ActionButton';

interface BezierEditorProps {
  value: [number, number, number, number];
  onChange: (next: [number, number, number, number]) => void;
  lang: Language;
}

const PRESETS: Array<{ nameZh: string; nameEn: string; value: [number, number, number, number] }> = [
  { nameZh: '顺滑衰减', nameEn: 'Smooth Out', value: [0.22, 1.0, 0.36, 1.0] },
  { nameZh: '干脆利落', nameEn: 'Snappy', value: [0.16, 1.0, 0.3, 1.0] },
  { nameZh: '轻微过冲', nameEn: 'Spring', value: [0.34, 1.38, 0.64, 1.0] },
  { nameZh: '标准线性', nameEn: 'Standard', value: [0.25, 0.1, 0.25, 1.0] },
];

export function BezierEditor({ value, onChange, lang }: BezierEditorProps) {
  const isZh = lang !== 'en_us';
  const [x1, y1, x2, y2] = value;
  const svgRef = useRef<SVGSVGElement>(null);
  const [dragging, setDragging] = useState<'p1' | 'p2' | null>(null);
  const [previewProgress, setPreviewProgress] = useState(0);
  const [playing, setPlaying] = useState(false);

  const W = 212;
  const H = 128;
  const padX = 18;
  const padY = 20;
  const innerW = W - padX * 2;
  const innerH = H - padY * 2;

  const toSvg = (nx: number, ny: number) => ({
    sx: padX + nx * innerW,
    sy: padY + (1 - ny) * innerH,
  });

  const start = toSvg(0, 0);
  const end = toSvg(1, 1);
  const cp1 = toSvg(x1, y1);
  const cp2 = toSvg(x2, y2);

  const curvePath = useMemo(() => {
    try {
      const fn = BezierEasing(
        Math.max(0, Math.min(1, x1)),
        y1,
        Math.max(0, Math.min(1, x2)),
        y2,
      );
      const pts: string[] = [];
      for (let i = 0; i <= 40; i++) {
        const t = i / 40;
        const p = toSvg(t, fn(t));
        pts.push(`${i === 0 ? 'M' : 'L'} ${p.sx.toFixed(1)} ${p.sy.toFixed(1)}`);
      }
      return pts.join(' ');
    } catch {
      return `M ${start.sx} ${start.sy} C ${cp1.sx} ${cp1.sy}, ${cp2.sx} ${cp2.sy}, ${end.sx} ${end.sy}`;
    }
  }, [x1, y1, x2, y2]);

  const updateFromPointer = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (!dragging || !svgRef.current) return;
    const rect = svgRef.current.getBoundingClientRect();
    const nx = Math.max(0.01, Math.min(0.99, (e.clientX - rect.left - padX) / innerW));
    const ny = Math.max(-0.4, Math.min(1.6, 1 - (e.clientY - rect.top - padY) / innerH));
    const rx = Number(nx.toFixed(2));
    const ry = Number(ny.toFixed(2));
    if (dragging === 'p1') onChange([rx, ry, x2, y2]);
    else onChange([x1, y1, rx, ry]);
  };

  const runPreview = () => {
    if (playing) return;
    setPlaying(true);
    let fn = (t: number) => t;
    try {
      fn = BezierEasing(Math.max(0, Math.min(1, x1)), y1, Math.max(0, Math.min(1, x2)), y2);
    } catch {
      // linear fallback
    }
    const startTs = performance.now();
    const dur = 720;
    const tick = (now: number) => {
      const t = Math.min(1, (now - startTs) / dur);
      setPreviewProgress(fn(t));
      if (t < 1) requestAnimationFrame(tick);
      else {
        window.setTimeout(() => {
          setPlaying(false);
          setPreviewProgress(0);
        }, 220);
      }
    };
    requestAnimationFrame(tick);
  };

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <code className="rounded-[6px] border border-[var(--line)] bg-[var(--bg-code)] px-2 py-1 font-mono text-[11px] text-[var(--accent-bright)]">
          cubic-bezier({x1.toFixed(2)}, {y1.toFixed(2)}, {x2.toFixed(2)}, {y2.toFixed(2)})
        </code>
        <div className="flex items-center gap-1.5">
          <ActionButton size="xs" variant="subtle" icon={<Play className="h-3 w-3" />} onClick={runPreview}>
            {isZh ? '预览' : 'Play'}
          </ActionButton>
          <ActionButton
            size="xs"
            variant="subtle"
            icon={<RotateCcw className="h-3 w-3" />}
            onClick={() => onChange([0.22, 1.0, 0.36, 1.0])}
          >
            {isZh ? '重置' : 'Reset'}
          </ActionButton>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-4">
        <svg
          ref={svgRef}
          width={W}
          height={H}
          className="shrink-0 touch-none rounded-[8px] border border-[var(--line)] bg-[var(--bg-code)]"
          onPointerMove={updateFromPointer}
          onPointerUp={() => setDragging(null)}
          onPointerLeave={() => setDragging(null)}
        >
          <rect x={padX} y={padY} width={innerW} height={innerH} fill="none" stroke="var(--line)" strokeDasharray="3 3" />
          <line x1={start.sx} y1={start.sy} x2={end.sx} y2={end.sy} stroke="var(--line)" strokeDasharray="2 4" />
          <line x1={start.sx} y1={start.sy} x2={cp1.sx} y2={cp1.sy} stroke="#8b7cff" strokeWidth="1.2" opacity="0.7" />
          <line x1={end.sx} y1={end.sy} x2={cp2.sx} y2={cp2.sy} stroke="#a698ff" strokeWidth="1.2" opacity="0.7" />
          <path d={curvePath} fill="none" stroke="#a698ff" strokeWidth="2" strokeLinecap="round" />
          <circle
            cx={cp1.sx}
            cy={cp1.sy}
            r="5.5"
            fill="#8b7cff"
            stroke="#f4f4f6"
            strokeWidth="1.6"
            className="cursor-grab active:cursor-grabbing"
            onPointerDown={(e) => {
              e.currentTarget.setPointerCapture(e.pointerId);
              setDragging('p1');
            }}
          />
          <circle
            cx={cp2.sx}
            cy={cp2.sy}
            r="5.5"
            fill="#f4f4f6"
            stroke="#8b7cff"
            strokeWidth="1.6"
            className="cursor-grab active:cursor-grabbing"
            onPointerDown={(e) => {
              e.currentTarget.setPointerCapture(e.pointerId);
              setDragging('p2');
            }}
          />
        </svg>

        <div className="min-w-[150px] flex-1 space-y-2.5">
          <div className="flex flex-wrap gap-1.5">
            {PRESETS.map((p) => {
              const match = p.value.every((n, i) => Math.abs(n - value[i]) < 0.02);
              return (
                <button
                  key={p.nameEn}
                  type="button"
                  onClick={() => onChange(p.value)}
                  className={`cursor-pointer rounded-[6px] border px-2 py-1 text-[11px] font-medium transition-colors ${
                    match
                      ? 'border-[var(--accent-border)] bg-[var(--accent-dim)] text-[var(--accent-bright)]'
                      : 'border-[var(--line)] bg-[var(--bg-elevated)] text-[var(--ink-2)] hover:text-[var(--ink-1)]'
                  }`}
                >
                  {isZh ? p.nameZh : p.nameEn}
                </button>
              );
            })}
          </div>

          <div className="relative h-6 rounded-[6px] border border-[var(--line)] bg-[var(--bg-input)] px-2">
            <div
              className="absolute top-1/2 h-3.5 w-3.5 -translate-y-1/2 rounded-[3px] bg-[var(--accent-bright)]"
              style={{ left: `calc(${Math.max(4, Math.min(92, 5 + previewProgress * 85))}% - 7px)` }}
            />
          </div>
        </div>
      </div>
    </div>
  );
}
