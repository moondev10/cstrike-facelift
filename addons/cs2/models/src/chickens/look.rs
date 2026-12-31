//! The chickens' settings: how many there are, and how each looks: one of CS2's hens and its coat,
//! its age, a hat of CS2's photo booth, its size and its build.

/// The settings' cvars: how many chickens the player has, [`MOST`] at the most; the coat (a breed
/// with it), the age, the hat, the size.
pub const COUNT: &str = "cs2_chickens";
pub const MOST: usize = 10;
pub const COAT: &str = "cs2_chicken_coat";
pub const AGE: &str = "cs2_chicken_age";
pub const HAT: &str = "cs2_chicken_hat";
pub const SIZE: &str = "cs2_chicken_size";
/// The sizes there are, 1 CS2's own.
pub const SIZES: [f32; 2] = [0.5, 3.0];
/// A coat, an age or a hat of its own for each of the flock.
const MIXED: &str = "mixed";
/// No hat.
const BARE: &str = "none";

/// CS2's hens, each a model of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Breed {
    Catalana,
    Silkie,
    Polish,
}

/// A coat of a grown chicken: its value in the settings, its label, the hen it is of and the
/// material (one of the model's material groups).
struct Coat {
    value: &'static str,
    label: &'static str,
    breed: Breed,
    material: &'static str,
}

macro_rules! coats {
    ($($breed:ident $value:literal $material:literal)*) => {
        [$(Coat { value: $value, label: concat!("#CS2Port_Coat_", $value), breed: Breed::$breed, material: concat!("materials/models/chicken/", $material, ".vmat") }),*]
    };
}

/// CS2's coats, as the settings list them.
const COATS: [Coat; 34] = coats![
    Catalana "catalana_white" "chicken_catalan_white"
    Catalana "catalana_tan" "chicken_catalan_tan"
    Catalana "catalana_dark_orange" "chicken_catalan_dark_orange"
    Catalana "catalana_yellow_red" "chicken_catalan_yellow_and_red"
    Catalana "catalana_flame" "chicken_catalan_yellow_red_gradient"
    Catalana "catalana_orange_blue_neck" "chicken_catalan_orange_blue_neck"
    Catalana "catalana_blue_orange" "chicken_catalana_blue_and_light_orange"
    Catalana "catalana_light_blue_red" "chicken_catalan_light_blue_and_red"
    Catalana "catalana_blue" "chicken_catalan_blue"
    Catalana "catalana_grey" "chicken_catalan_grey"
    Catalana "catalana_black" "chicken_catalan_black"
    Catalana "catalana_black_white_head" "chicken_catalan_black_white_head"
    Catalana "catalana_black_red_head" "chicken_catalan_black_with_red_head"
    Silkie "silkie_orange" "chicken_silkie_orange"
    Silkie "silkie_white" "chicken_silkie_white"
    Silkie "silkie_splash" "chicken_silkie_splash"
    Silkie "silkie_leopard" "chicken_silkie_leopard"
    Silkie "silkie_red" "chicken_silkie_red"
    Silkie "silkie_red_beetle" "chicken_silkie_red_beetle"
    Silkie "silkie_purple" "chicken_silkie_purple"
    Silkie "silkie_blue_red_beard" "chicken_silkie_blue_with_red_beard"
    Silkie "silkie_aqua_yellow" "chicken_silkie_aqua_with_yellow"
    Polish "polish_brown" "chicken_polish_brown"
    Polish "polish_brown_black_wings" "chicken_polish_brown_with_black_wing_tips"
    Polish "polish_orange_black_stripes" "chicken_polish_orange_with_black_stripes"
    Polish "polish_orange_white_blue" "chicken_polish_orange_white_blue"
    Polish "polish_black_white_head" "chicken_polish_black_with_white_head"
    Polish "polish_white_black_head" "chicken_polish_white_black_head_color"
    Polish "polish_white_black_wings" "chicken_polish_white_with_black_wing_tips"
    Polish "polish_blue" "chicken_polish_blue"
    Polish "polish_blue_yellow" "chicken_polish_blue_yellow"
    Polish "polish_green" "chicken_polish_green"
    Polish "polish_green_red_head" "chicken_polish_green_with_red_head"
    Polish "polish_pink" "chicken_polish_pink"
];
/// How far on in [`COATS`] the next of a mixed flock has its own: another breed's, and none twice
/// before all have been had.
const NEXT_COAT: usize = 13;

/// What a model is loaded for of a chicken's looks: a coat ([`COATS`]), or the chick, which has
/// one alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Plumage {
    Coat(usize),
    Down,
}

impl Plumage {
    /// The model, and the material in place of its own.
    pub(super) fn model(self) -> (&'static str, Option<&'static str>) {
        match self {
            Plumage::Coat(n) => {
                let coat = &COATS[n % COATS.len()];
                let model = match coat.breed {
                    Breed::Catalana => "models/chicken/chicken.vmdl",
                    Breed::Silkie => "models/chicken/chicken_silkie.vmdl",
                    Breed::Polish => "models/chicken/chicken_polish.vmdl",
                };
                (model, Some(coat.material))
            }
            Plumage::Down => ("models/chicken/chick.vmdl", None),
        }
    }
}

/// A chicken's age, as CS2's grow up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Age {
    Hen,
    Pullet,
    Chick,
}

impl Age {
    /// The ages' values in the settings and their labels, CS2's own.
    const ALL: [(Age, &'static str, &'static str); 3] = [(Age::Hen, "hen", "#pet_growth_adult"), (Age::Pullet, "pullet", "#pet_growth_adolescent"), (Age::Chick, "chick", "#pet_growth_chick")];

    /// How large CS2 has one of its models at this age (server.dll: 1.4 of its age's share).
    fn scale(self) -> f32 {
        1.4 * match self {
            Age::Hen => 1.0,
            Age::Pullet => 0.6,
            Age::Chick => 0.25,
        }
    }

    /// The graph's `life_stage`.
    pub(super) fn stage(self) -> &'static str {
        match self {
            Age::Hen => "lifestage_adult",
            Age::Pullet => "lifestage_adolescent",
            Age::Chick => "lifestage_chick",
        }
    }

    /// The variations of `action_trick` its graph has a clip for.
    pub(super) fn tricks(self) -> &'static [u8] {
        match self {
            Age::Hen => &[0, 1, 2, 3, 4, 6, 7, 8],
            Age::Pullet => &[0, 1, 2, 3, 4, 5, 6, 7, 8],
            Age::Chick => &[0, 2, 3, 6, 7, 8],
        }
    }
}

/// A hat of CS2's photo booth: its value in the settings, its label (CS2's own), its model and the
/// chicken's attachment it is on.
pub(super) struct Hat {
    value: &'static str,
    label: &'static str,
    pub(super) model: &'static str,
    pub(super) on: &'static str,
}

macro_rules! hats {
    ($($value:literal on $attachment:literal)*) => {
        [$(Hat { value: $value, label: concat!("#pet_photo_booth_headwear_", $value), model: concat!("models/photobooth/silly_hats/", $value, ".vmdl"), on: $attachment }),*]
    };
}

const HATS: [Hat; 9] = hats![
    "party" on "head_attach"
    "top_hat" on "head_attach"
    "wizard_hat" on "head_attach"
    "helmet" on "head_attach"
    "alien" on "head_attach"
    "banana" on "head_attach"
    "sprout" on "head_attach"
    "glasses" on "eyewear_attach"
    "nose_glasses" on "eyewear_attach"
];

/// A part of the build on a slider from 0 to 1: its cvar and its label, the sequences of
/// `chicken_animset.vmdl` that make it (`chicken_<name>_min` at 0, `_max` at 1, the model as it is
/// half way), and from where to where a hen's and a pullet's goes in CS2 (the ranges it rolls them
/// in, the model's `chicken_metadata`).
pub struct BuildPart {
    pub cvar: &'static str,
    pub label: &'static str,
    pub(super) sequences: &'static [&'static str],
    hen: [f32; 2],
    pullet: [f32; 2],
}

pub const BUILD: [BuildPart; 7] = [
    BuildPart { cvar: "cs2_chicken_fatness", label: "#CS2Port_Chicken_Fatness", sequences: &["hips"], hen: [0.0, 1.0], pullet: [0.0, 0.5] },
    BuildPart { cvar: "cs2_chicken_tail", label: "#CS2Port_Chicken_Tail", sequences: &["tail_scale"], hen: [0.0, 1.0], pullet: [0.0, 0.5] },
    BuildPart { cvar: "cs2_chicken_legs", label: "#CS2Port_Chicken_Legs", sequences: &["legs"], hen: [0.0, 1.0], pullet: [0.5, 1.0] },
    BuildPart { cvar: "cs2_chicken_wings", label: "#CS2Port_Chicken_Wings", sequences: &["wing_size", "wing_width"], hen: [0.0, 1.0], pullet: [0.0, 1.0] },
    BuildPart { cvar: "cs2_chicken_neck", label: "#CS2Port_Chicken_Neck", sequences: &["neck"], hen: [0.0, 1.0], pullet: [0.0, 1.0] },
    BuildPart { cvar: "cs2_chicken_head", label: "#CS2Port_Chicken_Head", sequences: &["head"], hen: [0.2, 0.6], pullet: [0.7, 0.8] },
    BuildPart { cvar: "cs2_chicken_comb", label: "#CS2Port_Chicken_Comb", sequences: &["waddle", "comb_front", "comb_back"], hen: [0.0, 1.0], pullet: [0.0, 0.2] },
];

/// The settings with their defaults: three hens, each another one, of the middle build.
pub const CVARS: [(&str, &str); 5 + BUILD.len()] = {
    let mut all = [("", "0.5"); 5 + BUILD.len()];
    (all[0], all[1], all[2], all[3], all[4]) = ((COUNT, "3"), (COAT, MIXED), (AGE, "hen"), (HAT, BARE), (SIZE, "1"));
    let mut i = 0;
    while i < BUILD.len() {
        all[5 + i].0 = BUILD[i].cvar;
        i += 1;
    }
    all
};

/// How many chickens the player has by the settings (`cvar` gives each its text).
pub fn count<'a>(cvar: impl Fn(&str) -> &'a str) -> usize {
    number(cvar(COUNT), 0.0, [0.0, MOST as f32]).round() as usize
}

/// What the settings offer for the coat, the age and the hat: each a label and its value.
pub const COATS_OFFERED: &[(&str, &str)] = &{
    let mut all = [("#CS2Port_Chicken_Mixed", MIXED); COATS.len() + 1];
    let mut i = 0;
    while i < COATS.len() {
        all[i + 1] = (COATS[i].label, COATS[i].value);
        i += 1;
    }
    all
};
pub const AGES_OFFERED: &[(&str, &str)] = &[(Age::ALL[0].2, Age::ALL[0].1), (Age::ALL[1].2, Age::ALL[1].1), (Age::ALL[2].2, Age::ALL[2].1), ("#CS2Port_Chicken_Mixed", MIXED)];
pub const HATS_OFFERED: &[(&str, &str)] = &{
    let mut all = [("#pet_photo_booth_headwear_none", BARE); HATS.len() + 2];
    let mut i = 0;
    while i < HATS.len() {
        all[i + 1] = (HATS[i].label, HATS[i].value);
        i += 1;
    }
    all[HATS.len() + 1] = ("#CS2Port_Chicken_Mixed", MIXED);
    all
};

/// Which of `offered` the setting `value` names for chicken `n`: of a mixed flock each has the one
/// `next` on from the last's; `None` for what names none of them.
fn pick(value: &str, n: usize, next: usize, mut offered: impl ExactSizeIterator<Item = &'static str>) -> Option<usize> {
    if value.eq_ignore_ascii_case(MIXED) { Some(n * next % offered.len()) } else { offered.position(|v| v.eq_ignore_ascii_case(value)) }
}

/// The setting `value` held between `least` and `most`; `default` for no number.
fn number(value: &str, default: f32, [least, most]: [f32; 2]) -> f32 {
    value.trim().parse::<f32>().ok().filter(|v| v.is_finite()).map_or(default, |v| v.clamp(least, most))
}

/// A chicken's looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChickenLook {
    coat: usize,
    pub age: Age,
    hat: Option<usize>,
    size: f32,
    /// How far along each of [`BUILD`] is, as the sliders have it.
    build: [f32; BUILD.len()],
}

impl ChickenLook {
    /// The looks of the flock's chicken `n` by the settings (`cvar` gives each its text).
    pub fn read<'a>(cvar: impl Fn(&str) -> &'a str, n: usize) -> ChickenLook {
        ChickenLook {
            coat: pick(cvar(COAT), n, NEXT_COAT, COATS.iter().map(|c| c.value)).unwrap_or(0),
            // (Of a mixed flock a hen, a chick, a pullet.)
            age: pick(cvar(AGE), n, 2, Age::ALL.iter().map(|a| a.1)).map_or(Age::Hen, |k| Age::ALL[k].0),
            hat: pick(cvar(HAT), n, 1, HATS.iter().map(|h| h.value)),
            size: number(cvar(SIZE), 1.0, SIZES),
            build: std::array::from_fn(|k| number(cvar(BUILD[k].cvar), 0.5, [0.0, 1.0])),
        }
    }

    pub(super) fn plumage(&self) -> Plumage {
        if self.age == Age::Chick { Plumage::Down } else { Plumage::Coat(self.coat) }
    }

    /// How large its model is drawn.
    pub fn scale(&self) -> f32 {
        self.age.scale() * self.size
    }

    /// The hat it has on, and how large it is on it (its model space).
    pub(super) fn hat(&self) -> Option<(&'static Hat, f32)> {
        let scale = match self.age {
            Age::Hen => 0.55,
            Age::Pullet => 0.43,
            Age::Chick => 1.0,
        };
        self.hat.and_then(|k| HATS.get(k)).map(|hat| (hat, scale))
    }

    /// Where from `_min` to `_max` each part of [`BUILD`] is on it; none on a chick, whose model has
    /// no build but its own.
    pub(super) fn built(&self) -> Option<[f32; BUILD.len()]> {
        let range = |part: &BuildPart| match self.age {
            Age::Hen => Some(part.hen),
            Age::Pullet => Some(part.pullet),
            Age::Chick => None,
        };
        range(&BUILD[0])?;
        Some(std::array::from_fn(|k| range(&BUILD[k]).map_or(0.0, |[least, most]| least + (most - least) * self.build[k])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings at their defaults but for `changed`.
    fn look(changed: &[(&str, &'static str)], n: usize) -> ChickenLook {
        let value = |name: &str| changed.iter().chain(&CVARS).find(|(cvar, _)| *cvar == name).map_or("", |(_, value)| value);
        ChickenLook::read(value, n)
    }

    #[test]
    fn a_mixed_flock_has_no_two_alike_and_a_chosen_coat_is_everyones() {
        let flock: Vec<ChickenLook> = (0..COATS.len()).map(|n| look(&[], n)).collect();
        for (i, a) in flock.iter().enumerate() {
            assert!(flock[..i].iter().all(|b| a.coat != b.coat), "{}", COATS[a.coat].value);
        }
        // The first three are one of each breed.
        assert_eq!([0, 1, 2].map(|n| COATS[flock[n].coat].breed), [Breed::Catalana, Breed::Silkie, Breed::Polish]);
        let pink = [0, 1, 2].map(|n| look(&[(COAT, "polish_pink")], n).plumage().model());
        assert_eq!(pink, [("models/chicken/chicken_polish.vmdl", Some("materials/models/chicken/chicken_polish_pink.vmat")); 3]);
        assert_eq!([0, 1, 2, 3].map(|n| look(&[(AGE, "mixed")], n).age), [Age::Hen, Age::Chick, Age::Pullet, Age::Hen]);
        assert!(flock.iter().all(|l| l.hat.is_none()) && look(&[(HAT, "mixed")], 3).hat() .is_some_and(|(hat, _)| hat.value == "helmet"));
    }

    #[test]
    fn a_setting_that_makes_no_sense_is_a_hen_as_she_comes() {
        let odd = look(&[(COAT, "zebra"), (AGE, "egg"), (HAT, "crown"), (SIZE, "large"), ("cs2_chicken_tail", "NaN")], 1);
        assert_eq!(odd, look(&[(COAT, "catalana_white")], 0));
        assert_eq!([("cs2_chicken_size", "90"), ("cs2_chicken_size", "0")].map(|s| look(&[s], 0).scale()), [1.4 * 3.0, 1.4 * 0.5]);
        assert_eq!(["3", "2.6", "99", "-4", "", "many"].map(|value| count(|_| value)), [3, 3, MOST, 0, 0, 0]);
    }

    #[test]
    fn a_slider_goes_as_far_as_cs2_lets_a_chicken_of_that_age_grow() {
        let head = |age: &'static str, at: &'static str| look(&[(AGE, age), ("cs2_chicken_head", at)], 0).built().map(|b| b[5]);
        assert_eq!([head("hen", "0"), head("hen", "1"), head("pullet", "0"), head("pullet", "1")], [Some(0.2), Some(0.6), Some(0.7), Some(0.8)]);
        assert_eq!(head("chick", "1"), None);
        // Every value the settings offer is one that is read.
        assert!(COATS_OFFERED[1..].iter().enumerate().all(|(k, (_, value))| look(&[(COAT, value)], 7).coat == k));
        assert!(HATS_OFFERED[1..=HATS.len()].iter().enumerate().all(|(k, (_, value))| look(&[(HAT, value)], 7).hat == Some(k)));
    }
}
