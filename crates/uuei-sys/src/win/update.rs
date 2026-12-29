//! Proxy-aware Windows `WinHTTP` client for GitHub Releases update checks and
//! strict allowlisted browser launch for `https://github.com/uuei/UueiPulse/...` URLs.

use crate::win::handles::{last_win32_error, to_wide_null_checked};
use std::ptr;
use uuei_domain::update::{
    is_safe_github_release_url, GITHUB_RELEASES_API_HOST, GITHUB_RELEASES_API_PATH,
};
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;

struct OwnedWinHttp(*mut core::ffi::c_void);

impl OwnedWinHttp {
    fn from_raw(raw: *mut core::ffi::c_void) -> Option<Self> {
        if raw.is_null() {
            None
        } else {
            Some(Self(raw))
        }
    }

    fn as_raw(&self) -> *mut core::ffi::c_void {
        self.0
    }
}

impl Drop for OwnedWinHttp {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Handle was returned by WinHttpOpen / WinHttpConnect / WinHttpOpenRequest.
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Fetches `https://api.github.com/repos/uuei/UueiPulse/releases/latest` over TLS via WinHTTP.
/// Automatically inherits Windows system/PAC/FlClash proxy settings via `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`.
pub fn fetch_github_latest_release_json(user_agent: &str) -> anyhow::Result<String> {
    let ua_wide = to_wide_null_checked(user_agent)?;
    // SAFETY: `ua_wide` is NUL-terminated UTF-16; proxy pointers are null for automatic proxy mode.
    let raw_session = unsafe {
        let s = WinHttpOpen(
            ua_wide.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        );
        if s.is_null() {
            WinHttpOpen(
                ua_wide.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                ptr::null(),
                ptr::null(),
                0,
            )
        } else {
            s
        }
    };
    let session = OwnedWinHttp::from_raw(raw_session)
        .ok_or_else(|| last_win32_error("WinHttpOpen failed"))?;

    // Bounded timeouts: 6s resolve/connect, 8s send/receive so offline systems fail fast.
    // SAFETY: Valid WinHTTP session handle.
    unsafe {
        WinHttpSetTimeouts(session.as_raw(), 6000, 6000, 8000, 8000);
    }

    let host_wide = to_wide_null_checked(GITHUB_RELEASES_API_HOST)?;
    // SAFETY: Valid session handle and NUL-terminated host string.
    let connect = OwnedWinHttp::from_raw(unsafe {
        WinHttpConnect(
            session.as_raw(),
            host_wide.as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        )
    })
    .ok_or_else(|| last_win32_error("WinHttpConnect failed"))?;

    let verb_wide = to_wide_null_checked("GET")?;
    let path_wide = to_wide_null_checked(GITHUB_RELEASES_API_PATH)?;
    // SAFETY: Valid connection handle and NUL-terminated verb/path; TLS enforced by WINHTTP_FLAG_SECURE.
    let request = OwnedWinHttp::from_raw(unsafe {
        WinHttpOpenRequest(
            connect.as_raw(),
            verb_wide.as_ptr(),
            path_wide.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    })
    .ok_or_else(|| last_win32_error("WinHttpOpenRequest failed"))?;

    let headers_wide = to_wide_null_checked(
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
    )?;
    // SAFETY: `headers_wide` is NUL-terminated; passing u32::MAX instructs WinHTTP to measure length.
    let sent = unsafe {
        WinHttpSendRequest(
            request.as_raw(),
            headers_wide.as_ptr(),
            u32::MAX,
            ptr::null(),
            0,
            0,
            0,
        )
    };
    if sent == 0 {
        return Err(last_win32_error("WinHttpSendRequest failed"));
    }

    // SAFETY: Valid sent request handle.
    if unsafe { WinHttpReceiveResponse(request.as_raw(), ptr::null_mut()) } == 0 {
        return Err(last_win32_error("WinHttpReceiveResponse failed"));
    }

    let mut status_code: u32 = 0;
    let mut status_size: u32 = core::mem::size_of::<u32>() as u32;
    // SAFETY: `status_code` matches WINHTTP_QUERY_FLAG_NUMBER (u32).
    let got_status = unsafe {
        WinHttpQueryHeaders(
            request.as_raw(),
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&mut status_code as *mut u32).cast(),
            &mut status_size,
            ptr::null_mut(),
        )
    };
    if got_status == 0 {
        return Err(last_win32_error("WinHttpQueryHeaders(status) failed"));
    }
    if status_code != 200 {
        anyhow::bail!("GitHub Releases API returned HTTP {status_code}");
    }

    let mut body = Vec::with_capacity(4096);
    loop {
        let mut avail: u32 = 0;
        // SAFETY: Valid request handle; `avail` receives pending bytes count.
        if unsafe { WinHttpQueryDataAvailable(request.as_raw(), &mut avail) } == 0 {
            return Err(last_win32_error("WinHttpQueryDataAvailable failed"));
        }
        if avail == 0 {
            break;
        }
        let remaining = MAX_RESPONSE_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            anyhow::bail!("GitHub API response exceeded {MAX_RESPONSE_BYTES} byte safety cap");
        }
        let chunk_len = (avail as usize).min(remaining).min(16 * 1024);
        let mut buf = vec![0u8; chunk_len];
        let mut downloaded: u32 = 0;
        // SAFETY: `buf` has length `chunk_len` bytes writable.
        if unsafe {
            WinHttpReadData(
                request.as_raw(),
                buf.as_mut_ptr().cast(),
                chunk_len as u32,
                &mut downloaded,
            )
        } == 0
        {
            return Err(last_win32_error("WinHttpReadData failed"));
        }
        if downloaded == 0 {
            break;
        }
        body.extend_from_slice(&buf[..downloaded as usize]);
    }

    String::from_utf8(body).map_err(|e| anyhow::anyhow!("Invalid UTF-8 from GitHub API: {e}"))
}

/// Opens a strictly allowlisted `https://github.com/uuei/UueiPulse/...` URL in the user's browser.
pub fn open_github_release_url(url: &str) -> anyhow::Result<()> {
    if !is_safe_github_release_url(url) {
        anyhow::bail!("Refusing to open non-allowlisted URL: {url}");
    }
    let verb = to_wide_null_checked("open")?;
    let target = to_wide_null_checked(url)?;
    // SAFETY: `verb` and `target` are NUL-terminated UTF-16 strings validated by strict allowlist.
    let rc = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    } as usize;
    if rc <= 32 {
        anyhow::bail!("ShellExecuteW(open) failed with code {rc}");
    }
    Ok(())
}
