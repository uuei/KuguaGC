#![forbid(unsafe_code)]
//! `uuei-ipc`: Strictly typed Named Pipe (`\\.\pipe\uuei-pulse-ipc`) protocol v1
//! with PeerCredentials, command-aware timeouts, and concurrent stream dispatch. Zero `unsafe` code.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use uuei_domain::audit::AuditRecord;
use uuei_domain::config::UueiPulseConfig;
use uuei_domain::types::{
    CleanupCandidate, DiskTreemapNode, DriveInfo, DuplicateGroup, ExecutionPlan, ExecutionReport,
    FileLockHolder, MemoryTrimMode, MemoryTrimReport, ProcessIdentity, ProcessInfo,
    ShadowProcessFinding, StorageSenseItem, SystemStatusSummary, WslVhdxInfo,
};
pub use uuei_sys::pipe::PeerCredentials;
use uuei_sys::pipe::{IpcClientStream, IpcServerEndpoint};

pub const IPC_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequestEnvelope {
    pub protocol_version: u32,
    pub request_id: u64,
    pub command: IpcCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponseEnvelope {
    pub protocol_version: u32,
    pub request_id: u64,
    pub result: IpcResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcCommand {
    Ping,
    GetStatus,
    GetConfig,
    UpdateConfig(UueiPulseConfig),
    /// Explicit administrative recovery command required to exit `FailedClosed` safe mode.
    RecoverFromFailClosed(UueiPulseConfig),
    ListProcesses,
    ScanShadowProcesses,
    TrimMemory {
        mode: MemoryTrimMode,
        dry_run: bool,
    },
    /// Directly trims a single validated non-protected process working set without global cooldown.
    TrimSingleProcess {
        identity: ProcessIdentity,
        process_name: String,
    },
    SetEcoQoSEnabled(bool),
    RestoreAllProcesses,
    FreezeProcess {
        identity: ProcessIdentity,
        process_name: String,
        trim_after_suspend: bool,
    },
    ThawProcess {
        identity: ProcessIdentity,
        process_name: String,
    },
    ScanCleanupCandidates,
    ExecutePlan(ExecutionPlan),
    ScanDiskTreemap {
        root: PathBuf,
    },
    FindDuplicates {
        root: PathBuf,
        min_bytes: u64,
    },
    FindFileLocks {
        path: PathBuf,
    },
    ListLocalDrives,
    ScanWslVhdx,
    ListStorageSense,
    RecentAuditLogs {
        limit: usize,
    },
    /// Heartbeat from interactive Session 1+ tray/GUI so Session 0 `UueiPulseService`
    /// always knows the user's real foreground process and visible desktop windows.
    ReportUiContext {
        foreground_pid: Option<u32>,
        visible_pids: Vec<u32>,
    },
}

impl IpcCommand {
    /// Returns an appropriate client response-read timeout so fast telemetry commands fail quickly
    /// while heavy scans (`$MFT`, BLAKE3 dedup, cleanup plans) never hit spurious 5s timeouts.
    pub fn response_timeout_ms(&self) -> u32 {
        match self {
            Self::ScanCleanupCandidates
            | Self::ExecutePlan(_)
            | Self::ScanDiskTreemap { .. }
            | Self::FindDuplicates { .. } => 300_000,
            Self::ListProcesses
            | Self::ScanShadowProcesses
            | Self::TrimMemory { .. }
            | Self::TrimSingleProcess { .. }
            | Self::ScanWslVhdx
            | Self::FindFileLocks { .. } => 30_000,
            _ => 10_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcResult {
    Pong {
        service_name: String,
        version: String,
    },
    Status(SystemStatusSummary),
    Config(UueiPulseConfig),
    Processes(Vec<ProcessInfo>),
    ShadowProcesses(Vec<ShadowProcessFinding>),
    MemoryTrim(MemoryTrimReport),
    RestoredCount(usize),
    Ack {
        message: String,
    },
    CleanupCandidates(Vec<CleanupCandidate>),
    Execution(ExecutionReport),
    DiskTreemap(DiskTreemapNode),
    Duplicates(Vec<DuplicateGroup>),
    FileLocks(Vec<FileLockHolder>),
    Drives(Vec<DriveInfo>),
    WslVhdx(Vec<WslVhdxInfo>),
    StorageSense(Vec<StorageSenseItem>),
    AuditLogs(Vec<AuditRecord>),
    Error {
        code: String,
        message: String,
    },
}

/// Typed IPC client connecting to `\\.\pipe\uuei-pulse-ipc`.
pub struct IpcClient {
    pipe_name: String,
    next_id: std::sync::atomic::AtomicU64,
}

impl IpcClient {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            next_id: std::sync::atomic::AtomicU64::new(1),
        }
    }

    pub fn default_pipe() -> Self {
        Self::new(uuei_domain::NAMED_PIPE_PATH)
    }

    pub fn send(&self, command: IpcCommand) -> anyhow::Result<IpcResult> {
        let timeout_ms = command.response_timeout_ms();
        let mut stream = IpcClientStream::connect(&self.pipe_name)?;
        let req_id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let env = IpcRequestEnvelope {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: req_id,
            command,
        };
        let payload = serde_json::to_vec(&env)?;
        stream.write_frame(&payload)?;

        let raw_resp = stream.read_frame_timeout(timeout_ms)?;
        let resp: IpcResponseEnvelope = serde_json::from_slice(&raw_resp)?;
        if resp.protocol_version != IPC_PROTOCOL_VERSION {
            anyhow::bail!(
                "IPC protocol version mismatch: client={} server={}",
                IPC_PROTOCOL_VERSION,
                resp.protocol_version
            );
        }
        if resp.request_id != req_id {
            anyhow::bail!(
                "IPC response request_id mismatch: expected {req_id}, got {}",
                resp.request_id
            );
        }
        Ok(resp.result)
    }
}

/// Typed IPC server bound to SDDL-protected Named Pipe with peer-credential extraction
/// and concurrent worker dispatch support.
pub struct IpcServer {
    endpoint: IpcServerEndpoint,
}

impl IpcServer {
    pub fn bind(pipe_name: &str) -> anyhow::Result<Self> {
        Ok(Self {
            endpoint: IpcServerEndpoint::bind(pipe_name)?,
        })
    }

    /// Accepts a single connected client stream (stopping cleanly when `stop_flag` flips).
    /// Callers can hand the returned `Send` stream to a bounded worker pool via `handle_stream`.
    pub fn accept_until(&self, stop_flag: &AtomicBool) -> anyhow::Result<Option<IpcClientStream>> {
        self.endpoint.accept_until(stop_flag)
    }

    /// Reads, validates, dispatches (passing authoritative `PeerCredentials`), and replies on `stream`.
    pub fn handle_stream<F>(mut stream: IpcClientStream, handler: F) -> anyhow::Result<()>
    where
        F: FnOnce(IpcCommand, PeerCredentials) -> IpcResult,
    {
        let peer = stream.peer_credentials();
        // Server enforces a strict 5s deadline for reading incoming client requests (anti-slowloris).
        let raw_req = stream.read_frame_timeout(5_000)?;
        let resp = match serde_json::from_slice::<IpcRequestEnvelope>(&raw_req) {
            Ok(req) => {
                if req.protocol_version != IPC_PROTOCOL_VERSION {
                    IpcResponseEnvelope {
                        protocol_version: IPC_PROTOCOL_VERSION,
                        request_id: req.request_id,
                        result: IpcResult::Error {
                            code: "PROTOCOL_MISMATCH".to_string(),
                            message: format!(
                                "Unsupported protocol version {} (expected {})",
                                req.protocol_version, IPC_PROTOCOL_VERSION
                            ),
                        },
                    }
                } else {
                    IpcResponseEnvelope {
                        protocol_version: IPC_PROTOCOL_VERSION,
                        request_id: req.request_id,
                        result: handler(req.command, peer),
                    }
                }
            }
            Err(err) => IpcResponseEnvelope {
                protocol_version: IPC_PROTOCOL_VERSION,
                request_id: 0,
                result: IpcResult::Error {
                    code: "INVALID_REQUEST".to_string(),
                    message: format!("Failed to decode IPC request: {err}"),
                },
            },
        };
        let encoded = serde_json::to_vec(&resp)?;
        stream.write_frame(&encoded)?;
        Ok(())
    }

    pub fn serve_one<F>(&self, handler: F) -> anyhow::Result<()>
    where
        F: FnOnce(IpcCommand) -> IpcResult,
    {
        let never = AtomicBool::new(false);
        let _ = self.serve_one_until(&never, |cmd, _peer| handler(cmd))?;
        Ok(())
    }

    pub fn serve_one_until<F>(&self, stop_flag: &AtomicBool, handler: F) -> anyhow::Result<bool>
    where
        F: FnOnce(IpcCommand, PeerCredentials) -> IpcResult,
    {
        let Some(stream) = self.accept_until(stop_flag)? else {
            return Ok(false);
        };
        Self::handle_stream(stream, handler)?;
        Ok(true)
    }
}
