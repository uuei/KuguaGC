//! FlClash-inspired obsidian dark design tokens and `egui` 0.31 theme configuration.
//! Locks dark visuals explicitly via `set_theme(Theme::Dark)` + `set_visuals_of(Theme::Dark, ...)`
//! so Windows Light Mode never overrides the canvas into glaring white.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle};

pub const BG_CANVAS: Color32 = Color32::from_rgb(13, 15, 20); // #0D0F14
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(20, 22, 28); // #14161C
pub const BG_CARD: Color32 = Color32::from_rgb(24, 27, 34); // #181B22
pub const BG_SUBCARD: Color32 = Color32::from_rgb(31, 35, 45); // #1F232D
pub const BG_HOVER: Color32 = Color32::from_rgb(38, 43, 56); // #262B38
pub const BG_INPUT: Color32 = Color32::from_rgb(17, 20, 27); // #11141B

pub const BORDER: Color32 = Color32::from_rgb(37, 42, 54); // #252A36
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(30, 34, 44); // #1E222C
pub const BORDER_STRONG: Color32 = Color32::from_rgb(52, 60, 78); // #343C4E

pub const ACCENT_BLUE: Color32 = Color32::from_rgb(47, 124, 246); // #2F7CF6
pub const ACCENT_BLUE_HOVER: Color32 = Color32::from_rgb(68, 141, 252); // #448DFC
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248); // #38BDF8

pub const GREEN: Color32 = Color32::from_rgb(34, 197, 94); // #22C55E
pub const GREEN_BG: Color32 = Color32::from_rgb(18, 51, 34); // #123322
pub const AMBER: Color32 = Color32::from_rgb(245, 158, 11); // #F59E0B
pub const AMBER_BG: Color32 = Color32::from_rgb(51, 37, 16); // #332510
pub const RED: Color32 = Color32::from_rgb(239, 68, 68); // #EF4444
pub const RED_BG: Color32 = Color32::from_rgb(53, 22, 26); // #35161A

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249); // #F1F5F9
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(148, 163, 184); // #94A3B8
pub const TEXT_MUTED: Color32 = Color32::from_rgb(100, 116, 139); // #64748B

pub fn apply_flclash_dark_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();

    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.window_fill = BG_CARD;
    visuals.panel_fill = BG_CANVAS;
    visuals.faint_bg_color = BG_SUBCARD;
    visuals.extreme_bg_color = BG_INPUT;
    visuals.code_bg_color = BG_INPUT;
    visuals.window_corner_radius = CornerRadius::same(16);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.menu_corner_radius = CornerRadius::same(12);

    visuals.selection.bg_fill = ACCENT_BLUE;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SUBCARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);

    visuals.widgets.inactive.bg_fill = BG_SUBCARD;
    visuals.widgets.inactive.weak_bg_fill = BG_SUBCARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);

    visuals.widgets.active.bg_fill = ACCENT_BLUE;
    visuals.widgets.active.weak_bg_fill = ACCENT_BLUE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE_HOVER);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);

    visuals.widgets.open.bg_fill = BG_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.open.corner_radius = CornerRadius::same(10);

    visuals.hyperlink_color = ACCENT_CYAN;
    visuals.warn_fg_color = AMBER;
    visuals.error_fg_color = RED;
    visuals.striped = false;

    // Lock Dark theme preference explicitly so Windows Light Mode never overrides visuals!
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));

    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        style.spacing.window_margin = Margin::same(16);
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.scroll.floating = true;
        style.spacing.slider_width = 180.0;

        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(22.0, FontFamily::Proportional),
        );
        style
            .text_styles
            .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        );
    });
}

pub fn bento_card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(16))
}

pub fn sub_tile_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SUBCARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(12, 10))
}

pub fn sidebar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_SIDEBAR)
        .stroke(Stroke::NONE)
        .inner_margin(Margin::symmetric(10, 12))
}
