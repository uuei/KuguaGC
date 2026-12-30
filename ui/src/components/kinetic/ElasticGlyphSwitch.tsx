import { motion } from 'motion/react';
import { useState } from 'react';
import { cn } from '../../lib/cn';

interface ElasticGlyphSwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  size?: 'sm' | 'md' | 'lg';
  ariaLabel?: string;
  className?: string;
}

/**
 * 1:1 recreation of the top-right elastic `I / O` pill switch from 1.mp4:
 * - Emerald `#0D9173` ON track with crisp `|` glyph on left
 * - Sage `#CBD4D1` OFF track with crisp hollow `O` glyph on right
 * - Spherical ceramic white thumb that horizontally stretches like rubber mid-flight
 */
export function ElasticGlyphSwitch({
  checked,
  onChange,
  size = 'md',
  ariaLabel,
  className,
}: ElasticGlyphSwitchProps) {
  const [stretching, setStretching] = useState(false);

  const dims =
    size === 'lg'
      ? { w: 96, h: 48, pad: 4, thumb: 40, stretch: 52 }
      : size === 'md'
        ? { w: 62, h: 32, pad: 3, thumb: 26, stretch: 34 }
        : { w: 44, h: 24, pad: 3, thumb: 18, stretch: 23 };

  const handleToggle = () => {
    setStretching(true);
    onChange(!checked);
    window.setTimeout(() => setStretching(false), 180);
  };

  return (
    <motion.button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={ariaLabel}
      onClick={(e) => {
        e.stopPropagation();
        handleToggle();
      }}
      whileTap={{ scale: 0.96 }}
      className={cn(
        'relative inline-flex shrink-0 cursor-pointer items-center rounded-full transition-colors duration-300 outline-none',
        className,
      )}
      style={{
        width: dims.w,
        height: dims.h,
        padding: dims.pad,
        backgroundColor: checked ? '#0d9173' : '#cfd7d4',
        boxShadow: checked
          ? 'inset 0 2px 6px rgba(0, 0, 0, 0.14), 0 6px 16px -6px rgba(13, 145, 115, 0.45)'
          : 'inset 0 2px 5px rgba(18, 39, 34, 0.12)',
      }}
    >
      {/* Left `I` Glyph (visible when ON) */}
      <motion.span
        aria-hidden="true"
        animate={{ opacity: checked ? 0.95 : 0, scale: checked ? 1 : 0.6 }}
        transition={{ duration: 0.2 }}
        className="pointer-events-none absolute rounded-full bg-white"
        style={{
          left: dims.w * 0.23,
          width: size === 'lg' ? 2.5 : 2,
          height: dims.h * 0.34,
        }}
      />

      {/* Right `O` Glyph (visible when OFF) */}
      <motion.span
        aria-hidden="true"
        animate={{ opacity: checked ? 0 : 0.92, scale: checked ? 0.6 : 1 }}
        transition={{ duration: 0.2 }}
        className="pointer-events-none absolute rounded-full border-white"
        style={{
          right: dims.w * 0.19,
          width: dims.h * 0.32,
          height: dims.h * 0.32,
          borderWidth: size === 'lg' ? 2.4 : 1.8,
        }}
      />

      {/* Elastic Spherical Ceramic Thumb */}
      <motion.span
        layout
        animate={{
          width: stretching ? dims.stretch : dims.thumb,
        }}
        transition={{
          layout: { type: 'spring', stiffness: 460, damping: 28, mass: 0.8 },
          width: { duration: 0.16, ease: [0.22, 1, 0.36, 1] },
        }}
        className="relative z-[1] block rounded-full"
        style={{
          height: dims.thumb,
          marginLeft: checked ? 'auto' : 0,
          marginRight: checked ? 0 : 'auto',
          background: 'radial-gradient(circle at 35% 28%, #ffffff 0%, #f5f7f5 68%, #e4eae7 100%)',
          boxShadow: '0 4px 10px rgba(18, 39, 34, 0.22), inset 0 1px 1px #ffffff',
        }}
      />
    </motion.button>
  );
}
