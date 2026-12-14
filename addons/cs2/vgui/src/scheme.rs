//! The engine scheme (`resource/TrackerScheme.res`) rewritten from the game's own text: CS2's
//! colours for its named colours and control settings, Stratum2 for its sans-serif fonts. Every
//! other key, section and comment stays as the game's file has it.
//!
//! The colours are Panorama's (`panorama/styles/csgostyles.css`: `baseText`, `blueColor`,
//! `blueColorDark`, `selectedNavColor`, `disabledColor`, `contextMenuBackground`;
//! `popups/popups_shared.css`: `.PopupPanel` `rgba(44, 44, 44, 1)` with a `rgb(65, 65, 65)`
//! border, `.PopupTitle` `rgb(151, 151, 151)` on `#00000040`, `.PopupPanel.Dark` `#1b1b1b`).
//! Text entries' and the drop-down arrows' background (`WindowBG`) is clear: the skin draws
//! their rounded field under them.

/// `Scheme/Colors`.
const COLORS: &[(&str, &str)] = &[
    ("BaseText", "204 204 204 255"),
    ("BrightBaseText", "255 255 255 255"),
    ("SelectedText", "255 255 255 255"),
    ("DimBaseText", "151 151 151 255"),
    ("LabelDimText", "151 151 151 255"),
    ("ControlText", "204 204 204 255"),
    ("BrightControlText", "130 216 255 255"),
    ("DisabledText1", "130 130 130 255"),
    // The inset copy of disabled text: none.
    ("DisabledText2", "0 0 0 0"),
    ("DimListText", "130 130 130 255"),
    ("ControlBG", "44 44 44 255"),
    ("ControlDarkBG", "27 27 27 255"),
    ("WindowBG", "27 27 27 0"),
    ("SelectionBG", "50 129 172 255"),
    ("SelectionBG2", "13 53 74 255"),
    ("ListBG", "27 27 27 255"),
    ("TitleText", "204 204 204 255"),
    ("TitleDimText", "151 151 151 255"),
    ("TitleBG", "0 0 0 64"),
    ("TitleDimBG", "0 0 0 40"),
    ("SliderTickColor", "110 110 110 255"),
    ("SliderTrackColor", "27 27 27 255"),
    // A flat one-pixel frame both sides.
    ("BorderBright", "65 65 65 255"),
    ("BorderDark", "65 65 65 255"),
    ("BorderSelection", "50 129 172 255"),
];

/// Sections of `Scheme/BaseSettings` and their keys.
const SETTINGS: &[(&str, &str, &str)] = &[
    // CS2's context menus: `contextMenuBackground`. Their highlight stays `SelectionBG`: list
    // panels select rows in `Menu/ArmedBgColor` too.
    ("Menu", "BgColor", "38 38 38 255"),
    ("Menu", "FgColor", "ControlText"),
    ("MenuButton", "ArmedBgColor", "0 0 0 0"),
    ("Slider", "SliderFgColor", "204 204 204 255"),
    ("Slider", "SliderBgColor", "ControlDarkBG"),
    // `.ScrollThumb`: white at 40 % over no track.
    ("ScrollBarSlider", "ScrollBarSliderFgColor", "255 255 255 102"),
    ("ScrollBarSlider", "ScrollBarSliderBgColor", "0 0 0 0"),
    // The main menu: CS2's white navigation text, the selected-nav blue pressed.
    ("InGameDesktop", "MenuColor", "204 204 204 255"),
    ("InGameDesktop", "ArmedMenuColor", "255 255 255 255"),
    ("InGameDesktop", "BlurMenuColor", "255 255 255 255"),
    ("InGameDesktop", "DepressedMenuColor", "130 216 255 255"),
];

/// Stratum2 draws smaller than Tahoma at a cell height (cap height 0.555 of its cell against
/// 0.602, x-height 0.395 against 0.452): its talls grow by this.
const TALL_SCALE: f32 = 1.1;

/// The family a scheme font becomes.
fn family(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "tahoma" | "verdana" | "trebuchet ms" | "arial" => Some("Stratum2"),
        "courier" | "courier new" | "lucida console" => Some("Stratum2 Mono"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok<'a> {
    Str(&'a str),
    Open,
    Close,
}

/// The scheme's tokens with their byte spans (comments and `[$X]` conditions left out).
fn tokens(text: &str) -> Vec<(Tok<'_>, usize, usize)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                out.push((Tok::Open, i, i + 1));
                i += 1;
            }
            b'}' => {
                out.push((Tok::Close, i, i + 1));
                i += 1;
            }
            b'[' => {
                while i < b.len() && b[i] != b']' && b[i] != b'\n' {
                    i += 1;
                }
                i += 1;
            }
            b'"' => {
                let start = i + 1;
                let end = b[start..].iter().position(|&c| c == b'"' || c == b'\n').map_or(b.len(), |n| start + n);
                out.push((Tok::Str(&text[start..end]), start, end));
                i = end + 1;
            }
            _ => {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'{' | b'}' | b'"') {
                    i += 1;
                }
                out.push((Tok::Str(&text[start..i]), start, i));
            }
        }
    }
    out
}

/// A font entry being read (`Fonts/<font>/<n>`).
#[derive(Default)]
struct FontEntry {
    name: Option<(String, usize, usize)>,
    tall: Option<(String, usize, usize)>,
    antialias: Option<(usize, usize)>,
}

/// The game's scheme text with CS2's look.
pub fn rewrite(text: &str) -> String {
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut entries: Vec<FontEntry> = Vec::new();
    let mut key: Option<(&str, usize)> = None;
    for (tok, start, end) in tokens(text) {
        match tok {
            Tok::Open => {
                path.push(key.take().map_or_else(String::new, |(k, _)| k.to_owned()));
                entries.push(FontEntry::default());
            }
            Tok::Close => {
                key = None;
                let entry = entries.pop().unwrap_or_default();
                if in_font_entry(&path) {
                    font_edits(&entry, start, &mut edits);
                }
                path.pop();
            }
            Tok::Str(s) => match key.take() {
                None => key = Some((s, start)),
                Some((k, _)) => {
                    if let Some(v) = value_for(&path, k) {
                        edits.push((start, end, v.to_owned()));
                    }
                    if in_font_entry(&path)
                        && let Some(e) = entries.last_mut()
                    {
                        match k.to_ascii_lowercase().as_str() {
                            "name" => e.name = Some((s.to_owned(), start, end)),
                            "tall" => e.tall = Some((s.to_owned(), start, end)),
                            "antialias" => e.antialias = Some((start, end)),
                            _ => {}
                        }
                    }
                }
            },
        }
    }
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(text.len() + 1024);
    let mut at = 0;
    for (start, end, v) in edits {
        if start < at {
            continue;
        }
        out.push_str(&text[at..start]);
        out.push_str(&v);
        at = end;
    }
    out.push_str(&text[at..]);
    out
}

/// `Scheme/Fonts/<font>/<n>`.
fn in_font_entry(path: &[String]) -> bool {
    path.len() == 4 && path[0].eq_ignore_ascii_case("Scheme") && path[1].eq_ignore_ascii_case("Fonts")
}

/// A colour or setting's new value at `path`/`key`.
fn value_for(path: &[String], key: &str) -> Option<&'static str> {
    let [scheme, section, rest @ ..] = path else { return None };
    if !scheme.eq_ignore_ascii_case("Scheme") {
        return None;
    }
    if section.eq_ignore_ascii_case("Colors") && rest.is_empty() {
        return COLORS.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|&(_, v)| v);
    }
    if section.eq_ignore_ascii_case("BaseSettings")
        && let [sub] = rest
    {
        return SETTINGS.iter().find(|(s, k, _)| s.eq_ignore_ascii_case(sub) && k.eq_ignore_ascii_case(key)).map(|&(_, _, v)| v);
    }
    None
}

/// A font entry closed at `close`: Stratum2 for its family, its tall grown, antialiased.
fn font_edits(e: &FontEntry, close: usize, edits: &mut Vec<(usize, usize, String)>) {
    let Some((name, start, end)) = &e.name else { return };
    let Some(to) = family(name) else { return };
    edits.push((*start, *end, to.to_owned()));
    if let Some((tall, start, end)) = &e.tall
        && let Ok(t) = tall.trim().parse::<f32>()
    {
        edits.push((*start, *end, ((t * TALL_SCALE).round() as i32).to_string()));
    }
    match e.antialias {
        Some((start, end)) => edits.push((start, end, "1".to_owned())),
        None => edits.push((close, close, "\t\"antialias\"\t\"1\"\n\t\t\t".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEME: &str = r#"Scheme
{
	Colors
	{
		"BaseText"			"216 222 211 255"	// used in text windows, lists
		"Custom"			"1 2 3 4"
		"ControlBG"			"76 88 68 255"
		"WindowBG"			"62 70 55 255"
	}
	BaseSettings
	{
		"BgColor"		"ControlBG"
		Menu
		{
			"BgColor"			"ControlBG"
			"TextInset"			"6"
		}
		InGameDesktop
		{
			"MenuColor"					"238 174 0 255"
		}
	}
	Fonts
	{
		"Default"
		{
			"1"
			{
				"name"		"Tahoma"
				"tall"		"16"
				"weight"	"0"
			}
		}
		"MenuLarge"
		{
			"1"
			{
				"name"		"Trebuchet MS" [$WIN32]
				"tall"		"28"
				"antialias"	"0"
			}
		}
		"Marlett"
		{
			"1"
			{
				"name"		"Marlett"
				"tall"		"14"
			}
		}
	}
}
"#;

    fn parsed() -> gs_vgui::scheme::Scheme {
        gs_vgui::scheme::Scheme::parse("resource/TrackerScheme.res", "BaseUI", &rewrite(SCHEME))
    }

    #[test]
    fn named_colours_and_settings_take_cs2s_values_and_the_rest_stays() {
        let out = rewrite(SCHEME);
        assert!(out.contains("\"BaseText\"\t\t\t\"204 204 204 255\"\t// used in text windows, lists"));
        assert!(out.contains("\"Custom\"\t\t\t\"1 2 3 4\""));
        assert!(out.contains("\"WindowBG\"\t\t\t\"27 27 27 0\""));
        // The top-level BgColor is a setting, not Menu's.
        assert!(out.contains("\"BgColor\"\t\t\"ControlBG\""));
        assert!(out.contains("\"BgColor\"\t\t\t\"38 38 38 255\""));
        assert!(out.contains("\"TextInset\"\t\t\t\"6\""));
        assert!(out.contains("\"MenuColor\"\t\t\t\t\t\"204 204 204 255\""));
    }

    #[test]
    fn sans_fonts_become_stratum2_taller_and_antialiased_and_symbols_stay() {
        let out = rewrite(SCHEME);
        assert!(out.contains("\"name\"\t\t\"Stratum2\"\n\t\t\t\t\"tall\"\t\t\"18\""));
        assert!(out.contains("\"name\"\t\t\"Stratum2\" [$WIN32]\n\t\t\t\t\"tall\"\t\t\"31\"\n\t\t\t\t\"antialias\"\t\"1\""));
        assert!(out.contains("\"name\"\t\t\"Marlett\"\n\t\t\t\t\"tall\"\t\t\"14\"\n\t\t\t}"));
        // An entry without the key gets one, once.
        assert_eq!(out.matches("\"antialias\"").count(), 2);
    }

    #[test]
    fn the_rewritten_scheme_reads_back() {
        let s = parsed();
        assert_eq!(s.color("BaseText", gs_vgui::Color::TRANSPARENT), gs_vgui::Color::rgba(204, 204, 204, 255));
        assert_eq!(s.color("Menu/BgColor", gs_vgui::Color::TRANSPARENT), gs_vgui::Color::rgba(38, 38, 38, 255));
        assert_eq!(s.color("BgColor", gs_vgui::Color::TRANSPARENT), gs_vgui::Color::rgba(44, 44, 44, 255));
    }
}
