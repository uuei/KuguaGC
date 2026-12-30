import BezierEasing from 'bezier-easing';
import { type PointerEvent as ReactPointerEvent, useEffect, useMemo, useRef, useState } from 'react';
import { cn } from '../../lib/cn';

interface LiveDotEasingCardProps {
  value: [number, number, number, number];
  onChange: (next: [number, number, number, number]) => void;
  title?: string;
  className?: string;
}

/**
 * 1:1 recreation of the bottom-right `Easing` Bézier card from 1.mp4 (`f_01`, `f_07`, `f_09`, `f_19`):
 * - Crisp ceramic white card with subtle dot grid
 * - Top-right synchronized persimmon-orange scrubber progress bar
 * - Deep botanical emerald curve `#0D8A6B` with draggable hollow emerald control handles
 * - Live persimmon-orange dot `#EB723F` continuously tracing along the exact cubic-bezier easing curve
 */
export function LiveDotEasingCard({
  value,
  onChange,
  title = 'Easing',
  className,
}: LiveDotEasingCardProps) {
  const [x1, y1, x2, y2] = value;
  const svgRef = useRef<SVGSVGElement>(null);
  const [dragging, setDragging] = useState<'p1' | 'p2' | null>(null);
  const [tProg, setTProg] = useState(0.32);

  const W = 280;
  const H = 148;
  const padX = 18;
  const padY = 18;
  const innerW = W - padX * 2;
  const innerH = H - padY * 2;

  const toSvg = (nx: number, ny: number) => ({
    sx: padX + nx * innerW,
    sy: padY + (1 - ny) * innerH,
  });

  const easingFn = useMemo(() => {
    try {
      return BezierEasing(Math.max(0, Math.min(1, x1)), y1, Math.max(0, Math.min(1, x2)), y2);
    } catch {
      return (t: number) => t;
    }
  }, [x1, y1, x2, y2]);

  useEffect(() => {
    let raf = 0;
    const t0 = performance.now();
    const cycleMs = 2800;

    const tick = (now: number) => {
      const phase = ((now - t0) % cycleMs) / cycleMs;
      // Smooth ping-pong hold at ends just like 1.mp4
      const t = phase < 0.78 ? phase / 0.78 : 1;
      setTProg(t);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, []);

  const curvePath = useMemo(() => {
    const pts: string[] = [];
    for (let i = 0; i <= 44; i++) {
      const t = i / 44;
      const p = toSvg(t, easingFn(t));
      pts.push(`${i === 0 ? 'M' : 'L'} ${p.sx.toFixed(1)} ${p.sy.toFixed(1)}`);
    }
    return pts.join(' ');
  }, [easingFn]);

  const start = toSvg(0, 0);
  const end = toSvg(1, 1);
  const cp1 = toSvg(x1, y1);
  const cp2 = toSvg(x2, y2);
  const liveY = easingFn(tProg);
  const liveDot = toSvg(tProg, liveY);

  const handleMove = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (!dragging || !svgRef.current) return;
    const rect = svgRef.current.getBoundingClientRect();
    const nx = Math.max(0.02, Math.min(0.98, (e.clientX - rect.left - padX) / innerW));
    const ny = Math.max(-0.2, Math.min(1.25, 1 - (e.clientY - rect.top - padY) / innerH));
    const rx = Number(nx.toFixed(2));
    const ry = Number(ny.toFixed(2));
    if (dragging === 'p1') onChange([rx, ry, x2, y2]);
    else onChange([x1, y1, rx, ry]);
  };

  return (
    <div
      className={cn(
        'rounded-[22px] bg-[#fcfcfa] p-4 shadow-[0_12px_30px_-10px_rgba(18,39,34,0.09),inset_0_1px_0_#ffffff]',
        className,
      )}
    >
      {/* Top Header: Easing + Clean Live Synced Persimmon Scrubber */}
      <div className="mb-2 flex items-center justify-between gap-3">
        <span className="text-[14.5px] font-bold tracking-[-0.015em] text-[#122722]">{title}</span>
        <div className="relative h-[5px] w-28 rounded-full bg-[#e4eae7]">
          <span
            className="absolute top-1/2 h-3.5 w-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-[#eb723f] shadow-[0_2px_7px_rgba(235,114,63,0.42)]"
            style={{ left: `${Math.max(6, Math.min(94, liveY * 100))}%` }}
          />
        </div>
      </div>

      {/* Dotted Grid + Interactive Cubic Bézier Curve + Live Traveling Orange Dot */}
      <svg
        ref={svgRef}
        viewBox={`0 0 ${W} ${H}`}
        className="w-full touch-none overflow-visible"
        onPointerMove={handleMove}
        onPointerUp={() => setDragging(null)}
        onPointerLeave={() => setDragging(null)}
      >
        {/* Subtle 8x4 Ceramic Dot Grid */}
        {Array.from({ length: 5 }).map((_, row) =>
          Array.from({ length: 9 }).map((__, col) => (
            <circle
              key={`${row}-${col}`}
              cx={padX + (col / 8) * innerW}
              cy={padY + (row / 4) * innerH}
              r="1.15"
              fill="#cfd9d5"
            />
          )),
        )}

        {/* Tangent Control Lines */}
        <line x1={start.sx} y1={start.sy} x2={cp1.sx} y2={cp1.sy} stroke="#9fb3ac" strokeWidth="1.2" />
        <line x1={end.sx} y1={end.sy} x2={cp2.sx} y2={cp2.sy} stroke="#9fb3ac" strokeWidth="1.2" />

        {/* Vertical Live Drop Projection Hairline */}
        <line
          x1={liveDot.sx}
          y1={liveDot.sy}
          x2={liveDot.sx}
          y2={start.sy}
          stroke="rgba(235, 114, 63, 0.32)"
          strokeWidth="1"
        />

        {/* Deep Botanical Emerald Curve */}
        <path d={curvePath} fill="none" stroke="#0c7d60" strokeWidth="2.6" strokeLinecap="round" />

        {/* Endpoint Anchors */}
        <circle cx={start.sx} cy={start.sy} r="3.5" fill="#122722" />
        <circle cx={end.sx} cy={end.sy} r="3.5" fill="#122722" />

        {/* Draggable Hollow Emerald Control Handles */}
        <circle
          cx={cp1.sx}
          cy={cp1.sy}
          r="5.2"
          fill="#fcfcfa"
          stroke="#0c7d60"
          strokeWidth="2.2"
          className="cursor-grab active:cursor-grabbing"
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            setDragging('p1');
          }}
        />
        <circle
          cx={cp2.sx}
          cy={cp2.sy}
          r="5.2"
          fill="#fcfcfa"
          stroke="#0c7d60"
          strokeWidth="2.2"
          className="cursor-grab active:cursor-grabbing"
          onPointerDown={(e) => {
            e.currentTarget.setPointerCapture(e.pointerId);
            setDragging('p2');
          }}
        />

        {/* Live Traveling Persimmon Dot */}
        <circle
          cx={liveDot.sx}
          cy={liveDot.sy}
          r="5.6"
          fill="#eb723f"
          stroke="#fcfcfa"
          strokeWidth="1.8"
        />
      </svg>

      <div className="mt-1 flex items-center justify-between font-mono text-[10.5px] text-[#7c9089]">
        <span>
          cubic-bezier({x1.toFixed(2)}, {y1.toFixed(2)}, {x2.toFixed(2)}, {y2.toFixed(2)})
        </span>
        <span className="text-[#0c7d60]">60fps</span>
      </div>
    </div>
  );
}
