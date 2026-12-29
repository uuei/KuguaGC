#![forbid(unsafe_code)]
//! `uuei-pulse`: Full CLI & local stdio MCP server for UueiPulse by uuei.

mod mcp;

use chrono::Utc;
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::sync::Arc;
use uuei_domain::config::AppPaths;
use uuei_domain::disk::build_cleanup_plan;
use uuei_domain::types::{
    format_bytes, ExecutionPlan, Language, MemoryTrimMode, PlanAction, RiskLevel,
};
use uuei_ipc::{IpcClient, IpcCommand, IpcResult};
use uuei_service::{merge_audit_logs, GovernorRuntime, InteractiveDiskExecutor};

#[derive(Parser, Debug)]
#[command(
    name = "uuei-pulse",
    version,
    author = "uuei",
    about = "UueiPulse by uuei — Windows background process governor, smart memory slimmer & AI-era safe cleaner"
)]
struct Cli {
    /// Output machine-readable JSON
    #[arg(long, global = true)]
    json: bool,

    /// Force local portable in-process mode instead of connecting to UueiPulseService IPC
    #[arg(long, global = true)]
    portable: bool,

    /// Preferred output language for human-readable reports (`zh` or `en`)
    #[arg(long, value_enum, global = true)]
    lang: Option<CliLang>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum CliLang {
    Zh,
    En,
}

impl From<CliLang> for Language {
    fn from(v: CliLang) -> Self {
        match v {
            CliLang::Zh => Language::ZhCn,
            CliLang::En => Language::EnUs,
        }
    }
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Display overall memory, EcoQoS, GPU VRAM, and AI shadow process status
    Status,
    /// Smart memory slimming commands
    Mem {
        #[command(subcommand)]
        action: MemCommands,
    },
    /// Process inspection, EcoQoS throttling, and freeze/thaw
    Proc {
        #[command(subcommand)]
        action: ProcCommands,
    },
    /// AI shadow & orphan process radar
    Shadow {
        #[command(subcommand)]
        action: ShadowCommands,
    },
    /// AI, developer, Winapp2, and system cleanup
    Clean {
        #[command(subcommand)]
        action: CleanCommands,
    },
    /// NTFS $MFT / parallel treemap, BLAKE3 duplicates, Restart Manager locks, WSL2 VHDX
    Disk {
        #[command(subcommand)]
        action: DiskCommands,
    },
    /// Inspect crash-safe operations.jsonl audit history
    Audit {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Install or uninstall UueiPulseService on Windows
    Service {
        #[command(subcommand)]
        action: ServiceCommands,
    },
    /// Run local stdio MCP server (strictly read-only unless --allow-mutations is passed)
    Mcp {
        #[arg(long, default_value_t = false)]
        allow_mutations: bool,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliTrimMode {
    Gentle,
    Deep,
}

#[derive(Subcommand, Debug)]
enum MemCommands {
    Trim {
        #[arg(long, value_enum, default_value_t = CliTrimMode::Gentle)]
        mode: CliTrimMode,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ProcCommands {
    List {
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    Eco {
        #[arg(value_enum)]
        state: EcoStateArg,
    },
    Freeze {
        pid: u32,
        /// Skip trimming the working set after suspending the process
        #[arg(long)]
        no_trim: bool,
    },
    Thaw {
        pid: u32,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum EcoStateArg {
    Enable,
    Disable,
    RestoreAll,
}

#[derive(Subcommand, Debug)]
enum ShadowCommands {
    Scan,
    Reap {
        #[arg(long, default_value_t = 75)]
        min_score: u8,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
enum CleanCommands {
    Scan,
    Run {
        /// Also include yellow Review-level candidates (default cleans Safe items only)
        #[arg(long)]
        include_review: bool,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
enum DiskCommands {
    Map {
        path: PathBuf,
    },
    Dedup {
        path: PathBuf,
        #[arg(long, default_value_t = 1048576)]
        min_bytes: u64,
    },
    Locks {
        path: PathBuf,
    },
    Wsl,
    /// Lossless SQLite database VACUUM (checks locks, symlinks, and active WAL/SHM sidecars)
    Vacuum {
        path: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ServiceCommands {
    Install {
        #[arg(long)]
        exe: Option<PathBuf>,
    },
    Uninstall,
}

enum Dispatcher {
    Ipc {
        client: IpcClient,
        local_disk: Box<InteractiveDiskExecutor>,
    },
    Local(Arc<GovernorRuntime>),
}

impl Dispatcher {
    fn connect(force_portable: bool) -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        let paths = AppPaths::resolve(exe_dir.as_deref(), false);
        let hal = uuei_sys::default_system_hal();
        if !force_portable {
            let client = IpcClient::default_pipe();
            if matches!(client.send(IpcCommand::Ping), Ok(IpcResult::Pong { .. })) {
                let local_disk = Box::new(InteractiveDiskExecutor::new(hal, &paths));
                return Self::Ipc { client, local_disk };
            }
        }
        Self::Local(Arc::new(GovernorRuntime::new(hal, paths, false)))
    }

    fn call(&self, cmd: IpcCommand) -> IpcResult {
        match self {
            Self::Ipc { client, local_disk } => match cmd {
                IpcCommand::ScanCleanupCandidates => {
                    let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                    local_disk.scan_cleanup(&wl)
                }
                IpcCommand::ScanWslVhdx => local_disk.scan_wsl_vhdx(),
                IpcCommand::ExecutePlan(ref plan)
                    if InteractiveDiskExecutor::is_disk_only_plan(plan) =>
                {
                    let wl = InteractiveDiskExecutor::whitelist_from_service_ipc(client);
                    local_disk.execute_disk_plan(plan, &wl)
                }
                IpcCommand::FindDuplicates { root, min_bytes } => {
                    local_disk.find_duplicates(&root, min_bytes)
                }
                IpcCommand::FindFileLocks { path } => local_disk.find_file_locks(&path),
                IpcCommand::ScanDiskTreemap { root } => {
                    if uuei_sys::is_current_process_elevated() {
                        match client.send(IpcCommand::ScanDiskTreemap { root }) {
                            Ok(r) => r,
                            Err(e) => IpcResult::Error {
                                code: "IPC_ERROR".to_string(),
                                message: e.to_string(),
                            },
                        }
                    } else {
                        local_disk.scan_treemap_local(&root)
                    }
                }
                IpcCommand::RecentAuditLogs { limit } => {
                    let svc_logs = match client.send(IpcCommand::RecentAuditLogs { limit }) {
                        Ok(IpcResult::AuditLogs(logs)) => logs,
                        _ => Vec::new(),
                    };
                    let user_logs = local_disk.recent_audit_logs(limit);
                    IpcResult::AuditLogs(merge_audit_logs(svc_logs, user_logs, limit))
                }
                other => match client.send(other) {
                    Ok(r) => r,
                    Err(e) => IpcResult::Error {
                        code: "IPC_ERROR".to_string(),
                        message: e.to_string(),
                    },
                },
            },
            Self::Local(rt) => rt.handle_command(cmd),
        }
    }
}

fn main() -> anyhow::Result<()> {
    // Route all diagnostic logs to stderr so `--json` and `uuei-pulse mcp` stdout streams stay pristine.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();

    if let Commands::Mcp { allow_mutations } = cli.command {
        let dispatcher = Dispatcher::connect(cli.portable);
        return mcp::run_stdio_mcp_server(allow_mutations, |cmd| dispatcher.call(cmd));
    }

    if let Commands::Service { action } = cli.command {
        let res = match action {
            ServiceCommands::Install { exe } => {
                let target = exe.unwrap_or_else(|| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(|d| d.join("UueiPulseService.exe")))
                        .unwrap_or_else(|| PathBuf::from("UueiPulseService.exe"))
                });
                match uuei_sys::install_windows_service(&target) {
                    Ok(()) => IpcResult::Ack {
                        message: format!("Installed UueiPulseService -> {}", target.display()),
                    },
                    Err(e) => IpcResult::Error {
                        code: "SERVICE_INSTALL_FAILED".to_string(),
                        message: e.to_string(),
                    },
                }
            }
            ServiceCommands::Uninstall => {
                let _ = IpcClient::default_pipe().send(IpcCommand::RestoreAllProcesses);
                match uuei_sys::uninstall_windows_service() {
                    Ok(()) => IpcResult::Ack {
                        message: "Uninstalled UueiPulseService cleanly.".to_string(),
                    },
                    Err(e) => IpcResult::Error {
                        code: "SERVICE_UNINSTALL_FAILED".to_string(),
                        message: e.to_string(),
                    },
                }
            }
        };
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&res)?);
        } else {
            print_human_result(&res, cli.lang.map(Into::into).unwrap_or(Language::EnUs));
        }
        if matches!(res, IpcResult::Error { .. }) {
            std::process::exit(1);
        }
        return Ok(());
    }

    let dispatcher = Dispatcher::connect(cli.portable);
    let lang = cli.lang.map(Into::into).unwrap_or_else(|| {
        if let IpcResult::Config(cfg) = dispatcher.call(IpcCommand::GetConfig) {
            cfg.language
        } else {
            Language::ZhCn
        }
    });

    let result = match cli.command {
        Commands::Status => dispatcher.call(IpcCommand::GetStatus),
        Commands::Mem { action } => match action {
            MemCommands::Trim { mode, dry_run } => dispatcher.call(IpcCommand::TrimMemory {
                mode: match mode {
                    CliTrimMode::Gentle => MemoryTrimMode::Gentle,
                    CliTrimMode::Deep => MemoryTrimMode::Deep,
                },
                dry_run,
            }),
        },
        Commands::Proc { action } => match action {
            ProcCommands::List { limit } => match dispatcher.call(IpcCommand::ListProcesses) {
                IpcResult::Processes(mut list) => {
                    list.truncate(limit);
                    IpcResult::Processes(list)
                }
                other => other,
            },
            ProcCommands::Eco { state } => match state {
                EcoStateArg::Enable => dispatcher.call(IpcCommand::SetEcoQoSEnabled(true)),
                EcoStateArg::Disable => dispatcher.call(IpcCommand::SetEcoQoSEnabled(false)),
                EcoStateArg::RestoreAll => dispatcher.call(IpcCommand::RestoreAllProcesses),
            },
            ProcCommands::Freeze { pid, no_trim } => match find_proc_by_pid(&dispatcher, pid) {
                Some((id, name)) => dispatcher.call(IpcCommand::FreezeProcess {
                    identity: id,
                    process_name: name,
                    trim_after_suspend: !no_trim,
                }),
                None => IpcResult::Error {
                    code: "NOT_FOUND".to_string(),
                    message: format!("PID {pid} not found"),
                },
            },
            ProcCommands::Thaw { pid } => match find_proc_by_pid(&dispatcher, pid) {
                Some((id, name)) => dispatcher.call(IpcCommand::ThawProcess {
                    identity: id,
                    process_name: name,
                }),
                None => IpcResult::Error {
                    code: "NOT_FOUND".to_string(),
                    message: format!("PID {pid} not found"),
                },
            },
        },
        Commands::Shadow { action } => match action {
            ShadowCommands::Scan => dispatcher.call(IpcCommand::ScanShadowProcesses),
            ShadowCommands::Reap { min_score, dry_run } => {
                match dispatcher.call(IpcCommand::ScanShadowProcesses) {
                    IpcResult::ShadowProcesses(findings) => {
                        let actions: Vec<PlanAction> = findings
                            .into_iter()
                            .filter(|f| f.score >= min_score && f.grace_remaining_secs == 0)
                            .map(|f| PlanAction::TerminateShadowProcess {
                                identity: f.identity,
                                process_name: f.process_name,
                                signature_id: f.signature_id,
                                graceful_first: true,
                                grace_wait_ms: 3000,
                            })
                            .collect();
                        let plan = ExecutionPlan {
                            plan_id: format!("cli-shadow-{}", Utc::now().timestamp_millis()),
                            created_at: Utc::now(),
                            dry_run,
                            automated: false,
                            actions,
                        };
                        dispatcher.call(IpcCommand::ExecutePlan(plan))
                    }
                    other => other,
                }
            }
        },
        Commands::Clean { action } => match action {
            CleanCommands::Scan => dispatcher.call(IpcCommand::ScanCleanupCandidates),
            CleanCommands::Run {
                include_review,
                dry_run,
            } => match dispatcher.call(IpcCommand::ScanCleanupCandidates) {
                IpcResult::CleanupCandidates(items) => {
                    let selected: Vec<_> = items
                        .into_iter()
                        .filter(|c| {
                            c.risk != RiskLevel::Protected
                                && (include_review || c.risk == RiskLevel::Safe)
                        })
                        .collect();
                    if selected.is_empty() {
                        IpcResult::Ack {
                            message: "No eligible cleanup candidates found.".to_string(),
                        }
                    } else {
                        let plan = build_cleanup_plan(&selected, dry_run, false, false);
                        dispatcher.call(IpcCommand::ExecutePlan(plan))
                    }
                }
                other => other,
            },
        },
        Commands::Disk { action } => match action {
            DiskCommands::Map { path } => {
                dispatcher.call(IpcCommand::ScanDiskTreemap { root: path })
            }
            DiskCommands::Dedup { path, min_bytes } => {
                dispatcher.call(IpcCommand::FindDuplicates {
                    root: path,
                    min_bytes,
                })
            }
            DiskCommands::Locks { path } => dispatcher.call(IpcCommand::FindFileLocks { path }),
            DiskCommands::Wsl => dispatcher.call(IpcCommand::ScanWslVhdx),
            DiskCommands::Vacuum { path, dry_run } => {
                let plan = ExecutionPlan {
                    plan_id: format!("cli-vacuum-{}", Utc::now().timestamp_millis()),
                    created_at: Utc::now(),
                    dry_run,
                    automated: false,
                    actions: vec![PlanAction::VacuumSqlite {
                        rule_id: "manual.sqlite.vacuum".to_string(),
                        path,
                        estimated_bytes: 0,
                    }],
                };
                dispatcher.call(IpcCommand::ExecutePlan(plan))
            }
        },
        Commands::Audit { limit } => dispatcher.call(IpcCommand::RecentAuditLogs { limit }),
        Commands::Mcp { .. } | Commands::Service { .. } => unreachable!(),
    };

    if cli.json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        print_human_result(&result, lang);
    }

    match &result {
        IpcResult::Error { .. } => std::process::exit(1),
        IpcResult::Execution(rep) if rep.failed > 0 => std::process::exit(1),
        _ => {}
    }
    Ok(())
}

fn find_proc_by_pid(
    dispatcher: &Dispatcher,
    pid: u32,
) -> Option<(uuei_domain::types::ProcessIdentity, String)> {
    if let IpcResult::Processes(procs) = dispatcher.call(IpcCommand::ListProcesses) {
        procs
            .into_iter()
            .find(|p| p.pid == pid)
            .map(|p| (p.identity(), p.name))
    } else {
        None
    }
}

fn print_human_result(res: &IpcResult, lang: Language) {
    match res {
        IpcResult::Status(st) => {
            println!("=== {} v{} by {} ===", st.app_name, st.version, st.author);
            println!(
                "Mode: {} | Elevated: {} | ETW: {} | SafeReadOnly: {}",
                st.mode, st.is_elevated, st.etw_active, st.safe_read_only_mode
            );
            println!(
                "Memory: {}% ({} / {}, avail {})",
                st.memory.memory_load_percent,
                format_bytes(st.memory.used_physical_bytes),
                format_bytes(st.memory.total_physical_bytes),
                format_bytes(st.memory.available_physical_bytes)
            );
            println!(
                "Processes: {} | EcoQoS: {} | Frozen: {} | AI Shadows: {} | GPU VRAM: {}",
                st.process_count,
                st.managed_eco_qos_count,
                st.suspended_count,
                st.shadow_process_count,
                format_bytes(st.total_gpu_vram_used_bytes)
            );
        }
        IpcResult::MemoryTrim(rep) => {
            println!(
                "Memory Trim ({:?}, dry_run={}): reclaimed {} across {} processes (skipped protected={}, excluded={})",
                rep.mode,
                rep.dry_run,
                format_bytes(rep.reclaimed_bytes),
                rep.trimmed_processes,
                rep.skipped_protected,
                rep.skipped_excluded
            );
            for n in &rep.notes {
                println!("  note: {n}");
            }
        }
        IpcResult::Processes(list) => {
            println!(
                "{:<8} {:<8} {:<24} {:>12} {:>10}",
                "PID", "PPID", "NAME", "PRIVATE", "VRAM"
            );
            for p in list {
                println!(
                    "{:<8} {:<8} {:<24} {:>12} {:>10}",
                    p.pid,
                    p.ppid,
                    p.name,
                    format_bytes(p.private_working_set_bytes),
                    format_bytes(p.vram_bytes)
                );
            }
        }
        IpcResult::ShadowProcesses(findings) => {
            if findings.is_empty() {
                println!("No AI/MCP shadow processes detected.");
            } else {
                for f in findings {
                    let reason = match lang {
                        Language::ZhCn => &f.reason_zh,
                        Language::EnUs => &f.reason_en,
                    };
                    println!(
                        "[Score {:>3}] {} (PID {}) — {}",
                        f.score, f.process_name, f.identity.pid, reason
                    );
                }
            }
        }
        IpcResult::CleanupCandidates(items) => {
            println!("Found {} cleanup candidates:", items.len());
            for c in items {
                let title = match lang {
                    Language::ZhCn => &c.title_zh,
                    Language::EnUs => &c.title_en,
                };
                println!(
                    "  [{:?}] {:>10}  {}  ({})",
                    c.risk,
                    format_bytes(c.estimated_bytes),
                    title,
                    c.path.display()
                );
            }
        }
        IpcResult::Execution(rep) => {
            println!(
                "Plan {} (dry_run={}): succeeded={}, failed={}, blocked={}, reclaimed={}",
                rep.plan_id,
                rep.dry_run,
                rep.succeeded,
                rep.failed,
                rep.blocked,
                format_bytes(rep.total_bytes_reclaimed)
            );
        }
        IpcResult::DiskTreemap(node) => {
            println!(
                "{} — {} ({} files)",
                node.path.display(),
                format_bytes(node.size_bytes),
                node.file_count
            );
            for c in node.children.iter().take(20) {
                println!("  {:>12}  {}", format_bytes(c.size_bytes), c.name);
            }
        }
        IpcResult::Duplicates(dups) => {
            println!("Found {} duplicate groups:", dups.len());
            for g in dups.iter().take(20) {
                println!(
                    "  Wasted {} ({} files × {})",
                    format_bytes(g.wasted_bytes),
                    g.paths.len(),
                    format_bytes(g.file_size_bytes)
                );
                for p in &g.paths {
                    println!("    - {}", p.display());
                }
            }
        }
        IpcResult::FileLocks(locks) => {
            if locks.is_empty() {
                println!("No active process locks found.");
            } else {
                for l in locks {
                    println!("  LOCK: {} (PID {}, {})", l.process_name, l.pid, l.app_type);
                }
            }
        }
        IpcResult::WslVhdx(list) => {
            if list.is_empty() {
                println!("No WSL2 / Docker .vhdx files detected.");
            } else {
                for v in list {
                    println!(
                        "  {} ({}) — {}",
                        v.distro_hint,
                        format_bytes(v.size_bytes),
                        v.path.display()
                    );
                }
            }
        }
        IpcResult::AuditLogs(logs) => {
            for r in logs {
                println!(
                    "{} [{}] {} -> {} ({})",
                    r.timestamp.format("%Y-%m-%d %H:%M:%S"),
                    if r.success { "OK" } else { "ERR" },
                    r.action,
                    r.target,
                    format_bytes(r.bytes_reclaimed)
                );
            }
        }
        IpcResult::Ack { message } => println!("{message}"),
        IpcResult::RestoredCount(n) => println!("Restored {n} processes."),
        IpcResult::Error { code, message } => eprintln!("ERROR [{code}]: {message}"),
        other => println!(
            "{}",
            serde_json::to_string_pretty(other).unwrap_or_default()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::mcp::{handle_mcp_request_line, redact_sensitive_cmdline};
    use super::{CleanCommands, Cli, Commands, ProcCommands};
    use clap::Parser;
    use uuei_domain::types::{ProcessIdentity, ShadowProcessFinding};
    use uuei_ipc::{IpcCommand, IpcResult};

    #[test]
    fn clap_no_trim_and_include_review_flags_parse_properly() {
        let c1 =
            Cli::try_parse_from(["uuei-pulse", "proc", "freeze", "1234", "--no-trim"]).unwrap();
        match c1.command {
            Commands::Proc {
                action: ProcCommands::Freeze { pid, no_trim },
            } => {
                assert_eq!(pid, 1234);
                assert!(no_trim);
            }
            _ => panic!("expected freeze"),
        }

        let c2 = Cli::try_parse_from([
            "uuei-pulse",
            "clean",
            "run",
            "--include-review",
            "--dry-run",
        ])
        .unwrap();
        match c2.command {
            Commands::Clean {
                action:
                    CleanCommands::Run {
                        include_review,
                        dry_run,
                    },
            } => {
                assert!(include_review);
                assert!(dry_run);
            }
            _ => panic!("expected clean run"),
        }
    }

    #[test]
    fn mcp_is_read_only_by_default() {
        let dispatch = |_cmd: IpcCommand| IpcResult::Ack {
            message: "ok".to_string(),
        };
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"uuei_gentle_memory_trim","arguments":{"dry_run":false}}}"#;
        let reply = handle_mcp_request_line(req, false, &dispatch).expect("reply expected");
        assert!(reply.contains("Policy denied"));
        assert!(reply.contains("-32001"));
    }

    #[test]
    fn mcp_lists_tools_handles_ping_id_null_and_strict_params() {
        let dispatch = |cmd: IpcCommand| {
            match cmd {
            IpcCommand::GetStatus => IpcResult::Ack {
                message: "status-ok".to_string(),
            },
            IpcCommand::ScanShadowProcesses => IpcResult::ShadowProcesses(vec![
                ShadowProcessFinding {
                    identity: ProcessIdentity {
                        pid: 99,
                        creation_time_100ns: 1,
                        normalized_image_path: r"c:\node.exe".to_string(),
                    },
                    process_name: "node.exe".to_string(),
                    cmdline: "node server.js --api-key sk-secret1234567890 OPENAI_API_KEY=abc Bearer myjwt".to_string(),
                    signature_id: "ai.mcp".to_string(),
                    score: 90,
                    score_orphan: 35,
                    score_signature: 35,
                    score_behavior: 10,
                    score_resource: 10,
                    risk: uuei_domain::types::RiskLevel::Review,
                    orphan_parent_name: Some("Cursor.exe".to_string()),
                    parent_exited_secs_ago: Some(300),
                    private_ram_bytes: 1024,
                    vram_bytes: 0,
                    cpu_percent: 1.0,
                    reason_zh: "test".to_string(),
                    reason_en: "test".to_string(),
                    grace_remaining_secs: 0,
                },
            ]),
            _ => IpcResult::Error {
                code: "UNEXPECTED".to_string(),
                message: "unexpected".to_string(),
            },
        }
        };

        // ping works
        let ping = r#"{"jsonrpc":"2.0","id":10,"method":"ping"}"#;
        let ping_reply = handle_mcp_request_line(ping, false, &dispatch).unwrap();
        assert!(ping_reply.contains("\"result\":{}"));

        // notification (absent id) -> None
        let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        assert!(handle_mcp_request_line(notif, false, &dispatch).is_none());

        // explicit "id": null -> MUST respond!
        let null_id = r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#;
        let null_reply = handle_mcp_request_line(null_id, false, &dispatch).unwrap();
        assert!(null_reply.contains("\"id\":null"));

        // non-boolean dry_run -> -32602 Invalid params
        let bad_dry = r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"uuei_gentle_memory_trim","arguments":{"dry_run":"false"}}}"#;
        let bad_dry_reply = handle_mcp_request_line(bad_dry, true, &dispatch).unwrap();
        assert!(bad_dry_reply.contains("-32602"));

        // UNC path in uuei_find_file_locks -> -32602 rejected
        let unc = r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"uuei_find_file_locks","arguments":{"path":"\\\\evil.example\\share\\x"}}}"#;
        let unc_reply = handle_mcp_request_line(unc, false, &dispatch).unwrap();
        assert!(unc_reply.contains("-32602"));

        // Shadow process cmdline secrets redacted!
        let shadow_req = r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"uuei_scan_shadow_processes"}}"#;
        let shadow_reply = handle_mcp_request_line(shadow_req, false, &dispatch).unwrap();
        assert!(!shadow_reply.contains("sk-secret1234567890"));
        assert!(!shadow_reply.contains("OPENAI_API_KEY=abc"));
        assert!(!shadow_reply.contains("myjwt"));
        assert!(shadow_reply.contains("[REDACTED]"));

        // Direct redaction check
        assert_eq!(
            redact_sensitive_cmdline("python app.py --token ghp_abcdef1234567890"),
            "python app.py --token [REDACTED]"
        );

        let list_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let list_reply = handle_mcp_request_line(list_req, false, &dispatch).unwrap();
        assert!(list_reply.contains("uuei_system_status"));
        assert!(!list_reply.contains("uuei_gentle_memory_trim"));

        let call_req = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"uuei_system_status"}}"#;
        let call_reply = handle_mcp_request_line(call_req, false, &dispatch).unwrap();
        assert!(call_reply.contains("status-ok"));
    }

    #[test]
    fn mcp_redacts_uri_quoted_and_provider_tokens_and_blocks_os_lock_oracle() {
        let dispatch = |_cmd: IpcCommand| IpcResult::FileLocks(Vec::new());

        // URI embedded credentials, quoted secret flags, HF/AWS/JWT tokens MUST be redacted
        let scrubbed = redact_sensitive_cmdline(
            r#"python run.py postgres://admin:s3cr3tPass@db.internal:5432/app --api-key "quoted secret value" hf_abcdefgh12345678 AKIAIOSFODNN7EXAMPLE eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.sig123456"#,
        );
        assert!(
            !scrubbed.contains("s3cr3tPass"),
            "URI password leaked: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("quoted secret value"),
            "quoted flag leaked: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("hf_abcdefgh12345678"),
            "HF token leaked: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("AKIAIOSFODNN7EXAMPLE"),
            "AWS key leaked: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("eyJhbGciOiJIUzI1NiJ9"),
            "JWT leaked: {scrubbed}"
        );
        assert!(scrubbed.contains("[REDACTED]"));

        // OS protected path in uuei_find_file_locks MUST be rejected (-32602) without probing Restart Manager
        let sam_req = r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"uuei_find_file_locks","arguments":{"path":"C:\\Windows\\System32\\config\\SAM"}}}"#;
        let sam_reply = handle_mcp_request_line(sam_req, false, &dispatch).unwrap();
        assert!(
            sam_reply.contains("-32602"),
            "expected -32602 OS lock-oracle block, got: {sam_reply}"
        );
    }
}
