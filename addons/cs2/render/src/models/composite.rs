//! Running a composite material ([`cs2_assets::compmat`]) for one item: its containers filled
//! from the target material, the materials they name and loose variables (the item's wear and
//! seed), then its mutators building the output material. Textures it generates are rendered by
//! a [`Generator`] (the paint's composite shader on the GPU); the rest is bookkeeping, kept free
//! of the GPU so it can be checked on its own.

use std::collections::HashMap;

use cs2_assets::Material;
use cs2_assets::compmat::{CompositeMaterial, Condition, Container, Mutator, MutatorKind, Procedure, Source, Variable, VariableValue};

/// Textures CS2 renders at 4096² are made at most this size (VRAM).
pub const MAX_RESOLUTION: u32 = 2048;

#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    Int(i64),
    Bool(bool),
    Float([f32; 4]),
    Texture(Tex),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tex {
    /// A texture resource (`….vtex`).
    Resource(String),
    /// A texture resource the composite material declares a colour input: read as sRGB,
    /// whatever the shader's slot says.
    Color(String),
    /// One the [`Generator`] made (its id).
    Generated(usize),
}

impl Prop {
    /// Numbers as four floats (for shader variables).
    pub fn number(&self) -> Option<[f32; 4]> {
        match *self {
            Prop::Int(i) => Some([i as f32; 4]),
            Prop::Bool(b) => Some([if b { 1.0 } else { 0.0 }; 4]),
            Prop::Float(f) => Some(f),
            _ => None,
        }
    }

    /// A condition's comparison: `"1"`, `"true"`, a number or a path.
    fn equals(&self, value: &str) -> bool {
        let truth = match value {
            "true" => Some(1.0),
            "false" => Some(0.0),
            v => v.parse::<f32>().ok(),
        };
        match self {
            Prop::Int(_) | Prop::Bool(_) | Prop::Float(_) => truth.zip(self.number()).is_some_and(|(t, n)| t == n[0]),
            Prop::Texture(Tex::Resource(p) | Tex::Color(p)) | Prop::Text(p) => p == value,
            Prop::Texture(Tex::Generated(_)) => false,
        }
    }
}

/// A material's (or container's) properties: its parameters and attributes by name, and its
/// shader.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bag {
    pub shader: String,
    pub props: Vec<(String, Prop)>,
}

impl Bag {
    pub fn from_material(m: &Material) -> Self {
        let mut bag = Bag { shader: m.shader.clone(), props: Vec::new() };
        bag.props.extend(m.ints.iter().map(|(k, v)| (k.clone(), Prop::Int(*v))));
        bag.props.extend(m.floats.iter().map(|(k, v)| (k.clone(), Prop::Float([*v; 4]))));
        bag.props.extend(m.vectors.iter().map(|(k, v)| (k.clone(), Prop::Float(*v))));
        bag.props.extend(m.textures.iter().map(|(k, v)| (k.clone(), Prop::Texture(Tex::Resource(v.clone())))));
        bag.props.extend(m.strings.iter().map(|(k, v)| (k.clone(), Prop::Text(v.clone()))));
        bag.props.extend(m.int_attributes.iter().map(|(k, v)| (k.clone(), Prop::Int(*v))));
        bag.props.extend(m.float_attributes.iter().map(|(k, v)| (k.clone(), Prop::Float([*v; 4]))));
        bag
    }

    pub fn get(&self, name: &str) -> Option<&Prop> {
        self.props.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    pub fn set(&mut self, name: &str, value: Prop) {
        match self.props.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = value,
            None => self.props.push((name.to_owned(), value)),
        }
    }

    /// An integer parameter (features are ints, bools count).
    pub fn int(&self, name: &str) -> Option<i64> {
        match self.get(name)? {
            Prop::Int(i) => Some(*i),
            Prop::Bool(b) => Some(i64::from(*b)),
            Prop::Float(f) => Some(f[0] as i64),
            _ => None,
        }
    }
}

/// Renders a generated texture: the material `bag` (its shader and parameters) at
/// `resolution`², for parameter `param` of the output. Returns its id.
pub trait Generator {
    fn generate(&mut self, bag: &Bag, resolution: u32, param: &str) -> Option<usize>;
}

/// What the composite material needs from outside: documents and materials by path.
pub trait Sources {
    fn composite(&mut self, path: &str) -> Option<CompositeMaterial>;
    fn material(&mut self, path: &str) -> Option<Material>;
}

/// The item the skin is made for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Instance {
    pub seed: u32,
    pub wear: f32,
}

/// A container's properties, with the bounds its loose variables roll within.
struct Store {
    bag: Bag,
    bounds: HashMap<String, ([f32; 4], [f32; 4])>,
}

/// The output material for `target` (and the target as the instance draws it) under the
/// composite material `doc`; `None` when no procedure applies to the target.
pub fn apply(doc: &CompositeMaterial, target: &Material, instance: Instance, loader: &mut dyn Sources, generator: &mut dyn Generator) -> Option<Bag> {
    let target_bag = Bag::from_material(target);
    let mut out = None;
    for procedure in flatten(doc, loader, 0) {
        if !procedure.filters.iter().all(|f| target_bag.get(&f.attribute).is_some() == f.pass_when_true) {
            continue;
        }
        let mut boxes: HashMap<String, Store> = procedure.containers.iter().map(|c| (c.alias.clone(), fill(c, &target_bag, instance, loader))).collect();
        let mut current = Bag::default();
        run(&procedure.mutators, &mut current, &mut boxes, generator);
        out = Some(current);
    }
    out
}

/// The procedures to run: a procedure that includes others runs theirs with its containers in
/// place of theirs (same alias), then its own mutators.
fn flatten(doc: &CompositeMaterial, loader: &mut dyn Sources, depth: u32) -> Vec<Procedure> {
    let mut out = Vec::new();
    for p in &doc.procedures {
        if p.includes.is_empty() || depth > 4 {
            out.push(p.clone());
            continue;
        }
        for include in &p.includes {
            let Some(inner) = loader.composite(include) else {
                log::warn!("CS2 skin: {include} missing");
                continue;
            };
            for mut q in flatten(&inner, loader, depth + 1) {
                for c in &p.containers {
                    match q.containers.iter_mut().find(|d| d.alias == c.alias) {
                        Some(d) => *d = c.clone(),
                        None => q.containers.push(c.clone()),
                    }
                }
                q.filters.extend(p.filters.iter().cloned());
                q.mutators.extend(p.mutators.iter().cloned());
                out.push(q);
            }
        }
    }
    out
}

fn fill(c: &Container, target: &Bag, instance: Instance, loader: &mut dyn Sources) -> Store {
    let mut b = Store { bag: Bag::default(), bounds: HashMap::new() };
    let material = |path: &str, loader: &mut dyn Sources| loader.material(path).map(|m| Bag::from_material(&m)).unwrap_or_default();
    match &c.source {
        Source::Target | Source::TargetInstance => b.bag = target.clone(),
        Source::MaterialFromTargetAttr(attr) => {
            if let Some(Prop::Text(path)) = target.get(attr) {
                b.bag = material(path, loader);
            }
        }
        Source::VariableFromTargetAttr(attr) => {
            if let Some(v) = target.get(attr) {
                b.bag.set(attr, v.clone());
            }
        }
        Source::Material(path) => b.bag = material(path, loader),
        Source::Loose(vars) => {
            for v in vars {
                if let VariableValue::Material(path) = &v.value {
                    let m = material(path, loader);
                    b.bag.shader = m.shader;
                    b.bag.props.extend(m.props);
                }
                b.bag.set(&v.name, value(v));
                if let Some(bounds) = v.bounds {
                    b.bounds.insert(v.name.clone(), bounds);
                }
            }
        }
    }
    if c.alias == "econ_instance" {
        b.bag.set("g_nRandomSeed", Prop::Int(i64::from(instance.seed)));
        b.bag.set("g_nRandomSeedAlt", Prop::Int(i64::from(instance.seed)));
        b.bag.set("g_flWearAmount", Prop::Float([instance.wear; 4]));
    }
    b
}

fn value(v: &Variable) -> Prop {
    match &v.value {
        VariableValue::Int(i) => Prop::Int(*i),
        VariableValue::Bool(b) => Prop::Bool(*b),
        VariableValue::Float(f) => Prop::Float(*f),
        VariableValue::Texture { path, color: true } => Prop::Texture(Tex::Color(path.clone())),
        VariableValue::Texture { path, color: false } => Prop::Texture(Tex::Resource(path.clone())),
        VariableValue::Material(m) => Prop::Text(m.clone()),
    }
}

fn passes(conditions: &[Condition], boxes: &HashMap<String, Store>) -> bool {
    conditions.iter().all(|c| {
        let prop = boxes.get(&c.container).and_then(|b| b.bag.get(&c.variable));
        let test = match &c.equals {
            Some(v) => prop.is_some_and(|p| p.equals(v)),
            None => prop.is_some(),
        };
        test == c.pass_when_true
    })
}

fn run(mutators: &[Mutator], current: &mut Bag, boxes: &mut HashMap<String, Store>, generator: &mut dyn Generator) {
    for m in mutators {
        if !passes(&m.conditions, boxes) {
            continue;
        }
        match &m.kind {
            MutatorKind::Init { container } => *current = boxes.get(container).map(|b| b.bag.clone()).unwrap_or_default(),
            MutatorKind::CopyProperty { container, property, target } => {
                let Some(v) = boxes.get(container).and_then(|b| b.bag.get(property)).cloned() else { continue };
                match target.split_once('.') {
                    Some((alias, name)) if boxes.contains_key(alias) => {
                        if let Some(b) = boxes.get_mut(alias) {
                            b.bag.set(name, v);
                        }
                    }
                    _ => current.set(target, v),
                }
            }
            // Parameters, not the features (`F_*`), which the recipes set themselves.
            MutatorKind::CopyMatchingKeys { container } => {
                let Some(b) = boxes.get(container) else { continue };
                for (k, v) in b.bag.props.iter().filter(|(k, _)| !k.starts_with("F_")) {
                    current.set(k, v.clone());
                }
            }
            MutatorKind::SetValue(v) => current.set(&v.name, value(v)),
            MutatorKind::GenerateTexture { target, container, resolution, instructions } => {
                let mut temp = boxes.get(container).map(|b| b.bag.clone()).unwrap_or_default();
                run(instructions, &mut temp, boxes, generator);
                match generator.generate(&temp, (*resolution).min(MAX_RESOLUTION), target) {
                    Some(id) => current.set(target, Prop::Texture(Tex::Generated(id))),
                    None => log::warn!("CS2 skin: {target} not generated ({})", temp.shader),
                }
            }
            MutatorKind::RandomRoll { seed, variables } => roll(seed, variables, boxes),
            MutatorKind::Conditional(inner) => run(inner, current, boxes, generator),
            MutatorKind::Unknown(kind) => log::debug!("CS2 skin: mutator {kind} skipped"),
        }
    }
}

/// Rolls each `container.variable.components` within its bounds, seeded by the item.
fn roll(seed: &str, variables: &[String], boxes: &mut HashMap<String, Store>) {
    let seed = seed.split_once('.').and_then(|(alias, name)| boxes.get(alias)?.bag.int(name)).unwrap_or(0);
    let mut rng = UniformRandom::new(seed as i32);
    for path in variables {
        let mut parts = path.split('.');
        let (Some(alias), Some(name)) = (parts.next(), parts.next()) else { continue };
        let swizzle = parts.next().unwrap_or("x");
        let Some(b) = boxes.get_mut(alias) else { continue };
        let Some(&(lo, hi)) = b.bounds.get(name) else { continue };
        let mut v = b.bag.get(name).and_then(Prop::number).unwrap_or_default();
        for c in swizzle.chars() {
            let i = match c {
                'x' => 0,
                'y' => 1,
                'z' => 2,
                _ => 3,
            };
            v[i] = rng.float(lo[i], hi[i]);
        }
        b.bag.set(name, Prop::Float(v));
    }
}

/// Source's `CUniformRandomStream` (Park–Miller with a Bays–Durham shuffle).
struct UniformRandom {
    idum: i32,
    iy: i32,
    iv: [i32; 32],
}

impl UniformRandom {
    const IA: i32 = 16807;
    const IM: i32 = 2_147_483_647;
    const IQ: i32 = 127_773;
    const IR: i32 = 2836;
    const NDIV: i32 = 1 + (Self::IM - 1) / 32;

    fn new(seed: i32) -> Self {
        Self { idum: if seed < 0 { seed } else { seed.wrapping_neg() }, iy: 0, iv: [0; 32] }
    }

    fn step(&mut self) {
        let k = self.idum / Self::IQ;
        self.idum = Self::IA.wrapping_mul(self.idum - k * Self::IQ).wrapping_sub(Self::IR.wrapping_mul(k));
        if self.idum < 0 {
            self.idum = self.idum.wrapping_add(Self::IM);
        }
    }

    fn next(&mut self) -> i32 {
        if self.idum <= 0 || self.iy == 0 {
            self.idum = if self.idum.wrapping_neg() < 1 { 1 } else { self.idum.wrapping_neg() };
            for j in (0..32 + 8).rev() {
                self.step();
                if j < 32 {
                    self.iv[j] = self.idum;
                }
            }
            self.iy = self.iv[0];
        }
        self.step();
        let j = (self.iy / Self::NDIV).rem_euclid(32) as usize;
        self.iy = self.iv[j];
        self.iv[j] = self.idum;
        self.iy
    }

    fn float(&mut self, lo: f32, hi: f32) -> f32 {
        let f = (self.next() as f32 / Self::IM as f32).min(1.0 - 1.2e-7);
        lo + f * (hi - lo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cs2_assets::compmat::{Container, MatchFilter};

    struct Files;

    impl Sources for Files {
        fn composite(&mut self, path: &str) -> Option<CompositeMaterial> {
            (path == "shared.vcompmat").then(|| CompositeMaterial {
                procedures: vec![Procedure {
                    filters: vec![MatchFilter { attribute: "composite_inputs".into(), pass_when_true: true }, MatchFilter { attribute: "scope_material".into(), pass_when_true: false }],
                    includes: vec![],
                    containers: vec![
                        Container { alias: "target".into(), source: Source::Target },
                        Container { alias: "paint".into(), source: Source::Material("placeholder.vmat".into()) },
                        Container { alias: "inputs".into(), source: Source::MaterialFromTargetAttr("composite_inputs".into()) },
                        Container {
                            alias: "econ_instance".into(),
                            source: Source::Loose(vec![Variable { name: "g_vPatternTexCoordOffset".into(), value: VariableValue::Float([0.0; 4]), bounds: Some(([0.0; 4], [1.0; 4])) }]),
                        },
                    ],
                    mutators: vec![
                        Mutator { kind: MutatorKind::RandomRoll { seed: "econ_instance.g_nRandomSeed".into(), variables: vec!["econ_instance.g_vPatternTexCoordOffset.xy".into()] }, conditions: vec![] },
                        Mutator { kind: MutatorKind::Init { container: "target".into() }, conditions: vec![] },
                        Mutator {
                            kind: MutatorKind::GenerateTexture {
                                target: "g_tColor".into(),
                                container: "paint".into(),
                                resolution: 4096,
                                instructions: vec![
                                    Mutator { kind: MutatorKind::CopyMatchingKeys { container: "inputs".into() }, conditions: vec![] },
                                    Mutator { kind: MutatorKind::CopyMatchingKeys { container: "econ_instance".into() }, conditions: vec![] },
                                ],
                            },
                            conditions: vec![],
                        },
                        Mutator {
                            kind: MutatorKind::CopyProperty { container: "paint".into(), property: "g_tNormal".into(), target: "g_tNormal".into() },
                            conditions: vec![Condition { container: "paint".into(), variable: "F_OVERRIDE_NORMAL".into(), equals: Some("1".into()), pass_when_true: true }],
                        },
                    ],
                }],
            })
        }

        fn material(&mut self, path: &str) -> Option<Material> {
            let mut m = Material { name: path.into(), shader: String::new(), textures: vec![], ints: vec![], floats: vec![], vectors: vec![], dynamic: vec![], strings: vec![], int_attributes: vec![], float_attributes: vec![] };
            match path {
                "paint.vmat" => {
                    m.shader = "csgo_customweapon.vfx".into();
                    m.ints.push(("F_PAINT_STYLE".into(), 6));
                    m.ints.push(("F_OVERRIDE_NORMAL".into(), 0));
                    m.textures.push(("g_tNormal".into(), "paint_normal.vtex".into()));
                }
                "inputs.vmat" => {
                    m.ints.push(("F_SEPARATE_CHANNEL_INPUTS".into(), 1));
                    m.floats.push(("g_flUvScale1".into(), 0.5));
                }
                _ => return None,
            }
            Some(m)
        }
    }

    #[derive(Default)]
    struct Recorder(Vec<(Bag, u32, String)>);

    impl Generator for Recorder {
        fn generate(&mut self, bag: &Bag, resolution: u32, param: &str) -> Option<usize> {
            self.0.push((bag.clone(), resolution, param.to_owned()));
            Some(self.0.len() - 1)
        }
    }

    #[test]
    fn included_recipes_run_with_the_skin_containers() {
        let skin = CompositeMaterial {
            procedures: vec![Procedure { includes: vec!["shared.vcompmat".into()], containers: vec![Container { alias: "paint".into(), source: Source::Material("paint.vmat".into()) }], ..Procedure::default() }],
        };
        let mut target = Material { name: "gun.vmat".into(), shader: "csgo_weapon.vfx".into(), textures: vec![("g_tColor".into(), "gun_color.vtex".into())], ints: vec![], floats: vec![], vectors: vec![], dynamic: vec![], strings: vec![("composite_inputs".into(), "inputs.vmat".into())], int_attributes: vec![], float_attributes: vec![] };
        let mut made = Recorder::default();
        let out = apply(&skin, &target, Instance { seed: 7, wear: 0.25 }, &mut Files, &mut made).expect("applies");
        assert_eq!(out.get("g_tColor"), Some(&Prop::Texture(Tex::Generated(0))));
        // F_OVERRIDE_NORMAL is 0: the gun keeps its normal map (it has none here).
        assert_eq!(out.get("g_tNormal"), None);
        let (bag, resolution, param) = &made.0[0];
        assert_eq!((*resolution, param.as_str(), bag.shader.as_str()), (MAX_RESOLUTION, "g_tColor", "csgo_customweapon.vfx"));
        // The paint's features stay; the inputs' parameters and the instance's come in.
        assert_eq!(bag.int("F_PAINT_STYLE"), Some(6));
        assert_eq!(bag.int("F_SEPARATE_CHANNEL_INPUTS"), None);
        assert_eq!(bag.get("g_flUvScale1"), Some(&Prop::Float([0.5; 4])));
        assert_eq!(bag.get("g_flWearAmount"), Some(&Prop::Float([0.25; 4])));
        let Some(Prop::Float(offset)) = bag.get("g_vPatternTexCoordOffset") else { panic!("rolled offset") };
        assert!(offset[0] > 0.0 && offset[0] < 1.0 && offset[1] > 0.0 && offset[2] == 0.0);
        // The roll is the seed's: the same seed rolls the same, another seed another.
        let again = apply(&skin, &target, Instance { seed: 7, wear: 0.25 }, &mut Files, &mut Recorder::default());
        assert!(again.is_some());
        let mut other = Recorder::default();
        apply(&skin, &target, Instance { seed: 8, wear: 0.25 }, &mut Files, &mut other);
        assert_ne!(other.0[0].0.get("g_vPatternTexCoordOffset"), bag.get("g_vPatternTexCoordOffset"));
        // A scope (`scope_material`) is left alone; without the attribute the filter asks for,
        // nothing applies either.
        target.strings.push(("scope_material".into(), "scope.vmat".into()));
        assert!(apply(&skin, &target, Instance { seed: 7, wear: 0.25 }, &mut Files, &mut Recorder::default()).is_none());
        target.strings.clear();
        assert!(apply(&skin, &target, Instance { seed: 7, wear: 0.25 }, &mut Files, &mut Recorder::default()).is_none());
    }
}
