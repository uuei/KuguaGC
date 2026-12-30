//! Hardened Windows disk safety, 8.3/subst canonical path resolution, handle-pinned TOCTOU-free
//! deletion (`SetFileInformationByHandle(FileDispositionInfo)`), Recycle Bin (`SHFileOperationW`),
//! Restart Manager retry loop, 4Kn/small-cluster fragmented NTFS `$MFT` data-run scanner,
//! and System32-qualified targeted Storage Sense (`VolumeCaches` + `StateFlags6553`) integration.

use crate::win::handles::{
    last_win32_error, to_wide_double_null_checked, to_wide_null_checked, OwnedHandle, OwnedRegKey,
    OwnedRmSession,
};
use kugua_domain::mft_parser::{
    build_treemap_from_mft, parse_mft_record_with_scratch, parse_mft_self_extents, NtfsBootSector,
    ParsedMftRecord,
};
use kugua_domain::safety::{is_root_path, normalize_path_for_policy, SafetyValidator};
use kugua_domain::types::{DiskTreemapNode, FileLockHolder, StorageSenseItem};
use std::path::{Path, PathBuf};
use std::ptr;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND,
    ERROR_SUCCESS, GENERIC_READ,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FileDispositionInfo, GetFileAttributesW, GetFileInformationByHandle,
    GetFinalPathNameByHandleW, ReadFile, SetFileInformationByHandle, SetFilePointerEx,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_BEGIN, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_LIST_DIRECTORY, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Registry::{
    RegDeleteValueW, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::RestartManager::{
    RmGetList, RmRegisterResources, RmStartSession, CCH_RM_SESSION_KEY, RM_PROCESS_INFO,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Shell::{
    SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
    SHFILEOPSTRUCTW,
};

const MAX_MFT_RECORDS_CAP: usize = 4_000_000;
const MAX_DELETE_DEPTH: usize = 128;

/// Checks the leaf AND every existing ancestor directory up to the volume root for
/// `FILE_ATTRIBUTE_REPARSE_POINT` (NTFS Symlinks, Directory Junctions, Mount Points).
/// **Fail-Closed**: any Win32 error other than `ERROR_FILE_NOT_FOUND`/`ERROR_PATH_NOT_FOUND` returns `Err`.
pub fn is_reparse_or_symlink(path: &Path) -> anyhow::Result<bool> {
    for anc in path.ancestors() {
        let s = anc.to_string_lossy();
        let norm = normalize_path_for_policy(&s);
        if s.is_empty() || is_root_path(&norm) {
            break;
        }
        let wide = to_wide_null_checked(&s)?;
        // SAFETY: `wide` is NUL-free, null-terminated UTF-16 path.
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                continue;
            }
            anyhow::bail!(
                "Fail-closed GetFileAttributesW failed for {} (Win32 error 0x{err:08X})",
                anc.display()
            );
        }
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Resolves 8.3 short filenames (`PROGRA~1`, `DOCUME~1`, `CLAUDE~1.MD`) and `subst` drives via
/// `CreateFileW(..., FILE_FLAG_OPEN_REPARSE_POINT)` + `GetFinalPathNameByHandleW` without following links.
/// Returns `Err` if the opened handle is a reparse point, or `Ok(None)` if not found.
pub fn canonicalize_final_path(path: &Path) -> anyhow::Result<Option<PathBuf>> {
    let wide = to_wide_null_checked(&path.to_string_lossy())?;
    // SAFETY: Metadata-only handle opened with FILE_FLAG_OPEN_REPARSE_POINT (never traverses symlinks).
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    let Some(handle) = OwnedHandle::from_raw(raw) else {
        let err = unsafe { GetLastError() };
        if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        return Err(anyhow::anyhow!(
            "Fail-closed canonicalize open failed for {} (0x{err:08X})",
            path.display()
        ));
    };

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { core::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.as_raw(), &mut info) } == 0 {
        return Err(last_win32_error("GetFileInformationByHandle failed"));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        anyhow::bail!(
            "Target verified as reparse point / junction via open handle: {}",
            path.display()
        );
    }

    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
    let mut buf = vec![0u16; 512];
    let mut len = unsafe {
        GetFinalPathNameByHandleW(handle.as_raw(), buf.as_mut_ptr(), buf.len() as u32, flags)
    };
    if len as usize >= buf.len() {
        buf.resize((len as usize) + 2, 0);
        len = unsafe {
            GetFinalPathNameByHandleW(handle.as_raw(), buf.as_mut_ptr(), buf.len() as u32, flags)
        };
    }
    if len == 0 || (len as usize) >= buf.len() {
        return Err(last_win32_error("GetFinalPathNameByHandleW failed"));
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let cleaned = full
        .strip_prefix(r"\\?\UNC\")
        .map(|s| format!(r"\\{s}"))
        .or_else(|| full.strip_prefix(r"\\?\").map(ToString::to_string))
        .unwrap_or(full);
    Ok(Some(PathBuf::from(cleaned)))
}

/// Opens a file or empty directory with `DELETE | FILE_FLAG_OPEN_REPARSE_POINT`, confirms on that
/// exact kernel handle that `!FILE_ATTRIBUTE_REPARSE_POINT`, and marks THAT SAME HANDLE for deletion
/// via `SetFileInformationByHandle(FileDispositionInfo)` — eliminating the open-to-unlink TOCTOU window!
fn delete_handle_pinned_non_reparse(path: &Path, expect_dir: bool) -> anyhow::Result<()> {
    let wide = to_wide_null_checked(&path.to_string_lossy())?;
    let desired = if expect_dir {
        DELETE | FILE_LIST_DIRECTORY
    } else {
        DELETE
    };
    // SAFETY: Opens target directly without traversing reparse points.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            desired,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    let Some(handle) = OwnedHandle::from_raw(raw) else {
        let err = unsafe { GetLastError() };
        if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
            return Ok(());
        }
        return Err(anyhow::anyhow!(
            "Failed to open handle for pinned delete: {} (0x{err:08X})",
            path.display()
        ));
    };

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { core::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.as_raw(), &mut info) } == 0 {
        return Err(last_win32_error(
            "GetFileInformationByHandle(delete) failed",
        ));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        anyhow::bail!(
            "Refusing handle-pinned delete on reparse point / junction: {}",
            path.display()
        );
    }
    let is_dir = (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    if is_dir != expect_dir {
        anyhow::bail!(
            "File type changed concurrently during delete (TOCTOU blocked): {}",
            path.display()
        );
    }

    let disp = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: Marks the verified open handle itself for deletion upon CloseHandle (zero TOCTOU).
    let ok = unsafe {
        SetFileInformationByHandle(
            handle.as_raw(),
            FileDispositionInfo,
            (&disp as *const FILE_DISPOSITION_INFO).cast(),
            core::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(last_win32_error(&format!(
            "SetFileInformationByHandle(DeleteFile) failed for {}",
            path.display()
        )));
    }
    Ok(())
}

pub fn move_to_recycle_bin(path: &Path) -> anyhow::Result<()> {
    SafetyValidator::validate_path_syntax(path)?;
    if is_reparse_or_symlink(path)? {
        anyhow::bail!(
            "Refusing to recycle symlink/junction/reparse point: {}",
            path.display()
        );
    }
    if canonicalize_final_path(path)?.is_none() {
        return Ok(());
    }
    let wide_from = to_wide_double_null_checked(&path.to_string_lossy())?;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide_from.as_ptr(),
        pTo: ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: ptr::null_mut(),
        lpszProgressTitle: ptr::null(),
    };
    // SAFETY: `wide_from` is verified free of interior NUL/wildcards and double-null-terminated.
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 {
        anyhow::bail!("SHFileOperationW(Recycle Bin) failed with code 0x{code:08X}");
    }
    if op.fAnyOperationsAborted != 0 {
        anyhow::bail!("Recycle Bin operation was aborted");
    }
    Ok(())
}

/// Iterative, depth-capped, handle-pinned TOCTOU-free permanent deletion.
/// Checks root ancestors once, then walks any subtree iteratively (max depth 128), verifying and
/// unlinking each file and directory directly through its own `FILE_FLAG_OPEN_REPARSE_POINT` handle!
pub fn permanent_delete_safe(path: &Path) -> anyhow::Result<()> {
    SafetyValidator::validate_path_syntax(path)?;
    if is_reparse_or_symlink(path)? {
        anyhow::bail!(
            "Refusing to permanently delete symlink/junction/reparse point: {}",
            path.display()
        );
    }
    let Some(_) = canonicalize_final_path(path)? else {
        return Ok(());
    };
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        anyhow::bail!("Refusing symlink delete: {}", path.display());
    }
    if !meta.is_dir() {
        return delete_handle_pinned_non_reparse(path, false);
    }

    enum Step {
        Enter { dir: PathBuf, depth: usize },
        RemoveDir(PathBuf),
    }

    let mut stack = vec![Step::Enter {
        dir: path.to_path_buf(),
        depth: 0,
    }];
    let mut deleted_any = false;
    let mut first_locked_err: Option<anyhow::Error> = None;

    while let Some(step) = stack.pop() {
        match step {
            Step::Enter { dir, depth } => {
                if depth > MAX_DELETE_DEPTH {
                    anyhow::bail!(
                        "Directory depth exceeds safe limit ({MAX_DELETE_DEPTH}): {}",
                        dir.display()
                    );
                }
                // Check this directory itself is not a reparse point (single-entry check; root ancestors already verified).
                let wide = to_wide_null_checked(&dir.to_string_lossy())?;
                let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
                if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                    anyhow::bail!(
                        "Nested reparse point or inaccessible dir blocked: {}",
                        dir.display()
                    );
                }

                stack.push(Step::RemoveDir(dir.clone()));
                let rd = match std::fs::read_dir(&dir) {
                    Ok(rd) => rd,
                    Err(err) => {
                        if first_locked_err.is_none() {
                            first_locked_err = Some(err.into());
                        }
                        continue;
                    }
                };
                for entry in rd.flatten() {
                    let child = entry.path();
                    let c_wide = to_wide_null_checked(&child.to_string_lossy())?;
                    let c_attrs = unsafe { GetFileAttributesW(c_wide.as_ptr()) };
                    if c_attrs == INVALID_FILE_ATTRIBUTES {
                        continue;
                    }
                    if (c_attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                        anyhow::bail!(
                            "Nested reparse point blocked during delete: {}",
                            child.display()
                        );
                    }
                    if (c_attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 {
                        stack.push(Step::Enter {
                            dir: child,
                            depth: depth + 1,
                        });
                    } else {
                        match delete_handle_pinned_non_reparse(&child, false) {
                            Ok(()) => deleted_any = true,
                            Err(err) => {
                                if first_locked_err.is_none() {
                                    first_locked_err = Some(err);
                                }
                            }
                        }
                    }
                }
            }
            Step::RemoveDir(dir) => match delete_handle_pinned_non_reparse(&dir, true) {
                Ok(()) => deleted_any = true,
                Err(err) => {
                    if first_locked_err.is_none() {
                        first_locked_err = Some(err);
                    }
                }
            },
        }
    }

    if !deleted_any {
        if let Some(err) = first_locked_err {
            return Err(err);
        }
    }

    Ok(())
}

/// Uses Windows Restart Manager (`RmStartSession`/`RmRegisterResources`/`RmGetList`) with
/// bounded `ERROR_MORE_DATA` retry loop and fail-closed error propagation.
pub fn find_file_locks(path: &Path) -> anyhow::Result<Vec<FileLockHolder>> {
    SafetyValidator::validate_path_syntax(path)?;
    let mut session: u32 = 0;
    let mut session_key = [0u16; (CCH_RM_SESSION_KEY as usize) + 1];
    // SAFETY: `session_key` has required `CCH_RM_SESSION_KEY + 1` capacity.
    let rc = unsafe { RmStartSession(&mut session, 0, session_key.as_mut_ptr()) };
    if rc != ERROR_SUCCESS {
        anyhow::bail!("RmStartSession failed with code {rc}");
    }
    let _guard = OwnedRmSession(session);

    let wide_path = to_wide_null_checked(&path.to_string_lossy())?;
    let file_ptrs = [wide_path.as_ptr()];
    // SAFETY: Registers single verified UTF-16 file path.
    let rc = unsafe {
        RmRegisterResources(
            session,
            1,
            file_ptrs.as_ptr(),
            0,
            ptr::null(),
            0,
            ptr::null(),
        )
    };
    if rc != ERROR_SUCCESS {
        anyhow::bail!("RmRegisterResources failed with code {rc}");
    }

    let mut needed: u32 = 0;
    let mut count: u32 = 16;
    let mut reason: u32 = 0;
    let mut infos: Vec<RM_PROCESS_INFO> = vec![unsafe { core::mem::zeroed() }; count as usize];

    let mut ok = false;
    for _attempt in 0..4 {
        let rc = unsafe {
            RmGetList(
                session,
                &mut needed,
                &mut count,
                infos.as_mut_ptr(),
                &mut reason,
            )
        };
        if rc == ERROR_SUCCESS {
            ok = true;
            break;
        }
        if rc == ERROR_MORE_DATA {
            let new_cap = (needed as usize).saturating_add(8).min(4096);
            count = new_cap as u32;
            infos.resize(new_cap, unsafe { core::mem::zeroed() });
            continue;
        }
        anyhow::bail!("RmGetList failed with code {rc}");
    }
    if !ok {
        anyhow::bail!("RmGetList exceeded retry attempts while lock list was changing");
    }

    let safe_count = (count as usize).min(infos.len());
    let mut out = Vec::with_capacity(safe_count);
    for info in infos.iter().take(safe_count) {
        let app_name = utf16_z_to_string(&info.strAppName);
        let svc_name = utf16_z_to_string(&info.strServiceShortName);
        out.push(FileLockHolder {
            pid: info.Process.dwProcessId,
            process_name: if app_name.is_empty() {
                format!("PID {}", info.Process.dwProcessId)
            } else {
                app_name
            },
            service_short_name: if svc_name.is_empty() {
                None
            } else {
                Some(svc_name)
            },
            app_type: format!("{:?}", info.ApplicationType),
            restartable: info.bRestartable != 0,
        });
    }
    Ok(out)
}

fn utf16_z_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

/// Direct NTFS `$MFT` scanner supporting both 512e (including small-cluster 512/1024/2048B volumes)
/// and 4Kn drives, plus fragmented multi-extent `$MFT` volumes via Record 0 `$DATA` run decoding.
/// Strictly requires a volume root (e.g. `C:\`) — subdirectories cleanly return `Ok(None)` for parallel fallback.
pub fn scan_volume_mft(volume_root: &Path) -> anyhow::Result<Option<DiskTreemapNode>> {
    scan_volume_mft_cancellable(volume_root, None)
}

pub fn scan_volume_mft_cancellable(
    volume_root: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> anyhow::Result<Option<DiskTreemapNode>> {
    let root_str = volume_root.to_string_lossy();
    let trimmed = root_str.trim();
    let bytes = trimmed.as_bytes();
    let is_drive_root = bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || (bytes.len() == 3 && (bytes[2] == b'\\' || bytes[2] == b'/')));
    if !is_drive_root {
        return Ok(None);
    }

    let drive = (bytes[0] as char).to_ascii_uppercase();
    let vol_path = format!(r"\\.\{drive}:");
    let wide = to_wide_null_checked(&vol_path)?;

    // SAFETY: Read-only raw volume handle (requires elevation; returns Ok(None) cleanly if denied).
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            ptr::null_mut(),
        )
    };
    let Some(vol) = OwnedHandle::from_raw(raw) else {
        return Ok(None);
    };

    // Always read 4096 bytes for the boot sector so BOTH 512-byte and 4Kn drives satisfy alignment!
    let mut boot_buf = [0u8; 4096];
    let mut boot_read: u32 = 0;
    let ok = unsafe {
        ReadFile(
            vol.as_raw(),
            boot_buf.as_mut_ptr(),
            boot_buf.len() as u32,
            &mut boot_read,
            ptr::null_mut(),
        )
    };
    if ok == 0 || boot_read < 512 {
        return Ok(None);
    }
    let Ok(bpb) = NtfsBootSector::parse(&boot_buf[..boot_read as usize]) else {
        return Ok(None);
    };

    // Read Record 0 (`$MFT` itself) using sector-aligned buffer to decode fragmented `$MFT` extents!
    let rec0_read_len = bpb.file_record_size.max(bpb.bytes_per_sector as usize);
    let mut rec0_buf = vec![0u8; rec0_read_len];
    let mut new_pos: i64 = 0;
    if unsafe {
        SetFilePointerEx(
            vol.as_raw(),
            bpb.mft_start_offset_bytes as i64,
            &mut new_pos,
            FILE_BEGIN,
        )
    } == 0
    {
        return Ok(None);
    }
    let mut rec0_got: u32 = 0;
    if unsafe {
        ReadFile(
            vol.as_raw(),
            rec0_buf.as_mut_ptr(),
            rec0_buf.len() as u32,
            &mut rec0_got,
            ptr::null_mut(),
        )
    } == 0
        || (rec0_got as usize) < bpb.file_record_size
    {
        return Ok(None);
    }

    let Ok(extents) = parse_mft_self_extents(&rec0_buf[..bpb.file_record_size]) else {
        return Ok(None);
    };

    let rec_size = bpb.file_record_size;
    let total_records_u64 =
        (extents.real_size_bytes / rec_size as u64).min(MAX_MFT_RECORDS_CAP as u64);
    let max_records_to_read = total_records_u64 as usize;
    if max_records_to_read == 0 || extents.runs.is_empty() {
        return Ok(None);
    }

    // Use the exact volume sector size (`bpb.bytes_per_sector`: 512 on 512e, 4096 on 4Kn) so
    // small-cluster (512/1024/2048B) fragmented runs are NEVER truncated or skewed!
    // 4 MiB sequential chunks saturate modern NVMe sequential read throughput with 4x fewer syscalls.
    let align = (bpb.bytes_per_sector as usize).max(512);
    let chunk_bytes = ((4 * 1024 * 1024) / align) * align;
    let mut chunk = vec![0u8; chunk_bytes];
    let mut scratch = vec![0u8; rec_size];
    let mut records: Vec<ParsedMftRecord> = Vec::with_capacity(max_records_to_read.min(524_288));
    let mut record_index: u64 = 0;

    'runs: for run in &extents.runs {
        let Some(run_offset_bytes) = run
            .lcn
            .checked_mul(u64::from(bpb.bytes_per_cluster))
            .filter(|&off| off <= i64::MAX as u64)
        else {
            break;
        };
        let Some(mut remaining_bytes) = run
            .cluster_count
            .checked_mul(u64::from(bpb.bytes_per_cluster))
        else {
            break;
        };

        let mut pos: i64 = 0;
        if unsafe { SetFilePointerEx(vol.as_raw(), run_offset_bytes as i64, &mut pos, FILE_BEGIN) }
            == 0
        {
            break;
        }

        while remaining_bytes >= rec_size as u64 && (record_index as usize) < max_records_to_read {
            if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                break 'runs;
            }
            let want = (remaining_bytes.min(chunk.len() as u64) as usize / align) * align;
            if want < rec_size {
                break;
            }
            let mut got: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    vol.as_raw(),
                    chunk.as_mut_ptr(),
                    want as u32,
                    &mut got,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || (got as usize) < rec_size {
                break 'runs;
            }
            remaining_bytes = remaining_bytes.saturating_sub(u64::from(got));

            let num_recs = (got as usize) / rec_size;
            for i in 0..num_recs {
                if (record_index as usize) >= max_records_to_read {
                    break 'runs;
                }
                let slice = &chunk[i * rec_size..(i + 1) * rec_size];
                if let Ok(Some(rec)) =
                    parse_mft_record_with_scratch(slice, record_index, &mut scratch)
                {
                    records.push(rec);
                }
                record_index += 1;
            }
        }
    }

    if records.is_empty() {
        return Ok(None);
    }

    Ok(Some(build_treemap_from_mft(volume_root, &records, 4, 64)))
}

/// Enumerates local fixed and removable storage drives with total/free capacity and filesystem info.
pub fn list_local_drives() -> Vec<kugua_domain::types::DriveInfo> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;

    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for bit in 0..26u32 {
        if (mask & (1 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root = format!(r"{letter}:\");
        let Ok(wide_root) = to_wide_null_checked(&root) else {
            continue;
        };
        let dtype = unsafe { GetDriveTypeW(wide_root.as_ptr()) };
        if dtype != DRIVE_FIXED && dtype != DRIVE_REMOVABLE {
            continue;
        }

        let mut free_avail: u64 = 0;
        let mut total: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide_root.as_ptr(),
                &mut free_avail,
                &mut total,
                &mut total_free,
            )
        };
        if ok == 0 || total == 0 {
            continue;
        }

        let mut label_buf = [0u16; 128];
        let mut fs_buf = [0u16; 64];
        let _ = unsafe {
            GetVolumeInformationW(
                wide_root.as_ptr(),
                label_buf.as_mut_ptr(),
                label_buf.len() as u32,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                fs_buf.as_mut_ptr(),
                fs_buf.len() as u32,
            )
        };
        let label = utf16_z_to_string(&label_buf);
        let file_system = utf16_z_to_string(&fs_buf);
        out.push(kugua_domain::types::DriveInfo {
            root,
            label: if label.is_empty() {
                format!("Local Disk ({letter}:)")
            } else {
                label
            },
            file_system: if file_system.is_empty() {
                "NTFS".to_string()
            } else {
                file_system
            },
            total_bytes: total,
            available_bytes: free_avail,
            used_bytes: total.saturating_sub(free_avail),
        });
    }
    out
}

/// Enumerates real Windows Disk Cleanup / Storage Sense VolumeCaches handlers from HKLM.
pub fn list_storage_sense_handlers() -> anyhow::Result<Vec<StorageSenseItem>> {
    let subkey =
        to_wide_null_checked(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches")?;
    let mut hkey: HKEY = ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if rc != ERROR_SUCCESS {
        return Ok(Vec::new());
    }
    let root_guard = OwnedRegKey(hkey);

    let mut items = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                root_guard.0,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if rc == ERROR_NO_MORE_ITEMS {
            break;
        }
        idx += 1;
        if rc != ERROR_SUCCESS {
            continue;
        }
        let handler_id = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let clsid = read_reg_default_sz(root_guard.0, &handler_id).unwrap_or_default();
        if clsid.is_empty() {
            continue;
        }
        let requires_elevation = handler_id.to_ascii_lowercase().contains("update")
            || handler_id.to_ascii_lowercase().contains("previous")
            || handler_id.to_ascii_lowercase().contains("defender");
        items.push(StorageSenseItem {
            display_name: handler_id.clone(),
            description: format!("Windows VolumeCaches Handler ({clsid})"),
            handler_id,
            clsid,
            estimated_bytes: 0,
            requires_elevation,
        });
    }
    Ok(items)
}

fn read_reg_default_sz(parent: HKEY, subkey_name: &str) -> Option<String> {
    let wide = to_wide_null_checked(subkey_name).ok()?;
    let mut sub: HKEY = ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(parent, wide.as_ptr(), 0, KEY_READ, &mut sub) };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let sub_guard = OwnedRegKey(sub);
    let mut data = [0u16; 256];
    let mut data_bytes = (data.len() * 2) as u32;
    let mut val_type = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            sub_guard.0,
            ptr::null(),
            ptr::null_mut(),
            &mut val_type,
            data.as_mut_ptr().cast(),
            &mut data_bytes,
        )
    };
    if rc != ERROR_SUCCESS || val_type != REG_SZ {
        return None;
    }
    let u16_len = (data_bytes as usize) / 2;
    let trimmed: Vec<u16> = data[..u16_len.min(data.len())]
        .iter()
        .take_while(|&&c| c != 0)
        .copied()
        .collect();
    Some(String::from_utf16_lossy(&trimmed))
}

fn system32_cleanmgr_path() -> anyhow::Result<PathBuf> {
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 || (len as usize) >= buf.len() {
        return Err(last_win32_error("GetSystemDirectoryW failed"));
    }
    let sys_dir = String::from_utf16_lossy(&buf[..len as usize]);
    Ok(PathBuf::from(sys_dir).join("cleanmgr.exe"))
}

fn is_session_zero() -> bool {
    let mut session_id: u32 = 1;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
    ok != 0 && session_id == 0
}

/// RAII guard that configures `StateFlags6553 = 2` exclusively on the chosen `VolumeCaches` handler
/// (and `0` on siblings) before `cleanmgr.exe /sagerun:6553`, then removes the temporary preset on drop.
struct StateFlagsGuard {
    touched_subkeys: Vec<String>,
}

impl StateFlagsGuard {
    fn configure(known: &[StorageSenseItem], target_handler: &str) -> anyhow::Result<Self> {
        let base = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches";
        let val_name = to_wide_null_checked("StateFlags6553")?;
        // Construct RAII guard BEFORE writing any registry values so partial writes are ALWAYS
        // rolled back on `Drop` if any subsequent subkey fails!
        let mut guard = Self {
            touched_subkeys: Vec::new(),
        };
        let mut target_written = false;

        for item in known {
            let full = format!(r"{base}\{}", item.handler_id);
            let wide_key = to_wide_null_checked(&full)?;
            let mut hkey: HKEY = ptr::null_mut();
            let rc = unsafe {
                RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    wide_key.as_ptr(),
                    0,
                    KEY_SET_VALUE,
                    &mut hkey,
                )
            };
            if rc != ERROR_SUCCESS {
                anyhow::bail!(
                    "Elevation required to safely scope VolumeCaches StateFlags6553 on '{}' (rc=0x{rc:08X})",
                    item.handler_id
                );
            }
            let reg_guard = OwnedRegKey(hkey);
            let flag: u32 = if item.handler_id.eq_ignore_ascii_case(target_handler) {
                2
            } else {
                0
            };
            let rc = unsafe {
                RegSetValueExW(
                    reg_guard.0,
                    val_name.as_ptr(),
                    0,
                    REG_DWORD,
                    (&flag as *const u32).cast(),
                    core::mem::size_of::<u32>() as u32,
                )
            };
            if rc != ERROR_SUCCESS {
                anyhow::bail!(
                    "Failed to write StateFlags6553 for '{}' (rc=0x{rc:08X})",
                    item.handler_id
                );
            }
            guard.touched_subkeys.push(full);
            if flag == 2 {
                target_written = true;
            }
        }
        if !target_written {
            anyhow::bail!(
                "Failed to arm StateFlags6553 for Storage Sense handler '{target_handler}'"
            );
        }
        Ok(guard)
    }
}

impl Drop for StateFlagsGuard {
    fn drop(&mut self) {
        if let Ok(val_name) = to_wide_null_checked("StateFlags6553") {
            for full in &self.touched_subkeys {
                if let Ok(wide_key) = to_wide_null_checked(full) {
                    let mut hkey: HKEY = ptr::null_mut();
                    if unsafe {
                        RegOpenKeyExW(
                            HKEY_LOCAL_MACHINE,
                            wide_key.as_ptr(),
                            0,
                            KEY_SET_VALUE,
                            &mut hkey,
                        )
                    } == ERROR_SUCCESS
                    {
                        let guard = OwnedRegKey(hkey);
                        unsafe {
                            RegDeleteValueW(guard.0, val_name.as_ptr());
                        }
                    }
                }
            }
        }
    }
}

/// Runs a SINGLE targeted Windows Storage Sense / Disk Cleanup handler safely via
/// `%SystemRoot%\System32\cleanmgr.exe /sagerun:6553` with serialized RAII `StateFlags6553` scoping.
/// Refuses Session 0 (would hang interactively) and validates `handler_id` against live VolumeCaches.
pub fn run_storage_sense_handler(handler_id: &str) -> anyhow::Result<u64> {
    static CLEANMGR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    if handler_id.trim().is_empty() || handler_id.contains(['\\', '/', '"', '\0', '*', '?']) {
        anyhow::bail!("Invalid Storage Sense handler identifier: {handler_id}");
    }
    if is_session_zero() {
        anyhow::bail!(
            "Refusing interactive cleanmgr.exe inside Session 0 service; run from interactive user session."
        );
    }
    let _serial = CLEANMGR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let known = list_storage_sense_handlers()?;
    if !known
        .iter()
        .any(|h| h.handler_id.eq_ignore_ascii_case(handler_id))
    {
        anyhow::bail!(
            "Storage Sense handler '{handler_id}' not registered under HKLM VolumeCaches"
        );
    }

    let _flags_guard = StateFlagsGuard::configure(&known, handler_id)?;
    let cleanmgr = system32_cleanmgr_path()?;
    let status = std::process::Command::new(&cleanmgr)
        .args(["/sagerun:6553"])
        .status()?;
    if status.success() {
        Ok(0)
    } else {
        anyhow::bail!(
            "{} exited with status {status} for handler {handler_id}",
            cleanmgr.display()
        )
    }
}
