use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows_sys::Win32::Foundation::{
    CloseHandle, FreeLibrary, GetLastError, LocalFree, BOOL, ERROR_ALREADY_EXISTS, ERROR_SUCCESS,
    HANDLE, HLOCAL, HMODULE, INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
    SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, CreateWellKnownSid, EqualSid, GetSecurityDescriptorDacl,
    GetTokenInformation, LookupPrivilegeValueW, TokenElevation, WinBuiltinAdministratorsSid,
    WinLocalSystemSid, ACL, DACL_SECURITY_INFORMATION, LUID_AND_ATTRIBUTES,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION,
    TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, GetFileAttributesW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_CLOSE_EVENT};
use windows_sys::Win32::System::Registry::{RegCloseKey, HKEY};
use windows_sys::Win32::System::RestartManager::RmEndSession;
use windows_sys::Win32::System::Services::{CloseServiceHandle, SC_HANDLE};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// RAII guard for Win32 `HANDLE`. Automatically closes valid handles on Drop.
#[derive(Debug)]
pub struct OwnedHandle(HANDLE);

// SAFETY: Win32 kernel object HANDLEs are process-wide and safe to send across threads.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    pub fn from_raw(raw: HANDLE) -> Option<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(raw))
        }
    }

    pub fn as_raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: Handle is uniquely owned by `OwnedHandle` and valid.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// RAII guard for Win32 `LocalAlloc` pointers.
pub struct OwnedLocalAlloc(pub *mut core::ffi::c_void);

// SAFETY: Win32 LocalAlloc buffers are process-heap memory safe to send/share across threads.
unsafe impl Send for OwnedLocalAlloc {}
unsafe impl Sync for OwnedLocalAlloc {}

impl Drop for OwnedLocalAlloc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Pointer was allocated by LocalAlloc and uniquely owned.
            unsafe {
                LocalFree(self.0 as HLOCAL);
            }
        }
    }
}

/// RAII guard for `LoadLibraryExW` module handles.
pub struct OwnedHModule(pub HMODULE);

// SAFETY: Loaded DLL module handles are process-global and safe to hold inside a Mutex/OnceLock.
unsafe impl Send for OwnedHModule {}

impl Drop for OwnedHModule {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Module handle obtained from LoadLibraryExW and uniquely owned.
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
}

/// RAII guard for Windows Restart Manager session handle.
pub struct OwnedRmSession(pub u32);

impl Drop for OwnedRmSession {
    fn drop(&mut self) {
        // SAFETY: Session handle obtained from RmStartSession.
        unsafe {
            RmEndSession(self.0);
        }
    }
}

/// RAII guard for Windows Service Control Manager handles.
pub struct OwnedScHandle(pub SC_HANDLE);

impl Drop for OwnedScHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: SC_HANDLE obtained from OpenSCManagerW / OpenServiceW / CreateServiceW.
            unsafe {
                CloseServiceHandle(self.0);
            }
        }
    }
}

/// RAII guard for Registry `HKEY`.
pub struct OwnedRegKey(pub HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: HKEY obtained from RegOpenKeyExW.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Checked UTF-16 null-terminated encoding that strictly rejects interior `\0` bytes.
pub fn to_wide_null_checked(s: &str) -> anyhow::Result<Vec<u16>> {
    if s.contains('\0') {
        anyhow::bail!("Refusing string containing interior NUL byte");
    }
    Ok(to_wide_null(s))
}

/// Checked double-null-terminated UTF-16 encoding for `SHFileOperationW` that rejects interior `\0`.
pub fn to_wide_double_null_checked(s: &str) -> anyhow::Result<Vec<u16>> {
    if s.contains('\0') {
        anyhow::bail!("Refusing path containing interior NUL byte (NUL smuggling blocked)");
    }
    Ok(OsStr::new(s).encode_wide().chain([0, 0]).collect())
}

pub fn last_win32_error(context: &str) -> anyhow::Error {
    // SAFETY: GetLastError reads thread-local error code with no preconditions.
    let code = unsafe { GetLastError() };
    anyhow::anyhow!("{context} (Win32 error 0x{code:08X})")
}

pub fn is_current_process_elevated() -> bool {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: GetCurrentProcess returns pseudo-handle; token is initialized by OpenProcessToken.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if ok == 0 {
        return false;
    }
    let Some(token_guard) = OwnedHandle::from_raw(token) else {
        return false;
    };
    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len: u32 = 0;
    // SAFETY: `elev` matches `TokenElevation` layout and size.
    let ok = unsafe {
        GetTokenInformation(
            token_guard.as_raw(),
            TokenElevation,
            (&mut elev as *mut TOKEN_ELEVATION).cast(),
            core::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    ok != 0 && elev.TokenIsElevated != 0
}

pub fn enable_privilege(privilege_name: &str) -> anyhow::Result<()> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: Opens current process token for privilege adjustment.
    let ok = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    };
    if ok == 0 {
        return Err(last_win32_error("OpenProcessToken failed"));
    }
    let token_guard = OwnedHandle::from_raw(token)
        .ok_or_else(|| anyhow::anyhow!("OpenProcessToken returned null handle"))?;

    let wide = to_wide_null_checked(privilege_name)?;
    let mut luid = LUID {
        LowPart: 0,
        HighPart: 0,
    };
    // SAFETY: `wide` is null-terminated UTF-16; `luid` is valid writable memory.
    let ok = unsafe { LookupPrivilegeValueW(ptr::null(), wide.as_ptr(), &mut luid) };
    if ok == 0 {
        return Err(last_win32_error(&format!(
            "LookupPrivilegeValueW({privilege_name}) failed"
        )));
    }

    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `tp` has PrivilegeCount = 1 matching the inline array length.
    let ok = unsafe {
        AdjustTokenPrivileges(
            token_guard.as_raw(),
            0,
            &tp,
            core::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(last_win32_error(&format!(
            "AdjustTokenPrivileges({privilege_name}) failed"
        )));
    }
    // AdjustTokenPrivileges returns TRUE even when ERROR_NOT_ALL_ASSIGNED occurs!
    // SAFETY: Reading last error immediately after AdjustTokenPrivileges.
    let last_err = unsafe { GetLastError() };
    if last_err != ERROR_SUCCESS {
        anyhow::bail!(
            "AdjustTokenPrivileges({privilege_name}) did not assign privilege (Win32 error 0x{last_err:08X})"
        );
    }
    Ok(())
}

static CTRL_STOP_FLAG: OnceLock<Mutex<Option<Arc<AtomicBool>>>> = OnceLock::new();

unsafe extern "system" fn console_ctrl_cb(ctrl_type: u32) -> BOOL {
    if let Some(lock) = CTRL_STOP_FLAG.get() {
        if let Ok(guard) = lock.lock() {
            if let Some(flag) = guard.as_ref() {
                flag.store(true, Ordering::SeqCst);
                if ctrl_type == CTRL_CLOSE_EVENT {
                    // Give the foreground service loop a short grace window to finish `shutdown_and_restore()`.
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                }
                return 1;
            }
        }
    }
    0
}

pub fn install_console_ctrl_handler(stop_flag: Arc<AtomicBool>) {
    let lock = CTRL_STOP_FLAG.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(stop_flag);
    }
    // SAFETY: Registers process-wide Ctrl+C/Break/Close handler to trigger clean EcoQoS restoration.
    unsafe {
        SetConsoleCtrlHandler(Some(console_ctrl_cb), 1);
    }
}

/// Ensures `%ProgramData%\KuguaGC` exists with an Admin/SYSTEM-only protected DACL
/// (`D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)`), is NOT a reparse point, and is owned strictly
/// by `NT AUTHORITY\SYSTEM` or `BUILTIN\Administrators`. Prevents pre-creation hijacking!
pub fn ensure_secure_service_data_dir(dir: &Path) -> anyhow::Result<()> {
    let dir_wide = to_wide_null_checked(&dir.to_string_lossy())?;
    let sddl = to_wide_null_checked("D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)")?;
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        )
    };
    if ok == 0 || sd.is_null() {
        return Err(last_win32_error(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW(ProgramData) failed",
        ));
    }
    let sd_guard = OwnedLocalAlloc(sd);
    let sa = SECURITY_ATTRIBUTES {
        nLength: core::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd_guard.0,
        bInheritHandle: 0,
    };

    // SAFETY: Creates directory atomically with protected SY/BA-only DACL.
    let created = unsafe { CreateDirectoryW(dir_wide.as_ptr(), &sa) };
    if created == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_ALREADY_EXISTS {
            anyhow::bail!(
                "Failed to create secure service data dir {} (0x{err:08X})",
                dir.display()
            );
        }
    }

    // Verify existing/created directory is a real directory and NOT a reparse point / junction!
    let attrs = unsafe { GetFileAttributesW(dir_wide.as_ptr()) };
    if attrs == INVALID_FILE_ATTRIBUTES
        || (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0
        || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    {
        anyhow::bail!(
            "Service data directory {} is missing, not a directory, or a reparse point",
            dir.display()
        );
    }

    // Verify owner SID is strictly NT AUTHORITY\SYSTEM or BUILTIN\Administrators!
    let mut owner_sid: PSID = ptr::null_mut();
    let mut info_sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let rc = unsafe {
        GetNamedSecurityInfoW(
            dir_wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner_sid,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut info_sd,
        )
    };
    if rc != ERROR_SUCCESS || info_sd.is_null() || owner_sid.is_null() {
        anyhow::bail!(
            "Failed to verify owner SID of service data dir {} (0x{rc:08X})",
            dir.display()
        );
    }
    let _info_guard = OwnedLocalAlloc(info_sd);

    let mut sys_sid = [0u8; 68];
    let mut sys_len = sys_sid.len() as u32;
    let mut adm_sid = [0u8; 68];
    let mut adm_len = adm_sid.len() as u32;
    let ok_sys = unsafe {
        CreateWellKnownSid(
            WinLocalSystemSid,
            ptr::null_mut(),
            sys_sid.as_mut_ptr().cast(),
            &mut sys_len,
        )
    } != 0;
    let ok_adm = unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            ptr::null_mut(),
            adm_sid.as_mut_ptr().cast(),
            &mut adm_len,
        )
    } != 0;

    let trusted = (ok_sys && unsafe { EqualSid(owner_sid, sys_sid.as_mut_ptr().cast()) } != 0)
        || (ok_adm && unsafe { EqualSid(owner_sid, adm_sid.as_mut_ptr().cast()) } != 0);
    if !trusted {
        anyhow::bail!(
            "Untrusted owner on service data directory {} (must be SYSTEM or Administrators)",
            dir.display()
        );
    }

    // Re-apply the protected SY/BA-only DACL via SetNamedSecurityInfoW so pre-existing/upgraded
    // directories can never retain weaker inherited ACEs!
    let mut dacl_present: BOOL = 0;
    let mut dacl_ptr: *mut ACL = ptr::null_mut();
    let mut dacl_defaulted: BOOL = 0;
    let ok_dacl = unsafe {
        GetSecurityDescriptorDacl(
            sd_guard.0,
            &mut dacl_present,
            &mut dacl_ptr,
            &mut dacl_defaulted,
        )
    };
    if ok_dacl == 0 || dacl_present == 0 || dacl_ptr.is_null() {
        return Err(last_win32_error(
            "GetSecurityDescriptorDacl failed for service data dir",
        ));
    }
    let mut dir_wide_mut = dir_wide;
    let set_rc = unsafe {
        SetNamedSecurityInfoW(
            dir_wide_mut.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl_ptr,
            ptr::null_mut(),
        )
    };
    if set_rc != ERROR_SUCCESS {
        anyhow::bail!(
            "Failed to enforce protected DACL on service data directory {} (0x{set_rc:08X})",
            dir.display()
        );
    }
    Ok(())
}

/// Relaunches the current executable with UAC elevation (`ShellExecuteW(..., "runas", ...)`).
pub fn relaunch_self_elevated() -> anyhow::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = std::env::current_exe()?;
    let verb = to_wide_null_checked("runas")?;
    let file = to_wide_null_checked(&exe.to_string_lossy())?;
    let dir_wide = exe
        .parent()
        .map(|p| to_wide_null_checked(&p.to_string_lossy()))
        .transpose()?;
    let dir_ptr = dir_wide.as_ref().map(|w| w.as_ptr()).unwrap_or(ptr::null());

    // SAFETY: All non-null pointers are NUL-terminated UTF-16 buffers alive across ShellExecuteW.
    let rc = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            ptr::null(),
            dir_ptr,
            SW_SHOWNORMAL,
        )
    } as usize;
    if rc <= 32 {
        anyhow::bail!("ShellExecuteW(runas) failed or was canceled by user (code {rc})");
    }
    Ok(())
}

/// RAII guard that switches the current worker thread into Windows Background I/O + Low CPU mode
/// (`THREAD_MODE_BACKGROUND_BEGIN`) so Quiet scans never stutter foreground apps or saturate SSDs.
pub struct WinBackgroundIoGuard {
    active: bool,
}

impl WinBackgroundIoGuard {
    pub fn enter() -> Self {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        // SAFETY: Current thread pseudo-handle; toggles thread background I/O priority cleanly.
        let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
        Self { active: ok != 0 }
    }
}

impl Drop for WinBackgroundIoGuard {
    fn drop(&mut self) {
        if self.active {
            use windows_sys::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_END,
            };
            // SAFETY: Restores prior thread priority/I/O priority paired with BEGIN.
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
            }
        }
    }
}

/// Applies native Windows 11 DWM rounded window corners (`DWMWCP_ROUND`) and synchronizes
/// `DWMWA_USE_IMMERSIVE_DARK_MODE` on a frameless top-level `HWND`. Gracefully no-ops on Win10.
pub fn apply_win11_frameless_dwm(hwnd_raw: isize, dark_mode: bool) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND,
    };

    if hwnd_raw == 0 {
        return;
    }
    let hwnd = hwnd_raw as windows_sys::Win32::Foundation::HWND;
    let corner_pref: u32 = DWMWCP_ROUND as u32;
    let dark_val: i32 = i32::from(dark_mode);

    // SAFETY: Valid top-level HWND passed from tao; stack scalars match exact attribute sizes.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const corner_pref).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const dark_val).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }
}

/// Displays a native Win32 error MessageBox so fatal startup issues are NEVER hidden silently
/// under `#![windows_subsystem = "windows"]`.
pub fn show_native_error_dialog(title: &str, message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_TOPMOST,
    };

    let clean_title = title.replace('\0', " ");
    let clean_msg = message.replace('\0', " ");
    let title_w = to_wide_null(&clean_title);
    let msg_w = to_wide_null(&clean_msg);
    // SAFETY: Both pointers are NUL-terminated UTF-16 buffers alive across MessageBoxW.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            msg_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR | MB_TOPMOST,
        );
    }
}
