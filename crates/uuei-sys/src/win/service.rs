//! Hardened Windows Service Control Manager (SCM) lifecycle for `UueiPulseService`.
//! - Proper `dwWaitHint` (0 for RUNNING/STOPPED, 15_000 for PENDING) & incrementing `dwCheckPoint`.
//! - Returns `ERROR_CALL_NOT_IMPLEMENTED` for unknown controls.
//! - Reports non-zero `dwWin32ExitCode` if service runtime fails.
//! - `install_service` handles `ERROR_SERVICE_EXISTS` via `ChangeServiceConfigW` for clean upgrades.
//! - `uninstall_service` stops and waits for `SERVICE_STOPPED` before calling `DeleteService`.

use crate::win::handles::{last_win32_error, to_wide_null_checked, OwnedScHandle};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use uuei_domain::SERVICE_NAME;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CALL_NOT_IMPLEMENTED, ERROR_GEN_FAILURE, ERROR_SERVICE_EXISTS,
    ERROR_SUCCESS, NO_ERROR,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, ControlService, CreateServiceW, DeleteService, OpenSCManagerW,
    OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SetServiceStatus,
    StartServiceCtrlDispatcherW, SC_MANAGER_ALL_ACCESS, SERVICE_ACCEPT_SHUTDOWN,
    SERVICE_ACCEPT_STOP, SERVICE_AUTO_START, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN,
    SERVICE_CONTROL_STOP, SERVICE_ERROR_NORMAL, SERVICE_NO_CHANGE, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
    SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

type ServiceStartCb = Box<dyn FnOnce(Arc<AtomicBool>) -> anyhow::Result<()> + Send + 'static>;

struct ScmState {
    stop_flag: Arc<AtomicBool>,
    status_handle: usize,
    checkpoint: AtomicU32,
    on_start: Option<ServiceStartCb>,
}

static SCM_STATE: OnceLock<Mutex<Option<ScmState>>> = OnceLock::new();

fn scm_slot() -> &'static Mutex<Option<ScmState>> {
    SCM_STATE.get_or_init(|| Mutex::new(None))
}

unsafe extern "system" fn ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut core::ffi::c_void,
    _context: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            if let Ok(guard) = scm_slot().lock() {
                if let Some(st) = guard.as_ref() {
                    st.stop_flag.store(true, Ordering::SeqCst);
                    let cp = st.checkpoint.fetch_add(1, Ordering::Relaxed) + 1;
                    report_status(
                        st.status_handle as SERVICE_STATUS_HANDLE,
                        SERVICE_STOP_PENDING,
                        NO_ERROR,
                        cp,
                    );
                }
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

/// Transitions SCM state from `SERVICE_START_PENDING` to `SERVICE_RUNNING` right after
/// `IpcServer::bind` succeeds so `sc start` never observes a premature or failed `RUNNING` state.
pub fn notify_service_ready() {
    if let Ok(guard) = scm_slot().lock() {
        if let Some(st) = guard.as_ref() {
            if st.status_handle != 0 {
                report_status(
                    st.status_handle as SERVICE_STATUS_HANDLE,
                    SERVICE_RUNNING,
                    NO_ERROR,
                    0,
                );
            }
        }
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let Ok(svc_name) = to_wide_null_checked(SERVICE_NAME) else {
        return;
    };
    let status_handle =
        RegisterServiceCtrlHandlerExW(svc_name.as_ptr(), Some(ctrl_handler), ptr::null_mut());
    if status_handle.is_null() {
        return;
    }

    report_status(status_handle, SERVICE_START_PENDING, NO_ERROR, 1);

    let (stop_flag, cb) = {
        let mut guard = scm_slot().lock().expect("scm mutex poisoned");
        let Some(st) = guard.as_mut() else {
            report_status(status_handle, SERVICE_STOPPED, ERROR_GEN_FAILURE, 0);
            return;
        };
        st.status_handle = status_handle as usize;
        (Arc::clone(&st.stop_flag), st.on_start.take())
    };

    let exit_code = match cb {
        Some(run) => match run(stop_flag) {
            Ok(()) => NO_ERROR,
            Err(err) => {
                tracing::error!("UueiPulseService exited with error: {err}");
                ERROR_GEN_FAILURE
            }
        },
        None => ERROR_GEN_FAILURE,
    };

    report_status(status_handle, SERVICE_STOPPED, exit_code, 0);
}

fn report_status(
    handle: SERVICE_STATUS_HANDLE,
    current_state: u32,
    win32_exit_code: u32,
    checkpoint: u32,
) {
    let is_pending =
        current_state == SERVICE_START_PENDING || current_state == SERVICE_STOP_PENDING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: current_state,
        dwControlsAccepted: if current_state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: win32_exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: if is_pending { checkpoint.max(1) } else { 0 },
        dwWaitHint: if is_pending { 15_000 } else { 0 },
    };
    // SAFETY: `handle` obtained from `RegisterServiceCtrlHandlerExW`.
    unsafe {
        SetServiceStatus(handle, &status);
    }
}

pub fn dispatch_service(on_start: ServiceStartCb) -> anyhow::Result<()> {
    {
        let mut guard = scm_slot().lock().expect("scm mutex poisoned");
        *guard = Some(ScmState {
            stop_flag: Arc::new(AtomicBool::new(false)),
            status_handle: 0,
            checkpoint: AtomicU32::new(1),
            on_start: Some(on_start),
        });
    }
    let mut name = to_wide_null_checked(SERVICE_NAME)?;
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: Null-terminated service table passed to SCM dispatcher.
    let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if ok == 0 {
        return Err(last_win32_error("StartServiceCtrlDispatcherW failed"));
    }
    Ok(())
}

pub fn install_service(exe_path: &Path) -> anyhow::Result<()> {
    // Pre-create `%ProgramData%\UueiPulse` with protected Admin/SYSTEM-only DACL at install time!
    let data_dir = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"))
        .join("UueiPulse");
    crate::win::handles::ensure_secure_service_data_dir(&data_dir)?;

    // SAFETY: Connects to local SCM database with admin rights.
    let scm_raw = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if scm_raw.is_null() {
        return Err(last_win32_error(
            "OpenSCManagerW failed (Administrator required)",
        ));
    }
    let scm = OwnedScHandle(scm_raw);

    let name = to_wide_null_checked(SERVICE_NAME)?;
    let display = to_wide_null_checked("UueiPulse Background Governor & Memory Service (uuei)")?;
    let quoted_bin = to_wide_null_checked(&format!("\"{}\" --service", exe_path.display()))?;

    // SAFETY: Registers `UueiPulseService` running under LocalSystem with automatic start.
    let svc_raw = unsafe {
        CreateServiceW(
            scm.0,
            name.as_ptr(),
            display.as_ptr(),
            0x000F_01FF,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            quoted_bin.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
        )
    };
    if !svc_raw.is_null() {
        let _svc = OwnedScHandle(svc_raw);
        return Ok(());
    }

    let err = unsafe { GetLastError() };
    if err == ERROR_SERVICE_EXISTS {
        // Clean in-place upgrade: update binary path & display name on existing service.
        let existing_raw = unsafe { OpenServiceW(scm.0, name.as_ptr(), 0x000F_01FF) };
        if existing_raw.is_null() {
            return Err(last_win32_error("OpenServiceW(upgrade) failed"));
        }
        let existing = OwnedScHandle(existing_raw);
        let ok = unsafe {
            ChangeServiceConfigW(
                existing.0,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                quoted_bin.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                display.as_ptr(),
            )
        };
        if ok == 0 {
            let _ = SERVICE_NO_CHANGE;
            return Err(last_win32_error("ChangeServiceConfigW failed"));
        }
        return Ok(());
    }
    Err(anyhow::anyhow!(
        "CreateServiceW(UueiPulseService) failed (Win32 error 0x{err:08X})"
    ))
}

pub fn uninstall_service() -> anyhow::Result<()> {
    // SAFETY: Connects to local SCM database.
    let scm_raw = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_ALL_ACCESS) };
    if scm_raw.is_null() {
        return Err(last_win32_error(
            "OpenSCManagerW failed (Administrator required)",
        ));
    }
    let scm = OwnedScHandle(scm_raw);

    let name = to_wide_null_checked(SERVICE_NAME)?;
    // SAFETY: Opens existing `UueiPulseService` with stop + query + delete access.
    let svc_raw = unsafe { OpenServiceW(scm.0, name.as_ptr(), 0x0001_0024) };
    if svc_raw.is_null() {
        return Err(last_win32_error("OpenServiceW(UueiPulseService) failed"));
    }
    let svc = OwnedScHandle(svc_raw);

    // Gracefully stop running service and wait up to 15s for SERVICE_STOPPED before DeleteService.
    let mut status: SERVICE_STATUS = unsafe { core::mem::zeroed() };
    let _ = unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut status) };
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if unsafe { QueryServiceStatus(svc.0, &mut status) } != 0
            && status.dwCurrentState == SERVICE_STOPPED
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    // SAFETY: Marks stopped `UueiPulseService` for removal from SCM.
    let ok = unsafe { DeleteService(svc.0) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code != ERROR_SUCCESS {
            return Err(anyhow::anyhow!("DeleteService failed (0x{code:08X})"));
        }
    }
    Ok(())
}
