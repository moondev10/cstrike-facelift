//! The controls' icons (`resource/icon_*.tga`) drawn anew in CS2's style, each the size of the
//! game's own so the controls lay out as they do: CS2's tick box and radio (`.TickBox`,
//! `.RadioBox`: a light rounded outline, filled `blueColor` when selected), thin chevrons for
//! the arrows, line glyphs for the frame buttons; the title bars' Steam logo is CS2's
//! ([`title`]).

use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// The outlines and glyphs (`baseText`, a little brighter).
const LIGHT: [u8; 4] = [220, 220, 220, 255];
/// `blueColor`.
const BLUE: [u8; 4] = [50, 129, 172, 255];
/// `selectedNavColor`.
const NAV: [u8; 4] = [130, 216, 255, 255];
/// The resize grip.
const GRIP: [u8; 4] = [110, 110, 110, 255];

/// An icon: its name under `resource/`, its size, how it is drawn.
type Icon = (&'static str, u32, u32, fn(&mut Pixmap));

/// Every icon as `(game path, TGA file)`.
pub fn all() -> Vec<(String, Vec<u8>)> {
    let icons: [Icon; 13] = [
        ("icon_checked", 21, 21, checked),
        ("icon_emptybox", 21, 21, empty_box),
        ("icon_radiosel", 21, 21, radio_selected),
        ("icon_radiounsel", 21, 21, radio),
        ("icon_up", 9, 6, |p| chevron(p, &[(1.5, 4.5), (4.5, 1.5), (7.5, 4.5)])),
        ("icon_down", 9, 6, |p| chevron(p, &[(1.5, 1.5), (4.5, 4.5), (7.5, 1.5)])),
        ("icon_down_default", 9, 6, |p| chevron(p, &[(1.5, 1.5), (4.5, 4.5), (7.5, 1.5)])),
        ("icon_left", 13, 13, |p| chevron(p, &[(8.0, 3.0), (4.5, 6.5), (8.0, 10.0)])),
        ("icon_right", 13, 13, |p| chevron(p, &[(5.0, 3.0), (8.5, 6.5), (5.0, 10.0)])),
        ("icon_close", 16, 16, close),
        ("icon_minimize", 15, 15, |p| chevron(p, &[(3.5, 10.5), (11.5, 10.5)])),
        ("icon_maximize", 15, 15, maximize),
        ("icon_resizer", 14, 14, resizer),
    ];
    icons
        .into_iter()
        .filter_map(|(name, w, h, draw)| {
            let mut p = Pixmap::new(w, h)?;
            draw(&mut p);
            Some((format!("resource/{name}.tga"), tga(&p)))
        })
        .collect()
}

/// CS2's Steam logo, for the title bars' icon.
pub const TITLE_LOGO: &str = "panorama/images/icons/ui/steam_logo_white.vsvg";
/// The title bars' icon size (the game's `icon_steam`).
pub const TITLE_SIZE: u32 = 16;
/// An inactive window's logo, of the active one's.
const TITLE_DIM: u16 = 128;

/// The title bars' icons from `logo` (premultiplied, [`TITLE_SIZE`]²): as it is in the active
/// window, dimmed in an inactive one.
pub fn title(logo: &Pixmap) -> Vec<(String, Vec<u8>)> {
    let mut dim = logo.clone();
    for c in dim.data_mut() {
        *c = (u16::from(*c) * TITLE_DIM / 255) as u8;
    }
    vec![("resource/icon_steam.tga".to_owned(), tga(logo)), ("resource/icon_steam_disabled.tga".to_owned(), tga(&dim))]
}

fn paint(c: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

fn stroke(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() }
}

/// A rounded rect path (`x0 y0 x1 y1`, corner radius `r`).
fn round_rect(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Option<tiny_skia::Path> {
    // The cubic's control distance for a quarter circle.
    let k = r * 0.552_284_8;
    let mut b = PathBuilder::new();
    b.move_to(x0 + r, y0);
    b.line_to(x1 - r, y0);
    b.cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r);
    b.line_to(x1, y1 - r);
    b.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    b.line_to(x0 + r, y1);
    b.cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r);
    b.line_to(x0, y0 + r);
    b.cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0);
    b.close();
    b.finish()
}

/// The tick box: 14 px, a 1.5 px outline, radius 2.
fn tick_box(p: &mut Pixmap, fill: Option<[u8; 4]>) {
    let Some(path) = round_rect(3.5, 3.5, 17.5, 17.5, 2.0) else { return };
    if let Some(c) = fill {
        p.fill_path(&path, &paint(c), FillRule::Winding, Transform::identity(), None);
    }
    p.stroke_path(&path, &paint(LIGHT), &stroke(1.5), Transform::identity(), None);
}

fn checked(p: &mut Pixmap) {
    tick_box(p, Some(BLUE));
    chevron_in(p, &[(6.5, 10.5), (9.5, 13.5), (14.5, 7.5)], [255, 255, 255, 255], 2.0);
}

fn empty_box(p: &mut Pixmap) {
    tick_box(p, Some([0, 0, 0, 64]));
}

fn radio(p: &mut Pixmap) {
    if let Some(path) = PathBuilder::from_circle(10.5, 10.5, 7.0) {
        p.fill_path(&path, &paint([0, 0, 0, 64]), FillRule::Winding, Transform::identity(), None);
        p.stroke_path(&path, &paint(LIGHT), &stroke(1.5), Transform::identity(), None);
    }
}

fn radio_selected(p: &mut Pixmap) {
    radio(p);
    if let Some(dot) = PathBuilder::from_circle(10.5, 10.5, 3.5) {
        p.fill_path(&dot, &paint(NAV), FillRule::Winding, Transform::identity(), None);
    }
}

/// An open polyline in the glyph colour, 1.5 px.
fn chevron(p: &mut Pixmap, points: &[(f32, f32)]) {
    chevron_in(p, points, LIGHT, 1.5);
}

fn chevron_in(p: &mut Pixmap, points: &[(f32, f32)], c: [u8; 4], width: f32) {
    let Some(&(x, y)) = points.first() else { return };
    let mut b = PathBuilder::new();
    b.move_to(x, y);
    for &(x, y) in &points[1..] {
        b.line_to(x, y);
    }
    if let Some(path) = b.finish() {
        p.stroke_path(&path, &paint(c), &stroke(width), Transform::identity(), None);
    }
}

fn close(p: &mut Pixmap) {
    chevron(p, &[(4.5, 4.5), (11.5, 11.5)]);
    chevron(p, &[(11.5, 4.5), (4.5, 11.5)]);
}

fn maximize(p: &mut Pixmap) {
    if let Some(path) = round_rect(3.5, 3.5, 11.5, 11.5, 1.0) {
        p.stroke_path(&path, &paint(LIGHT), &stroke(1.2), Transform::identity(), None);
    }
}

/// Three diagonal strokes in the bottom-right corner.
fn resizer(p: &mut Pixmap) {
    for d in [4.0, 7.5, 11.0] {
        chevron_in(p, &[(12.5 - d, 12.5), (12.5, 12.5 - d)], GRIP, 1.2);
    }
}

/// An uncompressed 32-bit TGA (bottom-up rows, straight alpha, BGRA).
fn tga(p: &Pixmap) -> Vec<u8> {
    let (w, h) = (p.width(), p.height());
    let mut out = Vec::with_capacity(18 + (w * h * 4) as usize);
    out.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    out.extend_from_slice(&[32, 8]);
    let pixels = p.pixels();
    for y in (0..h).rev() {
        for x in 0..w {
            let c = pixels[(y * w + x) as usize].demultiply();
            out.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(tga: &[u8]) -> (u16, u16, u8, u8) {
        (u16::from_le_bytes([tga[12], tga[13]]), u16::from_le_bytes([tga[14], tga[15]]), tga[16], tga[17])
    }

    /// The pixel at `(x, y)` from the top, BGRA.
    fn pixel(tga: &[u8], x: usize, y: usize) -> [u8; 4] {
        let (w, h, ..) = header(tga);
        let row = h as usize - 1 - y;
        let i = 18 + (row * w as usize + x) * 4;
        [tga[i], tga[i + 1], tga[i + 2], tga[i + 3]]
    }

    fn icon(name: &str) -> Vec<u8> {
        all().into_iter().find(|(n, _)| n == &format!("resource/{name}.tga")).map(|(_, d)| d).unwrap()
    }

    #[test]
    fn the_icons_keep_the_games_sizes() {
        let sizes: Vec<_> = all().iter().map(|(n, d)| (n.clone(), header(d))).collect();
        assert_eq!(sizes.len(), 13);
        for (name, w, h) in [("icon_checked", 21, 21), ("icon_up", 9, 6), ("icon_left", 13, 13), ("icon_close", 16, 16), ("icon_resizer", 14, 14)] {
            let (_, hd) = sizes.iter().find(|(n, _)| n == &format!("resource/{name}.tga")).unwrap();
            assert_eq!(*hd, (w, h, 32, 8), "{name}");
        }
    }

    #[test]
    fn the_checked_box_is_blue_inside_and_clear_outside_and_rows_run_bottom_up() {
        let t = icon("icon_checked");
        assert_eq!(pixel(&t, 0, 0)[3], 0);
        // Inside the box off the tick: blueColor, opaque.
        assert_eq!(pixel(&t, 6, 6), [172, 129, 50, 255]);
        let e = icon("icon_emptybox");
        assert_eq!(pixel(&e, 6, 6), [0, 0, 0, 64]);
        // The down arrow's point is at its bottom.
        let d = icon("icon_down");
        assert!(pixel(&d, 4, 4)[3] > 128 && pixel(&d, 4, 1)[3] < 64);
    }

    #[test]
    fn an_inactive_windows_logo_is_dimmed() {
        let mut logo = Pixmap::new(TITLE_SIZE, TITLE_SIZE).unwrap();
        logo.fill(tiny_skia::Color::WHITE);
        let icons = title(&logo);
        let names: Vec<&str> = icons.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["resource/icon_steam.tga", "resource/icon_steam_disabled.tga"]);
        assert_eq!(pixel(&icons[0].1, 3, 3), [255, 255, 255, 255]);
        // White at half alpha, not grey: the dimming scales the premultiplied channels alike.
        assert_eq!(pixel(&icons[1].1, 3, 3), [255, 255, 255, 128]);
    }
}
