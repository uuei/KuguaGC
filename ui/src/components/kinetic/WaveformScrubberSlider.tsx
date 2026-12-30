import { type PointerEvent as ReactPointerEvent, useRef, useState } from 'react';
import { cn } from '../../lib/cn';

interface WaveformScrubberSliderProps {
  value: number;
  min?: number;
  max?: number;
  onChange: (next: number) => void;
  label?: string;
  unit?: string;
  className?: string;
}

const BARS = 36;

/**
 * 1:1 recreation of the tactile acoustic-ruler waveform scrubber at the bottom-center of 1.mp4:
 * - 36 crisp vertical bars colored deep emerald left of thumb and muted sage right of thumb
 * - Real-time Gaussian wave magnification lifts bars smoothly right under the draggable dark-pine `[|]` thumb
 */
export function WaveformScrubberSlider({
  value,
  min = 55,
  max = 95,
  onChange,
  label,
  unit = '%',
  className,
}: WaveformScrubberSliderProps) {
  const trackRef = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);

  const ratio = Math.max(0, Math.min(1, (value - min) / Math.max(1, max - min)));

  const updateFromClientX = (clientX: number) => {
    if (!trackRef.current) return;
    const rect = trackRef.current.getBoundingClientRect();
    const r = Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
    onChange(Math.round(min + r * (max - min)));
  };

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragging(true);
    updateFromClientX(e.clientX);
  };

  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    updateFromClientX(e.clientX);
  };

  return (
    <div className={cn('space-y-1.5 select-none', className)}>
      {label && (
        <div className="flex items-center justify-between text-[11.5px] font-medium text-[#5c716a]">
          <span>{label}</span>
          <span className="tabular-nums font-mono font-semibold text-[#0d8a6b]">
            {value}
            {unit}
          </span>
        </div>
      )}

      <div
        ref={trackRef}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={() => setDragging(false)}
        onPointerCancel={() => setDragging(false)}
        className="relative flex h-14 cursor-ew-resize touch-none items-center justify-between px-1"
      >
        {Array.from({ length: BARS }).map((_, idx) => {
          const pos = idx / (BARS - 1);
          const dist = Math.abs(pos - ratio);
          // Smooth Gaussian acoustic envelope rising sharply right around the draggable thumb
          const magnet = Math.exp(-(dist * dist) / 0.0105);
          const baseRipple = 0.25 + 0.16 * Math.abs(Math.sin(idx * 0.9));
          const heightPx = Math.round(13 + baseRipple * 18 + magnet * 28);
          const isLeft = pos <= ratio;

          return (
            <span
              key={idx}
              className="block w-[3px] rounded-full transition-[height,background-color] duration-150"
              style={{
                height: heightPx,
                backgroundColor: isLeft ? '#0d8a6b' : '#b7c2bd',
                opacity: isLeft ? 0.94 : 0.8,
              }}
            />
          );
        })}

        {/* Draggable Dark Pine Capsule Thumb `[|]` */}
        <div
          className="pointer-events-none absolute top-1/2 flex h-11 w-[17px] -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-[#122722] shadow-[0_8px_18px_rgba(18,39,34,0.36)] transition-[transform] duration-150"
          style={{
            left: `${ratio * 100}%`,
            transform: `translate(-50%, -50%) scale(${dragging ? 1.12 : 1})`,
          }}
        >
          <span className="h-4 w-[2px] rounded-full bg-white/95" />
        </div>
      </div>
    </div>
  );
}
