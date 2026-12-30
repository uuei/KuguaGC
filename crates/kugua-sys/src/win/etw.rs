//! Zero-polling Windows ETW consumer subscribing to `Microsoft-Windows-Kernel-Process`
//! (`{22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716}`).
//! - Verifies `ProviderId == KERNEL_PROCESS_PROVIDER`.
//! - Version-aware parsing for Windows 10 2004+ / Windows 11 v3 ProcessStart & v2 ProcessStop
//!   (`ProcessSequenceNumber` 8-byte field shift).
//! - 8-byte aligned `Vec<u64>` backing buffer for `EVENT_TRACE_PROPERTIES`.
//! - Cleanly stops session and joins worker thread in `ProcessStreamHandle::drop`.

use crate::win::handles::to_wide_null;
use crate::ProcessStreamHandle;
use chrono::Utc;
use kugua_domain::types::ProcessEvent;
use std::ptr;
use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, OnceLock};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW,
    CONTROLTRACE_HANDLE, ENABLE_TRACE_PARAMETERS, EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD,
    EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW, EVENT_TRACE_PROPERTIES,
    EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, TRACE_LEVEL_INFORMATION, WNODE_FLAG_TRACED_GUID,
};

const SESSION_NAME: &str = "KuguaGCKernelProcessTrace";

// Microsoft-Windows-Kernel-Process {22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716}
const KERNEL_PROCESS_PROVIDER: GUID = GUID {
    data1: 0x22FB_2CD6,
    data2: 0x0E7B,
    data3: 0x422B,
    data4: [0xA0, 0xC7, 0x2F, 0xAD, 0x1F, 0xD0, 0xE7, 0x16],
};

const WINEVENT_KEYWORD_PROCESS: u64 = 0x10;
const EVENT_ID_PROCESS_START: u16 = 1;
const EVENT_ID_PROCESS_STOP: u16 = 2;

static ETW_SENDER: OnceLock<Mutex<Option<SyncSender<ProcessEvent>>>> = OnceLock::new();

fn sender_slot() -> &'static Mutex<Option<SyncSender<ProcessEvent>>> {
    ETW_SENDER.get_or_init(|| Mutex::new(None))
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

unsafe extern "system" fn event_record_callback(record: *mut EVENT_RECORD) {
    if record.is_null() {
        return;
    }
    let rec = &*record;
    if !guid_eq(&rec.EventHeader.ProviderId, &KERNEL_PROCESS_PROVIDER) {
        return;
    }

    let event_id = rec.EventHeader.EventDescriptor.Id;
    let version = rec.EventHeader.EventDescriptor.Version;
    if event_id != EVENT_ID_PROCESS_START && event_id != EVENT_ID_PROCESS_STOP {
        return;
    }

    let user_data = if rec.UserData.is_null() || rec.UserDataLength == 0 {
        &[][..]
    } else {
        core::slice::from_raw_parts(rec.UserData.cast::<u8>(), rec.UserDataLength as usize)
    };

    let ts = Utc::now();
    let event = match event_id {
        EVENT_ID_PROCESS_START => {
            // Windows 10 2004+ / Windows 11 ProcessStart v3 inserts 8-byte ProcessSequenceNumber at offset 4:
            // v3+: ProcessID@0 (u32), ProcessSequenceNumber@4 (u64), CreateTime@12 (u64), ParentProcessID@20 (u32)
            // v0..=v2: ProcessID@0 (u32), CreateTime@4 (u64), ParentProcessID@12 (u32)
            let (pid, ct, ppid, path_scan_start) = if version >= 3 {
                if user_data.len() < 24 {
                    return;
                }
                let pid = read_u32_le(user_data, 0);
                let ct = read_u64_le(user_data, 12);
                let ppid = read_u32_le(user_data, 20);
                (pid, ct, ppid, 36usize)
            } else {
                if user_data.len() < 16 {
                    return;
                }
                let pid = read_u32_le(user_data, 0);
                let ct = read_u64_le(user_data, 4);
                let ppid = read_u32_le(user_data, 12);
                (pid, ct, ppid, 24usize)
            };

            let image_path = extract_first_utf16_exe_path(user_data, path_scan_start);
            let name = image_path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or("")
                .to_string();
            ProcessEvent::Started {
                pid,
                ppid,
                creation_time_100ns: ct,
                name,
                image_path,
                cmdline: String::new(),
                timestamp: ts,
            }
        }
        EVENT_ID_PROCESS_STOP => {
            // ProcessStop v2+ inserts 8-byte ProcessSequenceNumber at offset 4:
            // v2+: ProcessID@0 (u32), ProcessSequenceNumber@4 (u64), CreateTime@12 (u64)
            // v0..=v1: ProcessID@0 (u32), CreateTime@4 (u64)
            let (pid, ct) = if version >= 2 {
                if user_data.len() < 20 {
                    return;
                }
                (read_u32_le(user_data, 0), read_u64_le(user_data, 12))
            } else {
                if user_data.len() < 12 {
                    return;
                }
                (read_u32_le(user_data, 0), read_u64_le(user_data, 4))
            };
            ProcessEvent::Exited {
                pid,
                creation_time_100ns: ct,
                timestamp: ts,
            }
        }
        _ => return,
    };

    // Strictly non-blocking dispatch inside ETW callback.
    if let Ok(guard) = sender_slot().try_lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.try_send(event);
        }
    }
}

#[inline]
fn read_u32_le(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

#[inline]
fn read_u64_le(data: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        data[off],
        data[off + 1],
        data[off + 2],
        data[off + 3],
        data[off + 4],
        data[off + 5],
        data[off + 6],
        data[off + 7],
    ])
}

/// Scans UTF-16LE image path without inner-loop heap allocations.
fn extract_first_utf16_exe_path(data: &[u8], start_scan: usize) -> String {
    if data.len() < start_scan + 10 {
        return String::new();
    }
    let mut off = start_scan;
    while off + 10 <= data.len() {
        let ch0 = u16::from_le_bytes([data[off], data[off + 1]]);
        if ch0 == b'\\' as u16 || (ch0 >= b'A' as u16 && ch0 <= b'z' as u16) {
            let mut end = off;
            let mut valid = true;
            while end + 1 < data.len() && (end - off) < 2048 {
                let u = u16::from_le_bytes([data[end], data[end + 1]]);
                if u == 0 {
                    break;
                }
                if u < 0x20 || u == 0xFFFF {
                    valid = false;
                    break;
                }
                end += 2;
            }
            if valid && end >= off + 10 {
                // Check trailing ".exe" using full UTF-16 code units before allocating String.
                let tail = &data[end - 8..end];
                let u0 = u16::from_le_bytes([tail[0], tail[1]]);
                let u1 = u16::from_le_bytes([tail[2], tail[3]]);
                let u2 = u16::from_le_bytes([tail[4], tail[5]]);
                let u3 = u16::from_le_bytes([tail[6], tail[7]]);
                let is_exe = u0 == 0x002E
                    && (u1 == 0x0065 || u1 == 0x0045)
                    && (u2 == 0x0078 || u2 == 0x0058)
                    && (u3 == 0x0065 || u3 == 0x0045);
                if is_exe {
                    let utf16: Vec<u16> = data[off..end]
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    return String::from_utf16_lossy(&utf16);
                }
            }
        }
        off += 2;
    }
    String::new()
}

/// Allocates an 8-byte aligned `Vec<u64>` backing buffer for `EVENT_TRACE_PROPERTIES`
/// with ample trailing space for logger name.
fn alloc_trace_properties_buffer() -> Vec<u64> {
    let props_size = core::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total_bytes = props_size + 4096;
    let words = total_bytes.div_ceil(8);
    let mut buf = vec![0u64; words];
    // SAFETY: `buf` is 8-byte aligned, zero-initialized, and >= size_of::<EVENT_TRACE_PROPERTIES>().
    unsafe {
        let props = &mut *(buf.as_mut_ptr().cast::<EVENT_TRACE_PROPERTIES>());
        props.Wnode.BufferSize = (words * 8) as u32;
        props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        props.Wnode.ClientContext = 1; // QPC clock resolution
        props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        props.LoggerNameOffset = props_size as u32;
        props.LogFileNameOffset = 0; // Real-time-only session (no ETL file)
    }
    buf
}

fn stop_existing_session(session_wide: &[u16]) {
    let mut buf = alloc_trace_properties_buffer();
    let handle = CONTROLTRACE_HANDLE { Value: 0 };
    // SAFETY: Stops any trace session with `SESSION_NAME`.
    unsafe {
        ControlTraceW(
            handle,
            session_wide.as_ptr(),
            buf.as_mut_ptr().cast(),
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

pub fn start_kernel_process_etw(
    tx: SyncSender<ProcessEvent>,
) -> anyhow::Result<Option<ProcessStreamHandle>> {
    if !crate::win::handles::is_current_process_elevated() {
        tracing::info!(
            "ETW kernel process stream skipped (non-elevated portable mode); using snapshot lineage."
        );
        return Ok(None);
    }

    let session_wide = to_wide_null(SESSION_NAME);
    stop_existing_session(&session_wide);

    let mut props_buf = alloc_trace_properties_buffer();
    let mut session_handle = CONTROLTRACE_HANDLE { Value: 0 };

    // SAFETY: `props_buf` is 8-byte aligned `EVENT_TRACE_PROPERTIES` with trailing name space.
    let status = unsafe {
        StartTraceW(
            &mut session_handle,
            session_wide.as_ptr(),
            props_buf.as_mut_ptr().cast(),
        )
    };
    if status != ERROR_SUCCESS || session_handle.Value == 0 {
        tracing::warn!(
            "StartTraceW failed with Win32 status {status}; falling back to snapshot lineage"
        );
        return Ok(None);
    }

    let enable_params = ENABLE_TRACE_PARAMETERS {
        Version: 2,
        EnableProperty: 0,
        ControlFlags: 0,
        SourceId: GUID {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        },
        EnableFilterDesc: ptr::null_mut(),
        FilterDescCount: 0,
    };

    // SAFETY: Enables Microsoft-Windows-Kernel-Process process start/stop keyword.
    let en_status = unsafe {
        EnableTraceEx2(
            session_handle,
            &KERNEL_PROCESS_PROVIDER,
            EVENT_CONTROL_CODE_ENABLE_PROVIDER,
            TRACE_LEVEL_INFORMATION as u8,
            WINEVENT_KEYWORD_PROCESS,
            0,
            0,
            &enable_params,
        )
    };
    if en_status != ERROR_SUCCESS {
        stop_existing_session(&session_wide);
        tracing::warn!(
            "EnableTraceEx2 failed with status {en_status}; falling back to snapshot lineage"
        );
        return Ok(None);
    }

    if let Ok(mut guard) = sender_slot().lock() {
        *guard = Some(tx);
    }

    let mut logger_name = session_wide.clone();
    // SAFETY: Zero-initialized EVENT_TRACE_LOGFILEW.
    let mut logfile: EVENT_TRACE_LOGFILEW = unsafe { core::mem::zeroed() };
    logfile.LoggerName = logger_name.as_mut_ptr();
    logfile.Anonymous1.ProcessTraceMode =
        PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    logfile.Anonymous2.EventRecordCallback = Some(event_record_callback);

    // SAFETY: `logfile` references valid null-terminated session name for OpenTraceW.
    let trace_handle = unsafe { OpenTraceW(&mut logfile) };
    if trace_handle.Value == INVALID_HANDLE_VALUE as usize as u64 || trace_handle.Value == u64::MAX
    {
        if let Ok(mut guard) = sender_slot().lock() {
            *guard = None;
        }
        stop_existing_session(&session_wide);
        return Ok(None);
    }

    let handle_val = trace_handle.Value;
    let closed_once = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_closed = std::sync::Arc::clone(&closed_once);
    let worker_res = std::thread::Builder::new()
        .name("kugua-etw-consumer".to_string())
        .spawn(move || {
            let _keep_name = logger_name;
            let h = PROCESSTRACE_HANDLE { Value: handle_val };
            // SAFETY: Blocks until session is stopped or CloseTrace wakes ProcessTrace.
            unsafe {
                ProcessTrace(&h, 1, ptr::null(), ptr::null());
                if !worker_closed.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    CloseTrace(h);
                }
            }
        });

    let worker = match worker_res {
        Ok(jh) => jh,
        Err(err) => {
            if let Ok(mut guard) = sender_slot().lock() {
                *guard = None;
            }
            // SAFETY: Clean up opened trace handle & session when thread spawn fails.
            unsafe {
                if !closed_once.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    CloseTrace(PROCESSTRACE_HANDLE { Value: handle_val });
                }
            }
            stop_existing_session(&session_wide);
            return Err(err.into());
        }
    };

    let stop_wide = session_wide;
    Ok(Some(ProcessStreamHandle::new(move || {
        if let Ok(mut guard) = sender_slot().lock() {
            *guard = None;
        }
        stop_existing_session(&stop_wide);
        // SAFETY: Documented Win32 mechanism to immediately wake a blocking real-time ProcessTrace.
        unsafe {
            if !closed_once.swap(true, std::sync::atomic::Ordering::AcqRel) {
                CloseTrace(PROCESSTRACE_HANDLE { Value: handle_val });
            }
        }
        let _ = worker.join();
    })))
}
