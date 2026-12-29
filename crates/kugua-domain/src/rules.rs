use crate::types::{CleanupCategory, RiskLevel};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const BUILTIN_AI_DEV_RULES_TOML: &str = include_str!("../../../assets/rules/ai-dev-rules.toml");
pub const BUILTIN_WINAPP2_INI: &str = include_str!("../../../assets/rules/winapp2-sample.ini");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RulePack {
    pub schema_version: u32,
    #[serde(default)]
    pub protected_assets: ProtectedAssetsRule,
    #[serde(default)]
    pub protected_processes: ProtectedProcessesRule,
    #[serde(default)]
    pub disk_rules: Vec<DiskRule>,
    #[serde(default)]
    pub shadow_signatures: Vec<ShadowSignature>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProtectedAssetsRule {
    #[serde(default)]
    pub path_globs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProtectedProcessesRule {
    #[serde(default)]
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskRule {
    pub id: String,
    pub category: CleanupCategory,
    pub name_en: String,
    pub name_zh: String,
    pub description_en: String,
    pub description_zh: String,
    pub risk: RiskLevel,
    #[serde(default)]
    pub min_idle_days: u64,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub exclude_globs: Vec<String>,
    #[serde(default)]
    pub project_markers: Vec<String>,
    #[serde(default)]
    pub artifact_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShadowSignature {
    pub id: String,
    pub label_en: String,
    pub label_zh: String,
    pub process_names: Vec<String>,
    pub cmdline_keywords: Vec<String>,
    pub parent_ai_hosts: Vec<String>,
    #[serde(default = "default_grace_secs")]
    pub grace_seconds: u64,
    #[serde(default = "default_weight")]
    pub weight: u8,
}

fn default_grace_secs() -> u64 {
    30
}

fn default_weight() -> u8 {
    30
}

impl RulePack {
    pub fn builtin() -> Self {
        toml::from_str(BUILTIN_AI_DEV_RULES_TOML)
            .expect("built-in ai-dev-rules.toml must always be valid TOML")
    }

    pub fn from_toml(raw: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Winapp2FileKey {
    pub base_path: String,
    pub patterns: Vec<String>,
    pub recurse: bool,
    pub remove_self: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Winapp2ExcludeKey {
    pub kind: String,
    pub path_template: String,
    pub pattern: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Winapp2Entry {
    pub id: String,
    pub name: String,
    pub section: String,
    pub warning: Option<String>,
    pub default_enabled: bool,
    pub detect_files: Vec<String>,
    pub detect_reg_keys: Vec<String>,
    pub file_keys: Vec<Winapp2FileKey>,
    pub exclude_keys: Vec<Winapp2ExcludeKey>,
    pub risk: RiskLevel,
}

/// High-speed Winapp2.ini parser compatible with MoscaDotTo/Winapp2 (4,000+ community rules).
pub fn parse_winapp2_ini(input: &str) -> Vec<Winapp2Entry> {
    parse_winapp2_ini_with_trust(input, true)
}

/// External/user-imported Winapp2 rules are always downgraded to `RiskLevel::Review`
/// (`default_enabled = false`) so unverified community rules never auto-select for deletion.
pub fn parse_winapp2_ini_with_trust(input: &str, is_builtin_curated: bool) -> Vec<Winapp2Entry> {
    let mut entries = Vec::new();
    let mut current: Option<Winapp2Entry> = None;

    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() > 2 {
            if let Some(mut finished) = current.take() {
                finalize_entry(&mut finished, is_builtin_curated);
                if !finished.file_keys.is_empty() {
                    entries.push(finished);
                }
            }
            let name = line[1..line.len() - 1].trim().to_string();
            let id = format!(
                "winapp2.{}",
                name.to_ascii_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>()
                    .trim_matches('_')
            );
            current = Some(Winapp2Entry {
                id,
                name,
                section: "Applications".to_string(),
                warning: None,
                default_enabled: false,
                detect_files: Vec::new(),
                detect_reg_keys: Vec::new(),
                file_keys: Vec::new(),
                exclude_keys: Vec::new(),
                risk: RiskLevel::Review,
            });
            continue;
        }

        let Some(entry) = current.as_mut() else {
            continue;
        };
        let Some((key_raw, val_raw)) = line.split_once('=') else {
            continue;
        };
        let key = key_raw.trim().to_ascii_lowercase();
        let val = val_raw.trim();

        if key == "section" {
            entry.section = val.to_string();
        } else if key == "langsecref" {
            entry.section = lang_sec_ref_name(val).to_string();
        } else if key == "warning" {
            entry.warning = Some(val.to_string());
        } else if key == "default" {
            entry.default_enabled = val.eq_ignore_ascii_case("true");
        } else if key.starts_with("detectfile") {
            entry.detect_files.push(val.to_string());
        } else if key.starts_with("detect") {
            entry.detect_reg_keys.push(val.to_string());
        } else if key.starts_with("excludekey") {
            if let Some(ek) = parse_exclude_key(val) {
                entry.exclude_keys.push(ek);
            }
        } else if key.starts_with("filekey") {
            if let Some(fk) = parse_file_key(val) {
                entry.file_keys.push(fk);
            }
        }
    }

    if let Some(mut finished) = current.take() {
        finalize_entry(&mut finished, is_builtin_curated);
        if !finished.file_keys.is_empty() {
            entries.push(finished);
        }
    }
    entries
}

fn finalize_entry(entry: &mut Winapp2Entry, is_builtin_curated: bool) {
    entry.risk = classify_winapp2_risk(entry);
    if !is_builtin_curated && entry.risk == RiskLevel::Safe {
        entry.risk = RiskLevel::Review;
        entry.default_enabled = false;
    }
}

fn parse_exclude_key(val: &str) -> Option<Winapp2ExcludeKey> {
    // Winapp2 ExcludeKey syntax: FILE|%AppData%\App|keep.json  OR  PATH|%AppData%\App\Keep\|*.*
    let mut parts = val.split('|');
    let kind = parts.next()?.trim().to_ascii_uppercase();
    let path_template = parts.next()?.trim().to_string();
    if path_template.is_empty() {
        return None;
    }
    let pattern = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    Some(Winapp2ExcludeKey {
        kind,
        path_template,
        pattern,
    })
}

fn parse_file_key(val: &str) -> Option<Winapp2FileKey> {
    let mut parts = val.split('|');
    let base_path = parts.next()?.trim().to_string();
    if base_path.is_empty() {
        return None;
    }
    let pattern_part = parts.next().unwrap_or("*.*").trim();
    let patterns: Vec<String> = pattern_part
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    let flag_part = parts.next().unwrap_or("").trim().to_ascii_uppercase();
    let recurse = flag_part == "RECURSE" || flag_part == "REMOVESELF";
    let remove_self = flag_part == "REMOVESELF";

    Some(Winapp2FileKey {
        base_path,
        patterns: if patterns.is_empty() {
            vec!["*.*".to_string()]
        } else {
            patterns
        },
        recurse,
        remove_self,
    })
}

fn classify_winapp2_risk(entry: &Winapp2Entry) -> RiskLevel {
    let lower_name = entry.name.to_ascii_lowercase();
    if lower_name.contains("password")
        || lower_name.contains("session")
        || lower_name.contains("cookie")
        || lower_name.contains("saved")
        || lower_name.contains("credential")
        || lower_name.contains("token")
        || lower_name.contains("history")
    {
        return RiskLevel::Protected;
    }
    if entry.warning.is_some() {
        return RiskLevel::Review;
    }
    if lower_name.contains("cache")
        || lower_name.contains("log")
        || lower_name.contains("temp")
        || lower_name.contains("shader")
    {
        RiskLevel::Safe
    } else {
        RiskLevel::Review
    }
}

fn lang_sec_ref_name(code: &str) -> &'static str {
    match code.trim() {
        "3001" => "Internet Explorer",
        "3005" => "Edge",
        "3006" => "Edge Chromium",
        "3021" => "Applications",
        "3022" => "Internet",
        "3023" => "Multimedia",
        "3024" => "Utilities",
        "3025" => "Windows",
        "3026" => "Firefox",
        "3027" => "Opera",
        "3028" => "Safari",
        "3029" => "Chrome",
        "3030" => "Thunderbird",
        "3031" => "Windows Store",
        _ => "Applications",
    }
}

/// Expands Windows `%VAR%` templates safely using an injected environment map.
pub fn expand_env_template(template: &str, env_map: &HashMap<String, String>) -> Option<PathBuf> {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            let mut var_name = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '%' {
                    closed = true;
                    break;
                }
                var_name.push(next);
            }
            if !closed || var_name.is_empty() {
                return None;
            }
            let key = var_name.to_ascii_uppercase();
            let val = env_map.get(&key)?;
            if val.trim().is_empty() {
                return None;
            }
            out.push_str(val);
        } else {
            out.push(c);
        }
    }
    if out.trim().is_empty() {
        None
    } else {
        #[cfg(not(target_os = "windows"))]
        let out = if out.starts_with('/') {
            out.replace('\\', "/")
        } else {
            out
        };
        Some(PathBuf::from(out))
    }
}

pub fn collect_process_env_upper() -> HashMap<String, String> {
    let mut map: HashMap<String, String> = std::env::vars()
        .map(|(k, v)| (k.to_ascii_uppercase(), v))
        .collect();
    if !map.contains_key("USERPROFILE") {
        if let Some(home) = map.get("HOME").cloned() {
            map.insert("USERPROFILE".to_string(), home);
        }
    }
    map
}

/// Zero-allocation ASCII case-insensitive & slash-normalized glob matcher (`*`, `?`, `**`).
pub fn glob_match_ci(pattern: &str, candidate: &str) -> bool {
    let p = pattern.as_bytes();
    let s = candidate.as_bytes();
    let (mut pi, mut si) = (0usize, 0usize);
    let (mut star_p, mut star_s) = (None, 0usize);
    while si < s.len() {
        if pi < p.len() && (p[pi] == b'?' || norm_byte(p[pi]) == norm_byte(s[si])) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            while pi < p.len() && p[pi] == b'*' {
                pi += 1;
            }
            star_p = Some(pi);
            star_s = si;
        } else if let Some(sp) = star_p {
            star_s += 1;
            si = star_s;
            pi = sp;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[inline]
fn norm_byte(b: u8) -> u8 {
    if b == b'\\' {
        b'/'
    } else {
        b.to_ascii_lowercase()
    }
}

const MAX_EXTERNAL_WINAPP2_BYTES: u64 = 16 * 1024 * 1024;

pub fn load_winapp2_rules(custom_path: Option<&Path>) -> Vec<Winapp2Entry> {
    let mut rules = parse_winapp2_ini_with_trust(BUILTIN_WINAPP2_INI, true);
    if let Some(path) = custom_path {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if !meta.file_type().is_symlink()
                && meta.is_file()
                && meta.len() <= MAX_EXTERNAL_WINAPP2_BYTES
            {
                if let Ok(file) = std::fs::File::open(path) {
                    use std::io::Read;
                    let mut raw = String::new();
                    if file
                        .take(MAX_EXTERNAL_WINAPP2_BYTES + 1)
                        .read_to_string(&mut raw)
                        .is_ok()
                        && (raw.len() as u64) <= MAX_EXTERNAL_WINAPP2_BYTES
                    {
                        rules.extend(parse_winapp2_ini_with_trust(&raw, false));
                    }
                }
            }
        }
    }
    rules
}
