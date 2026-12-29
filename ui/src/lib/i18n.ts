import type { Language, NavTab, ScanIntensity } from '../types/api';

export interface UiStrings {
  nav: Record<NavTab, { label: string; sub: string }>;
  scanProfiles: Record<ScanIntensity, { label: string; meta: string }>;
  themeLight: string;
  themeDark: string;
  collapseSidebar: string;
  expandSidebar: string;
  serviceRunning: string;
  portableRunning: string;
  safeModeBanner: string;
  etwActive: string;
  snapshotMode: string;
  oneClickMemClean: string;
  refreshNow: string;
  pause: string;
  resume: string;
  stopNow: string;
  copy: string;
  copied: string;
  saveSettings: string;
  elevateBtn: string;
}

const ZH: UiStrings = {
  nav: {
    dashboard: { label: '仪表盘', sub: '液态玻璃实时控制台 · 卡片支持拖拽重排' },
    memory: { label: '内存优化', sub: '支持温和瘦身、强力清 Standby 缓存与单进程直清' },
    processes: { label: '进程管理', sub: '真实物理工作集 · 滑出式父子血缘检视' },
    shadow: { label: '影子雷达', sub: 'ETW 血缘防 PID 复用 · 四维 100 分透明评分' },
    cleaner: { label: '空间清理', sub: '可调扫描强度 · 实时进度与秒停 · 直接清存储' },
    diskmap: { label: '磁盘分析', sub: '可控进度扫描 · 大目录与重复文件直接移入回收站' },
    audit: { label: '操作日志', sub: '全量安全审计与回收站可还原时间线' },
    settings: { label: '设置', sub: '浅色/深色玻璃主题 · 语言 · 限速 · 曲线 · 自动更新与关于' },
  },
  scanProfiles: {
    quiet: { label: '低扰静音', meta: '1 线程 · Windows 低 IO 优先级 · CPU < 8%' },
    balanced: { label: '标准平衡', meta: '最多 4 线程 · 均衡队列不卡前台' },
    turbo: { label: '极速全核', meta: '75% 核心封顶 · NVMe 高速突击' },
  },
  themeLight: '浅色玻璃',
  themeDark: '深色玻璃',
  collapseSidebar: '折叠侧栏',
  expandSidebar: '展开侧栏',
  serviceRunning: '服务模式运行中',
  portableRunning: '便携模式运行中',
  safeModeBanner: '安全只读模式已触发（Fail-Closed），请前往设置恢复配置',
  etwActive: 'ETW 零轮询监听中',
  snapshotMode: '智能血缘快照追踪中',
  oneClickMemClean: '一键清内存',
  refreshNow: '立即刷新',
  pause: '暂停',
  resume: '继续',
  stopNow: '立即停止',
  copy: '复制',
  copied: '已复制',
  saveSettings: '保存全部设置',
  elevateBtn: '管理员提权运行',
};

const EN: UiStrings = {
  nav: {
    dashboard: { label: 'Dashboard', sub: 'Liquid Glass real-time console · draggable Bento cards' },
    memory: { label: 'Memory', sub: 'Gentle trim, Deep Standby purge & single-process release' },
    processes: { label: 'Processes', sub: 'True physical working set · slide-out lineage inspector' },
    shadow: { label: 'Shadow Radar', sub: 'PID-reuse-proof ETW lineage · transparent 4-dim scoring' },
    cleaner: { label: 'Cleaner', sub: 'Throttled intensity · live progress & stop · direct clean' },
    diskmap: { label: 'Disk Map', sub: 'Controllable scan · direct Recycle Bin for folders & dupes' },
    audit: { label: 'Audit Log', sub: 'Atomic safety audit journal & Recycle Bin timeline' },
    settings: { label: 'Settings', sub: 'Light/Dark glass theme · language · throttle · Bezier · updates' },
  },
  scanProfiles: {
    quiet: { label: 'Quiet Low-IO', meta: '1 thread · Windows background I/O · < 8% CPU' },
    balanced: { label: 'Balanced', meta: 'Up to 4 threads · smooth foreground apps' },
    turbo: { label: 'Turbo NVMe', meta: '75% cores cap · high-speed scan' },
  },
  themeLight: 'Light Glass',
  themeDark: 'Dark Glass',
  collapseSidebar: 'Collapse',
  expandSidebar: 'Expand',
  serviceRunning: 'Service Active',
  portableRunning: 'Portable Mode',
  safeModeBanner: 'Fail-Closed read-only mode active — open Settings to recover configuration.',
  etwActive: 'ETW Zero-Poll Active',
  snapshotMode: 'Lineage Snapshot Active',
  oneClickMemClean: 'Trim Memory',
  refreshNow: 'Refresh',
  pause: 'Pause',
  resume: 'Resume',
  stopNow: 'Stop Now',
  copy: 'Copy',
  copied: 'Copied',
  saveSettings: 'Save Settings',
  elevateBtn: 'Run as Admin',
};

export function getStrings(lang: Language): UiStrings {
  return lang === 'en_us' ? EN : ZH;
}
