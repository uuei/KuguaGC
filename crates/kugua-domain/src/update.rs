//! GitHub Releases auto-update metadata parser, asset selector, strict URL/CDN allowlist,
//! SHA-256 integrity verifier, and Zip-Slip-proof portable extractor.
//! Zero `unsafe` code; strictly pins all release assets to `uuei/KuguaGC`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

pub const GITHUB_RELEASES_API_HOST: &str = "api.github.com";
pub const GITHUB_RELEASES_API_PATH: &str = "/repos/uuei/KuguaGC/releases/latest";
pub const GITHUB_RELEASES_WEB_URL: &str = "https://github.com/uuei/KuguaGC/releases";
pub const GITHUB_RELEASES_WEB_LATEST_URL: &str = "https://github.com/uuei/KuguaGC/releases/latest";
pub const ALLOWED_GITHUB_URL_PREFIX: &str = "https://github.com/uuei/KuguaGC/";
pub const ALLOWED_GITHUB_DOWNLOAD_PREFIX: &str =
    "https://github.com/uuei/KuguaGC/releases/download/";

/// Maximum allowed installer / portable archive download size (128 MiB safety cap).
pub const MAX_UPDATE_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum allowed extracted total size for portable ZIP updates (256 MiB zip-bomb protection).
pub const MAX_PORTABLE_EXTRACT_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum allowed `.sha256` metadata file size (16 KiB).
pub const MAX_SHA256_FILE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePackageKind {
    InstallerExe,
    PortableZip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedUpdateAsset {
    pub kind: UpdatePackageKind,
    pub asset_name: String,
    pub download_url: String,
    pub sha256_url: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub title: String,
    pub html_url: String,
    pub published_at: String,
    pub body_summary: String,
    pub is_newer: bool,
    pub assets: Vec<ReleaseAsset>,
}

impl ReleaseInfo {
    /// Picks the best self-update package for the current runtime mode (Portable ZIP vs NSIS Setup EXE)
    /// along with its companion `.sha256` verification file when published on GitHub Releases.
    pub fn select_asset(&self, prefer_portable: bool) -> Option<SelectedUpdateAsset> {
        let find_sha = |asset_name: &str| -> Option<String> {
            let expected = format!("{asset_name}.sha256");
            self.assets
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(&expected))
                .map(|a| a.download_url.clone())
        };

        let find_zip = || {
            self.assets
                .iter()
                .find(|a| {
                    let lower = a.name.to_ascii_lowercase();
                    lower.contains("portable") && lower.ends_with(".zip")
                })
                .map(|a| SelectedUpdateAsset {
                    kind: UpdatePackageKind::PortableZip,
                    asset_name: a.name.clone(),
                    download_url: a.download_url.clone(),
                    sha256_url: find_sha(&a.name),
                    size_bytes: a.size_bytes,
                })
        };

        let find_setup = || {
            self.assets
                .iter()
                .find(|a| {
                    let lower = a.name.to_ascii_lowercase();
                    lower.contains("setup") && lower.ends_with(".exe")
                })
                .map(|a| SelectedUpdateAsset {
                    kind: UpdatePackageKind::InstallerExe,
                    asset_name: a.name.clone(),
                    download_url: a.download_url.clone(),
                    sha256_url: find_sha(&a.name),
                    size_bytes: a.size_bytes,
                })
        };

        if prefer_portable {
            find_zip().or_else(find_setup)
        } else {
            find_setup().or_else(find_zip)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateCheckState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
        checked_at: String,
    },
    Available(ReleaseInfo),
    Failed(String),
}

#[derive(Debug, Deserialize)]
struct GitHubAssetPayload {
    name: String,
    #[serde(default)]
    browser_download_url: Option<String>,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAssetPayload>,
}

/// Parses a version string like `v1.2.3`, `1.2.3`, or `v1.2.0-rc.1` into
/// `(major, minor, patch, is_prerelease)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let without_build = trimmed.split('+').next().unwrap_or(trimmed);
    let (core, is_prerelease) = match without_build.split_once('-') {
        Some((c, pre)) => (c, !pre.trim().is_empty()),
        None => (without_build, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u64>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, is_prerelease))
}

/// Returns `true` iff `latest_raw` represents a strictly newer version than `current_raw`.
pub fn is_version_newer(latest_raw: &str, current_raw: &str) -> bool {
    let (Some((lmaj, lmin, lpat, lpre)), Some((cmaj, cmin, cpat, cpre))) =
        (parse_semver(latest_raw), parse_semver(current_raw))
    else {
        return false;
    };
    match (lmaj, lmin, lpat).cmp(&(cmaj, cmin, cpat)) {
        std::cmp::Ordering::Greater => !lpre || cpre,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => cpre && !lpre,
    }
}

/// Strict allowlist ensuring browser launch only ever opens official `uuei/KuguaGC` GitHub URLs.
pub fn is_safe_github_release_url(url: &str) -> bool {
    if !url.starts_with(ALLOWED_GITHUB_URL_PREFIX) || url.len() > 512 {
        return false;
    }
    !url.chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
}

/// Strict allowlist for direct GitHub release asset download entrypoints.
pub fn is_safe_github_download_url(url: &str) -> bool {
    if !url.starts_with(ALLOWED_GITHUB_DOWNLOAD_PREFIX) || url.len() > 1024 {
        return false;
    }
    !url.chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
}

/// Strict host allowlist enforced on EVERY HTTPS redirect hop during in-app downloads.
/// Blocks downgrade to HTTP, SSRF, or redirect to third-party untrusted hosts.
pub fn is_allowed_download_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    matches!(
        h.as_str(),
        "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
            | "codeload.github.com"
    )
}

/// Parses and validates an HTTPS URL whose host belongs to GitHub's official release CDN allowlist.
/// Returns `(host, port, path_and_query)`.
pub fn parse_allowlisted_https_url(url: &str) -> anyhow::Result<(String, u16, String)> {
    let trimmed = url.trim();
    if trimmed.len() > 4096 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        anyhow::bail!("Malformed download URL");
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        anyhow::bail!("Only HTTPS release download URLs are permitted");
    };
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.contains('@') || authority.is_empty() {
        anyhow::bail!("Invalid authority in download URL");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p_str)) if !h.contains(':') => {
            let port = p_str
                .parse::<u16>()
                .map_err(|_| anyhow::anyhow!("Invalid port in download URL"))?;
            if port != 443 {
                anyhow::bail!("Non-443 HTTPS port blocked for security");
            }
            (h, port)
        }
        _ => (authority, 443u16),
    };
    if !is_allowed_download_host(host) {
        anyhow::bail!("Download host `{host}` is not in the GitHub Releases allowlist");
    }
    Ok((host.to_ascii_lowercase(), port, path_and_query.to_string()))
}

/// Parses a standard `sha256sum` text file (`<64-hex>  <filename>`) into lowercase 64-char hex.
pub fn parse_sha256_file(contents: &str) -> Option<String> {
    let first_line = contents.lines().find(|l| !l.trim().is_empty())?.trim();
    let token = first_line.split_whitespace().next()?;
    if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(token.to_ascii_lowercase())
    } else {
        None
    }
}

/// Computes the streaming SHA-256 hex digest of a local file without loading it all into RAM.
pub fn compute_file_sha256_hex(path: &Path) -> anyhow::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Strictly verifies a downloaded update package against its expected 64-char SHA-256 digest.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> anyhow::Result<()> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        anyhow::bail!("Invalid expected SHA-256 format");
    }
    let actual = compute_file_sha256_hex(path)?;
    if actual != expected {
        anyhow::bail!("SHA-256 mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

/// Extracts a verified KuguaGC portable ZIP safely into `dest_dir`, blocking Zip-Slip (`../`),
/// symlinks, absolute entry paths, and decompression bombs (> 256 MiB).
pub fn extract_portable_zip_safely(zip_path: &Path, dest_dir: &Path) -> anyhow::Result<()> {
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    std::fs::create_dir_all(dest_dir)?;

    let mut total_extracted: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_symlink() {
            anyhow::bail!("Refusing symlink entry inside update archive");
        }
        let Some(rel_path) = entry.enclosed_name() else {
            anyhow::bail!(
                "Refusing unsafe path traversal entry `{}` inside update archive",
                entry.name()
            );
        };
        let out_path = dest_dir.join(rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut out_file = File::create(&out_path)?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total_extracted = total_extracted.saturating_add(n as u64);
            if total_extracted > MAX_PORTABLE_EXTRACT_BYTES {
                anyhow::bail!("Portable update archive exceeded extraction safety cap");
            }
            out_file.write_all(&buf[..n])?;
        }
        out_file.flush()?;
    }
    Ok(())
}

/// Parses the JSON returned by `GET /repos/uuei/KuguaGC/releases/latest` into `ReleaseInfo`.
pub fn parse_github_latest_release_json(
    json_body: &str,
    current_version: &str,
) -> anyhow::Result<ReleaseInfo> {
    let payload: GitHubReleasePayload = serde_json::from_str(json_body)?;
    if payload.draft {
        anyhow::bail!("Latest GitHub release is marked as draft");
    }
    let tag_name = payload.tag_name.trim().to_string();
    if tag_name.is_empty() {
        anyhow::bail!("GitHub release payload missing tag_name");
    }
    let version = tag_name.trim_start_matches(['v', 'V']).to_string();
    let title = payload
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tag_name.clone());

    let html_url = payload
        .html_url
        .as_deref()
        .map(str::trim)
        .filter(|u| is_safe_github_release_url(u))
        .map(ToString::to_string)
        .unwrap_or_else(|| GITHUB_RELEASES_WEB_URL.to_string());

    let published_at = payload
        .published_at
        .as_deref()
        .map(|s| s.get(..10).unwrap_or(s).to_string())
        .unwrap_or_default();

    let body_summary = sanitize_release_notes(payload.body.as_deref().unwrap_or(""), 600);
    let is_newer = !payload.prerelease && is_version_newer(&tag_name, current_version);

    let assets: Vec<ReleaseAsset> = payload
        .assets
        .into_iter()
        .filter_map(|a| {
            let name = a.name.trim().to_string();
            let dl = a.browser_download_url?.trim().to_string();
            if name.is_empty() || !is_safe_github_download_url(&dl) {
                return None;
            }
            Some(ReleaseAsset {
                name,
                download_url: dl,
                size_bytes: a.size,
            })
        })
        .collect();

    Ok(ReleaseInfo {
        tag_name,
        version,
        title,
        html_url,
        published_at,
        body_summary,
        is_newer,
        assets,
    })
}

/// Normalizes Windows IE / Clash / FlClash / env proxy strings into the exact format accepted by
/// `WinHttpOpen(..., WINHTTP_ACCESS_TYPE_NAMED_PROXY, ...)`.
/// Strips `http://` or `https://` scheme prefixes that break WinHTTP named proxy parsing while
/// preserving `host:port` and `http=...;https=...` lists.
pub fn normalize_winhttp_proxy(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    // Skip socks-only URIs that WinHTTP NAMED_PROXY cannot speak directly
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("socks://")
        || lower.starts_with("socks4://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
    {
        return None;
    }
    let cleaned_parts: Vec<String> = trimmed
        .split(';')
        .filter_map(|part| {
            let p = part.trim();
            if p.is_empty() {
                return None;
            }
            if let Some((proto, addr)) = p.split_once('=') {
                let pr = proto.trim().to_ascii_lowercase();
                if pr.starts_with("socks") {
                    return None;
                }
                let a = addr
                    .trim()
                    .trim_start_matches("http://")
                    .trim_start_matches("https://")
                    .trim_end_matches('/');
                if a.is_empty() {
                    return None;
                }
                Some(format!("{pr}={a}"))
            } else {
                let a = p
                    .trim_start_matches("http://")
                    .trim_start_matches("https://")
                    .trim_end_matches('/');
                if a.is_empty() {
                    None
                } else {
                    Some(a.to_string())
                }
            }
        })
        .collect();
    if cleaned_parts.is_empty() {
        None
    } else {
        Some(cleaned_parts.join(";"))
    }
}

/// Extracts a release tag (e.g. `v2.2.1`) from GitHub's `https://github.com/uuei/KuguaGC/releases/latest`
/// 302 `Location` header (`.../releases/tag/v2.2.1`).
pub fn extract_tag_from_release_location(location: &str) -> Option<String> {
    let trimmed = location.trim();
    let idx = trimmed.find("/releases/tag/")?;
    let tail = &trimmed[idx + "/releases/tag/".len()..];
    let tag = tail.split(['?', '#', '/']).next().unwrap_or("").trim();
    if tag.is_empty() || tag.len() > 64 || parse_semver(tag).is_none() {
        return None;
    }
    Some(tag.to_string())
}

/// Builds a canonical `ReleaseInfo` directly from a verified GitHub tag (e.g. from the zero-rate-limit
/// `https://github.com/uuei/KuguaGC/releases/latest` redirect) when `api.github.com` hits anonymous
/// HTTP 403 rate limits on shared proxy exit nodes.
/// All download URLs stay strictly pinned to `https://github.com/uuei/KuguaGC/releases/download/<tag>/...`
/// and still require full `.sha256` verification before execution.
pub fn build_fallback_release_from_tag(
    tag_name: &str,
    current_version: &str,
) -> anyhow::Result<ReleaseInfo> {
    let tag = tag_name.trim();
    let Some((_, _, _, is_pre)) = parse_semver(tag) else {
        anyhow::bail!("Invalid fallback release tag `{tag}`");
    };
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let html_url = format!("https://github.com/uuei/KuguaGC/releases/tag/{tag}");
    if !is_safe_github_release_url(&html_url) {
        anyhow::bail!("Refusing unsafe fallback release URL");
    }
    let dl_base = format!("{ALLOWED_GITHUB_DOWNLOAD_PREFIX}{tag}");
    let setup_name = format!("KuguaGC-{version}-x64-setup.exe");
    let setup_sha = format!("{setup_name}.sha256");
    let zip_name = format!("KuguaGC-{version}-portable-x64.zip");
    let zip_sha = format!("{zip_name}.sha256");

    let assets = vec![
        ReleaseAsset {
            download_url: format!("{dl_base}/{setup_name}"),
            name: setup_name,
            size_bytes: 0,
        },
        ReleaseAsset {
            download_url: format!("{dl_base}/{setup_sha}"),
            name: setup_sha,
            size_bytes: 0,
        },
        ReleaseAsset {
            download_url: format!("{dl_base}/{zip_name}"),
            name: zip_name,
            size_bytes: 0,
        },
        ReleaseAsset {
            download_url: format!("{dl_base}/{zip_sha}"),
            name: zip_sha,
            size_bytes: 0,
        },
    ];
    if !assets
        .iter()
        .all(|a| is_safe_github_download_url(&a.download_url))
    {
        anyhow::bail!("Fallback asset URL failed allowlist check");
    }

    Ok(ReleaseInfo {
        tag_name: tag.to_string(),
        version,
        title: format!("KuguaGC {tag}"),
        html_url,
        published_at: String::new(),
        body_summary: String::new(),
        is_newer: !is_pre && is_version_newer(tag, current_version),
        assets,
    })
}

fn sanitize_release_notes(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for line in raw.lines() {
        let clean: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            count += 1;
        }
        for ch in trimmed.chars() {
            if count >= max_chars {
                out.push('…');
                return out;
            }
            out.push(ch);
            count += 1;
        }
    }
    out
}

/// Normalizes a Windows directory path for case-insensitive equality and prefix comparisons.
pub fn normalize_windows_dir_for_compare(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').replace('/', "\\");
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(&trimmed);
    let no_trail = stripped.trim_end_matches('\\');
    if no_trail.len() == 2 && no_trail.as_bytes()[1] == b':' {
        format!("{}\\", no_trail.to_ascii_lowercase())
    } else {
        no_trail.to_ascii_lowercase()
    }
}

/// Validates and sanitizes an existing install directory for NSIS `/D=<path>` preservation.
/// Rejects relative paths, UNC paths, quotes, control characters, bare drive roots (`C:\`),
/// and anything located inside `%TEMP%`.
pub fn sanitize_nsis_install_dir(dir: &Path, temp_dir: Option<&Path>) -> Option<String> {
    let raw = dir.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    let stripped = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let clean = stripped.replace('/', "\\");
    let clean = clean.trim_end_matches('\\');

    // Must be an absolute local drive path with at least one subdirectory (e.g. `D:\KuguaGC`),
    // never a bare drive root (`C:`), UNC (`\\server\share`), or relative path.
    let bytes = clean.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return None;
    }
    if clean.contains('"') || clean.chars().any(char::is_control) {
        return None;
    }

    if let Some(tmp) = temp_dir {
        let tmp_norm = normalize_windows_dir_for_compare(&tmp.to_string_lossy());
        let dir_norm = normalize_windows_dir_for_compare(clean);
        if !tmp_norm.is_empty()
            && (dir_norm == tmp_norm || dir_norm.starts_with(&format!("{tmp_norm}\\")))
        {
            return None;
        }
    }

    Some(clean.to_string())
}

/// Builds NSIS silent upgrade arguments preserving the original install directory (default or custom).
/// Per NSIS CLI specification, `/D=<path>` MUST appear strictly last with NO surrounding quotes
/// even when the path contains spaces or Unicode characters.
pub fn build_nsis_silent_upgrade_args(
    target_install_dir: Option<&Path>,
    temp_dir: Option<&Path>,
) -> String {
    if let Some(clean_dir) = target_install_dir.and_then(|d| sanitize_nsis_install_dir(d, temp_dir))
    {
        format!("/S /LAUNCH /D={clean_dir}")
    } else {
        "/S /LAUNCH".to_string()
    }
}

/// Determines whether in-app auto-update should download the Portable ZIP (in-place directory swap)
/// or the NSIS Setup EXE (uninstall previous + clean reinstall into original directory):
/// - Explicit `.portable` marker or `portable_mode = true` -> Portable ZIP
/// - Uninstaller present next to exe (`Uninstall.exe`) -> Installer EXE
/// - Current exe directory matches registered 64-bit `InstallDir` (NSIS or MSI) -> Installer EXE
/// - Current exe directory lives under `%ProgramFiles%` (legacy MSI installs) -> Installer EXE
/// - Standalone copied `KuguaGC.exe` in any arbitrary folder -> Portable ZIP (in-place update!)
pub fn detect_prefer_portable(
    exe_dir: &Path,
    config_portable_mode: bool,
    has_portable_marker: bool,
    has_uninstaller: bool,
    registered_install_dir: Option<&Path>,
    program_files_dir: Option<&Path>,
) -> bool {
    if has_portable_marker || config_portable_mode {
        return true;
    }
    if has_uninstaller {
        return false;
    }
    let exe_norm = normalize_windows_dir_for_compare(&exe_dir.to_string_lossy());
    if let Some(reg_dir) = registered_install_dir {
        let reg_norm = normalize_windows_dir_for_compare(&reg_dir.to_string_lossy());
        if !reg_norm.is_empty() && exe_norm == reg_norm {
            return false;
        }
    }
    if let Some(pf_dir) = program_files_dir {
        let pf_norm = normalize_windows_dir_for_compare(&pf_dir.to_string_lossy());
        if !pf_norm.is_empty()
            && (exe_norm == pf_norm || exe_norm.starts_with(&format!("{pf_norm}\\")))
        {
            return false;
        }
    }
    true
}

fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Generates a UTF-8 PowerShell hot-swap script for Portable ZIP / standalone `KuguaGC.exe` updates.
/// Safely handles Unicode/Chinese paths, spaces, and `&` characters, waits for the old process PID
/// to exit, removes old app binaries & built-in rules cleanly while preserving user configs/caches,
/// preserves whether `.portable` existed originally, relaunches the updated exe, and cleans staging.
pub fn build_portable_swap_ps1(
    pid: u32,
    src_dir: &Path,
    dst_dir: &Path,
    stage_dir: &Path,
    preserve_portable_marker: bool,
) -> String {
    let src_q = ps_single_quote(&src_dir.to_string_lossy());
    let dst_q = ps_single_quote(&dst_dir.to_string_lossy());
    let stage_q = ps_single_quote(&stage_dir.to_string_lossy());
    let keep_marker = if preserve_portable_marker {
        "$true"
    } else {
        "$false"
    };

    format!(
        "$ErrorActionPreference = 'SilentlyContinue'\r\n\
         $pidToWait = {pid}\r\n\
         $src = {src_q}\r\n\
         $dst = {dst_q}\r\n\
         $stage = {stage_q}\r\n\
         $keepPortable = {keep_marker}\r\n\
         for ($i = 0; $i -lt 60; $i++) {{\r\n\
           if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) {{ break }}\r\n\
           Start-Sleep -Milliseconds 500\r\n\
         }}\r\n\
         Start-Sleep -Milliseconds 250\r\n\
         if (-not $keepPortable) {{\r\n\
           Remove-Item -LiteralPath (Join-Path $src '.portable') -Force -ErrorAction SilentlyContinue\r\n\
         }}\r\n\
         foreach ($oldName in @('KuguaGC.exe', 'KuguaGCService.exe', 'kugua-gc.exe')) {{\r\n\
           $target = Join-Path $dst $oldName\r\n\
           if (Test-Path -LiteralPath $target) {{\r\n\
             Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue\r\n\
           }}\r\n\
         }}\r\n\
         $oldRules = Join-Path $dst 'assets\\rules'\r\n\
         if (Test-Path -LiteralPath $oldRules) {{\r\n\
           Remove-Item -LiteralPath $oldRules -Recurse -Force -ErrorAction SilentlyContinue\r\n\
         }}\r\n\
         Get-ChildItem -LiteralPath $src -Force | ForEach-Object {{\r\n\
           Copy-Item -LiteralPath $_.FullName -Destination $dst -Recurse -Force\r\n\
         }}\r\n\
         $newExe = Join-Path $dst 'KuguaGC.exe'\r\n\
         if (Test-Path -LiteralPath $newExe) {{\r\n\
           Start-Process -FilePath $newExe -WorkingDirectory $dst\r\n\
         }}\r\n\
         Start-Sleep -Milliseconds 300\r\n\
         Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue\r\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_stable_and_prerelease() {
        assert!(is_version_newer("v1.1.0", "1.0.0"));
        assert!(is_version_newer("v1.0.1", "1.0.0"));
        assert!(is_version_newer("v2.1.0", "2.0.0"));
        assert!(!is_version_newer("v1.0.0", "1.0.0"));
        assert!(!is_version_newer("v0.9.9", "1.0.0"));
        assert!(!is_version_newer("v1.2.0-rc.1", "1.1.0"));
        assert!(is_version_newer("v1.2.0", "1.2.0-rc.1"));
        assert!(!is_version_newer("not-a-version", "1.0.0"));
    }

    #[test]
    fn github_release_json_sanitizes_untrusted_url_and_selects_assets() {
        let json = r###"{
            "tag_name": "v2.1.0",
            "name": "KuguaGC v2.1.0",
            "html_url": "https://evil.example.com/phish",
            "published_at": "2026-12-29T08:00:00Z",
            "body": "## Highlights\n- Real in-app auto-updater",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "KuguaGC-2.1.0-x64-setup.exe",
                    "browser_download_url": "https://github.com/uuei/KuguaGC/releases/download/v2.1.0/KuguaGC-2.1.0-x64-setup.exe",
                    "size": 6559023
                },
                {
                    "name": "KuguaGC-2.1.0-x64-setup.exe.sha256",
                    "browser_download_url": "https://github.com/uuei/KuguaGC/releases/download/v2.1.0/KuguaGC-2.1.0-x64-setup.exe.sha256",
                    "size": 94
                },
                {
                    "name": "KuguaGC-2.1.0-portable-x64.zip",
                    "browser_download_url": "https://github.com/uuei/KuguaGC/releases/download/v2.1.0/KuguaGC-2.1.0-portable-x64.zip",
                    "size": 6207518
                },
                {
                    "name": "KuguaGC-2.1.0-portable-x64.zip.sha256",
                    "browser_download_url": "https://github.com/uuei/KuguaGC/releases/download/v2.1.0/KuguaGC-2.1.0-portable-x64.zip.sha256",
                    "size": 97
                },
                {
                    "name": "evil.exe",
                    "browser_download_url": "https://evil.example.com/malware.exe",
                    "size": 100
                }
            ]
        }"###;
        let info = parse_github_latest_release_json(json, "2.0.0").unwrap();
        assert!(info.is_newer);
        assert_eq!(info.version, "2.1.0");
        assert_eq!(info.html_url, GITHUB_RELEASES_WEB_URL);
        assert_eq!(
            info.assets.len(),
            4,
            "evil.example.com asset must be stripped"
        );

        let installed = info.select_asset(false).expect("installed setup asset");
        assert_eq!(installed.kind, UpdatePackageKind::InstallerExe);
        assert_eq!(installed.asset_name, "KuguaGC-2.1.0-x64-setup.exe");
        assert!(installed.sha256_url.is_some());

        let portable = info.select_asset(true).expect("portable zip asset");
        assert_eq!(portable.kind, UpdatePackageKind::PortableZip);
        assert_eq!(portable.asset_name, "KuguaGC-2.1.0-portable-x64.zip");
        assert!(portable.sha256_url.is_some());
    }

    #[test]
    fn allowlist_and_sha256_and_zip_slip_guards_work() {
        assert!(is_safe_github_release_url(
            "https://github.com/uuei/KuguaGC/releases/tag/v2.1.0"
        ));
        assert!(!is_safe_github_release_url("file:///C:/Windows/cmd.exe"));
        assert!(parse_allowlisted_https_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset/123"
        )
        .is_ok());
        assert!(parse_allowlisted_https_url("http://github.com/uuei/KuguaGC").is_err());
        assert!(parse_allowlisted_https_url("https://attacker.com/KuguaGC.exe").is_err());

        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("pkg.bin");
        std::fs::write(&file, b"kugua-gc-verified-payload").unwrap();
        let hex = compute_file_sha256_hex(&file).unwrap();
        let parsed = parse_sha256_file(&format!("{hex}  KuguaGC-2.1.0-x64-setup.exe\n")).unwrap();
        assert_eq!(parsed, hex);
        assert!(verify_file_sha256(&file, &parsed).is_ok());
        assert!(verify_file_sha256(&file, &"0".repeat(64)).is_err());

        // Zip-Slip test: craft archive containing `../evil.txt` and ensure extraction refuses!
        let bad_zip = tmp.path().join("bad.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../escape.txt", opts).unwrap();
            zw.write_all(b"boom").unwrap();
            zw.finish().unwrap();
        }
        let dest = tmp.path().join("out");
        assert!(extract_portable_zip_safely(&bad_zip, &dest).is_err());

        // Valid portable ZIP extracts cleanly
        let ok_zip = tmp.path().join("ok.zip");
        {
            let f = File::create(&ok_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("KuguaGC.exe", opts).unwrap();
            zw.write_all(b"MZ-fake-pe").unwrap();
            zw.finish().unwrap();
        }
        let ok_dest = tmp.path().join("ok_out");
        extract_portable_zip_safely(&ok_zip, &ok_dest).unwrap();
        assert_eq!(
            std::fs::read(ok_dest.join("KuguaGC.exe")).unwrap(),
            b"MZ-fake-pe"
        );
    }

    #[test]
    fn winhttp_proxy_normalizer_and_zero_rate_limit_fallback_work() {
        assert_eq!(
            normalize_winhttp_proxy("http://127.0.0.1:7890/"),
            Some("127.0.0.1:7890".to_string())
        );
        assert_eq!(
            normalize_winhttp_proxy(
                "http=http://127.0.0.1:7890;https=http://127.0.0.1:7890;socks=127.0.0.1:7891"
            ),
            Some("http=127.0.0.1:7890;https=127.0.0.1:7890".to_string())
        );
        assert_eq!(normalize_winhttp_proxy("socks5://127.0.0.1:1080"), None);

        let tag = extract_tag_from_release_location(
            "https://github.com/uuei/KuguaGC/releases/tag/v2.2.1?ref=latest",
        )
        .unwrap();
        assert_eq!(tag, "v2.2.1");

        let info = build_fallback_release_from_tag(&tag, "2.2.0").unwrap();
        assert!(info.is_newer);
        assert_eq!(info.version, "2.2.1");
        let setup = info.select_asset(false).unwrap();
        assert_eq!(setup.asset_name, "KuguaGC-2.2.1-x64-setup.exe");
        assert!(setup.sha256_url.is_some());
        let zip = info.select_asset(true).unwrap();
        assert_eq!(zip.asset_name, "KuguaGC-2.2.1-portable-x64.zip");
        assert!(zip.sha256_url.is_some());
    }

    #[test]
    fn v2_2_5_install_dir_preservation_and_mode_detection_work() {
        let tmp = Path::new(r"C:\Users\uuei\AppData\Local\Temp");
        // Custom path with spaces & Chinese characters: unquoted /D= strictly at end!
        assert_eq!(
            build_nsis_silent_upgrade_args(Some(Path::new(r"D:\我的工具\Kugua GC\")), Some(tmp)),
            r"/S /LAUNCH /D=D:\我的工具\Kugua GC"
        );
        // Default Program Files path
        assert_eq!(
            build_nsis_silent_upgrade_args(Some(Path::new(r"C:\Program Files\KuguaGC")), Some(tmp)),
            r"/S /LAUNCH /D=C:\Program Files\KuguaGC"
        );
        // Rejects TEMP, UNC, bare root, and embedded quotes
        assert_eq!(
            build_nsis_silent_upgrade_args(
                Some(Path::new(
                    r"C:\Users\uuei\AppData\Local\Temp\KuguaGC-Update"
                )),
                Some(tmp)
            ),
            "/S /LAUNCH"
        );
        assert_eq!(
            build_nsis_silent_upgrade_args(Some(Path::new(r"\\server\share\KuguaGC")), Some(tmp)),
            "/S /LAUNCH"
        );
        assert_eq!(
            build_nsis_silent_upgrade_args(Some(Path::new(r"C:\")), Some(tmp)),
            "/S /LAUNCH"
        );

        let pf = Path::new(r"C:\Program Files");
        // 1. Custom NSIS install (has Uninstall.exe) -> InstallerExe (prefer_portable = false)
        assert!(!detect_prefer_portable(
            Path::new(r"D:\Apps\KuguaGC"),
            false,
            false,
            true,
            None,
            Some(pf)
        ));
        // 2. Custom MSI install (matches registered InstallDir) -> InstallerExe
        assert!(!detect_prefer_portable(
            Path::new(r"D:\Apps\KuguaGC"),
            false,
            false,
            false,
            Some(Path::new(r"d:\apps\kuguagc\")),
            Some(pf)
        ));
        // 3. Legacy MSI in Program Files without InstallDir reg -> InstallerExe
        assert!(!detect_prefer_portable(
            Path::new(r"C:\Program Files\KuguaGC"),
            false,
            false,
            false,
            None,
            Some(pf)
        ));
        // 4. Standalone copied KuguaGC.exe without .portable or Uninstall.exe -> Portable in-place!
        assert!(detect_prefer_portable(
            Path::new(r"E:\Desktop\KuguaGC"),
            false,
            false,
            false,
            Some(Path::new(r"C:\Program Files\KuguaGC")),
            Some(pf)
        ));
        // 5. Explicit .portable marker always wins
        assert!(detect_prefer_portable(
            Path::new(r"D:\Apps\KuguaGC"),
            false,
            true,
            true,
            Some(Path::new(r"D:\Apps\KuguaGC")),
            Some(pf)
        ));

        // PowerShell swap script properly escapes single quotes & preserves standalone mode
        let ps1 = build_portable_swap_ps1(
            4242,
            Path::new(r"C:\Temp\stage\extracted"),
            Path::new(r"D:\Bob's Tools\中文目录 & KuguaGC"),
            Path::new(r"C:\Temp\stage"),
            false,
        );
        assert!(ps1.contains("D:\\Bob''s Tools\\中文目录 & KuguaGC"));
        assert!(ps1.contains("$keepPortable = $false"));
    }
}
