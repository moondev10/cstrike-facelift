//! What CS2 fixes to a gun or a knife (client.dll `sub_1807FCCC0`, `sub_1807FC220`): the
//! StatTrak™ module at its `stattrak` attachment, its digits the item's kills, and the name
//! tag's plate at its `nametag` attachment, the name drawn on it — on the legacy mesh at
//! `stattrak_legacy` and `nametag_legacy` where the model has them. A knife's digits are
//! engraved in it (`stattrak_module_knife`), and it has the plate as a gun has.
//!
//! The plate's colour texture is made as its composite material says (`nametag_default.vcompmat`:
//! the plain plate's, the text over it from (0.04, 0.038) in Arial Narrow, 241 grey), and the
//! text as client.dll draws a composite's (`sub_1814CAF20`): 64 pixels tall and of weight 900,
//! made smaller when it is wider than the texture, then all of it at nine tenths.

use std::sync::{Arc, LazyLock};

use cs2_assets::mesh::Model;
use cs2_assets::{Material, read_resource, texture};
use cs2_items::TeamLoadout;
use cs2_items::stattrak::Counts;
use cs2_render::models::{self, GpuModel, Placement, Weather, composite};
use glam::{Mat4, Vec3};
use gs_draw::font::{Face, Font, FontIndex};
use gs_draw::scheme::FontSpec;

use crate::loader::Loader;

const COUNTER: [&str; 2] = ["weapons/models/shared/stattrak/stattrak_module.vmdl", "weapons/models/shared/stattrak/stattrak_module_knife.vmdl"];
const PLATE: &str = "weapons/models/shared/nametag/nametag_module.vmdl";
/// The plate's texture's side, the text's place on it (its share), size and colour.
const PLATE_SIZE: u32 = 512;
const TEXT_AT: [f32; 2] = [0.04, 0.038];
const TEXT_TALL: f32 = 64.0;
const TEXT_SHARE: f32 = 0.9;
const TEXT_COLOR: f32 = 241.0;
/// The text's font and the system's files of it: Arial Narrow Bold, Arial's where it is not
/// installed (Office brings it), and Tahoma for the characters it lacks.
const FONTS: [&str; 3] = ["ARIALNB.TTF", "arialbd.ttf", "tahomabd.ttf"];
const FAMILIES: [&str; 2] = ["Arial Narrow", "Arial"];
const FALLBACK: &str = "Tahoma";
/// The most modules a gun has.
pub(crate) const MOST: usize = 2;

/// Where what hangs on a gun is drawn, its attachment's frame in the world being `frame`. A
/// left-handed player's gun is mirrored, what hangs on it is not (client.dll `sub_1810D19D0`):
/// it is turned about along the gun, its front out of the gun's side and its top up as before.
pub(crate) fn hung(frame: Mat4) -> Mat4 {
    if frame.determinant() < 0.0 { frame * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)) } else { frame }
}

/// The modules on one gun.
#[derive(Default)]
pub(crate) struct Modules {
    parts: Vec<Module>,
    /// The item and the finish whose kills the counter shows.
    item: String,
    finish: Option<String>,
}

struct Module {
    model: Arc<GpuModel>,
    attachment: &'static str,
    counts: bool,
}

impl Modules {
    pub(crate) fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The item of the gun they are on (`weapon_ak47`; empty for what is none).
    pub(crate) fn item(&self) -> &str {
        &self.item
    }

    /// The modules posed for this frame on `gun`, its bones `posed` in its model space, drawn as
    /// `at` draws it, the counter as `counts` has it.
    pub(crate) fn pose<'a>(&'a self, gun: &'a GpuModel, posed: &'a [Mat4], at: &'a Placement, counts: &'a Counts) -> impl Iterator<Item = (Arc<GpuModel>, Vec<u8>)> + 'a {
        self.parts.iter().filter_map(move |m| {
            let frame = gun.attachment_frame(posed, m.attachment)?;
            // (The barrel's heat is in the gun's space.)
            let at = Placement { transform: hung(at.transform * frame), weather: Weather { heat: [0.0; 4], ..at.weather }, ..*at };
            // At most one bone, as bound.
            let palette = [Mat4::IDENTITY];
            let bytes = if m.counts { m.model.pose_counting(&at, &palette, counts.of(&self.item, self.finish.as_deref())) } else { m.model.pose(&at, &palette) };
            Some((Arc::clone(&m.model), bytes))
        })
    }
}

impl Loader {
    /// The modules `team`'s loadout fixes to `item`, whose model is `gun` (its `legacy` mesh).
    pub(crate) fn modules(&mut self, team: &TeamLoadout, item: &str, legacy: bool, gun: &GpuModel) -> Modules {
        // `sub_1807858C0`, `sub_1807856A0`; a model without the attachment takes no module.
        let attachment = |names: [&'static str; 2]| {
            let has = |name: &str| gun.attachments.iter().any(|a| a.name == name);
            names.into_iter().skip(usize::from(!legacy)).find(|n| has(n))
        };
        let mut parts = Vec::new();
        if team.stat_trak.contains(item)
            && let Some(attachment) = attachment(["stattrak_legacy", "stattrak"])
            && let Some(model) = self.counter(cs2_items::KNIVES.iter().any(|k| k.item == item))
        {
            parts.push(Module { model, attachment, counts: true });
        }
        if let Some(tag) = team.name_tags.get(item)
            && let Some(attachment) = attachment(["nametag_legacy", "nametag"])
            && let Some(model) = self.plate(tag)
        {
            parts.push(Module { model, attachment, counts: false });
        }
        Modules { parts, item: item.to_owned(), finish: team.skins.get(item).map(|s| s.paint.clone()) }
    }

    /// The StatTrak™ module (a knife's or a gun's), loaded once.
    fn counter(&mut self, knife: bool) -> Option<Arc<GpuModel>> {
        let k = usize::from(knife);
        if self.counters[k].is_none() {
            self.counters[k] = Some(self.module(COUNTER[k], &mut |_, _| None));
        }
        self.counters[k].clone().flatten()
    }

    /// The name tag's plate with `text` on it.
    fn plate(&mut self, text: &str) -> Option<Arc<GpuModel>> {
        self.module(PLATE, &mut |l, m| {
            let plain = read_resource(l.vpk, m.texture("g_tColor")?).and_then(|r| texture::decode(&r, PLATE_SIZE)).map_err(|e| log::warn!("CS2 name tag: {e}")).ok()?;
            let (width, height, mut rgba) = (plain.width, plain.height, plain.rgba);
            engrave(&mut rgba, (width, height), text);
            let id = l.compositor.insert(l.device, l.queue, width, height, &rgba);
            let mut bag = composite::Bag::from_material(m);
            bag.set("g_tColor", composite::Prop::Texture(composite::Tex::Generated(id)));
            Some(bag)
        })
    }

    fn module(&mut self, path: &str, material: &mut dyn FnMut(&mut models::Loader, &Material) -> Option<composite::Bag>) -> Option<Arc<GpuModel>> {
        let model = read_resource(&self.vpk, path).and_then(|r| Model::parse(&r)).map_err(|e| log::warn!("CS2 {path}: {e}")).ok()?;
        let mut l = models::Loader { device: &self.device, queue: &self.queue, vpk: &self.vpk, textures: &mut self.textures, compositor: &mut self.compositor };
        let model = self.pipeline.upload(&mut l, model, "", &[], material, &[]);
        self.let_go();
        Some(Arc::new(model))
    }
}

/// `text` drawn over an sRGB image of `size` as the plate's composite material has it
/// [INFERENCE: its position is the text's top left corner's, in shares of the texture; the
/// colours blended as stored].
fn engrave(rgba: &mut [u8], (width, height): (u32, u32), text: &str) {
    /// The text's face and the fallback's.
    static FACES: LazyLock<[Option<Arc<Face>>; 2]> = LazyLock::new(|| {
        let mut index = FontIndex::of_files(&FONTS);
        let own = FAMILIES.iter().find_map(|f| index.face(f, 900, false));
        if own.is_none() {
            log::warn!("CS2 name tag: neither Arial Narrow nor Arial is installed; the plates stay blank");
        }
        [own, index.face(FALLBACK, 900, false)]
    });
    let [Some(own), fallback] = &*FACES else { return };
    let font = |tall: f32| {
        let spec = FontSpec { family: FAMILIES[0].to_owned(), tall: tall.round() as i32, weight: 900, antialias: true, dropshadow: false, italic: false, symbol: false, outline: false };
        Font::new(Arc::clone(own), fallback.clone(), true, &spec)
    };
    let wide = font(TEXT_TALL).text_width(text) as f32;
    let font = font(TEXT_TALL * TEXT_SHARE * (width as f32 / wide.max(1.0)).min(1.0));
    let [mut x, y] = [TEXT_AT[0] * width as f32, TEXT_AT[1] * height as f32].map(|v| v.round() as i32);
    for c in text.chars() {
        let abc = font.abc(c);
        if let Some(cell) = font.rasterize(c) {
            for (row, line) in cell.rgba.chunks_exact(cell.width as usize * 4).enumerate() {
                for (column, texel) in line.chunks_exact(4).enumerate() {
                    let (px, py) = (x + abc.a + column as i32, y + row as i32);
                    if !(0..width as i32).contains(&px) || !(0..height as i32).contains(&py) {
                        continue;
                    }
                    let at = (py as usize * width as usize + px as usize) * 4;
                    let cover = f32::from(texel[3]) / 255.0;
                    for channel in &mut rgba[at..at + 3] {
                        *channel = (f32::from(*channel) + (TEXT_COLOR - f32::from(*channel)) * cover).round() as u8;
                    }
                }
            }
        }
        x += abc.advance();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    /// A left-handed player's counter: on the gun where the right-handed one's is, facing out
    /// of its side, its number read from left to right.
    #[test]
    fn a_mirrored_guns_counter_is_not() {
        let view = Mat4::from_rotation_translation(Quat::from_rotation_z(2.0) * Quat::from_rotation_y(0.3), Vec3::new(120.0, -40.0, 60.0));
        // The AK's `stattrak`, on its left side.
        let attachment = Mat4::from_rotation_translation(Quat::from_rotation_y(-0.0448), Vec3::new(5.41, 0.71, -1.66));
        for (hand, gun) in [("right", view), ("left", view * Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0)))] {
            let (bare, at) = (gun * attachment, hung(gun * attachment));
            for (what, p) in [("its middle", Vec3::ZERO), ("its front", Vec3::Y), ("its top", Vec3::Z)] {
                assert!(at.transform_point3(p).abs_diff_eq(bare.transform_point3(p), 1e-4), "{hand}: {what}");
            }
            // The module's digits go from +X to -X; who looks at its front has up × out to the right.
            let digits = at.transform_point3(Vec3::X * -0.64) - at.transform_point3(Vec3::X * 0.64);
            let right = at.transform_vector3(Vec3::Z).cross(at.transform_vector3(Vec3::Y));
            assert!((digits.dot(right) - 1.28).abs() < 1e-4, "{hand}: {digits} along {right}");
        }
    }

    /// Whatever its length the name stays on the plate, a long one smaller; a wide one of the
    /// most characters does not run over the plate's edge.
    #[test]
    fn a_name_stays_on_its_plate() {
        let inked = |text: &str| {
            let (w, h) = (PLATE_SIZE as usize, PLATE_SIZE as usize);
            let mut rgba = vec![0u8; w * h * 4];
            engrave(&mut rgba, (PLATE_SIZE, PLATE_SIZE), text);
            let lit: Vec<(usize, usize)> = (0..w * h).filter(|i| rgba[i * 4] > 0).map(|i| (i % w, i / w)).collect();
            let (right, bottom) = (lit.iter().map(|p| p.0).max(), lit.iter().map(|p| p.1).max());
            right.zip(bottom)
        };
        // (No Arial here: nothing to draw with.)
        let Some((short, tall)) = inked("Ag") else { return };
        let Some((long, low)) = inked(&"W".repeat(cs2_items::loadout::NAME_TAG_CHARS)) else { panic!("nothing drawn") };
        assert!(short < 120 && (420..500).contains(&long), "{short} {long}");
        // The plate's dark field ends at 68 of its texture's rows, where its own print starts.
        assert!(low < tall && tall <= 77, "{low} {tall}");
    }
}
