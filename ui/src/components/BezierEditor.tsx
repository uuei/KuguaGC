import { useRef, useState } from 'react';
import BezierEasing from 'bezier-easing';
import type { Language } from '../types/api';

const PRESETS: Array<{ labelZh: string; labelEn: string; value: [number, number, number, number] }> = [
  { labelZh: '丝滑指数', labelEn: 'Smooth Expo', value: [0.22, 1.0, 0.36, 1.0] },
  { labelZh: '果冻回弹', labelEn: 'Spring Back', value: [0.34, 1.35, 0.64, 1.0] },
  { labelZh: '苹果干脆', labelEn: 'Apple Crisp', value: [0.16, 1.0, 0.3, 1.0] },
];

export function BezierEditor({
  value,
  lang,
  onChange,
}: {
  value: [number, number, number, number];
  lang: Language;
  onChange: (next: [number, number, number, number]) => void;
}) {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const dotRef = useRef<HTMLDivElement | null>(null);
  const [draggingPt, setDraggingPt] = useState<0 | 1 | 2>(0);

  const padX = 24;
  const padY = 24;
  const w = 132;
  const h = 92;
  const toSvg = (x: number, y: number): [number, number] => [padX + x * w, padY + (1 - y) * h];
  const fromSvg = (sx: number, sy: number): [number, number] => [
    Math.max(0, Math.min(1, Number(((sx - padX) / w).toFixed(2)))),
    Math.max(-0.3, Math.min(1.5, Number((1 - (sy - padY) / h).toFixed(2)))),
  ];

  const [x1, y1, x2, y2] = value;
  const [p0x, p0y] = toSvg(0, 0);
  const [p3x, p3y] = toSvg(1, 1);
  const [c1x, c1y] = toSvg(x1, y1);
  const [c2x, c2y] = toSvg(x2, y2);

  const playPreview = (curve: [number, number, number, number] = value) => {
    const dot = dotRef.current;
    if (!dot || !dot.parentElement) return;
    const ease = BezierEasing(
      Math.max(0, Math.min(1, curve[0])),
      curve[1],
      Math.max(0, Math.min(1, curve[2])),
      curve[3],
    );
    const trackW = dot.parentElement.clientWidth - 12;
    const start = performance.now();
    const dur = 760;
    const tick = (now: number) => {
      const t = Math.min(1, (now - start) / dur);
      dot.style.transform = `translateX(${ease(t) * trackW}px)`;
      if (t < 1) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  };

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <div>
          <div className="text-sm font-bold t1">
            {lang === 'zh_cn' ? '动效缓动曲线（Bézier Easing 实时调节）' : 'Motion Curve (Live Bézier Easing)'}
          </div>
          <div className="text-xs t3">
            {lang === 'zh_cn'
              ? '拖动 P1 / P2 两个控制点，立即改变全站切换与滚动加速减速手感'
              : 'Drag P1 & P2 handles to tune app-wide transition easing in real time'}
          </div>
        </div>
        <button
          type="button"
          onClick={() => playPreview()}
          className="btn-glass px-3 py-1 rounded-xl text-xs font-semibold shrink-0"
        >
          {lang === 'zh_cn' ? '试播手感' : 'Preview'}
        </button>
      </div>

      <div className="flex items-center gap-4">
        <svg
          ref={svgRef}
          viewBox="0 0 180 140"
          className="w-[180px] h-[140px] rounded-2xl code-box shrink-0 cursor-crosshair touch-none"
          onPointerMove={(e) => {
            if (!draggingPt || !svgRef.current) return;
            const rect = svgRef.current.getBoundingClientRect();
            const sx = ((e.clientX - rect.left) * 180) / rect.width;
            const sy = ((e.clientY - rect.top) * 140) / rect.height;
            const [nx, ny] = fromSvg(sx, sy);
            const next: [number, number, number, number] =
              draggingPt === 1 ? [nx, ny, x2, y2] : [x1, y1, nx, ny];
            onChange(next);
          }}
          onPointerUp={() => {
            if (draggingPt) {
              setDraggingPt(0);
              playPreview();
            }
          }}
        >
          <rect x={padX} y={padY} width={w} height={h} fill="none" stroke="currentColor" opacity="0.16" strokeDasharray="3 3" />
          <line x1={p0x} y1={p0y} x2={p3x} y2={p3y} stroke="currentColor" opacity="0.12" strokeDasharray="2 3" />
          <line x1={p0x} y1={p0y} x2={c1x} y2={c1y} stroke="#0EA5E9" opacity="0.72" strokeWidth="1.6" />
          <line x1={p3x} y1={p3y} x2={c2x} y2={c2y} stroke="#6366F1" opacity="0.72" strokeWidth="1.6" />
          <path
            d={`M ${p0x} ${p0y} C ${c1x} ${c1y}, ${c2x} ${c2y}, ${p3x} ${p3y}`}
            fill="none"
            stroke="#0EA5E9"
            strokeWidth="2.8"
            strokeLinecap="round"
          />
          <circle cx={p0x} cy={p0y} r="3" fill="#64748B" />
          <circle cx={p3x} cy={p3y} r="3" fill="#64748B" />
          <circle
            cx={c1x}
            cy={c1y}
            r="7"
            fill="#0EA5E9"
            stroke="#FFFFFF"
            strokeWidth="2"
            className="cursor-grab"
            onPointerDown={(e) => {
              setDraggingPt(1);
              svgRef.current?.setPointerCapture(e.pointerId);
            }}
          />
          <circle
            cx={c2x}
            cy={c2y}
            r="7"
            fill="#6366F1"
            stroke="#FFFFFF"
            strokeWidth="2"
            className="cursor-grab"
            onPointerDown={(e) => {
              setDraggingPt(2);
              svgRef.current?.setPointerCapture(e.pointerId);
            }}
          />
          <text x={c1x - 6} y={Math.max(12, c1y - 10)} fill="#0EA5E9" fontSize="9" fontFamily="monospace" fontWeight="bold">
            P1
          </text>
          <text x={c2x - 6} y={Math.max(12, c2y - 10)} fill="#6366F1" fontSize="9" fontFamily="monospace" fontWeight="bold">
            P2
          </text>
        </svg>

        <div className="flex-1 space-y-3 min-w-0">
          <div className="text-xs font-mono font-semibold truncate" style={{ color: 'var(--accent-blue)' }}>
            cubic-bezier({value.map((n) => n.toFixed(2)).join(', ')})
          </div>
          <div className="flex flex-wrap gap-1.5">
            {PRESETS.map((p) => (
              <button
                key={p.labelEn}
                type="button"
                onClick={() => {
                  onChange(p.value);
                  playPreview(p.value);
                }}
                className="btn-glass px-2.5 py-1 rounded-lg text-[11px] font-medium"
              >
                {lang === 'zh_cn' ? p.labelZh : p.labelEn}
              </button>
            ))}
          </div>
          <div className="h-3 rounded-full relative overflow-hidden" style={{ background: 'var(--track-bg)' }}>
            <div
              ref={dotRef}
              className="absolute top-0.5 left-0.5 w-2 h-2 rounded-full bg-sky-500 shadow-[0_0_10px_#38BDF8]"
            />
          </div>
        </div>
      </div>
    </div>
  );
}
