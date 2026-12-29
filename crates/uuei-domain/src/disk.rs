use crate::audit::{AuditJournal, AuditRecord};
use crate::config::WhitelistState;
use crate::rules::{expand_env_template, glob_match_ci, RulePack, Winapp2Entry, Winapp2ExcludeKey};
use crate::safety::{normalize_path_for_policy, SafetyValidator, ValidatedPlan};
use crate::types::{
    ActionExecutionResult, CleanupCandidate, CleanupCategory, DiskTreemapNode, DuplicateGroup,
    ExecutionPlan, ExecutionReport, PlanAction, RiskLevel, SystemHal, WslVhdxInfo,
};
use chrono::Utc;
use jwalk::WalkDir;
use rayon::prelude::*;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MAX_DUPLICATE_FILES_SCAN: usize = 250_000;
const MAX_FALLBACK_TREE_DEPTH: usize = 128;

/// Scans built-in AI/Dev TOML rules, dormant project artifacts, and Winapp2.ini rules
/// into read-only `CleanupCandidate` entries (never deletes during scan!).
/// Honors `DetectFile`, `ExcludeKey`, `exclude_globs`, and selective `FileKey` patterns so
/// execution ONLY touches explicitly matched files and NEVER deletes entire parent directories.
pub fn scan_cleanup_candidates(
    rule_pack: &RulePack,
    winapp2_rules: &[Winapp2Entry],
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    hal: &dyn SystemHal,
    env_map: &HashMap<String, String>,
) -> Vec<CleanupCandidate> {
    let cfg = whitelist.config();
    let disabled: std::collections::HashSet<&str> = cfg
        .whitelist
        .disabled_rule_ids
        .iter()
        .map(String::as_str)
        .collect();
    let mut candidates = Vec::new();
    let now = SystemTime::now();

    // 1. Path-based AI/Dev/System rules
    for rule in &rule_pack.disk_rules {
        if disabled.contains(rule.id.as_str()) || rule.category == CleanupCategory::WslDocker {
            continue;
        }
        if rule.category == CleanupCategory::DevArtifacts && !rule.artifact_dirs.is_empty() {
            let dormant = scan_dormant_project_artifacts(
                &cfg.cleanup.project_scan_roots,
                rule,
                cfg.cleanup.dormant_project_days,
                whitelist,
                validator,
                hal,
            );
            candidates.extend(dormant);
            continue;
        }

        let effective_idle = if rule.id == "ai.ollama.models" {
            cfg.cleanup.ollama_idle_days
        } else {
            rule.min_idle_days
        };

        let mut seen_rule_paths = std::collections::HashSet::new();
        for raw_tpl in &rule.paths {
            let Some(expanded) = expand_env_template(raw_tpl, env_map) else {
                continue;
            };
            for target_path in expand_single_wildcard_path(&expanded) {
                let norm_key = normalize_path_for_policy(&target_path.to_string_lossy());
                if norm_key.is_empty() || !seen_rule_paths.insert(norm_key.clone()) {
                    continue;
                }
                let Ok(meta) = std::fs::symlink_metadata(&target_path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }

                // SystemTemp roots (`%TEMP%`, `%LOCALAPPDATA%\Temp`) are intentionally listed in
                // `protected_exact_roots` so the directory itself is NEVER deleted, while aged child
                // files inside them ARE cleanable. Validate syntax + non-reparse on the container,
                // then validate EVERY individual child file inside `collect_path_files_safely`!
                let is_temp_container =
                    rule.category == CleanupCategory::SystemTemp && meta.is_dir();
                if is_temp_container {
                    if !whitelist.is_healthy()
                        || SafetyValidator::validate_path_syntax(&target_path).is_err()
                        || !matches!(hal.is_reparse_or_symlink(&target_path), Ok(false))
                        || hal.canonicalize_final_path(&target_path).is_err()
                    {
                        continue;
                    }
                } else if validator
                    .validate_cleanup_path(&target_path, whitelist, hal)
                    .is_err()
                {
                    continue;
                }

                let (size_bytes, idle_days, matched_files, skipped_any) = collect_path_files_safely(
                    &target_path,
                    &rule.exclude_globs,
                    effective_idle,
                    now,
                    validator,
                    whitelist,
                    hal,
                );
                if size_bytes == 0 || matched_files.is_empty() {
                    continue;
                }

                // Always emit explicit file-level `matched_files` when scanning a SystemTemp container,
                // when `exclude_globs` or `min_idle_days > 0` are active, or when any file was skipped,
                // so newer files, excluded files, and the `%TEMP%` root itself are ALWAYS preserved!
                let explicit_files = if meta.is_dir()
                    && (is_temp_container
                        || skipped_any
                        || effective_idle > 0
                        || !rule.exclude_globs.is_empty())
                {
                    matched_files
                } else {
                    Vec::new()
                };

                let norm_slash = norm_key.replace('\\', "/");
                let requires_elevation =
                    norm_slash.contains("/programdata/") || norm_slash.contains("/windows/");

                candidates.push(CleanupCandidate {
                    id: format!("{}::{}", rule.id, target_path.to_string_lossy()),
                    rule_id: rule.id.clone(),
                    category: rule.category,
                    title_zh: rule.name_zh.clone(),
                    title_en: rule.name_en.clone(),
                    reason_zh: rule.description_zh.clone(),
                    reason_en: rule.description_en.clone(),
                    path: target_path,
                    matched_files: explicit_files,
                    estimated_bytes: size_bytes,
                    idle_days,
                    risk: rule.risk,
                    selected_by_default: rule.risk == RiskLevel::Safe,
                    requires_elevation,
                    use_recycle_bin: cfg.cleanup.recycle_bin_first,
                    git_dirty: None,
                });
            }
        }
    }

    // 2. Winapp2.ini rules (honoring DetectFile, FileKey patterns, ExcludeKey, and REMOVESELF!)
    for entry in winapp2_rules {
        if disabled.contains(entry.id.as_str()) || entry.risk == RiskLevel::Protected {
            continue;
        }
        // Honor DetectFile gating when DetectFile entries are present and no Detect reg keys override.
        if !entry.detect_files.is_empty() && entry.detect_reg_keys.is_empty() {
            let any_detected = entry.detect_files.iter().any(|df| {
                expand_env_template(df, env_map)
                    .map(|p| {
                        expand_single_wildcard_path(&p)
                            .into_iter()
                            .any(|x| x.exists())
                    })
                    .unwrap_or(false)
            });
            if !any_detected {
                continue;
            }
        }

        let expanded_excludes = expand_winapp2_excludes(&entry.exclude_keys, env_map);

        for fk in &entry.file_keys {
            let Some(base_expanded) = expand_env_template(&fk.base_path, env_map) else {
                continue;
            };
            for target_dir in expand_single_wildcard_path(&base_expanded) {
                if !target_dir.exists() {
                    continue;
                }
                if validator
                    .validate_cleanup_path(&target_dir, whitelist, hal)
                    .is_err()
                {
                    continue;
                }
                let (bytes, idle_days, matched_files, skipped_any) = collect_winapp2_matches(
                    &target_dir,
                    &fk.patterns,
                    fk.recurse,
                    &expanded_excludes,
                    now,
                    validator,
                    whitelist,
                    hal,
                );
                if bytes == 0 || matched_files.is_empty() {
                    continue;
                }

                // Only allow directory-level deletion if REMOVESELF is set, wildcard-all, zero excludes, AND zero skipped files!
                let can_remove_dir = fk.remove_self
                    && !skipped_any
                    && expanded_excludes.is_empty()
                    && fk.patterns.iter().any(|p| p == "*.*" || p == "*");

                candidates.push(CleanupCandidate {
                    id: format!("{}::{}", entry.id, target_dir.to_string_lossy()),
                    rule_id: entry.id.clone(),
                    category: CleanupCategory::Winapp2,
                    title_zh: format!("[Winapp2] {}", entry.name),
                    title_en: format!("[Winapp2] {}", entry.name),
                    reason_zh: entry.warning.clone().unwrap_or_else(|| {
                        format!(
                            "社区规则分类：{}（精准匹配 {} 个文件）",
                            entry.section,
                            matched_files.len()
                        )
                    }),
                    reason_en: entry.warning.clone().unwrap_or_else(|| {
                        format!(
                            "Community rule ({}, {} matched files)",
                            entry.section,
                            matched_files.len()
                        )
                    }),
                    path: target_dir,
                    matched_files: if can_remove_dir {
                        Vec::new()
                    } else {
                        matched_files
                    },
                    estimated_bytes: bytes,
                    idle_days,
                    risk: entry.risk,
                    selected_by_default: entry.risk == RiskLevel::Safe && entry.default_enabled,
                    requires_elevation: false,
                    use_recycle_bin: cfg.cleanup.recycle_bin_first,
                    git_dirty: None,
                });
            }
        }
    }

    candidates.sort_by_key(|a| std::cmp::Reverse(a.estimated_bytes));
    candidates
}

fn scan_dormant_project_artifacts(
    roots: &[PathBuf],
    rule: &crate::rules::DiskRule,
    min_idle_days: u64,
    whitelist: &WhitelistState,
    validator: &SafetyValidator,
    hal: &dyn SystemHal,
) -> Vec<CleanupCandidate> {
    let now = SystemTime::now();
    let mut found = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(false)
            .max_depth(4)
            .into_iter()
            .flatten()
        {
            if !entry.file_type().is_dir() {
                continue;
            }
            let dir_path = entry.path();
            let has_marker = rule
                .project_markers
                .iter()
                .any(|m| dir_path.join(m).exists());
            if !has_marker {
                continue;
            }

            let project_idle_days = compute_project_idle_days(&dir_path, now);
            if project_idle_days < min_idle_days {
                continue;
            }
            let git_dirty = detect_git_dirty_heuristic(&dir_path);

            for art in &rule.artifact_dirs {
                let art_path = dir_path.join(art);
                if !art_path.is_dir() {
                    continue;
                }
                if validator
                    .validate_cleanup_path(&art_path, whitelist, hal)
                    .is_err()
                {
                    continue;
                }
                let (bytes, _, _, _) = collect_path_files_safely(
                    &art_path,
                    &rule.exclude_globs,
                    0,
                    now,
                    validator,
                    whitelist,
                    hal,
                );
                if bytes < 1024 * 1024 {
                    continue;
                }
                let project_name = dir_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("project");
                found.push(CleanupCandidate {
                    id: format!("{}::{}", rule.id, art_path.to_string_lossy()),
                    rule_id: rule.id.clone(),
                    category: CleanupCategory::DevArtifacts,
                    title_zh: format!("沉睡项目构建产物：{project_name}/{art}"),
                    title_en: format!("Dormant project artifact: {project_name}/{art}"),
                    reason_zh: format!(
                        "项目已沉睡 {} 天{}；删除后可通过包管理器重新构建。",
                        project_idle_days,
                        if git_dirty == Some(true) {
                            "（检测到 Git 工作区可能有未提交改动，请确认）"
                        } else {
                            ""
                        }
                    ),
                    reason_en: format!(
                        "Project idle for {} days{}; rebuildable via build tool.",
                        project_idle_days,
                        if git_dirty == Some(true) {
                            " (Git worktree may have uncommitted changes)"
                        } else {
                            ""
                        }
                    ),
                    path: art_path,
                    matched_files: Vec::new(),
                    estimated_bytes: bytes,
                    idle_days: project_idle_days,
                    risk: RiskLevel::Review,
                    selected_by_default: false,
                    requires_elevation: false,
                    use_recycle_bin: whitelist.config().cleanup.recycle_bin_first,
                    git_dirty,
                });
            }
        }
    }
    found
}

fn is_skipped_source_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "target"
            | "node_modules"
            | ".venv"
            | "venv"
            | "dist"
            | "build"
            | ".next"
            | ".turbo"
            | "__pycache__"
    )
}

/// Recursively checks non-artifact project files (depth <= 6) so edits inside `src/`/`crates/`
/// accurately reflect active projects rather than falsely marking them dormant!
pub fn compute_project_idle_days(project_dir: &Path, now: SystemTime) -> u64 {
    let mut latest = SystemTime::UNIX_EPOCH;
    let mut stack = vec![(project_dir.to_path_buf(), 0usize)];
    let mut visited = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 || visited > 10_000 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if is_skipped_source_dir(&s) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if let Ok(m) = meta.modified() {
                if m > latest {
                    latest = m;
                }
            }
            if meta.is_dir() && depth < 6 {
                stack.push((entry.path(), depth + 1));
            }
        }
    }

    if latest == SystemTime::UNIX_EPOCH {
        if let Ok(meta) = std::fs::metadata(project_dir) {
            if let Ok(m) = meta.modified() {
                latest = m;
            }
        }
    }
    now.duration_since(latest)
        .unwrap_or(Duration::ZERO)
        .as_secs()
        / 86400
}

/// Detects potential uncommitted source edits across nested `src/` directories and supports
/// both standard `.git/` directories and `.git` worktree/submodule `gitdir:` pointer files.
pub fn detect_git_dirty_heuristic(project_dir: &Path) -> Option<bool> {
    let git_entry = project_dir.join(".git");
    let git_meta = std::fs::symlink_metadata(&git_entry).ok()?;
    if git_meta.file_type().is_symlink() {
        return None;
    }
    let resolved_git_dir = if git_meta.is_dir() {
        git_entry
    } else if git_meta.is_file() {
        let content = std::fs::read_to_string(&git_entry).ok()?;
        let target = content.trim().strip_prefix("gitdir:")?.trim();
        let p = PathBuf::from(target);
        let candidate = if p.is_absolute() {
            p
        } else {
            project_dir.join(p)
        };
        // Reject UNC (`\\attacker\share`), device namespaces, `..` traversal, and symlinks to prevent SMB coercion!
        if SafetyValidator::validate_path_syntax(&candidate).is_err() {
            return None;
        }
        let target_meta = std::fs::symlink_metadata(&candidate).ok()?;
        if target_meta.file_type().is_symlink() || !target_meta.is_dir() {
            return None;
        }
        candidate
    } else {
        return None;
    };

    let index_path = resolved_git_dir.join("index");
    let index_meta = std::fs::symlink_metadata(&index_path).ok()?;
    if index_meta.file_type().is_symlink() || !index_meta.is_file() {
        return None;
    }
    let index_mtime = index_meta.modified().ok()?;

    let mut stack = vec![(project_dir.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > 6 || visited > 10_000 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if s.starts_with('.') || is_skipped_source_dir(&s) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_file() {
                if let Ok(m) = meta.modified() {
                    if m > index_mtime + Duration::from_secs(60) {
                        return Some(true);
                    }
                }
            } else if meta.is_dir() && depth < 6 {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Some(false)
}

/// Escapes a string safely inside a PowerShell single-quoted literal (`'...'` with `'` -> `''`).
fn ps_single_quote(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    format!("'{}'", clean.replace('\'', "''"))
}

/// Inspects WSL2 & Docker `.vhdx` virtual disks (strictly read-only advisor — NEVER deletable).
pub fn scan_wsl_vhdx(env_map: &HashMap<String, String>) -> Vec<WslVhdxInfo> {
    let patterns = [
        "%LOCALAPPDATA%\\Docker\\wsl\\disk\\docker_data.vhdx",
        "%LOCALAPPDATA%\\Docker\\wsl\\data\\ext4.vhdx",
        "%LOCALAPPDATA%\\Packages\\*\\LocalState\\ext4.vhdx",
    ];
    let mut out = Vec::new();
    for tpl in patterns {
        let Some(expanded) = expand_env_template(tpl, env_map) else {
            continue;
        };
        for path in expand_single_wildcard_path(&expanded) {
            if let Ok(meta) = std::fs::symlink_metadata(&path) {
                if meta.is_file() {
                    let distro_hint = path
                        .parent()
                        .and_then(|p| p.parent())
                        .and_then(|p| p.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("WSL2")
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>();
                    let p_quoted = ps_single_quote(&path.to_string_lossy());
                    let d_quoted = ps_single_quote(&distro_hint);
                    out.push(WslVhdxInfo {
                        distro_hint,
                        path,
                        size_bytes: meta.len(),
                        is_sparse: None,
                        recommended_commands: vec![
                            "wsl --shutdown".to_string(),
                            format!("wsl --manage {d_quoted} --set-sparse true"),
                            format!(
                                "Optimize-VHD -Path {p_quoted} -Mode Full  # (or diskpart compact vdisk)"
                            ),
                        ],
                    });
                }
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
    out
}

/// Multi-phase parallel duplicate file finder (Czkawka-inspired):
/// - Bounded at `MAX_DUPLICATE_FILES_SCAN` files and ignores symlinks.
/// - Reuses `jwalk` metadata without extra `symlink_metadata` syscalls.
/// - Skips redundant Phase 3 full hash for files `<= 4096` bytes already completely hashed in Phase 2!
pub fn find_duplicate_files(root: &Path, min_file_bytes: u64) -> Vec<DuplicateGroup> {
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut seen = 0usize;
    for entry in WalkDir::new(root)
        .follow_links(false)
        .max_depth(MAX_FALLBACK_TREE_DEPTH)
        .into_iter()
        .flatten()
    {
        if seen >= MAX_DUPLICATE_FILES_SCAN {
            break;
        }
        let ft = entry.file_type();
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        seen += 1;
        if let Ok(meta) = entry.metadata() {
            let len = meta.len();
            if len >= min_file_bytes {
                by_size.entry(len).or_default().push(entry.path());
            }
        }
    }

    let size_candidates: Vec<(u64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .collect();

    let partial_pairs: Vec<((u64, [u8; 32]), PathBuf)> = size_candidates
        .par_iter()
        .flat_map(|(sz, paths)| {
            paths
                .par_iter()
                .filter_map(move |p| partial_blake3(p, *sz).ok().map(|h| ((*sz, h), p.clone())))
        })
        .collect();

    let mut by_partial: HashMap<(u64, [u8; 32]), Vec<PathBuf>> = HashMap::new();
    for (key, path) in partial_pairs {
        by_partial.entry(key).or_default().push(path);
    }

    let mut groups: Vec<DuplicateGroup> = Vec::new();
    let mut need_full: Vec<(u64, Vec<PathBuf>)> = Vec::new();

    for ((sz, partial_hash), mut paths) in by_partial {
        if paths.len() < 2 {
            continue;
        }
        if sz <= 4096 {
            // Phase 2 already hashed the entire file!
            paths.sort();
            let wasted_bytes = sz.saturating_mul((paths.len() as u64).saturating_sub(1));
            groups.push(DuplicateGroup {
                hash_hex: blake3::Hash::from_bytes(partial_hash).to_hex().to_string(),
                file_size_bytes: sz,
                wasted_bytes,
                paths,
            });
        } else {
            need_full.push((sz, paths));
        }
    }

    let full_pairs: Vec<((u64, String), PathBuf)> = need_full
        .par_iter()
        .flat_map(|(sz, paths)| {
            paths
                .par_iter()
                .filter_map(move |p| full_blake3_hex(p).ok().map(|h| ((*sz, h), p.clone())))
        })
        .collect();

    let mut by_full: HashMap<(u64, String), Vec<PathBuf>> = HashMap::new();
    for (key, path) in full_pairs {
        by_full.entry(key).or_default().push(path);
    }

    for ((sz, hash_hex), mut paths) in by_full {
        if paths.len() < 2 {
            continue;
        }
        paths.sort();
        let wasted_bytes = sz.saturating_mul((paths.len() as u64).saturating_sub(1));
        groups.push(DuplicateGroup {
            hash_hex,
            file_size_bytes: sz,
            wasted_bytes,
            paths,
        });
    }

    groups.sort_by_key(|a| std::cmp::Reverse(a.wasted_bytes));
    groups
}

fn open_regular_non_symlink(path: &Path) -> std::io::Result<File> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Refusing to hash symlink or non-regular file",
        ));
    }
    File::open(path)
}

fn partial_blake3(path: &Path, size: u64) -> std::io::Result<[u8; 32]> {
    let mut f = open_regular_non_symlink(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 4096];
    let n = f.read(&mut buf)?;
    hasher.update(&buf[..n]);
    if size > 8192 {
        f.seek(SeekFrom::End(-4096))?;
        let m = f.read(&mut buf)?;
        hasher.update(&buf[..m]);
    }
    Ok(*hasher.finalize().as_bytes())
}

fn full_blake3_hex(path: &Path) -> std::io::Result<String> {
    let mut f = open_regular_non_symlink(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Iterative depth-capped directory treemap builder (zero stack overflow on deep trees;
/// strictly ignores symlinks/reparse points).
pub fn scan_directory_treemap_fallback(
    root: &Path,
    max_depth: usize,
    max_children: usize,
) -> DiskTreemapNode {
    enum Frame {
        Enter {
            path: PathBuf,
            depth: usize,
        },
        Exit {
            name: String,
            path: PathBuf,
            depth: usize,
            child_count: usize,
        },
    }

    let mut stack = vec![Frame::Enter {
        path: root.to_path_buf(),
        depth: 0,
    }];
    let mut results: Vec<DiskTreemapNode> = Vec::with_capacity(256);

    while let Some(frame) = stack.pop() {
        match frame {
            Frame::Enter { path, depth } => {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());

                if depth > MAX_FALLBACK_TREE_DEPTH {
                    results.push(DiskTreemapNode {
                        name,
                        path,
                        size_bytes: 0,
                        allocated_bytes: 0,
                        file_count: 0,
                        is_dir: true,
                        children: Vec::new(),
                    });
                    continue;
                }

                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    results.push(DiskTreemapNode {
                        name,
                        path,
                        size_bytes: 0,
                        allocated_bytes: 0,
                        file_count: 0,
                        is_dir: false,
                        children: Vec::new(),
                    });
                    continue;
                };

                if meta.file_type().is_symlink() {
                    results.push(DiskTreemapNode {
                        name,
                        path,
                        size_bytes: 0,
                        allocated_bytes: 0,
                        file_count: 0,
                        is_dir: false,
                        children: Vec::new(),
                    });
                    continue;
                }

                if meta.is_file() {
                    let len = meta.len();
                    results.push(DiskTreemapNode {
                        name,
                        path,
                        size_bytes: len,
                        allocated_bytes: len,
                        file_count: 1,
                        is_dir: false,
                        children: Vec::new(),
                    });
                    continue;
                }

                let entries: Vec<PathBuf> = std::fs::read_dir(&path)
                    .map(|rd| rd.flatten().map(|e| e.path()).collect())
                    .unwrap_or_default();

                stack.push(Frame::Exit {
                    name,
                    path,
                    depth,
                    child_count: entries.len(),
                });
                for child_path in entries.into_iter().rev() {
                    stack.push(Frame::Enter {
                        path: child_path,
                        depth: depth + 1,
                    });
                }
            }
            Frame::Exit {
                name,
                path,
                depth,
                child_count,
            } => {
                let start = results.len().saturating_sub(child_count);
                let drained: Vec<DiskTreemapNode> = results.drain(start..).collect();
                let mut total_size = 0u64;
                let mut total_alloc = 0u64;
                let mut total_files = 0u64;
                let mut kept = Vec::new();
                for node in drained {
                    total_size = total_size.saturating_add(node.size_bytes);
                    total_alloc = total_alloc.saturating_add(node.allocated_bytes);
                    total_files = total_files.saturating_add(node.file_count);
                    if depth < max_depth {
                        kept.push(node);
                    }
                }
                kept.sort_by_key(|a| std::cmp::Reverse(a.size_bytes));
                kept.truncate(max_children);

                results.push(DiskTreemapNode {
                    name,
                    path,
                    size_bytes: total_size,
                    allocated_bytes: total_alloc,
                    file_count: total_files,
                    is_dir: true,
                    children: kept,
                });
            }
        }
    }

    results.pop().unwrap_or_else(|| DiskTreemapNode {
        name: root.to_string_lossy().into_owned(),
        path: root.to_path_buf(),
        size_bytes: 0,
        allocated_bytes: 0,
        file_count: 0,
        is_dir: true,
        children: Vec::new(),
    })
}

/// Safe SQLite lossless `VACUUM`: checks symlink/reparse on target and ancestors,
/// active Restart Manager file locks, and refuses any existing or symlinked `-wal`/`-shm`/`-journal` sidecars.
pub fn vacuum_sqlite_safely(path: &Path, hal: &dyn SystemHal) -> anyhow::Result<u64> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        anyhow::bail!(
            "SQLite target is a symlink or not a regular file: {}",
            path.display()
        );
    }
    if hal.is_reparse_or_symlink(path)? {
        anyhow::bail!(
            "Refusing to VACUUM symlink/reparse point: {}",
            path.display()
        );
    }
    let locks = hal.find_file_locks(path)?;
    if !locks.is_empty() {
        let holders: Vec<String> = locks
            .iter()
            .map(|l| format!("{} (PID {})", l.process_name, l.pid))
            .collect();
        anyhow::bail!("SQLite file is currently locked by: {}", holders.join(", "));
    }
    let base_str = path.to_string_lossy();
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = PathBuf::from(format!("{base_str}{suffix}"));
        if std::fs::symlink_metadata(&sidecar).is_ok()
            || hal.is_reparse_or_symlink(&sidecar).unwrap_or(true)
        {
            anyhow::bail!(
                "Active or unsafe SQLite sidecar detected ({}); skipping VACUUM.",
                sidecar.display()
            );
        }
    }

    let before = meta.len();
    let conn = rusqlite::Connection::open(path)?;
    conn.busy_timeout(Duration::from_millis(500))?;
    conn.execute_batch("VACUUM;")?;
    drop(conn);
    let after = std::fs::symlink_metadata(path)?.len();
    Ok(before.saturating_sub(after))
}

/// Builds a read-only `ExecutionPlan` from selected cleanup candidates.
/// - Refuses `CleanupCategory::WslDocker` and `*.vhdx`/`*.vhd` unconditionally.
/// - Expands selective `matched_files` into individual file-level actions so parent dirs are NEVER deleted!
pub fn build_cleanup_plan(
    selected: &[CleanupCandidate],
    dry_run: bool,
    automated: bool,
    explicit_permanent_override: bool,
) -> ExecutionPlan {
    let now = Utc::now();
    let mut actions = Vec::new();

    for c in selected {
        if c.category == CleanupCategory::WslDocker {
            continue;
        }
        if c.category == CleanupCategory::SqliteVacuum {
            actions.push(PlanAction::VacuumSqlite {
                rule_id: c.rule_id.clone(),
                path: c.path.clone(),
                estimated_bytes: c.estimated_bytes,
            });
            continue;
        }

        if !c.matched_files.is_empty() {
            let per_file_est = c.estimated_bytes / (c.matched_files.len() as u64).max(1);
            for file_path in &c.matched_files {
                if c.use_recycle_bin && !explicit_permanent_override {
                    actions.push(PlanAction::RecycleFile {
                        rule_id: c.rule_id.clone(),
                        path: file_path.clone(),
                        estimated_bytes: per_file_est,
                        risk: c.risk,
                    });
                } else {
                    actions.push(PlanAction::PermanentDeleteFile {
                        rule_id: c.rule_id.clone(),
                        path: file_path.clone(),
                        estimated_bytes: per_file_est,
                        risk: c.risk,
                        explicit_user_override: explicit_permanent_override,
                    });
                }
            }
        } else if c.use_recycle_bin && !explicit_permanent_override {
            actions.push(PlanAction::RecycleFile {
                rule_id: c.rule_id.clone(),
                path: c.path.clone(),
                estimated_bytes: c.estimated_bytes,
                risk: c.risk,
            });
        } else {
            actions.push(PlanAction::PermanentDeleteFile {
                rule_id: c.rule_id.clone(),
                path: c.path.clone(),
                estimated_bytes: c.estimated_bytes,
                risk: c.risk,
                explicit_user_override: explicit_permanent_override,
            });
        }
    }

    ExecutionPlan {
        plan_id: format!("clean-{}", now.timestamp_millis()),
        created_at: now,
        dry_run,
        automated,
        actions,
    }
}

/// Executes a compile-time `ValidatedPlan`, recording every action atomically to `operations.jsonl`.
pub fn execute_validated_plan(
    validated: &ValidatedPlan,
    hal: &dyn SystemHal,
    audit: &AuditJournal,
) -> ExecutionReport {
    execute_validated_plan_with_tracker(validated, hal, audit, None, None)
}

/// Executes a compile-time `ValidatedPlan`, optionally synchronizing `SetEcoQoS` /
/// `SuspendProcess` / `ResumeProcess` actions with `EcoQoSTracker` so zero untracked
/// throttles or stacked suspensions can ever escape exit restoration.
pub fn execute_validated_plan_with_tracker(
    validated: &ValidatedPlan,
    hal: &dyn SystemHal,
    audit: &AuditJournal,
    eco_tracker: Option<&std::sync::Mutex<crate::governor::EcoQoSTracker>>,
    foreground_pid: Option<u32>,
) -> ExecutionReport {
    let now = Utc::now();
    let plan = validated.plan();
    let mut results = Vec::new();
    let mut total_reclaimed = 0u64;
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let blocked = validated.rejected_actions().len();

    if !plan.dry_run {
        for (summary, violation) in validated.rejected_actions() {
            let _ = audit.append(&AuditRecord {
                timestamp: now,
                plan_id: plan.plan_id.clone(),
                action: "safety_blocked".to_string(),
                rule_id: None,
                target: summary.clone(),
                dry_run: false,
                success: false,
                bytes_reclaimed: 0,
                restore_hint: None,
                error: Some(violation.to_string()),
            });
        }
    }

    for action in validated.approved_actions() {
        let (action_name, rule_id, target, outcome, bytes, restore_hint) = match action {
            PlanAction::RecycleFile {
                rule_id,
                path,
                estimated_bytes,
                ..
            } => {
                let target_str = path.to_string_lossy().into_owned();
                if plan.dry_run {
                    (
                        "recycle_file",
                        Some(rule_id.clone()),
                        target_str,
                        Ok(()),
                        *estimated_bytes,
                        Some("Dry-run: would move to Windows Recycle Bin".to_string()),
                    )
                } else {
                    let res = hal
                        .move_to_recycle_bin(path)
                        .map_err(|err| enrich_lock_error(path, err, hal));
                    let reclaimed = if res.is_ok() { *estimated_bytes } else { 0 };
                    (
                        "recycle_file",
                        Some(rule_id.clone()),
                        target_str,
                        res,
                        reclaimed,
                        Some("Recoverable from Windows Recycle Bin".to_string()),
                    )
                }
            }
            PlanAction::PermanentDeleteFile {
                rule_id,
                path,
                estimated_bytes,
                ..
            } => {
                let target_str = path.to_string_lossy().into_owned();
                if plan.dry_run {
                    (
                        "permanent_delete",
                        Some(rule_id.clone()),
                        target_str,
                        Ok(()),
                        *estimated_bytes,
                        None,
                    )
                } else {
                    let res = hal
                        .permanent_delete(path)
                        .map_err(|err| enrich_lock_error(path, err, hal));
                    let reclaimed = if res.is_ok() { *estimated_bytes } else { 0 };
                    (
                        "permanent_delete",
                        Some(rule_id.clone()),
                        target_str,
                        res,
                        reclaimed,
                        None,
                    )
                }
            }
            PlanAction::VacuumSqlite {
                rule_id,
                path,
                estimated_bytes,
            } => {
                let target_str = path.to_string_lossy().into_owned();
                if plan.dry_run {
                    (
                        "vacuum_sqlite",
                        Some(rule_id.clone()),
                        target_str,
                        Ok(()),
                        *estimated_bytes,
                        Some("Lossless SQLite VACUUM".to_string()),
                    )
                } else {
                    match vacuum_sqlite_safely(path, hal) {
                        Ok(saved) => (
                            "vacuum_sqlite",
                            Some(rule_id.clone()),
                            target_str,
                            Ok(()),
                            saved,
                            Some("Lossless SQLite VACUUM completed".to_string()),
                        ),
                        Err(e) => (
                            "vacuum_sqlite",
                            Some(rule_id.clone()),
                            target_str,
                            Err(e),
                            0,
                            None,
                        ),
                    }
                }
            }
            PlanAction::TrimProcessWorkingSet {
                identity,
                process_name,
            } => {
                let target_str = format!("{process_name} (PID {})", identity.pid);
                if plan.dry_run {
                    ("trim_working_set", None, target_str, Ok(()), 0, None)
                } else {
                    match hal.trim_process_working_set(identity) {
                        Ok(freed) => ("trim_working_set", None, target_str, Ok(()), freed, None),
                        Err(e) => ("trim_working_set", None, target_str, Err(e), 0, None),
                    }
                }
            }
            PlanAction::PurgeSystemMemory { areas, mode } => {
                let target_str = format!("system_memory ({mode:?})");
                if plan.dry_run {
                    ("purge_system_memory", None, target_str, Ok(()), 0, None)
                } else {
                    (
                        "purge_system_memory",
                        None,
                        target_str,
                        hal.purge_system_memory(*areas),
                        0,
                        None,
                    )
                }
            }
            PlanAction::SetEcoQoS {
                identity,
                process_name,
                action,
            } => {
                let target_str = format!("{process_name} (PID {}) {action:?}", identity.pid);
                if plan.dry_run {
                    ("set_eco_qos", None, target_str, Ok(()), 0, None)
                } else {
                    let res = match action {
                        crate::types::EcoQoSAction::Throttle => {
                            if Some(identity.pid) == foreground_pid {
                                Err(anyhow::anyhow!(
                                    "Refusing to throttle active foreground process {} (PID {})",
                                    process_name,
                                    identity.pid
                                ))
                            } else {
                                hal.set_process_eco_qos(identity, *action).map(|orig| {
                                    if let Some(mtx) = eco_tracker {
                                        if let Ok(mut trk) = mtx.lock() {
                                            trk.record_external_throttle(
                                                identity.clone(),
                                                process_name.clone(),
                                                orig,
                                                now,
                                            );
                                        }
                                    }
                                })
                            }
                        }
                        crate::types::EcoQoSAction::Restore(_) => {
                            if let Some(mtx) = eco_tracker {
                                let recorded = mtx
                                    .lock()
                                    .ok()
                                    .and_then(|trk| trk.get_managed_original(identity));
                                match recorded {
                                    Some(orig) => hal
                                        .set_process_eco_qos(
                                            identity,
                                            crate::types::EcoQoSAction::Restore(orig),
                                        )
                                        .map(|_| {
                                            if let Ok(mut trk) = mtx.lock() {
                                                trk.remove_managed(identity.pid);
                                            }
                                        }),
                                    None => Err(anyhow::anyhow!(
                                        "Refusing EcoQoS Restore for untracked process {} (PID {})",
                                        process_name,
                                        identity.pid
                                    )),
                                }
                            } else {
                                hal.set_process_eco_qos(identity, *action).map(|_| ())
                            }
                        }
                    };
                    (
                        "set_eco_qos",
                        None,
                        target_str,
                        res,
                        0,
                        Some("Reversible via Restore All EcoQoS".to_string()),
                    )
                }
            }
            PlanAction::SuspendProcess {
                identity,
                process_name,
                trim_after_suspend,
            } => {
                let target_str = format!("{process_name} (PID {})", identity.pid);
                if plan.dry_run {
                    ("suspend_process", None, target_str, Ok(()), 0, None)
                } else if Some(identity.pid) == foreground_pid {
                    (
                        "suspend_process",
                        None,
                        target_str,
                        Err(anyhow::anyhow!(
                            "Refusing to suspend active foreground process {} (PID {})",
                            process_name,
                            identity.pid
                        )),
                        0,
                        None,
                    )
                } else {
                    let already_suspended = eco_tracker
                        .and_then(|m| m.lock().ok().map(|t| t.is_suspended_identity(identity)))
                        .unwrap_or(false);
                    if already_suspended {
                        (
                            "suspend_process",
                            None,
                            target_str,
                            Ok(()),
                            0,
                            Some("Already frozen (idempotent no-op)".to_string()),
                        )
                    } else {
                        let res = hal.suspend_process(identity);
                        let freed = if res.is_ok() {
                            if let Some(mtx) = eco_tracker {
                                if let Ok(mut trk) = mtx.lock() {
                                    trk.record_external_suspend(
                                        identity.clone(),
                                        process_name.clone(),
                                    );
                                }
                            }
                            if *trim_after_suspend {
                                hal.trim_process_working_set(identity).unwrap_or(0)
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        (
                            "suspend_process",
                            None,
                            target_str,
                            res,
                            freed,
                            Some("Thaw anytime via UueiPulse ResumeProcess".to_string()),
                        )
                    }
                }
            }
            PlanAction::ResumeProcess {
                identity,
                process_name,
            } => {
                let target_str = format!("{process_name} (PID {})", identity.pid);
                if plan.dry_run {
                    ("resume_process", None, target_str, Ok(()), 0, None)
                } else {
                    let allowed = eco_tracker
                        .map(|m| {
                            m.lock()
                                .ok()
                                .map(|t| t.is_suspended_identity(identity))
                                .unwrap_or(false)
                        })
                        .unwrap_or(true);
                    let res = if !allowed {
                        Err(anyhow::anyhow!(
                            "Refusing ResumeProcess for untracked process {} (PID {})",
                            process_name,
                            identity.pid
                        ))
                    } else {
                        let r = hal.resume_process(identity);
                        if r.is_ok() {
                            if let Some(mtx) = eco_tracker {
                                if let Ok(mut trk) = mtx.lock() {
                                    trk.remove_suspended(identity.pid);
                                }
                            }
                        }
                        r
                    };
                    ("resume_process", None, target_str, res, 0, None)
                }
            }
            PlanAction::TerminateShadowProcess {
                identity,
                process_name,
                signature_id,
                graceful_first,
                grace_wait_ms,
            } => {
                let target_str =
                    format!("{process_name} (PID {}, sig={signature_id})", identity.pid);
                if plan.dry_run {
                    (
                        "terminate_shadow_process",
                        Some(signature_id.clone()),
                        target_str,
                        Ok(()),
                        0,
                        None,
                    )
                } else {
                    let res = hal.terminate_process(identity, *graceful_first, *grace_wait_ms);
                    (
                        "terminate_shadow_process",
                        Some(signature_id.clone()),
                        target_str,
                        res,
                        0,
                        None,
                    )
                }
            }
            PlanAction::RunStorageSenseHandler {
                handler_id,
                display_name,
                estimated_bytes,
            } => {
                let target_str = format!("{display_name} ({handler_id})");
                if plan.dry_run {
                    (
                        "storage_sense",
                        Some(handler_id.clone()),
                        target_str,
                        Ok(()),
                        *estimated_bytes,
                        None,
                    )
                } else {
                    match hal.run_storage_sense_handler(handler_id) {
                        Ok(freed) => (
                            "storage_sense",
                            Some(handler_id.clone()),
                            target_str,
                            Ok(()),
                            freed,
                            None,
                        ),
                        Err(e) => (
                            "storage_sense",
                            Some(handler_id.clone()),
                            target_str,
                            Err(e),
                            0,
                            None,
                        ),
                    }
                }
            }
        };

        let (ok, err_str) = match outcome {
            Ok(()) => {
                succeeded += 1;
                total_reclaimed = total_reclaimed.saturating_add(bytes);
                (true, None)
            }
            Err(e) => {
                failed += 1;
                (false, Some(e.to_string()))
            }
        };

        if !plan.dry_run {
            let _ = audit.append(&AuditRecord {
                timestamp: Utc::now(),
                plan_id: plan.plan_id.clone(),
                action: action_name.to_string(),
                rule_id,
                target: target.clone(),
                dry_run: false,
                success: ok,
                bytes_reclaimed: bytes,
                restore_hint: restore_hint.clone(),
                error: err_str.clone(),
            });
        }

        results.push(ActionExecutionResult {
            action_summary: action_name.to_string(),
            target,
            success: ok,
            bytes_reclaimed: bytes,
            error: err_str,
            restore_hint,
        });
    }

    ExecutionReport {
        plan_id: plan.plan_id.clone(),
        dry_run: plan.dry_run,
        executed_at: now,
        total_bytes_reclaimed: total_reclaimed,
        succeeded,
        failed,
        blocked,
        results,
    }
}

fn enrich_lock_error(path: &Path, err: anyhow::Error, hal: &dyn SystemHal) -> anyhow::Error {
    if let Ok(locks) = hal.find_file_locks(path) {
        if !locks.is_empty() {
            let names: Vec<String> = locks
                .iter()
                .map(|l| format!("{} (PID {})", l.process_name, l.pid))
                .collect();
            return anyhow::anyhow!("{err} — locked by: {}", names.join(", "));
        }
    }
    err
}

fn expand_single_wildcard_path(path: &Path) -> Vec<PathBuf> {
    let s = path.to_string_lossy();
    if !s.contains('*') {
        return vec![path.to_path_buf()];
    }
    let parts: Vec<&str> = s.split(['\\', '/']).collect();
    let mut frontier = vec![PathBuf::new()];
    for part in parts {
        if part.is_empty() {
            if frontier.len() == 1 && frontier[0].as_os_str().is_empty() {
                frontier[0].push("/");
            }
            continue;
        }
        if !part.contains('*') {
            for p in &mut frontier {
                if part.ends_with(':') && p.as_os_str().is_empty() {
                    p.push(format!("{part}\\"));
                } else {
                    p.push(part);
                }
            }
        } else {
            let mut next = Vec::new();
            for base in &frontier {
                if let Ok(rd) = std::fs::read_dir(base) {
                    for entry in rd.flatten() {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if glob_match_ci(part, &name) {
                            next.push(entry.path());
                        }
                    }
                }
            }
            frontier = next;
        }
    }
    frontier
}

fn expand_winapp2_excludes(
    excludes: &[Winapp2ExcludeKey],
    env_map: &HashMap<String, String>,
) -> Vec<String> {
    let mut globs = Vec::new();
    for ek in excludes {
        let Some(base) = expand_env_template(&ek.path_template, env_map) else {
            continue;
        };
        let base_str = base.to_string_lossy().replace('\\', "/");
        let base_trim = base_str.trim_end_matches('/');
        if let Some(ref pat) = ek.pattern {
            let eff_pat = if pat == "*.*" { "*" } else { pat.as_str() };
            globs.push(format!("{base_trim}/{eff_pat}"));
        } else {
            globs.push(format!("{base_trim}/*"));
            globs.push(base_trim.to_string());
        }
    }
    globs
}

#[allow(clippy::too_many_arguments)]
fn collect_path_files_safely(
    path: &Path,
    exclude_globs: &[String],
    min_idle_days: u64,
    now: SystemTime,
    validator: &SafetyValidator,
    whitelist: &WhitelistState,
    hal: &dyn SystemHal,
) -> (u64, u64, Vec<PathBuf>, bool) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (0, 0, Vec::new(), false);
    };
    if meta.file_type().is_symlink() {
        return (0, 0, Vec::new(), true);
    }
    if meta.is_file() {
        let p_str = path.to_string_lossy();
        if exclude_globs.iter().any(|g| glob_match_ci(g, &p_str)) {
            return (0, 0, Vec::new(), true);
        }
        let idle = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .map(|d| d.as_secs() / 86400)
            .unwrap_or(0);
        if idle < min_idle_days {
            return (0, 0, Vec::new(), true);
        }
        return (meta.len(), idle, vec![path.to_path_buf()], false);
    }

    let mut total = 0u64;
    let mut min_matched_idle = u64::MAX;
    let mut files = Vec::new();
    let mut skipped_any = false;
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if entry.path() == path {
            continue;
        }
        let ft = entry.file_type();
        if ft.is_symlink() {
            skipped_any = true;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let p = entry.path();
        let p_str = p.to_string_lossy();
        if exclude_globs.iter().any(|g| glob_match_ci(g, &p_str)) {
            skipped_any = true;
            continue;
        }
        if validator.validate_cleanup_path(&p, whitelist, hal).is_err() {
            skipped_any = true;
            continue;
        }
        if let Ok(m) = entry.metadata() {
            let file_idle = m
                .modified()
                .ok()
                .and_then(|mt| now.duration_since(mt).ok())
                .map(|d| d.as_secs() / 86400)
                .unwrap_or(0);
            if file_idle < min_idle_days {
                skipped_any = true;
                continue;
            }
            total = total.saturating_add(m.len());
            min_matched_idle = min_matched_idle.min(file_idle);
            files.push(p);
        } else {
            skipped_any = true;
        }
    }
    let idle = if min_matched_idle == u64::MAX {
        0
    } else {
        min_matched_idle
    };
    (total, idle, files, skipped_any)
}

#[allow(clippy::too_many_arguments)]
fn collect_winapp2_matches(
    base_dir: &Path,
    patterns: &[String],
    recurse: bool,
    exclude_globs: &[String],
    now: SystemTime,
    validator: &SafetyValidator,
    whitelist: &WhitelistState,
    hal: &dyn SystemHal,
) -> (u64, u64, Vec<PathBuf>, bool) {
    let max_depth = if recurse { MAX_FALLBACK_TREE_DEPTH } else { 1 };
    let mut total = 0u64;
    let mut latest = SystemTime::UNIX_EPOCH;
    let mut matched = Vec::new();
    let mut skipped_any = false;
    for entry in WalkDir::new(base_dir)
        .follow_links(false)
        .max_depth(max_depth)
        .into_iter()
        .flatten()
    {
        if entry.path() == base_dir {
            continue;
        }
        let ft = entry.file_type();
        if ft.is_symlink() {
            skipped_any = true;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        let matches = patterns
            .iter()
            .any(|pat| pat == "*.*" || pat == "*" || glob_match_ci(pat, &name));
        if !matches {
            skipped_any = true;
            continue;
        }
        let p = entry.path();
        let p_str = p.to_string_lossy();
        if exclude_globs.iter().any(|g| glob_match_ci(g, &p_str)) {
            skipped_any = true;
            continue;
        }
        if validator.validate_cleanup_path(&p, whitelist, hal).is_err() {
            skipped_any = true;
            continue;
        }
        if let Ok(m) = entry.metadata() {
            total = total.saturating_add(m.len());
            if let Ok(mt) = m.modified() {
                if mt > latest {
                    latest = mt;
                }
            }
            matched.push(p);
        }
    }
    let idle = if latest == SystemTime::UNIX_EPOCH {
        0
    } else {
        now.duration_since(latest)
            .unwrap_or(Duration::ZERO)
            .as_secs()
            / 86400
    };
    (total, idle, matched, skipped_any)
}
