<p align="center">
  <img src="assets/kugua-gc.png" alt="KuguaGC Avatar" width="110" />
</p>

<h1 align="center">KuguaGC</h1>

<p align="center">
  <b>Ultra-lightweight Windows Process Governor, Smart Memory Slimmer &amp; AI-Era Safe Cleaner — by <code>uuei</code></b><br/>
  <a href="README.zh-CN.md">简体中文文档</a> · <a href="docs/ARCHITECTURE.md">Architecture</a> · <a href="docs/THREAT_MODEL.md">Threat Model</a>
</p>

---

## Why KuguaGC?

Modern Windows workstations running AI coding agents (Cursor, Claude Code/Desktop, Codex, Antigravity, VS Code), local LLMs (Ollama, LM Studio, llama.cpp, ComfyUI), and Docker/WSL2 suffer from three compounding problems:

1. **Orphaned AI "Shadow Processes"**: Closing a terminal or IDE often leaves stdio MCP servers (`node.exe`, `uvx`, `python.exe`, `playwright`/`chrome-headless`) or idle GPU model servers eating gigabytes of RAM/VRAM or spinning CPU cores.
2. **Silent Storage Bloat**: Model blobs, CUDA/PyTorch caches, dormant `target`/`node_modules`/`.venv` folders, and ever-growing WSL2 `.vhdx` virtual disks quietly consume 50–200+ GB.
3. **Heavy Optimizer Bloatware & Uncontrollable Scans**: Bundled Electron tools waste hundreds of megabytes of RAM, naive global working-set wipes cause foreground stutter, and unthrottled disk scanners saturate CPU and SSD I/O with no pause or stop controls.

**KuguaGC** solves all three with a **zero-`unsafe` Rust core (`#![forbid(unsafe_code)]` across 6 of 7 crates)** paired with a **native Windows WebView2 Liquid Glass UI** (Light & Dark dual themes, controllable Quiet/Balanced/Turbo scan throttling with instant stop, and single-binary `rust-embed` packaging under `MIT OR Apache-2.0`). Every Win32/NT/ETW/MFT/COM call stays isolated inside RAII-guarded `kugua-sys`.

## Highlights

- **Smart Memory Slimming**: Gentle foreground-exempt working-set trimming + Priority-0 Standby List purge (zero stutter) with cooldown anti-thrashing; optional Deep Emergency Purge.
- **Process Governor & Zero-Residue EcoQoS**: Automatic Windows 11/10 Efficiency Mode (`ProcessPowerThrottling`) for background processes with **100% original priority restoration** on foreground focus, exclusion, or exit; safe `NtSuspendProcess` Freeze/Thaw.
- **AI Shadow Process Radar**: Zero-polling ETW (`Microsoft-Windows-Kernel-Process`) lineage graph retains exited parent provenance even across Windows PID reuse, scoring orphaned AI/MCP/headless processes across 4 dimensions with plain-language explanations and triple-identity `(PID, CreationTime, ImagePath)` verification.
- **AI + Developer + System Disk Cleaner**: Built-in rules for Ollama (30d+ idle only), HuggingFace, LM Studio, PyTorch/CUDA, Cursor/Claude/Antigravity/VS Code, dormant project artifacts (with Git dirty check), WSL2 `.vhdx` compaction guidance, `Winapp2.ini` (4,000+ community rule parser), Windows Storage Sense handlers, and lossless SQLite `VACUUM`.
- **Fast Storage Insights & File Locksmith**: Direct NTFS `$MFT` scanner (with automatic parallel fallback), multi-phase BLAKE3 duplicate finder, and Windows Restart Manager (`RmGetList`) file-lock detector.
- **Dual Mode + CLI + Policy-Gated MCP Server**: Run as a privileged Windows Service (`KuguaGCService` via SDDL-hardened `\\.\pipe\kugua-gc-ipc`) or zero-install Portable app, plus `kugua-gc` CLI and read-only-by-default `kugua-gc mcp`.

## The Five Safety Laws

1. **Two-Phase Read-Only Plan + `SafetyValidator`**: Compile-time `ValidatedPlan` witness prevents bypassing checks; full `--dry-run` everywhere.
2. **Recycle Bin First & Reparse-Point Guard**: Uses `SHFileOperationW(FOF_ALLOWUNDO)` by default and refuses to follow or delete Symlinks, Junctions, or NTFS Reparse Points.
3. **Fail-Closed Whitelist**: Any corrupted or unreadable `kugua-gc.toml` locks automation into read-only Safe Mode.
4. **Triple Identity Verification**: Verifies `(PID, CreationTime, ImagePath)` immediately before trimming, suspending, or terminating.
5. **Crash-Safe Audit Journal**: Atomically appends and fsyncs every action to `operations.jsonl`.

## Quick Start

```powershell
# Launch desktop UI (connects to KuguaGCService if installed, or runs Portable)
.\KuguaGC.exe

# CLI usage
.\kugua-gc.exe status
.\kugua-gc.exe mem trim --mode gentle --dry-run
.\kugua-gc.exe shadow scan
.\kugua-gc.exe clean scan
.\kugua-gc.exe disk locks C:\path\to\locked.db

# Read-only local stdio MCP server for AI assistants
.\kugua-gc.exe mcp
```

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). Copyright © 2026 **uuei**.
