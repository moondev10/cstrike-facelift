//! The light a 1.6 map's surfaces take, baked as CS2 bakes its maps' (their `irradiance` and
//! `direct_light_shadows` lightmaps), at each luxel of the engine's lightmap atlas: whether the
//! sun reaches it (its direct light is the shader's, under this shadow), the light of the lamps
//! that reach it, and the light arriving from around over the half-sphere it faces — the sky's,
//! and what the surfaces around send back of the sun's, the lamps' and the sky's, bounce after
//! bounce, each light's bounces scaled as CS2's lights' (`bouncescale`, `skybouncescale`; the
//! lamps' 1). A ray stops at the first face it crosses.

use std::collections::HashMap;

use cs2_render::map::Light;
use glam::{Mat3, Vec3};
use gs_formats::bsp::Bsp;
use gs_render::lightmap::Lightmaps;
use gs_world::World;

use crate::lamps::Lamp;

/// Rays per luxel over its half-sphere.
const RAYS: usize = 96;
/// How far a ray looks (units).
const FAR: f32 = 16384.0;
/// Units a luxel's sample point stands off its face.
const OFF: f32 = 2.0;
/// Bounces of the light around after its first arrival.
const BOUNCES: usize = 3;
/// The share of a luxel's rays reaching the sky from which the lightmaps' light around is its
/// floor as they show it, not [`LAMP_BOOST`] more (closed places').
const OPEN_SKY: f32 = 0.1;
/// How far (units) the light around a luxel is spread over the luxels beside it on its plane,
/// across the faces the plane is cut into (a tent): taken luxel by luxel — 96 rays' noise, the
/// lightmaps' floor in or out by a few rays to the sky — it left blotches a luxel or two across
/// and seams where a wall's faces meet [INFERENCE: CS2's baker denoises its lightmaps].
const SPREAD: f32 = 32.0;
/// The lamps' light (and the light around the lightmaps show in closed places) over what the
/// map's lightmaps show: the player's "the lamps shine too weakly, the view model black under
/// them" (as_oilrig's CT room: 2 brings it to the old world's 49–50).
const LAMP_BOOST: f32 = 2.0;

/// The sun: towards it, its light (linear, as CS2's shaders take it: the light a face square to
/// it gets over π), the scale of its bounced light, how wide it is in the sky (degrees: its
/// shadows' penumbra), and how many texels a luxel each way its shadow is baked at
/// ([`sun_mask`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sun {
    pub towards: Vec3,
    pub color: Vec3,
    pub bounce: f32,
    pub angular_diameter: f32,
    pub fine: u32,
}

/// The sky: the light from it in any direction above (linear), and the scale of its bounced
/// light.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sky {
    pub light: Vec3,
    pub bounce: f32,
}

/// The map's lamps, their light scaled as much as shows in the map's own lightmaps (fitted over
/// the luxels out of the sun), times `units`: CS2's light per unit of the lightmaps' (linear);
/// the sun the lightmaps hold; and the lights drawn per pixel over the bake, whose visibility
/// it takes into their baked shadow channels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lamps<'a> {
    pub lamps: &'a [Lamp],
    /// Towards the sun the lightmaps hold (the map's own `light_environment`'s) and what it adds
    /// to them facing it.
    pub compiled: Option<(Vec3, Vec3)>,
    pub units: f32,
    pub lights: &'a [Light],
}

/// The atlas's light: per texel the light around (linear, sun's direct light left out), how
/// shadowed it is (255 shadowed) from the sun (channel 0) and the per-pixel lights (their
/// channels), and the light it sends off (its colour times all the light on it: what a probe
/// there would see of it); the mean of the last's luminance over the luxels; and the per-pixel
/// lights' channels.
pub(crate) struct Baked {
    pub irradiance: Vec<Vec3>,
    /// The share of `irradiance` that is the sky's and the sun's bounced by CS2's own: no lamp's.
    pub open: Vec<f32>,
    pub shadow: Vec<[u8; 4]>,
    /// How many of `shadow`'s texels a luxel takes each way (the sun's shadow is baked finer
    /// than the light around).
    pub shadow_scale: u32,
    pub sent: Vec<Vec3>,
    pub radiance: f32,
    /// The mean of the sun's and the sky's light on the luxels (linear: direct and bounced; not
    /// the lamps', which are the map's own).
    pub light: Vec3,
    pub channels: Vec<Option<u32>>,
    /// The lamps as they light the scene (their colour times their fitted scale, CS2's units and
    /// the boost): what lights the models near them directly.
    pub lamps: Vec<Lamp>,
}

/// Where a ray from a luxel ends: the sky, nothing that sends light (water, a void), or a lit
/// face's texel.
const SKY: i32 = -1;
const DARK: i32 = -2;

/// A luxel: its texel in the atlas, where it is sampled (and the corners of what it covers,
/// half a luxel off), the way its face looks.
struct Luxel {
    texel: usize,
    point: Vec3,
    around: [Vec3; 4],
    normal: Vec3,
}

/// The bake of `bsp`'s lit faces (`world` its spatial data) into `lightmaps`'s atlas layout, the
/// faces' colours by texture `albedo` (linear), under `sun`, `sky` and `lamps`.
pub(crate) fn bake(bsp: &Bsp, world: &World, lightmaps: &Lightmaps, albedo: &[Vec3], sun: Option<Sun>, sky: Sky, lamps: Lamps) -> Baked {
    let texels = lightmaps.width as usize * lightmaps.height as usize;
    let Some(head) = bsp.models.first().map(|m| m.head_nodes[0]) else { return Baked { irradiance: vec![Vec3::ZERO; texels], open: vec![0.0; texels], shadow: vec![[0; 4]; texels], shadow_scale: 1, sent: vec![Vec3::ZERO; texels], radiance: 0.0, light: Vec3::ZERO, channels: lamps.lights.iter().map(|l| l.shadow_channel).collect(), lamps: Vec::new() } };
    let luxels: Vec<Luxel> = (0..bsp.faces.len()).flat_map(|f| face_luxels(bsp, world, lightmaps, f)).collect();
    // Each texel's colour (its face's texture's), what the bounces take of the light there.
    let mut colour = vec![Vec3::ZERO; texels];
    for f in 0..bsp.faces.len() {
        let (Some(Some(lm)), Some(face)) = (lightmaps.faces.get(f), bsp.faces.get(f)) else { continue };
        let c = bsp.texinfo.get(usize::from(face.texinfo)).and_then(|t| albedo.get(t.miptex as usize)).copied().unwrap_or(Vec3::splat(0.5));
        for j in 0..lm.size.1 {
            for i in 0..lm.size.0 {
                if let Some(t) = colour.get_mut((lm.texel.1 + j) as usize * lightmaps.width as usize + (lm.texel.0 + i) as usize) {
                    *t = c;
                }
            }
        }
    }
    let rays = half_sphere();
    let ends: Vec<Vec<i32>> = parallel(&luxels, |l| rays_from(bsp, world, head, lightmaps, l, &rays));
    let lit: Vec<f32> = match sun {
        Some(s) => parallel(&luxels, |l| f32::from(u8::from(reaches(world, head, l.point, s.towards)))),
        None => vec![0.0; luxels.len()],
    };
    let mut direct = vec![Vec3::ZERO; texels];
    let mut shadow = vec![[0u8; 4]; texels];
    for (l, &seen) in luxels.iter().zip(&lit) {
        if let Some(s) = sun {
            direct[l.texel] = s.color * l.normal.dot(s.towards).max(0.0) * seen;
        }
        shadow[l.texel][0] = ((1.0 - seen) * 255.0) as u8;
    }
    let channels = light_channels(&luxels, lamps.lights);
    let blocked: Vec<[Option<bool>; 4]> = parallel(&luxels, |l| light_shadows(world, head, l, lamps.lights, &channels));
    for ((l, b), &seen) in luxels.iter().zip(blocked).zip(&lit) {
        for (c, b) in b.into_iter().enumerate() {
            // The sun's channel is a light's only out of the sun.
            if let Some(b) = b.filter(|_| c != 0 || seen <= 0.0) {
                shadow[l.texel][c] = if b { 255 } else { 0 };
            }
        }
    }
    // The lightmaps' light (linear) where neither sun reaches, CS2's nor the map's own (what
    // the lamps are fitted to).
    let held: Vec<Option<Vec3>> = parallel_zip(&luxels, &lit, |l, &seen| {
        let light = lightmap_light(lightmaps, l).filter(|_| seen <= 0.0)?;
        let own_sun = lamps.compiled.is_some_and(|(sun, _)| l.normal.dot(sun) > 0.0 && std::iter::once(&l.point).chain(&l.around).any(|&p| reaches(world, head, p, sun)));
        (!own_sun).then_some(light)
    });
    let boost = LAMP_BOOST;
    let (lamp, scales) = lamp_light(lightmaps, world, head, &luxels, &held, lamps);
    let lamp: Vec<Vec3> = lamp.into_iter().map(|v| v * boost).collect();
    let lit_lamps: Vec<Lamp> = lamps.lamps.iter().zip(&scales).map(|(m, s)| Lamp { color: m.color.map(|c| c * s * lamps.units * boost), ..*m }).collect();
    // The sun's bounced light, the lamps' (with their direct light) and the sky's (with its
    // bounces), gathered over the rays: the sky where a ray escapes, the light sent back where
    // it lands.
    let (sun_bounce, sky_bounce) = (sun.map_or(0.0, |s| s.bounce), sky.bounce);
    let (mut from_sun, mut from_sky) = (vec![Vec3::ZERO; texels], vec![Vec3::ZERO; texels]);
    let mut from_lamps = lamp.clone();
    for _ in 0..=BOUNCES {
        let gathered: Vec<[Vec3; 3]> = parallel_zip(&luxels, &ends, |_, ends| {
            let (mut s, mut m, mut k) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
            for &end in ends {
                match end {
                    SKY => k += sky.light,
                    DARK => {}
                    t => {
                        let t = t as usize;
                        s += colour[t] * (direct[t] + from_sun[t]) * sun_bounce;
                        m += colour[t] * from_lamps[t];
                        k += colour[t] * from_sky[t] * sky_bounce;
                    }
                }
            }
            [s, m, k].map(|v| v / ends.len().max(1) as f32)
        });
        for (l, [s, m, k]) in luxels.iter().zip(gathered) {
            from_sun[l.texel] = s;
            from_lamps[l.texel] = lamp[l.texel] + m;
            from_sky[l.texel] = k;
        }
    }
    let mut irradiance: Vec<Vec3> = (0..texels).map(|t| from_sun[t] + from_lamps[t] + from_sky[t]).collect();
    let light = luxels.iter().map(|l| direct[l.texel] + from_sun[l.texel] + from_sky[l.texel]).sum::<Vec3>() / luxels.len().max(1) as f32;
    // No darker than the light around the map's own lightmaps show (their luminance in CS2's
    // units): what its compiler bounced, its sky's and ambient light and its lamps', which the
    // bounces here miss or fall short of — theirs less what their own sun put there directly
    // (its share facing it, as squarely and over as much of the luxel as it reaches), CS2's
    // sun's direct light standing in for that. Out under the sky, as they show it; in closed
    // places [`LAMP_BOOST`] more. In the bake's colour, toward the lightmaps' own as strongly as
    // it is coloured: a coloured lamp's room keeps its colour, 1.6's mildly tinted suns' bounce
    // and fluorescent tubes do not tint CS2's albedos green or violet [INFERENCE].
    let shown: Vec<Vec3> = parallel(&luxels, |l| {
        let Some(light) = lightmap_light(lightmaps, l) else { return Vec3::ZERO };
        let direct = lamps.compiled.map_or(Vec3::ZERO, |(sun, adds)| {
            let facing = l.normal.dot(sun);
            if facing <= 0.0 {
                return Vec3::ZERO;
            }
            let reached = std::iter::once(&l.point).chain(&l.around).filter(|&&p| reaches(world, head, p, sun)).count();
            adds * facing * (reached as f32 / 5.0)
        });
        (light - direct).max(Vec3::ZERO)
    });
    // The share of its rays reaching the sky, over the luxels around (one luxel's few rays to
    // the sky more or less would put the boost in or out).
    let open: Vec<f32> = ends.iter().map(|e| e.iter().filter(|&&end| end == SKY).count() as f32 / e.len().max(1) as f32).collect();
    let open = spread(&luxels, &open);
    for ((l, shown), open) in luxels.iter().zip(shown).zip(open) {
        let closed = 1.0 - smoothstep(0.0, OPEN_SKY, open);
        let shown = shown * lamps.units * (1.0 + (boost - 1.0) * closed);
        let own = luminance(shown);
        let here = &mut irradiance[l.texel];
        let now = luminance(*here);
        if own > now {
            let plain = if now > 1e-4 { *here * (own / now) } else { Vec3::splat(own) };
            let saturation = 1.0 - shown.min_element() / shown.max_element().max(1e-6);
            *here = plain.lerp(shown, saturation * saturation);
        }
    }
    let open: Vec<f32> = (0..texels).map(|t| (luminance(from_sun[t] + from_sky[t]) / luminance(irradiance[t]).max(1e-6)).min(1.0)).collect();
    let around: Vec<Vec3> = luxels.iter().map(|l| irradiance[l.texel]).collect();
    for (l, v) in luxels.iter().zip(spread(&luxels, &around)) {
        irradiance[l.texel] = v;
    }
    let sent: Vec<Vec3> = (0..texels).map(|t| colour[t] * (direct[t] + irradiance[t])).collect();
    let radiance = luxels.iter().map(|l| luminance(sent[l.texel])).sum::<f32>() / luxels.len().max(1) as f32;

    // The shadows' texture `fine` texels a luxel: the lights' channels as their luxels have
    // them, the sun's by its own finer mask (where the sun does not reach, what the luxel
    // holds: shadow, or a light's sharing the channel out of the sun).
    let (shadow, shadow_scale) = match sun.filter(|s| s.fine > 1) {
        Some(s) => {
            let mask = sun_mask(bsp, world, head, lightmaps, s);
            let (width, k) = (lightmaps.width as usize, s.fine as usize);
            let out_of_sun = |c: [u8; 4], lit: f32| if lit > 0.0 { 255 } else { c[0] };
            let mut shaded = vec![255u8; texels];
            for (l, &seen) in luxels.iter().zip(&lit) {
                shaded[l.texel] = out_of_sun(shadow[l.texel], seen);
            }
            let fine_width = width * k;
            let out: Vec<[u8; 4]> = mask
                .iter()
                .enumerate()
                .map(|(i, &lit)| {
                    let t = (i / fine_width / k) * width + (i % fine_width) / k;
                    let c = shadow[t];
                    [if lit > 0 { 255 - lit } else { shaded[t] }, c[1], c[2], c[3]]
                })
                .collect();
            (out, s.fine)
        }
        None => (shadow, 1),
    };
    Baked { irradiance, open, shadow, shadow_scale, sent, radiance, light, channels, lamps: lit_lamps }
}

fn luminance(c: Vec3) -> f32 {
    c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// The per-pixel lights' baked shadow channels: CS2's own (4 wrapping to 0 as CS2 has it); one
/// without (CS2 shadows it live) the light's of 1–3 whose lights share the fewest of its
/// luxels.
fn light_channels(luxels: &[Luxel], lights: &[Light]) -> Vec<Option<u32>> {
    let reach: Vec<Vec<usize>> = lights.iter().map(|m| luxels.iter().enumerate().filter(|(_, l)| m.reaches(l.point)).map(|(i, _)| i).collect()).collect();
    let mut taken: [Vec<bool>; 4] = std::array::from_fn(|_| vec![false; luxels.len()]);
    let mut channels: Vec<Option<u32>> = lights.iter().map(|m| m.shadow_channel.map(|c| c.min(4) % 4)).collect();
    for (c, r) in channels.iter().zip(&reach) {
        if let Some(c) = c {
            r.iter().for_each(|&i| taken[*c as usize][i] = true);
        }
    }
    for (c, r) in channels.iter_mut().zip(&reach) {
        if c.is_none() && !r.is_empty() {
            let best = (1..4u32).min_by_key(|&k| r.iter().filter(|&&i| taken[k as usize][i]).count()).unwrap_or(1);
            r.iter().for_each(|&i| taken[best as usize][i] = true);
            *c = Some(best);
        }
    }
    channels
}

/// Per channel whether a face stands between luxel `l` and the first of the per-pixel lights
/// on it that reaches it (`None`: none does).
fn light_shadows(world: &World, head: i32, l: &Luxel, lights: &[Light], channels: &[Option<u32>]) -> [Option<bool>; 4] {
    let mut out = [None; 4];
    for (m, c) in lights.iter().zip(channels) {
        let Some(slot) = c.and_then(|c| out.get_mut(c as usize)).filter(|s| s.is_none()) else { continue };
        if !m.reaches(l.point) {
            continue;
        }
        let to = m.origin - l.point;
        let d = to.length();
        if d < 1e-3 || l.normal.dot(to) <= 0.0 {
            continue;
        }
        // Short of the light: one in a lamp's fitting sits by its face.
        let end = l.point + to / d * (d - OFF).max(0.0);
        *slot = Some(world.surface_at(head, l.point.to_array(), end.to_array()).is_some());
    }
    out
}

/// Per texel the lamps' direct light: each lamp's that reaches a luxel (its falloff, cone and
/// the face's turn to it, as the old world's shader lit by its lamps), each lamp scaled by how
/// much of its light the map's lightmaps show where no sun reaches (`held`, [`fit`]), times
/// `lamps.units`.
fn lamp_light(lightmaps: &Lightmaps, world: &World, head: i32, luxels: &[Luxel], held: &[Option<Vec3>], lamps: Lamps) -> (Vec<Vec3>, Vec<f32>) {
    let each: Vec<Vec<(usize, Vec3)>> = parallel(luxels, |l| {
        lamps.lamps.iter().enumerate().filter_map(|(k, m)| Some((k, from_lamp(world, head, m, l))).filter(|(_, v)| luminance(*v) > 0.0)).collect()
    });
    let shown: Vec<Option<f64>> = held.iter().map(|h| h.map(|v| f64::from(luminance(v)))).collect();
    let scales = fit(&each, &shown, lamps.lamps.len());
    log::debug!("CS2 scene: {} lamps, their light ×{:?}", lamps.lamps.len(), scales.iter().map(|s| s * lamps.units).collect::<Vec<_>>());
    let mut out = vec![Vec3::ZERO; lightmaps.width as usize * lightmaps.height as usize];
    for (l, e) in luxels.iter().zip(&each) {
        out[l.texel] = e.iter().map(|&(k, v)| v * scales[k]).sum::<Vec3>() * lamps.units;
    }
    (out, scales)
}

/// The least luxels out of the sun a lamp lights for its own scale; fewer, it takes the middle
/// of the scales of the lamps the lightmaps show.
const FIT_LEAST: usize = 16;
/// Coordinate descent sweeps of the fit.
const FIT_SWEEPS: usize = 200;

/// Each lamp's scale: the non-negative least squares of the lightmaps' luminance (linear,
/// `shown` where the sun does not reach) against the lamps' (`each` luxel's, unscaled), with
/// the light there besides (bounced, around) as one more term; a lamp lighting too few luxels
/// out of the sun (lamps out in the open) takes the middle of the scales of those the lightmaps
/// show (the fit puts some lamps at 0: one of two textures' lamps in one fitting takes the
/// fitting's light). One scale for all the lamps (a regression's slope) lit their brightest
/// spots with a tenth to a twenty-fifth of what the lightmaps show there: the map's lamps are
/// as bright as its `lights.rad` and entities make them, each its own.
fn fit(each: &[Vec<(usize, Vec3)>], shown: &[Option<f64>], count: usize) -> Vec<f32> {
    let n = count + 1;
    let mut a = vec![0.0f64; n * n];
    let mut b = vec![0.0f64; n];
    let mut seen = vec![0usize; count];
    for (e, s) in each.iter().zip(shown) {
        let Some(s) = *s else { continue };
        if e.is_empty() {
            continue;
        }
        let terms = || e.iter().map(|&(k, v)| (k, f64::from(luminance(v)))).chain([(count, 1.0)]);
        for (j, pj) in terms() {
            b[j] += pj * s;
            for (k, pk) in terms() {
                a[j * n + k] += pj * pk;
            }
        }
        for &(k, _) in e {
            seen[k] += 1;
        }
    }
    let fitted: Vec<bool> = seen.iter().map(|&c| c >= FIT_LEAST).collect();
    let mut x = vec![0.0f64; n];
    for _ in 0..FIT_SWEEPS {
        for k in (0..n).filter(|&k| k == count || fitted[k]) {
            let d = a[k * n + k];
            if d <= 0.0 {
                continue;
            }
            let r = b[k] - (0..n).filter(|&j| j != k && (j == count || fitted[j])).map(|j| a[k * n + j] * x[j]).sum::<f64>();
            x[k] = if k == count { r / d } else { (r / d).max(0.0) };
        }
    }
    let mut own: Vec<f64> = (0..count).filter(|&k| fitted[k] && x[k] > 0.0).map(|k| x[k]).collect();
    own.sort_by(f64::total_cmp);
    let middle = own.get(own.len() / 2).copied().unwrap_or(0.0);
    (0..count).map(|k| if fitted[k] { x[k] } else { middle } as f32).collect()
}

/// Lamp `m`'s light on luxel `l` (unscaled): none past its reach, behind the face or with a
/// face between.
fn from_lamp(world: &World, head: i32, m: &Lamp, l: &Luxel) -> Vec3 {
    let to = Vec3::from(m.pos) - l.point;
    let d = to.length();
    if d >= m.reach || d < 1e-3 {
        return Vec3::ZERO;
    }
    let towards = to / d;
    let turn = l.normal.dot(towards);
    if turn <= 0.0 {
        return Vec3::ZERO;
    }
    let spot = smoothstep(m.cone[1], m.cone[0], -towards.dot(Vec3::from(m.dir)));
    if spot <= 0.0 {
        return Vec3::ZERO;
    }
    // Short of the lamp: a light face's lamp sits on its face.
    let end = l.point + towards * (d - OFF).max(0.0);
    if world.surface_at(head, l.point.to_array(), end.to_array()).is_some() {
        return Vec3::ZERO;
    }
    let falloff = m.size * m.size / (d * d).max(m.size * m.size) * smoothstep(m.reach, m.reach * 0.6, d);
    Vec3::from(m.color) * falloff * spot * turn
}

/// WGSL's `smoothstep` (either way round).
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The light the map's own lightmaps hold at luxel `l` (linear).
fn lightmap_light(lightmaps: &Lightmaps, l: &Luxel) -> Option<Vec3> {
    let px = lightmaps.pixels.get(l.texel * 4..l.texel * 4 + 3)?;
    Some(Vec3::from([px[0], px[1], px[2]].map(|v| srgb_to_linear(f32::from(v) / 255.0))))
}

/// `work` over every item, spread over the machine's threads, in order.
fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = items.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        let work = &work;
        let handles: Vec<_> = items.chunks(chunk).map(|part| s.spawn(move || part.iter().map(work).collect::<Vec<R>>())).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    })
}

/// `work` over every item and its pair, spread over the machine's threads, in order.
fn parallel_zip<A: Sync, B: Sync, R: Send>(a: &[A], b: &[B], work: impl Fn(&A, &B) -> R + Sync) -> Vec<R> {
    let pairs: Vec<(&A, &B)> = a.iter().zip(b).collect();
    parallel(&pairs, |(x, y)| work(x, y))
}

/// A luxel's place for [`spread`]: its plane (normal and distance, rounded) and the 16-unit
/// cell of that plane it is in (the plane's coordinates its normal's largest axis left out).
type CellKey = (i32, i32, i32, i32, i32, i32);

fn cell_of(l: &Luxel, du: i32, dv: i32) -> CellKey {
    let n = (l.normal * 64.0).round().as_ivec3();
    let axis = l.normal.abs().max_position();
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let cell = |k: usize| (l.point[k] / 16.0).floor() as i32;
    (n.x, n.y, n.z, l.normal.dot(l.point).round() as i32, cell(u) + du, cell(v) + dv)
}

/// A multiply-rotate hash for [`CellKey`]s (std's SipHash made the spread the bake's slowest
/// part).
#[derive(Default)]
struct CellHasher(u64);

impl std::hash::Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    fn write_i32(&mut self, n: i32) {
        self.write_u64(u64::from(n as u32));
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// `values` (one a luxel) each the mean of those on its plane within [`SPREAD`], across the
/// faces the plane is cut into, by how near (a tent): the plane's 16-unit cells summed, each
/// taken where its luxels' middle is.
fn spread<T: Copy + Send + Sync + std::ops::Mul<f32, Output = T> + std::ops::Add<Output = T>>(luxels: &[Luxel], values: &[T]) -> Vec<T> {
    let mut cells: HashMap<CellKey, (T, Vec3, u32), std::hash::BuildHasherDefault<CellHasher>> = HashMap::default();
    for (l, &v) in luxels.iter().zip(values) {
        cells.entry(cell_of(l, 0, 0)).and_modify(|(sum, at, n)| (*sum, *at, *n) = (*sum + v, *at + l.point, *n + 1)).or_insert((v, l.point, 1));
    }
    let reach = (SPREAD / 16.0).ceil() as i32;
    parallel_zip(luxels, values, |l, &own| {
        let (mut sum, mut total) = (own * 0.0, 0.0);
        for du in -reach..=reach {
            for dv in -reach..=reach {
                let Some(&(s, at, n)) = cells.get(&cell_of(l, du, dv)) else { continue };
                let w = 1.0 - (at / n as f32).distance(l.point) / SPREAD;
                if w > 0.0 {
                    (sum, total) = (sum + s * w, total + w * n as f32);
                }
            }
        }
        if total > 0.0 { sum * (1.0 / total) } else { own }
    })
}

/// The directions over a half-sphere around +z, as many towards each part as light from it
/// counts (cosine-weighted; a golden-angle spiral).
fn half_sphere() -> [Vec3; RAYS] {
    std::array::from_fn(|k| {
        let u = (k as f32 + 0.5) / RAYS as f32;
        let (r, phi) = (u.sqrt(), k as f32 * 2.399_963);
        Vec3::new(r * phi.cos(), r * phi.sin(), (1.0 - u).sqrt())
    })
}

/// Face `f`'s luxels: their texels, where each is sampled (off the face, pulled in from a wall
/// a luxel past the face's edge would sit in) and the face's normal.
fn face_luxels(bsp: &Bsp, world: &World, lightmaps: &Lightmaps, f: usize) -> Vec<Luxel> {
    let (Some(Some(lm)), Some(frame)) = (lightmaps.faces.get(f), Frame::of(bsp, lightmaps, f)) else { return Vec::new() };
    let hull = world.hull(0, 0);
    let mut out = Vec::with_capacity((lm.size.0 * lm.size.1) as usize);
    for j in 0..lm.size.1 {
        for i in 0..lm.size.0 {
            let (i, j) = (i as f32, j as f32);
            let at = |di: f32, dj: f32| frame.point([i + di, j + dj], hull.as_ref());
            out.push(Luxel { texel: (lm.texel.1 + j as u32) as usize * lightmaps.width as usize + (lm.texel.0 + i as u32) as usize, point: at(0.0, 0.0), around: [at(-0.5, -0.5), at(0.5, -0.5), at(-0.5, 0.5), at(0.5, 0.5)], normal: frame.normal });
        }
    }
    out
}

/// A lit face's luxel grid in the world: its normal, where a place of its texture space lies
/// on its plane, its lightmap's corner there, and its middle.
struct Frame {
    normal: Vec3,
    dist: f32,
    solve: Mat3,
    /// The first luxel's place in texture space, the texture axes' offsets taken off.
    corner: [f32; 2],
    middle: Vec3,
}

impl Frame {
    fn of(bsp: &Bsp, lightmaps: &Lightmaps, f: usize) -> Option<Frame> {
        let (lm, face) = (lightmaps.faces.get(f)?.as_ref()?, bsp.faces.get(f)?);
        let (plane, tex) = (bsp.planes.get(usize::from(face.plane))?, bsp.texinfo.get(usize::from(face.texinfo))?);
        let sign = if face.side != 0 { -1.0 } else { 1.0 };
        let normal = Vec3::from(plane.normal) * sign;
        let (s, t) = (Vec3::new(tex.vecs[0][0], tex.vecs[0][1], tex.vecs[0][2]), Vec3::new(tex.vecs[1][0], tex.vecs[1][1], tex.vecs[1][2]));
        let rows = Mat3::from_cols(s, t, normal).transpose();
        if rows.determinant().abs() < 1e-6 {
            return None;
        }
        let corners: Vec<Vec3> = bsp.face_vertices(face).map(Vec3::from).collect();
        let middle = corners.iter().copied().sum::<Vec3>() / corners.len().max(1) as f32;
        Some(Frame { normal, dist: plane.dist * sign, solve: rows.inverse(), corner: [lm.texture_mins[0] as f32 - tex.vecs[0][3], lm.texture_mins[1] as f32 - tex.vecs[1][3]], middle })
    }

    /// Where the grid's place `at` (in luxels from its first, 16 units each) is sampled: off
    /// the face, pulled in from a wall a place past the face's edge would sit in.
    fn point(&self, at: [f32; 2], hull: Option<&gs_world::Hull>) -> Vec3 {
        self.point_off(at, OFF, hull)
    }

    /// [`Frame::point`], `off` the face.
    fn point_off(&self, at: [f32; 2], off: f32, hull: Option<&gs_world::Hull>) -> Vec3 {
        let solid = |p: Vec3| hull.is_some_and(|h| h.point_contents(h.first, p.to_array(), false) == gs_world::contents::SOLID);
        let on = self.solve * Vec3::new(self.corner[0] + at[0] * 16.0, self.corner[1] + at[1] * 16.0, self.dist);
        let mut p = on + self.normal * off;
        for k in 1..=4 {
            if !solid(p) {
                break;
            }
            p = on.lerp(self.middle, k as f32 * 0.25) + self.normal * off;
        }
        p
    }
}

/// The rays across the sun's disc a texel at a shadow's edge is asked along.
const SUN_RAYS: usize = 16;
const _: () = assert!(SUN_RAYS == 16, "a four by four grid of places over a texel");
/// How far off its face a texel of the sun's shadow is asked from: next to nothing (the light
/// around is gathered [`OFF`] off, which would move a shadow's edge as far along the ground as
/// the sun is low).
const SUN_OFF: f32 = 0.125;
/// How near a shadow's edge (texels) a texel is asked across the sun's disc.
const SUN_EDGE: usize = 2;

/// The sun's baked shadow finer than the light around: `sun.fine` texels a luxel each way
/// (CS2's maps bake about a unit a luxel [measured: de_dust2's 8192² lightmaps over its world,
/// a median 0.97 units a luxel]; the engine's lightmaps' 16 left the shadows past the cascades'
/// reach a blur). Per texel of the atlas at that scale, how much of the sun reaches it (255
/// all): its middle everywhere, and along the shadows' edges [`SUN_RAYS`] rays from places
/// all over the texel, across the sun's disc (`sun.angular_diameter`: the penumbra, wider the
/// farther what casts it): an edge's texels hold how much of each the shadow covers. A face
/// turned from the sun is not asked.
fn sun_mask(bsp: &Bsp, world: &World, head: i32, lightmaps: &Lightmaps, sun: Sun) -> Vec<u8> {
    let fine = sun.fine;
    let (width, height) = ((lightmaps.width * fine) as usize, (lightmaps.height * fine) as usize);
    let faces: Vec<usize> = (0..bsp.faces.len()).collect();
    let hull = world.hull(0, 0);
    // The disc's rays: a golden-angle spiral over it, about the way to the sun.
    let towards = sun.towards.normalize_or_zero();
    let side = towards.cross(if towards.z.abs() < 0.9 { Vec3::Z } else { Vec3::X }).normalize_or_zero();
    let up = towards.cross(side);
    let reach = (sun.angular_diameter.to_radians() * 0.5).tan();
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    let disc: [Vec3; SUN_RAYS] = std::array::from_fn(|k| {
        let (r, a) = (((k as f32 + 0.5) / SUN_RAYS as f32).sqrt() * reach, k as f32 * golden);
        (towards + side * (r * a.cos()) + up * (r * a.sin())).normalize()
    });
    // A face's texels: their corner in the atlas, how many across, and how much sun each gets.
    struct Patch {
        at: (u32, u32),
        width: u32,
        lit: Vec<u8>,
    }
    let patches: Vec<Option<Patch>> = parallel(&faces, |&f| {
        let (lm, frame) = (lightmaps.faces.get(f)?.as_ref()?, Frame::of(bsp, lightmaps, f)?);
        if frame.normal.dot(towards) <= 0.0 {
            return None;
        }
        let (w, h) = ((lm.size.0 * fine) as usize, (lm.size.1 * fine) as usize);
        // A place of a fine texel (0.5 its middle), in luxels from the first luxel's middle.
        let point = |a: f32, b: f32| frame.point_off([a / fine as f32 - 0.5, b / fine as f32 - 0.5], SUN_OFF, hull.as_ref());
        let whole: Vec<bool> = (0..w * h).map(|i| reaches(world, head, point((i % w) as f32 + 0.5, (i / w) as f32 + 0.5), towards)).collect();
        let lit = (0..w * h)
            .map(|i| {
                let (a, b) = (i % w, i / w);
                let (rows, columns) = (b.saturating_sub(SUN_EDGE)..(b + SUN_EDGE + 1).min(h), a.saturating_sub(SUN_EDGE)..(a + SUN_EDGE + 1).min(w));
                let edge = reach > 0.0 && rows.flat_map(|y| columns.clone().map(move |x| y * w + x)).any(|k| whole[k] != whole[i]);
                if !edge {
                    return if whole[i] { 255 } else { 0 };
                }
                // Each ray from its own place of the texel (a four by four grid over it): how
                // much of the texel the shadow covers, not whether it covers its middle.
                let seen = disc.iter().enumerate().filter(|&(k, &d)| reaches(world, head, point(a as f32 + ((k % 4) as f32 + 0.5) / 4.0, b as f32 + ((k / 4) as f32 + 0.5) / 4.0), d));
                (seen.count() * 255 / SUN_RAYS) as u8
            })
            .collect();
        Some(Patch { at: (lm.texel.0 * fine, lm.texel.1 * fine), width: w as u32, lit })
    });
    let mut mask = vec![0u8; width * height];
    for p in patches.into_iter().flatten() {
        for (row, part) in p.lit.chunks_exact(p.width as usize).enumerate() {
            let start = (p.at.1 as usize + row) * width + p.at.0 as usize;
            if let Some(to) = mask.get_mut(start..start + part.len()) {
                to.copy_from_slice(part);
            }
        }
    }
    mask
}

/// Where each of the rays from luxel `l` ends (the set turned about the normal by an angle of
/// the luxel's own, so neighbours' rays do not line up).
fn rays_from(bsp: &Bsp, world: &World, head: i32, lightmaps: &Lightmaps, l: &Luxel, rays: &[Vec3; RAYS]) -> Vec<i32> {
    let side = if l.normal.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    let a = l.normal.cross(side).normalize();
    let b = l.normal.cross(a);
    let turn = (l.texel as u32).wrapping_mul(2_654_435_761) as f32 / u32::MAX as f32 * std::f32::consts::TAU;
    let (sin, cos) = turn.sin_cos();
    let (a, b) = (a * cos + b * sin, b * cos - a * sin);
    rays.iter()
        .map(|r| {
            let dir = a * r.x + b * r.y + l.normal * r.z;
            match world.surface_at(head, l.point.to_array(), (l.point + dir * FAR).to_array()) {
                None => SKY,
                Some(f) if world.face_is_sky(f) => SKY,
                Some(f) => texel_at(bsp, lightmaps, f, l.point, dir).map_or(DARK, |t| t as i32),
            }
        })
        .collect()
}

/// Whether the sun reaches `p`: the way towards it escapes to the sky.
fn reaches(world: &World, head: i32, p: Vec3, towards: Vec3) -> bool {
    world.surface_at(head, p.to_array(), (p + towards * FAR).to_array()).is_none_or(|f| world.face_is_sky(f))
}

/// The texel of lit face `f` where the ray from `from` along `dir` meets its plane.
fn texel_at(bsp: &Bsp, lightmaps: &Lightmaps, f: usize, from: Vec3, dir: Vec3) -> Option<usize> {
    let lm = lightmaps.faces.get(f)?.as_ref()?;
    let face = bsp.faces.get(f)?;
    let plane = bsp.planes.get(usize::from(face.plane))?;
    let tex = bsp.texinfo.get(usize::from(face.texinfo))?;
    let n = Vec3::from(plane.normal);
    let along = n.dot(dir);
    if along.abs() < 1e-6 {
        return None;
    }
    let p = from + dir * ((plane.dist - n.dot(from)) / along);
    let coord = |k: usize| p.dot(Vec3::new(tex.vecs[k][0], tex.vecs[k][1], tex.vecs[k][2])) + tex.vecs[k][3];
    let i = (((coord(0) - lm.texture_mins[0] as f32) / 16.0).round().max(0.0) as u32).min(lm.size.0.saturating_sub(1));
    let j = (((coord(1) - lm.texture_mins[1] as f32) / 16.0).round().max(0.0) as u32).min(lm.size.1.saturating_sub(1));
    Some((lm.texel.1 + j) as usize * lightmaps.width as usize + (lm.texel.0 + i) as usize)
}
