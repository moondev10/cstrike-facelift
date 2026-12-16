//! The launcher's motion: hovers and presses eased in and out, and what plays while the game
//! starts (the window darkening, a crosshair closing on its mark, the words, then black).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Id, Rect, Stroke, emath::easing, pos2, vec2};

/// How long a hover takes to come or go, and a press.
const HOVER: f32 = 0.16;
const PRESS: f32 = 0.07;
/// The launch's length in seconds: the window closes at its end.
pub const LAUNCH: f32 = 2.0;
/// How long the window takes to come in, and the settings.
pub const INTRO: f32 = 0.9;
pub const PAGE: f32 = 0.28;

/// How far a hover over `id` has come (0 to 1), eased.
pub fn hover(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    ctx.animate_bool_with_time_and_easing(id.with("hover"), on, HOVER, easing::cubic_out)
}

/// How far a press of `id` has come (0 to 1).
pub fn press(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    ctx.animate_bool_with_time_and_easing(id.with("press"), on, PRESS, easing::quadratic_out)
}

/// Where `t` is between `from` and `to`: 0 before, 1 after.
pub fn span(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0.0, 1.0)
}

/// `a` to `b` by `t`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// What covers the window `t` seconds into the launch, in `accent`; `what` (where the game
/// goes) under the words in `muted`.
pub fn launch(painter: &egui::Painter, full: Rect, t: f32, what: &str, accent: Color32, muted: Color32) {
    painter.rect_filled(full, 0, Color32::from_black_alpha((span(t, 0.0, 0.5) * 150.0) as u8));
    let centre = full.center() - vec2(0.0, 36.0);
    let shown = span(t, 0.1, 0.4);
    // The crosshair closes in, turning from an x to a +, and locks white, cooling to the accent.
    let close = easing::cubic_out(span(t, 0.1, 0.85));
    let lock = span(t, 0.85, 1.3);
    let color = if t < 0.85 { accent } else { mix(Color32::WHITE, accent, lock) }.gamma_multiply(shown);
    let gap = egui::lerp(84.0..=8.0, close);
    let turn = (1.0 - close) * FRAC_PI_4;
    for k in 0..4 {
        let angle = turn + k as f32 * FRAC_PI_2;
        let dir = vec2(angle.cos(), angle.sin());
        painter.line_segment([centre + dir * gap, centre + dir * (gap + 18.0)], Stroke::new(3.0, color));
    }
    painter.circle_filled(centre, 2.0, color.gamma_multiply(span(t, 0.8, 0.9)));
    // The words, their letters drawing together.
    let words = easing::cubic_out(span(t, 0.35, 1.0));
    let spacing = egui::lerp(22.0..=7.0, words);
    let format = egui::TextFormat { font_id: FontId::new(30.0, FontFamily::Name("black".into())), color: Color32::WHITE.gamma_multiply(words), extra_letter_spacing: spacing, ..Default::default() };
    let galley = painter.layout_job(egui::text::LayoutJob::single_section("LAUNCHING".to_owned(), format));
    // The spacing follows the last letter too: the words centred without it.
    painter.galley(pos2(centre.x - (galley.size().x - spacing) / 2.0, centre.y + 96.0), galley, Color32::WHITE);
    painter.text(pos2(centre.x, centre.y + 142.0), Align2::CENTER_TOP, what, FontId::proportional(14.0), muted.gamma_multiply(span(t, 0.6, 1.1)));
    // Then black, and the window closes.
    painter.rect_filled(full, 0, Color32::from_black_alpha((span(t, 1.55, LAUNCH) * 255.0) as u8));
}
