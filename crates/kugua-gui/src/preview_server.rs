//! Non-Windows zero-dependency local HTTP preview host serving the EXACT same embedded
//! `ui/dist` React Liquid Glass frontend + real Rust `GuiController` (`/api/rpc` & `/api/events`).
//! Used on Linux CI and developer hosts for live browser end-to-end verification without requiring
//! 300MB GTK/WebKit2GTK build toolchains.

use crate::assets::resolve_asset;
use crate::controller::{BackendBridge, GuiController, HostCallbacks};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

struct PreviewHostCallbacks {
    events: Mutex<VecDeque<Value>>,
}

impl PreviewHostCallbacks {
    fn new() -> Self {
        Self {
            events: Mutex::new(VecDeque::new()),
        }
    }

    fn drain_events(&self) -> Vec<Value> {
        let Ok(mut q) = self.events.lock() else {
            return Vec::new();
        };
        q.drain(..).collect()
    }
}

impl HostCallbacks for PreviewHostCallbacks {
    fn emit_event(&self, event: &str, payload: Value) {
        if let Ok(mut q) = self.events.lock() {
            if q.len() >= 256 {
                q.pop_front();
            }
            q.push_back(json!({
                "event": event,
                "payload": payload,
            }));
        }
    }

    fn pick_folder(&self, _title: Option<&str>) -> Option<String> {
        None
    }

    fn window_action(&self, _action: &str) {}
}

#[derive(Deserialize)]
struct HttpRpcReq {
    #[serde(default)]
    method: String,
    #[serde(default)]
    params: Value,
}

pub fn run(backend: BackendBridge, port: u16) -> anyhow::Result<()> {
    let host = Arc::new(PreviewHostCallbacks::new());
    let host_dyn: Arc<dyn HostCallbacks> = host.clone();
    let controller = GuiController::new(backend, host_dyn);

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)?;
    tracing::info!(
        "KuguaGC v{} preview server listening on http://{addr}",
        env!("CARGO_PKG_VERSION")
    );
    println!(
        "KuguaGC v{} UI running at http://{addr}",
        env!("CARGO_PKG_VERSION")
    );

    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let ctrl = Arc::clone(&controller);
        let h = Arc::clone(&host);
        let _ = std::thread::Builder::new()
            .name("kugua-http-req".to_string())
            .spawn(move || {
                let _ = handle_connection(stream, &ctrl, &h);
            });
    }

    controller.shutdown();
    Ok(())
}

fn handle_connection(
    mut stream: TcpStream,
    ctrl: &Arc<GuiController>,
    host: &PreviewHostCallbacks,
) -> anyhow::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_path = parts.next().unwrap_or("/");

    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_length.min(8 * 1024 * 1024)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }

    if method == "POST" && raw_path == "/api/rpc" {
        let parsed: Result<HttpRpcReq, _> = serde_json::from_slice(&body);
        let payload = match parsed {
            Ok(req) => match ctrl.handle_rpc(&req.method, req.params) {
                Ok(data) => json!({ "ok": true, "data": data }),
                Err(err) => json!({ "ok": false, "error": err }),
            },
            Err(e) => json!({ "ok": false, "error": format!("Invalid JSON body: {e}") }),
        };
        let bytes = serde_json::to_vec(&payload)?;
        write_http(&mut stream, 200, "application/json", &bytes)?;
        return Ok(());
    }

    if method == "GET" && raw_path == "/api/events" {
        let events = host.drain_events();
        let bytes = serde_json::to_vec(&events)?;
        write_http(&mut stream, 200, "application/json", &bytes)?;
        return Ok(());
    }

    match resolve_asset(raw_path) {
        Some((bytes, mime)) => write_http(&mut stream, 200, &mime, &bytes)?,
        None => write_http(&mut stream, 404, "text/plain; charset=utf-8", b"Not Found")?,
    }
    Ok(())
}

fn write_http(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
) -> anyhow::Result<()> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}
