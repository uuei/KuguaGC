import {
  Box,
  Brain,
  Code2,
  Container,
  Cpu,
  Folder,
  Globe,
  HardDrive,
  MessageCircle,
  Package,
  Sparkles,
  Terminal,
  Wrench,
} from 'lucide-react';
import { cn } from '../../lib/cn';

interface AppBrandIconProps {
  name: string;
  size?: 'sm' | 'md';
  className?: string;
}

/**
 * Restrained architectural monochrome/tinted icon tiles matching Quarra Labs density
 * (no garish gradient neon bubbles).
 */
export function AppBrandIcon({ name, size = 'sm', className }: AppBrandIconProps) {
  const n = name.toLowerCase();
  let Icon = Cpu;
  let accent = 'text-[var(--ink-2)]';

  if (n.includes('chrome') || n.includes('edge') || n.includes('firefox') || n.includes('browser')) {
    Icon = Globe;
    accent = 'text-[var(--ink-1)]';
  } else if (n.includes('cursor') || n.includes('antigravity') || n.includes('windsurf') || n.includes('claude')) {
    Icon = Box;
    accent = 'text-[var(--accent-bright)]';
  } else if (n.includes('code') || n.includes('vscode') || n.includes('ide')) {
    Icon = Code2;
    accent = 'text-[var(--accent-bright)]';
  } else if (n.includes('weixin') || n.includes('wechat') || n.includes('dingtalk')) {
    Icon = MessageCircle;
    accent = 'text-[var(--ok)]';
  } else if (n.includes('node') || n.includes('deno') || n.includes('bun')) {
    Icon = Terminal;
    accent = 'text-[var(--ok)]';
  } else if (n.includes('python') || n.includes('uv') || n.includes('pip')) {
    Icon = Sparkles;
    accent = 'text-[var(--warn)]';
  } else if (n.includes('docker') || n.includes('wsl') || n.includes('vmmem') || n.includes('vhdx')) {
    Icon = Container;
    accent = 'text-[var(--accent-bright)]';
  } else if (n.includes('explorer') || n.includes('system') || n.includes('temp')) {
    Icon = Folder;
    accent = 'text-[var(--ink-2)]';
  } else if (n.includes('hugging') || n.includes('ollama') || n.includes('model') || n.includes('ai_')) {
    Icon = Brain;
    accent = 'text-[var(--accent-bright)]';
  } else if (n.includes('npm') || n.includes('cargo') || n.includes('dev_') || n.includes('cache')) {
    Icon = Package;
    accent = 'text-[var(--ink-1)]';
  } else if (n.includes('disk') || n.includes('drive')) {
    Icon = HardDrive;
    accent = 'text-[var(--ink-2)]';
  } else if (n.includes('rustc') || n.includes('build')) {
    Icon = Wrench;
    accent = 'text-[var(--warn)]';
  }

  return (
    <span
      className={cn(
        'inline-flex shrink-0 items-center justify-center rounded-[6px] border border-[var(--line)] bg-[var(--bg-elevated)]',
        size === 'sm' ? 'h-6 w-6' : 'h-7 w-7',
        accent,
        className,
      )}
    >
      <Icon className={size === 'sm' ? 'h-3.5 w-3.5' : 'h-4 w-4'} />
    </span>
  );
}
