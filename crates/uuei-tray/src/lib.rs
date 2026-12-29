#![forbid(unsafe_code)]
//! `uuei-tray`: Ultra-lightweight native Windows system tray controller for UueiPulse by uuei.
//! Decodes embedded brand `.ico` assets (PNG-in-ICO), handles tray left-click/double-click +
//! context menu events with instant wakeup callbacks, and updates localized menus dynamically.

use uuei_domain::i18n::strings;
use uuei_domain::types::Language;

const TRAY_ICO_BYTES: &[u8] = include_bytes!("../../../assets/tray-dark.ico");
const APP_ICO_BYTES: &[u8] = include_bytes!("../../../assets/uuei-pulse.ico");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    OpenGui,
    QuickGentleTrim,
    ToggleEcoQoS,
    ExitAndRestore,
}

/// Decodes a PNG-encoded entry of the preferred width (or largest available) from an `.ico` buffer
/// into `(rgba_bytes, width, height)` using zero `unsafe` code.
pub fn decode_ico_png_rgba(ico_bytes: &[u8], preferred_size: u32) -> Option<(Vec<u8>, u32, u32)> {
    if ico_bytes.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico_bytes[0], ico_bytes[1]]);
    let img_type = u16::from_le_bytes([ico_bytes[2], ico_bytes[3]]);
    let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
    if reserved != 0 || img_type != 1 || count == 0 || ico_bytes.len() < 6 + count * 16 {
        return None;
    }

    let mut best_slice: Option<&[u8]> = None;
    let mut best_diff = u32::MAX;

    for i in 0..count {
        let off = 6 + i * 16;
        let w = if ico_bytes[off] == 0 {
            256u32
        } else {
            ico_bytes[off] as u32
        };
        let bytes_in_res = u32::from_le_bytes([
            ico_bytes[off + 8],
            ico_bytes[off + 9],
            ico_bytes[off + 10],
            ico_bytes[off + 11],
        ]) as usize;
        let img_offset = u32::from_le_bytes([
            ico_bytes[off + 12],
            ico_bytes[off + 13],
            ico_bytes[off + 14],
            ico_bytes[off + 15],
        ]) as usize;

        let Some(end) = img_offset.checked_add(bytes_in_res) else {
            continue;
        };
        if end > ico_bytes.len() || bytes_in_res < 8 {
            continue;
        }
        let slice = &ico_bytes[img_offset..end];
        // PNG magic header
        if &slice[0..8] != b"\x89PNG\r\n\x1a\n" {
            continue;
        }
        let diff = w.abs_diff(preferred_size);
        if diff < best_diff {
            best_diff = diff;
            best_slice = Some(slice);
        }
    }

    let png_slice = best_slice?;
    let mut decoder = png::Decoder::new(png_slice);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];

    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in bytes.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in bytes.chunks_exact(2) {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in bytes {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => return None,
    };

    Some((rgba, info.width, info.height))
}

/// Decodes the embedded UueiPulse application icon (64x64) for native window/taskbar branding.
pub fn decode_app_window_icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    decode_ico_png_rgba(APP_ICO_BYTES, 64)
}

/// Decodes a high-resolution (128x128) RGBA brand avatar for the GUI top bar & About dialog.
pub fn decode_brand_avatar_rgba() -> Option<(Vec<u8>, u32, u32)> {
    decode_ico_png_rgba(APP_ICO_BYTES, 128)
}

/// Decodes the embedded UueiPulse tray icon (32x32) with procedural fallback.
pub fn decode_tray_icon_rgba() -> (Vec<u8>, u32, u32) {
    decode_ico_png_rgba(TRAY_ICO_BYTES, 32)
        .unwrap_or_else(|| (generate_fallback_rgba_icon(), 32, 32))
}

fn generate_fallback_rgba_icon() -> Vec<u8> {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let border = x < 3 || x >= size - 3 || y < 3 || y >= size - 3;
            let is_u = (((7..=10).contains(&x) || (21..=24).contains(&x)) && (7..=22).contains(&y))
                || ((20..=24).contains(&y) && (7..=24).contains(&x));
            let is_pulse = y == 15 && (4..=27).contains(&x);
            if is_pulse {
                rgba[idx..idx + 4].copy_from_slice(&[167, 243, 208, 255]);
            } else if is_u {
                rgba[idx..idx + 4].copy_from_slice(&[56, 189, 248, 255]);
            } else if !border {
                rgba[idx..idx + 4].copy_from_slice(&[15, 23, 42, 245]);
            }
        }
    }
    rgba
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::{decode_tray_icon_rgba, TrayAction};
    use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use std::sync::mpsc::{self, Receiver};
    use std::sync::Arc;
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };
    use uuei_domain::i18n::strings;
    use uuei_domain::types::Language;

    pub struct NativeTray {
        tray: TrayIcon,
        item_open: MenuItem,
        item_trim: MenuItem,
        item_eco: MenuItem,
        item_exit: MenuItem,
        action_rx: Receiver<TrayAction>,
    }

    impl NativeTray {
        pub fn new(
            lang: Language,
            on_event: Option<Arc<dyn Fn() + Send + Sync>>,
        ) -> anyhow::Result<Self> {
            let s = strings(lang);
            let item_open = MenuItem::new(s.tray_open_gui, true, None);
            let item_trim = MenuItem::new(s.tray_quick_trim, true, None);
            let item_eco = MenuItem::new(s.tray_toggle_eco, true, None);
            let item_exit = MenuItem::new(s.tray_exit_restore, true, None);

            let id_open = item_open.id().clone();
            let id_trim = item_trim.id().clone();
            let id_eco = item_eco.id().clone();
            let id_exit = item_exit.id().clone();

            let menu = Menu::new();
            menu.append(&item_open)?;
            menu.append(&item_trim)?;
            menu.append(&item_eco)?;
            menu.append(&PredefinedMenuItem::separator())?;
            menu.append(&item_exit)?;

            let (rgba, w, h) = decode_tray_icon_rgba();
            let icon = Icon::from_rgba(rgba, w, h)
                .or_else(|_| Icon::from_resource(1, Some((32, 32))))
                .or_else(|_| Icon::from_rgba([56, 189, 248, 255].repeat(16 * 16), 16, 16))?;

            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(s.app_title)
                .with_icon(icon)
                .build()?;

            let (tx, rx) = mpsc::channel::<TrayAction>();

            let menu_tx = tx.clone();
            let menu_wake = on_event.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                let act = if ev.id == id_open {
                    Some(TrayAction::OpenGui)
                } else if ev.id == id_trim {
                    Some(TrayAction::QuickGentleTrim)
                } else if ev.id == id_eco {
                    Some(TrayAction::ToggleEcoQoS)
                } else if ev.id == id_exit {
                    Some(TrayAction::ExitAndRestore)
                } else {
                    None
                };
                if let Some(a) = act {
                    let _ = menu_tx.send(a);
                    if let Some(ref wake) = menu_wake {
                        wake();
                    }
                }
            }));

            let click_tx = tx;
            let click_wake = on_event;
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
                let open = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if open {
                    let _ = click_tx.send(TrayAction::OpenGui);
                    if let Some(ref wake) = click_wake {
                        wake();
                    }
                }
            }));

            Ok(Self {
                tray,
                item_open,
                item_trim,
                item_eco,
                item_exit,
                action_rx: rx,
            })
        }

        pub fn set_language(&mut self, lang: Language) {
            let s = strings(lang);
            self.item_open.set_text(s.tray_open_gui);
            self.item_trim.set_text(s.tray_quick_trim);
            self.item_eco.set_text(s.tray_toggle_eco);
            self.item_exit.set_text(s.tray_exit_restore);
            let _ = self.tray.set_tooltip(Some(s.app_title));
        }

        pub fn update_tooltip(&self, ram_percent: u32, shadow_count: usize, lang: Language) {
            let tip = match lang {
                Language::ZhCn => {
                    format!("UueiPulse (uuei) | 内存: {ram_percent}% | AI 影子进程: {shadow_count}")
                }
                Language::EnUs => {
                    format!("UueiPulse (uuei) | RAM: {ram_percent}% | AI Shadows: {shadow_count}")
                }
            };
            let _ = self.tray.set_tooltip(Some(tip));
        }

        pub fn is_real_tray(&self) -> bool {
            true
        }

        pub fn poll_action(&self) -> Option<TrayAction> {
            self.action_rx.try_recv().ok()
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod stub_impl {
    use super::TrayAction;
    use std::sync::Arc;
    use uuei_domain::i18n::strings;
    use uuei_domain::types::Language;

    pub struct NativeTray {
        last_tooltip: std::sync::Mutex<String>,
    }

    impl NativeTray {
        pub fn new(
            lang: Language,
            _on_event: Option<Arc<dyn Fn() + Send + Sync>>,
        ) -> anyhow::Result<Self> {
            Ok(Self {
                last_tooltip: std::sync::Mutex::new(strings(lang).app_title.to_string()),
            })
        }

        pub fn is_real_tray(&self) -> bool {
            false
        }

        pub fn set_language(&mut self, lang: Language) {
            if let Ok(mut guard) = self.last_tooltip.lock() {
                *guard = strings(lang).app_title.to_string();
            }
        }

        pub fn update_tooltip(&self, ram_percent: u32, shadow_count: usize, lang: Language) {
            let tip = match lang {
                Language::ZhCn => {
                    format!("UueiPulse (uuei) | 内存: {ram_percent}% | AI 影子进程: {shadow_count}")
                }
                Language::EnUs => {
                    format!("UueiPulse (uuei) | RAM: {ram_percent}% | AI Shadows: {shadow_count}")
                }
            };
            if let Ok(mut guard) = self.last_tooltip.lock() {
                *guard = tip;
            }
        }

        pub fn poll_action(&self) -> Option<TrayAction> {
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub use stub_impl::NativeTray;
#[cfg(target_os = "windows")]
pub use win_impl::NativeTray;

pub fn format_tray_menu_preview(lang: Language) -> Vec<&'static str> {
    let s = strings(lang);
    vec![
        s.tray_open_gui,
        s.tray_quick_trim,
        s.tray_toggle_eco,
        s.tray_exit_restore,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_embedded_brand_ico_assets_to_rgba() {
        let (tray_rgba, tw, th) = decode_tray_icon_rgba();
        assert_eq!((tw, th), (32, 32));
        assert_eq!(tray_rgba.len(), 32 * 32 * 4);

        let (app_rgba, aw, ah) = decode_app_window_icon_rgba().expect("app icon PNG-in-ICO");
        assert_eq!((aw, ah), (64, 64));
        assert_eq!(app_rgba.len(), 64 * 64 * 4);

        let (av_rgba, vw, vh) = decode_brand_avatar_rgba().expect("brand avatar PNG-in-ICO");
        assert_eq!((vw, vh), (128, 128));
        assert_eq!(av_rgba.len(), 128 * 128 * 4);
    }
}
