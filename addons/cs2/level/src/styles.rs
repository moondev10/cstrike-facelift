//! The map's light styles in the scene: its compiler split each luxel's light by the styles it
//! goes with (style 0 the light that stays, the others lamps that flicker, pulse or are
//! switched), and the engine sums them by the frame's values. The scene bakes them all at normal;
//! what the engine shows of a luxel under other values against that is how much of the bake is
//! left there: in the lightmaps ([`Styles::styled`], drawn by [`cs2_render::map::Map`]) and in
//! what the light probes take of the faces and lamps around ([`Probe`]).

use cs2_render::map::{LightCurve, NO_STYLE, STYLES, Styled, StyledFace, Values, relit};
use glam::{Vec3, Vec4};
use gs_formats::bsp::Bsp;
use gs_render::camera::NORMAL_STYLE;
use gs_render::lightmap::Lightmaps;

use crate::luminance;

/// The map's light by its styles.
pub(crate) struct Styles {
    curve: LightCurve,
    /// The level of a sample of 1 at a style's normal.
    step: f32,
    /// The level the map's own sun lights a face square to it to.
    sun: Vec3,
    /// Per face, where its samples start in `lighting` and its styles; `None` for a face lit by
    /// style 0 alone (or not at all).
    faces: Vec<Option<(usize, [u8; 4])>>,
    /// The lighting lump; empty for a map with no other style.
    lighting: Vec<u8>,
    /// The styles something in the scene is lit by.
    lit_by: [bool; STYLES],
}

/// A luxel of a lit face: the face, how many luxels it has, which of them this is (row after
/// row).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Luxel {
    pub(crate) face: usize,
    pub(crate) size: usize,
    pub(crate) index: usize,
}

/// A luxel's light by its styles: the samples' levels at normal.
type Block = [Vec3; 4];

/// The samples of luxel `luxel` of a face `size` luxels large, its samples from `start` of
/// `lighting`, by its `styles`, as levels (`step` for 1).
fn block(lighting: &[u8], start: usize, size: usize, luxel: usize, styles: [u8; 4], step: f32) -> Block {
    std::array::from_fn(|k| {
        let at = start + (k * size + luxel) * 3;
        match lighting.get(at..at + 3) {
            Some(s) if styles[..=k].iter().all(|&s| s != NO_STYLE) => Vec3::new(f32::from(s[0]), f32::from(s[1]), f32::from(s[2])) * step,
            _ => Vec3::ZERO,
        }
    })
}

/// What the engine shows (`curve`, linear) of the light `block` of `styles` under `levels` (1
/// each one's normal).
fn shown(curve: &LightCurve, block: &Block, styles: [u8; 4], levels: &[f32; STYLES]) -> Vec3 {
    let sum: Vec3 = block.iter().zip(styles).take_while(|(_, s)| *s != NO_STYLE).map(|(b, s)| *b * levels[usize::from(s) % STYLES]).sum();
    // (A sum under none is white: the engine's wraps.)
    curve.light(Vec3::select(sum.cmplt(Vec3::ZERO), Vec3::ONE, sum))
}

impl Styles {
    /// `sun`: what the map's own sun adds to its lightmaps facing it (linear); `lamps`: the
    /// styles of the scene's lamps.
    pub(crate) fn new(bsp: &Bsp, lightmaps: &Lightmaps, curve: LightCurve, step: f32, sun: Vec3, lamps: impl Iterator<Item = u8>) -> Styles {
        let faces: Vec<Option<(usize, [u8; 4])>> = lightmaps
            .faces
            .iter()
            .map(|f| f.as_ref()?.samples().filter(|(_, styles)| styles.iter().take_while(|&&s| s != NO_STYLE).any(|&s| s != 0)))
            .collect();
        let lighting = if faces.iter().any(Option::is_some) { bsp.lighting.clone() } else { Vec::new() };
        let mut lit_by = [false; STYLES];
        let of_faces = faces.iter().flatten().flat_map(|(_, styles)| styles.iter().copied().take_while(|&s| s != NO_STYLE));
        for style in of_faces.chain(lamps).chain([0]) {
            lit_by[usize::from(style) % STYLES] = true;
        }
        Styles { sun: curve.level(sun), curve, step, faces, lighting, lit_by }
    }

    /// The engine's values `styles` of the frame with those nothing in the scene is lit by at
    /// normal: every server has a dozen flicker ten times a second whatever the map uses.
    pub(crate) fn used(&self, styles: &[i32; STYLES]) -> [i32; STYLES] {
        std::array::from_fn(|k| if self.lit_by[k] { styles[k] } else { NORMAL_STYLE })
    }

    /// The map's faces' samples for the renderer to draw their light by, when any goes with
    /// another style than 0.
    pub(crate) fn styled(&self, lightmaps: &Lightmaps) -> Option<Styled> {
        if self.lighting.is_empty() {
            return None;
        }
        let mut styled = Styled { faces: Vec::new(), samples: Vec::new(), step: self.step };
        let width = lightmaps.width as usize;
        for lm in lightmaps.faces.iter().flatten() {
            let (start, styles) = lm.samples().unwrap_or((usize::MAX, [0, NO_STYLE, NO_STYLE, NO_STYLE]));
            styled.faces.push(StyledFace { texel: lm.texel, size: lm.size, styles });
            if start == usize::MAX {
                continue;
            }
            let (w, h) = (lm.size.0 as usize, lm.size.1 as usize);
            for (k, _) in styles.iter().enumerate().take_while(|(_, s)| **s != NO_STYLE) {
                if styled.samples.len() <= k {
                    styled.samples.push(vec![0; width * lightmaps.height as usize * 4]);
                }
                for row in 0..h {
                    let from = start + (k * h + row) * w * 3;
                    let to = ((lm.texel.1 as usize + row) * width + lm.texel.0 as usize) * 4;
                    let (Some(from), Some(to)) = (self.lighting.get(from..from + w * 3), styled.samples[k].get_mut(to..to + w * 4)) else { continue };
                    for (texel, sample) in to.chunks_exact_mut(4).zip(from.chunks_exact(3)) {
                        texel[..3].copy_from_slice(sample);
                    }
                }
            }
        }
        Some(styled)
    }

    /// The engine's values `styles` of the frame as the scene takes them.
    pub(crate) fn values(&self, styles: &[i32; STYLES]) -> Values {
        let levels = styles.map(|v| v as f32 / NORMAL_STYLE as f32);
        Values { levels, around: self.curve.share(levels[0]), sun: self.curve.gain(self.sun, levels[0]) }
    }

    /// `luxel` by its styles; `None` when it is style 0's alone.
    fn luxel(&self, luxel: Luxel) -> Option<([u8; 4], Block)> {
        let (start, styles) = (*self.faces.get(luxel.face)?)?;
        Some((styles, block(&self.lighting, start, luxel.size, luxel.index, styles, self.step)))
    }
}

/// The light a probe takes on its six sides and the light arriving at the surfaces around it,
/// split so that the frame's light styles can be put in at any time: each side's light of style
/// 0, of the faces of each other set of styles, of the lamps of each other style.
#[derive(Debug, Clone, Default)]
pub(crate) struct Probe {
    plain: [Vec3; SIDES],
    faces: Vec<Faces>,
    lamps: Vec<(u8, [Vec3; 6])>,
}

/// The probe's sides (+X, −X, +Y, −Y, +Z, −Z), then the light arriving at the surfaces around.
const SIDES: usize = 7;
/// [`Probe`]'s place for the light arriving at the surfaces around.
pub(crate) const ARRIVING: usize = 6;

/// What side `side` of a probe takes of the luxels of one set of styles, all at normal, and the
/// middle of those luxels, by how much light each sends (`weight` of them all).
#[derive(Debug, Clone)]
struct Faces {
    side: usize,
    styles: [u8; 4],
    light: Vec3,
    block: Block,
    /// The share of their light that no lamp gives ([`relit`]'s).
    open: f32,
    weight: f32,
}

impl Probe {
    /// `light` of style 0 on `side`.
    pub(crate) fn add(&mut self, side: usize, light: Vec3) {
        self.plain[side] += light;
    }

    /// `light` of `luxel` on `side`; its w the share of it that no lamp gives.
    pub(crate) fn add_luxel(&mut self, styles: &Styles, side: usize, luxel: Luxel, light: Vec4) {
        let (light, open) = (light.truncate(), light.w);
        let Some((set, block)) = styles.luxel(luxel) else { return self.add(side, light) };
        let weight = luminance(light) + 1e-6;
        let place = self.faces.iter().position(|g| g.side == side && g.styles == set).unwrap_or_else(|| {
            self.faces.push(Faces { side, styles: set, light: Vec3::ZERO, block: Block::default(), open: 0.0, weight: 0.0 });
            self.faces.len() - 1
        });
        let group = &mut self.faces[place];
        group.light += light;
        group.open += open * weight;
        group.weight += weight;
        for (sum, b) in group.block.iter_mut().zip(block) {
            *sum += b * weight;
        }
    }

    /// `light` of a lamp of style `style` on the six sides.
    pub(crate) fn add_lamp(&mut self, style: u8, light: [Vec3; 6]) {
        let sides = match self.lamps.iter().position(|(s, _)| *s == style) {
            _ if style == 0 => &mut self.plain[..ARRIVING],
            Some(k) => &mut self.lamps[k].1[..],
            None => {
                self.lamps.push((style, light));
                return;
            }
        };
        for (sum, l) in sides.iter_mut().zip(light) {
            *sum += l;
        }
    }

    /// Its six sides' light under `values`, and the light arriving at the surfaces around.
    pub(crate) fn under(&self, styles: &Styles, values: &Values) -> ([Vec3; 6], Vec3) {
        let mut sides = self.plain.map(|l| styles.curve.under(l, values.levels[0]));
        for g in &self.faces {
            let block = g.block.map(|b| b / g.weight);
            let at = |levels: &[f32; STYLES]| shown(&styles.curve, &block, g.styles, levels);
            sides[g.side] += relit(g.light, g.open / g.weight, at(&Values::NORMAL.levels), at(&values.levels), values.around);
        }
        for (style, light) in &self.lamps {
            let value = values.levels[usize::from(*style) % STYLES];
            for (side, l) in sides.iter_mut().zip(light) {
                *side += styles.curve.under(*l, value);
            }
        }
        let [a, b, c, d, e, f, arriving] = sides;
        ([a, b, c, d, e, f], arriving)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f32 = 1.0 / 255.0;

    /// Styles over `lighting` (one luxel a style), one face of `styles`.
    fn styles(lighting: &[u8], face: [u8; 4]) -> Styles {
        let light: Vec<f32> = (0..1024).map(|i| (i as f32 / 1023.0).powi(2)).collect();
        Styles { curve: LightCurve::new(&light, Vec3::ONE, STEP), step: STEP, sun: Vec3::ONE, faces: vec![Some((0, face))], lighting: lighting.to_vec(), lit_by: [true; STYLES] }
    }

    fn side_under(styles: &Styles, set: &[(usize, i32)]) -> f32 {
        let mut frame = [NORMAL_STYLE; STYLES];
        set.iter().for_each(|&(s, v)| frame[s] = v);
        let mut probe = Probe::default();
        probe.add_luxel(styles, 0, Luxel { face: 0, size: 1, index: 0 }, Vec3::splat(0.8).extend(0.0));
        probe.under(styles, &styles.values(&frame)).0[0].x
    }

    #[test]
    fn a_luxel_of_one_style_is_as_bright_as_its_lamp() {
        let s = styles(&[100, 100, 100], [33, 255, 255, 255]);
        assert!((side_under(&s, &[]) - 0.8).abs() < 1e-5, "at normal, as baked");
        assert!(side_under(&s, &[(33, 0)]) < 1e-3, "off: dark");
        assert!((side_under(&s, &[(33, NORMAL_STYLE / 2)]) - 0.2).abs() < 5e-3, "half the level: the engine's gamma of it");
        assert!((side_under(&s, &[(33, NORMAL_STYLE * 2)]) - 3.2).abs() < 5e-2, "twice");
        assert!((side_under(&s, &[(0, 0)]) - 0.8).abs() < 1e-3, "another style's is nothing to it");
    }

    #[test]
    fn a_luxel_of_several_styles_keeps_the_light_of_those_left_on() {
        // Two thirds of its level style 0's, a third a lamp's.
        let s = styles(&[80, 80, 80, 40, 40, 40], [0, 33, 255, 255]);
        assert!((side_under(&s, &[(33, 0)]) - 0.8 * 4.0 / 9.0).abs() < 5e-3, "the lamp off");
        assert!((side_under(&s, &[(0, 0)]) - 0.8 / 9.0).abs() < 5e-3, "the lamp alone");
        assert!(side_under(&s, &[(0, 0), (33, 0)]) < 1e-3);
        // Under the engine's white however bright the lamp.
        assert!(side_under(&s, &[(33, NORMAL_STYLE * 20)]) <= 0.8 * (255.0f32 / 120.0).powi(2) + 5e-2);
    }

    #[test]
    fn light_of_no_style_but_the_first_follows_it_alone() {
        let mut s = styles(&[], [0, 255, 255, 255]);
        s.faces = vec![None];
        assert!((side_under(&s, &[(33, 0)]) - 0.8).abs() < 1e-5);
        assert!(side_under(&s, &[(0, 0)]) < 1e-3, "a server's whole map switched off");
        assert!((side_under(&s, &[(0, NORMAL_STYLE / 2)]) - 0.2).abs() < 5e-3);
    }
}
