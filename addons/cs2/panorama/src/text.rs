//! Text: Panorama's Stratum2 faces (from the game's `stratum2.uifont`) and Noto (its plain
//! fonts), picked by CSS family, weight and style the way the game's `fonts.conf` names them
//! (`Stratum2 Bold TF`, `Stratum2 Light Condensed`, `Stratum2 Regular Monodigit`, …); a
//! character a face lacks comes, as `fonts.conf`'s fallbacks give it, from Noto Sans, then Noto
//! Sans Symbols (the letter-like symbols players' names are made of: `𝖆𝖓𝖞𝖜𝖆𝖞`, `★`).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use fontdue::{Font, FontSettings, Metrics};

/// A face's design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Variant {
    Plain,
    Tf,
    Condensed,
    Mono,
    /// Monospaced digits only; other characters come from the plain face.
    MonoDigit,
    Noto,
    /// Noto Sans Symbols: drawn only for what the others lack.
    Symbols,
}

struct Face {
    variant: Variant,
    weight: u16,
    italic: bool,
    font: Font,
}

/// A glyph rasterized: its face, character and size (sixteenths of a pixel).
pub type GlyphKey = (usize, char, u32);

/// The faces (the installed game's are read once and shared: a face read in is megabytes of
/// outlines), and glyphs rasterized so far.
pub struct Fonts {
    faces: Arc<[Face]>,
    glyphs: HashMap<GlyphKey, (Metrics, Vec<u8>)>,
    /// The Noto Sans Symbols face, when installed.
    symbols: Option<usize>,
}

/// A face picked for a style: the face, the one to take missing glyphs from, and the Noto face
/// of its weight and style for what both lack.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceRef {
    primary: usize,
    fallback: usize,
    noto: usize,
}

/// One glyph to draw: its coverage at `(x, y)` (top left, pixels from the run's origin).
pub struct Placed<'a> {
    pub key: GlyphKey,
    pub x: f32,
    pub y: f32,
    pub width: usize,
    pub height: usize,
    pub coverage: &'a [u8],
}

/// The installed game's faces, read.
fn installed() -> cs2_assets::Result<Vec<Face>> {
    let mut faces = Vec::new();
    for file in cs2_assets::uifont::load_installed("stratum2.uifont")? {
        let Some((variant, weight, italic)) = classify(&file.name) else { continue };
        match Font::from_bytes(file.data, FontSettings::default()) {
            Ok(font) => faces.push(Face { variant, weight, italic, font }),
            Err(e) => log::warn!("CS2 HUD font {}: {e}", file.name),
        }
    }
    if let Some(dir) = cs2_assets::install::panorama_fonts() {
        for (name, weight, italic) in [("notosans-regular.ttf", 400, false), ("notosans-bold.ttf", 700, false), ("notosans-italic.ttf", 400, true)] {
            if let Some(font) = std::fs::read(dir.join(name)).ok().and_then(|d| Font::from_bytes(d, FontSettings::default()).ok()) {
                faces.push(Face { variant: Variant::Noto, weight, italic, font });
            }
        }
        if let Some(font) = std::fs::read(dir.join("notosanssymbols-regular.ttf")).ok().and_then(|d| Font::from_bytes(d, FontSettings::default()).ok()) {
            faces.push(Face { variant: Variant::Symbols, weight: 400, italic: false, font });
        }
    }
    if faces.is_empty() {
        return Err(cs2_assets::Error::NotFound("Panorama's fonts".to_owned()));
    }
    Ok(faces)
}

impl Fonts {
    /// The installed game's fonts: its `stratum2.uifont` package, Noto Sans and Noto Sans
    /// Symbols.
    pub fn load_installed() -> cs2_assets::Result<Fonts> {
        static FACES: OnceLock<Result<Arc<[Face]>, String>> = OnceLock::new();
        let faces = FACES.get_or_init(|| installed().map(Arc::from).map_err(|e| e.to_string())).clone().map_err(cs2_assets::Error::Unsupported)?;
        let symbols = faces.iter().position(|f| f.variant == Variant::Symbols);
        Ok(Fonts { faces, glyphs: HashMap::new(), symbols })
    }

    /// The face for CSS `family` (its first name), `weight`, `italic` and `condensed`
    /// (`font-stretch`, for a family without its own width).
    pub fn face(&self, family: &str, weight: u16, italic: bool, condensed: bool) -> FaceRef {
        let name = family.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']).to_ascii_lowercase();
        let words: Vec<&str> = name.split_whitespace().collect();
        let has = |w: &str| words.contains(&w);
        let variant = if !name.starts_with("stratum2") && !name.starts_with("forcestratum2") {
            Variant::Noto
        } else if has("monodigit") {
            Variant::MonoDigit
        } else if has("tf") {
            Variant::Tf
        } else if has("condensed") || condensed {
            Variant::Condensed
        } else if has("mono") {
            Variant::Mono
        } else {
            Variant::Plain
        };
        let weight = words.iter().find_map(|w| weight_word(w)).unwrap_or(weight);
        let italic = italic || has("italic");
        let primary = self.best(variant, weight, italic);
        let fallback = self.best(if variant == Variant::Noto { Variant::Noto } else { Variant::Plain }, weight, italic);
        FaceRef { primary, fallback, noto: self.best(Variant::Noto, weight, italic) }
    }

    /// The closest face of `variant` (else plain Stratum2): the italic one if there is,
    /// then the nearest weight.
    fn best(&self, variant: Variant, weight: u16, italic: bool) -> usize {
        let pick = |v: Variant| {
            self.faces
                .iter()
                .enumerate()
                .filter(|(_, f)| f.variant == v)
                .min_by_key(|(_, f)| (u32::from(f.italic != italic) * 10_000) + u32::from(f.weight.abs_diff(weight)))
                .map(|(i, _)| i)
        };
        pick(variant).or_else(|| pick(Variant::Plain)).or_else(|| pick(Variant::Noto)).unwrap_or(0)
    }

    /// The face drawing `c`, and the character it draws: the primary face's, else the
    /// fallback's, else Noto Sans's, else Noto Sans Symbols'; a space no face has as a plain
    /// space; none where no face has it (nothing is drawn for it rather than a box: servers pad
    /// their text with such characters, meant unseen).
    fn font_for(&self, face: FaceRef, c: char) -> Option<(usize, char)> {
        let has = |f: usize| self.faces[f].font.lookup_glyph_index(c) != 0;
        if has(face.primary) || c == ' ' {
            Some((face.primary, c))
        } else if let Some(f) = [face.fallback, face.noto].into_iter().chain(self.symbols).find(|&f| has(f)) {
            Some((f, c))
        } else {
            c.is_whitespace().then_some((face.primary, ' '))
        }
    }

    /// The line's ascent and height at `size` pixels.
    pub fn line(&self, face: FaceRef, size: f32) -> (f32, f32) {
        let m = self.faces[face.primary].font.horizontal_line_metrics(size);
        m.map_or((size * 0.8, size), |m| (m.ascent, m.ascent - m.descent))
    }

    /// The width of `text` at `size` pixels with `spacing` between characters.
    pub fn width(&self, face: FaceRef, text: &str, size: f32, spacing: f32) -> f32 {
        let mut width = 0.0;
        let mut prev: Option<(usize, char)> = None;
        for (f, c) in text.chars().filter_map(shown).filter_map(|c| self.font_for(face, c)) {
            if let Some((pf, pc)) = prev
                && pf == f
            {
                width += self.faces[f].font.horizontal_kern(pc, c, size).unwrap_or(0.0);
            }
            width += self.faces[f].font.metrics(c, size).advance_width + spacing;
            prev = Some((f, c));
        }
        (width - if prev.is_none() { 0.0 } else { spacing }).max(0.0)
    }

    /// Where a caret stands after each character of `text` past its start: [`Fonts::width`]
    /// of the text up to and with it, and the spacing after it.
    pub fn carets(&self, face: FaceRef, text: &str, size: f32, spacing: f32) -> Vec<f32> {
        let mut width = 0.0;
        let mut prev: Option<(usize, char)> = None;
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            if let Some((f, c)) = shown(c).and_then(|c| self.font_for(face, c)) {
                if let Some((pf, pc)) = prev
                    && pf == f
                {
                    width += self.faces[f].font.horizontal_kern(pc, c, size).unwrap_or(0.0);
                }
                width += self.faces[f].font.metrics(c, size).advance_width + spacing;
                prev = Some((f, c));
            }
            out.push(if prev.is_none() { spacing } else { width });
        }
        out
    }

    /// `text` broken into lines no wider than `max`, and at line breaks: where a line may break
    /// ([`pieces`]), a word wider than a line alone on its. Pango, in the mode
    /// `panorama_text_pango.dll` lays wrapping labels out in (`PANGO_WRAP_WORD_CHAR`, set in
    /// `CUITextLayoutPango::Initialize`, `0x1800546E0`), breaks such a word by its characters:
    /// not done here, where a label's width is not Pango's to the pixel and one a pixel short
    /// would break a number in two (the scoreboard's three-digit ping in its 25 pixels).
    pub fn wrap(&self, face: FaceRef, text: &str, size: f32, spacing: f32, max: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for piece in pieces(paragraph) {
                if !line.is_empty() && self.width(face, format!("{line}{piece}").trim_end(), size, spacing) > max {
                    lines.push(std::mem::take(&mut line).trim_end().to_owned());
                }
                line.push_str(piece);
            }
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    /// Coloured `runs` broken into lines no wider than `max` (`None`: one line) at spaces,
    /// across runs: each line's runs with their colours.
    pub fn wrap_runs<C: Copy + PartialEq>(&self, face: FaceRef, runs: &[(String, C)], size: f32, spacing: f32, max: Option<f32>) -> Vec<Vec<(String, C)>> {
        let mut lines: Vec<Vec<(String, C)>> = vec![Vec::new()];
        let mut text = String::new();
        for (run, color) in runs {
            // Words with the space after them (and where else a line may break).
            for word in pieces(run) {
                let candidate = format!("{text}{word}");
                if max.is_some_and(|m| !text.is_empty() && self.width(face, candidate.trim_end(), size, spacing) > m) {
                    lines.push(Vec::new());
                    text = word.to_owned();
                } else {
                    text = candidate;
                }
                let Some(line) = lines.last_mut() else { continue };
                match line.last_mut() {
                    Some((last, c)) if c == color => last.push_str(word),
                    _ => line.push((word.to_owned(), *color)),
                }
            }
        }
        lines
    }

    /// The glyphs of `text` at `size` pixels, positioned from a run origin whose baseline is
    /// at `ascent`.
    pub fn layout(&mut self, face: FaceRef, text: &str, size: f32, spacing: f32) -> Vec<Placed<'_>> {
        let (ascent, _) = self.line(face, size);
        let key_size = (size * 16.0).round() as u32;
        let mut pen = 0.0f32;
        let mut prev: Option<(usize, char)> = None;
        let mut runs = Vec::new();
        for c in text.chars().filter_map(shown) {
            let Some((f, c)) = self.font_for(face, c) else { continue };
            if let Some((pf, pc)) = prev
                && pf == f
            {
                pen += self.faces[f].font.horizontal_kern(pc, c, size).unwrap_or(0.0);
            }
            let key = (f, c, key_size);
            if !self.glyphs.contains_key(&key) {
                let g = self.faces[f].font.rasterize(c, size);
                self.glyphs.insert(key, g);
            }
            let advance = self.glyphs.get(&key).map_or(0.0, |(m, _)| m.advance_width);
            runs.push((key, pen));
            pen += advance + spacing;
            prev = Some((f, c));
        }
        runs.into_iter()
            .filter_map(|(key, pen)| {
                let (m, coverage) = self.glyphs.get(&key)?;
                Some(Placed {
                    key,
                    x: pen + m.xmin as f32,
                    y: ascent - (m.ymin as f32 + m.height as f32),
                    width: m.width,
                    height: m.height,
                    coverage,
                })
            })
            .collect()
    }
}

/// `c`, none where it shows nothing: a control character, a byte of the engine's text that was
/// not UTF-8 ([`gs_common::bytestr`]'s escapes), a character Unicode has shown as nothing
/// (`Default_Ignorable_Code_Point`: zero-width spaces and joiners, the byte order mark, the
/// Hangul fillers servers pad their lines with).
pub fn shown(c: char) -> Option<char> {
    (!c.is_control() && !gs_common::bytestr::is_escape(c) && !ignorable(c)).then_some(c)
}

/// Unicode's `Default_Ignorable_Code_Point` (`DerivedCoreProperties.txt`).
fn ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// `text-transform: uppercase` of `text` as [`shown`] draws it.
pub fn uppercase(text: &str) -> String {
    text.chars().filter_map(shown).flat_map(char::to_uppercase).collect()
}

/// A uifont file's design, weight and italic (`stratum2_tf_bold.otf`, `stratum2-blackitalic.otf`).
fn classify(name: &str) -> Option<(Variant, u16, bool)> {
    let stem = name.strip_suffix(".otf").or_else(|| name.strip_suffix(".ttf"))?.to_ascii_lowercase();
    if let Some(weight) = stem.strip_suffix("_monodigit").and_then(|s| s.strip_prefix("stratum2")) {
        return Some((Variant::MonoDigit, weight_word(weight)?, false));
    }
    let (variant, rest) = if let Some(r) = stem.strip_prefix("stratum2_tf_") {
        (Variant::Tf, r)
    } else if let Some(r) = stem.strip_prefix("stratum2condensed-") {
        (Variant::Condensed, r)
    } else if let Some(r) = stem.strip_prefix("stratum2mono-") {
        (Variant::Mono, r)
    } else {
        (Variant::Plain, stem.strip_prefix("stratum2-")?)
    };
    let (weight, italic) = match rest.strip_suffix("italic") {
        Some(w) => (w, true),
        None => (rest, false),
    };
    Some((variant, weight_word(weight)?, italic))
}

/// `text` in the pieces a line may break between, as Pango breaks one (Unicode's line breaking,
/// as far as the game's text needs it): after a space, and after a hyphen within a word (none
/// before a digit).
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut chars = rest.char_indices().peekable();
        let mut prev: Option<char> = None;
        let mut end = rest.len();
        while let Some((i, c)) = chars.next() {
            let next = chars.peek().map(|&(_, n)| n);
            let breaks = match c {
                ' ' => next != Some(' '),
                '-' | '\u{2010}' | '\u{2013}' => prev.is_some_and(|p| !p.is_whitespace()) && next.is_some_and(|n| !n.is_ascii_digit() && !n.is_whitespace()),
                _ => false,
            };
            if breaks {
                end = i + c.len_utf8();
                break;
            }
            prev = Some(c);
        }
        let (piece, after) = rest.split_at(end);
        rest = after;
        Some(piece)
    })
}

/// A weight's name (`bold`, `light`, …), or a CSS `font-weight` value.
pub(crate) fn weight_word(w: &str) -> Option<u16> {
    Some(match w.to_ascii_lowercase().as_str() {
        "thin" => 100,
        "light" | "lighter" => 300,
        "regular" | "normal" => 400,
        "medium" => 500,
        "bold" | "bolder" => 700,
        "black" | "heavy" => 900,
        n => n.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_breaks_after_spaces_and_hyphens_within_words() {
        let split = |t: &'static str| pieces(t).collect::<Vec<_>>();
        assert_eq!(split("COUNTER-TERRORISTS WIN"), ["COUNTER-", "TERRORISTS ", "WIN"]);
        assert_eq!(split("a  b"), ["a  ", "b"], "after the last of the spaces");
        assert_eq!(split("-5 de_dust2 7-1 x -y"), ["-5 ", "de_dust2 ", "7-1 ", "x ", "-y"], "no break before a digit or after a hyphen that starts a word");
    }

    #[test]
    fn uifont_file_names_give_the_design_weight_and_style() {
        assert_eq!(classify("stratum2_tf_bold.otf"), Some((Variant::Tf, 700, false)));
        assert_eq!(classify("stratum2-blackitalic.otf"), Some((Variant::Plain, 900, true)));
        assert_eq!(classify("stratum2condensed-light.otf"), Some((Variant::Condensed, 300, false)));
        assert_eq!(classify("stratum2regular_monodigit.ttf"), Some((Variant::MonoDigit, 400, false)));
        assert_eq!(classify("stratum2-regular.otf"), Some((Variant::Plain, 400, false)));
    }
}
