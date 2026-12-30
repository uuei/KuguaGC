import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronUp,
  Download,
  ExternalLink,
  FolderPlus,
  Loader2,
  Minus,
  Plus,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  X,
} from 'lucide-react';
import { useState } from 'react';
import { LiveDotEasingCard } from '../components/kinetic/LiveDotEasingCard';
import { BezierEditor } from '../components/motion/BezierEditor';
import { SegmentedTabs } from '../components/motion/SegmentedTabs';
import { SpringSwitch } from '../components/motion/SpringSwitch';
import { ActionButton } from '../components/ui/ActionButton';
import { formatBytes } from '../lib/bridge';
import { useKuguaStore } from '../stores/useKuguaStore';
import type { Language, ScanIntensity, UiMode, UiTheme } from '../types/api';

export function SettingsPage() {
  const status = useKuguaStore((s) => s.status);
  const config = useKuguaStore((s) => s.config);
  const updateState = useKuguaStore((s) => s.updateState);

  const patchConfig = useKuguaStore((s) => s.patchConfig);
  const saveConfig = useKuguaStore((s) => s.saveConfig);
  const recoverFailClosed = useKuguaStore((s) => s.recoverFailClosed);
  const pickFolder = useKuguaStore((s) => s.pickFolder);
  const checkUpdates = useKuguaStore((s) => s.checkUpdates);
  const downloadAndInstallUpdate = useKuguaStore((s) => s.downloadAndInstallUpdate);
  const cancelUpdateDownload = useKuguaStore((s) => s.cancelUpdateDownload);
  const openReleaseUrl = useKuguaStore((s) => s.openReleaseUrl);

  const [newWhitelist, setNewWhitelist] = useState('');
  const [saveState, setSaveState] = useState<'idle' | 'loading' | 'done'>('idle');
  const [bezierOpen, setBezierOpen] = useState(false);

  if (!config) return null;

  const lang = config.language;
  const isZh = lang !== 'en_us';
  const bezier = config.bezier_easing;
  const threshold = config.memory.high_watermark_percent;
  const cooldown = config.memory.cooldown_seconds;
  const thresholdPct = ((threshold - 55) / 40) * 100;

  const handleSaveAll = async () => {
    setSaveState('loading');
    await saveConfig(config);
    setSaveState('done');
    window.setTimeout(() => setSaveState('idle'), 1400);
  };

  const handleAddWhitelist = () => {
    const val = newWhitelist.trim();
    if (!val) return;
    if (val.includes('\\') || val.includes('/')) {
      if (!config.whitelist.excluded_paths.includes(val)) {
        void patchConfig((c) => ({
          ...c,
          whitelist: { ...c.whitelist, excluded_paths: [...c.whitelist.excluded_paths, val] },
        }));
      }
    } else if (!config.whitelist.excluded_processes.some((x) => x.toLowerCase() === val.toLowerCase())) {
      void patchConfig((c) => ({
        ...c,
        whitelist: {
          ...c.whitelist,
          excluded_processes: [...c.whitelist.excluded_processes, val],
        },
      }));
    }
    setNewWhitelist('');
  };

  const handleAddScanRoot = async () => {
    const picked = await pickFolder(isZh ? '添加项目扫描根目录' : 'Add Project Scan Root');
    if (!picked) return;
    if (!config.cleanup.project_scan_roots.includes(picked)) {
      void patchConfig((c) => ({
        ...c,
        cleanup: {
          ...c.cleanup,
          project_scan_roots: [...c.cleanup.project_scan_roots, picked],
        },
      }));
    }
  };

  return (
    <div className="space-y-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="m-0 text-[16px] font-semibold tracking-[-0.015em] text-[var(--ink-1)]">
            {isZh ? '系统设置与自动更新' : 'Settings & Auto-Update'}
          </h1>
          <p className="mt-0.5 text-[12px] text-[var(--ink-3)]">
            {isZh ? '外观主题、界面语言、治理策略、动效曲线与 GitHub 应用内更新' : 'Theme, language, governance policy, easing & GitHub auto-updater'}
          </p>
        </div>

        <ActionButton
          variant="stark"
          size="sm"
          state={saveState}
          icon={<Check className="h-3.5 w-3.5" />}
          onClick={() => void handleSaveAll()}
        >
          {isZh ? '保存全部设置' : 'Save All Settings'}
        </ActionButton>
      </div>

      {status?.safe_read_only_mode && (
        <section className="flex flex-wrap items-center justify-between gap-3 rounded-[10px] border border-[var(--warn-border)] bg-[var(--warn-dim)] p-3.5">
          <div className="flex items-center gap-2 text-[12.5px] font-medium text-[var(--warn)]">
            <AlertTriangle className="h-4 w-4 shrink-0" />
            <span>
              {status.safe_mode_reason ||
                (isZh ? '配置文件异常已进入安全只读模式，请点击重建有效配置。' : 'Fail-closed read-only mode active.')}
            </span>
          </div>
          <ActionButton variant="warn" size="xs" onClick={() => void recoverFailClosed()}>
            {isZh ? '立即恢复' : 'Recover'}
          </ActionButton>
        </section>
      )}

      <div className="grid grid-cols-1 gap-3.5 lg:grid-cols-2">
        {/* LEFT COLUMN */}
        <div className="space-y-3.5">
          <section className="qc-panel p-4">
            <h2 className="m-0 mb-3.5 text-[13px] font-semibold text-[var(--ink-1)]">
              {isZh ? '外观与通用' : 'Appearance & General'}
            </h2>
            <div className="divide-y divide-[var(--line-subtle)]">
              <div className="flex items-center justify-between gap-3 py-2.5">
                <span className="text-[12.5px] text-[var(--ink-2)]">{isZh ? '界面主题' : 'Theme'}</span>
                <SegmentedTabs<UiTheme>
                  id="set-theme-qc"
                  size="sm"
                  value={config.theme}
                  onChange={(theme) => void patchConfig((c) => ({ ...c, theme }))}
                  options={[
                    { value: 'dark', label: isZh ? '深色碳素' : 'Obsidian' },
                    { value: 'light', label: isZh ? '浅色纸感' : 'Paper' },
                    { value: 'jade', label: isZh ? '翡翠动效' : 'Jade' },
                  ]}
                />
              </div>

              <div className="flex items-center justify-between gap-3 py-2.5">
                <span className="text-[12.5px] text-[var(--ink-2)]">{isZh ? '界面语言' : 'Language'}</span>
                <SegmentedTabs<Language>
                  id="set-lang-qc"
                  size="sm"
                  value={config.language}
                  onChange={(language) => void patchConfig((c) => ({ ...c, language }))}
                  options={[
                    { value: 'zh_cn', label: '简体中文' },
                    { value: 'en_us', label: 'English' },
                  ]}
                />
              </div>

              <div className="flex items-center justify-between gap-3 py-2.5">
                <span className="text-[12.5px] text-[var(--ink-2)]">{isZh ? '视图模式' : 'Mode'}</span>
                <SegmentedTabs<UiMode>
                  id="set-mode-qc"
                  size="sm"
                  value={config.ui_mode}
                  onChange={(ui_mode) => void patchConfig((c) => ({ ...c, ui_mode }))}
                  options={[
                    { value: 'simple', label: isZh ? '简易' : 'Simple' },
                    { value: 'expert', label: isZh ? '专家' : 'Expert' },
                  ]}
                />
              </div>

              <div className="flex items-center justify-between gap-3 pt-2.5">
                <span className="text-[12.5px] text-[var(--ink-2)]">{isZh ? '默认扫描强度' : 'Default Scan'}</span>
                <SegmentedTabs<ScanIntensity>
                  id="set-scan-qc"
                  size="sm"
                  value={config.scan_intensity}
                  onChange={(scan_intensity) => void patchConfig((c) => ({ ...c, scan_intensity }))}
                  options={[
                    { value: 'quiet', label: isZh ? '低扰静音' : 'Quiet' },
                    { value: 'balanced', label: isZh ? '标准平衡' : 'Balanced' },
                    { value: 'turbo', label: isZh ? '极速全核' : 'Turbo' },
                  ]}
                />
              </div>
            </div>
          </section>

          <section className="qc-panel p-4">
            <h2 className="m-0 mb-3.5 text-[13px] font-semibold text-[var(--ink-1)]">
              {isZh ? '智能治理策略' : 'Governance Policy'}
            </h2>
            <div className="space-y-3.5">
              <div className="space-y-2">
                <div className="flex items-center justify-between text-[12.5px]">
                  <span className="text-[var(--ink-2)]">{isZh ? '内存高水位阈值' : 'Memory Watermark'}</span>
                  <span className="tabular-nums font-mono font-semibold text-[var(--accent-bright)]">
                    {threshold}%
                  </span>
                </div>
                <input
                  id="settings-watermark-slider"
                  name="settingsWatermark"
                  type="range"
                  min={55}
                  max={95}
                  value={threshold}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    void patchConfig((c) => ({ ...c, memory: { ...c.memory, high_watermark_percent: v } }), true);
                  }}
                  className="qc-range"
                  style={{
                    background: `linear-gradient(90deg, var(--accent) 0%, var(--accent) ${thresholdPct}%, var(--bg-track) ${thresholdPct}%)`,
                  }}
                />
              </div>

              <div className="flex items-center justify-between gap-3">
                <span className="text-[12.5px] text-[var(--ink-2)]">{isZh ? '触发冷却时间' : 'Cooldown'}</span>
                <div className="inline-flex items-center rounded-[7px] border border-[var(--line-strong)] bg-[var(--bg-input)]">
                  <button
                    type="button"
                    onClick={() =>
                      void patchConfig((c) => ({
                        ...c,
                        memory: { ...c.memory, cooldown_seconds: Math.max(30, c.memory.cooldown_seconds - 30) },
                      }))
                    }
                    className="flex h-7 w-7 cursor-pointer items-center justify-center text-[var(--ink-2)] hover:text-[var(--ink-1)]"
                  >
                    <Minus className="h-3 w-3" />
                  </button>
                  <span className="tabular-nums min-w-[48px] text-center font-mono text-[12px] font-medium text-[var(--ink-1)]">
                    {cooldown}s
                  </span>
                  <button
                    type="button"
                    onClick={() =>
                      void patchConfig((c) => ({
                        ...c,
                        memory: { ...c.memory, cooldown_seconds: Math.min(900, c.memory.cooldown_seconds + 30) },
                      }))
                    }
                    className="flex h-7 w-7 cursor-pointer items-center justify-center text-[var(--ink-2)] hover:text-[var(--ink-1)]"
                  >
                    <Plus className="h-3 w-3" />
                  </button>
                </div>
              </div>

              <div className="divide-y divide-[var(--line-subtle)]">
                {[
                  {
                    label: isZh ? '自动能效 EcoQoS' : 'Auto Smart EcoQoS',
                    checked: config.governor.auto_eco_qos_enabled,
                    tone: 'accent' as const,
                    onChange: (next: boolean) =>
                      void patchConfig((c) => ({ ...c, governor: { ...c.governor, auto_eco_qos_enabled: next } })),
                  },
                  {
                    label: isZh ? '回收站优先删除' : 'Recycle Bin First',
                    checked: config.cleanup.recycle_bin_first,
                    tone: 'ok' as const,
                    onChange: (next: boolean) =>
                      void patchConfig((c) => ({ ...c, cleanup: { ...c.cleanup, recycle_bin_first: next } })),
                  },
                  {
                    label: isZh ? '退出时自动恢复全部进程优先级' : 'Restore All Priorities on Exit',
                    checked: config.governor.restore_on_exit,
                    tone: 'accent' as const,
                    onChange: (next: boolean) =>
                      void patchConfig((c) => ({ ...c, governor: { ...c.governor, restore_on_exit: next } })),
                  },
                ].map((row) => (
                  <div key={row.label} className="flex items-center justify-between gap-3 py-2.5">
                    <span className="text-[12.5px] text-[var(--ink-2)]">{row.label}</span>
                    <SpringSwitch checked={row.checked} tone={row.tone} onChange={row.onChange} />
                  </div>
                ))}
              </div>

              <div className="border-t border-[var(--line)] pt-3">
                <button
                  type="button"
                  onClick={() => setBezierOpen((v) => !v)}
                  className="flex w-full cursor-pointer items-center justify-between text-[12px] font-medium text-[var(--ink-2)] hover:text-[var(--ink-1)]"
                >
                  <span className="inline-flex items-center gap-2">
                    <SlidersHorizontal className="h-3.5 w-3.5 text-[var(--accent-bright)]" />
                    {isZh ? 'Bézier 动效缓动曲线调校' : 'Bézier Easing Curve'}
                  </span>
                  {bezierOpen ? <ChevronUp className="h-3.5 w-3.5" /> : <ChevronDown className="h-3.5 w-3.5" />}
                </button>
                {bezierOpen && (
                  <div className="mt-3">
                    {config.theme === 'jade' ? (
                      <LiveDotEasingCard
                        value={bezier}
                        title={isZh ? 'Easing 实时缓动曲线' : 'Easing'}
                        onChange={(next) => void patchConfig((c) => ({ ...c, bezier_easing: next }), true)}
                      />
                    ) : (
                      <BezierEditor
                        value={bezier}
                        lang={lang}
                        onChange={(next) => void patchConfig((c) => ({ ...c, bezier_easing: next }), true)}
                      />
                    )}
                  </div>
                )}
              </div>
            </div>
          </section>
        </div>

        {/* RIGHT COLUMN */}
        <div className="space-y-3.5">
          {/* About & True In-App Auto-Updater */}
          <section className="qc-panel p-4">
            <h2 className="m-0 mb-3.5 text-[13px] font-semibold text-[var(--ink-1)]">
              {isZh ? '关于与 GitHub 自动更新' : 'About & GitHub Auto-Update'}
            </h2>

            <div className="mb-3.5 flex items-center gap-3">
              <img
                src="./avatar.png"
                alt="KuguaGC"
                className="h-11 w-11 rounded-[9px] object-cover ring-1 ring-white/15"
              />
              <div>
                <div className="text-[15px] font-semibold text-[var(--ink-1)]">
                  KuguaGC <span className="font-mono text-[12.5px] text-[var(--ink-3)]">v{status?.version ?? '2.2.1'}</span>
                </div>
                <div className="text-[11.5px] text-[var(--ink-3)]">
                  by {status?.author ?? 'uuei'} · Rust Zero-Unsafe Core
                </div>
              </div>
            </div>

            <div className="mb-3.5 divide-y divide-[var(--line-subtle)]">
              <div className="flex items-center justify-between gap-3 py-2">
                <span className="text-[12.5px] text-[var(--ink-2)]">
                  {isZh ? '启动时自动检查 GitHub Releases 更新' : 'Check GitHub Releases on Startup'}
                </span>
                <SpringSwitch
                  checked={config.check_updates_on_startup}
                  onChange={(next) => void patchConfig((c) => ({ ...c, check_updates_on_startup: next }))}
                />
              </div>
              <div className="flex items-center justify-between gap-3 py-2">
                <span className="text-[12.5px] text-[var(--ink-2)]">
                  {isZh ? '发现新版本自动下载并静默安装' : 'Auto-Download & Install Updates'}
                </span>
                <SpringSwitch
                  checked={config.auto_install_updates}
                  tone="ok"
                  onChange={(next) => void patchConfig((c) => ({ ...c, auto_install_updates: next }))}
                />
              </div>
            </div>

            <div className="qc-inset space-y-3 p-3.5">
              {updateState.state === 'downloading' ? (
                <div className="space-y-2">
                  <div className="flex items-center justify-between text-[12px] font-medium text-[var(--ink-1)]">
                    <span className="flex items-center gap-2">
                      <Loader2 className="h-3.5 w-3.5 animate-spin text-[var(--accent-bright)]" />
                      {isZh ? `正在应用内下载 ${updateState.tag_name}` : `Downloading ${updateState.tag_name}`}
                    </span>
                    <span className="tabular-nums font-mono text-[var(--accent-bright)]">{updateState.percent}%</span>
                  </div>
                  <div className="h-1.5 overflow-hidden rounded-full bg-[var(--bg-track)]">
                    <div
                      className="qc-shimmer h-full rounded-full bg-[var(--accent)]"
                      style={{ width: `${Math.max(5, updateState.percent)}%` }}
                    />
                  </div>
                  <div className="flex items-center justify-between text-[11px] text-[var(--ink-3)]">
                    <span className="tabular-nums font-mono">
                      {formatBytes(updateState.downloaded_bytes)} / {formatBytes(updateState.total_bytes)} ·{' '}
                      {formatBytes(updateState.speed_bps)}/s
                    </span>
                    <ActionButton size="xs" variant="danger" onClick={() => void cancelUpdateDownload()}>
                      {isZh ? '取消下载' : 'Cancel'}
                    </ActionButton>
                  </div>
                </div>
              ) : updateState.state === 'verifying' ? (
                <div className="flex items-center gap-2 text-[12px] font-medium text-[var(--ok)]">
                  <ShieldCheck className="h-4 w-4 animate-pulse" />
                  <span>{isZh ? `正在校验 ${updateState.asset_name} 的 SHA-256 哈希...` : `Verifying SHA-256...`}</span>
                </div>
              ) : updateState.state === 'installing' ? (
                <div className="flex items-center gap-2 text-[12px] font-medium text-[var(--ok)]">
                  <Sparkles className="h-4 w-4 animate-spin" />
                  <span>{isZh ? `校验通过，正在自动安装 ${updateState.tag_name} 并重启...` : `Installing ${updateState.tag_name}...`}</span>
                </div>
              ) : updateState.state === 'available' ? (
                <div className="space-y-2.5">
                  <div className="flex items-center gap-2 text-[12.5px] font-semibold text-[var(--ink-1)]">
                    <span className="h-2 w-2 rounded-full bg-[var(--ok)]" />
                    <span>
                      {isZh ? `发现新版本 ${updateState.release.tag_name}` : `New Release ${updateState.release.tag_name}`}
                    </span>
                    {updateState.release.asset_size_bytes > 0 && (
                      <span className="font-mono text-[11px] text-[var(--ink-3)]">
                        ({formatBytes(updateState.release.asset_size_bytes)})
                      </span>
                    )}
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <ActionButton
                      variant="accent"
                      size="xs"
                      icon={<Download className="h-3 w-3" />}
                      onClick={() => void downloadAndInstallUpdate()}
                    >
                      {isZh ? '自动下载并安装' : 'Download & Install'}
                    </ActionButton>
                    <ActionButton
                      variant="subtle"
                      size="xs"
                      icon={<ExternalLink className="h-3 w-3" />}
                      onClick={() => void openReleaseUrl(updateState.release.html_url)}
                    >
                      {isZh ? '发行说明' : 'Notes'}
                    </ActionButton>
                  </div>
                </div>
              ) : (
                <div className="space-y-2.5">
                  <div className="flex items-center gap-2 text-[12px] text-[var(--ink-2)]">
                    <span
                      className={`h-2 w-2 shrink-0 rounded-full ${
                        updateState.state === 'error' && !updateState.message.includes('Windows WinHTTP')
                          ? 'bg-[var(--warn)]'
                          : 'bg-[var(--ok)]'
                      }`}
                    />
                    <span>
                      {updateState.state === 'checking'
                        ? isZh
                          ? '正在检测 GitHub Releases（自动适配系统代理 / 无限流双通道）...'
                          : 'Checking GitHub Releases (proxy-aware dual channel)...'
                        : updateState.state === 'up_to_date'
                          ? isZh
                            ? `已是最新版本 v${updateState.current_version}（检测通道正常）`
                            : `Up to date on v${updateState.current_version}`
                          : updateState.state === 'error' && !updateState.message.includes('Windows WinHTTP')
                            ? isZh
                              ? `检测更新失败：${updateState.message}`
                              : `Update check failed: ${updateState.message}`
                            : isZh
                              ? `当前为 v${status?.version ?? '2.2.1'} · 支持系统代理自动识别、SHA-256 校验与静默安装`
                              : `On v${status?.version ?? '2.2.1'} · Proxy-aware SHA-256 auto-updater ready`}
                    </span>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <ActionButton
                      variant="subtle"
                      size="xs"
                      state={updateState.state === 'checking' ? 'loading' : 'idle'}
                      icon={<RefreshCw className="h-3 w-3" />}
                      onClick={() => void checkUpdates(true)}
                    >
                      {isZh ? '立即检查更新' : 'Check Updates'}
                    </ActionButton>
                    <ActionButton
                      variant="subtle"
                      size="xs"
                      icon={<ExternalLink className="h-3 w-3" />}
                      onClick={() => void openReleaseUrl('https://github.com/uuei/KuguaGC/releases')}
                    >
                      GitHub Releases
                    </ActionButton>
                  </div>
                </div>
              )}
            </div>
          </section>

          {/* Whitelist & Scan Directories */}
          <section className="qc-panel p-4">
            <h2 className="m-0 mb-3 text-[13px] font-semibold text-[var(--ink-1)]">
              {isZh ? '安全白名单与扫描目录' : 'Whitelist & Scan Directories'}
            </h2>

            <div className="mb-3 flex flex-wrap gap-1.5">
              {config.whitelist.excluded_processes.map((proc) => (
                <span
                  key={proc}
                  className="inline-flex items-center gap-1.5 rounded-[6px] border border-[var(--line-strong)] bg-[var(--bg-elevated)] px-2.5 py-1 font-mono text-[11.5px] text-[var(--ink-1)]"
                >
                  <span>{proc}</span>
                  <button
                    type="button"
                    onClick={() =>
                      void patchConfig((c) => ({
                        ...c,
                        whitelist: {
                          ...c.whitelist,
                          excluded_processes: c.whitelist.excluded_processes.filter((x) => x !== proc),
                        },
                      }))
                    }
                    className="cursor-pointer text-[var(--ink-3)] hover:text-[var(--danger)]"
                  >
                    <X className="h-3 w-3" />
                  </button>
                </span>
              ))}
            </div>

            <div className="flex items-center gap-2">
              <input
                id="settings-whitelist-input"
                name="whitelistEntry"
                type="text"
                value={newWhitelist}
                onChange={(e) => setNewWhitelist(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') handleAddWhitelist();
                }}
                placeholder={isZh ? '输入进程名或保护路径...' : 'Add process name or path...'}
                className="qc-input h-8 flex-1 px-3"
              />
              <ActionButton variant="subtle" size="sm" icon={<Plus className="h-3.5 w-3.5" />} onClick={handleAddWhitelist}>
                {isZh ? '添加' : 'Add'}
              </ActionButton>
            </div>

            <div className="mt-4 border-t border-[var(--line)] pt-3">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-[12px] font-medium text-[var(--ink-2)]">
                  {isZh ? '项目清理扫描目录' : 'Project Scan Roots'}
                </span>
                <ActionButton
                  variant="subtle"
                  size="xs"
                  icon={<FolderPlus className="h-3 w-3" />}
                  onClick={() => void handleAddScanRoot()}
                >
                  {isZh ? '浏览添加' : 'Add Folder'}
                </ActionButton>
              </div>
              {config.cleanup.project_scan_roots.length === 0 ? (
                <div className="text-[11.5px] text-[var(--ink-3)]">
                  {isZh ? '默认扫描用户目录与常用开发缓存目录' : 'Scans user home & common dev cache roots'}
                </div>
              ) : (
                <div className="space-y-1.5">
                  {config.cleanup.project_scan_roots.map((dir) => (
                    <div key={dir} className="qc-inset flex items-center justify-between gap-2 px-3 py-1.5 font-mono text-[11.5px]">
                      <span className="truncate text-[var(--ink-2)]">{dir}</span>
                      <button
                        type="button"
                        onClick={() =>
                          void patchConfig((c) => ({
                            ...c,
                            cleanup: {
                              ...c.cleanup,
                              project_scan_roots: c.cleanup.project_scan_roots.filter((x) => x !== dir),
                            },
                          }))
                        }
                        className="cursor-pointer text-[var(--ink-3)] hover:text-[var(--danger)]"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
