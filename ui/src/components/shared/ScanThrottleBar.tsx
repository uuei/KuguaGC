import NumberFlow from '@number-flow/react';
import { Gauge, Pause, Play, Square } from 'lucide-react';
import { formatBytes } from '../../lib/bridge';
import type { Language, ScanIntensity, ScanProgress } from '../../types/api';
import { SegmentedTabs } from '../motion/SegmentedTabs';
import { ActionButton } from '../ui/ActionButton';

interface ScanThrottleBarProps {
  id: string;
  lang: Language;
  intensity: ScanIntensity;
  onIntensityChange: (intensity: ScanIntensity) => void;
  scanning: boolean;
  progress: ScanProgress | null;
  onPauseResume: () => void;
  onCancel: () => void;
  compact?: boolean;
}

export function ScanThrottleBar({
  id,
  lang,
  intensity,
  onIntensityChange,
  scanning,
  progress,
  onPauseResume,
  onCancel,
  compact = false,
}: ScanThrottleBarProps) {
  const isZh = lang !== 'en_us';
  const pct =
    progress && progress.total_rules > 0
      ? Math.min(100, Math.round((progress.completed_rules / progress.total_rules) * 100))
      : scanning
        ? 42
        : 0;

  return (
    <div className="space-y-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <span className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-[var(--ink-3)]">
            <Gauge className="h-3.5 w-3.5 text-[var(--accent-bright)]" />
            {isZh ? '扫描档位' : 'Throttle'}
          </span>
          <SegmentedTabs<ScanIntensity>
            id={id}
            size="sm"
            value={intensity}
            onChange={onIntensityChange}
            options={[
              { value: 'quiet', label: isZh ? '低扰静音' : 'Quiet' },
              { value: 'balanced', label: isZh ? '标准平衡' : 'Balanced' },
              { value: 'turbo', label: isZh ? '极速全核' : 'Turbo' },
            ]}
          />
          {!compact && (
            <span className="font-mono text-[11px] text-[var(--ink-3)]">
              {intensity === 'quiet'
                ? isZh
                  ? '1 线程 · 低 I/O 优先 · 时间片平滑节流'
                  : '1 thread · Low I/O · Time-sliced'
                : intensity === 'balanced'
                  ? isZh
                    ? '4 线程并行 · 前台无感'
                    : '4 threads parallel'
                  : isZh
                    ? '75% 核心并行 · NVMe 高速'
                    : '75% cores parallel · NVMe burst'}
            </span>
          )}
        </div>

        {scanning && (
          <div className="flex items-center gap-1.5">
            <ActionButton
              size="xs"
              variant="subtle"
              icon={progress?.paused ? <Play className="h-3 w-3" /> : <Pause className="h-3 w-3" />}
              onClick={onPauseResume}
            >
              {progress?.paused ? (isZh ? '继续' : 'Resume') : isZh ? '暂停' : 'Pause'}
            </ActionButton>
            <ActionButton
              size="xs"
              variant="danger"
              icon={<Square className="h-3 w-3 fill-current" />}
              onClick={onCancel}
            >
              {isZh ? '立即停止' : 'Stop'}
            </ActionButton>
          </div>
        )}
      </div>

      {scanning && progress && (
        <div className="space-y-1.5">
          <div className="flex items-center justify-between gap-3 text-[11.5px] text-[var(--ink-2)]">
            <span className="truncate">
              {progress.paused
                ? isZh
                  ? '已暂停扫描'
                  : 'Scan paused'
                : isZh
                  ? progress.current_label_zh || '正在扫描...'
                  : progress.current_label_en || 'Scanning...'}
              {progress.current_path ? (
                <span className="ml-2 font-mono text-[10.5px] text-[var(--ink-3)]">
                  {progress.current_path}
                </span>
              ) : null}
            </span>
            <span className="tabular-nums shrink-0 font-mono text-[11px] font-medium text-[var(--accent-bright)]">
              <NumberFlow value={progress.files_scanned} /> {isZh ? '文件' : 'files'} ·{' '}
              {formatBytes(progress.bytes_found)}
            </span>
          </div>
          <div className="h-[4px] w-full overflow-hidden rounded-full bg-[var(--bg-track)]">
            <div
              className={`h-full rounded-full bg-[var(--accent)] transition-[width] duration-300 ${
                progress.paused ? 'opacity-45' : 'qc-shimmer'
              }`}
              style={{ width: `${Math.max(10, pct)}%` }}
            />
          </div>
        </div>
      )}
    </div>
  );
}
