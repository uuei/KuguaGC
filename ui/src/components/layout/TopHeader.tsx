import { Download, Minus, Square, X, Zap } from 'lucide-react';
import { useState } from 'react';
import { getStrings } from '../../lib/i18n';
import { useKuguaStore } from '../../stores/useKuguaStore';
import { SegmentedTabs } from '../motion/SegmentedTabs';
import { ActionButton } from '../ui/ActionButton';

export type TimeRange = '24h' | '7d' | '30d';

interface TopHeaderProps {
  timeRange: TimeRange;
  onTimeRangeChange: (next: TimeRange) => void;
}

/**
 * Integrated architectural top bar:
 * Breadcrumb + Live indicator on left; optional one-click update badge, timeframe pill,
 * 3-theme switcher, stark primary Quick Trim CTA, and crisp Win11 frameless controls on right.
 */
export function TopHeader({ timeRange, onTimeRangeChange }: TopHeaderProps) {
  const activeTab = useKuguaStore((s) => s.activeTab);
  const config = useKuguaStore((s) => s.config);
  const status = useKuguaStore((s) => s.status);
  const updateState = useKuguaStore((s) => s.updateState);
  const patchConfig = useKuguaStore((s) => s.patchConfig);
  const trimMemory = useKuguaStore((s) => s.trimMemory);
  const setActiveTab = useKuguaStore((s) => s.setActiveTab);
  const downloadAndInstallUpdate = useKuguaStore((s) => s.downloadAndInstallUpdate);
  const windowAction = useKuguaStore((s) => s.windowAction);

  const [quickState, setQuickState] = useState<'idle' | 'loading' | 'done'>('idle');

  const lang = config?.language ?? 'zh_cn';
  const isZh = lang !== 'en_us';
  const theme = config?.theme ?? 'dark';
  const strings = getStrings(lang);

  const handleQuickTrim = async () => {
    setQuickState('loading');
    const r = await trimMemory(config?.memory.mode ?? 'gentle', false);
    setQuickState(r ? 'done' : 'idle');
    window.setTimeout(() => setQuickState('idle'), 1500);
  };

  return (
    <header
      onMouseDown={(e) => {
        if (e.button === 0 && !(e.target as HTMLElement).closest('button, input')) {
          void windowAction('drag');
        }
      }}
      onDoubleClick={(e) => {
        if (!(e.target as HTMLElement).closest('button, input')) {
          void windowAction('toggle_maximize');
        }
      }}
      className="flex h-12 shrink-0 items-center justify-between border-b border-[var(--line)] bg-[var(--bg-canvas)] px-5"
    >
      {/* Left: Breadcrumb + Live Pill + Updated Status */}
      <div className="flex min-w-0 items-center gap-2.5 text-[12.5px]">
        <span className="text-[var(--ink-3)]">KuguaGC</span>
        <span className="text-[var(--ink-muted)]">/</span>
        <span className="font-semibold text-[var(--ink-1)]">{strings.nav[activeTab].label}</span>

        <span className="ml-1 inline-flex items-center gap-1.5 rounded-[6px] border border-[var(--line)] bg-[var(--bg-panel)] px-2 py-0.5 text-[11px] font-medium text-[var(--ink-2)]">
          <span className="h-1.5 w-1.5 rounded-full bg-[var(--ok)]" />
          <span>{status?.etw_active ? 'ETW Live' : 'Live'}</span>
        </span>

        <span className="hidden font-mono text-[11px] text-[var(--ink-3)] sm:inline">
          {isZh ? '实时 3s 同步' : 'Synced 3s ago'}
        </span>
      </div>

      {/* Right: Update Pill + Range Switcher + Theme + Stark CTA + Native Win11 Controls */}
      <div className="flex items-center gap-2">
        {updateState.state === 'available' && (
          <button
            type="button"
            onClick={() => {
              setActiveTab('settings');
              if (updateState.release.can_auto_install) {
                void downloadAndInstallUpdate();
              }
            }}
            className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-[7px] border border-[var(--ok-border)] bg-[var(--ok-dim)] px-2.5 text-[11.5px] font-semibold text-[var(--ok)] transition-opacity hover:opacity-90"
          >
            <Download className="h-3 w-3" />
            <span>
              {isZh ? `更新 ${updateState.release.tag_name}` : `Update ${updateState.release.tag_name}`}
            </span>
          </button>
        )}

        {activeTab === 'dashboard' && theme !== 'jade' && (
          <SegmentedTabs<TimeRange>
            id="top-range"
            size="sm"
            value={timeRange}
            onChange={onTimeRangeChange}
            options={[
              { value: '24h', label: '24h' },
              { value: '7d', label: '7d' },
              { value: '30d', label: '30d' },
            ]}
          />
        )}

        <SegmentedTabs<'dark' | 'light' | 'jade'>
          id="top-theme"
          size="sm"
          value={theme}
          onChange={(next) => void patchConfig((c) => ({ ...c, theme: next }), true)}
          options={[
            { value: 'dark', label: isZh ? '碳素' : 'Dark' },
            { value: 'light', label: isZh ? '纸感' : 'Light' },
            { value: 'jade', label: isZh ? '翡翠' : 'Jade' },
          ]}
        />

        {/* Stark High-Contrast Primary CTA (exact Quarra Labs "New job") */}
        <ActionButton
          variant="stark"
          size="sm"
          state={quickState}
          icon={<Zap className="h-3.5 w-3.5" />}
          onClick={() => void handleQuickTrim()}
        >
          {isZh ? '一键瘦身' : 'Quick Trim'}
        </ActionButton>

        {/* Win11 Frameless Controls */}
        <div className="ml-1 flex items-center border-l border-[var(--line)] pl-2">
          <button
            type="button"
            onClick={() => void windowAction('minimize')}
            aria-label="Minimize"
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[5px] text-[var(--ink-3)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => void windowAction('toggle_maximize')}
            aria-label="Maximize"
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[5px] text-[var(--ink-3)] transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--ink-1)]"
          >
            <Square className="h-3 w-3" />
          </button>
          <button
            type="button"
            onClick={() => void windowAction('close_to_tray')}
            aria-label="Hide to Tray"
            title={isZh ? '隐藏至托盘（右键托盘或任务栏关闭可完全退出）' : 'Hide to tray'}
            className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-[5px] text-[var(--ink-3)] transition-colors hover:bg-[var(--danger-dim)] hover:text-[var(--danger)]"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </header>
  );
}
