//! Hardened Windows Named Pipe (`\\.\pipe\uuei-pulse-ipc`) server and client:
//! - Eager `FILE_FLAG_FIRST_PIPE_INSTANCE` bind + pre-accept replenishment eliminates pipe-squatting gaps!
//! - SDDL `D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)` blocks Low-Integrity,
//!   AppContainer, Anonymous, and remote network clients (`PIPE_REJECT_REMOTE_CLIENTS`).
//! - Server extracts authoritative `PeerCredentials { pid, is_elevated_admin }` via
//!   `GetNamedPipeClientProcessId` + `OpenProcessToken` (`TokenElevation` + `SYSTEM`/`Administrators` SID)
//!   so Medium-Integrity standard users can NEVER execute privileged `LocalSystem` mutations!
//! - Client verifies `GetNamedPipeServerProcessId` belongs to `SYSTEM`, `Administrators`, or the
//!   current user's own SID, defeating local pipe-squatter spoofing!
//! - RAII `OverlappedCancelGuard` guarantees `CancelIoEx` + blocking `GetOverlappedResult` on every
//!   non-completed exit path (zero `OVERLAPPED` stack UAF!).
//! - Total `Instant` deadlines prevent per-chunk slowloris, while configurable `read_frame_timeout`
//!   lets long-running scans (`$MFT`, BLAKE3 dedup, cleanup plans) finish without 5s timeouts.

use crate::pipe::{PeerCredentials, DEFAULT_IPC_TIMEOUT_MS, MAX_IPC_FRAME_BYTES};
use crate::win::handles::{last_win32_error, to_wide_null_checked, OwnedHandle, OwnedLocalAlloc};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_IO_PENDING, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, EqualSid, GetTokenInformation, TokenElevation, TokenGroups, TokenUser,
    WinBuiltinAdministratorsSid, WinLocalSystemSid, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SID_AND_ATTRIBUTES, TOKEN_ELEVATION,
    TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    WaitNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

/// Protected DACL allowing SYSTEM, Administrators, and Interactive Users at Medium+ Integrity
/// (blocks Low-Integrity, AppContainer, Anonymous, Everyone, and Remote SMB clients).
/// All mutating commands additionally require `PeerCredentials::is_elevated_admin == true` server-side!
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)";
const SE_GROUP_ENABLED_FLAG: u32 = 0x0000_0004;

/// RAII stack guard guaranteeing any in-flight overlapped IRP is canceled and drained
/// BEFORE `&mut OVERLAPPED` leaves the stack frame on any error, timeout, or early return.
struct OverlappedCancelGuard<'a> {
    handle: HANDLE,
    ov: &'a mut OVERLAPPED,
    armed: bool,
}

impl<'a> OverlappedCancelGuard<'a> {
    fn new(handle: HANDLE, ov: &'a mut OVERLAPPED) -> Self {
        Self {
            handle,
            ov,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for OverlappedCancelGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            // SAFETY: Cancels pending overlapped operation and waits synchronously until the kernel
            // releases `self.ov` before `self.ov` is popped from the stack!
            unsafe {
                CancelIoEx(self.handle, self.ov);
                let mut dummy: u32 = 0;
                GetOverlappedResult(self.handle, self.ov, &mut dummy, 1);
            }
        }
    }
}

pub struct IpcServerEndpoint {
    pipe_name_wide: Vec<u16>,
    cached_sd: OwnedLocalAlloc,
    /// Pre-created listening instance held open across requests so no zero-instance squatting gap exists!
    pending_instance: Mutex<Option<OwnedHandle>>,
}

impl IpcServerEndpoint {
    pub fn bind(pipe_name: &str) -> anyhow::Result<Self> {
        let pipe_name_wide = to_wide_null_checked(pipe_name)?;
        let cached_sd = build_pipe_security_descriptor()?;
        let first_handle = create_pipe_instance(&pipe_name_wide, &cached_sd, true)?;
        Ok(Self {
            pipe_name_wide,
            cached_sd,
            pending_instance: Mutex::new(Some(first_handle)),
        })
    }

    pub fn accept_one(&self) -> anyhow::Result<IpcClientStream> {
        let never = AtomicBool::new(false);
        self.accept_until(&never)?
            .ok_or_else(|| anyhow::anyhow!("IPC accept canceled"))
    }

    /// Overlapped stoppable accept: replenishes the next listening instance BEFORE `ConnectNamedPipe`
    /// so even an error path can never leave a zero-instance pipe-squatting window.
    pub fn accept_until(&self, stop_flag: &AtomicBool) -> anyhow::Result<Option<IpcClientStream>> {
        let handle = {
            let mut guard = self.pending_instance.lock().expect("pipe mutex poisoned");
            let current = match guard.take() {
                Some(h) => h,
                None => create_pipe_instance(&self.pipe_name_wide, &self.cached_sd, false)?,
            };
            // Pre-create next listening instance BEFORE entering ConnectNamedPipe!
            if !stop_flag.load(Ordering::Relaxed) {
                if let Ok(next) = create_pipe_instance(&self.pipe_name_wide, &self.cached_sd, false)
                {
                    *guard = Some(next);
                }
            }
            current
        };

        // SAFETY: Manual-reset unnamed event owned by `OwnedHandle`.
        let ev_raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        let ev = OwnedHandle::from_raw(ev_raw)
            .ok_or_else(|| last_win32_error("CreateEventW(IPC accept) failed"))?;

        // SAFETY: Zero-initialized OVERLAPPED struct with valid manual-reset hEvent.
        let mut ov: OVERLAPPED = unsafe { core::mem::zeroed() };
        ov.hEvent = ev.as_raw();

        // SAFETY: Initiates overlapped ConnectNamedPipe on `handle`.
        let connected = unsafe { ConnectNamedPipe(handle.as_raw(), &mut ov) };
        if connected == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                let mut cancel_guard = OverlappedCancelGuard::new(handle.as_raw(), &mut ov);
                loop {
                    if stop_flag.load(Ordering::Relaxed) {
                        // Drop `cancel_guard` cancels and drains overlapped IRP cleanly.
                        return Ok(None);
                    }
                    // SAFETY: Bounded 200ms wait on `ev`.
                    let wait = unsafe { WaitForSingleObject(ev.as_raw(), 200) };
                    if wait == WAIT_OBJECT_0 {
                        cancel_guard.disarm();
                        let mut dummy: u32 = 0;
                        let ok = unsafe {
                            GetOverlappedResult(handle.as_raw(), cancel_guard.ov, &mut dummy, 0)
                        };
                        if ok == 0 {
                            return Err(last_win32_error("GetOverlappedResult(ConnectNamedPipe)"));
                        }
                        break;
                    } else if wait != WAIT_TIMEOUT {
                        // `cancel_guard` Drop safely cancels & drains pending IRP before returning!
                        return Err(last_win32_error("WaitForSingleObject(ConnectNamedPipe)"));
                    }
                }
            } else if err != ERROR_PIPE_CONNECTED {
                return Err(anyhow::anyhow!(
                    "ConnectNamedPipe failed (Win32 error 0x{err:08X})"
                ));
            }
        }

        let peer = inspect_client_peer_credentials(handle.as_raw());
        Ok(Some(IpcClientStream { handle, peer }))
    }
}

/// Authoritatively extracts the connected Named Pipe client's PID and whether its token is
/// either `NT AUTHORITY\SYSTEM` or an elevated `BUILTIN\Administrators` token (Fail-Closed!).
fn inspect_client_peer_credentials(pipe_handle: HANDLE) -> PeerCredentials {
    let mut client_pid: u32 = 0;
    // SAFETY: Queries client PID from connected local named pipe handle.
    let ok = unsafe { GetNamedPipeClientProcessId(pipe_handle, &mut client_pid) };
    if ok == 0 || client_pid == 0 {
        return PeerCredentials {
            pid: 0,
            is_elevated_admin: false,
        };
    }
    let is_elevated_admin = is_pid_system_or_elevated_admin(client_pid);
    PeerCredentials {
        pid: client_pid,
        is_elevated_admin,
    }
}

fn is_pid_system_or_elevated_admin(pid: u32) -> bool {
    // SAFETY: Minimal query-only access to inspect peer token.
    let proc_raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    let Some(proc_guard) = OwnedHandle::from_raw(proc_raw) else {
        return false;
    };
    let mut tok_raw: HANDLE = ptr::null_mut();
    let ok = unsafe { OpenProcessToken(proc_guard.as_raw(), TOKEN_QUERY, &mut tok_raw) };
    if ok == 0 {
        return false;
    }
    let Some(tok_guard) = OwnedHandle::from_raw(tok_raw) else {
        return false;
    };
    is_token_system_or_elevated_admin(tok_guard.as_raw())
}

fn is_token_system_or_elevated_admin(token: HANDLE) -> bool {
    let mut sys_sid = [0u8; 68];
    let mut sys_len = sys_sid.len() as u32;
    let has_sys_sid = unsafe {
        CreateWellKnownSid(
            WinLocalSystemSid,
            ptr::null_mut(),
            sys_sid.as_mut_ptr().cast(),
            &mut sys_len,
        )
    } != 0;

    // 1. If token user IS NT AUTHORITY\SYSTEM -> elevated admin!
    if has_sys_sid {
        if let Some(user_buf) = query_token_info_buf(token, TokenUser) {
            if core::mem::size_of_val(user_buf.as_slice()) >= core::mem::size_of::<TOKEN_USER>() {
                // SAFETY: `user_buf` is 8-byte aligned and its byte length >= size_of::<TOKEN_USER>().
                let tu = unsafe { &*(user_buf.as_ptr().cast::<TOKEN_USER>()) };
                if !tu.User.Sid.is_null()
                    && unsafe { EqualSid(tu.User.Sid, sys_sid.as_mut_ptr().cast()) } != 0
                {
                    return true;
                }
            }
        }
    }

    // 2. Otherwise require BOTH `TokenElevation.TokenIsElevated != 0` AND enabled `BUILTIN\Administrators` group!
    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut ret_len = 0u32;
    let ok_elev = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elev as *mut TOKEN_ELEVATION).cast(),
            core::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    };
    if ok_elev == 0 || elev.TokenIsElevated == 0 {
        return false;
    }

    let mut admin_sid = [0u8; 68];
    let mut admin_len = admin_sid.len() as u32;
    if unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            ptr::null_mut(),
            admin_sid.as_mut_ptr().cast(),
            &mut admin_len,
        )
    } == 0
    {
        return false;
    }

    let Some(groups_buf) = query_token_info_buf(token, TokenGroups) else {
        return false;
    };
    let groups_bytes = core::mem::size_of_val(groups_buf.as_slice());
    if groups_bytes < core::mem::size_of::<TOKEN_GROUPS>() {
        return false;
    }
    // SAFETY: `groups_buf` is 8-byte aligned and we clamp `GroupCount` to the verified byte capacity
    // starting at `offset_of!(TOKEN_GROUPS, Groups)` before dereferencing each `SID_AND_ATTRIBUTES`.
    unsafe {
        let tg = &*(groups_buf.as_ptr().cast::<TOKEN_GROUPS>());
        let header_off = core::mem::offset_of!(TOKEN_GROUPS, Groups);
        let max_entries =
            groups_bytes.saturating_sub(header_off) / core::mem::size_of::<SID_AND_ATTRIBUTES>();
        let count = (tg.GroupCount as usize).min(max_entries);
        let groups_ptr = tg.Groups.as_ptr();
        for i in 0..count {
            let entry = &*groups_ptr.add(i);
            if (entry.Attributes & SE_GROUP_ENABLED_FLAG) != 0
                && !entry.Sid.is_null()
                && EqualSid(entry.Sid, admin_sid.as_mut_ptr().cast()) != 0
            {
                return true;
            }
        }
    }
    false
}

/// Positively verifies that the connected Named Pipe kernel object is owned by `NT AUTHORITY\SYSTEM`
/// or `BUILTIN\Administrators`. Prevents multi-user standard-user pipe squatting when `OpenProcess`
/// returns `ERROR_ACCESS_DENIED` on the server PID!
fn verify_pipe_object_owner_is_privileged(pipe_handle: HANDLE) -> anyhow::Result<()> {
    let mut owner_sid: PSID = ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let rc = unsafe {
        GetSecurityInfo(
            pipe_handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner_sid,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS || sd.is_null() || owner_sid.is_null() {
        anyhow::bail!(
            "GetSecurityInfo failed while verifying Named Pipe server owner (0x{rc:08X})"
        );
    }
    let _sd_guard = OwnedLocalAlloc(sd);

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
    if trusted {
        Ok(())
    } else {
        anyhow::bail!(
            "Refusing connection to Named Pipe owned by untrusted account (neither SYSTEM nor Administrators)"
        )
    }
}

/// Verifies on the client side that the pipe server PID is trusted (`SYSTEM`, elevated `Administrators`,
/// or the exact same user SID as the current process) — defeats local pipe-squatter spoofing!
fn verify_pipe_server_identity(pipe_handle: HANDLE) -> anyhow::Result<()> {
    let mut server_pid: u32 = 0;
    // SAFETY: Queries server PID from connected named pipe handle.
    if unsafe { GetNamedPipeServerProcessId(pipe_handle, &mut server_pid) } == 0 || server_pid == 0
    {
        return Err(last_win32_error(
            "GetNamedPipeServerProcessId failed (untrusted pipe server)",
        ));
    }
    let proc_raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server_pid) };
    let Some(proc_guard) = OwnedHandle::from_raw(proc_raw) else {
        // Medium-IL client cannot open LocalSystem service process; positively verify the pipe
        // object owner SID is SYSTEM or Administrators so another standard user cannot squat it!
        return verify_pipe_object_owner_is_privileged(pipe_handle);
    };
    let mut tok_raw: HANDLE = ptr::null_mut();
    if unsafe { OpenProcessToken(proc_guard.as_raw(), TOKEN_QUERY, &mut tok_raw) } == 0 {
        return verify_pipe_object_owner_is_privileged(pipe_handle);
    }
    let Some(server_tok) = OwnedHandle::from_raw(tok_raw) else {
        return verify_pipe_object_owner_is_privileged(pipe_handle);
    };
    if is_token_system_or_elevated_admin(server_tok.as_raw()) {
        return Ok(());
    }

    // Compare server token user SID against our own process token user SID
    let mut self_tok_raw: HANDLE = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut self_tok_raw) } == 0 {
        anyhow::bail!("Failed to open own process token while verifying IPC server");
    }
    let Some(self_tok) = OwnedHandle::from_raw(self_tok_raw) else {
        anyhow::bail!("Null own process token");
    };
    let (Some(srv_u), Some(self_u)) = (
        query_token_info_buf(server_tok.as_raw(), TokenUser),
        query_token_info_buf(self_tok.as_raw(), TokenUser),
    ) else {
        anyhow::bail!("Failed to query user SID while verifying IPC server");
    };
    if core::mem::size_of_val(srv_u.as_slice()) >= core::mem::size_of::<TOKEN_USER>()
        && core::mem::size_of_val(self_u.as_slice()) >= core::mem::size_of::<TOKEN_USER>()
    {
        let s1 = unsafe { (&*(srv_u.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        let s2 = unsafe { (&*(self_u.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        if !s1.is_null() && !s2.is_null() && unsafe { EqualSid(s1, s2) } != 0 {
            return Ok(());
        }
    }
    anyhow::bail!("Refusing connection to untrusted Named Pipe server PID {server_pid}");
}

fn query_token_info_buf(token: HANDLE, class: i32) -> Option<Vec<u64>> {
    let mut needed = 0u32;
    let ok = unsafe { GetTokenInformation(token, class, ptr::null_mut(), 0, &mut needed) };
    if ok == 0 && unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }
    if needed == 0 || needed > 65_536 {
        return None;
    }
    let words = (needed as usize).div_ceil(8);
    let mut buf = vec![0u64; words];
    let mut ret = 0u32;
    let ok2 = unsafe {
        GetTokenInformation(
            token,
            class,
            buf.as_mut_ptr().cast(),
            (words * 8) as u32,
            &mut ret,
        )
    };
    if ok2 == 0 {
        None
    } else {
        Some(buf)
    }
}

fn create_pipe_instance(
    wide_name: &[u16],
    sd: &OwnedLocalAlloc,
    first_instance: bool,
) -> anyhow::Result<OwnedHandle> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: core::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first_instance {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `sa` points to valid cached SDDL security descriptor for duration of CreateNamedPipeW.
    let raw = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            65_536,
            65_536,
            1000,
            &sa,
        )
    };
    OwnedHandle::from_raw(raw).ok_or_else(|| {
        last_win32_error(if first_instance {
            "CreateNamedPipeW(FIRST_PIPE_INSTANCE) failed (pipe already exists or squatted)"
        } else {
            "CreateNamedPipeW failed"
        })
    })
}

fn build_pipe_security_descriptor() -> anyhow::Result<OwnedLocalAlloc> {
    let sddl = to_wide_null_checked(PIPE_SDDL)?;
    let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: Allocates binary security descriptor freed by `OwnedLocalAlloc` Drop.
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
            "ConvertStringSecurityDescriptorToSecurityDescriptorW failed",
        ));
    }
    Ok(OwnedLocalAlloc(sd))
}

/// Overlapped Windows Named Pipe stream.
///
/// Safety / Windows Pipe Lifetime Invariant:
/// Dropping a server-side `IpcClientStream` closes its handle directly via `OwnedHandle`
/// (`CloseHandle`) and deliberately does NOT call `DisconnectNamedPipe`. Calling
/// `DisconnectNamedPipe` before the client finishes `ReadFile` discards unread bytes from
/// the kernel pipe buffer and fails the client with `ERROR_PIPE_NOT_CONNECTED` (`0x000000E9`).
pub struct IpcClientStream {
    handle: OwnedHandle,
    peer: PeerCredentials,
}

impl IpcClientStream {
    pub fn connect(pipe_name: &str) -> anyhow::Result<Self> {
        let wide = to_wide_null_checked(pipe_name)?;
        let mut last_err = 0u32;
        for attempt in 0..4 {
            // SAFETY: Waits briefly for pipe server instance availability.
            let _ = unsafe { WaitNamedPipeW(wide.as_ptr(), 1500) };
            // SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION prevents server from impersonating client token!
            // SAFETY: Connects to local UueiPulse Named Pipe with identification-only QoS.
            let raw = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    ptr::null_mut(),
                )
            };
            if let Some(handle) = OwnedHandle::from_raw(raw) {
                verify_pipe_server_identity(handle.as_raw())?;
                return Ok(Self {
                    handle,
                    peer: PeerCredentials {
                        pid: 0,
                        is_elevated_admin: false,
                    },
                });
            }
            last_err = unsafe { GetLastError() };
            if last_err == ERROR_PIPE_BUSY && attempt < 3 {
                std::thread::sleep(Duration::from_millis(25));
                continue;
            }
            break;
        }
        Err(anyhow::anyhow!(
            "CreateFileW({pipe_name}) failed (Win32 error 0x{last_err:08X})"
        ))
    }

    pub fn peer_credentials(&self) -> PeerCredentials {
        self.peer
    }

    pub fn write_frame(&mut self, payload: &[u8]) -> anyhow::Result<()> {
        if payload.len() > MAX_IPC_FRAME_BYTES {
            anyhow::bail!("IPC frame exceeds maximum allowed size ({MAX_IPC_FRAME_BYTES} bytes)");
        }
        let deadline = Instant::now() + Duration::from_millis(u64::from(DEFAULT_IPC_TIMEOUT_MS));
        let mut frame = Vec::with_capacity(4 + payload.len());
        frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        frame.extend_from_slice(payload);
        self.write_all_deadline(&frame, deadline)?;
        Ok(())
    }

    pub fn read_frame(&mut self) -> anyhow::Result<Vec<u8>> {
        self.read_frame_timeout(DEFAULT_IPC_TIMEOUT_MS)
    }

    pub fn read_frame_timeout(&mut self, timeout_ms: u32) -> anyhow::Result<Vec<u8>> {
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms.max(100)));
        let mut len_buf = [0u8; 4];
        self.read_exact_deadline(&mut len_buf, deadline)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len > MAX_IPC_FRAME_BYTES {
            anyhow::bail!("Incoming IPC frame size {len} exceeds hard cap {MAX_IPC_FRAME_BYTES}");
        }
        let mut buf = vec![0u8; len];
        self.read_exact_deadline(&mut buf, deadline)?;
        Ok(buf)
    }

    fn write_all_deadline(&self, mut data: &[u8], deadline: Instant) -> anyhow::Result<()> {
        let ev_raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        let ev = OwnedHandle::from_raw(ev_raw)
            .ok_or_else(|| last_win32_error("CreateEventW(IPC write) failed"))?;

        while !data.is_empty() {
            let rem_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(u128::from(u32::MAX - 1)) as u32;
            if rem_ms == 0 {
                anyhow::bail!("Named Pipe write deadline exceeded");
            }
            let mut ov: OVERLAPPED = unsafe { core::mem::zeroed() };
            ov.hEvent = ev.as_raw();
            let mut written: u32 = 0;
            // SAFETY: Valid slice buffer & overlapped pipe handle.
            let ok = unsafe {
                WriteFile(
                    self.handle.as_raw(),
                    data.as_ptr(),
                    data.len() as u32,
                    ptr::null_mut(),
                    &mut ov,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(anyhow::anyhow!("WriteFile failed (0x{err:08X})"));
                }
                let mut cancel_guard = OverlappedCancelGuard::new(self.handle.as_raw(), &mut ov);
                let wait = unsafe { WaitForSingleObject(ev.as_raw(), rem_ms) };
                if wait != WAIT_OBJECT_0 {
                    anyhow::bail!("Named Pipe write timed out ({rem_ms}ms remaining)");
                }
                cancel_guard.disarm();
                if unsafe {
                    GetOverlappedResult(self.handle.as_raw(), cancel_guard.ov, &mut written, 0)
                } == 0
                {
                    return Err(last_win32_error("GetOverlappedResult(WriteFile) failed"));
                }
            } else if unsafe { GetOverlappedResult(self.handle.as_raw(), &ov, &mut written, 0) }
                == 0
            {
                return Err(last_win32_error("GetOverlappedResult(WriteFile sync)"));
            }
            if written == 0 {
                anyhow::bail!("Named Pipe wrote 0 bytes");
            }
            data = &data[written as usize..];
        }
        Ok(())
    }

    fn read_exact_deadline(&self, mut buf: &mut [u8], deadline: Instant) -> anyhow::Result<()> {
        let ev_raw = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        let ev = OwnedHandle::from_raw(ev_raw)
            .ok_or_else(|| last_win32_error("CreateEventW(IPC read) failed"))?;

        while !buf.is_empty() {
            let rem_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(u128::from(u32::MAX - 1)) as u32;
            if rem_ms == 0 {
                anyhow::bail!("Named Pipe read deadline exceeded");
            }
            let mut ov: OVERLAPPED = unsafe { core::mem::zeroed() };
            ov.hEvent = ev.as_raw();
            let mut got: u32 = 0;
            // SAFETY: Valid mutable buffer & overlapped pipe handle.
            let ok = unsafe {
                ReadFile(
                    self.handle.as_raw(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    ptr::null_mut(),
                    &mut ov,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(anyhow::anyhow!("ReadFile failed (0x{err:08X})"));
                }
                let mut cancel_guard = OverlappedCancelGuard::new(self.handle.as_raw(), &mut ov);
                let wait = unsafe { WaitForSingleObject(ev.as_raw(), rem_ms) };
                if wait != WAIT_OBJECT_0 {
                    anyhow::bail!("Named Pipe read timed out ({rem_ms}ms remaining)");
                }
                cancel_guard.disarm();
                if unsafe {
                    GetOverlappedResult(self.handle.as_raw(), cancel_guard.ov, &mut got, 0)
                } == 0
                {
                    return Err(last_win32_error("GetOverlappedResult(ReadFile) failed"));
                }
            } else if unsafe { GetOverlappedResult(self.handle.as_raw(), &ov, &mut got, 0) } == 0 {
                return Err(last_win32_error("GetOverlappedResult(ReadFile sync)"));
            }
            if got == 0 {
                anyhow::bail!("Named Pipe peer closed connection");
            }
            buf = &mut buf[got as usize..];
        }
        Ok(())
    }
}
