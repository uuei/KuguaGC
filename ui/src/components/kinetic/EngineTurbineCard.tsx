import { Pause, Play, SkipBack, SkipForward } from 'lucide-react';
import { motion } from 'motion/react';
import { cn } from '../../lib/cn';

interface EngineTurbineCardProps {
  active: boolean;
  label: string;
  sublabel: string;
  onToggle: () => void;
  onPrevMode?: () => void;
  onNextMode?: () => void;
  className?: string;
}

const EQ_BARS = 32;

/**
 * 1:1 recreation of the bottom-left `#132D27` deep pine hardware turbine / media bar from 1.mp4:
 * - Continuously spinning grooved turbine disc with persimmon `#EB7842` glowing core
 * - Crisp ceramic white central Play/Pause guardian toggle flanked by mode step icons
 * - Animated 32-bar live emerald/mint telemetry equalizer waveform
 */
export function EngineTurbineCard({
  active,
  label,
  sublabel,
  onToggle,
  onPrevMode,
  onNextMode,
  className,
}: EngineTurbineCardProps) {
  return (
    <div
      className={cn(
        'flex items-center gap-5 rounded-[24px] bg-[#132d27] px-5 py-5 text-[#fcfcfa] shadow-[0_16px_36px_-12px_rgba(18,39,34,0.34)]',
        className,
      )}
    >
      {/* Spinning Machined Grooved Disc with Persimmon Core */}
      <motion.div
        animate={{ rotate: active ? 360 : 0 }}
        transition={
          active
            ? { duration: 6.4, repeat: Infinity, ease: 'linear' }
            : { duration: 0.6, ease: 'easeOut' }
        }
        className="relative flex h-[86px] w-[86px] shrink-0 items-center justify-center rounded-full"
        style={{
          background:
            'repeating-radial-gradient(circle at center, #0d211c 0px, #0d211c 2px, #193830 2.6px, #193830 4.2px)',
          boxShadow: 'inset 0 0 0 1px rgba(255,255,255,0.08), 0 10px 22px rgba(0,0,0,0.36)',
        }}
      >
        {/* Subtle vinyl specular wedge */}
        <span
          aria-hidden="true"
          className="pointer-events-none absolute inset-0 rounded-full opacity-25"
          style={{
            background:
              'conic-gradient(from 40deg, transparent 0deg, rgba(255,255,255,0.45) 35deg, transparent 85deg, transparent 220deg, rgba(255,255,255,0.28) 260deg, transparent 310deg)',
          }}
        />
        {/* Persimmon Hub */}
        <span className="relative flex h-8 w-8 items-center justify-center rounded-full bg-[#eb7842] shadow-[0_0_14px_rgba(235,120,66,0.48)]">
          <span className="h-2.5 w-2.5 rounded-full bg-[#132d27]" />
        </span>
      </motion.div>

      {/* Right: Centered 1.mp4 Transport Controls + Live Telemetry Equalizer */}
      <div className="min-w-0 flex-1 space-y-2.5">
        <div className="flex items-center justify-center gap-5">
          <button
            type="button"
            onClick={onPrevMode}
            title={sublabel}
            aria-label="Previous mode"
            className="flex h-8 w-8 cursor-pointer items-center justify-center rounded-full text-emerald-100/80 transition-colors hover:bg-white/10 hover:text-white"
          >
            <SkipBack className="h-4 w-4 fill-current" />
          </button>

          <motion.button
            type="button"
            whileTap={{ scale: 0.9 }}
            onClick={onToggle}
            title={label}
            aria-label={active ? 'Pause EcoQoS' : 'Start EcoQoS'}
            className="flex h-12 w-12 cursor-pointer items-center justify-center rounded-full bg-[#fcfcfa] text-[#132d27] shadow-[0_6px_18px_rgba(0,0,0,0.32)]"
          >
            {active ? (
              <Pause className="h-5 w-5 fill-current" />
            ) : (
              <Play className="ml-0.5 h-5 w-5 fill-current" />
            )}
          </motion.button>

          <button
            type="button"
            onClick={onNextMode}
            title={sublabel}
            aria-label="Next mode"
            className="flex h-8 w-8 cursor-pointer items-center justify-center rounded-full text-emerald-100/80 transition-colors hover:bg-white/10 hover:text-white"
          >
            <SkipForward className="h-4 w-4 fill-current" />
          </button>
        </div>

        {/* 32-Bar Live Animated Equalizer Waveform */}
        <div className="flex h-6 items-center justify-between gap-[2px]">
          {Array.from({ length: EQ_BARS }).map((_, idx) => {
            const isLit = idx < (active ? 14 : 6);
            const h1 = 4 + Math.round(Math.abs(Math.sin(idx * 0.72)) * 16);
            const h2 = 4 + Math.round(Math.abs(Math.cos(idx * 1.15)) * 18);
            return (
              <motion.span
                key={idx}
                animate={
                  active
                    ? { height: [h1, h2, Math.max(4, Math.round(h1 * 0.65)), h1] }
                    : { height: Math.max(4, Math.round(h1 * 0.45)) }
                }
                transition={
                  active
                    ? {
                        duration: 1.15 + (idx % 5) * 0.16,
                        repeat: Infinity,
                        ease: 'easeInOut',
                      }
                    : { duration: 0.35 }
                }
                className="block w-[2px] rounded-full"
                style={{
                  backgroundColor: isLit ? '#b7f5d8' : 'rgba(183, 245, 216, 0.25)',
                }}
              />
            );
          })}
        </div>

        <div className="flex items-center justify-between font-mono text-[10.5px] text-emerald-100/65">
          <span className="truncate">{label}</span>
          <span className="shrink-0">{sublabel}</span>
        </div>
      </div>
    </div>
  );
}
