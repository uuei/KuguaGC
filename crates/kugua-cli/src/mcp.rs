//! Policy-gated local `stdio` JSON-RPC 2.0 MCP Server (`kugua-gc mcp`).
//! Strictly read-only by default; mutating tools require explicit `--allow-mutations`
//! and remain bounded by `SafetyValidator`, cooldown limits, secret redaction, and `operations.jsonl`.

use kugua_domain::rules::{collect_process_env_upper, RulePack};
use kugua_domain::safety::SafetyValidator;
use kugua_domain::types::MemoryTrimMode;
use kugua_ipc::{IpcCommand, IpcResult};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::OnceLock;

const MAX_MCP_LINE_BYTES: usize = 256 * 1024;

fn mcp_safety_validator() -> &'static SafetyValidator {
    static VAL: OnceLock<SafetyValidator> = OnceLock::new();
    VAL.get_or_init(|| SafetyValidator::new(&RulePack::builtin(), collect_process_env_upper()))
}

/// Distinguishes omitted `"id"` (JSON-RPC notification -> no response) from explicit `"id": null`
/// (JSON-RPC request -> must respond with `"id": null`).
#[derive(Debug, Default)]
enum RequestIdField {
    #[default]
    Absent,
    Present(Value),
}

fn deserialize_present_id<'de, D>(deserializer: D) -> Result<RequestIdField, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Value::deserialize(deserializer)?;
    Ok(RequestIdField::Present(val))
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default, deserialize_with = "deserialize_present_id")]
    id: RequestIdField,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i32,
    message: String,
}

/// Redacts common API keys, tokens, passwords, URI credentials (`scheme://user:pass@host`),
/// quoted flags, and Authorization bearer values from process command lines before returning them to an LLM.
pub fn redact_sensitive_cmdline(cmdline: &str) -> String {
    let mut out = Vec::new();
    let tokens: Vec<&str> = cmdline.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = tokens[i];
        let unquoted = tok.trim_matches(|c| c == '"' || c == '\'');
        let lower = unquoted.to_ascii_lowercase();

        // Redact embedded URI credentials (e.g. `postgres://user:pass@host`, `https://user:token@github.com`)
        if let Some(redacted_uri) = redact_uri_credentials(tok) {
            out.push(redacted_uri);
            i += 1;
            continue;
        }

        // Check `KEY=VALUE` / `--api-key=VALUE` patterns
        if let Some(eq_idx) = unquoted.find('=') {
            let key = &lower[..eq_idx];
            if is_sensitive_key(key) {
                out.push(format!("{}=[REDACTED]", &unquoted[..eq_idx]));
                i += 1;
                continue;
            }
        }

        // Check `--flag <secret>` or `Bearer <token>` two-token patterns (even if quoted!)
        if is_sensitive_flag(&lower) || lower == "bearer" {
            out.push(tok.to_string());
            if i + 1 < tokens.len() {
                out.push("[REDACTED]".to_string());
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        // Check recognizable raw secret token prefixes
        if looks_like_secret_token(unquoted) {
            out.push("[REDACTED]".to_string());
            i += 1;
            continue;
        }

        out.push(tok.to_string());
        i += 1;
    }
    out.join(" ")
}

fn redact_uri_credentials(tok: &str) -> Option<String> {
    let scheme_end = tok.find("://")?;
    let after_scheme = &tok[scheme_end + 3..];
    let at_pos = after_scheme.find('@')?;
    // Ensure '@' appears before any path slash (authority userinfo portion)
    if let Some(slash_pos) = after_scheme.find('/') {
        if at_pos > slash_pos {
            return None;
        }
    }
    let prefix = &tok[..scheme_end + 3];
    let rest = &after_scheme[at_pos + 1..];
    Some(format!("{prefix}[REDACTED]@{rest}"))
}

fn is_sensitive_key(key_lower: &str) -> bool {
    let clean = key_lower.trim_start_matches('-');
    clean.contains("token")
        || clean.contains("api_key")
        || clean.contains("api-key")
        || clean.contains("apikey")
        || clean.contains("secret")
        || clean.contains("password")
        || clean.contains("passwd")
        || clean.contains("auth")
        || clean.contains("credential")
}

fn is_sensitive_flag(tok_lower: &str) -> bool {
    tok_lower.starts_with('-') && is_sensitive_key(tok_lower)
}

fn looks_like_secret_token(t: &str) -> bool {
    (t.starts_with("sk-") && t.len() >= 16)
        || (t.starts_with("hf_") && t.len() >= 16)
        || (t.starts_with("AKIA") && t.len() >= 16)
        || (t.starts_with("ASIA") && t.len() >= 16)
        || (t.starts_with("eyJ") && t.contains('.') && t.len() >= 24)
        || (t.starts_with("ghp_") && t.len() >= 16)
        || (t.starts_with("gho_") && t.len() >= 16)
        || (t.starts_with("github_pat_") && t.len() >= 20)
        || (t.starts_with("xoxb-") && t.len() >= 16)
        || (t.starts_with("xoxp-") && t.len() >= 16)
        || (t.starts_with("AIza") && t.len() >= 24)
}

fn sanitize_ipc_result_for_mcp(res: IpcResult) -> IpcResult {
    match res {
        IpcResult::ShadowProcesses(mut findings) => {
            for f in &mut findings {
                f.cmdline = redact_sensitive_cmdline(&f.cmdline);
            }
            IpcResult::ShadowProcesses(findings)
        }
        IpcResult::Processes(mut procs) => {
            for p in &mut procs {
                p.cmdline = redact_sensitive_cmdline(&p.cmdline);
            }
            IpcResult::Processes(procs)
        }
        other => other,
    }
}

pub fn handle_mcp_request_line<F>(line: &str, allow_mutations: bool, dispatch: &F) -> Option<String>
where
    F: Fn(IpcCommand) -> IpcResult,
{
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let req: JsonRpcRequest = match serde_json::from_str(trimmed) {
        Ok(r) => r,
        Err(e) => {
            let resp = JsonRpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32700,
                    message: format!("Parse error: {e}"),
                }),
            };
            return serde_json::to_string(&resp).ok();
        }
    };

    if req.jsonrpc != "2.0" {
        let id = match req.id {
            RequestIdField::Present(v) => v,
            RequestIdField::Absent => Value::Null,
        };
        let resp = JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code: -32600,
                message: "Invalid JSON-RPC version (expected 2.0)".to_string(),
            }),
        };
        return serde_json::to_string(&resp).ok();
    }

    // True notifications (omitted `id`) receive no response.
    let id = match req.id {
        RequestIdField::Absent => return None,
        RequestIdField::Present(v) => v,
    };

    let (result, error) = match req.method.as_str() {
        "initialize" => (
            Some(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "kugua-gc-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                    "author": "uuei"
                }
            })),
            None,
        ),
        "ping" => (Some(json!({})), None),
        "tools/list" => {
            let mut tools = vec![
                json!({
                    "name": "kugua_system_status",
                    "description": "Read-only KuguaGC system health, memory load, EcoQoS count, GPU VRAM, and AI shadow process summary.",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "kugua_scan_shadow_processes",
                    "description": "Read-only scan for orphaned AI coding agent, MCP server, and headless browser shadow processes with 4D risk scores (cmdlines redacted).",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "kugua_preview_cleanup_plan",
                    "description": "Read-only scan of AI caches, dormant project artifacts, WSL2 VHDX, and Winapp2 cleanup candidates (never deletes).",
                    "inputSchema": { "type": "object", "properties": {} }
                }),
                json!({
                    "name": "kugua_find_file_locks",
                    "description": "Read-only Windows Restart Manager lookup showing which process holds a lock on a non-system local path.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "path": { "type": "string" } },
                        "required": ["path"]
                    }
                }),
                json!({
                    "name": "kugua_recent_audit_logs",
                    "description": "Read-only view of recent operations.jsonl audit entries.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100 } }
                    }
                }),
            ];
            if allow_mutations {
                tools.push(json!({
                    "name": "kugua_gentle_memory_trim",
                    "description": "Executes foreground-safe Gentle memory slimming with 30s anti-thrash cooldown (only enabled when --allow-mutations is passed).",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "dry_run": { "type": "boolean" } }
                    }
                }));
            }
            (Some(json!({ "tools": tools })), None)
        }
        "tools/call" => {
            let Some(tool_name) = req.params.get("name").and_then(Value::as_str) else {
                return make_err_resp(id, -32602, "Missing string parameter 'name' in tools/call");
            };
            let args = match req.params.get("arguments") {
                None => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return make_err_resp(
                        id,
                        -32602,
                        "Parameter 'arguments' must be a JSON object",
                    );
                }
            };

            match tool_name {
                "kugua_system_status" => tool_ok(dispatch(IpcCommand::GetStatus)),
                "kugua_scan_shadow_processes" => tool_ok(sanitize_ipc_result_for_mcp(dispatch(
                    IpcCommand::ScanShadowProcesses,
                ))),
                "kugua_preview_cleanup_plan" => {
                    tool_ok(dispatch(IpcCommand::ScanCleanupCandidates))
                }
                "kugua_find_file_locks" => {
                    let Some(p) = args.get("path").and_then(Value::as_str) else {
                        return make_err_resp(
                            id,
                            -32602,
                            "Missing required string argument 'path'",
                        );
                    };
                    let path_buf = PathBuf::from(p);
                    if let Err(v) = SafetyValidator::validate_path_syntax(&path_buf) {
                        return make_err_resp(
                            id,
                            -32602,
                            &format!("Invalid or unsafe path rejected: {v}"),
                        );
                    }
                    if mcp_safety_validator().is_protected_os_or_system_path(&path_buf) {
                        return make_err_resp(
                            id,
                            -32602,
                            "Policy denied: MCP file-lock oracle cannot probe protected OS or system paths",
                        );
                    }
                    tool_ok(dispatch(IpcCommand::FindFileLocks { path: path_buf }))
                }
                "kugua_recent_audit_logs" => {
                    let limit = match args.get("limit") {
                        None => 20usize,
                        Some(v) => match v.as_u64() {
                            Some(n) if (1..=100).contains(&n) => n as usize,
                            _ => {
                                return make_err_resp(
                                    id,
                                    -32602,
                                    "Argument 'limit' must be an integer between 1 and 100",
                                );
                            }
                        },
                    };
                    tool_ok(dispatch(IpcCommand::RecentAuditLogs { limit }))
                }
                "kugua_gentle_memory_trim" => {
                    if !allow_mutations {
                        (
                            None,
                            Some(JsonRpcError {
                                code: -32001,
                                message: "Policy denied: MCP server is running in read-only mode (pass --allow-mutations to enable gentle trim).".to_string(),
                            }),
                        )
                    } else {
                        let dry_run = match args.get("dry_run") {
                            None => true,
                            Some(v) => match v.as_bool() {
                                Some(b) => b,
                                None => {
                                    return make_err_resp(
                                        id,
                                        -32602,
                                        "Argument 'dry_run' must be a boolean",
                                    );
                                }
                            },
                        };
                        tool_ok(dispatch(IpcCommand::TrimMemory {
                            mode: MemoryTrimMode::Gentle,
                            dry_run,
                        }))
                    }
                }
                other => (
                    None,
                    Some(JsonRpcError {
                        code: -32601,
                        message: format!("Unknown MCP tool: {other}"),
                    }),
                ),
            }
        }
        other => (
            None,
            Some(JsonRpcError {
                code: -32601,
                message: format!("Method not found: {other}"),
            }),
        ),
    };

    let resp = JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result,
        error,
    };
    serde_json::to_string(&resp).ok()
}

fn make_err_resp(id: Value, code: i32, message: &str) -> Option<String> {
    let resp = JsonRpcResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message: message.to_string(),
        }),
    };
    serde_json::to_string(&resp).ok()
}

fn tool_ok(res: IpcResult) -> (Option<Value>, Option<JsonRpcError>) {
    let text = serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string());
    let is_error = matches!(res, IpcResult::Error { .. });
    (
        Some(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error
        })),
        None,
    )
}

/// Runs the bounded stdio MCP server (caps every incoming line at 256 KiB, zero-copy UTF-8 decode).
pub fn run_stdio_mcp_server<F>(allow_mutations: bool, dispatch: F) -> anyhow::Result<()>
where
    F: Fn(IpcCommand) -> IpcResult,
{
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = std::io::stdout().lock();
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        let n = (&mut reader)
            .take((MAX_MCP_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_MCP_LINE_BYTES && !buf.ends_with(b"\n") {
            let mut drain = Vec::new();
            loop {
                drain.clear();
                let d = (&mut reader).take(8192).read_until(b'\n', &mut drain)?;
                if d == 0 || drain.ends_with(b"\n") {
                    break;
                }
            }
            if let Some(reply) = make_err_resp(
                Value::Null,
                -32600,
                "Incoming JSON-RPC frame exceeds 256 KiB hard limit",
            ) {
                writeln!(stdout, "{reply}")?;
                stdout.flush()?;
            }
            continue;
        }

        let line = match std::str::from_utf8(&buf) {
            Ok(s) => s,
            Err(_) => {
                if let Some(reply) =
                    make_err_resp(Value::Null, -32700, "Invalid UTF-8 in JSON-RPC request")
                {
                    writeln!(stdout, "{reply}")?;
                    stdout.flush()?;
                }
                continue;
            }
        };

        if let Some(reply) = handle_mcp_request_line(line, allow_mutations, &dispatch) {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
