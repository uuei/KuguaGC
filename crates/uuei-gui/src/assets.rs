//! Embedded static frontend assets built from `ui/dist/` via `rust-embed`.
//! Single-binary packaging: `UueiPulse.exe` carries 100% of HTML/CSS/JS/PNG assets inside.

use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../ui/dist"]
pub struct UiAssets;

/// Resolves an HTTP/custom-protocol URI path to `(bytes, mime_type)`.
/// Sanitizes path traversal (`..`) and falls back to `index.html` for SPA root routes.
pub fn resolve_asset(raw_path: &str) -> Option<(Vec<u8>, String)> {
    let trimmed = raw_path
        .split('?')
        .next()
        .unwrap_or("")
        .trim_start_matches('/');

    if trimmed.contains("..") {
        return None;
    }

    let lookup = if trimmed.is_empty() {
        "index.html"
    } else {
        trimmed
    };

    if let Some(file) = UiAssets::get(lookup) {
        let mime = mime_guess::from_path(lookup)
            .first_or_octet_stream()
            .essence_str()
            .to_string();
        return Some((file.data.into_owned(), mime));
    }

    // SPA route fallback only when no file extension was requested.
    if !lookup.contains('.') {
        if let Some(index) = UiAssets::get("index.html") {
            return Some((
                index.data.into_owned(),
                "text/html; charset=utf-8".to_string(),
            ));
        }
    }

    None
}
