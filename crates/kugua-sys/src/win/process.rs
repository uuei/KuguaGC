use crate::win::handles::{last_win32_error, to_wide_null, OwnedHandle};
use kugua_domain::types::{
    normalize_proc_path, EcoQoSAction, EcoQoSOriginalState, ProcessIdentity, ProcessInfo,
    SignatureStatus,
};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use windows_sys::Win32::Foundation::{
    GetLastError, BOOL, ERROR_INSUFFICIENT_BUFFER, FILETIME, HANDLE, HWND, LPARAM, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows_sys::Win32::System::Threading::{
    GetPriorityClass, GetProcessInformation, GetProcessIoCounters, GetProcessTimes, OpenProcess,
    OpenProcessToken, ProcessPowerThrottling, QueryFullProcessImageNameW, SetPriorityClass,
    SetProcessInformation, TerminateProcess, WaitForSingleObject, IDLE_PRIORITY_CLASS, IO_COUNTERS,
    NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SUSPEND_RESUME,
    PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    WM_CLOSE,
};

type NtSuspendResumeFn = unsafe extern "system" fn(process_handle: HANDLE) -> i32;
type NtQueryInformationProcessFn = unsafe extern "system" fn(
    process_handle: HANDLE,
    info_class: u32,
    info: *mut c_void,
    info_len: u32,
    return_len: *mut u32,
) -> i32;

const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
const STATUS_INFO_LENGTH_MISMATCH: i32 = -1073741820; // 0xC000_0004
const STATUS_BUFFER_TOO_SMALL: i32 = -1073741789; // 0xC000_0023
const MAX_CMDLINE_BUF_BYTES: usize = 131_072;

#[repr(C)]
#[derive(Clone, Copy)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

static NT_QUERY_PROC: OnceLock<Option<NtQueryInformationProcessFn>> = OnceLock::new();
static NT_SUSPEND_PROC: OnceLock<Option<NtSuspendResumeFn>> = OnceLock::new();
static NT_RESUME_PROC: OnceLock<Option<NtSuspendResumeFn>> = OnceLock::new();

#[derive(Default)]
struct CpuDeltaCache {
    last_sample_at: Option<Instant>,
    prev_times_100ns: HashMap<(u32, u64), u64>,
}

static CPU_DELTA_CACHE: OnceLock<Mutex<CpuDeltaCache>> = OnceLock::new();

fn resolve_nt_query_info() -> Option<NtQueryInformationProcessFn> {
    *NT_QUERY_PROC.get_or_init(|| {
        let ntdll = to_wide_null("ntdll.dll");
        // SAFETY: ntdll.dll is permanently mapped in every Win32 process.
        let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: Null-terminated ASCII symbol name in ntdll.dll.
        let proc = unsafe { GetProcAddress(module, c"NtQueryInformationProcess".as_ptr().cast()) }?;
        // SAFETY: Matches Windows NT `NtQueryInformationProcess`.
        Some(unsafe { core::mem::transmute::<unsafe extern "system" fn() -> isize, NtQueryInformationProcessFn>(proc) })
    })
}

fn resolve_nt_suspend(suspend: bool) -> Option<NtSuspendResumeFn> {
    let slot = if suspend {
        &NT_SUSPEND_PROC
    } else {
        &NT_RESUME_PROC
    };
    *slot.get_or_init(|| {
        let ntdll = to_wide_null("ntdll.dll");
        // SAFETY: ntdll.dll is permanently mapped.
        let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let sym = if suspend {
            c"NtSuspendProcess"
        } else {
            c"NtResumeProcess"
        };
        // SAFETY: Valid ASCII symbol name.
        let proc = unsafe { GetProcAddress(module, sym.as_ptr().cast()) }?;
        // SAFETY: Matches `NtSuspendProcess` / `NtResumeProcess`.
        Some(unsafe {
            core::mem::transmute::<unsafe extern "system" fn() -> isize, NtSuspendResumeFn>(proc)
        })
    })
}

pub fn get_foreground_pid() -> Option<u32> {
    // SAFETY: Win32 window queries require no special invariants.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    // SAFETY: `pid` is valid writable memory.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        None
    } else {
        Some(pid)
    }
}

pub fn collect_visible_window_pids() -> HashSet<u32> {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) != 0 {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != 0 {
                // SAFETY: `lparam` points to `&mut HashSet<u32>` owned by `collect_visible_window_pids`.
                let set = &mut *(lparam as *mut HashSet<u32>);
                set.insert(pid);
            }
        }
        1
    }

    let mut set = HashSet::new();
    // SAFETY: Callback only borrows `set` for the synchronous duration of `EnumWindows`.
    unsafe {
        EnumWindows(Some(enum_cb), (&mut set as *mut HashSet<u32>) as LPARAM);
    }
    set
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn query_handle_times(handle: &OwnedHandle) -> Option<(u64, u64)> {
    let mut create_ft = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit_ft = create_ft;
    let mut kernel_ft = create_ft;
    let mut user_ft = create_ft;
    // SAFETY: All 4 FILETIME pointers are valid writable stack locations.
    let ok = unsafe {
        GetProcessTimes(
            handle.as_raw(),
            &mut create_ft,
            &mut exit_ft,
            &mut kernel_ft,
            &mut user_ft,
        )
    };
    if ok == 0 {
        return None;
    }
    let creation = filetime_to_u64(create_ft);
    let total_cpu = filetime_to_u64(kernel_ft).saturating_add(filetime_to_u64(user_ft));
    Some((creation, total_cpu))
}

fn query_handle_image_path(handle: &OwnedHandle, scratch_utf16: &mut Vec<u16>) -> String {
    if scratch_utf16.len() < 1024 {
        scratch_utf16.resize(1024, 0);
    }
    loop {
        let mut len = scratch_utf16.len() as u32;
        // SAFETY: `scratch_utf16` has capacity `len` u16 elements.
        let ok = unsafe {
            QueryFullProcessImageNameW(handle.as_raw(), 0, scratch_utf16.as_mut_ptr(), &mut len)
        };
        if ok != 0 {
            return String::from_utf16_lossy(&scratch_utf16[..len as usize]);
        }
        // SAFETY: Read thread-local error immediately after QueryFullProcessImageNameW.
        let err = unsafe { GetLastError() };
        if err == ERROR_INSUFFICIENT_BUFFER && scratch_utf16.len() < 32_768 {
            let next = (scratch_utf16.len() * 2).min(32_768);
            scratch_utf16.resize(next, 0);
            continue;
        }
        return String::new();
    }
}

pub(crate) fn query_handle_creation_and_path(handle: &OwnedHandle) -> (u64, String) {
    let creation = query_handle_times(handle).map(|(ct, _)| ct).unwrap_or(0);
    let mut scratch = vec![0u16; 1024];
    let path = query_handle_image_path(handle, &mut scratch);
    (creation, path)
}

/// Fail-closed triple-identity verification on an already-open process handle.
pub(crate) fn verify_open_process_identity(
    handle: &OwnedHandle,
    expected: &ProcessIdentity,
) -> anyhow::Result<()> {
    if expected.creation_time_100ns == 0 || expected.normalized_image_path.trim().is_empty() {
        anyhow::bail!(
            "Refusing unverified identity with zero creation_time or empty path for PID {}",
            expected.pid
        );
    }
    let (actual_ct, actual_path) = query_handle_creation_and_path(handle);
    let actual_norm = normalize_proc_path(&actual_path, "");
    if actual_ct == 0
        || actual_norm.is_empty()
        || actual_ct != expected.creation_time_100ns
        || actual_norm != expected.normalized_image_path
    {
        anyhow::bail!(
            "PID reuse identity mismatch for PID {}: expected ct={} path='{}', actual ct={} path='{}'",
            expected.pid,
            expected.creation_time_100ns,
            expected.normalized_image_path,
            actual_ct,
            actual_norm
        );
    }
    Ok(())
}

pub fn query_process_identity(pid: u32) -> anyhow::Result<Option<ProcessIdentity>> {
    if pid == 0 || pid == 4 {
        return Ok(None);
    }
    // SAFETY: Minimal query handle.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    let Some(handle) = OwnedHandle::from_raw(raw) else {
        return Ok(None);
    };
    let (ct, path) = query_handle_creation_and_path(&handle);
    let norm = normalize_proc_path(&path, "");
    if ct == 0 || norm.is_empty() {
        return Ok(None);
    }
    Ok(Some(ProcessIdentity {
        pid,
        creation_time_100ns: ct,
        normalized_image_path: norm,
    }))
}

/// Alignment-safe `ProcessCommandLineInformation` (60) query using 8-byte aligned `Vec<u64>`,
/// `ptr::read_unaligned`, and safe byte-slice UTF-16 decoding with retry up to 128 KiB.
fn query_process_cmdline(handle: &OwnedHandle, buf_u64: &mut Vec<u64>) -> String {
    let Some(nt_query) = resolve_nt_query_info() else {
        return String::new();
    };
    if buf_u64.len() < 512 {
        buf_u64.resize(512, 0); // 4096 bytes, 8-byte aligned
    }

    let mut ret_len: u32 = 0;
    let mut status;
    loop {
        let byte_cap = buf_u64.len() * 8;
        // SAFETY: `buf_u64` is 8-byte aligned writable memory of length `byte_cap`.
        status = unsafe {
            nt_query(
                handle.as_raw(),
                PROCESS_COMMAND_LINE_INFORMATION,
                buf_u64.as_mut_ptr().cast(),
                byte_cap as u32,
                &mut ret_len,
            )
        };
        if (status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL)
            && (ret_len as usize) > byte_cap
            && (ret_len as usize) <= MAX_CMDLINE_BUF_BYTES
        {
            let words = (ret_len as usize).div_ceil(8);
            buf_u64.resize(words, 0);
            continue;
        }
        break;
    }

    let byte_cap = buf_u64.len() * 8;
    if status < 0 || (ret_len as usize) < core::mem::size_of::<UnicodeString>() {
        return String::new();
    }

    // SAFETY: Buffer is >= size_of::<UnicodeString>() bytes; read_unaligned avoids any alignment UB.
    let us = unsafe { ptr::read_unaligned(buf_u64.as_ptr().cast::<UnicodeString>()) };
    if us.buffer.is_null() || us.length == 0 {
        return String::new();
    }
    let base_addr = buf_u64.as_ptr() as usize;
    let end_addr = base_addr.saturating_add(byte_cap);
    let str_addr = us.buffer as usize;
    let byte_len = us.length as usize;
    if str_addr < base_addr || str_addr.saturating_add(byte_len) > end_addr {
        return String::new();
    }
    let rel_off = str_addr - base_addr;
    // SAFETY: Reading initialized bytes strictly within `buf_u64`.
    let raw_bytes = unsafe { core::slice::from_raw_parts(buf_u64.as_ptr().cast::<u8>(), byte_cap) };
    let utf16: Vec<u16> = raw_bytes[rel_off..rel_off + byte_len]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&utf16)
}

fn query_process_elevated(handle: &OwnedHandle) -> bool {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: Opens target process token for query only.
    if unsafe { OpenProcessToken(handle.as_raw(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let Some(guard) = OwnedHandle::from_raw(token) else {
        return false;
    };
    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len: u32 = 0;
    // SAFETY: `elev` matches TokenElevation layout.
    let ok = unsafe {
        GetTokenInformation(
            guard.as_raw(),
            TokenElevation,
            (&mut elev as *mut TOKEN_ELEVATION).cast(),
            core::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    ok != 0 && elev.TokenIsElevated != 0
}

pub fn enumerate_processes(vram_by_pid: &HashMap<u32, u64>) -> anyhow::Result<Vec<ProcessInfo>> {
    let visible_pids = collect_visible_window_pids();
    // SAFETY: Creates read-only ToolHelp process snapshot.
    let snap_raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let snap = OwnedHandle::from_raw(snap_raw)
        .ok_or_else(|| last_win32_error("CreateToolhelp32Snapshot failed"))?;

    // SAFETY: Zero-initialized PROCESSENTRY32W with exact dwSize.
    let mut entry: PROCESSENTRY32W = unsafe { core::mem::zeroed() };
    entry.dwSize = core::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut list = Vec::with_capacity(256);
    // SAFETY: `entry.dwSize` initialized.
    if unsafe { Process32FirstW(snap.as_raw(), &mut entry) } == 0 {
        return Ok(list);
    }

    // Reusable scratch buffers hoisted outside loop (zero per-process 6KiB churn!)
    let mut path_scratch = vec![0u16; 1024];
    let mut cmd_scratch = vec![0u64; 512];
    let mut curr_cpu_times: HashMap<(u32, u64), u64> = HashMap::with_capacity(256);
    let now_instant = Instant::now();

    loop {
        let name_len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..name_len]);
        let pid = entry.th32ProcessID;
        let ppid = entry.th32ParentProcessID;

        let mut creation_time_100ns = 0u64;
        let mut image_path = String::new();
        let mut cmdline = String::new();
        let mut private_ws = 0u64;
        let mut ws = 0u64;
        let mut io_read = 0u64;
        let mut io_write = 0u64;
        let mut priority_class = NORMAL_PRIORITY_CLASS;
        let mut eco_qos_enabled = false;
        let mut is_elevated = false;

        if pid != 0 && pid != 4 {
            // Least-privilege: PROCESS_QUERY_LIMITED_INFORMATION only (no PROCESS_VM_READ!).
            // SAFETY: Read-only query handle.
            let raw_h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if let Some(handle) = OwnedHandle::from_raw(raw_h) {
                if let Some((ct, cpu_100ns)) = query_handle_times(&handle) {
                    creation_time_100ns = ct;
                    curr_cpu_times.insert((pid, ct), cpu_100ns);
                }
                image_path = query_handle_image_path(&handle, &mut path_scratch);
                cmdline = query_process_cmdline(&handle, &mut cmd_scratch);
                is_elevated = query_process_elevated(&handle);

                // Exact Windows 10 1803+ PROCESS_MEMORY_COUNTERS_EX2 layout so we read TRUE physical
                // PrivateWorkingSetSize (matching Task Manager), never virtual commit `PrivateUsage`
                // which previously inflated svchost.exe / GPU processes to 80+ GiB!
                #[repr(C)]
                struct ProcessMemoryCountersEx2 {
                    base: PROCESS_MEMORY_COUNTERS_EX,
                    private_working_set_size: usize,
                    shared_commit_usage: u64,
                }
                // SAFETY: Zero-initialized PROCESS_MEMORY_COUNTERS_EX2.
                let mut pmc2: ProcessMemoryCountersEx2 = unsafe { core::mem::zeroed() };
                pmc2.base.cb = core::mem::size_of::<ProcessMemoryCountersEx2>() as u32;
                // SAFETY: Layout-compatible extended PROCESS_MEMORY_COUNTERS_EX2.
                if unsafe {
                    GetProcessMemoryInfo(
                        handle.as_raw(),
                        (&mut pmc2 as *mut ProcessMemoryCountersEx2).cast(),
                        pmc2.base.cb,
                    )
                } != 0
                {
                    ws = pmc2.base.WorkingSetSize as u64;
                    let pws = pmc2.private_working_set_size as u64;
                    private_ws = if pws > 0 {
                        pws
                    } else {
                        ws.min(pmc2.base.PrivateUsage as u64)
                    };
                } else {
                    // Fallback for pre-1803 Windows: cap PrivateUsage by physical WorkingSetSize.
                    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { core::mem::zeroed() };
                    pmc.cb = core::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
                    if unsafe {
                        GetProcessMemoryInfo(
                            handle.as_raw(),
                            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                            pmc.cb,
                        )
                    } != 0
                    {
                        ws = pmc.WorkingSetSize as u64;
                        private_ws = ws.min(pmc.PrivateUsage as u64);
                    }
                }

                // SAFETY: Zero-initialized IO_COUNTERS.
                let mut io: IO_COUNTERS = unsafe { core::mem::zeroed() };
                // SAFETY: Valid handle.
                if unsafe { GetProcessIoCounters(handle.as_raw(), &mut io) } != 0 {
                    io_read = io.ReadTransferCount;
                    io_write = io.WriteTransferCount;
                }

                // SAFETY: Valid handle.
                let prio = unsafe { GetPriorityClass(handle.as_raw()) };
                if prio != 0 {
                    priority_class = prio;
                }

                let mut ppts = PROCESS_POWER_THROTTLING_STATE {
                    Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    ControlMask: 0,
                    StateMask: 0,
                };
                // SAFETY: Query ProcessPowerThrottling (EcoQoS) state.
                if unsafe {
                    GetProcessInformation(
                        handle.as_raw(),
                        ProcessPowerThrottling,
                        (&mut ppts as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
                        core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                    )
                } != 0
                {
                    eco_qos_enabled = (ppts.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED)
                        != 0
                        && (ppts.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0;
                }
            }
        }

        list.push(ProcessInfo {
            pid,
            ppid,
            creation_time_100ns,
            name,
            image_path,
            cmdline,
            cpu_percent: 0.0,
            private_working_set_bytes: private_ws,
            working_set_bytes: ws,
            io_read_bytes: io_read,
            io_write_bytes: io_write,
            vram_bytes: *vram_by_pid.get(&pid).unwrap_or(&0),
            priority_class,
            eco_qos_enabled,
            is_suspended: false,
            has_visible_window: visible_pids.contains(&pid),
            signature_status: SignatureStatus::Unknown,
            is_elevated,
            is_protected: false,
            parent_name: None,
        });

        // SAFETY: Advances ToolHelp enumeration.
        if unsafe { Process32NextW(snap.as_raw(), &mut entry) } == 0 {
            break;
        }
    }

    // Compute real per-core CPU% deltas from GetProcessTimes so AI shadow spin-loops are detected!
    let cache = CPU_DELTA_CACHE.get_or_init(|| Mutex::new(CpuDeltaCache::default()));
    if let Ok(mut guard) = cache.lock() {
        if let Some(prev_at) = guard.last_sample_at {
            let wall_100ns =
                (now_instant.saturating_duration_since(prev_at).as_nanos() / 100) as f64;
            if wall_100ns > 1_000_000.0 {
                for p in &mut list {
                    let key = (p.pid, p.creation_time_100ns);
                    if let (Some(&now_t), Some(&prev_t)) =
                        (curr_cpu_times.get(&key), guard.prev_times_100ns.get(&key))
                    {
                        let delta = now_t.saturating_sub(prev_t) as f64;
                        p.cpu_percent = ((delta / wall_100ns) * 100.0) as f32;
                    }
                }
            }
        }
        guard.last_sample_at = Some(now_instant);
        guard.prev_times_100ns = curr_cpu_times;
    }

    Ok(list)
}

/// Applies or exactly restores Windows EcoQoS (`ProcessPowerThrottling`) + Priority Class.
/// Captures exact `(priority_class, control_mask, state_mask)` prior to mutation and rolls back
/// `SetProcessInformation` if `SetPriorityClass` fails.
pub fn set_process_eco_qos(
    identity: &ProcessIdentity,
    action: EcoQoSAction,
) -> anyhow::Result<EcoQoSOriginalState> {
    // SAFETY: Open with rights strictly needed for identity query and EcoQoS/priority update.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION,
            0,
            identity.pid,
        )
    };
    let handle = OwnedHandle::from_raw(raw).ok_or_else(|| {
        last_win32_error(&format!("OpenProcess(EcoQoS PID {}) failed", identity.pid))
    })?;

    verify_open_process_identity(&handle, identity)?;

    // Capture exact original state before mutating
    // SAFETY: Valid handle.
    let orig_prio_raw = unsafe { GetPriorityClass(handle.as_raw()) };
    let orig_prio = if orig_prio_raw == 0 {
        NORMAL_PRIORITY_CLASS
    } else {
        orig_prio_raw
    };
    let mut orig_ppts = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    // SAFETY: Valid handle.
    let queried_qos = unsafe {
        GetProcessInformation(
            handle.as_raw(),
            ProcessPowerThrottling,
            (&mut orig_ppts as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
            core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    } != 0;

    let original = EcoQoSOriginalState {
        priority_class: orig_prio,
        control_mask: if queried_qos {
            orig_ppts.ControlMask
        } else {
            0
        },
        state_mask: if queried_qos { orig_ppts.StateMask } else { 0 },
    };

    let (target_ctrl, target_state, target_prio) = match action {
        EcoQoSAction::Throttle => (
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            IDLE_PRIORITY_CLASS,
        ),
        EcoQoSAction::Restore(saved) => (
            saved.control_mask,
            saved.state_mask,
            if saved.priority_class == 0 {
                NORMAL_PRIORITY_CLASS
            } else {
                saved.priority_class
            },
        ),
    };

    let new_ppts = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: target_ctrl,
        StateMask: target_state,
    };
    // SAFETY: Applies documented Win32 EcoQoS state.
    let ok_qos = unsafe {
        SetProcessInformation(
            handle.as_raw(),
            ProcessPowerThrottling,
            (&new_ppts as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if ok_qos == 0 {
        return Err(last_win32_error("SetProcessInformation(EcoQoS) failed"));
    }

    // SAFETY: Sets priority class; if this fails, capture GetLastError BEFORE rolling back EcoQoS!
    let ok_prio = unsafe { SetPriorityClass(handle.as_raw(), target_prio) };
    if ok_prio == 0 {
        let err = last_win32_error("SetPriorityClass failed (rolled back EcoQoS)");
        let rollback = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: original.control_mask,
            StateMask: original.state_mask,
        };
        unsafe {
            SetProcessInformation(
                handle.as_raw(),
                ProcessPowerThrottling,
                (&rollback as *const PROCESS_POWER_THROTTLING_STATE).cast(),
                core::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
        }
        return Err(err);
    }

    Ok(original)
}

pub fn suspend_or_resume_process(identity: &ProcessIdentity, suspend: bool) -> anyhow::Result<()> {
    let nt_fn = resolve_nt_suspend(suspend)
        .ok_or_else(|| anyhow::anyhow!("ntdll suspend symbol missing"))?;

    // SAFETY: Opens process with suspend/resume + identity query rights.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SUSPEND_RESUME,
            0,
            identity.pid,
        )
    };
    let handle = OwnedHandle::from_raw(raw).ok_or_else(|| {
        last_win32_error(&format!(
            "OpenProcess(suspend={suspend}, PID {}) failed",
            identity.pid
        ))
    })?;

    verify_open_process_identity(&handle, identity)?;

    // SAFETY: Verified handle with PROCESS_SUSPEND_RESUME.
    let status = unsafe { nt_fn(handle.as_raw()) };
    if status < 0 {
        anyhow::bail!("NtSuspend/ResumeProcess failed with NTSTATUS 0x{status:08X}");
    }
    Ok(())
}

pub fn terminate_process_verified(
    identity: &ProcessIdentity,
    graceful_first: bool,
    grace_wait_ms: u64,
) -> anyhow::Result<()> {
    // SAFETY: Opens handle with identity query, wait, and terminate rights.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE,
            0,
            identity.pid,
        )
    };
    let handle = OwnedHandle::from_raw(raw).ok_or_else(|| {
        last_win32_error(&format!(
            "OpenProcess(terminate PID {}) failed",
            identity.pid
        ))
    })?;

    verify_open_process_identity(&handle, identity)?;

    if graceful_first {
        post_wm_close_to_pid(identity.pid);
        let wait_ms = grace_wait_ms.min(10_000) as u32;
        // SAFETY: `handle` has SYNCHRONIZE access.
        let wait_res = unsafe { WaitForSingleObject(handle.as_raw(), wait_ms) };
        if wait_res == WAIT_OBJECT_0 {
            return Ok(());
        }
        verify_open_process_identity(&handle, identity)?;
    }

    // SAFETY: Triple-identity re-verified right before termination.
    let ok = unsafe { TerminateProcess(handle.as_raw(), 1) };
    if ok == 0 {
        // Process may have exited cleanly in the tiny race window right before TerminateProcess.
        // SAFETY: Non-blocking check on handle exit signal.
        if unsafe { WaitForSingleObject(handle.as_raw(), 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        return Err(last_win32_error(&format!(
            "TerminateProcess(PID {}) failed",
            identity.pid
        )));
    }
    Ok(())
}

fn post_wm_close_to_pid(target_pid: u32) {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let target = lparam as u32;
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == target {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        1
    }
    // SAFETY: Synchronous EnumWindows sending WM_CLOSE to windows owned by `target_pid`.
    unsafe {
        EnumWindows(Some(cb), target_pid as LPARAM);
    }
}
