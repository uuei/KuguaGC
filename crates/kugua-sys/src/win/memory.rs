use crate::win::handles::{last_win32_error, to_wide_null, OwnedHandle};
use crate::win::process::verify_open_process_identity;
use chrono::Utc;
use kugua_domain::types::{MemoryAreas, MemorySnapshot, ProcessIdentity};
use std::ffi::c_void;
use std::sync::OnceLock;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows_sys::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};

const SYSTEM_FILE_CACHE_INFORMATION_EX: u32 = 81;
const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;
const SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION: u32 = 130;

const MEMORY_EMPTY_WORKING_SETS: i32 = 2;
const MEMORY_FLUSH_MODIFIED_LIST: i32 = 3;
const MEMORY_PURGE_STANDBY_LIST: i32 = 4;
const MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST: i32 = 5;

type NtSetSystemInformationFn =
    unsafe extern "system" fn(system_info_class: u32, info: *mut c_void, info_len: u32) -> i32;

static NT_SET_SYS_INFO: OnceLock<Option<NtSetSystemInformationFn>> = OnceLock::new();

#[repr(C)]
struct SystemFileCacheInformation {
    current_size: usize,
    peak_size: usize,
    page_fault_count: u32,
    minimum_working_set: usize,
    maximum_working_set: usize,
    current_size_including_transition_in_pages: usize,
    peak_size_including_transition_in_pages: usize,
    transition_repurpose_count: u32,
    flags: u32,
}

/// Exact Windows NT `MEMORY_COMBINE_INFORMATION_EX` layout (`Flags` is `ULONG` / `u32`).
#[repr(C)]
struct MemoryCombineInformationEx {
    handle: *mut c_void,
    pages_combined: usize,
    flags: u32,
}

pub fn query_memory_snapshot() -> anyhow::Result<MemorySnapshot> {
    let mut ms = MEMORYSTATUSEX {
        dwLength: core::mem::size_of::<MEMORYSTATUSEX>() as u32,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `ms.dwLength` is initialized to exact struct size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut ms) };
    if ok == 0 {
        return Err(last_win32_error("GlobalMemoryStatusEx failed"));
    }

    let used_phys = ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys);
    let used_commit = ms.ullTotalPageFile.saturating_sub(ms.ullAvailPageFile);
    Ok(MemorySnapshot {
        timestamp: Utc::now(),
        total_physical_bytes: ms.ullTotalPhys,
        available_physical_bytes: ms.ullAvailPhys,
        used_physical_bytes: used_phys,
        memory_load_percent: ms.dwMemoryLoad,
        total_commit_bytes: ms.ullTotalPageFile,
        used_commit_bytes: used_commit,
    })
}

pub fn trim_process_working_set(identity: &ProcessIdentity) -> anyhow::Result<u64> {
    // SAFETY: Opening process with minimal rights required for working-set trim & verification.
    let raw = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA,
            0,
            identity.pid,
        )
    };
    let handle = OwnedHandle::from_raw(raw).ok_or_else(|| {
        last_win32_error(&format!("OpenProcess(trim PID {}) failed", identity.pid))
    })?;

    verify_open_process_identity(&handle, identity)?;

    let before = query_handle_ws(handle.as_raw()).unwrap_or(0);

    // SAFETY: `handle` has PROCESS_SET_QUOTA and passed triple-identity check.
    let ok = unsafe { EmptyWorkingSet(handle.as_raw()) };
    if ok == 0 {
        // SAFETY: Passing usize::MAX (-1) requests OS working-set trim.
        let ok2 = unsafe { SetProcessWorkingSetSizeEx(handle.as_raw(), usize::MAX, usize::MAX, 0) };
        if ok2 == 0 {
            return Err(last_win32_error(&format!(
                "EmptyWorkingSet/SetProcessWorkingSetSizeEx failed for PID {}",
                identity.pid
            )));
        }
    }

    let after = query_handle_ws(handle.as_raw()).unwrap_or(before);
    Ok(before.saturating_sub(after))
}

fn query_handle_ws(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    // SAFETY: All-zero representation is valid for `PROCESS_MEMORY_COUNTERS`.
    let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { core::mem::zeroed() };
    pmc.cb = core::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `pmc.cb` matches struct size.
    let ok = unsafe { GetProcessMemoryInfo(handle, &mut pmc, pmc.cb) };
    if ok != 0 {
        Some(pmc.WorkingSetSize as u64)
    } else {
        None
    }
}

fn resolve_nt_set_system_information() -> anyhow::Result<NtSetSystemInformationFn> {
    let cached = *NT_SET_SYS_INFO.get_or_init(|| {
        let ntdll = to_wide_null("ntdll.dll");
        // SAFETY: ntdll.dll is always mapped in every Win32 process.
        let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
        if module.is_null() {
            return None;
        }
        // SAFETY: Null-terminated ASCII symbol name in ntdll.dll.
        let proc = unsafe { GetProcAddress(module, c"NtSetSystemInformation".as_ptr().cast()) }?;
        // SAFETY: Signature matches Windows NT `NtSetSystemInformation`.
        Some(unsafe {
            core::mem::transmute::<unsafe extern "system" fn() -> isize, NtSetSystemInformationFn>(
                proc,
            )
        })
    });
    cached.ok_or_else(|| anyhow::anyhow!("NtSetSystemInformation export not found in ntdll.dll"))
}

pub fn purge_system_memory(areas: MemoryAreas) -> anyhow::Result<()> {
    let nt_set = resolve_nt_set_system_information()?;
    let mut errors = Vec::new();

    if areas.working_sets {
        let mut cmd = MEMORY_EMPTY_WORKING_SETS;
        // SAFETY: Passing 4-byte SYSTEM_MEMORY_LIST_COMMAND for class 80.
        let status = unsafe {
            nt_set(
                SYSTEM_MEMORY_LIST_INFORMATION,
                (&mut cmd as *mut i32).cast(),
                core::mem::size_of::<i32>() as u32,
            )
        };
        if status < 0 {
            errors.push(format!("MemoryEmptyWorkingSets NTSTATUS=0x{status:08X}"));
        }
    }

    if areas.system_file_cache {
        // SAFETY: Zero-initialized so all padding bytes passed to kernel mode are deterministic 0.
        let mut cache_info: SystemFileCacheInformation = unsafe { core::mem::zeroed() };
        cache_info.minimum_working_set = usize::MAX;
        cache_info.maximum_working_set = usize::MAX;
        let status = unsafe {
            nt_set(
                SYSTEM_FILE_CACHE_INFORMATION_EX,
                (&mut cache_info as *mut SystemFileCacheInformation).cast(),
                core::mem::size_of::<SystemFileCacheInformation>() as u32,
            )
        };
        if status < 0 {
            errors.push(format!(
                "SystemFileCacheInformationEx NTSTATUS=0x{status:08X}"
            ));
        }
    }

    if areas.modified_page_list {
        let mut cmd = MEMORY_FLUSH_MODIFIED_LIST;
        // SAFETY: Passing 4-byte command for class 80.
        let status = unsafe {
            nt_set(
                SYSTEM_MEMORY_LIST_INFORMATION,
                (&mut cmd as *mut i32).cast(),
                core::mem::size_of::<i32>() as u32,
            )
        };
        if status < 0 {
            errors.push(format!("MemoryFlushModifiedList NTSTATUS=0x{status:08X}"));
        }
    }

    if areas.standby_list {
        let mut cmd = MEMORY_PURGE_STANDBY_LIST;
        // SAFETY: Passing 4-byte command for class 80.
        let status = unsafe {
            nt_set(
                SYSTEM_MEMORY_LIST_INFORMATION,
                (&mut cmd as *mut i32).cast(),
                core::mem::size_of::<i32>() as u32,
            )
        };
        if status < 0 {
            errors.push(format!("MemoryPurgeStandbyList NTSTATUS=0x{status:08X}"));
        }
    } else if areas.low_priority_standby {
        let mut cmd = MEMORY_PURGE_LOW_PRIORITY_STANDBY_LIST;
        // SAFETY: Passing 4-byte command for class 80.
        let status = unsafe {
            nt_set(
                SYSTEM_MEMORY_LIST_INFORMATION,
                (&mut cmd as *mut i32).cast(),
                core::mem::size_of::<i32>() as u32,
            )
        };
        if status < 0 {
            errors.push(format!(
                "MemoryPurgeLowPriorityStandbyList NTSTATUS=0x{status:08X}"
            ));
        }
    }

    if areas.combine_memory_lists {
        // SAFETY: Zero-initialized struct matching MEMORY_COMBINE_INFORMATION_EX.
        let mut combine: MemoryCombineInformationEx = unsafe { core::mem::zeroed() };
        let status = unsafe {
            nt_set(
                SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION,
                (&mut combine as *mut MemoryCombineInformationEx).cast(),
                core::mem::size_of::<MemoryCombineInformationEx>() as u32,
            )
        };
        if status < 0 {
            errors.push(format!("CombineMemoryLists NTSTATUS=0x{status:08X}"));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("{}", errors.join("; "))
    }
}
