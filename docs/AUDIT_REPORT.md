# UueiPulse v1.0.0 — Multi-Agent Security, Win32 & QA Audit Report

- **Product**: `UueiPulse` by `uuei` (`uuei/UueiPulse`)
- **Version**: `1.0.0`
- **License**: Dual `MIT OR Apache-2.0`
- **Audit Methodology**: 3-round independent multi-agent specialist review swarm covering:
  1. **Security Red-Team Auditor** (`uuei_security_auditor`) — Named Pipe ACL/LPE, symlink/reparse/junction TOCTOU, 8.3/subst path canonicalization, Fail-Closed integrity, PID reuse, MCP secret redaction, license & `#![forbid(unsafe_code)]` compliance.
  2. **Win32, NT API & Concurrency Auditor** (`uuei_win32_auditor`) — RAII handle/COM/SCM/RmSession/Registry lifetimes, `OVERLAPPED` I/O cancellation safety, ETW v2/v3 parsing & shutdown ordering, NTFS `$MFT` 4Kn/fragmented runs, Session 0 heartbeat safety, lock ordering & ABBA deadlock analysis.
  3. **Performance, UX, QA & Delivery Auditor** (`uuei_perf_qa_auditor`) — Idle memory/CPU footprint, UI frame responsiveness & virtualization, `zh-CN`/`en-US` localization completeness, Simple vs Expert mode fidelity, WiX v4 MSI & NSIS packaging, CI/CD release pipeline, and regression test coverage.

---

## Final Release Sign-Off Verdict

| Specialist Auditor | Round 1 | Round 2 | Round 3 / 3b Final | Critical | High | Medium |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Security Red-Team Auditor** | NO-GO | NO-GO | **GO** | **0** | **0** | **0** |
| **Win32 & Concurrency Auditor** | NO-GO | NO-GO | **GO** | **0** | **0** | **0** |
| **Perf, QA & Delivery Auditor** | NO-GO | NO-GO | **GO** | **0** | **0** | **0** |

**Unanimous Release Verdict: 3 / 3 GO (`CRITICAL = 0`, `HIGH = 0`, `MEDIUM = 0`).**

---

## Hard Architecture & Safety Invariants Verified

1. **Strict `unsafe` Isolation**: `crates/uuei-sys` is the **sole** crate permitted to contain `unsafe` Win32/NT/COM/ETW/MFT/NVML FFI code. All 6 other workspace crates (`uuei-domain`, `uuei-ipc`, `uuei-service`, `uuei-tray`, `uuei-gui`, `uuei-cli`) enforce `#![forbid(unsafe_code)]` at line 1 of every `lib.rs` and `main.rs`.
2. **Absolute Safety Five Iron Laws**:
   - **Read-Only `ExecutionPlan` + Independent `SafetyValidator`**: Every mutation passes through `SafetyValidator::validate_plan` with full `Dry-Run` support.
   - **Recycle-Bin-First + Anti-Escape Defense**: Default deletion uses Windows `IFileOperation` (`FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE`); permanent fallback uses iterative handle-pinned `SetFileInformationByHandle(FileDispositionInfo)` on `FILE_FLAG_OPEN_REPARSE_POINT` handles; canonicalized via `GetFinalPathNameByHandleW`; default-denies `C:\Windows`, `C:\ProgramData`, `C:\ProgramData\UueiPulse`, user profile roots (`X:\Users\<name>`), `%TEMP%` root dirs, `.git`/`.ssh`/`.gnupg`/`CLAUDE.md`/`memories`/`skills`/`prompts` ancestors, and `.vhdx` virtual disks.
   - **Fail-Closed Whitelist & Config**: Corrupt, 0-byte, unknown-field (`#[serde(deny_unknown_fields)]`), or untrusted-directory configs immediately lock the runtime into read-only Safe Mode; `UpdateConfig` is refused until explicit elevated `RecoverFromFailClosed` re-verifies `%ProgramData%\UueiPulse` ownership/DACL and writes a valid config atomically.
   - **Triple Process Identity Verification `(PID, CreationTime, ImagePath)`**: Defeats PID-reuse races and spoofed process names; blocks self-targeting and foreground freezing/throttling.
   - **Crash-Safe `operations.jsonl` Audit Trail + Suspended Crash Recovery**: Thread-safe, symlink-rejecting, `sync_data()`-flushed, auto-rotating journal tolerant of mid-file power-loss corruption; `suspended_recovery.json` auto-resumes stranded frozen processes even after `panic = "abort"`.
3. **Dual-Target Zero-Warning Verification**:
   - `cargo fmt --all --check`: **PASS**
   - `cargo clippy --workspace --all-targets -- -D warnings` (Linux): **0 warnings**
   - `cargo clippy --workspace --target x86_64-pc-windows-gnu -- -D warnings` (Windows x64): **0 warnings**
   - `cargo test --workspace`: **26 / 26 PASSED** (unit, property-based fuzzing with `proptest`, NTFS `$MFT` 4Kn/fragmented run tests, security/Win32 integration tests, and MCP JSON-RPC tests).

---

## Round-by-Round Audit Trail & Remediations

### Round 1 — Core Security, Win32 FFI, ETW/MFT, and Architecture Hardening
- **Security**:
  - Replaced unvalidated Winapp2 recursive directory deletions with selective file-level `matched_files` honoring `DetectFile`, `ExcludeKey`, and `exclude_globs`.
  - Added `#[serde(deny_unknown_fields)]` and 0-byte rejection to `WhitelistState::load_fail_closed`, preventing silent config typo resets.
  - Enforced strict path syntax validation (rejecting `..`, `.`, trailing Win32 dots/spaces, NUL, wildcards, UNC `\\`, device namespaces `\\?\`/`\\.\`, ancestor reparse points, and ancestor of user-excluded paths).
  - Hardened MCP stdio server: strict read-only default (`--allow-mutations` required for any mutation), strict boolean `dry_run` parsing, UNC path rejection, JSON-RPC `id: null` compliance, and command-line secret redaction.
- **Win32 & Concurrency**:
  - Added `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, and hardened SDDL (`D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)`) on `\\.\pipe\uuei-pulse-ipc`.
  - Fixed ETW event buffer alignment (`Vec<u64>`), v2/v3 `ProcessStart`/`ProcessStop` parsing, and deterministic `CloseTrace`/`ControlTraceW(STOP)` shutdown join.
  - Replaced recursive `$MFT` treemap building with an iterative traversal supporting 4Kn sectors and fragmented `$MFT` Record 0 data runs (`DATA` attribute non-resident runs).
  - Added Session 0 UI context heartbeat (`ReportUiContext`) so `UueiPulseService` never throttles active foreground apps when `GetForegroundWindow()` returns `NULL` in Session 0.
  - Enforced strict lock ordering invariant (`self.state` and `self.eco_tracker` are never held simultaneously).
  - Moved heavy GUI disk scans/plans onto a dedicated background worker thread and Condvar-paced background governor thread; added lazy `%WINDIR%\Fonts` CJK font loading.

### Round 2 — Deep Red-Team LPE, Overlapped UAF, Concurrency & Packaging Hardening
- **R2-C1 / CRITICAL-1 (Medium-IL `IU` -> `LocalSystem` Pipe LPE)**:
  - Implemented server-side `PeerCredentials { pid, is_elevated_admin }` via `GetNamedPipeClientProcessId` + `OpenProcessToken` (`NT AUTHORITY\SYSTEM` or `TokenIsElevated` + enabled `BUILTIN\Administrators` SID).
  - Enforced `ELEVATION_REQUIRED` on all privileged/mutating/full-disk commands in Service Mode, blocked `peer.pid` self-targeting, and redacted process command lines for unprivileged telemetry readers.
  - Implemented client-side `verify_pipe_server_identity` (`GetNamedPipeServerProcessId`) and pre-accept pipe instance replenishment.
- **R2-C2 (8.3 Short Names, `subst`, OS/Profile/Repo Ancestor Wipe)**:
  - Implemented `SystemHal::canonicalize_final_path` (`FILE_FLAG_OPEN_REPARSE_POINT` + `GetFinalPathNameByHandleW`) and re-validated canonical targets inside `SafetyValidator`.
  - Switched `C:\Windows` and `C:\ProgramData` to **default-deny** with a narrow explicit allowlist of benign cache leaves; hard-blocked `*/programdata/uueipulse*`, `X:\Users\<name>` profile roots, `%TEMP%` roots, and any directory containing `.git`, `.ssh`, `.gnupg`, `CLAUDE.md`, `Documents`, `Desktop`, `memories`, `skills`, or `prompts`.
- **R2-H1..H4 & Win32 HIGH-1..3 / MEDIUM-1..4**:
  - **IPC Concurrency & Timeouts**: Added per-command timeouts (`10s` / `30s` / `300s`), total `Instant` frame deadlines, bounded 8-worker concurrent IPC pool cleanly joined before service shutdown, and `OverlappedCancelGuard` RAII cancellation preventing `OVERLAPPED` stack UAF on any wait/error exit path.
  - **Plan & Config Integrity**: Blocked `UpdateConfig` during Fail-Closed (`FAIL_CLOSED_RECOVERY_REQUIRED` -> requires explicit `RecoverFromFailClosed`); verified `TerminateShadowProcess` targets against live `scan_shadow_processes`; required server-recorded tracker state for `EcoQoSAction::Restore` and `ResumeProcess`.
  - **Handle-Pinned Delete & SQLite Sidecars**: Rewrote `permanent_delete_safe` to delete iteratively via `SetFileInformationByHandle(FileDispositionInfo)` on the verified non-reparse handle; verified `symlink_metadata` on SQLite `-wal`/`-shm`/`-journal` sidecars.
  - **Service Data Dir ACL**: Implemented `ensure_secure_service_data_dir` enforcing `D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)` + non-reparse + `SYSTEM`/`Administrators` owner SID in both installer and service startup (Fail-Closed on mismatch).
  - **Session 0 Expiry & Crash Recovery**: Automatically calls `restore_managed_eco_only` when UI heartbeat expires; persists `suspended_recovery.json` to auto-resume frozen processes after abrupt aborts; sends `RestoreAllProcesses` when GUI exits in `ServiceIpc` mode.
  - **Lock-Free Memory Slimming**: Split `MemorySlimmer` into 3-phase `prepare_trim` -> lock-free `run_prepared_trim` -> `record_trim_report`.
  - **Storage Sense**: Added RAII `StateFlagsGuard` scoping `StateFlags6553 = 2` exclusively to the requested `VolumeCaches` handler.
  - **GUI / QA / Packaging**: Fixed WiX v4 ICE57 (`HKLM` KeyPath inside `perMachine` MSI), NSIS default MSVC target & CI NSIS release step, non-Windows stub `NativeTray::is_real_tray()`, full `zh-CN` secondary localization, on-demand Audit tab loading, `ScrollArea::show_rows` process list virtualization, dormant-project slider override bug (`disk.rs`), and 6 new Round 2 regression tests.

### Round 3 / 3b — Final Edge-Case Convergence & Unanimous 3/3 GO
- **Pipe Token Word-vs-Byte & Pipe Owner Verification (`HIGH-1` / `R3-M1`)**: Replaced `Vec<u64>::len()` with `core::mem::size_of_val(buf.as_slice())` for `TOKEN_USER`/`TOKEN_GROUPS`, bounds-checked `tg.GroupCount` against `offset_of!(TOKEN_GROUPS, Groups)`, and added `GetSecurityInfo(SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION)` owner SID verification (`SYSTEM`/`Administrators`) when `OpenProcess`/`OpenProcessToken` returns `ERROR_ACCESS_DENIED`.
- **Restart Manager & Storage Sense Hardening (`MEDIUM-1`, `MEDIUM-2`, `R3-L3`)**: Made `RmGetList` fail closed if all 4 `ERROR_MORE_DATA` retries exhaust; constructed `StateFlagsGuard` prior to registry writes for guaranteed partial-error rollback; failed closed on sibling `RegOpenKeyExW` errors; serialized `cleanmgr.exe` with `CLEANMGR_LOCK`.
- **Service Hardening (`R3-M2`, `R3-M3`, `R3-L1`, `R3-L2`)**: Verified `ensure_secure_service_data_dir` before `recover_suspended_from_disk` and before every Service Mode `cmd_update_config`/`RecoverFromFailClosed`; enforced protected DACL on pre-existing directories via `SetNamedSecurityInfoW`; reserved cooldown atomically via `MemorySlimmer::mark_trim_started` before releasing state lock; made `cmd_execute_plan` fail closed on process-list error; skipped `operations.jsonl` writes on dry-run plans (preventing unprivileged log-rotation spam); redacted all process command lines for unprivileged Service Mode readers; hardened `save_suspended_recovery` with `create_new(true)` + atomic nonce; parameterized WiX `$(var.Version)`.
