//! CS2's radar (`CSGOHudRadar`, `hudradar.vxml`): the map, the teammates and the bomb around
//! the local player, turned with the view (CS2's `cl_radar_rotate 1`). CS2's panel code draws
//! its own maps' radar images; here the original's overview (`overviews/<map>.bmp`, placed by
//! its `.txt`) is drawn into the map panel's image. The players' icons are the layout's
//! `PlayerIconPackage` snippet placed as CS2 places them: the package's `x`/`y` at the player,
//! `#PI_FirstRotated` turned with the player's view.

use std::sync::Arc;

use tiny_skia::{FilterQuality, IntSize, Mask, PathBuilder, Pixmap, PixmapPaint, Transform};

use cs2_panorama::Panorama;
use crate::controllers::Team;
use cs2_panorama::images::Image;
use cs2_panorama::tree::Tree;

/// World units from the radar's centre to its edge. [INFERENCE] CS2 scales its own radar
/// images by `cl_radar_scale` (0.7); the original's overviews are scaled otherwise, so the
/// range is picked to show about as much of a map.
pub const RANGE: f32 = 1300.0;

/// The radar circle's radius (`Radar_VisSize_Round` / 2) and its centre in `#Radar`
/// (`Radar_PanelSize` / 2), in HUD units.
const RADIUS: f32 = 125.0;
const CENTRE: f32 = 150.0;

/// Where an icon at the edge sits, from the centre: off-map icons point out from there.
const EDGE: f32 = RADIUS - 8.0;

/// The name the map's image goes under in the HUD's images.
const MAP_IMAGE: &str = "cs2hud/radar-map";

/// Height differences beyond this show the above / below marks (the original radar's cue).
const LEVEL: f32 = 128.0;

/// What the radar shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Radar {
    /// The original's radar would draw (alive, in first person, `drawradar`).
    pub visible: bool,
    pub map: Option<RadarMap>,
    /// The local player's position and view yaw (degrees).
    pub origin: [f32; 3],
    pub yaw: f32,
    pub team: Team,
    /// The living teammates the original's radar shows.
    pub players: Vec<RadarPlayer>,
    pub bomb: Option<RadarBomb>,
    /// The `Location` message's place of the local player.
    pub location: String,
}

/// The original's overview of the level: its image and where `overviews/<map>.txt` puts it.
#[derive(Debug, Clone)]
pub struct RadarMap {
    pub name: String,
    pub zoom: f32,
    pub origin: [f32; 2],
    pub rotated: bool,
    pub image: Arc<MapImage>,
}

impl PartialEq for RadarMap {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.zoom == other.zoom && self.origin == other.origin && self.rotated == other.rotated && Arc::ptr_eq(&self.image, &other.image)
    }
}

/// An overview image as straight RGBA, the original's colour key (pure green) included.
pub struct MapImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for MapImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MapImage({}x{})", self.width, self.height)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadarPlayer {
    pub origin: [f32; 3],
    /// The view yaw, when the player is in the local player's view (its entity is current).
    pub yaw: Option<f32>,
    pub team: Team,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadarBomb {
    pub origin: [f32; 3],
    pub planted: bool,
}

/// The radar's panels: the map, a player icon package per player shown (the local player's
/// first), the bomb's package.
pub struct RadarView {
    radar: usize,
    map: usize,
    location: Option<usize>,
    icons: Vec<Icons>,
    bomb: Option<Package>,
    /// The overview as a pixmap, with the map it is of.
    base: Option<(RadarMap, Arc<Pixmap>)>,
    /// What the map image shows now.
    drawn: Option<Drawn>,
}

#[derive(Debug, Clone, PartialEq)]
struct Drawn {
    map: String,
    origin: [f32; 2],
    yaw: f32,
    size: u32,
}

/// A snippet's or layout package's root, its turned panel, and its images by id.
struct Package {
    root: usize,
    rotated: Option<usize>,
    parts: Vec<(String, usize)>,
}

type Icons = Package;

impl Package {
    fn of(tree: &Tree, root: usize, rotated: Option<usize>) -> Package {
        let mut parts = Vec::new();
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            let p = &tree.panels[i];
            if p.kind == "Image"
                && let Some(id) = &p.id
            {
                parts.push((id.clone(), i));
            }
            stack.extend(p.children.iter().copied());
        }
        Package { root, rotated, parts }
    }

    /// Shows exactly the images in `ids`.
    fn show(&self, tree: &mut Tree, ids: &[&str]) -> bool {
        let mut changed = false;
        for (id, i) in &self.parts {
            changed |= tree.set_hidden(*i, !ids.contains(&id.as_str()));
        }
        changed
    }
}

impl RadarView {
    /// The radar's panels under `root` (the `CSGOHudRadar` panel), set up for drawing the map
    /// and the icons into; `None` when the layout lacks them.
    pub fn new(tree: &mut Tree, root: usize) -> Option<RadarView> {
        let radar = tree.find(root, "Radar")?;
        let inner = tree.find(root, "Radar__Round--InnerTransform")?;
        tree.set_style(inner, "width: 100%; height: 100%;");
        let map = tree.create(inner, "Panel", Some("RadarMap"), &["Map"], &format!("background-image: url(\"{MAP_IMAGE}\");"));
        tree.set_hidden(map, true);
        // The square radar (with the scoreboard), the north arrow of a radar that does not
        // turn, the towers, zones and sounds are not shown.
        for id in ["Radar__Square", "DirectionArrow", "TI_TowerPackage", "BombZoneA", "BombZoneB", "HZone0", "HZone1", "HZone2", "HZone3"] {
            if let Some(i) = tree.find(root, id) {
                tree.set_hidden(i, true);
            }
        }
        let bomb = tree.find(root, "RI_BombDefuserPackage").map(|b| Package::of(tree, b, None));
        if let Some(b) = &bomb {
            b.show(tree, &[]);
        }
        let location = tree.find(root, "DashboardLabel");
        let mut view = RadarView { radar, map, location, icons: Vec::new(), bomb, base: None, drawn: None };
        view.icons(tree, 1);
        Some(view)
    }

    /// At least `n` icon packages.
    fn icons(&mut self, tree: &mut Tree, n: usize) {
        while self.icons.len() < n {
            let root = tree.create(self.radar, "Panel", None, &[], "");
            if !tree.load_snippet(root, "PlayerIconPackage") {
                tree.set_hidden(root, true);
                return;
            }
            let rotated = tree.find(root, "PI_FirstRotated");
            let icons = Package::of(tree, root, rotated);
            icons.show(tree, &[]);
            self.icons.push(icons);
        }
    }

    /// `radar` into the panels for a screen `scale` times the HUD's height; whether anything
    /// changed.
    pub fn apply(&mut self, tree: &mut Tree, root: usize, radar: &Radar, hud: &mut Panorama, scale: f32) -> bool {
        let mut changed = tree.set_class(root, "hud-radar__active", radar.visible);
        if !radar.visible {
            return changed;
        }
        changed |= self.draw_map(tree, hud, radar, scale);
        if let Some(label) = self.location {
            changed |= tree.set_text(label, &radar.location);
        }
        let place = |origin: [f32; 3]| offset(radar, origin);
        let prefix = if radar.team == Team::Terrorist { "T" } else { "CT" };
        let on_map = format!("{prefix}OnMap");
        self.icons(tree, radar.players.len() + 1);
        // The local player at the centre, facing up.
        if let Some(me) = self.icons.first() {
            changed |= tree.set_hidden(me.root, false);
            changed |= me.show(tree, &[&on_map, "ViewFrustrum", "DirectionalIndicator"]);
            changed |= place_icon(tree, me, [0.0, 0.0], 0.0);
        }
        for (k, icons) in self.icons.iter().enumerate().skip(1) {
            let Some(p) = radar.players.get(k - 1) else {
                changed |= tree.set_hidden(icons.root, true);
                continue;
            };
            changed |= tree.set_hidden(icons.root, false);
            let (at, dz) = place(p.origin);
            let (at, inside) = clamp(at);
            let p_on = format!("{}OnMap", if p.team == Team::Terrorist { "T" } else { "CT" });
            let p_off = format!("{}OffMap", if p.team == Team::Terrorist { "T" } else { "CT" });
            if inside {
                let mut ids: Vec<&str> = vec![&p_on];
                if p.yaw.is_some() {
                    ids.push("DirectionalIndicator");
                }
                if dz > LEVEL {
                    ids.push("AbovePlayer");
                } else if dz < -LEVEL {
                    ids.push("BelowPlayer");
                }
                changed |= icons.show(tree, &ids);
                changed |= place_icon(tree, icons, at, p.yaw.map_or(0.0, |y| radar.yaw - y));
            } else {
                changed |= icons.show(tree, &[&p_off]);
                changed |= place_icon(tree, icons, at, outward(at));
            }
        }
        if let Some(bomb) = &self.bomb {
            changed |= match radar.bomb {
                Some(b) => {
                    let (at, dz) = place(b.origin);
                    let (at, _) = clamp(at);
                    let mut ids = if b.planted { vec!["BombPlantedIcon", "PlantedBomb"] } else { vec!["CreateBombPack", "DroppedBomb"] };
                    if dz > LEVEL {
                        ids.push("BombAbove");
                    } else if dz < -LEVEL {
                        ids.push("BombBelow");
                    }
                    // The package is 200 units square, centred on its position (`x: -100px`).
                    let style = format!("x: {:.1}px; y: {:.1}px;", CENTRE + at[0] - 100.0, CENTRE + at[1] - 100.0);
                    tree.set_hidden(bomb.root, false) | bomb.show(tree, &ids) | tree.set_style(bomb.root, &style)
                }
                None => tree.set_hidden(bomb.root, true),
            };
        }
        changed
    }

    /// The overview turned and moved for the local player, cut to the circle, as the map
    /// panel's image; whether it was drawn again.
    fn draw_map(&mut self, tree: &mut Tree, hud: &mut Panorama, radar: &Radar, scale: f32) -> bool {
        let Some(map) = &radar.map else {
            self.drawn = None;
            return tree.set_hidden(self.map, true);
        };
        if self.base.as_ref().is_none_or(|(m, _)| m != map) {
            self.base = base_pixmap(&map.image).map(|p| (map.clone(), Arc::new(p)));
            self.drawn = None;
        }
        let Some((_, base)) = &self.base else {
            return tree.set_hidden(self.map, true);
        };
        let size = ((2.0 * RADIUS * scale).round() as u32).max(1);
        // Tenths of a unit and of a degree: finer moves do not show.
        let quantize = |v: f32| (v * 10.0).round() / 10.0;
        let drawn = Drawn { map: map.name.clone(), origin: [quantize(radar.origin[0]), quantize(radar.origin[1])], yaw: quantize(radar.yaw), size };
        if self.drawn.as_ref() == Some(&drawn) {
            return tree.set_hidden(self.map, false);
        }
        let Some(image) = turned_map(base, map, &drawn) else {
            return tree.set_hidden(self.map, true);
        };
        hud.set_image(MAP_IMAGE, Image::Raster(Arc::new(image)));
        self.drawn = Some(drawn);
        tree.set_hidden(self.map, false);
        true
    }
}

/// Places an icon package at `at` (from the radar's centre) turned by `degrees` clockwise.
fn place_icon(tree: &mut Tree, icons: &Icons, at: [f32; 2], degrees: f32) -> bool {
    let mut changed = tree.set_style(icons.root, &format!("x: {:.1}px; y: {:.1}px;", CENTRE + at[0], CENTRE + at[1]));
    if let Some(rotated) = icons.rotated {
        changed |= tree.set_style(rotated, &format!("transform: rotateZ( {degrees:.1}deg );"));
    }
    changed
}

/// Where `origin` shows on `radar` (HUD units from the centre, forward up) and how much higher
/// it is than the local player.
fn offset(radar: &Radar, origin: [f32; 3]) -> ([f32; 2], f32) {
    let (s, c) = radar.yaw.to_radians().sin_cos();
    let (dx, dy) = (origin[0] - radar.origin[0], origin[1] - radar.origin[1]);
    let k = RADIUS / RANGE;
    ([(dx * s - dy * c) * k, -(dx * c + dy * s) * k], origin[2] - radar.origin[2])
}

/// `at` pulled in to the edge, and whether it was inside.
fn clamp(at: [f32; 2]) -> ([f32; 2], bool) {
    let d = at[0].hypot(at[1]);
    if d <= EDGE {
        (at, true)
    } else {
        ([at[0] * EDGE / d, at[1] * EDGE / d], false)
    }
}

/// The clockwise turn of an icon pointing up so it points from the centre through `at`.
fn outward(at: [f32; 2]) -> f32 {
    at[0].atan2(-at[1]).to_degrees()
}

/// The overview as a premultiplied pixmap, its colour key transparent.
fn base_pixmap(image: &MapImage) -> Option<Pixmap> {
    let mut rgba = image.rgba.clone();
    if rgba.len() != (image.width as usize) * (image.height as usize) * 4 {
        return None;
    }
    for px in rgba.chunks_exact_mut(4) {
        if px[..3] == [0, 255, 0] {
            px.fill(0);
        } else {
            px[3] = 255;
        }
    }
    Pixmap::from_vec(rgba, IntSize::from_wh(image.width, image.height)?)
}

/// The overview's pixels → world (x, y), as `CHudSpectator::DrawOverviewLayer` lays the image
/// out (render.md; the image is 4:3): `[a, b, c, d, e, f]` with `x = a·u + b·v + c`,
/// `y = d·u + e·v + f` for pixel `(u, v)`.
fn image_to_world(map: &RadarMap, width: u32, height: u32) -> [f32; 6] {
    let (z, a) = (map.zoom.max(0.001), 4.0 / 3.0);
    let (w, h) = (width as f32, height as f32);
    let [ox, oy] = map.origin;
    if map.rotated {
        [8192.0 / (z * w), 0.0, ox - 4096.0 / z, 0.0, -8192.0 / (z * a * h), oy + 4096.0 / (z * a)]
    } else {
        [0.0, -8192.0 / (z * a * h), ox + 4096.0 / (z * a), -8192.0 / (z * w), 0.0, oy + 4096.0 / z]
    }
}

/// The overview drawn into a `size` square around the local player, forward up, cut to the
/// circle.
fn turned_map(base: &Pixmap, map: &RadarMap, at: &Drawn) -> Option<Pixmap> {
    let mut out = Pixmap::new(at.size, at.size)?;
    let c = at.size as f32 / 2.0;
    let k = c / RANGE;
    let (s, co) = at.yaw.to_radians().sin_cos();
    // World → radar pixels: right = (sin, -cos), up = forward (cos, sin).
    let m = [k * s, -k * co, -k * co, -k * s];
    let [ox, oy] = at.origin;
    let t = [c - (m[0] * ox + m[1] * oy), c - (m[2] * ox + m[3] * oy)];
    let w = image_to_world(map, base.width(), base.height());
    let sx = m[0] * w[0] + m[1] * w[3];
    let kx = m[0] * w[1] + m[1] * w[4];
    let tx = m[0] * w[2] + m[1] * w[5] + t[0];
    let ky = m[2] * w[0] + m[3] * w[3];
    let sy = m[2] * w[1] + m[3] * w[4];
    let ty = m[2] * w[2] + m[3] * w[5] + t[1];
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
    out.draw_pixmap(0, 0, base.as_ref(), &paint, Transform::from_row(sx, ky, kx, sy, tx, ty), None);
    let circle = PathBuilder::from_circle(c, c, c)?;
    let mut mask = Mask::new(at.size, at.size)?;
    mask.fill_path(&circle, tiny_skia::FillRule::Winding, true, Transform::identity());
    out.apply_mask(&mask);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overview_corners_land_where_the_spectator_layer_puts_them() {
        let image = Arc::new(MapImage { width: 1024, height: 768, rgba: Vec::new() });
        let map = RadarMap { name: "m".into(), zoom: 2.0, origin: [100.0, -50.0], rotated: false, image };
        let w = image_to_world(&map, 1024, 768);
        let at = |u: f32, v: f32| [w[0] * u + w[1] * v + w[2], w[3] * u + w[4] * v + w[5]];
        // DrawOverviewLayer (not rotated): the top-left corner at (origin.x + 4096/(z·a),
        // origin.y + 4096/z), columns down y, rows down x.
        assert_eq!(at(0.0, 0.0), [100.0 + 4096.0 / (2.0 * 4.0 / 3.0), -50.0 + 2048.0]);
        assert_eq!(at(1024.0, 768.0), [100.0 - 4096.0 / (2.0 * 4.0 / 3.0), -50.0 - 2048.0]);
        let rotated = RadarMap { rotated: true, ..map };
        let w = image_to_world(&rotated, 1024, 768);
        assert_eq!([w[2], w[5]], [100.0 - 2048.0, -50.0 + 4096.0 / (2.0 * 4.0 / 3.0)]);
    }

    #[test]
    fn players_ahead_go_up_and_far_ones_to_the_edge() {
        let radar = Radar { origin: [10.0, 20.0, 0.0], yaw: 90.0, ..Radar::default() };
        // Facing +y: ahead is up, +x (to the right of +y) is right, above is positive.
        let (ahead, dz) = offset(&radar, [10.0, 120.0, 200.0]);
        assert!(ahead[0].abs() < 1e-3 && (ahead[1] + 100.0 * RADIUS / RANGE).abs() < 1e-3 && dz == 200.0);
        let (right, _) = offset(&radar, [110.0, 20.0, 0.0]);
        assert!(right[0] > 0.0 && right[1].abs() < 1e-3);
        let (edge, inside) = clamp([0.0, -1000.0]);
        assert!(!inside && (edge[1] + EDGE).abs() < 1e-3);
        assert!((outward(edge) - 0.0).abs() < 1e-3, "an icon above points up");
        assert!((outward([10.0, 0.0]) - 90.0).abs() < 1e-3, "one to the right points right");
    }
}
