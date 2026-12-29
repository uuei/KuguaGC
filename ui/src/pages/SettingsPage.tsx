import { useEffect, useState } from 'react';
import NumberFlow from '@number-flow/react';
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  ExternalLink,
  FolderPlus,
  Loader2,
  Moon,
  Plus,
  RefreshCw,
  Save,
  ShieldCheck,
  Sparkles,
  Sun,
  X,
} from 'lucide-react';
import { BezierEditor } from '../components/BezierEditor';
import { GelSwitch, LiquidGlassCard, SegmentedControl } from '../components/MotionPrimitives';
import { fireClickSpark } from '../components/LiquidGlassDefs';
import { backend, formatBytes } from '../lib/bridge';
import { getStrings } from '../lib/i18n';
import type {
  GlassMode,
  Language,
  ScanIntensity,
  SystemStatusSummary,
  UiMode,
  UiTheme,
  UpdateStatePayload,
  KuguaGcConfig,
} from '../types/api';

const REPO_URL = 'https://github.com/uuei/KuguaGC';

export function SettingsPage({
  status,
  config,
  updateState,
  onSaveConfig,
  onRecoverFailClosed,
  onCheckUpdates,
  onDownloadAndInstallUpdate,
  onCancelUpdateDownload,
  onOpenReleaseUrl,
  onLivePreviewPatch,
}: {
  status: SystemStatusSummary;
  config: KuguaGcConfig;
  updateState: UpdateStatePayload;
  onSaveConfig: (next: KuguaGcConfig) => Promise<void>;
  onRecoverFailClosed: (next: KuguaGcConfig) => Promise<void>;
  onCheckUpdates: () => Promise<void>;
  onDownloadAndInstallUpdate: () => Promise<void>;
  onCancelUpdateDownload: () => Promise<void>;
  onOpenReleaseUrl: (url: string) => Promise<void>;
  onLivePreviewPatch: (patch: Partial<Pick<KuguaGcConfig, 'theme' | 'glass_mode' | 'bezier_easing' | 'language'>>) => void;
}) {
  const [draft, setDraft] = useState<KuguaGcConfig>(config);
  const [newProc, setNewProc] = useState('');
  const [newPath, setNewPath] = useState('');
  const [newRoot, setNewRoot] = useState('');
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setDraft(config);
  }, [config]);

  const lang = draft.language;
  const s = getStrings(lang);

  const updateImmediate = (updater: (prev: KuguaGcConfig) => KuguaGcConfig) => {
    setDraft((prev) => {
      const next = updater(prev);
      onLivePreviewPatch({
        theme: next.theme,
        glass_mode: next.glass_mode,
        bezier_easing: next.bezier_easing,
        language: next.language,
      });
      void onSaveConfig(next);
      return next;
    });
  };

  const handleSaveAll = async (e: React.MouseEvent) => {
    fireClickSpark(e.clientX, e.clientY, draft.theme);
    setSaving(true);
    try {
      await onSaveConfig(draft);
    } finally {
      setSaving(false);
    }
  };

  const pickInto = async (target: 'excluded' | 'root') => {
    try {
      const res = await backend.pickFolder(
        lang === 'zh_cn' ? '选择文件夹路径' : 'Select Folder',
      );
      if (!res.path) return;
      if (target === 'excluded') {
        if (!draft.whitelist.excluded_paths.includes(res.path)) {
          setDraft((prev) => ({
            ...prev,
            whitelist: {
              ...prev.whitelist,
              excluded_paths: [...prev.whitelist.excluded_paths, res.path!],
            },
          }));
        }
      } else if (!draft.cleanup.project_scan_roots.includes(res.path)) {
        setDraft((prev) => ({
          ...prev,
          cleanup: {
            ...prev.cleanup,
            project_scan_roots: [...prev.cleanup.project_scan_roots, res.path!],
          },
        }));
      }
    } catch {
      // fallback to manual input
    }
  };

  return (
    <div className="space-y-4">
      {/* Fail-Closed Recovery Alert */}
      {status.safe_read_only_mode && (
        <LiquidGlassCard className="p-4 border-rose-500/45 flex flex-wrap items-center justify-between gap-3">
          <div className="relative z-10 flex items-center gap-3">
            <AlertTriangle size={20} style={{ color: 'var(--accent-rose)' }} />
            <div>
              <div className="text-sm font-bold" style={{ color: 'var(--accent-rose)' }}>
                {lang === 'zh_cn' ? 'Fail-Closed 安全熔断保护已触发' : 'Fail-Closed Safe Read-Only Mode Active'}
              </div>
              <div className="text-xs t2">
                {status.safe_mode_reason ||
                  (lang === 'zh_cn'
                    ? '配置文件异常或损坏，内核已自动进入只读安全模式以防止误清理。'
                    : 'Configuration integrity check failed; write actions are locked until recovered.')}
              </div>
            </div>
          </div>
          <button
            type="button"
            onClick={() => void onRecoverFailClosed(draft)}
            className="relative z-10 btn-primary px-4 py-2 rounded-xl text-xs font-semibold"
          >
            {lang === 'zh_cn' ? '写入安全配置并解除熔断' : 'Recover & Exit Read-Only'}
          </button>
        </LiquidGlassCard>
      )}

      {/* Row 1: Appearance / Theme / Language + Motion Curve / Scan Throttle */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard className="lg:col-span-6 p-5 space-y-4">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-bold t1">
              {lang === 'zh_cn' ? '外观、液态玻璃与语言' : 'Appearance, Liquid Glass & Language'}
            </span>
            <Sparkles size={15} style={{ color: 'var(--accent-blue)' }} />
          </div>

          <div className="relative z-10 space-y-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-semibold t1">{lang === 'zh_cn' ? '玻璃主题风格' : 'Glass Theme'}</div>
                <div className="text-[11px] t3">
                  {lang === 'zh_cn' ? '浅色通透水晶 / 深色极光玻璃即时切换' : 'Instant Light Crystal / Dark Aurora glass'}
                </div>
              </div>
              <SegmentedControl<UiTheme>
                id="settings-theme"
                value={draft.theme}
                onChange={(theme) => updateImmediate((prev) => ({ ...prev, theme }))}
                options={[
                  {
                    value: 'light',
                    label: (
                      <>
                        <Sun size={12} />
                        {s.themeLight}
                      </>
                    ),
                  },
                  {
                    value: 'dark',
                    label: (
                      <>
                        <Moon size={12} />
                        {s.themeDark}
                      </>
                    ),
                  },
                ]}
              />
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-semibold t1">{lang === 'zh_cn' ? '界面语言 (Language)' : 'Interface Language'}</div>
                <div className="text-[11px] t3">
                  {lang === 'zh_cn' ? '仅在设置页集中管理，顶部栏保持极简' : 'Centralized here to keep page headers clean'}
                </div>
              </div>
              <SegmentedControl<Language>
                id="settings-lang"
                value={draft.language}
                onChange={(language) => updateImmediate((prev) => ({ ...prev, language }))}
                options={[
                  { value: 'zh_cn', label: '简体中文' },
                  { value: 'en_us', label: 'English' },
                ]}
              />
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-semibold t1">{lang === 'zh_cn' ? '液态折射渲染模式' : 'Refraction Renderer'}</div>
                <div className="text-[11px] t3">
                  {lang === 'zh_cn' ? '开启 SVG 色散透镜，或在核显省电模式下切轻量' : 'SVG chromatic lens refraction or low-GPU lite mode'}
                </div>
              </div>
              <SegmentedControl<GlassMode>
                id="settings-glass-mode"
                value={draft.glass_mode}
                onChange={(glass_mode) => updateImmediate((prev) => ({ ...prev, glass_mode }))}
                options={[
                  { value: 'refract', label: lang === 'zh_cn' ? '液态折射' : 'Refract' },
                  { value: 'lite', label: lang === 'zh_cn' ? '轻量省电' : 'Lite' },
                ]}
              />
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-semibold t1">{lang === 'zh_cn' ? '默认扫描强度' : 'Default Scan Intensity'}</div>
                <div className="text-[11px] t3">{s.scanProfiles[draft.scan_intensity].meta}</div>
              </div>
              <SegmentedControl<ScanIntensity>
                id="settings-scan-intensity"
                value={draft.scan_intensity}
                onChange={(scan_intensity) => updateImmediate((prev) => ({ ...prev, scan_intensity }))}
                options={[
                  { value: 'quiet', label: s.scanProfiles.quiet.label },
                  { value: 'balanced', label: s.scanProfiles.balanced.label },
                  { value: 'turbo', label: s.scanProfiles.turbo.label },
                ]}
              />
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2">
              <div>
                <div className="text-xs font-semibold t1">{lang === 'zh_cn' ? '信息密度模式' : 'Interface Mode'}</div>
                <div className="text-[11px] t3">
                  {lang === 'zh_cn' ? '简洁模式隐藏底层技术细节' : 'Simple vs full technical telemetry'}
                </div>
              </div>
              <SegmentedControl<UiMode>
                id="settings-ui-mode"
                value={draft.ui_mode}
                onChange={(ui_mode) => updateImmediate((prev) => ({ ...prev, ui_mode }))}
                options={[
                  { value: 'simple', label: lang === 'zh_cn' ? '简洁模式' : 'Simple' },
                  { value: 'expert', label: lang === 'zh_cn' ? '专家模式' : 'Expert' },
                ]}
              />
            </div>
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-6 p-5 flex flex-col justify-between gap-4">
          <div className="relative z-10">
            <BezierEditor
              value={draft.bezier_easing}
              lang={lang}
              onChange={(bezier_easing) => {
                setDraft((prev) => ({ ...prev, bezier_easing }));
                onLivePreviewPatch({ bezier_easing });
              }}
            />
          </div>

          <div className="relative z-10 space-y-2.5 pt-3 border-t" style={{ borderColor: 'var(--glass-border)' }}>
            {[
              {
                label: lang === 'zh_cn' ? '退出应用时自动恢复全部进程优先级' : 'Restore all process priorities on exit',
                val: draft.governor.restore_on_exit,
                onChange: (v: boolean) =>
                  setDraft((prev) => ({ ...prev, governor: { ...prev.governor, restore_on_exit: v } })),
              },
              {
                label: lang === 'zh_cn' ? '插电状态下也启用后台 EcoQoS 节能降权' : 'Apply EcoQoS throttling on AC power',
                val: draft.governor.throttle_when_on_ac_power,
                onChange: (v: boolean) =>
                  setDraft((prev) => ({
                    ...prev,
                    governor: { ...prev.governor, throttle_when_on_ac_power: v },
                  })),
              },
              {
                label: lang === 'zh_cn' ? '启动时自动静默检查 GitHub Releases 新版' : 'Check GitHub Releases on startup',
                val: draft.check_updates_on_startup,
                onChange: (v: boolean) =>
                  setDraft((prev) => ({ ...prev, check_updates_on_startup: v })),
              },
              {
                label:
                  lang === 'zh_cn'
                    ? '发现新版时全自动下载、校验 SHA-256 并静默安装重启'
                    : 'Auto-download, verify SHA-256 & install updates automatically',
                val: draft.auto_install_updates,
                onChange: (v: boolean) =>
                  setDraft((prev) => ({ ...prev, auto_install_updates: v })),
              },
            ].map((row) => (
              <div key={row.label} className="flex items-center justify-between gap-3">
                <span className="text-xs t2">{row.label}</span>
                <GelSwitch checked={row.val} onChange={row.onChange} />
              </div>
            ))}
          </div>
        </LiquidGlassCard>
      </div>

      {/* Row 2: Whitelist & Scan Roots */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
        <LiquidGlassCard className="lg:col-span-6 p-5 space-y-3">
          <div className="relative z-10 flex items-center justify-between">
            <span className="text-sm font-bold t1 flex items-center gap-1.5">
              <ShieldCheck size={15} style={{ color: 'var(--accent-emerald)' }} />
              {lang === 'zh_cn' ? '进程安全白名单' : 'Protected Process Whitelist'}
            </span>
            <span className="text-[11px] t3">
              {draft.whitelist.excluded_processes.length} {lang === 'zh_cn' ? '项豁免' : 'exempt'}
            </span>
          </div>
          <div className="relative z-10 flex gap-2">
            <input
              value={newProc}
              onChange={(e) => setNewProc(e.target.value)}
              placeholder={lang === 'zh_cn' ? '例如 obs64.exe 或 wechat.exe' : 'e.g. obs64.exe'}
              className="glass-input h-8 flex-1 px-3 rounded-xl text-xs font-mono"
            />
            <button
              type="button"
              onClick={() => {
                const name = newProc.trim();
                if (!name) return;
                if (!draft.whitelist.excluded_processes.includes(name)) {
                  setDraft((prev) => ({
                    ...prev,
                    whitelist: {
                      ...prev.whitelist,
                      excluded_processes: [...prev.whitelist.excluded_processes, name],
                    },
                  }));
                }
                setNewProc('');
              }}
              className="btn-glass h-8 px-3 rounded-xl text-xs font-medium flex items-center gap-1"
            >
              <Plus size={12} />
              <span>{lang === 'zh_cn' ? '添加' : 'Add'}</span>
            </button>
          </div>
          <div className="relative z-10 flex flex-wrap gap-1.5 max-h-28 overflow-y-auto">
            {draft.whitelist.excluded_processes.length === 0 ? (
              <span className="text-xs t3">
                {lang === 'zh_cn' ? '（内核内置 40+ Windows 关键进程保护，此处可额外添加自定义应用）' : '(40+ OS processes always protected by kernel)'}
              </span>
            ) : (
              draft.whitelist.excluded_processes.map((proc) => (
                <span
                  key={proc}
                  className="glass-sub px-2.5 py-1 rounded-full text-xs font-mono t1 flex items-center gap-1.5"
                >
                  {proc}
                  <button
                    type="button"
                    onClick={() =>
                      setDraft((prev) => ({
                        ...prev,
                        whitelist: {
                          ...prev.whitelist,
                          excluded_processes: prev.whitelist.excluded_processes.filter((x) => x !== proc),
                        },
                      }))
                    }
                    className="t3 hover:text-rose-500 cursor-pointer"
                  >
                    <X size={11} />
                  </button>
                </span>
              ))
            )}
          </div>
        </LiquidGlassCard>

        <LiquidGlassCard className="lg:col-span-6 p-5 space-y-3">
          <div className="relative z-10 text-sm font-bold t1">
            {lang === 'zh_cn' ? '排除目录与代码仓库扫描根路径' : 'Excluded Paths & Project Scan Roots'}
          </div>
          <div className="relative z-10 space-y-2">
            <div className="text-[11px] t3">{lang === 'zh_cn' ? '永不清理的目录白名单：' : 'Excluded Paths:'}</div>
            <div className="flex gap-2">
              <input
                value={newPath}
                onChange={(e) => setNewPath(e.target.value)}
                placeholder={lang === 'zh_cn' ? '输入绝对路径…' : 'Absolute directory path…'}
                className="glass-input h-8 flex-1 px-3 rounded-xl text-xs font-mono"
              />
              <button
                type="button"
                onClick={() => void pickInto('excluded')}
                className="btn-glass h-8 px-2.5 rounded-xl text-xs"
                title={lang === 'zh_cn' ? '选择目录' : 'Pick folder'}
              >
                <FolderPlus size={13} />
              </button>
              <button
                type="button"
                onClick={() => {
                  const p = newPath.trim();
                  if (!p) return;
                  setDraft((prev) => ({
                    ...prev,
                    whitelist: {
                      ...prev.whitelist,
                      excluded_paths: prev.whitelist.excluded_paths.includes(p)
                        ? prev.whitelist.excluded_paths
                        : [...prev.whitelist.excluded_paths, p],
                    },
                  }));
                  setNewPath('');
                }}
                className="btn-glass h-8 px-3 rounded-xl text-xs"
              >
                <Plus size={12} />
              </button>
            </div>
            {draft.whitelist.excluded_paths.length > 0 && (
              <div className="space-y-1 max-h-20 overflow-y-auto">
                {draft.whitelist.excluded_paths.map((p) => (
                  <div key={p} className="glass-sub px-2.5 py-1 rounded-lg flex items-center justify-between text-[11px] font-mono">
                    <span className="truncate">{p}</span>
                    <button
                      type="button"
                      onClick={() =>
                        setDraft((prev) => ({
                          ...prev,
                          whitelist: {
                            ...prev.whitelist,
                            excluded_paths: prev.whitelist.excluded_paths.filter((x) => x !== p),
                          },
                        }))
                      }
                      className="t3 hover:text-rose-500 cursor-pointer shrink-0 ml-2"
                    >
                      <X size={11} />
                    </button>
                  </div>
                ))}
              </div>
            )}

            <div className="text-[11px] t3 pt-1">
              {lang === 'zh_cn' ? '休眠开发项目根目录（用于扫描长期未动的 node_modules / target）：' : 'Project Roots (dormant build artifact scan):'}
            </div>
            <div className="flex gap-2">
              <input
                value={newRoot}
                onChange={(e) => setNewRoot(e.target.value)}
                placeholder={lang === 'zh_cn' ? '例如 D:\\Code' : 'e.g. D:\\Code'}
                className="glass-input h-8 flex-1 px-3 rounded-xl text-xs font-mono"
              />
              <button
                type="button"
                onClick={() => void pickInto('root')}
                className="btn-glass h-8 px-2.5 rounded-xl text-xs"
              >
                <FolderPlus size={13} />
              </button>
              <button
                type="button"
                onClick={() => {
                  const p = newRoot.trim();
                  if (!p) return;
                  setDraft((prev) => ({
                    ...prev,
                    cleanup: {
                      ...prev.cleanup,
                      project_scan_roots: prev.cleanup.project_scan_roots.includes(p)
                        ? prev.cleanup.project_scan_roots
                        : [...prev.cleanup.project_scan_roots, p],
                    },
                  }));
                  setNewRoot('');
                }}
                className="btn-glass h-8 px-3 rounded-xl text-xs"
              >
                <Plus size={12} />
              </button>
            </div>
            {draft.cleanup.project_scan_roots.length > 0 && (
              <div className="space-y-1 max-h-20 overflow-y-auto">
                {draft.cleanup.project_scan_roots.map((p) => (
                  <div key={p} className="glass-sub px-2.5 py-1 rounded-lg flex items-center justify-between text-[11px] font-mono">
                    <span className="truncate">{p}</span>
                    <button
                      type="button"
                      onClick={() =>
                        setDraft((prev) => ({
                          ...prev,
                          cleanup: {
                            ...prev.cleanup,
                            project_scan_roots: prev.cleanup.project_scan_roots.filter((x) => x !== p),
                          },
                        }))
                      }
                      className="t3 hover:text-rose-500 cursor-pointer shrink-0 ml-2"
                    >
                      <X size={11} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        </LiquidGlassCard>
      </div>

      {/* Row 3: About KuguaGC & Real In-App Auto-Download + SHA-256 Verify + Auto-Install */}
      <LiquidGlassCard beam className="p-5 space-y-4">
        <div className="relative z-10 flex flex-col lg:flex-row lg:items-center justify-between gap-5">
          <div className="flex items-center gap-4">
            <img
              src="./avatar.png"
              alt="KuguaGC"
              className="w-16 h-16 rounded-2xl object-cover shadow-lg border border-white/50 shrink-0"
            />
            <div className="space-y-1">
              <div className="flex items-center gap-2">
                <span className="text-lg font-bold t1">KuguaGC</span>
                <span
                  className="px-2 py-0.5 rounded-full text-xs font-mono font-bold bg-sky-500/15 border border-sky-400/40"
                  style={{ color: 'var(--accent-blue)' }}
                >
                  v{status.version}
                </span>
              </div>
              <div className="text-xs t2">
                {lang === 'zh_cn'
                  ? 'AI 时代 Windows 11 液态玻璃系统效能与空间治理套件 · Rust 零 Unsafe 安全内核'
                  : 'Liquid Glass Windows 11 system performance & storage suite · Zero-unsafe Rust core'}
              </div>
              <div className="text-[11px] t3 flex flex-wrap items-center gap-3">
                <span>Author: {status.author}</span>
                <span>License: MIT / Apache-2.0</span>
                <button
                  type="button"
                  onClick={() => void onOpenReleaseUrl(REPO_URL)}
                  className="hover:underline inline-flex items-center gap-1 cursor-pointer"
                  style={{ color: 'var(--accent-blue)' }}
                >
                  <span>github.com/uuei/KuguaGC</span>
                  <ExternalLink size={11} />
                </button>
              </div>
            </div>
          </div>

          <div className="flex flex-col sm:flex-row items-stretch sm:items-center gap-2.5">
            {updateState.state === 'available' && (
              <button
                type="button"
                onClick={(e) => {
                  fireClickSpark(e.clientX, e.clientY, draft.theme);
                  if (updateState.release.can_auto_install) {
                    void onDownloadAndInstallUpdate();
                  } else {
                    void onOpenReleaseUrl(updateState.release.html_url);
                  }
                }}
                className="btn-primary shimmer-bar px-4 h-10 rounded-xl text-xs font-semibold flex items-center justify-center gap-1.5"
              >
                <Download size={14} />
                <span>
                  {updateState.release.can_auto_install
                    ? lang === 'zh_cn'
                      ? `自动下载并安装 ${updateState.release.tag_name}`
                      : `Auto-Update to ${updateState.release.tag_name}`
                    : lang === 'zh_cn'
                      ? `发现新版 ${updateState.release.tag_name}`
                      : `View ${updateState.release.tag_name}`}
                </span>
              </button>
            )}

            <button
              type="button"
              disabled={
                updateState.state === 'checking' ||
                updateState.state === 'downloading' ||
                updateState.state === 'verifying' ||
                updateState.state === 'installing'
              }
              onClick={() => void onCheckUpdates()}
              className="btn-glass px-4 h-10 rounded-xl text-xs font-semibold flex items-center justify-center gap-1.5"
            >
              {updateState.state === 'checking' ? (
                <Loader2 size={14} className="animate-spin" />
              ) : updateState.state === 'up_to_date' ? (
                <CheckCircle2 size={14} style={{ color: 'var(--accent-emerald)' }} />
              ) : (
                <RefreshCw size={14} />
              )}
              <span>
                {updateState.state === 'checking'
                  ? lang === 'zh_cn'
                    ? '正在检查新版本…'
                    : 'Checking…'
                  : updateState.state === 'up_to_date'
                    ? lang === 'zh_cn'
                      ? `已是最新 (v${updateState.current_version})`
                      : `Up to date (v${updateState.current_version})`
                    : lang === 'zh_cn'
                      ? '检查更新'
                      : 'Check for Updates'}
              </span>
            </button>

            <button
              type="button"
              disabled={saving}
              onClick={(e) => void handleSaveAll(e)}
              className="btn-primary shimmer-bar px-5 h-10 rounded-xl text-xs font-semibold flex items-center justify-center gap-1.5"
            >
              {saving ? <Loader2 size={14} className="animate-spin" /> : <Save size={14} />}
              <span>{s.saveSettings}</span>
            </button>
          </div>
        </div>

        {/* Rich In-App Auto-Update Panel (Available / Downloading / Verifying / Installing) */}
        {updateState.state === 'available' && (
          <div className="relative z-10 glass-sub p-3.5 rounded-2xl flex flex-col md:flex-row md:items-center justify-between gap-3">
            <div className="space-y-1 min-w-0">
              <div className="flex flex-wrap items-center gap-2 text-xs">
                <span className="font-bold t1">
                  {lang === 'zh_cn'
                    ? `新版本 ${updateState.release.tag_name} 已就绪（无需打开浏览器）`
                    : `Version ${updateState.release.tag_name} ready for in-app install`}
                </span>
                {updateState.release.asset_size_bytes > 0 && (
                  <span className="font-mono t3">{formatBytes(updateState.release.asset_size_bytes)}</span>
                )}
                <span
                  className="px-2 py-0.5 rounded-full text-[10px] font-medium bg-emerald-500/15 border border-emerald-500/35"
                  style={{ color: 'var(--accent-emerald)' }}
                >
                  {updateState.release.package_kind === 'portable_zip'
                    ? lang === 'zh_cn'
                      ? '便携版免 UAC 无缝替换 · SHA-256 校验'
                      : 'Portable Hot-Swap · SHA-256 Verified'
                    : lang === 'zh_cn'
                      ? '安装版静默升级重启 · SHA-256 校验'
                      : 'Silent Upgrade & Relaunch · SHA-256 Verified'}
                </span>
              </div>
              {updateState.release.notes_summary && (
                <div className="text-[11px] t2 line-clamp-2 whitespace-pre-line">
                  {updateState.release.notes_summary}
                </div>
              )}
            </div>
            <button
              type="button"
              onClick={() => void onOpenReleaseUrl(updateState.release.html_url)}
              className="btn-glass px-3 py-1.5 rounded-xl text-[11px] font-medium shrink-0 inline-flex items-center gap-1"
            >
              <span>{lang === 'zh_cn' ? '查看更新说明' : 'Release Notes'}</span>
              <ExternalLink size={11} />
            </button>
          </div>
        )}

        {updateState.state === 'downloading' && (
          <div className="relative z-10 glass-sub p-3.5 rounded-2xl space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex items-center gap-2 font-semibold t1">
                <Loader2 size={14} className="animate-spin" style={{ color: 'var(--accent-blue)' }} />
                <span>
                  {lang === 'zh_cn'
                    ? `正在应用内下载 ${updateState.tag_name} (${updateState.asset_name})…`
                    : `Downloading ${updateState.tag_name} (${updateState.asset_name})…`}
                </span>
              </div>
              <div className="flex items-center gap-3">
                <span className="font-mono font-bold flex items-baseline" style={{ color: 'var(--accent-blue)' }}>
                  <NumberFlow value={updateState.percent} />
                  <span>%</span>
                </span>
                <span className="text-[11px] font-mono t3">
                  {formatBytes(updateState.downloaded_bytes)} / {formatBytes(updateState.total_bytes)}
                  {updateState.speed_bps > 0 ? ` · ${formatBytes(updateState.speed_bps)}/s` : ''}
                </span>
                <button
                  type="button"
                  onClick={() => void onCancelUpdateDownload()}
                  className="btn-danger px-2.5 py-1 rounded-lg text-[11px] font-semibold"
                >
                  {lang === 'zh_cn' ? '取消下载' : 'Cancel'}
                </button>
              </div>
            </div>
            <div className="h-2 rounded-full overflow-hidden" style={{ background: 'var(--track-bg)' }}>
              <div
                className="h-full rounded-full bg-gradient-to-r from-blue-500 via-sky-400 to-emerald-400 shimmer-bar"
                style={{ width: `${Math.max(3, updateState.percent)}%`, transition: 'width 0.2s ease' }}
              />
            </div>
          </div>
        )}

        {(updateState.state === 'verifying' || updateState.state === 'installing') && (
          <div className="relative z-10 glass-sub p-3.5 rounded-2xl flex items-center gap-2.5 text-xs font-semibold">
            <Loader2 size={15} className="animate-spin" style={{ color: 'var(--accent-emerald)' }} />
            <span style={{ color: 'var(--accent-emerald)' }}>
              {updateState.state === 'verifying'
                ? lang === 'zh_cn'
                  ? `下载完成，正在严格校验 ${updateState.asset_name} 的 SHA-256 完整性…`
                  : `Verifying SHA-256 integrity of ${updateState.asset_name}…`
                : lang === 'zh_cn'
                  ? `SHA-256 校验通过！正在自动安装 ${updateState.tag_name} 并重启 KuguaGC…`
                  : `SHA-256 verified! Installing ${updateState.tag_name} and restarting KuguaGC…`}
            </span>
          </div>
        )}
      </LiquidGlassCard>

      {updateState.state === 'error' && (
        <div className="text-xs px-2" style={{ color: 'var(--accent-amber)' }}>
          {lang === 'zh_cn'
            ? `更新提示：${updateState.message}（已自动继承系统代理，如网络波动可稍后重试）`
            : `Updater: ${updateState.message}`}
        </div>
      )}
    </div>
  );
}
