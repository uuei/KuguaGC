use crate::config::GovernorPolicyConfig;
use crate::rules::ShadowSignature;
use crate::safety::SafetyValidator;
use crate::types::{format_bytes, ProcessEvent, ProcessInfo, RiskLevel, ShadowProcessFinding};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, VecDeque};

const MAX_EXITED_HISTORY: usize = 4096;

#[derive(Debug, Clone)]
pub struct TrackedProcessNode {
    pub pid: u32,
    pub ppid: u32,
    pub creation_time_100ns: u64,
    pub name: String,
    pub image_path: String,
    pub cmdline: String,
    pub started_at: DateTime<Utc>,
    pub exited_at: Option<DateTime<Utc>>,
    pub last_active_at: DateTime<Utc>,
    pub last_io_bytes: u64,
}

/// Real-time process lineage graph fed by zero-polling ETW events and snapshot reconciliation.
/// Keeps a bounded ring of exited parent records so orphaned AI/MCP children retain full provenance
/// even after the parent exits and Windows recycles its PID.
#[derive(Debug, Default)]
pub struct ProcessLineageGraph {
    live: HashMap<u32, TrackedProcessNode>,
    exited: HashMap<(u32, u64), TrackedProcessNode>,
    exited_by_pid_latest: HashMap<u32, u64>,
    exited_order: VecDeque<(u32, u64)>,
}

impl ProcessLineageGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ingest_event(&mut self, event: ProcessEvent) {
        match event {
            ProcessEvent::Started {
                pid,
                ppid,
                creation_time_100ns,
                name,
                image_path,
                cmdline,
                timestamp,
            } => {
                if let Some(mut old) = self.live.remove(&pid) {
                    if old.creation_time_100ns != creation_time_100ns {
                        old.exited_at = Some(timestamp);
                        self.push_exited(old);
                    }
                }
                self.live.insert(
                    pid,
                    TrackedProcessNode {
                        pid,
                        ppid,
                        creation_time_100ns,
                        name,
                        image_path,
                        cmdline,
                        started_at: timestamp,
                        exited_at: None,
                        last_active_at: timestamp,
                        last_io_bytes: 0,
                    },
                );
            }
            ProcessEvent::Exited {
                pid,
                creation_time_100ns,
                timestamp,
            } => {
                if let Some(mut node) = self.live.remove(&pid) {
                    if creation_time_100ns == 0 || node.creation_time_100ns == creation_time_100ns {
                        node.exited_at = Some(timestamp);
                        self.push_exited(node);
                    } else {
                        // Different incarnation already replaced it; keep the live one.
                        self.live.insert(pid, node);
                    }
                }
            }
        }
    }

    /// Reconciles live process snapshot (useful on startup before ETW captures older processes,
    /// or in portable/non-elevated mode).
    pub fn reconcile_snapshot(&mut self, procs: &[ProcessInfo], now: DateTime<Utc>) {
        let mut seen = HashMap::with_capacity(procs.len());
        for p in procs {
            seen.insert(p.pid, p.creation_time_100ns);
            let total_io = p.io_read_bytes.saturating_add(p.io_write_bytes);
            if let Some(existing) = self.live.get_mut(&p.pid) {
                if existing.creation_time_100ns == p.creation_time_100ns {
                    if total_io > existing.last_io_bytes || p.has_visible_window {
                        existing.last_active_at = now;
                        existing.last_io_bytes = total_io;
                    }
                    if existing.cmdline.is_empty() && !p.cmdline.is_empty() {
                        existing.cmdline = p.cmdline.clone();
                    }
                    continue;
                }
                let mut old = existing.clone();
                old.exited_at = Some(now);
                self.push_exited(old);
            }
            self.live.insert(
                p.pid,
                TrackedProcessNode {
                    pid: p.pid,
                    ppid: p.ppid,
                    creation_time_100ns: p.creation_time_100ns,
                    name: p.name.clone(),
                    image_path: p.image_path.clone(),
                    cmdline: p.cmdline.clone(),
                    started_at: now,
                    exited_at: None,
                    last_active_at: now,
                    last_io_bytes: total_io,
                },
            );
        }

        let gone: Vec<u32> = self
            .live
            .keys()
            .copied()
            .filter(|pid| !seen.contains_key(pid))
            .collect();
        for pid in gone {
            if let Some(mut node) = self.live.remove(&pid) {
                node.exited_at = Some(now);
                self.push_exited(node);
            }
        }
    }

    fn push_exited(&mut self, node: TrackedProcessNode) {
        let key = (node.pid, node.creation_time_100ns);
        if self.exited.contains_key(&key) {
            return;
        }
        if self.exited_order.len() >= MAX_EXITED_HISTORY {
            if let Some(oldest) = self.exited_order.pop_front() {
                self.exited.remove(&oldest);
                if self.exited_by_pid_latest.get(&oldest.0) == Some(&oldest.1) {
                    self.exited_by_pid_latest.remove(&oldest.0);
                }
            }
        }
        self.exited_by_pid_latest
            .insert(node.pid, node.creation_time_100ns);
        self.exited_order.push_back(key);
        self.exited.insert(key, node);
    }

    /// Resolves whether a process's parent is alive or exited (including PID reuse detection
    /// when a new parent process started *after* this child was spawned).
    pub fn parent_status(&self, proc_info: &ProcessInfo) -> ParentStatus {
        let ppid = proc_info.ppid;
        if ppid == 0 {
            return ParentStatus::Unknown;
        }

        if let Some(parent_live) = self.live.get(&ppid) {
            // If the live process holding `ppid` was created AFTER this child, Windows recycled the PID!
            if proc_info.creation_time_100ns > 0
                && parent_live.creation_time_100ns > proc_info.creation_time_100ns
            {
                if let Some(exited_parent) =
                    self.find_exited_parent_before(ppid, proc_info.creation_time_100ns)
                {
                    return ParentStatus::Exited {
                        name: exited_parent.name.clone(),
                        exited_at: exited_parent.exited_at,
                    };
                }
                return ParentStatus::DeadUnknown;
            }
            return ParentStatus::Alive {
                name: parent_live.name.clone(),
            };
        }

        if let Some(exited_parent) =
            self.find_exited_parent_before(ppid, proc_info.creation_time_100ns)
        {
            return ParentStatus::Exited {
                name: exited_parent.name.clone(),
                exited_at: exited_parent.exited_at,
            };
        }

        ParentStatus::DeadUnknown
    }

    fn find_exited_parent_before(
        &self,
        ppid: u32,
        child_creation_100ns: u64,
    ) -> Option<&TrackedProcessNode> {
        if let Some(&ct) = self.exited_by_pid_latest.get(&ppid) {
            if let Some(node) = self.exited.get(&(ppid, ct)) {
                if child_creation_100ns == 0 || node.creation_time_100ns <= child_creation_100ns {
                    return Some(node);
                }
            }
        }
        self.exited
            .values()
            .filter(|n| {
                n.pid == ppid
                    && (child_creation_100ns == 0 || n.creation_time_100ns <= child_creation_100ns)
            })
            .max_by_key(|n| n.creation_time_100ns)
    }

    pub fn idle_seconds(&self, pid: u32, now: DateTime<Utc>) -> u64 {
        self.live
            .get(&pid)
            .map(|n| {
                now.signed_duration_since(n.last_active_at)
                    .num_seconds()
                    .max(0) as u64
            })
            .unwrap_or(0)
    }

    pub fn live_len(&self) -> usize {
        self.live.len()
    }

    pub fn exited_len(&self) -> usize {
        self.exited.len()
    }

    /// Formats a human-readable parent lineage description for the Process Manager drawer.
    pub fn parent_display_name(
        &self,
        proc_info: &ProcessInfo,
        now: DateTime<Utc>,
    ) -> Option<String> {
        match self.parent_status(proc_info) {
            ParentStatus::Alive { name } => Some(format!("{name} (alive)")),
            ParentStatus::Exited { name, exited_at } => {
                let ago = exited_at
                    .map(|t| {
                        let secs = now.signed_duration_since(t).num_seconds().max(0) as u64;
                        format!("exited {} ago", format_duration_en(secs))
                    })
                    .unwrap_or_else(|| "exited".to_string());
                Some(format!("{name} ({ago})"))
            }
            ParentStatus::DeadUnknown => Some(format!("PID {} (exited / orphan)", proc_info.ppid)),
            ParentStatus::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParentStatus {
    Alive {
        name: String,
    },
    Exited {
        name: String,
        exited_at: Option<DateTime<Utc>>,
    },
    DeadUnknown,
    Unknown,
}

/// 4-Dimensional AI Shadow / Orphan Process Scorer:
/// 1. Parent dead / orphaned provenance (0–35 pts)
/// 2. AI / MCP / Headless Browser / Local LLM cmdline & host signature (0–35 pts)
/// 3. Headless (no visible window) + sustained idle or CPU spin loop (0–15 pts)
/// 4. Heavy RAM (> 150 MiB) or GPU VRAM (> 256 MiB) footprint (0–15 pts)
pub fn scan_shadow_processes(
    procs: &[ProcessInfo],
    graph: &ProcessLineageGraph,
    signatures: &[ShadowSignature],
    policy: &GovernorPolicyConfig,
    validator: &SafetyValidator,
    excluded_processes: &std::collections::HashSet<String>,
    now: DateTime<Utc>,
) -> Vec<ShadowProcessFinding> {
    let mut findings = Vec::new();

    for p in procs {
        let lower_name = p.name.trim().to_ascii_lowercase();
        if p.pid == 0
            || p.pid == 4
            || validator.is_protected_process_name(&lower_name)
            || excluded_processes.contains(&lower_name)
        {
            continue;
        }

        let cmd_lower = p.cmdline.to_ascii_lowercase();
        let parent_status = graph.parent_status(p);

        // Match best signature
        let mut best_sig: Option<(&ShadowSignature, u8)> = None;
        for sig in signatures {
            let name_match = sig
                .process_names
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&lower_name));
            let kw_match = sig
                .cmdline_keywords
                .iter()
                .any(|kw| cmd_lower.contains(&kw.to_ascii_lowercase()));

            if !name_match && !kw_match {
                continue;
            }
            let mut sig_score: u8 = 0;
            if kw_match {
                sig_score = sig_score.saturating_add(sig.weight.min(35));
            } else if name_match {
                sig_score = sig_score.saturating_add(10);
            }

            // Bonus if exited/alive parent is a known AI host
            let parent_name = match &parent_status {
                ParentStatus::Exited { name, .. } | ParentStatus::Alive { name } => {
                    Some(name.as_str())
                }
                _ => None,
            };
            if let Some(pn) = parent_name {
                if sig
                    .parent_ai_hosts
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case(pn))
                {
                    sig_score = sig_score.saturating_add(10).min(35);
                }
            }

            if best_sig.map(|(_, s)| sig_score > s).unwrap_or(true) {
                best_sig = Some((sig, sig_score));
            }
        }

        let Some((sig, dim2_sig_score)) = best_sig else {
            continue;
        };

        // Dimension 1: Parent exited / orphan status (0–35)
        let (dim1_orphan_score, orphan_parent_name, parent_exited_secs_ago) = match &parent_status {
            ParentStatus::Exited { name, exited_at } => {
                let secs = exited_at
                    .map(|t| now.signed_duration_since(t).num_seconds().max(0) as u64)
                    .unwrap_or(0);
                (35u8, Some(name.clone()), Some(secs))
            }
            ParentStatus::DeadUnknown => (30u8, None, None),
            ParentStatus::Alive { .. } | ParentStatus::Unknown => (0u8, None, None),
        };

        // Dimension 3: Headless + Idle or CPU spin anomaly (0–15)
        let idle_secs = graph.idle_seconds(p.pid, now);
        let mut dim3_behavior_score: u8 = 0;
        if !p.has_visible_window {
            dim3_behavior_score += 5;
            if p.cpu_percent >= 40.0 && dim1_orphan_score > 0 {
                // Classic broken stdio pipe spin loop!
                dim3_behavior_score += 10;
            } else if idle_secs >= 600 {
                dim3_behavior_score += 10;
            } else if idle_secs >= 120 {
                dim3_behavior_score += 5;
            }
        }

        // Dimension 4: Heavy RAM or VRAM holding (0–15)
        let mut dim4_resource_score: u8 = 0;
        if p.private_working_set_bytes >= 512 * 1024 * 1024 || p.vram_bytes >= 512 * 1024 * 1024 {
            dim4_resource_score = 15;
        } else if p.private_working_set_bytes >= 150 * 1024 * 1024
            || p.vram_bytes >= 128 * 1024 * 1024
        {
            dim4_resource_score = 10;
        } else if p.private_working_set_bytes >= 64 * 1024 * 1024 {
            dim4_resource_score = 5;
        }

        let total_score = dim1_orphan_score
            .saturating_add(dim2_sig_score)
            .saturating_add(dim3_behavior_score)
            .saturating_add(dim4_resource_score)
            .min(100);

        if total_score < policy.shadow_min_score_to_flag {
            continue;
        }

        let effective_grace = sig.grace_seconds.max(policy.shadow_default_grace_seconds);
        let grace_remaining_secs = match parent_exited_secs_ago {
            Some(elapsed) => effective_grace.saturating_sub(elapsed),
            None => 0,
        };

        let (reason_zh, reason_en) = build_human_reasons(
            sig,
            orphan_parent_name.as_deref(),
            parent_exited_secs_ago,
            p.private_working_set_bytes,
            p.vram_bytes,
            p.cpu_percent,
        );

        findings.push(ShadowProcessFinding {
            identity: p.identity(),
            process_name: p.name.clone(),
            cmdline: p.cmdline.clone(),
            signature_id: sig.id.clone(),
            score: total_score,
            score_orphan: dim1_orphan_score,
            score_signature: dim2_sig_score,
            score_behavior: dim3_behavior_score,
            score_resource: dim4_resource_score,
            risk: RiskLevel::Review,
            orphan_parent_name,
            parent_exited_secs_ago,
            grace_remaining_secs,
            private_ram_bytes: p.private_working_set_bytes,
            vram_bytes: p.vram_bytes,
            cpu_percent: p.cpu_percent,
            reason_zh,
            reason_en,
        });
    }

    findings.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.private_ram_bytes.cmp(&a.private_ram_bytes))
    });
    findings
}

fn build_human_reasons(
    sig: &ShadowSignature,
    parent_name: Option<&str>,
    exited_secs: Option<u64>,
    ram_bytes: u64,
    vram_bytes: u64,
    cpu_percent: f32,
) -> (String, String) {
    let ram_str = format_bytes(ram_bytes);
    let vram_suffix_zh = if vram_bytes > 0 {
        format!("、显存 {}", format_bytes(vram_bytes))
    } else {
        String::new()
    };
    let vram_suffix_en = if vram_bytes > 0 {
        format!(", VRAM {}", format_bytes(vram_bytes))
    } else {
        String::new()
    };

    let cpu_suffix_zh = if cpu_percent >= 40.0 {
        format!("（疑似管道断开空转，CPU {:.1}%）", cpu_percent)
    } else {
        String::new()
    };
    let cpu_suffix_en = if cpu_percent >= 40.0 {
        format!(" (possible spin loop, CPU {:.1}%)", cpu_percent)
    } else {
        String::new()
    };

    match (parent_name, exited_secs) {
        (Some(parent), Some(secs)) => {
            let dur_zh = format_duration_zh(secs);
            let dur_en = format_duration_en(secs);
            (
                format!(
                    "[{}] 由已退出 {} 的 {} 拉起，当前孤立驻留并占用内存 {}{}{}",
                    sig.label_zh, dur_zh, parent, ram_str, vram_suffix_zh, cpu_suffix_zh
                ),
                format!(
                    "[{}] Spawned by {} (exited {} ago); now orphaned holding {} RAM{}{}",
                    sig.label_en, parent, dur_en, ram_str, vram_suffix_en, cpu_suffix_en
                ),
            )
        }
        _ => (
            format!(
                "[{}] 检测到无父进程/长时闲置的 AI 影子进程，占用内存 {}{}{}",
                sig.label_zh, ram_str, vram_suffix_zh, cpu_suffix_zh
            ),
            format!(
                "[{}] Detected orphaned/idle AI shadow process holding {} RAM{}{}",
                sig.label_en, ram_str, vram_suffix_en, cpu_suffix_en
            ),
        ),
    }
}

fn format_duration_zh(secs: u64) -> String {
    if secs >= 3600 {
        format!("{} 小时 {} 分钟", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{} 分钟", secs / 60)
    } else {
        format!("{secs} 秒")
    }
}

fn format_duration_en(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}
