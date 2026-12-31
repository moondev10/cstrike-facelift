//! CS2's crosshair codes, as its client reads and makes them (client.dll `sub_180DA7940`,
//! `sub_180DA8180`, `sub_180D99E30`): a big number in letters, the least of them first, whose
//! bytes, the greatest first, are the crosshair's fields after a checksum and a version.
//!
//! Today's code (`CS` and 44 letters: 32 bytes) carries every setting of the crosshair. The
//! code of the first crosshairs in pixels (`CSGO-` and five groups of five: 18 bytes, versions 3
//! and 4) is still read, brought to today's; CS:GO's (version 1) is refused, as CS2 refuses it:
//! its crosshair is measured in other units.

/// The letters of a code: those easily taken for another left out.
const LETTERS: &[u8; 57] = b"ABCDEFGHJKLMNOPQRSTUVWXYZabcdefhijkmnopqrstuvwxyz23456789";
const PREFIX: &str = "CS";
/// The letters after [`PREFIX`], and their bytes.
const LENGTH: usize = 44;
const BYTES: usize = 32;
const OLD_PREFIX: &str = "CSGO";
const OLD_BYTES: usize = 18;

/// The crosshair's variables a code carries, and the scope's dot's, which the game has none of.
pub const CVARS: [&str; 24] = [
    "cl_crosshair_screen_height",
    "cl_crosshairstyle",
    "cl_crosshair_recoil",
    "cl_crosshairdot",
    "cl_crosshair_t",
    "cl_crosshair_drawoutline",
    "cl_crosshaircolor_r",
    "cl_crosshaircolor_g",
    "cl_crosshaircolor_b",
    "cl_crosshaircolor_a",
    "cl_crosshairoutline_r",
    "cl_crosshairoutline_g",
    "cl_crosshairoutline_b",
    "cl_crosshairoutline_a",
    "cl_crosshair_gap",
    "cl_crosshair_length",
    "cl_crosshair_thickness",
    "cl_crosshair_dynamic_spread_limit",
    "cl_crosshair_dynamic_splitdist",
    "cl_crosshair_dynamic_splitalpha_innermod",
    "cl_crosshair_dynamic_splitalpha_outermod",
    "cl_crosshair_dynamic_maxdist_splitratio",
    "cl_ironsight_usecrosshaircolor",
    "cl_ironsight_dot_scale",
];

/// A crosshair as a code carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crosshair {
    /// The height of the screen its sizes are pixels of.
    pub screen_height: u16,
    /// `cl_crosshairstyle` (0–9).
    pub style: u8,
    pub recoil: bool,
    pub dot: bool,
    pub t: bool,
    /// 0 none, 1 all around, 2 half.
    pub outline: u8,
    /// RGBA.
    pub color: [u8; 4],
    pub outline_color: [u8; 4],
    pub gap: i16,
    pub length: u8,
    pub thickness: u8,
    pub spread_limit: u8,
    pub split_distance: u8,
    /// In hundredths: the split's inner and outer alpha, its ratio.
    pub inner_alpha: u8,
    pub outer_alpha: u8,
    pub split_ratio: u8,
    /// The scope's dot: in the crosshair's colour, its scale in hundredths.
    pub scope_color: bool,
    pub scope_scale: u8,
}

/// The outer alpha's and the scope's dot's scale's least (hundredths), which a code counts from.
const OUTER_LEAST: u8 = 30;
const SCALE_LEAST: u8 = 10;

impl Crosshair {
    /// The crosshair of `code` (spaces around it aside); `None` where CS2 takes it for an invalid
    /// or old one: another length or letter, a checksum or version that is not right.
    pub fn decode(code: &str) -> Option<Crosshair> {
        let code = code.trim();
        if let Some(b) = old_letters(code).and_then(|l| bytes::<OLD_BYTES>(&l)) {
            return (b[0] == checksum(&b) && matches!(b[1], 3 | 4)).then(|| Crosshair::from_old(&b));
        }
        let letters = code.strip_prefix(PREFIX).filter(|l| l.len() == LENGTH)?;
        let b = bytes::<BYTES>(letters.as_bytes())?;
        let screen_height = u16::from_le_bytes([b[2], b[3]]);
        if b[0] != checksum(&b) || b[1] != 1 || screen_height == 0 {
            return None;
        }
        let split = u32::from_le_bytes([b[18], b[19], b[20], b[21]]);
        Some(
            Crosshair {
                screen_height,
                style: b[4] & 0x1f,
                recoil: b[4] & 0x20 != 0,
                dot: b[4] & 0x40 != 0,
                t: b[4] & 0x80 != 0,
                outline: b[13] >> 6,
                color: [b[5], b[6], b[7], b[8]],
                outline_color: [b[9], b[10], b[11], b[12]],
                gap: i16::from_le_bytes([b[14], b[15]]),
                length: b[16],
                thickness: b[13] & 0x3f,
                spread_limit: b[17],
                split_distance: seven_bits(split),
                inner_alpha: seven_bits(split >> 7),
                outer_alpha: seven_bits(split >> 14) + OUTER_LEAST,
                split_ratio: seven_bits(split >> 21),
                scope_color: split & 1 << 28 != 0,
                scope_scale: b[22].saturating_add(SCALE_LEAST),
            }
            .held(),
        )
    }

    /// The first pixel crosshairs' code: its outline black, as opaque as the crosshair, its
    /// alphas in twentieths; the scope's dot, which it lacks, as it comes.
    fn from_old(b: &[u8; OLD_BYTES]) -> Crosshair {
        let split = u32::from_le_bytes([b[10], b[11], b[12], b[13]]);
        let twentieths = |v: u32, mask: u32| (v & mask) as u8 * 5;
        Crosshair {
            screen_height: u16::from_le_bytes([b[14], b[15]]),
            style: b[2] & 0xf,
            recoil: b[2] & 0x10 != 0,
            dot: b[2] & 0x40 != 0,
            t: b[2] & 0x80 != 0,
            outline: if b[1] == 3 { b[2] >> 5 & 1 } else { (split >> 28 & 3) as u8 },
            color: [b[3], b[4], b[5], b[6]],
            outline_color: [0, 0, 0, b[6]],
            gap: i16::from(b[7]),
            length: b[8],
            thickness: (split >> 23 & 0x1f) as u8,
            spread_limit: b[9],
            split_distance: seven_bits(split),
            inner_alpha: twentieths(split >> 7, 0x1f),
            outer_alpha: twentieths(split >> 12, 0xf) + OUTER_LEAST,
            split_ratio: seven_bits(split >> 16),
            scope_color: false,
            scope_scale: 100,
        }
        .held()
    }

    /// Each value within the range its variable has, as the client holds them.
    fn held(self) -> Crosshair {
        Crosshair {
            screen_height: self.screen_height.max(240),
            style: self.style.min(9),
            outline: self.outline.min(2),
            gap: self.gap.clamp(-3840, 3840),
            thickness: self.thickness.min(32),
            split_distance: self.split_distance.min(127),
            inner_alpha: self.inner_alpha.min(100),
            outer_alpha: self.outer_alpha.clamp(OUTER_LEAST, 100),
            split_ratio: self.split_ratio.min(100),
            scope_scale: self.scope_scale.clamp(SCALE_LEAST, 200),
            ..self
        }
    }

    /// Its code, today's.
    pub fn encode(&self) -> String {
        let c = self.held();
        let mut b = [0u8; BYTES];
        b[1] = 1;
        b[2..4].copy_from_slice(&c.screen_height.to_le_bytes());
        b[4] = c.style | u8::from(c.recoil) << 5 | u8::from(c.dot) << 6 | u8::from(c.t) << 7;
        b[5..9].copy_from_slice(&c.color);
        b[9..13].copy_from_slice(&c.outline_color);
        b[13] = c.thickness | c.outline << 6;
        b[14..16].copy_from_slice(&c.gap.to_le_bytes());
        b[16] = c.length;
        b[17] = c.spread_limit;
        let split = u32::from(c.split_distance)
            | u32::from(c.inner_alpha) << 7
            | u32::from(c.outer_alpha - OUTER_LEAST) << 14
            | u32::from(c.split_ratio) << 21
            | u32::from(c.scope_color) << 28;
        b[18..22].copy_from_slice(&split.to_le_bytes());
        b[22] = c.scope_scale - SCALE_LEAST;
        b[0] = checksum(&b);
        let mut code = PREFIX.to_owned();
        for _ in 0..LENGTH {
            // The number divided by the letters' count: the rest is the next letter.
            let rest = b.iter_mut().fold(0u32, |rest, byte| {
                let v = rest << 8 | u32::from(*byte);
                *byte = (v / 57) as u8;
                v % 57
            });
            code.push(char::from(LETTERS[rest as usize]));
        }
        code
    }

    /// The crosshair the variables make (`value`: one's, `None` where the game has none: the
    /// scope's dot then as it comes).
    pub fn from_cvars(value: &dyn Fn(&str) -> Option<f32>) -> Crosshair {
        let int = |name: &str| value(name).unwrap_or(0.0) as i32;
        let byte = |name: &str| int(name) as u8;
        let on = |name: &str| value(name).unwrap_or(0.0) != 0.0;
        let within = |name: &str, most: i32| int(name).clamp(0, most) as u8;
        let hundredths = |name: &str, default: f32| (value(name).unwrap_or(default) * 100.0).round().clamp(0.0, 200.0) as u8;
        Crosshair {
            screen_height: int("cl_crosshair_screen_height").clamp(0, i32::from(u16::MAX)) as u16,
            style: within("cl_crosshairstyle", 9),
            recoil: on("cl_crosshair_recoil"),
            dot: on("cl_crosshairdot"),
            t: on("cl_crosshair_t"),
            outline: within("cl_crosshair_drawoutline", 2),
            color: ["cl_crosshaircolor_r", "cl_crosshaircolor_g", "cl_crosshaircolor_b", "cl_crosshaircolor_a"].map(byte),
            outline_color: ["cl_crosshairoutline_r", "cl_crosshairoutline_g", "cl_crosshairoutline_b", "cl_crosshairoutline_a"].map(byte),
            gap: int("cl_crosshair_gap").clamp(-3840, 3840) as i16,
            length: within("cl_crosshair_length", 255),
            thickness: within("cl_crosshair_thickness", 32),
            spread_limit: within("cl_crosshair_dynamic_spread_limit", 255),
            split_distance: within("cl_crosshair_dynamic_splitdist", 127),
            inner_alpha: hundredths("cl_crosshair_dynamic_splitalpha_innermod", 0.0),
            outer_alpha: hundredths("cl_crosshair_dynamic_splitalpha_outermod", 1.0),
            split_ratio: hundredths("cl_crosshair_dynamic_maxdist_splitratio", 0.0),
            scope_color: on("cl_ironsight_usecrosshaircolor"),
            scope_scale: hundredths("cl_ironsight_dot_scale", 1.0),
        }
        .held()
    }

    /// Its variables' values, in [`CVARS`]' order.
    pub fn values(&self) -> [String; CVARS.len()] {
        let c = self;
        let on = |b: bool| u8::from(b).to_string();
        let hundredths = |v: u8| (f64::from(v) / 100.0).to_string();
        let [r, g, b, a] = c.color.map(|v| v.to_string());
        let [or, og, ob, oa] = c.outline_color.map(|v| v.to_string());
        [
            c.screen_height.to_string(),
            c.style.to_string(),
            on(c.recoil),
            on(c.dot),
            on(c.t),
            c.outline.to_string(),
            r,
            g,
            b,
            a,
            or,
            og,
            ob,
            oa,
            c.gap.to_string(),
            c.length.to_string(),
            c.thickness.to_string(),
            c.spread_limit.to_string(),
            c.split_distance.to_string(),
            hundredths(c.inner_alpha),
            hundredths(c.outer_alpha),
            hundredths(c.split_ratio),
            on(c.scope_color),
            hundredths(c.scope_scale),
        ]
    }
}

fn seven_bits(v: u32) -> u8 {
    (v & 0x7f) as u8
}

/// The sum of the bytes after the first.
fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().skip(1).fold(0, |sum, b| sum.wrapping_add(*b))
}

/// The letters of a code of the older form (`CSGO-…-…-…-…-…`).
fn old_letters(code: &str) -> Option<Vec<u8>> {
    let mut groups = code.split('-');
    if groups.next() != Some(OLD_PREFIX) {
        return None;
    }
    let groups: Vec<&str> = groups.collect();
    (groups.len() == 5 && groups.iter().all(|g| g.len() == 5)).then(|| groups.concat().into_bytes())
}

/// The number `letters` stand for as `N` bytes, the greatest first; `None` with a letter no code
/// has, or for a number past them.
fn bytes<const N: usize>(letters: &[u8]) -> Option<[u8; N]> {
    let mut out = [0u8; N];
    for letter in letters.iter().rev() {
        let mut carry = LETTERS.iter().position(|l| l == letter)? as u32;
        for byte in out.iter_mut().rev() {
            carry += u32::from(*byte) * 57;
            *byte = carry as u8;
            carry >>= 8;
        }
        if carry != 0 {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A code CS2 1.41.8.8 made, with the values the game's variables then had, as published
    /// with `csgo-sharecode` (akiver's, MIT).
    const PUBLISHED: &str = "CSvbPubOq37zTGqtsPTP5QTrp5CB4xFXiKRLfzJsm49ZRe";

    fn published() -> Crosshair {
        Crosshair {
            screen_height: 768,
            style: 2,
            recoil: false,
            dot: true,
            t: false,
            outline: 0,
            color: [255, 0, 0, 255],
            outline_color: [0, 0, 0, 255],
            gap: 0,
            length: 5,
            thickness: 1,
            spread_limit: 181,
            split_distance: 3,
            inner_alpha: 100,
            outer_alpha: 35,
            split_ratio: 0,
            scope_color: false,
            scope_scale: 100,
        }
    }

    #[test]
    fn published_codes_give_their_published_crosshairs_and_come_back_the_same() {
        let every_field = Crosshair {
            screen_height: 1440,
            style: 9,
            recoil: true,
            dot: false,
            t: true,
            outline: 2,
            color: [10, 20, 30, 200],
            outline_color: [40, 50, 60, 128],
            gap: -7,
            length: 255,
            thickness: 12,
            spread_limit: 64,
            split_distance: 127,
            inner_alpha: 29,
            outer_alpha: 97,
            split_ratio: 63,
            scope_color: true,
            scope_scale: 200,
        };
        let codes = [
            (PUBLISHED, published()),
            ("CSoYQNXCQtL5b44fPZKwPPZZCUpsywopyvJW3koh75uFih", Crosshair { scope_color: true, ..published() }),
            ("CSHt3ObzKS3ikGJLRBVrKjPUrhOCikyke53na8cJFtNZKa", Crosshair { scope_color: true, scope_scale: 55, ..published() }),
            ("CSAB6Oby2JUDOrBRy4jRcsR6JOQdhbszKF9GuKQGhKVwAc", every_field),
        ];
        for (code, crosshair) in codes {
            assert_eq!(Crosshair::decode(code), Some(crosshair), "{code}");
            assert_eq!(crosshair.encode(), code);
        }
    }

    #[test]
    fn the_first_pixel_crosshairs_codes_are_read_and_csgos_refused() {
        let v3 = Crosshair::decode("CSGO-MnUCC-89iG7-2cVar-wy7Yn-amCpF").expect("version 3");
        assert_eq!((v3.style, v3.outline, v3.dot, v3.color, v3.gap, v3.length, v3.thickness), (6, 1, true, [252, 15, 192, 255], 4, 8, 3));
        assert_eq!((v3.spread_limit, v3.split_distance, v3.inner_alpha, v3.outer_alpha, v3.split_ratio, v3.screen_height), (255, 7, 100, 45, 30, 1080));
        let v4 = Crosshair::decode("CSGO-G8oAC-RyvWc-Hi3CZ-voSwn-QJbfE").expect("version 4");
        assert_eq!((v4.style, v4.outline, v4.gap, v4.thickness, v4.outer_alpha, v4.screen_height), (8, 1, 25, 20, 35, 768));
        assert_eq!(Crosshair::decode(&v4.encode()), Some(v4), "passed on as today's");
        assert_eq!(Crosshair::decode("CSGO-WsnnD-eHaMw-QNDf9-oxuDh-ydOUD"), None, "CS:GO's");
    }

    /// The code of the older form for `b` (its checksum put in).
    fn old_code(mut b: [u8; OLD_BYTES]) -> String {
        b[0] = checksum(&b);
        let mut code = OLD_PREFIX.to_owned();
        for n in 0..25 {
            let rest = b.iter_mut().fold(0u32, |rest, byte| {
                let v = rest << 8 | u32::from(*byte);
                *byte = (v / 57) as u8;
                v % 57
            });
            if n % 5 == 0 {
                code.push('-');
            }
            code.push(char::from(LETTERS[rest as usize]));
        }
        code
    }

    #[test]
    fn an_older_codes_outline_is_as_clear_as_its_crosshair() {
        // Outlined, green, alpha 100, of a 1080 screen.
        let mut b = [0u8; OLD_BYTES];
        (b[1], b[2], b[4], b[6]) = (3, 0x22, 255, 100);
        b[14..16].copy_from_slice(&1080u16.to_le_bytes());
        let c = Crosshair::decode(&old_code(b)).expect("version 3");
        assert_eq!((c.outline, c.color, c.outline_color), (1, [0, 255, 0, 100], [0, 0, 0, 100]));
    }

    #[test]
    fn broken_codes_are_refused() {
        let swapped = |at: usize, with: char| PUBLISHED.char_indices().map(|(i, c)| if i == at { with } else { c }).collect::<String>();
        assert_eq!(Crosshair::decode(&format!("  {PUBLISHED}\n")), Some(published()), "spaces around it aside");
        for (code, what) in [
            (String::new(), "nothing"),
            (PUBLISHED[..45].to_owned(), "a letter short"),
            (format!("{PUBLISHED}A"), "a letter long"),
            (swapped(10, '0'), "a letter no code has"),
            (swapped(10, '\u{416}'), "a letter of two bytes"),
            (swapped(10, 'A'), "the checksum"),
            (format!("CS{}", "9".repeat(44)), "a number past its bytes"),
            ("CSGO-MnUCC-89iG7-2cVar-wy7Yn-amCp".to_owned(), "an older one a letter short"),
            ("CSGO-MnUCC-89iG7-2cVar-wy7Yn-amCpA".to_owned(), "an older one's checksum"),
        ] {
            assert_eq!(Crosshair::decode(&code), None, "{what}");
        }
    }

    #[test]
    fn the_variables_a_code_sets_make_the_same_code() {
        let c = Crosshair::decode("CSAB6Oby2JUDOrBRy4jRcsR6JOQdhbszKF9GuKQGhKVwAc").expect("published");
        let values = c.values();
        let read = |name: &str| CVARS.iter().position(|c| *c == name).and_then(|k| values[k].parse().ok());
        assert_eq!(Crosshair::from_cvars(&read), c);
    }
}
