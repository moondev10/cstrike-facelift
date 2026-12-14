//! A `csgo_mega` sound event as the stack plays it (`soundstacks/soundstacks_csgo_mega.vsndstck`):
//! the event's fields over the stack's `public` defaults, and the parts of its volume, pitch,
//! position and voice graph inputs played here. Other event types are not played.

use cs2_assets::kv3::Value;
use cs2_assets::sound::Curve;

use crate::mixgroups::Mixer;

/// `block_matching_events`: the event does not start again on the same entity (or near the same
/// place) for a while after it started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blocking {
    /// `block_match_entity`.
    pub entity: bool,
    /// `block_duration`, seconds.
    pub duration: f32,
    /// `block_distance`: 0 matches anywhere.
    pub distance: f32,
}

/// The stack's parameters of one event.
#[derive(Debug, Clone)]
pub struct EventDef {
    /// `vsnd_files_track_01`, one picked at random, never the last one again
    /// (`random_exclusive`).
    pub files: Vec<String>,
    pub volume: f32,
    /// `volume_random_min` / `_max`, added to the volume.
    pub volume_random: (f32, f32),
    pub pitch: f32,
    /// `pitch_random_min` / `_max`, added to the pitch.
    pub pitch_random: (f32, f32),
    /// The event's `mixgroup` in the mixer (`None`: one the mixer does not have, at unity).
    pub mixgroup: Option<usize>,
    /// `distance_volume_mapping_curve` over the distance × `distance_multiplier`, when used.
    pub distance_volume: Option<Curve>,
    pub distance_multiplier: f32,
    /// `distance_unfiltered_stereo_mapping_curve`: how much of the source plays as it is,
    /// unspatialized, by distance (CS2's own guns close up); else none.
    pub unfiltered_stereo: Option<Curve>,
    /// `distance_pitch_mapping_curve`, when used.
    pub distance_pitch: Option<Curve>,
    /// `fadetime_volume_mapping_curve` over the seconds since a stop, when used.
    pub fadetime: Option<Curve>,
    /// `soundevent_01`, started with it when `enable_child_events`.
    pub children: Vec<String>,
    /// `delay`, seconds.
    pub delay: f32,
    /// `position_offset`, added to the source's position.
    pub position_offset: [f32; 3],
    /// `instance_limit`: at most this many of the event on one entity, the oldest stopped
    /// (0: no limit).
    pub instance_limit: usize,
    pub blocking: Option<Blocking>,
    /// `distance_effect_mix`: how much of the voice graph's distance EQ applies.
    pub distance_effect_mix: f32,
    /// `voice_culling_threshold`: a distance volume below it starts no voice.
    pub culling: f32,
    /// `occlusion_intensity`: the occlusion filter's mix (0: not occluded at all).
    pub occlusion_intensity: f32,
    /// `occlusion_frequency_scale`, on the occlusion before the voice graph reads it.
    pub occlusion_frequency_scale: f32,
    /// `reverb_wet`: the share sent to the reverb (with the group's and the preset's).
    pub reverb_wet: f32,
    /// `ducking_bypass`: the share sent past the ducking (the bypass submixes).
    pub ducking_bypass: f32,
    /// `dsp_bypass`: played through `csgo_dsp_bypass` (no voice processing) to the main
    /// graph's `dsp_bypass` submix.
    pub dsp_bypass: bool,
    /// `set_mixlayer_amount_enable`: the layer the event sets, by `time_mixlayer_amount_curve`
    /// over its time.
    pub layer: Option<(usize, Curve)>,
}

/// Curves of the voice graph (`csgo_voice_main.vmix`'s heap), knots `[x, y, slope_in,
/// slope_out]` with the tangents as compiled:
/// - the distance EQ's mix (`$auto:distance` to `audio.EQ82`'s mix, × `distance_effect_mix`);
const DISTANCE_EQ_MIX: [[f32; 4]; 3] = [[300.536_65, 0.0, 0.000_513, 0.000_513], [1_334.525_9, 0.530_201, 0.000_664, 0.000_664], [1_806.797_9, 1.0, 0.000_995, 0.000_995]];
/// - the occlusion filter's cutoff (`eq_occlusion` to `OcclusionFilter`'s cutoff, Hz);
const OCCLUSION_CUTOFF: [[f32; 4]; 5] = [
    [0.0, 22000.0, -10_940.651, -10_940.651],
    [0.640_429, 14_993.289, -10_744.804, -10_744.804],
    [0.805_009, 13_350.336, -9360.613, -9360.613],
    [1.001_789, 11_610.738, -8840.319, -115_735.04],
    [1.096_53, 645.887_2, -115_735.04, -115_735.04],
];
/// - the occluded voice's gain (`eq_occlusion` to the submix copy's volume).
const OCCLUSION_GAIN: [[f32; 4]; 3] = [[0.0, 1.0, -0.203_944, -0.203_944], [0.998_211, 0.796_421, -0.203_944, -14.755_997], [1.033_989, 0.268_482, -14.755_997, -14.755_997]];

/// A voice graph curve: FREE tangents (mode 2), the compiled slopes as they are.
fn graph_curve(knots: &[[f32; 4]]) -> Option<Curve> {
    let knots = knots.iter().map(|k| Value::Array(k.iter().map(|&f| Value::Float(f64::from(f))).chain([Value::Float(2.0), Value::Float(2.0)]).collect())).collect();
    Curve::parse(&Value::Array(knots))
}

/// The voice graph's curves the events are played by.
#[derive(Debug, Clone)]
pub struct GraphCurves {
    pub distance_eq: Curve,
    pub occlusion_cutoff: Curve,
    pub occlusion_gain: Curve,
}

impl GraphCurves {
    pub fn new() -> Option<Self> {
        Some(Self { distance_eq: graph_curve(&DISTANCE_EQ_MIX)?, occlusion_cutoff: graph_curve(&OCCLUSION_CUTOFF)?, occlusion_gain: graph_curve(&OCCLUSION_GAIN)? })
    }
}

fn float(v: &Value, key: &str, default: f32) -> f32 {
    v.float(key).map_or(default, |f| f as f32)
}

fn flag(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// A curve the event uses: its `use_…` flag (default `used`) and at least two knots.
fn curve(v: &Value, key: &str, used: bool) -> Option<Curve> {
    if !flag(v, &format!("use_{key}"), used) {
        return None;
    }
    v.get(key).and_then(Curve::parse)
}

fn names(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

impl EventDef {
    /// An event's fields `v` (base merged) with its mixgroup and layer in `mixer`; `None` for
    /// an event of another stack than `csgo_mega` or without files.
    pub fn parse(v: &Value, mixer: &Mixer) -> Option<Self> {
        if v.str("type") != Some("csgo_mega") {
            return None;
        }
        let files = names(v.get("vsnd_files_track_01"));
        if files.is_empty() {
            return None;
        }
        let offset = v.floats("position_offset");
        let blocking = flag(v, "block_matching_events", true).then(|| Blocking {
            entity: flag(v, "block_match_entity", true),
            duration: float(v, "block_duration", 0.01),
            distance: float(v, "block_distance", 12.0),
        });
        let mixgroup = mixer.group(v.str("mixgroup").unwrap_or("Dialog"));
        let layer = if flag(v, "set_mixlayer_amount_enable", false) {
            let curve = v.get("time_mixlayer_amount_curve").and_then(Curve::parse).or_else(default_layer_curve);
            v.str("set_mixlayer_layer").and_then(|l| mixer.layer(l)).zip(curve)
        } else {
            None
        };
        Some(Self {
            files,
            volume: float(v, "volume", 1.0),
            volume_random: (float(v, "volume_random_min", 0.0), float(v, "volume_random_max", 0.0)),
            pitch: float(v, "pitch", 1.0),
            pitch_random: (float(v, "pitch_random_min", 0.0), float(v, "pitch_random_max", 0.0)),
            mixgroup,
            distance_volume: curve(v, "distance_volume_mapping_curve", true),
            distance_multiplier: float(v, "distance_multiplier", 1.0),
            unfiltered_stereo: curve(v, "distance_unfiltered_stereo_mapping_curve", false),
            distance_pitch: curve(v, "distance_pitch_mapping_curve", false),
            fadetime: curve(v, "fadetime_volume_mapping_curve", true),
            children: if flag(v, "enable_child_events", false) { names(v.get("soundevent_01")) } else { Vec::new() },
            delay: float(v, "delay", 0.0).max(0.0),
            position_offset: [0, 1, 2].map(|i| offset.get(i).copied().unwrap_or(0.0)),
            instance_limit: float(v, "instance_limit", 0.0).max(0.0) as usize,
            blocking,
            distance_effect_mix: float(v, "distance_effect_mix", 1.0),
            culling: float(v, "voice_culling_threshold", 0.001),
            occlusion_intensity: float(v, "occlusion_intensity", 0.0),
            occlusion_frequency_scale: float(v, "occlusion_frequency_scale", 1.0),
            reverb_wet: float(v, "reverb_wet", 0.0),
            ducking_bypass: float(v, "ducking_bypass", 0.0),
            dsp_bypass: float(v, "dsp_bypass", 0.0) != 0.0,
            layer,
        })
    }

    /// The distance volume at `distance` (1 without the curve).
    pub fn distance_volume(&self, distance: f32) -> f32 {
        self.distance_volume.as_ref().map_or(1.0, |c| c.eval(distance * self.distance_multiplier))
    }

    /// `unfiltered_stereo` at `distance`: `invert_scale` of the distance curve over nothing.
    pub fn unfiltered(&self, distance: f32) -> f32 {
        self.unfiltered_stereo.as_ref().map_or(0.0, |c| c.eval(distance * self.distance_multiplier)).clamp(0.0, 1.0)
    }

    /// The pitch scale at `distance` (1 without the curve).
    pub fn distance_pitch(&self, distance: f32) -> f32 {
        self.distance_pitch.as_ref().map_or(1.0, |c| c.eval(distance * self.distance_multiplier))
    }

    /// The fade after a stop `elapsed` seconds ago, and whether it is over; without the curve a
    /// stop is immediate.
    pub fn fade(&self, elapsed: f32) -> (f32, bool) {
        match &self.fadetime {
            Some(c) => (c.eval(elapsed).max(0.0), elapsed >= c.x_max()),
            None => (0.0, true),
        }
    }
}

/// The stack's `time_mixlayer_amount_curve` default: 1 for a second, down to 0 at two.
fn default_layer_curve() -> Option<Curve> {
    let knots = [[0.0, 1.0, 0.0, 0.0, 2.0, 3.0], [1.0, 1.0, 0.0, 0.0, 2.0, 3.0], [2.0, 0.0, 0.0, 0.0, 2.0, 3.0]];
    Curve::parse(&Value::Array(knots.iter().map(|k| Value::Array(k.iter().map(|&f| Value::Float(f)).collect())).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(members: &[(&str, Value)]) -> Value {
        Value::Object(members.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    fn knots(k: &[[f64; 6]]) -> Value {
        Value::Array(k.iter().map(|k| Value::Array(k.iter().map(|&f| Value::Float(f)).collect())).collect())
    }

    #[test]
    fn defaults_and_fields() {
        let mixers = "<!-- kv3 encoding:text:version{e21c7f3c-8a33-41c5-9977-a76d3a32aa0d} format:generic:version{7412167c-06e9-4698-aff2-e63eb59037e7} -->\n{ MixGroups = [ { name = \"Weapons\" } ] SoundMixers = { Default_Mix = [ { mixgroup = \"Weapons\" vol = 0.6 } ] } MixLayers = { Shockwave = { Mixers = [ { mixgroup = \"Weapons\" vol = 0.0 } ] } } }";
        let Ok(mixers) = cs2_assets::kv3::parse_text(mixers) else { panic!("not parsed") };
        let groups = Mixer::parse(&mixers);
        let ak = obj(&[
            ("type", Value::String("csgo_mega".into())),
            ("volume", Value::Float(1.1)),
            ("mixgroup", Value::String("Weapons".into())),
            ("block_matching_events", Value::Bool(false)),
            ("enable_child_events", Value::Bool(true)),
            ("soundevent_01", Value::Array(vec![Value::String("Weapon_AK47.SingleDistant".into())])),
            ("instance_limit", Value::Float(1.0)),
            ("position_offset", Value::Array(vec![Value::Int(0), Value::Int(0), Value::Int(60)])),
            ("vsnd_files_track_01", Value::Array(vec![Value::String("sounds/weapons/ak47/ak47_01.vsnd".into())])),
            ("distance_volume_mapping_curve", knots(&[[25.0, 0.8, 0.04, 0.04, 1.0, 1.0], [30.0, 1.0, 0.001327, 0.001327, 1.0, 1.0], [175.714279, 1.0, -0.000949, -0.000646, 2.0, 1.0], [440.0, 0.735294, -0.000602, -0.000602, 1.0, 1.0], [1288.0, 0.330882, -0.00035, -0.00035, 1.0, 1.0], [2500.0, 0.014706, -0.000156, -0.000156, 2.0, 3.0]])),
            ("use_distance_unfiltered_stereo_mapping_curve", Value::Bool(true)),
            ("distance_unfiltered_stereo_mapping_curve", knots(&[[35.10849, 1.0, 0.0, -0.003775, 0.0, 0.0], [300.0, 0.0, 0.0, 0.0, 2.0, 3.0], [300.000092, 0.0, 0.0, 0.0, 0.0, 0.0]])),
            ("use_fadetime_volume_mapping_curve", Value::Bool(false)),
            ("reverb_wet", Value::Float(0.5)),
            ("set_mixlayer_amount_enable", Value::Bool(true)),
            ("set_mixlayer_layer", Value::String("Shockwave".into())),
        ]);
        let Some(e) = EventDef::parse(&ak, &groups) else { panic!("not parsed") };
        assert_eq!((e.volume, e.mixgroup, e.instance_limit, e.position_offset, e.reverb_wet), (1.1, Some(0), 1, [0.0, 0.0, 60.0], 0.5));
        // A layer without its curve takes the stack's: 1 for a second, 0 at two.
        let Some((layer, curve)) = &e.layer else { panic!("no layer") };
        assert_eq!((*layer, curve.eval(0.5), curve.eval(2.0)), (0, 1.0, 0.0));
        assert_eq!(e.children, ["Weapon_AK47.SingleDistant"]);
        assert!(e.blocking.is_none() && e.fadetime.is_none());
        assert!((e.distance_volume(800.0) - 0.537_568).abs() < 1e-5);
        assert!((e.unfiltered(100.0) - 0.709_715).abs() < 1e-5 && e.unfiltered(10.0) == 1.0);
        // The stack's defaults: blocking on the entity for 10 ms within 12 units, the "Dialog"
        // group (not in the mixer: at unity), no distance curve, no reverb, no layer.
        let plain = obj(&[("type", Value::String("csgo_mega".into())), ("vsnd_files_track_01", Value::String("sounds/x.vsnd".into()))]);
        let Some(p) = EventDef::parse(&plain, &groups) else { panic!("not parsed") };
        assert_eq!(p.blocking, Some(Blocking { entity: true, duration: 0.01, distance: 12.0 }));
        assert_eq!((p.mixgroup, p.distance_volume(5000.0), p.unfiltered(0.0), p.fade(0.0), p.reverb_wet, p.dsp_bypass), (None, 1.0, 0.0, (0.0, true), 0.0, false));
        assert!(p.layer.is_none());
        // Another stack's event, or one without files, is not played.
        assert!(EventDef::parse(&obj(&[("type", Value::String("csgo_music".into()))]), &groups).is_none());
        assert!(EventDef::parse(&obj(&[("type", Value::String("csgo_mega".into()))]), &groups).is_none());
    }

    #[test]
    fn graph_curves() {
        let Some(c) = GraphCurves::new() else { panic!("no curves") };
        let eq = &c.distance_eq;
        assert_eq!((eq.eval(0.0), eq.eval(300.0), eq.eval(5000.0)), (0.0, 0.0, 1.0));
        assert!((eq.eval(1_334.525_9) - 0.530_201).abs() < 1e-5);
        // Unoccluded: no filter, full volume; fully: about 11.6 kHz and −2 dB; past it, muffled.
        assert_eq!((c.occlusion_cutoff.eval(0.0), c.occlusion_gain.eval(0.0)), (22000.0, 1.0));
        assert!((c.occlusion_cutoff.eval(1.001_789) - 11_610.738).abs() < 0.5);
        assert!((c.occlusion_gain.eval(0.998_211) - 0.796_421).abs() < 1e-5);
        assert!(c.occlusion_cutoff.eval(1.2) < 700.0);
    }
}
