import { useEffect, useRef } from 'react';
import type { UiTheme } from '../types/api';

type Spark = { x: number; y: number; angle: number; t0: number; color: string };

const sparkQueue: Spark[] = [];

export function fireClickSpark(x: number, y: number, theme: UiTheme) {
  const color = theme === 'light' ? '#0284C7' : '#7DD3FC';
  const now = performance.now();
  for (let i = 0; i < 8; i++) {
    sparkQueue.push({ x, y, angle: (Math.PI * 2 * i) / 8, t0: now, color });
  }
}

/**
 * Generates the real rounded-rect SDF displacement map (inspired by rdev/liquid-glass-react)
 * and renders the hidden SVG RGB chromatic-aberration refraction filter `#liquid-glass-lens`,
 * plus the 60fps dual-theme luminous Aurora Silk backdrop and ClickSpark burst canvas.
 */
export function LiquidGlassBackdrop({
  theme,
  lite,
}: {
  theme: UiTheme;
  lite: boolean;
}) {
  const dispRef = useRef<SVGFEImageElement | null>(null);
  const auroraRef = useRef<HTMLCanvasElement | null>(null);
  const sparkRef = useRef<HTMLCanvasElement | null>(null);
  const themeRef = useRef<UiTheme>(theme);
  const liteRef = useRef<boolean>(lite);
  themeRef.current = theme;
  liteRef.current = lite;

  // 1. Build SDF displacement map once for SVG feDisplacementMap
  useEffect(() => {
    const W = 220;
    const H = 64;
    const cvs = document.createElement('canvas');
    cvs.width = W;
    cvs.height = H;
    const ctx = cvs.getContext('2d');
    if (!ctx) return;
    const img = ctx.createImageData(W, H);
    const d = img.data;
    const smoothStep = (a: number, b: number, t: number) => {
      const clamped = Math.max(0, Math.min(1, (t - a) / (b - a)));
      return clamped * clamped * (3 - 2 * clamped);
    };
    const roundedRectSDF = (x: number, y: number, w: number, h: number, r: number) => {
      const qx = Math.abs(x) - w + r;
      const qy = Math.abs(y) - h + r;
      return Math.min(Math.max(qx, qy), 0) + Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) - r;
    };

    const raw: number[] = [];
    let maxScale = 0.0001;
    for (let y = 0; y < H; y++) {
      for (let x = 0; x < W; x++) {
        const ix = x / W - 0.5;
        const iy = y / H - 0.5;
        const dist = roundedRectSDF(ix, iy, 0.34, 0.22, 0.56);
        const disp = smoothStep(0.84, 0, dist - 0.14);
        const scaled = smoothStep(0, 1, disp);
        const dx = ix * scaled - ix;
        const dy = iy * scaled - iy;
        maxScale = Math.max(maxScale, Math.abs(dx), Math.abs(dy));
        raw.push(dx, dy);
      }
    }
    let p = 0;
    for (let i = 0; i < d.length; i += 4) {
      const r = raw[p++] / maxScale + 0.5;
      const g = raw[p++] / maxScale + 0.5;
      d[i] = Math.max(0, Math.min(255, r * 255));
      d[i + 1] = Math.max(0, Math.min(255, g * 255));
      d[i + 2] = 0;
      d[i + 3] = 255;
    }
    ctx.putImageData(img, 0, 0);
    dispRef.current?.setAttribute('href', cvs.toDataURL());
  }, []);

  // 2. React Bits: Luminous Dual-Theme Aurora Silk Canvas (auto-pauses when hidden to save GPU!)
  useEffect(() => {
    const canvas = auroraRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    let w = (canvas.width = window.innerWidth);
    let h = (canvas.height = window.innerHeight);
    const onResize = () => {
      w = canvas.width = window.innerWidth;
      h = canvas.height = window.innerHeight;
    };
    window.addEventListener('resize', onResize);

    const darkOrbs = [
      { bx: 0.16, by: 0.22, r: 0.54, col: 'rgba(14, 165, 233, 0.34)', sx: 0.16, sy: 0.12, ph: 0 },
      { bx: 0.78, by: 0.20, r: 0.50, col: 'rgba(16, 185, 129, 0.26)', sx: 0.13, sy: 0.18, ph: 2.1 },
      { bx: 0.50, by: 0.80, r: 0.56, col: 'rgba(99, 102, 241, 0.28)', sx: 0.15, sy: 0.11, ph: 4.0 },
      { bx: 0.86, by: 0.76, r: 0.42, col: 'rgba(56, 189, 248, 0.22)', sx: 0.19, sy: 0.14, ph: 5.1 },
    ];
    const lightOrbs = [
      { bx: 0.16, by: 0.18, r: 0.56, col: 'rgba(56, 189, 248, 0.38)', sx: 0.16, sy: 0.12, ph: 0 },
      { bx: 0.80, by: 0.22, r: 0.52, col: 'rgba(129, 140, 248, 0.34)', sx: 0.14, sy: 0.17, ph: 2.2 },
      { bx: 0.52, by: 0.84, r: 0.55, col: 'rgba(52, 211, 153, 0.30)', sx: 0.15, sy: 0.12, ph: 4.1 },
      { bx: 0.86, by: 0.78, r: 0.44, col: 'rgba(244, 114, 182, 0.22)', sx: 0.18, sy: 0.14, ph: 5.3 },
    ];

    let raf = 0;
    let lastDraw = 0;
    const tick = (ts: number) => {
      raf = requestAnimationFrame(tick);
      if (document.hidden) return;
      if (liteRef.current && ts - lastDraw < 120) return;
      lastDraw = ts;

      const t = ts * 0.00055;
      const isLight = themeRef.current === 'light';
      ctx.clearRect(0, 0, w, h);
      ctx.fillStyle = isLight ? '#EBF2FC' : '#040812';
      ctx.fillRect(0, 0, w, h);

      const orbs = isLight ? lightOrbs : darkOrbs;
      for (const o of orbs) {
        const cx = (o.bx + Math.sin(t * o.sx + o.ph) * 0.09) * w;
        const cy = (o.by + Math.cos(t * o.sy + o.ph) * 0.09) * h;
        const rad = o.r * Math.max(w, h);
        const g = ctx.createRadialGradient(cx, cy, 0, cx, cy, rad);
        g.addColorStop(0, o.col);
        g.addColorStop(1, 'rgba(0,0,0,0)');
        ctx.fillStyle = g;
        ctx.fillRect(0, 0, w, h);
      }
    };
    raf = requestAnimationFrame(tick);

    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener('resize', onResize);
    };
  }, []);

  // 3. React Bits: ClickSpark 8-ray micro-burst loop
  useEffect(() => {
    const canvas = sparkRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const resize = () => {
      canvas.width = window.innerWidth;
      canvas.height = window.innerHeight;
    };
    resize();
    window.addEventListener('resize', resize);

    let raf = 0;
    const loop = (now: number) => {
      raf = requestAnimationFrame(loop);
      if (sparkQueue.length === 0) return;
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      for (let i = sparkQueue.length - 1; i >= 0; i--) {
        const s = sparkQueue[i];
        const p = (now - s.t0) / 420;
        if (p >= 1) {
          sparkQueue.splice(i, 1);
          continue;
        }
        const e = 1 - Math.pow(1 - p, 3);
        const dist = e * 28;
        const len = 11 * (1 - e);
        ctx.strokeStyle = s.color;
        ctx.globalAlpha = 1 - p;
        ctx.lineWidth = 2.2;
        ctx.lineCap = 'round';
        ctx.beginPath();
        ctx.moveTo(s.x + Math.cos(s.angle) * dist, s.y + Math.sin(s.angle) * dist);
        ctx.lineTo(
          s.x + Math.cos(s.angle) * (dist + len),
          s.y + Math.sin(s.angle) * (dist + len),
        );
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
      if (sparkQueue.length === 0) {
        ctx.clearRect(0, 0, canvas.width, canvas.height);
      }
    };
    raf = requestAnimationFrame(loop);

    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener('resize', resize);
    };
  }, []);

  // 4. Global Magic UI Cursor Spotlight tracking
  useEffect(() => {
    const onMove = (e: PointerEvent) => {
      document.querySelectorAll<HTMLElement>('.liquid-glass').forEach((card) => {
        const r = card.getBoundingClientRect();
        card.style.setProperty('--mx', `${e.clientX - r.left}px`);
        card.style.setProperty('--my', `${e.clientY - r.top}px`);
      });
    };
    window.addEventListener('pointermove', onMove, { passive: true });
    return () => window.removeEventListener('pointermove', onMove);
  }, []);

  return (
    <>
      <svg width="0" height="0" style={{ position: 'absolute', pointerEvents: 'none' }} aria-hidden="true">
        <defs>
          <filter id="liquid-glass-lens" x="-25%" y="-25%" width="150%" height="150%" colorInterpolationFilters="sRGB">
            <feImage ref={dispRef} x="0" y="0" width="100%" height="100%" preserveAspectRatio="none" result="DISP_MAP" />
            <feDisplacementMap in="SourceGraphic" in2="DISP_MAP" scale="32" xChannelSelector="R" yChannelSelector="G" result="R_DISP" />
            <feColorMatrix in="R_DISP" type="matrix" values="1 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 0 1 0" result="R_CH" />
            <feDisplacementMap in="SourceGraphic" in2="DISP_MAP" scale="26" xChannelSelector="R" yChannelSelector="G" result="G_DISP" />
            <feColorMatrix in="G_DISP" type="matrix" values="0 0 0 0 0  0 1 0 0 0  0 0 0 0 0  0 0 0 1 0" result="G_CH" />
            <feDisplacementMap in="SourceGraphic" in2="DISP_MAP" scale="20" xChannelSelector="R" yChannelSelector="G" result="B_DISP" />
            <feColorMatrix in="B_DISP" type="matrix" values="0 0 0 0 0  0 0 0 0 0  0 0 1 0 0  0 0 0 1 0" result="B_CH" />
            <feBlend in="G_CH" in2="B_CH" mode="screen" result="GB" />
            <feBlend in="R_CH" in2="GB" mode="screen" result="RGB" />
            <feGaussianBlur in="RGB" stdDeviation="0.35" />
          </filter>
        </defs>
      </svg>
      <canvas ref={auroraRef} className="fixed inset-0 w-full h-full z-0 pointer-events-none" />
      <canvas ref={sparkRef} className="fixed inset-0 w-full h-full z-[90] pointer-events-none" />
    </>
  );
}
