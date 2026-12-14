//! Which of CS2's skies a 1.6 map's world shows: the switch's ([`choose`]), CS2's sky of the
//! same map, or of the same kind as its own (a dark skybox's: CS2's night).

/// The skies on offer: the switch's value and the sky's material.
pub const SKIES: &[(&str, &str)] = &[
    ("dust2", "materials/skybox/sky_de_dust2.vmat"),
    ("mirage", "materials/skybox/sky_de_mirage.vmat"),
    ("nuke", "materials/skybox/sky_de_nuke.vmat"),
    ("overpass", "materials/skybox/sky_de_overpass_01.vmat"),
    ("train", "materials/skybox/sky_de_train03.vmat"),
    ("vertigo", "materials/skybox/sky_de_vertigo.vmat"),
    ("aztec", "materials/skybox/sky_hr_aztec_02.vmat"),
    ("anubis", "materials/skybox/sky_de_annubis.vmat"),
    ("inferno", "materials/skybox/test/s2_de_inferno_sky01.vmat"),
    ("italy", "materials/skybox/cs_italy_s2_skybox_2.vmat"),
    ("office", "materials/skybox/cs_office_45_0.vmat"),
    ("cloudy", "materials/skybox/sky_csgo_cloudy01.vmat"),
    ("overcast", "materials/skybox/sky_overcast_01.vmat"),
    ("night", "materials/skybox/sky_rain_night_01.vmat"),
    ("daylight", "materials/skybox/sky_cs15_daylight01_hdr.vmat"),
];

/// The switch's values besides a sky's: CS2's sky like the map's own (the default; empty too),
/// and the original's skybox.
pub const AUTO: &str = "auto";
pub const ORIGINAL: &str = "original";

/// The switch's options in the settings: their text, their value.
pub const OPTIONS: &[(&str, &str)] = &[
    ("#CS2Port_Sky_Map", AUTO),
    ("#CS2Port_Sky_Original", ORIGINAL),
    ("Dust II", "dust2"),
    ("Mirage", "mirage"),
    ("Nuke", "nuke"),
    ("Overpass", "overpass"),
    ("Train", "train"),
    ("Vertigo", "vertigo"),
    ("Aztec", "aztec"),
    ("Anubis", "anubis"),
    ("Inferno", "inferno"),
    ("Italy", "italy"),
    ("Office", "office"),
    ("#CS2Port_Sky_Cloudy", "cloudy"),
    ("#CS2Port_Sky_Overcast", "overcast"),
    ("#CS2Port_Sky_Night", "night"),
    ("#CS2Port_Sky_Daylight", "daylight"),
];

/// The maps whose CS2 sky is known by their name's start, and the 1.6 skies' kinds by a word of
/// their name, first match winning; a map whose own sky is dark takes CS2's night before both.
const BY_MAP: &[(&str, &str)] = &[
    ("de_dust", "dust2"),
    ("de_aztec", "aztec"),
    ("de_train", "train"),
    ("de_nuke", "nuke"),
    ("de_inferno", "inferno"),
    ("de_vertigo", "vertigo"),
    ("cs_italy", "italy"),
    ("cs_office", "office"),
    ("de_chateau", "night"),
    ("cs_havana", "mirage"),
    ("de_torn", "anubis"),
    ("as_oilrig", "overcast"),
    ("de_storm", "overcast"),
    ("cs_militia", "overcast"),
    ("cs_assault", "cloudy"),
    ("cs_siege", "cloudy"),
];
const BY_SKY: &[(&str, &str)] = &[("night", "night"), ("space", "night"), ("neb", "night"), ("desert", "dust2"), ("snow", "overcast"), ("storm", "overcast"), ("cloud", "cloudy"), ("dusk", "anubis")];
const DEFAULT: &str = "daylight";
/// The sky a dark map takes.
const NIGHT: &str = "night";
/// A 1.6 skybox is a night's when its faces but the bottom are this dark on average (sRGB
/// luminance, 0–1): `night`, `backalley`, `hav` and `arcn` are, `tornsky`, `cx` and `city1`
/// are not.
const NIGHT_LUMINANCE: f32 = 0.2;

/// Whether a 1.6 skybox (its faces, as [`gs_assets::map::SkyBox`] has them: right, back, left,
/// front, up, down) is a night's.
pub fn is_night(faces: &[gs_assets::image::RgbaImage; 6]) -> bool {
    let (sum, n) = faces[..5].iter().flat_map(|f| f.pixels.chunks_exact(4)).fold((0.0f64, 0usize), |(s, n), p| (s + f64::from(p[0]) * 0.2126 + f64::from(p[1]) * 0.7152 + f64::from(p[2]) * 0.0722, n + 1));
    n > 0 && sum / (n as f64 * 255.0) < f64::from(NIGHT_LUMINANCE)
}

/// The material of the sky the switch's value `choice` picks for map `map` with skybox
/// `skyname` (`desert`), a night's or not; `None` for the original's.
pub fn choose(choice: &str, map: &str, skyname: &str, night: bool) -> Option<&'static str> {
    let key = match choice {
        ORIGINAL => return None,
        AUTO | "" if night => NIGHT,
        AUTO | "" => {
            let (map, sky) = (map.to_ascii_lowercase(), skyname.to_ascii_lowercase());
            BY_MAP.iter().find(|(m, _)| map.starts_with(m)).or_else(|| BY_SKY.iter().find(|(word, _)| sky.contains(word))).map_or(DEFAULT, |(_, k)| k)
        }
        key => key,
    };
    SKIES.iter().find(|(k, _)| *k == key).map(|(_, material)| *material)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_gets_cs2_s_sky_of_its_own_map_or_of_its_sky_s_kind() {
        assert_eq!(choose(AUTO, "de_dust2", "desert", false), Some("materials/skybox/sky_de_dust2.vmat"));
        assert_eq!(choose(AUTO, "de_aztec", "green", false), Some("materials/skybox/sky_hr_aztec_02.vmat"));
        assert_eq!(choose(AUTO, "fy_snow", "snowlake", false), Some("materials/skybox/sky_overcast_01.vmat"), "by the sky's kind");
        assert_eq!(choose(AUTO, "aim_map", "xen8", false), Some("materials/skybox/sky_cs15_daylight01_hdr.vmat"), "else daylight");
        assert_eq!(choose("mirage", "de_dust2", "desert", false), Some("materials/skybox/sky_de_mirage.vmat"), "the switch picks one");
        assert_eq!(choose(ORIGINAL, "de_dust2", "desert", false), None);
        assert_eq!(choose("no such sky", "de_dust2", "desert", false), None);
    }

    #[test]
    fn a_dark_map_gets_cs2_s_night_unless_the_switch_picks_another() {
        let night = Some("materials/skybox/sky_rain_night_01.vmat");
        assert_eq!(choose(AUTO, "cs_havana", "hav", true), night, "before the map's own counterpart");
        assert_eq!(choose(AUTO, "cs_747", "backalley", true), night);
        assert_eq!(choose("dust2", "cs_747", "backalley", true), Some("materials/skybox/sky_de_dust2.vmat"));
        assert_eq!(choose(ORIGINAL, "cs_747", "backalley", true), None);
    }

    #[test]
    fn a_skybox_is_a_night_s_by_its_faces_but_the_bottom() {
        let face = |v: u8| gs_assets::RgbaImage { width: 1, height: 1, pixels: vec![v, v, v, 255] };
        let dark = [face(20), face(20), face(20), face(20), face(20), face(255)];
        assert!(is_night(&dark), "a bright ground does not count");
        let dusk = [face(70), face(70), face(70), face(70), face(70), face(0)];
        assert!(!is_night(&dusk), "{} is past the line", 70.0 / 255.0);
    }

    #[test]
    fn every_option_of_the_settings_picks_its_sky() {
        for &(_, value) in OPTIONS {
            let picked = choose(value, "de_dust2", "desert", false);
            match value {
                ORIGINAL => assert_eq!(picked, None),
                _ => assert!(picked.is_some(), "{value} picks no sky"),
            }
        }
    }
}
