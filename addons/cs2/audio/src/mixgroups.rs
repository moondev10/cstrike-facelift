//! CS2's mixer (`scripts/soundmixers.txt`, as `soundsystem.dll` reads it): the mixgroups and
//! their parents, the `Default_Mix` mixer, the mix layers whose amounts move the groups'
//! volumes (`0x33e70`), a group's volume and reverb share through its parents (`0x36230`), and
//! `soundstacks/dsp_mix_modifiers.vdata`'s reverb share of each group in each preset
//! (`soundmixer_get_dsp_mixgroup_modifier`, `0xd2e50` / `0x1cb10`).

use std::collections::HashMap;

use cs2_assets::kv3::Value;

use crate::vmix::name_hash;

/// A group's values in a mixer or a layer; `vol < 0` where it does not list the group.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    vol: f32,
    lvl: f32,
    dsp: f32,
    solo: f32,
    mute: f32,
}

const UNLISTED: Row = Row { vol: -1.0, lvl: -1.0, dsp: -1.0, solo: -1.0, mute: -1.0 };

/// A group's volume and reverb share now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Resolved {
    pub vol: f32,
    pub dsp: f32,
}

/// The mixgroups, `Default_Mix` and the layers.
#[derive(Debug, Clone, Default)]
pub struct Mixer {
    names: Vec<String>,
    by_name: HashMap<String, usize>,
    parents: Vec<Option<usize>>,
    mix: Vec<Row>,
    layers: Vec<(String, Vec<Row>)>,
}

fn rows(list: &[Value], by_name: &HashMap<String, usize>, count: usize) -> Vec<Row> {
    let mut out = vec![UNLISTED; count];
    for r in list {
        let Some(&g) = r.str("mixgroup").and_then(|n| by_name.get(&n.to_ascii_lowercase())) else { continue };
        let f = |key: &str, default: f32| r.float(key).map_or(default, |v| v as f32);
        out[g] = Row { vol: f("vol", 1.0), lvl: f("lvl", 1.0), dsp: f("dsp", 1.0), solo: f("solo", 0.0), mute: f("mute", 0.0) };
    }
    out
}

impl Mixer {
    /// `soundmixers.txt` parsed.
    pub fn parse(v: &Value) -> Self {
        let groups = v.array("MixGroups");
        let names: Vec<String> = groups.iter().filter_map(|g| g.str("name")).map(str::to_owned).collect();
        let by_name: HashMap<String, usize> = names.iter().enumerate().map(|(i, n)| (n.to_ascii_lowercase(), i)).collect();
        let parents = groups.iter().filter(|g| g.str("name").is_some()).map(|g| g.str("parent").and_then(|p| by_name.get(&p.to_ascii_lowercase()).copied())).collect();
        let mix = v.get("SoundMixers").map(|m| rows(m.array("Default_Mix"), &by_name, names.len())).unwrap_or_else(|| vec![UNLISTED; names.len()]);
        let layers = v.get("MixLayers").map(Value::members).unwrap_or_default().iter().map(|(name, l)| (name.clone(), rows(l.array("Mixers"), &by_name, names.len()))).collect();
        Self { names, by_name, parents, mix, layers }
    }

    pub fn group(&self, name: &str) -> Option<usize> {
        self.by_name.get(&name.to_ascii_lowercase()).copied()
    }

    pub fn layer(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    fn parent(&self, g: usize) -> Option<usize> {
        self.parents.get(g).copied().flatten()
    }

    /// Every group's volume and reverb share with the layers at `amounts`.
    pub fn resolve(&self, amounts: &[f32]) -> Vec<Resolved> {
        let n = self.names.len();
        // The master layer: each group from unity, moved by each layer listing it by its
        // amount's share (amount² over the sum of the amounts of the layers listing it).
        let mut master = vec![Row { vol: 1.0, lvl: 1.0, dsp: 1.0, solo: 0.0, mute: 0.0 }; n];
        for (g, m) in master.iter_mut().enumerate() {
            let sum: f32 = self.layers.iter().zip(amounts).filter(|((_, rows), _)| rows[g].vol >= 0.0).map(|(_, &a)| a).sum();
            if sum <= 0.0 {
                continue;
            }
            for ((_, rows), &a) in self.layers.iter().zip(amounts) {
                let r = rows[g];
                if r.vol < 0.0 {
                    continue;
                }
                let w = a / sum * a;
                m.vol = (m.vol + (r.vol - 1.0) * w).clamp(0.0, 1.0);
                m.lvl = (m.lvl + (r.lvl - 1.0) * w).clamp(0.0, 1.0);
                m.dsp = (m.dsp + (r.dsp - 1.0) * w).clamp(0.0, 1.0);
                m.solo = (m.solo + r.solo * w).clamp(0.0, 1.0);
                m.mute = (m.mute + r.mute * w).clamp(0.0, 1.0);
            }
        }
        let mut memo: Vec<Option<Resolving>> = vec![None; n];
        (0..n).map(|g| self.resolving(g, &master, &mut memo, 0)).map(|r| Resolved { vol: r.vol, dsp: r.dsp }).collect()
    }

    /// A group through its parents: the layers' values multiplied down the chain, times the
    /// mixer's own and the parent's resolved values; a group the mixer does not list is at
    /// unity (`snd_mixer_master_dsp`'s 1 applied).
    fn resolving(&self, g: usize, master: &[Row], memo: &mut Vec<Option<Resolving>>, depth: u32) -> Resolving {
        if let Some(r) = memo[g] {
            return r;
        }
        let parent = match self.parent(g) {
            Some(p) if depth < 16 => self.resolving(p, master, memo, depth + 1),
            _ => Resolving::UNITY,
        };
        let mix = self.mix[g];
        let r = if mix.vol < 0.0 {
            Resolving::UNITY
        } else {
            let m = master[g];
            let chain_vol = parent.chain_vol * m.vol;
            let chain_dsp = parent.chain_dsp * m.dsp;
            let mute = m.mute.max(parent.mute).clamp(0.0, 1.0);
            Resolving { vol: chain_vol * mix.vol * parent.vol * (1.0 - mute), dsp: chain_dsp * mix.dsp * parent.dsp, chain_vol, chain_dsp, mute }
        };
        memo[g] = Some(r);
        r
    }
}

#[derive(Debug, Clone, Copy)]
struct Resolving {
    vol: f32,
    dsp: f32,
    chain_vol: f32,
    chain_dsp: f32,
    mute: f32,
}

impl Resolving {
    const UNITY: Self = Self { vol: 1.0, dsp: 1.0, chain_vol: 1.0, chain_dsp: 1.0, mute: 0.0 };
}

/// `snd_dsp_distance_min` / `_max`: the reverb modifier goes from its near value to its far
/// one between these distances.
const DSP_DISTANCE: (f32, f32) = (20.0, 2000.0);

/// `dsp_mix_modifiers.vdata`: per preset (by name hash), each group's far and near reverb
/// share.
#[derive(Debug, Clone, Default)]
pub struct DspModifiers {
    table: HashMap<u32, HashMap<String, (f32, f32)>>,
}

impl DspModifiers {
    pub fn parse(data: &Value) -> Self {
        let root = data.get("root").unwrap_or(data);
        let table = root
            .array("m_table")
            .iter()
            .filter_map(|e| {
                let name = e.str("m_dspName")?;
                let rows = e.array("m_modifiers").iter().filter_map(|m| Some((m.str("m_mixgroup")?.to_ascii_lowercase(), (m.float("m_flModifier").map_or(1.0, |v| v as f32), m.float("m_flModifierMin").map_or(0.0, |v| v as f32))))).collect();
                Some((name_hash(name), rows))
            })
            .collect();
        Self { table }
    }

    /// Group `g`'s reverb share in preset `effect` at `distance`: its row and its parents'
    /// multiplied, near to far over the distance range; 1 where the preset has no row.
    pub fn get(&self, effect: u32, mixer: &Mixer, g: Option<usize>, distance: f32) -> f32 {
        let Some(rows) = self.table.get(&effect) else { return 1.0 };
        let (mut far, mut near) = (1.0, 1.0);
        let mut at = g;
        let mut depth = 0;
        while let Some(i) = at {
            if let Some(&(f, n)) = mixer.names.get(i).and_then(|name| rows.get(&name.to_ascii_lowercase())) {
                far *= f;
                near *= n;
            }
            at = mixer.parent(i);
            depth += 1;
            if depth > 16 {
                break;
            }
        }
        let t = ((distance - DSP_DISTANCE.0) / (DSP_DISTANCE.1 - DSP_DISTANCE.0)).clamp(0.0, 1.0);
        near + (far - near) * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(members: &[(&str, Value)]) -> Value {
        Value::Object(members.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    fn row(group: &str, vol: f64, dsp: f64) -> Value {
        obj(&[("mixgroup", Value::String(group.to_owned())), ("vol", Value::Float(vol)), ("lvl", Value::Float(1.0)), ("dsp", Value::Float(dsp)), ("solo", Value::Float(0.0)), ("mute", Value::Float(0.0))])
    }

    fn mixer() -> Mixer {
        let groups = Value::Array(vec![
            obj(&[("name", Value::String("All".to_owned()))]),
            obj(&[("name", Value::String("Weapons".to_owned())), ("parent", Value::String("All".to_owned()))]),
            obj(&[("name", Value::String("World".to_owned())), ("parent", Value::String("All".to_owned()))]),
        ]);
        let mixers = obj(&[("Default_Mix", Value::Array(vec![row("All", 1.0, 0.8), row("Weapons", 0.6, 1.0)]))]);
        let layers = obj(&[("DeathFadeLayer", obj(&[("Mixers", Value::Array(vec![row("Weapons", 0.5, 1.0)]))]))]);
        Mixer::parse(&obj(&[("MixGroups", groups), ("SoundMixers", mixers), ("MixLayers", layers)]))
    }

    /// A group's volume is the mixer's times its parent's; its reverb share likewise; a group
    /// the mixer leaves out is at unity; a layer at an amount moves the volume toward its own by
    /// that amount.
    #[test]
    fn resolves_through_parents_and_layers() {
        let m = mixer();
        let (weapons, world) = (m.group("weapons").unwrap_or(9), m.group("WORLD").unwrap_or(9));
        let r = m.resolve(&[0.0]);
        assert!((r[weapons].vol - 0.6).abs() < 1e-6 && (r[weapons].dsp - 0.8).abs() < 1e-6, "{:?}", r[weapons]);
        assert_eq!(r[world], Resolved { vol: 1.0, dsp: 1.0 });
        let r = m.resolve(&[0.4]);
        assert!((r[weapons].vol - 0.6 * (1.0 - 0.5 * 0.4)).abs() < 1e-6, "{:?}", r[weapons]);
    }

    /// The reverb modifier multiplies a group's row by its parents' and goes from near to far.
    #[test]
    fn dsp_modifier() {
        let m = mixer();
        let modifier = |group: &str, far: f64, near: f64| obj(&[("m_mixgroup", Value::String(group.to_owned())), ("m_flModifier", Value::Float(far)), ("m_flModifierMin", Value::Float(near))]);
        let entry = obj(&[("m_dspName", Value::String("reverb_6_largeRoom".to_owned())), ("m_modifiers", Value::Array(vec![modifier("Weapons", 0.4, 0.4), modifier("All", 0.0, 0.2)]))]);
        let d = DspModifiers::parse(&obj(&[("root", obj(&[("m_table", Value::Array(vec![entry]))]))]));
        let effect = name_hash("reverb_6_largeRoom");
        let w = m.group("Weapons");
        assert!((d.get(effect, &m, w, 0.0) - 0.08).abs() < 1e-6);
        assert!(d.get(effect, &m, w, 3000.0).abs() < 1e-6);
        assert!((d.get(name_hash("reverb_0_null"), &m, w, 0.0) - 1.0).abs() < 1e-6);
    }
}
