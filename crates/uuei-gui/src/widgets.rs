//! Custom anti-aliased FlClash-inspired vector icons, Bento cards, smooth curved area
//! sparklines, animated toggle switches, segmented pill controls, and hero action orb.
//! Zero `unsafe` code and zero reliance on system emoji fonts.

use crate::theme::*;
use eframe::egui::{
    self, Color32, CornerRadius, Mesh, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2,
};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    Dashboard,
    Memory,
    Processes,
    ShadowRadar,
    Cleaner,
    DiskMap,
    Audit,
    Settings,
    Bolt,
    Shield,
    Activity,
    Update,
    Sliders,
}

/// Paints a crisp 18×18 geometric vector icon directly via `egui::Painter`.
pub fn paint_icon(painter: &egui::Painter, rect: Rect, kind: IconKind, color: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.5;
    let stroke = Stroke::new(1.75_f32, color);

    match kind {
        IconKind::Dashboard => {
            // 4-tile Bento grid icon matching FlClash Dashboard icon.
            let gap = r * 0.22;
            let cell = r * 0.72;
            let cr = CornerRadius::same(3);
            let tl = Rect::from_min_size(
                Pos2::new(c.x - gap * 0.5 - cell, c.y - gap * 0.5 - cell),
                Vec2::splat(cell),
            );
            let tr = Rect::from_min_size(
                Pos2::new(c.x + gap * 0.5, c.y - gap * 0.5 - cell),
                Vec2::splat(cell),
            );
            let bl = Rect::from_min_size(
                Pos2::new(c.x - gap * 0.5 - cell, c.y + gap * 0.5),
                Vec2::splat(cell),
            );
            let br = Rect::from_min_size(
                Pos2::new(c.x + gap * 0.5, c.y + gap * 0.5),
                Vec2::splat(cell),
            );
            painter.rect_filled(tl, cr, color);
            painter.rect_filled(tr, cr, color);
            painter.rect_filled(bl, cr, color);
            painter.rect_stroke(br, cr, Stroke::new(1.6_f32, color), StrokeKind::Inside);
        }
        IconKind::Memory | IconKind::Bolt => {
            // Crisp lightning bolt
            let pts = [
                Pos2::new(c.x + r * 0.12, c.y - r * 0.85),
                Pos2::new(c.x - r * 0.55, c.y + r * 0.08),
                Pos2::new(c.x - r * 0.02, c.y + r * 0.08),
                Pos2::new(c.x - r * 0.14, c.y + r * 0.85),
                Pos2::new(c.x + r * 0.55, c.y - r * 0.08),
                Pos2::new(c.x + r * 0.02, c.y - r * 0.08),
            ];
            painter.add(Shape::convex_polygon(
                vec![pts[0], pts[1], pts[2]],
                color,
                Stroke::NONE,
            ));
            painter.add(Shape::convex_polygon(
                vec![pts[3], pts[4], pts[5]],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([pts[1], pts[4]], Stroke::new(1.5_f32, color));
        }
        IconKind::Processes => {
            // 3 stacked horizontal layers
            let w = r * 1.45;
            for dy in [-r * 0.52, 0.0, r * 0.52] {
                let y = c.y + dy;
                painter.line_segment(
                    [Pos2::new(c.x - w * 0.5, y), Pos2::new(c.x + w * 0.5, y)],
                    Stroke::new(2.0_f32, color),
                );
            }
            painter.circle_filled(Pos2::new(c.x - w * 0.25, c.y - r * 0.52), 2.1, color);
            painter.circle_filled(Pos2::new(c.x + w * 0.22, c.y), 2.1, color);
            painter.circle_filled(Pos2::new(c.x - w * 0.05, c.y + r * 0.52), 2.1, color);
        }
        IconKind::ShadowRadar => {
            // Concentric radar rings + sweep line + target dot
            painter.circle_stroke(c, r * 0.82, Stroke::new(1.4_f32, color));
            painter.circle_stroke(
                c,
                r * 0.44,
                Stroke::new(1.2_f32, color.gamma_multiply(0.75)),
            );
            painter.line_segment([c, Pos2::new(c.x + r * 0.58, c.y - r * 0.58)], stroke);
            painter.circle_filled(c, 2.0, color);
        }
        IconKind::Cleaner => {
            // Clean 4-point sparkle + mini sparkle
            let big = |cx: f32, cy: f32, s: f32| {
                painter.line_segment(
                    [Pos2::new(cx, cy - s), Pos2::new(cx, cy + s)],
                    Stroke::new(2.0_f32, color),
                );
                painter.line_segment(
                    [Pos2::new(cx - s, cy), Pos2::new(cx + s, cy)],
                    Stroke::new(2.0_f32, color),
                );
                painter.circle_filled(Pos2::new(cx, cy), s * 0.36, color);
            };
            big(c.x - r * 0.14, c.y + r * 0.08, r * 0.68);
            big(c.x + r * 0.56, c.y - r * 0.52, r * 0.28);
        }
        IconKind::DiskMap => {
            // Bento treemap rectangles
            let box_rect = Rect::from_center_size(c, Vec2::splat(r * 1.62));
            painter.rect_stroke(box_rect, CornerRadius::same(3), stroke, StrokeKind::Inside);
            let mid_x = box_rect.left() + box_rect.width() * 0.54;
            let mid_y = box_rect.top() + box_rect.height() * 0.52;
            painter.line_segment(
                [
                    Pos2::new(mid_x, box_rect.top()),
                    Pos2::new(mid_x, box_rect.bottom()),
                ],
                Stroke::new(1.4_f32, color),
            );
            painter.line_segment(
                [Pos2::new(mid_x, mid_y), Pos2::new(box_rect.right(), mid_y)],
                Stroke::new(1.4_f32, color),
            );
        }
        IconKind::Audit => {
            // Document outline with 3 lines
            let doc = Rect::from_center_size(c, Vec2::new(r * 1.32, r * 1.64));
            painter.rect_stroke(doc, CornerRadius::same(3), stroke, StrokeKind::Inside);
            for (i, frac) in [0.30, 0.54, 0.76].iter().enumerate() {
                let y = doc.top() + doc.height() * frac;
                let right = if i == 2 {
                    doc.left() + doc.width() * 0.65
                } else {
                    doc.right() - 3.2
                };
                painter.line_segment(
                    [Pos2::new(doc.left() + 3.2, y), Pos2::new(right, y)],
                    Stroke::new(1.4_f32, color),
                );
            }
        }
        IconKind::Settings | IconKind::Sliders => {
            // Clean 2-bar settings sliders
            let w = r * 1.48;
            let y1 = c.y - r * 0.38;
            let y2 = c.y + r * 0.38;
            painter.line_segment(
                [Pos2::new(c.x - w * 0.5, y1), Pos2::new(c.x + w * 0.5, y1)],
                Stroke::new(1.6_f32, color),
            );
            painter.line_segment(
                [Pos2::new(c.x - w * 0.5, y2), Pos2::new(c.x + w * 0.5, y2)],
                Stroke::new(1.6_f32, color),
            );
            painter.circle_filled(Pos2::new(c.x + r * 0.24, y1), 2.7, color);
            painter.circle_filled(Pos2::new(c.x - r * 0.26, y2), 2.7, color);
        }
        IconKind::Shield => {
            let pts = vec![
                Pos2::new(c.x, c.y - r * 0.85),
                Pos2::new(c.x + r * 0.72, c.y - r * 0.52),
                Pos2::new(c.x + r * 0.58, c.y + r * 0.28),
                Pos2::new(c.x, c.y + r * 0.86),
                Pos2::new(c.x - r * 0.58, c.y + r * 0.28),
                Pos2::new(c.x - r * 0.72, c.y - r * 0.52),
            ];
            painter.add(Shape::closed_line(pts, stroke));
            painter.circle_filled(c, 2.0, color);
        }
        IconKind::Activity => {
            // Heartbeat / pulse line inside subtle rounded box (matches FlClash 状态 icon!)
            let box_rect = Rect::from_center_size(c, Vec2::new(r * 1.7, r * 1.4));
            painter.rect_stroke(
                box_rect,
                CornerRadius::same(4),
                Stroke::new(1.3_f32, color.gamma_multiply(0.8)),
                StrokeKind::Inside,
            );
            let pts = vec![
                Pos2::new(box_rect.left() + 2.5, c.y),
                Pos2::new(c.x - r * 0.25, c.y),
                Pos2::new(c.x - r * 0.08, c.y - r * 0.36),
                Pos2::new(c.x + r * 0.12, c.y + r * 0.36),
                Pos2::new(c.x + r * 0.28, c.y),
                Pos2::new(box_rect.right() - 2.5, c.y),
            ];
            painter.add(Shape::line(pts, Stroke::new(1.5_f32, color)));
        }
        IconKind::Update => {
            // Downward download arrow into tray
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - r * 0.72),
                    Pos2::new(c.x, c.y + r * 0.25),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.38, c.y - r * 0.08),
                    Pos2::new(c.x, c.y + r * 0.32),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.38, c.y - r * 0.08),
                    Pos2::new(c.x, c.y + r * 0.32),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.62, c.y + r * 0.68),
                    Pos2::new(c.x + r * 0.62, c.y + r * 0.68),
                ],
                stroke,
            );
        }
    }
}

/// Renders a crisp FlClash-style left-sidebar navigation item with rounded active pill & vector icon.
pub fn sidebar_nav_item(
    ui: &mut Ui,
    icon: IconKind,
    label: &str,
    selected: bool,
    badge_count: Option<usize>,
) -> Response {
    let desired = Vec2::new(ui.available_width(), 40.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let hovered = resp.hovered();

    let bg = if selected {
        BG_SUBCARD
    } else if hovered {
        Color32::from_rgba_unmultiplied(255, 255, 255, 10)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
    }
    if selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(11),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 14)),
            StrokeKind::Inside,
        );
    }

    let icon_color = if selected {
        ACCENT_BLUE
    } else if hovered {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    let text_color = if selected || hovered {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };

    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        Vec2::splat(16.0),
    );
    paint_icon(ui.painter(), icon_rect, icon, icon_color);

    ui.painter().text(
        Pos2::new(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.5),
        text_color,
    );

    if let Some(cnt) = badge_count {
        if cnt > 0 {
            let txt = if cnt > 99 {
                "99+".to_string()
            } else {
                cnt.to_string()
            };
            let pill_w = if cnt > 9 { 28.0 } else { 20.0 };
            let pill_rect = Rect::from_center_size(
                Pos2::new(rect.right() - 18.0, rect.center().y),
                Vec2::new(pill_w, 18.0),
            );
            ui.painter()
                .rect_filled(pill_rect, CornerRadius::same(9), AMBER_BG);
            ui.painter().text(
                pill_rect.center(),
                egui::Align2::CENTER_CENTER,
                txt,
                egui::FontId::proportional(10.5),
                AMBER,
            );
        }
    }

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Smooth animated FlClash / iOS-style pill toggle switch.
pub fn toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let desired = Vec2::new(44.0, 24.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let how_on = ui.ctx().animate_bool_responsive(resp.id, *on);
    let track_color = lerp_color(Color32::from_rgb(55, 62, 77), ACCENT_BLUE, how_on);
    let r = rect.height() * 0.5;
    ui.painter()
        .rect_filled(rect, CornerRadius::same(r as u8), track_color);

    let thumb_x = egui::lerp((rect.left() + r)..=(rect.right() - r), how_on);
    let thumb_center = Pos2::new(thumb_x, rect.center().y);
    ui.painter()
        .circle_filled(thumb_center, r - 3.0, Color32::from_rgb(248, 250, 252));

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Capsule status pill (e.g. `● 运行中`, `全部可用`, `安全可清`, `发现新版本`).
pub fn status_pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32, with_dot: bool) {
    let font = egui::FontId::proportional(11.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let dot_space = if with_dot { 12.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 18.0 + dot_space, 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());

    ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
    let mut text_x = rect.left() + 9.0;
    if with_dot {
        ui.painter()
            .circle_filled(Pos2::new(rect.left() + 11.0, rect.center().y), 3.3, fg);
        text_x += 10.0;
    }
    ui.painter().galley(
        Pos2::new(text_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
}

/// Clickable capsule pill button (used for update notification pill, elevation pill, etc.).
pub fn pill_button(
    ui: &mut Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    border: Color32,
    with_dot: bool,
) -> Response {
    let font = egui::FontId::proportional(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let dot_space = if with_dot { 12.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 22.0 + dot_space, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

    let eff_bg = if resp.hovered() { brighten(bg, 14) } else { bg };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(14), eff_bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    let mut text_x = rect.left() + 11.0;
    if with_dot {
        ui.painter()
            .circle_filled(Pos2::new(rect.left() + 12.0, rect.center().y), 3.5, fg);
        text_x += 10.0;
    }
    ui.painter().galley(
        Pos2::new(text_x, rect.center().y - galley.size().y * 0.5),
        galley,
        fg,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Prominent cobalt-blue primary CTA button.
pub fn primary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    styled_button(
        ui,
        label,
        enabled,
        ACCENT_BLUE,
        ACCENT_BLUE_HOVER,
        Color32::WHITE,
        Color32::TRANSPARENT,
        34.0,
    )
}

/// Clean elevated secondary button.
pub fn secondary_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    styled_button(
        ui,
        label,
        enabled,
        BG_SUBCARD,
        BG_HOVER,
        TEXT_PRIMARY,
        BORDER,
        34.0,
    )
}

/// Subtle red danger/cancel button.
pub fn danger_button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    styled_button(
        ui,
        label,
        enabled,
        RED_BG,
        Color32::from_rgb(80, 30, 36),
        RED,
        Color32::from_rgba_unmultiplied(239, 68, 68, 70),
        34.0,
    )
}

#[allow(clippy::too_many_arguments)]
fn styled_button(
    ui: &mut Ui,
    label: &str,
    enabled: bool,
    fill: Color32,
    hover_fill: Color32,
    fg: Color32,
    border: Color32,
    height: f32,
) -> Response {
    let font = egui::FontId::proportional(13.0);
    let text_color = if enabled { fg } else { TEXT_MUTED };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, text_color);
    let size = Vec2::new((galley.size().x + 28.0).max(86.0), height);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);

    let bg = if !enabled {
        Color32::from_rgb(28, 32, 42)
    } else if resp.hovered() {
        hover_fill
    } else {
        fill
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
    if border != Color32::TRANSPARENT {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
    }
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// FlClash-inspired segmented pill bar (e.g. `简易 | 专家` or `内存排行 | 可优化 | 全部`).
pub fn segmented_control<T: Copy + PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(BG_SUBCARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(3))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for &(val, text) in options {
                    let selected = *current == val;
                    let font = egui::FontId::proportional(12.5);
                    let fg = if selected {
                        Color32::WHITE
                    } else {
                        TEXT_SECONDARY
                    };
                    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
                    let size = Vec2::new((galley.size().x + 22.0).max(56.0), 28.0);
                    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

                    let bg = if selected {
                        ACCENT_BLUE
                    } else if resp.hovered() {
                        BG_HOVER
                    } else {
                        Color32::TRANSPARENT
                    };
                    if bg != Color32::TRANSPARENT {
                        ui.painter().rect_filled(rect, CornerRadius::same(9), bg);
                    }
                    ui.painter().galley(
                        Pos2::new(
                            rect.center().x - galley.size().x * 0.5,
                            rect.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        fg,
                    );
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !selected
                    {
                        *current = val;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Signature FlClash-inspired glowing cobalt-blue circular hero action button on Dashboard.
pub fn hero_action_orb(ui: &mut Ui, tooltip: &str) -> Response {
    let size = Vec2::splat(64.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let c = rect.center();
    let hovered = resp.hovered();

    // Soft glowing outer halo
    let halo_alpha = if hovered { 55 } else { 32 };
    ui.painter().circle_filled(
        c,
        32.0,
        Color32::from_rgba_unmultiplied(47, 124, 246, halo_alpha),
    );
    ui.painter().circle_filled(
        c,
        26.5,
        if hovered {
            ACCENT_BLUE_HOVER
        } else {
            ACCENT_BLUE
        },
    );

    // Crisp white lightning bolt in the center
    let icon_rect = Rect::from_center_size(c, Vec2::splat(22.0));
    paint_icon(ui.painter(), icon_rect, IconKind::Bolt, Color32::WHITE);

    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

/// Smooth Catmull-Rom area-filled sparkline chart matching FlClash's upload/download cards.
pub fn sparkline_area_chart(
    ui: &mut Ui,
    samples: &VecDeque<f32>,
    height: f32,
    accent: Color32,
    max_y: f32,
) {
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);

    // Subtle horizontal baseline
    painter.line_segment(
        [
            Pos2::new(rect.left(), rect.bottom() - 1.0),
            Pos2::new(rect.right(), rect.bottom() - 1.0),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 10)),
    );

    let vals: Vec<f32> = if samples.len() >= 2 {
        samples.iter().copied().collect()
    } else if samples.len() == 1 {
        vec![samples[0], samples[0]]
    } else {
        vec![0.0, 0.0]
    };

    let denom = max_y.max(1.0);
    let pad_top = 6.0;
    let pad_bottom = 3.0;
    let usable_h = (rect.height() - pad_top - pad_bottom).max(4.0);
    let step_x = rect.width() / (vals.len() - 1) as f32;

    let ctrl: Vec<Pos2> = vals
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = rect.left() + i as f32 * step_x;
            let norm = (v / denom).clamp(0.0, 1.0);
            let y = rect.bottom() - pad_bottom - norm * usable_h;
            Pos2::new(x, y)
        })
        .collect();

    // Subdivide with smooth Catmull-Rom spline so curve is silky like FlClash.
    let mut smooth = Vec::with_capacity(ctrl.len() * 4);
    for i in 0..ctrl.len() - 1 {
        let p0 = ctrl[i.saturating_sub(1)];
        let p1 = ctrl[i];
        let p2 = ctrl[i + 1];
        let p3 = ctrl[(i + 2).min(ctrl.len() - 1)];
        let segs = 4;
        for s in 0..segs {
            let t = s as f32 / segs as f32;
            let pt = catmull_rom(p0, p1, p2, p3, t);
            smooth.push(Pos2::new(
                pt.x.clamp(rect.left(), rect.right()),
                pt.y.clamp(rect.top() + 2.0, rect.bottom() - 1.0),
            ));
        }
    }
    if let Some(&last) = ctrl.last() {
        smooth.push(last);
    }

    // Translucent gradient area fill underneath curve via triangle strip Mesh.
    if smooth.len() >= 2 {
        let mut mesh = Mesh::default();
        let top_col = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 68);
        let bot_col = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 0);
        for (i, &p) in smooth.iter().enumerate() {
            let base = (i * 2) as u32;
            mesh.colored_vertex(p, top_col);
            mesh.colored_vertex(Pos2::new(p.x, rect.bottom()), bot_col);
            if i + 1 < smooth.len() {
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base + 1, base + 3, base + 2);
            }
        }
        painter.add(Shape::mesh(mesh));
        painter.add(Shape::line(smooth, Stroke::new(2.0_f32, accent)));
    }
}

fn catmull_rom(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let t2 = t * t;
    let t3 = t2 * t;
    let x = 0.5
        * ((2.0 * p1.x)
            + (-p0.x + p2.x) * t
            + (2.0 * p0.x - 5.0 * p1.x + 4.0 * p2.x - p3.x) * t2
            + (-p0.x + 3.0 * p1.x - 3.0 * p2.x + p3.x) * t3);
    let y = 0.5
        * ((2.0 * p1.y)
            + (-p0.y + p2.y) * t
            + (2.0 * p0.y - 5.0 * p1.y + 4.0 * p2.y - p3.y) * t2
            + (-p0.y + 3.0 * p1.y - 3.0 * p2.y + p3.y) * t3);
    Pos2::new(x, y)
}

/// FlClash-style rounded monogram square for process rows (`c` for chrome.exe, `n` for node.exe).
pub fn monogram_avatar(ui: &mut Ui, name: &str) {
    let letter = name
        .chars()
        .find(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .unwrap_or('•');
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(36, 41, 54));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letter.to_string(),
        egui::FontId::proportional(11.5),
        TEXT_SECONDARY,
    );
}

/// Sleek rounded progress bar with smooth cobalt gradient fill.
pub fn sleek_progress_bar(ui: &mut Ui, frac: f32, height: f32, fill: Color32) {
    let width = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let cr = CornerRadius::same((height * 0.5) as u8);
    ui.painter()
        .rect_filled(rect, cr, Color32::from_rgb(30, 35, 46));
    let clamped = frac.clamp(0.0, 1.0);
    if clamped > 0.005 {
        let fill_w = (rect.width() * clamped).max(height);
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w.min(rect.width()), height));
        ui.painter().rect_filled(fill_rect, cr, fill);
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn brighten(c: Color32, delta: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(
        c.r().saturating_add(delta),
        c.g().saturating_add(delta),
        c.b().saturating_add(delta),
        c.a(),
    )
}
