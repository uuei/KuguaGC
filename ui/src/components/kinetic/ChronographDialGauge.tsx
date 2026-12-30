import NumberFlow from '@number-flow/react';
import { useId } from 'react';
import { cn } from '../../lib/cn';

interface ChronographDialGaugeProps {
  percent: number;
  subtitle?: string;
  size?: number;
  className?: string;
}

/**
 * 72-tick Swiss Chronograph Dial + NumberFlow odometer gauge with frosted Liquid Glass bezel:
 * - Outer translucent optical rim with 72 precision radial ticks
 * - Recessed sage track `#E5ECE8` + botanical emerald gradient arc (`#2DA685` -> `#0A6B53`)
 * - Crisp hollow white-centered emerald dot riding smoothly on the arc's leading tip
 * - Center rolling NumberFlow digits with rock-steady aligned `%` sign
 */
export function ChronographDialGauge({
  percent,
  subtitle = '',
  size = 204,
  className,
}: ChronographDialGaugeProps) {
  const uid = useId().replace(/:/g, '');
  const clamped = Math.max(0, Math.min(100, percent));
  const cx = size / 2;
  const cy = size / 2;
  const arcR = size * 0.345;
  const tickOuter = size * 0.465;
  const circ = 2 * Math.PI * arcR;
  const dashOffset = circ * (1 - clamped / 100);

  // Leading tip dot position (0% = top -90deg, rotating clockwise)
  const tipAngleRad = ((clamped / 100) * 360 - 90) * (Math.PI / 180);
  const tipX = cx + Math.cos(tipAngleRad) * arcR;
  const tipY = cy + Math.sin(tipAngleRad) * arcR;

  return (
    <div
      className={cn(
        'relative inline-flex shrink-0 items-center justify-center rounded-full border border-white/90 bg-white/80 backdrop-blur-xl shadow-[inset_0_1.5px_1px_rgba(255,255,255,0.96),0_16px_36px_-14px_rgba(18,39,34,0.16)]',
        className,
      )}
      style={{ width: size, height: size }}
    >
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} className="overflow-visible">
        <defs>
          <linearGradient id={`dial-${uid}`} x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stopColor="#31b290" />
            <stop offset="55%" stopColor="#0e8d6f" />
            <stop offset="100%" stopColor="#0a5f49" />
          </linearGradient>
        </defs>

        {/* Subtle Outer Bezel Ring */}
        <circle
          cx={cx}
          cy={cy}
          r={size * 0.492}
          fill="none"
          stroke="rgba(18,39,34,0.06)"
          strokeWidth="1"
        />

        {/* 72 Swiss Chronograph Radial Ticks */}
        <g>
          {Array.from({ length: 72 }).map((_, i) => {
            const angle = (i * 5 - 90) * (Math.PI / 180);
            const major = i % 6 === 0;
            const len = major ? size * 0.048 : size * 0.026;
            const r1 = tickOuter - len;
            const r2 = tickOuter;
            const activeTick = (i / 72) * 100 <= clamped;
            return (
              <line
                key={i}
                x1={cx + Math.cos(angle) * r1}
                y1={cy + Math.sin(angle) * r1}
                x2={cx + Math.cos(angle) * r2}
                y2={cy + Math.sin(angle) * r2}
                stroke={major ? '#17362e' : activeTick ? '#4f7c6f' : '#b2beb9'}
                strokeWidth={major ? 1.5 : 1}
                strokeLinecap="round"
              />
            );
          })}
        </g>

        {/* Recessed Track */}
        <circle
          cx={cx}
          cy={cy}
          r={arcR}
          fill="none"
          stroke="#e5ece8"
          strokeWidth={size * 0.062}
        />

        {/* Botanical Emerald Progress Arc */}
        <circle
          cx={cx}
          cy={cy}
          r={arcR}
          fill="none"
          stroke={`url(#dial-${uid})`}
          strokeWidth={size * 0.062}
          strokeLinecap="round"
          strokeDasharray={circ}
          strokeDashoffset={dashOffset}
          transform={`rotate(-90 ${cx} ${cy})`}
          style={{ transition: 'stroke-dashoffset 620ms var(--ease-liquid)' }}
        />

        {/* Hollow White-Filled Tip Marker Cap */}
        <g
          style={{
            transform: `translate(${tipX}px, ${tipY}px)`,
            transition: 'transform 620ms var(--ease-liquid)',
          }}
        >
          <circle cx="0" cy="0" r={size * 0.036} fill="#ffffff" stroke="#0c785c" strokeWidth="3.2" />
        </g>
      </svg>

      {/* Center Odometer Readout */}
      <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center">
        <div
          className="tabular-nums flex items-baseline font-bold tracking-[-0.03em] text-[#122722]"
          style={{ fontSize: size * 0.21 }}
        >
          <NumberFlow
            value={Math.round(clamped)}
            transformTiming={{ duration: 540, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }}
            spinTiming={{ duration: 540, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' }}
          />
          <span
            className="ml-0.5 font-semibold text-[#122722]"
            style={{ fontSize: size * 0.105 }}
          >
            %
          </span>
        </div>
        <span className="mt-0.5 text-[11px] font-medium tracking-wide text-[#758881]">
          {subtitle}
        </span>
      </div>
    </div>
  );
}
