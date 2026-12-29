#![forbid(unsafe_code)]
//! `uuei-gui`: Native Windows WebView2 Liquid Glass desktop interface for UueiPulse by uuei.
//! Keeps 100% of the zero-`unsafe` Rust kernel (`uuei-domain`, `uuei-ipc`, `uuei-service`,
//! `uuei-tray`) while embedding the React 19 + Motion + NumberFlow + dnd-kit + Liquid Glass UI
//! inside a single self-contained executable via `rust-embed`.

pub mod assets;
pub mod controller;

#[cfg(not(target_os = "windows"))]
pub mod preview_server;
#[cfg(target_os = "windows")]
pub mod win_app;

pub use controller::{BackendBridge, GuiController, HostCallbacks};

pub fn run_app(
    backend: BackendBridge,
    start_minimized: bool,
    preview_port: u16,
) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        let _ = preview_port;
        win_app::run(backend, start_minimized)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = start_minimized;
        preview_server::run(backend, preview_port)
    }
}

#[cfg(test)]
mod tests {
    use super::assets::resolve_asset;

    #[test]
    fn embedded_react_dist_contains_index_and_avatar() {
        let (html, mime) = resolve_asset("/").expect("embedded index.html must exist");
        assert!(mime.starts_with("text/html"));
        let text = String::from_utf8_lossy(&html);
        assert!(
            text.contains("UueiPulse"),
            "index.html must contain UueiPulse title"
        );

        let (png, png_mime) = resolve_asset("/avatar.png").expect("embedded avatar.png must exist");
        assert_eq!(png_mime, "image/png");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        assert!(resolve_asset("/../../etc/passwd").is_none());
    }
}
