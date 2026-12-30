import { type PointerEvent as ReactPointerEvent, useEffect, useId, useMemo, useRef, useState } from 'react';
import { cn } from '../../lib/cn';

interface LiquidDropletHeroProps {
  headlineTop: string;
  headlineBottom: string;
  metaText?: string;
  className?: string;
}

/**
 * Generates a high-precision circular/lens SDF convex refraction map (rdev/liquid-glass-react style)
 * so Chromium/WebView2 `backdrop-filter: url(#...)` optically bends & magnifies text and silk ridges
 * directly behind the floating glass droplet.
 */
function smoothstep(edge0: number, edge1: number, x: number): number {
  const t = Math.max(0, Math.min(1, (x - edge0) / (edge1 - edge0)));
  return t * t * (3 - 2 * t);
}

function buildLensDisplacementUrl(size = 200): string {
  if (typeof document === 'undefined') return '';
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');
  if (!ctx) return '';

  const img = ctx.createImageData(size, size);
  const data = img.data;
  const half = size * 0.5;
  const rMax = half * 0.94;

  for (let y = 0; y < size; y++) {
    const dy = (y + 0.5 - half) / rMax;
    for (let x = 0; x < size; x++) {
      const dx = (x + 0.5 - half) / rMax;
      const dist = Math.hypot(dx, dy);
      let vx = 0;
      let vy = 0;

      if (dist < 1) {
        // Smooth radial magnification + strong Fresnel rim bend, smoothly feathered to 0 at boundary
        // so Chromium never renders a rectangular displacement clip edge inside the circular droplet
        const outerFeather = 1 - smoothstep(0.84, 0.99, dist);
        const rimProfile = Math.pow(dist, 2.1) * outerFeather;
        const coreProfile = dist * 0.32 * outerFeather;
        const mag = Math.min(0.95, coreProfile + rimProfile * 0.95);
        const len = Math.max(0.0001, dist);
        vx = -(dx / len) * mag;
        vy = -(dy / len) * mag;
      }

      const idx = (y * size + x) * 4;
      data[idx] = Math.round(128 + vx * 120);
      data[idx + 1] = Math.round(128 + vy * 120);
      data[idx + 2] = 128;
      data[idx + 3] = 255;
    }
  }
  ctx.putImageData(img, 0, 0);
  return canvas.toDataURL('image/png');
}

/**
 * 1:1 recreation of the left-center `Liquid Glass` botanical dune + optical refraction droplet card
 * in 1.mp4 (`f_01.png`, `f_07.png`, `f_19.png`):
 * - Deep emerald silk topography waves + warm sun-cream top-right illumination + viewfinder corner marks
 * - Real SVG SDF `feDisplacementMap` glass droplet that dynamically squashes when gliding and
 *   genuinely bends/magnifies the crisp white headline & ridges underneath (tracks pointer or glides smoothly)
 */
export function LiquidDropletHero({
  headlineTop,
  headlineBottom,
  metaText,
  className,
}: LiquidDropletHeroProps) {
  const uid = useId().replace(/:/g, '');
  const containerRef = useRef<HTMLDivElement>(null);
  const hoveringRef = useRef(false);
  const targetRef = useRef({ x: 0.68, y: 0.56 });
  const posRef = useRef({ x: 0.68, y: 0.56, vx: 0, vy: 0 });
  const [lens, setLens] = useState({ x: 68, y: 56, scaleX: 1, scaleY: 1, angle: 0 });

  const dispMapUrl = useMemo(() => buildLensDisplacementUrl(200), []);

  useEffect(() => {
    let raf = 0;
    const t0 = performance.now();

    const tick = (now: number) => {
      const elapsed = (now - t0) / 1000;
      if (!hoveringRef.current) {
        // Organic figure-8 glide visiting both the silk ridges and the white headline (just like 1.mp4!)
        targetRef.current = {
          x: 0.54 + Math.sin(elapsed * 0.72) * 0.22,
          y: 0.52 + Math.sin(elapsed * 1.44 + 0.5) * 0.14,
        };
      }

      const p = posRef.current;
      const t = targetRef.current;
      const ax = (t.x - p.x) * 0.10;
      const ay = (t.y - p.y) * 0.10;
      p.vx = (p.vx + ax) * 0.78;
      p.vy = (p.vy + ay) * 0.78;
      p.x += p.vx;
      p.y += p.vy;

      // Dynamic liquid squash-and-stretch along dominant motion axis (no CSS rotate on backdrop-filter node
      // so Chromium maps the circular SDF feImage 1:1 on every single animation frame with zero inner seam)
      const stretchX = Math.min(0.24, Math.abs(p.vx) * 9.0) - Math.min(0.10, Math.abs(p.vy) * 4.0);
      const stretchY = Math.min(0.24, Math.abs(p.vy) * 9.0) - Math.min(0.10, Math.abs(p.vx) * 4.0);

      setLens({
        x: p.x * 100,
        y: p.y * 100,
        scaleX: 1 + stretchX,
        scaleY: 1 + stretchY,
        angle: 0,
      });

      raf = requestAnimationFrame(tick);
    };

    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, []);

  const handlePointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const rect = containerRef.current?.getBoundingClientRect();
    if (!rect) return;
    hoveringRef.current = true;
    targetRef.current = {
      x: Math.max(0.18, Math.min(0.82, (e.clientX - rect.left) / rect.width)),
      y: Math.max(0.22, Math.min(0.78, (e.clientY - rect.top) / rect.height)),
    };
  };

  return (
    <div
      ref={containerRef}
      onPointerMove={handlePointerMove}
      onPointerLeave={() => {
        hoveringRef.current = false;
      }}
      className={cn(
        'relative h-[288px] w-full overflow-hidden rounded-[24px] shadow-[0_18px_40px_-14px_rgba(18,39,34,0.28)] select-none',
        className,
      )}
    >
      {/* Inline SVG Displacement Filter with exact 0..100% bounds (zero rectangular artifact) */}
      <svg width="0" height="0" aria-hidden="true" className="pointer-events-none absolute opacity-0">
        <defs>
          <filter
            id={`droplet-${uid}`}
            x="0%"
            y="0%"
            width="100%"
            height="100%"
            primitiveUnits="objectBoundingBox"
            colorInterpolationFilters="sRGB"
          >
            {dispMapUrl && (
              <>
                <feImage
                  href={dispMapUrl}
                  result="lensMap"
                  preserveAspectRatio="none"
                  x="0"
                  y="0"
                  width="1"
                  height="1"
                />
                <feDisplacementMap
                  in="SourceGraphic"
                  in2="lensMap"
                  scale="0.16"
                  xChannelSelector="R"
                  yChannelSelector="G"
                />
              </>
            )}
          </filter>
        </defs>
      </svg>

      {/* Botanical Emerald Wavy Silk Dune Landscape (1:1 1.mp4 warm golden sun + flowing pine silk ridges) */}
      <svg
        viewBox="0 0 420 290"
        preserveAspectRatio="xMidYMid slice"
        className="absolute inset-0 h-full w-full"
      >
        <defs>
          <linearGradient id={`sky-${uid}`} x1="0%" y1="0%" x2="100%" y2="85%">
            <stop offset="0%" stopColor="#6f8d81" />
            <stop offset="42%" stopColor="#9eb3a1" />
            <stop offset="76%" stopColor="#ebd39e" />
            <stop offset="100%" stopColor="#e2c286" />
          </linearGradient>
          <radialGradient id={`sun-${uid}`} cx="50%" cy="50%" r="50%">
            <stop offset="0%" stopColor="#fff9e6" stopOpacity="0.82" />
            <stop offset="70%" stopColor="#faecc9" stopOpacity="0.38" />
            <stop offset="100%" stopColor="#faecc9" stopOpacity="0" />
          </radialGradient>
          <linearGradient id={`dune1-${uid}`} x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stopColor="#458e7c" />
            <stop offset="42%" stopColor="#1e5f51" />
            <stop offset="100%" stopColor="#0c342c" />
          </linearGradient>
          <linearGradient id={`dune2-${uid}`} x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stopColor="#276e5e" />
            <stop offset="50%" stopColor="#12473c" />
            <stop offset="100%" stopColor="#07211b" />
          </linearGradient>
        </defs>

        <rect width="420" height="290" fill={`url(#sky-${uid})`} />
        {/* Warm Soft Sun Orb upper right */}
        <circle cx="316" cy="88" r="46" fill={`url(#sun-${uid})`} />
        <circle cx="316" cy="88" r="28" fill="#fdf6e2" opacity="0.62" />

        {/* Back Botanical Silk Dune + Fine Topographic Contour Lines */}
        <path
          d="M -20 142 Q 62 96, 154 146 T 348 118 T 445 130 L 445 300 L -20 300 Z"
          fill={`url(#dune1-${uid})`}
        />
        {Array.from({ length: 16 }).map((_, i) => (
          <path
            key={`l1-${i}`}
            d={`M -20 ${146 + i * 6.5} Q 62 ${100 + i * 6.5}, 154 ${150 + i * 6.5} T 348 ${122 + i * 6.5} T 445 ${134 + i * 6.5}`}
            fill="none"
            stroke="rgba(186, 238, 220, 0.16)"
            strokeWidth="1"
          />
        ))}

        {/* Front Deep Pine Silk Dune + Contour Shimmer */}
        <path
          d="M -20 198 Q 92 146, 212 192 T 445 156 L 445 300 L -20 300 Z"
          fill={`url(#dune2-${uid})`}
        />
        {Array.from({ length: 15 }).map((_, i) => (
          <path
            key={`l2-${i}`}
            d={`M -20 ${202 + i * 6} Q 92 ${150 + i * 6}, 212 ${196 + i * 6} T 445 ${160 + i * 6}`}
            fill="none"
            stroke="rgba(145, 224, 200, 0.14)"
            strokeWidth="1"
          />
        ))}
      </svg>

      {/* Bold Crisp White Headline (genuinely distorted when droplet passes over!) */}
      <div className="pointer-events-none relative z-[2] p-7">
        <div className="text-[40px] leading-[1.05] font-bold tracking-[-0.03em] text-white drop-shadow-[0_2px_12px_rgba(9,35,28,0.22)]">
          <div>{headlineTop}</div>
          <div>{headlineBottom}</div>
        </div>
      </div>

      {/* Bottom Corner Viewfinder Brackets `⌊   ⌋` + subtle centered live telemetry */}
      <span
        aria-hidden="true"
        className="pointer-events-none absolute bottom-4 left-5 z-[2] h-4 w-4 border-b-[1.8px] border-l-[1.8px] border-white/75"
      />
      {metaText && (
        <span className="pointer-events-none absolute right-0 bottom-4 left-0 z-[2] text-center font-mono text-[10.5px] font-medium tracking-wide text-emerald-100/75">
          {metaText}
        </span>
      )}
      <span
        aria-hidden="true"
        className="pointer-events-none absolute right-5 bottom-4 z-[2] h-4 w-4 border-r-[1.8px] border-b-[1.8px] border-white/75"
      />

      {/* REAL Optical Liquid Glass Refraction Droplet (zero box clip, pure Fresnel rim + SDF refraction) */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute z-[4] h-[126px] w-[126px] overflow-hidden rounded-full"
        style={{
          left: `${lens.x}%`,
          top: `${lens.y}%`,
          transform: `translate(-50%, -50%) scale(${lens.scaleX}, ${lens.scaleY})`,
          backdropFilter: `url(#droplet-${uid}) brightness(1.07) contrast(1.05) saturate(1.16)`,
          WebkitBackdropFilter: `url(#droplet-${uid}) brightness(1.07) contrast(1.05) saturate(1.16)`,
          background:
            'radial-gradient(circle at 32% 24%, rgba(255,255,255,0.28) 0%, rgba(255,255,255,0.03) 48%, rgba(11,50,40,0.08) 82%, rgba(255,255,255,0.26) 100%)',
          border: '1.5px solid rgba(255, 255, 255, 0.78)',
          boxShadow:
            'inset 0 4px 10px rgba(255, 255, 255, 0.72), inset 0 -5px 12px rgba(145, 238, 210, 0.44), 0 18px 34px rgba(7, 29, 24, 0.34)',
        }}
      >
        {/* Top Rim Specular Crescent */}
        <span
          className="absolute top-[7px] left-[22px] h-[22px] w-[66px] rounded-full opacity-80 blur-[1px]"
          style={{
            background: 'linear-gradient(180deg, rgba(255,255,255,0.92), rgba(255,255,255,0))',
          }}
        />
      </div>
    </div>
  );
}
