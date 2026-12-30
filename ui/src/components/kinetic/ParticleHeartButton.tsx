import { motion } from 'motion/react';
import { useState } from 'react';
import { cn } from '../../lib/cn';

interface ParticleHeartButtonProps {
  active?: boolean;
  onClick?: () => void;
  title?: string;
  className?: string;
}

const PARTICLES = [
  { angle: -90, color: '#e5493a', dist: 24, r: 3.5 },
  { angle: -52, color: '#f59e0b', dist: 26, r: 3 },
  { angle: -18, color: '#0d9173', dist: 23, r: 2.5 },
  { angle: 18, color: '#e5493a', dist: 25, r: 3 },
  { angle: 55, color: '#eb723f', dist: 22, r: 2.5 },
  { angle: 125, color: '#0d9173', dist: 23, r: 2.5 },
  { angle: 162, color: '#f59e0b', dist: 25, r: 3 },
  { angle: 205, color: '#e5493a', dist: 24, r: 3 },
  { angle: 235, color: '#eb723f', dist: 26, r: 2.5 },
];

/**
 * 1:1 recreation of the top-right ceramic heart particle-burst button from 1.mp4 (00:01):
 * pops from deep pine `#122722` to vibrant coral `#E5493A` with radial burst particles.
 */
export function ParticleHeartButton({
  active: controlled,
  onClick,
  title,
  className,
}: ParticleHeartButtonProps) {
  const [internal, setInternal] = useState(false);
  const [burstKey, setBurstKey] = useState(0);
  const isLiked = controlled ?? internal;

  const handleClick = () => {
    const next = !isLiked;
    if (controlled === undefined) setInternal(next);
    if (next) setBurstKey((k) => k + 1);
    onClick?.();
  };

  return (
    <motion.button
      type="button"
      onClick={handleClick}
      title={title}
      whileTap={{ scale: 0.9 }}
      className={cn(
        'relative flex h-12 w-12 shrink-0 cursor-pointer items-center justify-center rounded-full bg-[#fcfcfa] shadow-[0_10px_24px_-8px_rgba(18,39,34,0.14),inset_0_1px_0_#ffffff] outline-none',
        className,
      )}
    >
      {/* Radial Burst Dots */}
      {burstKey > 0 &&
        PARTICLES.map((p, idx) => {
          const rad = (p.angle * Math.PI) / 180;
          const tx = Math.cos(rad) * p.dist;
          const ty = Math.sin(rad) * p.dist;
          return (
            <motion.span
              key={`${burstKey}-${idx}`}
              aria-hidden="true"
              initial={{ x: 0, y: 0, scale: 0.2, opacity: 1 }}
              animate={{ x: tx, y: ty, scale: [1.1, 0.9, 0], opacity: [1, 1, 0] }}
              transition={{ duration: 0.56, ease: [0.22, 1, 0.36, 1] }}
              className="pointer-events-none absolute rounded-full"
              style={{ width: p.r * 2, height: p.r * 2, backgroundColor: p.color }}
            />
          );
        })}

      <motion.svg
        width="20"
        height="20"
        viewBox="0 0 24 24"
        animate={
          isLiked
            ? { scale: [1, 1.32, 0.92, 1.06, 1], fill: '#e5493a' }
            : { scale: 1, fill: '#122722' }
        }
        transition={{ duration: 0.44, ease: [0.22, 1, 0.36, 1] }}
      >
        <path d="M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z" />
      </motion.svg>
    </motion.button>
  );
}
