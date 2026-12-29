//! GitHub Releases auto-update metadata parser, semver comparison, and URL allowlist validator.
//! Zero `unsafe` code; strictly validates release URLs against the official `uuei/UueiPulse` repository.

use serde::Deserialize;

pub const GITHUB_RELEASES_API_HOST: &str = "api.github.com";
pub const GITHUB_RELEASES_API_PATH: &str = "/repos/uuei/UueiPulse/releases/latest";
pub const GITHUB_RELEASES_WEB_URL: &str = "https://github.com/uuei/UueiPulse/releases";
pub const ALLOWED_GITHUB_URL_PREFIX: &str = "https://github.com/uuei/UueiPulse/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub title: String,
    pub html_url: String,
    pub published_at: String,
    pub body_summary: String,
    pub is_newer: bool,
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
}

/// Parses a version string like `v1.2.3`, `1.2.3`, or `v1.2.0-rc.1` into
/// `(major, minor, patch, is_prerelease)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    // Strip build metadata (`+...`) first.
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
/// Pre-release tags are never treated as an automatic upgrade over an equal or newer stable version.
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

/// Strict allowlist ensuring browser launch only ever opens official `uuei/UueiPulse` GitHub URLs.
pub fn is_safe_github_release_url(url: &str) -> bool {
    if !url.starts_with(ALLOWED_GITHUB_URL_PREFIX) || url.len() > 512 {
        return false;
    }
    !url.chars()
        .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
}

/// Parses the JSON returned by `GET /repos/uuei/UueiPulse/releases/latest` into `ReleaseInfo`.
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

    Ok(ReleaseInfo {
        tag_name,
        version,
        title,
        html_url,
        published_at,
        body_summary,
        is_newer,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_stable_and_prerelease() {
        assert!(is_version_newer("v1.1.0", "1.0.0"));
        assert!(is_version_newer("v1.0.1", "1.0.0"));
        assert!(is_version_newer("v2.0.0", "1.9.9"));
        assert!(!is_version_newer("v1.0.0", "1.0.0"));
        assert!(!is_version_newer("v0.9.9", "1.0.0"));
        assert!(!is_version_newer("v1.2.0-rc.1", "1.1.0"));
        assert!(is_version_newer("v1.2.0", "1.2.0-rc.1"));
        assert!(!is_version_newer("not-a-version", "1.0.0"));
    }

    #[test]
    fn github_release_json_sanitizes_untrusted_url() {
        let json = r###"{
            "tag_name": "v1.2.0",
            "name": "UueiPulse v1.2.0",
            "html_url": "https://evil.example.com/phish",
            "published_at": "2026-12-29T05:00:00Z",
            "body": "## Highlights\n- Faster scan\n- FlClash UI",
            "draft": false,
            "prerelease": false
        }"###;
        let info = parse_github_latest_release_json(json, "1.1.0").unwrap();
        assert!(info.is_newer);
        assert_eq!(info.version, "1.2.0");
        assert_eq!(info.html_url, GITHUB_RELEASES_WEB_URL);
        assert_eq!(info.published_at, "2026-12-29");
        assert!(info.body_summary.contains("Faster scan"));
    }

    #[test]
    fn safe_github_url_allowlist_blocks_injection() {
        assert!(is_safe_github_release_url(
            "https://github.com/uuei/UueiPulse/releases/tag/v1.1.0"
        ));
        assert!(!is_safe_github_release_url("file:///C:/Windows/cmd.exe"));
        assert!(!is_safe_github_release_url(
            "https://github.com/uuei/UueiPulse/releases\" & calc.exe"
        ));
    }
}
