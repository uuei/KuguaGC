# KuguaGC Architecture (`uuei/KuguaGC`)

## Design Philosophy

KuguaGC is engineered for **minimal resident overhead** (target ≤ 15 MB RSS, < 0.2% idle CPU) and **fail-closed operational safety**. It synthesizes proven Windows engineering patterns into a strictly layered Rust workspace where **only one crate (`kugua-sys`) is permitted to contain `unsafe` code**.

## Crate Topology

```mermaid
flowchart TD
    GUI["kugua-gui (KuguaGC.exe, egui, #![forbid(unsafe_code)])"]
    TRAY["kugua-tray (tray-icon + muda, #![forbid(unsafe_code)])"]
    CLI["kugua-cli (kugua-gc.exe + stdio MCP, #![forbid(unsafe_code)])"]
    SVC["kugua-service (KuguaGCService.exe + Portable Runtime, #![forbid(unsafe_code)])"]
    IPC["kugua-ipc (\\.\pipe\kugua-gc-ipc ACL Protocol v1, #![forbid(unsafe_code)])"]
    SYS["kugua-sys (SOLE unsafe crate: Win32/NT/COM/ETW/MFT/NVML/RM)"]
    DOM["kugua-domain (Policies, Shadow Scorer, Winapp2/TOML, Validator, MFT Parser, #![forbid(unsafe_code)])"]

    GUI --> SVC
    GUI --> TRAY
    GUI --> IPC
    CLI --> SVC
    CLI --> IPC
    TRAY --> IPC
    SVC --> IPC
    SVC --> SYS
    SVC --> DOM
    IPC --> SYS
    IPC --> DOM
    SYS --> DOM
```

## Key Subsystems

1. **Dual-Mode Execution**:
   - **Service Mode (`KuguaGCService`)**: Runs as `LocalSystem` Windows Service exposing `\\.\pipe\kugua-gc-ipc` protected by an explicit SDDL DACL (`SY` + `BA` + authenticated local owner). Eliminates recurring UAC prompts while keeping the GUI unprivileged.
   - **Portable Mode**: Runs in-process without installing a service, gracefully degrading privileged operations (`$MFT`, system standby list, `LocalSystem` processes) with clear user notices.
2. **Event-Driven Process Lineage (Zero-Polling)**:
   - On Windows, `kugua-sys::etw` subscribes to `Microsoft-Windows-Kernel-Process` events and pushes lightweight events through a bounded non-blocking channel into `kugua-domain::lineage::ProcessLineageGraph`.
   - Even after a parent IDE/terminal exits and its PID is recycled, the lineage graph retains the original parent image, exit timestamp, and spawn chain.
3. **EcoQoS State Reversibility**:
   - Every process placed in Efficiency Mode (`ProcessPowerThrottling` + `IDLE_PRIORITY_CLASS`) has its original `(priority_class, eco_qos_enabled)` snapshot stored in `EcoQoSTracker`.
   - Foreground switches, whitelist additions, and service shutdown/panic drop hooks automatically restore tracked processes to their exact original scheduling state.
4. **Two-Phase Plan & Safety Validator**:
   - Every destructive operation (file deletion, SQLite VACUUM, process termination/suspension, VHDX compaction) produces a read-only `ExecutionPlan` first.
   - `SafetyValidator` enforces the Five Safety Laws before execution and records every action atomically to `operations.jsonl`.
5. **Fast Storage Analytics**:
   - `kugua-domain::mft_parser` implements a pure-Rust, `#![forbid(unsafe_code)]` NTFS Boot Sector & `$MFT` record parser (fixup array, `$FILE_NAME`, resident/non-resident `$DATA` size). `kugua-sys::mft` reads raw volume extents under elevation, with automatic fallback to `rayon` + `jwalk` parallel directory walking for non-admin or non-NTFS volumes.
