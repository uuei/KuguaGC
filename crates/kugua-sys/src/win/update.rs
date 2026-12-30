//! Proxy-aware Windows `WinHTTP` client for GitHub Releases update checks,
//! redirect-validated streaming downloads with progress & instant cancellation,
//! SHA-256 verified auto-installation (NSIS silent upgrade + Portable ZIP hot-swap),
//! and allowlisted browser fallback for changelog viewing.

use crate::win::handles::{last_win32_error, to_wide_null_checked};
use kugua_domain::update::{
    build_nsis_silent_upgrade_args, build_portable_swap_ps1, detect_prefer_portable,
    extract_portable_zip_safely, extract_tag_from_release_location, is_safe_github_release_url,
    normalize_winhttp_proxy, parse_allowlisted_https_url, sanitize_nsis_install_dir,
    UpdatePackageKind, GITHUB_RELEASES_API_HOST, GITHUB_RELEASES_API_PATH,
    GITHUB_RELEASES_WEB_LATEST_URL,
};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
};
use windows_sys::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const INTERNET_SETTINGS_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
const KUGUA_INSTALL_REG_SUBKEY: &str = r"Software\uuei\KuguaGC";
const KUGUA_UNINSTALL_REG_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\KuguaGC";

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

fn read_hkcu_dword(subkey: &str, value_name: &str) -> Option<u32> {
    let subkey_w = to_wide_null_checked(subkey).ok()?;
    let name_w = to_wide_null_checked(value_name).ok()?;
    let mut val: u32 = 0;
    let mut size: u32 = core::mem::size_of::<u32>() as u32;
    // SAFETY: Stack u32 matches RRF_RT_REG_DWORD and `size` is 4 bytes.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&mut val as *mut u32).cast(),
            &mut size,
        )
    };
    if rc == ERROR_SUCCESS {
        Some(val)
    } else {
        None
    }
}

fn read_reg_string(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = to_wide_null_checked(subkey).ok()?;
    let name_w = to_wide_null_checked(value_name).ok()?;
    let mut byte_len: u32 = 0;
    // SAFETY: Queries required byte size with null data pointer.
    let rc = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut byte_len,
        )
    };
    if rc != ERROR_SUCCESS || byte_len == 0 || byte_len > 8192 {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2) + 1];
    let mut out_bytes = (buf.len() * 2) as u32;
    // SAFETY: `buf` is Rust-owned writable UTF-16 memory of `out_bytes` bytes.
    let rc2 = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut out_bytes,
        )
    };
    if rc2 != ERROR_SUCCESS {
        return None;
    }
    let u16_count = ((out_bytes as usize) / 2).min(buf.len());
    let slice = &buf[..u16_count];
    let trimmed = slice
        .iter()
        .position(|&c| c == 0)
        .map_or(slice, |i| &slice[..i]);
    if trimmed.is_empty() {
        None
    } else {
        Some(String::from_utf16_lossy(trimmed))
    }
}

fn read_hkcu_string(subkey: &str, value_name: &str) -> Option<String> {
    read_reg_string(HKEY_CURRENT_USER, subkey, value_name)
}

fn read_hklm_string(subkey: &str, value_name: &str) -> Option<String> {
    read_reg_string(HKEY_LOCAL_MACHINE, subkey, value_name)
}

/// Reads the saved native 64-bit installation directory written by NSIS or WiX MSI.
fn read_registered_install_dir() -> Option<PathBuf> {
    read_hklm_string(KUGUA_INSTALL_REG_SUBKEY, "InstallDir")
        .or_else(|| read_hklm_string(KUGUA_UNINSTALL_REG_SUBKEY, "InstallLocation"))
        .map(|s| PathBuf::from(s.trim().trim_matches('"')))
        .filter(|p| !p.as_os_str().is_empty())
}

/// Detects whether this running `KuguaGC.exe` should auto-update via Portable ZIP in-place swap
/// (portable distribution or standalone copied exe) or via NSIS Setup EXE (installed copy, default
/// or custom directory).
pub fn detect_prefer_portable_update(config_portable_mode: bool) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return config_portable_mode;
    };
    let Some(exe_dir) = exe.parent() else {
        return config_portable_mode;
    };
    let has_portable_marker = exe_dir.join(".portable").exists();
    let has_uninstaller = exe_dir.join("Uninstall.exe").exists();
    let registered_install_dir = read_registered_install_dir();
    let program_files_dir = std::env::var_os("ProgramFiles").map(PathBuf::from);
    detect_prefer_portable(
        exe_dir,
        config_portable_mode,
        has_portable_marker,
        has_uninstaller,
        registered_install_dir.as_deref(),
        program_files_dir.as_deref(),
    )
}

/// Resolves an explicit Windows system proxy (e.g. FlClash / Clash / v2rayN `127.0.0.1:7890`)
/// safely from `HKCU\...\Internet Settings` (zero `GlobalFree`/foreign-heap ownership) or
/// `HTTPS_PROXY`/`HTTP_PROXY` environment variables.
fn resolve_named_system_proxy() -> Option<(String, Option<String>)> {
    if read_hkcu_dword(INTERNET_SETTINGS_SUBKEY, "ProxyEnable") == Some(1) {
        if let Some(proxy_raw) = read_hkcu_string(INTERNET_SETTINGS_SUBKEY, "ProxyServer") {
            if let Some(norm) = normalize_winhttp_proxy(&proxy_raw) {
                let bypass = read_hkcu_string(INTERNET_SETTINGS_SUBKEY, "ProxyOverride")
                    .map(|b| b.trim().to_string())
                    .filter(|b| !b.is_empty());
                return Some((norm, bypass));
            }
        }
    }

    for var in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        if let Ok(val) = std::env::var(var) {
            if let Some(norm) = normalize_winhttp_proxy(&val) {
                return Some((norm, None));
            }
        }
    }
    None
}

fn configure_session_defaults(session: &OwnedWinHttp, receive_timeout_ms: i32) {
    // SAFETY: Valid WinHTTP session handle.
    unsafe {
        WinHttpSetTimeouts(session.as_raw(), 12_000, 15_000, 15_000, receive_timeout_ms);
        let mut tls_both: u32 =
            WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        let rc = WinHttpSetOption(
            session.as_raw(),
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            (&mut tls_both as *mut u32).cast(),
            core::mem::size_of::<u32>() as u32,
        );
        if rc == 0 {
            let mut tls12: u32 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
            WinHttpSetOption(
                session.as_raw(),
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                (&mut tls12 as *mut u32).cast(),
                core::mem::size_of::<u32>() as u32,
            );
        }
    }
}

fn open_session_candidates(
    user_agent: &str,
    receive_timeout_ms: i32,
) -> anyhow::Result<Vec<OwnedWinHttp>> {
    let ua_wide = to_wide_null_checked(user_agent)?;
    let mut sessions = Vec::with_capacity(3);

    // Tier 1: Explicit Windows IE/FlClash/Clash system proxy or HTTPS_PROXY env var
    if let Some((proxy_str, bypass_opt)) = resolve_named_system_proxy() {
        if let Ok(proxy_wide) = to_wide_null_checked(&proxy_str) {
            let bypass_wide = bypass_opt
                .as_deref()
                .and_then(|b| to_wide_null_checked(b).ok());
            let bypass_ptr = bypass_wide.as_ref().map_or(ptr::null(), |w| w.as_ptr());
            // SAFETY: Valid UTF-16 NUL-terminated strings for named proxy mode.
            let raw = unsafe {
                WinHttpOpen(
                    ua_wide.as_ptr(),
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                    proxy_wide.as_ptr(),
                    bypass_ptr,
                    0,
                )
            };
            if let Some(s) = OwnedWinHttp::from_raw(raw) {
                configure_session_defaults(&s, receive_timeout_ms);
                sessions.push(s);
            }
        }
    }

    // Tier 2: Windows Automatic Proxy (PAC / WPAD / Win11 proxy service)
    // SAFETY: `ua_wide` is NUL-terminated UTF-16; proxy pointers are null for automatic proxy mode.
    let raw_auto = unsafe {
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
    if let Some(s) = OwnedWinHttp::from_raw(raw_auto) {
        configure_session_defaults(&s, receive_timeout_ms);
        sessions.push(s);
    }

    // Tier 3: Direct fallback in case a stale local proxy port is no longer listening
    // SAFETY: `ua_wide` is NUL-terminated UTF-16.
    let raw_direct = unsafe {
        WinHttpOpen(
            ua_wide.as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        )
    };
    if let Some(s) = OwnedWinHttp::from_raw(raw_direct) {
        configure_session_defaults(&s, receive_timeout_ms);
        sessions.push(s);
    }

    if sessions.is_empty() {
        return Err(last_win32_error(
            "WinHttpOpen failed across all proxy modes",
        ));
    }
    Ok(sessions)
}

fn query_header_string(request: &OwnedWinHttp, query: u32) -> Option<String> {
    let mut byte_len: u32 = 0;
    // SAFETY: First call queries required UTF-16 byte length with null buffer.
    unsafe {
        WinHttpQueryHeaders(
            request.as_raw(),
            query,
            ptr::null(),
            ptr::null_mut(),
            &mut byte_len,
            ptr::null_mut(),
        );
    }
    if byte_len == 0 || byte_len > 16 * 1024 {
        return None;
    }
    let u16_len = (byte_len as usize).div_ceil(2);
    let mut buf = vec![0u16; u16_len];
    let mut out_len = byte_len;
    // SAFETY: `buf` is at least `out_len` bytes writable.
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.as_raw(),
            query,
            ptr::null(),
            buf.as_mut_ptr().cast(),
            &mut out_len,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let chars = (out_len as usize) / 2;
    let slice = &buf[..chars.min(buf.len())];
    let trimmed = slice
        .iter()
        .position(|&c| c == 0)
        .map_or(slice, |i| &slice[..i]);
    Some(String::from_utf16_lossy(trimmed))
}

fn send_allowlisted_https_get(
    session: &OwnedWinHttp,
    initial_url: &str,
    extra_headers: &str,
    max_redirects: usize,
) -> anyhow::Result<(OwnedWinHttp, OwnedWinHttp, Option<u64>)> {
    let mut current_url = initial_url.to_string();
    let verb_wide = to_wide_null_checked("GET")?;
    let headers_wide = if extra_headers.is_empty() {
        None
    } else {
        Some(to_wide_null_checked(extra_headers)?)
    };

    for _hop in 0..=max_redirects {
        let (host, port, path_and_query) = parse_allowlisted_https_url(&current_url)?;
        let host_wide = to_wide_null_checked(&host)?;
        // SAFETY: Valid session handle and NUL-terminated allowlisted host.
        let connect = OwnedWinHttp::from_raw(unsafe {
            WinHttpConnect(session.as_raw(), host_wide.as_ptr(), port, 0)
        })
        .ok_or_else(|| last_win32_error("WinHttpConnect failed"))?;

        let path_wide = to_wide_null_checked(&path_and_query)?;
        // SAFETY: Valid connect handle; TLS strictly enforced via WINHTTP_FLAG_SECURE.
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

        // Disable automatic redirects so EVERY redirect target host is checked against our allowlist!
        let mut disable_flags: u32 = WINHTTP_DISABLE_REDIRECTS;
        // SAFETY: `disable_flags` is a 4-byte u32 matching WINHTTP_OPTION_DISABLE_FEATURE.
        unsafe {
            WinHttpSetOption(
                request.as_raw(),
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&mut disable_flags as *mut u32).cast(),
                core::mem::size_of::<u32>() as u32,
            );
        }

        let (hdr_ptr, hdr_len) = match headers_wide.as_ref() {
            Some(h) => (h.as_ptr(), u32::MAX),
            None => (ptr::null(), 0),
        };
        // SAFETY: Request handle is valid; optional headers pointer is NUL-terminated UTF-16.
        if unsafe { WinHttpSendRequest(request.as_raw(), hdr_ptr, hdr_len, ptr::null(), 0, 0, 0) }
            == 0
        {
            return Err(last_win32_error("WinHttpSendRequest failed"));
        }

        // SAFETY: Valid sent request handle.
        if unsafe { WinHttpReceiveResponse(request.as_raw(), ptr::null_mut()) } == 0 {
            return Err(last_win32_error("WinHttpReceiveResponse failed"));
        }

        let mut status_code: u32 = 0;
        let mut status_size: u32 = core::mem::size_of::<u32>() as u32;
        // SAFETY: `status_code` is a 4-byte u32 matching WINHTTP_QUERY_FLAG_NUMBER.
        if unsafe {
            WinHttpQueryHeaders(
                request.as_raw(),
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                ptr::null(),
                (&mut status_code as *mut u32).cast(),
                &mut status_size,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(last_win32_error("WinHttpQueryHeaders(status) failed"));
        }

        if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            let loc = query_header_string(&request, WINHTTP_QUERY_LOCATION).ok_or_else(|| {
                anyhow::anyhow!("Redirect HTTP {status_code} missing Location header")
            })?;
            current_url = if loc.starts_with('/') {
                format!("https://{host}{loc}")
            } else {
                loc
            };
            continue;
        }

        if status_code != 200 {
            anyhow::bail!("GitHub returned HTTP {status_code}");
        }

        let content_length = query_header_string(&request, WINHTTP_QUERY_CONTENT_LENGTH)
            .and_then(|s| s.trim().parse::<u64>().ok());

        return Ok((connect, request, content_length));
    }

    anyhow::bail!("Too many redirects while downloading GitHub release asset")
}

fn open_allowlisted_https_with_proxy_fallback(
    user_agent: &str,
    receive_timeout_ms: i32,
    initial_url: &str,
    extra_headers: &str,
    max_redirects: usize,
) -> anyhow::Result<(OwnedWinHttp, OwnedWinHttp, OwnedWinHttp, Option<u64>)> {
    let sessions = open_session_candidates(user_agent, receive_timeout_ms)?;
    let mut last_err = anyhow::anyhow!("WinHTTP request failed");
    for session in sessions {
        match send_allowlisted_https_get(&session, initial_url, extra_headers, max_redirects) {
            Ok((connect, request, content_len)) => {
                return Ok((session, connect, request, content_len));
            }
            Err(err) => {
                last_err = err;
            }
        }
    }
    Err(last_err)
}

/// Fetches `https://api.github.com/repos/uuei/KuguaGC/releases/latest` over TLS via proxy-aware WinHTTP.
pub fn fetch_github_latest_release_json(user_agent: &str) -> anyhow::Result<String> {
    let url = format!("https://{GITHUB_RELEASES_API_HOST}{GITHUB_RELEASES_API_PATH}");
    let (_session, _connect, request, _) = open_allowlisted_https_with_proxy_fallback(
        user_agent,
        20_000,
        &url,
        "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n",
        3,
    )?;

    let mut body = Vec::with_capacity(8192);
    loop {
        let mut avail: u32 = 0;
        // SAFETY: Valid request handle.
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

/// Zero-rate-limit fallback: queries `https://github.com/uuei/KuguaGC/releases/latest` (without
/// following redirect) and reads the canonical `vX.Y.Z` tag directly from the `Location` header!
/// Works even when `api.github.com` returns HTTP 403 rate limit on shared proxy nodes.
pub fn fetch_github_latest_release_tag_fallback(user_agent: &str) -> anyhow::Result<String> {
    let sessions = open_session_candidates(user_agent, 20_000)?;
    let (host, port, path) = parse_allowlisted_https_url(GITHUB_RELEASES_WEB_LATEST_URL)?;
    let verb_wide = to_wide_null_checked("HEAD")?;
    let host_wide = to_wide_null_checked(&host)?;
    let path_wide = to_wide_null_checked(&path)?;

    let mut last_err = anyhow::anyhow!("GitHub latest redirect fallback failed");
    for session in sessions {
        let attempt: anyhow::Result<String> = (|| {
            // SAFETY: Valid session and NUL-terminated allowlisted host `github.com`.
            let connect = OwnedWinHttp::from_raw(unsafe {
                WinHttpConnect(session.as_raw(), host_wide.as_ptr(), port, 0)
            })
            .ok_or_else(|| last_win32_error("WinHttpConnect failed"))?;
            // SAFETY: Valid connect handle; TLS strictly enforced.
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

            let mut disable_flags: u32 = WINHTTP_DISABLE_REDIRECTS;
            // SAFETY: 4-byte u32 option.
            unsafe {
                WinHttpSetOption(
                    request.as_raw(),
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    (&mut disable_flags as *mut u32).cast(),
                    core::mem::size_of::<u32>() as u32,
                );
            }
            // SAFETY: Valid request handle.
            if unsafe { WinHttpSendRequest(request.as_raw(), ptr::null(), 0, ptr::null(), 0, 0, 0) }
                == 0
            {
                return Err(last_win32_error("WinHttpSendRequest(HEAD) failed"));
            }
            // SAFETY: Valid sent request handle.
            if unsafe { WinHttpReceiveResponse(request.as_raw(), ptr::null_mut()) } == 0 {
                return Err(last_win32_error("WinHttpReceiveResponse(HEAD) failed"));
            }
            let loc = query_header_string(&request, WINHTTP_QUERY_LOCATION).ok_or_else(|| {
                anyhow::anyhow!("GitHub /releases/latest did not return a redirect Location header")
            })?;
            extract_tag_from_release_location(&loc).ok_or_else(|| {
                anyhow::anyhow!("Could not parse release tag from GitHub Location `{loc}`")
            })
        })();

        match attempt {
            Ok(tag) => return Ok(tag),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

/// Downloads a small allowlisted HTTPS text asset (such as `.sha256` checksums).
pub fn download_allowlisted_https_text(
    url: &str,
    user_agent: &str,
    max_bytes: u64,
) -> anyhow::Result<String> {
    let (_session, _connect, request, _) =
        open_allowlisted_https_with_proxy_fallback(user_agent, 20_000, url, "", 6)?;

    let mut body = Vec::with_capacity(256);
    loop {
        let mut avail: u32 = 0;
        // SAFETY: Valid request handle.
        if unsafe { WinHttpQueryDataAvailable(request.as_raw(), &mut avail) } == 0 {
            return Err(last_win32_error("WinHttpQueryDataAvailable failed"));
        }
        if avail == 0 {
            break;
        }
        let remaining = (max_bytes as usize).saturating_sub(body.len());
        if remaining == 0 {
            anyhow::bail!("Checksum file exceeded {max_bytes} byte safety cap");
        }
        let chunk_len = (avail as usize).min(remaining).min(8 * 1024);
        let mut buf = vec![0u8; chunk_len];
        let mut read: u32 = 0;
        // SAFETY: `buf` has length `chunk_len` bytes writable.
        if unsafe {
            WinHttpReadData(
                request.as_raw(),
                buf.as_mut_ptr().cast(),
                chunk_len as u32,
                &mut read,
            )
        } == 0
        {
            return Err(last_win32_error("WinHttpReadData failed"));
        }
        if read == 0 {
            break;
        }
        body.extend_from_slice(&buf[..read as usize]);
    }
    String::from_utf8(body).map_err(|e| anyhow::anyhow!("Invalid UTF-8 in checksum file: {e}"))
}

/// Streams a GitHub Release asset over allowlisted HTTPS directly to `dest_path` with live progress
/// reporting and instantaneous cancellation. Deletes partial files automatically on cancel or error.
pub fn download_allowlisted_https_to_file(
    url: &str,
    dest_path: &Path,
    user_agent: &str,
    max_bytes: u64,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, u64),
) -> anyhow::Result<u64> {
    if cancel.load(Ordering::Relaxed) {
        anyhow::bail!("Update download cancelled");
    }
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let (_session, _connect, request, content_len) =
        open_allowlisted_https_with_proxy_fallback(user_agent, 45_000, url, "", 6)?;
    let total_bytes = content_len.unwrap_or(0);
    if total_bytes > max_bytes {
        anyhow::bail!("Release package ({total_bytes} bytes) exceeds safety limit");
    }

    let file = File::create(dest_path)?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    let mut buf = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();
    on_progress(0, total_bytes);

    let result: anyhow::Result<u64> = (|| {
        loop {
            if cancel.load(Ordering::Relaxed) {
                anyhow::bail!("Update download cancelled by user");
            }
            let mut avail: u32 = 0;
            // SAFETY: Valid request handle.
            if unsafe { WinHttpQueryDataAvailable(request.as_raw(), &mut avail) } == 0 {
                return Err(last_win32_error("WinHttpQueryDataAvailable failed"));
            }
            if avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(buf.len());
            let mut n: u32 = 0;
            // SAFETY: `buf` has at least `to_read` writable bytes.
            if unsafe {
                WinHttpReadData(
                    request.as_raw(),
                    buf.as_mut_ptr().cast(),
                    to_read as u32,
                    &mut n,
                )
            } == 0
            {
                return Err(last_win32_error("WinHttpReadData failed"));
            }
            if n == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > max_bytes {
                anyhow::bail!("Downloaded package exceeded {max_bytes} byte safety limit");
            }
            writer.write_all(&buf[..n as usize])?;
            if last_emit.elapsed() >= Duration::from_millis(120) {
                on_progress(downloaded, total_bytes);
                last_emit = Instant::now();
            }
        }
        writer.flush()?;
        on_progress(downloaded, total_bytes.max(downloaded));
        Ok(downloaded)
    })();

    drop(writer);
    if result.is_err() {
        let _ = std::fs::remove_file(dest_path);
    }
    result
}

/// Applies a SHA-256 verified KuguaGC update automatically:
/// - `InstallerExe`: resolves the current installation directory (default or custom), elevates
///   once via UAC, and runs `KuguaGC-*-x64-setup.exe /S /LAUNCH /D=<orig_dir>`, which cleanly
///   uninstalls any previous NSIS/MSI version (preserving user configs & caches), installs the new
///   version into the exact original directory, and relaunches `KuguaGC.exe`.
/// - `PortableZip`: safely extracts into a staging folder (Zip-Slip proof), spawns a hidden
///   UTF-8 PowerShell post-exit swap script (Unicode/Chinese/space path safe) that waits for the
///   current PID to exit, removes old binaries/rules while preserving user configs/caches and
///   whether `.portable` existed originally, restarts `KuguaGC.exe`, and cleans up staging.
pub fn apply_verified_update(package_path: &Path, kind: UpdatePackageKind) -> anyhow::Result<()> {
    match kind {
        UpdatePackageKind::InstallerExe => {
            let ext = package_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !ext.eq_ignore_ascii_case("exe") {
                anyhow::bail!("Refusing non-executable installer path");
            }
            let temp_dir = std::env::temp_dir();
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let reg_dir = read_registered_install_dir();
            let target_dir = exe_dir
                .filter(|d| sanitize_nsis_install_dir(d, Some(&temp_dir)).is_some())
                .or(reg_dir);
            let args = build_nsis_silent_upgrade_args(target_dir.as_deref(), Some(&temp_dir));

            let verb = to_wide_null_checked("runas")?;
            let target = to_wide_null_checked(&package_path.to_string_lossy())?;
            let params = to_wide_null_checked(&args)?;
            // SAFETY: NUL-terminated UTF-16 strings; runs SHA-256 verified official NSIS installer.
            let rc = unsafe {
                ShellExecuteW(
                    ptr::null_mut(),
                    verb.as_ptr(),
                    target.as_ptr(),
                    params.as_ptr(),
                    ptr::null(),
                    SW_SHOWNORMAL,
                )
            } as usize;
            if rc <= 32 {
                anyhow::bail!("Failed to launch elevated installer (ShellExecuteW code {rc})");
            }
            Ok(())
        }
        UpdatePackageKind::PortableZip => {
            let current_exe = std::env::current_exe()?;
            let install_dir = current_exe
                .parent()
                .ok_or_else(|| anyhow::anyhow!("Cannot resolve portable install directory"))?;
            let staging_dir = package_path
                .parent()
                .ok_or_else(|| anyhow::anyhow!("Cannot resolve update staging directory"))?;
            let extract_dir = staging_dir.join("extracted");
            if extract_dir.exists() {
                let _ = std::fs::remove_dir_all(&extract_dir);
            }
            extract_portable_zip_safely(package_path, &extract_dir)?;

            // Locate the extracted payload root (handles flat zip or single top-level folder).
            let payload_root = if extract_dir.join("KuguaGC.exe").exists() {
                extract_dir.clone()
            } else {
                std::fs::read_dir(&extract_dir)?
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| p.is_dir() && p.join("KuguaGC.exe").exists())
                    .ok_or_else(|| {
                        anyhow::anyhow!("Extracted portable update archive is missing KuguaGC.exe")
                    })?
            };

            let pid = std::process::id();
            let had_portable_marker = install_dir.join(".portable").exists();
            let script_path = staging_dir.join("apply-portable-update.ps1");
            let script_body = build_portable_swap_ps1(
                pid,
                &payload_root,
                install_dir,
                staging_dir,
                had_portable_marker,
            );
            // Write UTF-8 with BOM so Windows PowerShell 5.1 always decodes Unicode/Chinese paths accurately!
            let mut bytes = Vec::with_capacity(3 + script_body.len());
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            bytes.extend_from_slice(script_body.as_bytes());
            std::fs::write(&script_path, bytes)?;

            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ])
                .arg(&script_path)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()?;
            Ok(())
        }
    }
}

/// Opens a strictly allowlisted `https://github.com/uuei/KuguaGC/...` URL in the user's browser.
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
