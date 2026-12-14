//! Panorama's style sheets (`.vcss_c`): the compiled resource's DATA block is a header listing
//! the images the sheet uses (a hash, a `u16` count, then each path NUL-terminated with its
//! `u16` width and height and a hash) followed by the CSS text.
//!
//! The text is CSS with Panorama's `@define name: value;` constants (substituted into later
//! values, across the sheets a layout includes) and `@keyframes`.

use std::collections::HashMap;

/// A sheet's rules in source order, and its keyframes; its resource name scopes it to the
/// layouts that include it.
#[derive(Debug, Default, Clone)]
pub struct StyleSheet {
    pub rules: Vec<Rule>,
    pub keyframes: HashMap<String, Vec<(f32, Vec<Decl>)>>,
    /// The resource (`panorama/styles/hud/hudmoney.vcss`); empty for a sheet of no file.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub selector: Selector,
    pub decls: Vec<Decl>,
}

/// `name: value` with the `@define`s substituted.
#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub name: String,
    pub value: String,
}

/// Compound selectors left to right, joined by `combinators` (one fewer).
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    pub compounds: Vec<Compound>,
    pub combinators: Vec<Combinator>,
    pub specificity: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Combinator {
    Descendant,
    Child,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Compound {
    /// The panel type (`Label`, `CSGOHudHealthAmmoCenter`); `None` or `*` for any.
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub not: Vec<Compound>,
    /// The states the panel must be in (`:hover`, `:selected`, …).
    pub states: Vec<PanelState>,
    /// A state the HUD's panels never have (`:focus`, `:descendantfocus`, …).
    pub never: bool,
}

/// The panel states selectors test (`:hover`, `:active` while pressed, `:selected`,
/// `:disabled`, `:enabled` for not disabled, and `:parentdisabled` under a disabled panel), of
/// `panorama.dll`'s (its table at `0x1804E4818`: `inspect`, `descendantfocus`, `layoutfailed`,
/// `activationdisabled`, `hscroll` and `vscroll` too, which no panel here is in).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelState {
    Hover,
    Active,
    Selected,
    Disabled,
    Enabled,
    /// It has the keyboard (a text entry being typed in, an open drop-down).
    Focus,
    /// A panel above it is disabled.
    ParentDisabled,
}

impl PanelState {
    fn named(name: &str) -> Option<PanelState> {
        Some(match name {
            "hover" => PanelState::Hover,
            "active" => PanelState::Active,
            "selected" => PanelState::Selected,
            "disabled" => PanelState::Disabled,
            "enabled" => PanelState::Enabled,
            "focus" => PanelState::Focus,
            "parentdisabled" => PanelState::ParentDisabled,
            _ => return None,
        })
    }
}

/// The CSS text of a `.vcss_c` DATA block.
pub fn text_of(data: &[u8]) -> Option<&str> {
    let count = usize::from(u16::from_le_bytes([*data.get(4)?, *data.get(5)?]));
    let mut pos = 6;
    for _ in 0..count {
        let nul = data.get(pos..)?.iter().position(|&b| b == 0)?;
        pos += nul + 1 + 4 + 4;
    }
    std::str::from_utf8(data.get(pos..)?).ok()
}

/// Parses `text`, reading and adding to `defines` (shared by the sheets of a layout, in
/// include order).
/// The sheets `text` imports (`@import url("s2r://panorama/styles/csgostyles.vcss");`), in order.
pub fn imports(text: &str) -> Vec<String> {
    let text = strip_comments(text);
    text.match_indices("@import").filter_map(|(at, _)| {
        let rest = &text[at + "@import".len()..];
        let end = rest.find(';').unwrap_or(rest.len());
        let inner = rest[..end].trim().strip_prefix("url(")?.trim_end().strip_suffix(')')?;
        Some(inner.trim().trim_matches(|c| c == '"' || c == '\'').to_owned())
    }).collect()
}

pub fn parse(text: &str, defines: &mut HashMap<String, String>) -> StyleSheet {
    let text = strip_comments(text);
    let mut sheet = StyleSheet::default();
    let mut rest = text.as_str();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix("@define") {
            let end = after.find(';').unwrap_or(after.len());
            if let Some((name, value)) = after[..end].split_once(':') {
                let value = substitute(value.trim(), defines);
                defines.insert(name.trim().to_owned(), value);
            }
            rest = after.get(end + 1..).unwrap_or("");
        } else if let Some(after) = rest.strip_prefix("@keyframes") {
            let Some(open) = after.find('{') else { break };
            let name = after[..open].trim().trim_matches(['\'', '"']).to_owned();
            let Some(close) = matching_brace(after, open) else { break };
            sheet.keyframes.insert(name, keyframes(&after[open + 1..close], defines));
            rest = &after[close + 1..];
        } else if rest.starts_with('@') {
            // Other at-rules: a statement or a block, skipped.
            match (rest.find(';'), rest.find('{')) {
                (Some(semi), Some(open)) if semi < open => rest = &rest[semi + 1..],
                (_, Some(open)) => rest = matching_brace(rest, open).map_or("", |c| &rest[c + 1..]),
                (Some(semi), None) => rest = &rest[semi + 1..],
                (None, None) => break,
            }
        } else {
            let Some(open) = rest.find('{') else { break };
            let Some(close) = matching_brace(rest, open) else { break };
            let decls = declarations(&rest[open + 1..close], defines);
            for selector in split_top(&rest[..open], ',').iter().filter_map(|s| selector(s)) {
                sheet.rules.push(Rule { selector, decls: decls.clone() });
            }
            rest = &rest[close + 1..];
        }
    }
    sheet
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start + 2..].find("*/").map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// The index of the `}` closing the `{` at `open`.
fn matching_brace(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices().skip_while(|(i, _)| *i < open) {
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `text` split at `sep` outside parentheses and quotes.
pub(crate) fn split_top(text: &str, sep: char) -> Vec<&str> {
    let (mut out, mut depth, mut start, mut quote) = (Vec::new(), 0i32, 0, None);
    for (i, c) in text.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            (_, Some(_)) => {}
            ('(', None) => depth += 1,
            (')', None) => depth -= 1,
            (c, None) if c == sep && depth == 0 => {
                out.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

pub(crate) fn declarations(body: &str, defines: &HashMap<String, String>) -> Vec<Decl> {
    // At every `;` outside quotes, brackets or not: a sheet's value short of a `)`
    // (`itemtile.css`'s tile gradient) ends at its `;`, as Panorama reads it.
    let mut parts = Vec::new();
    let (mut start, mut quote) = (0, None);
    for (i, c) in body.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            (';', None) => {
                parts.push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);
    parts
        .into_iter()
        .filter_map(|d| {
            let (name, value) = d.split_once(':')?;
            let name = name.trim().to_ascii_lowercase();
            (!name.is_empty()).then(|| Decl { name, value: substitute(value.trim(), defines) })
        })
        .collect()
}

fn keyframes(body: &str, defines: &HashMap<String, String>) -> Vec<(f32, Vec<Decl>)> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find('{') {
        let Some(close) = matching_brace(rest, open) else { break };
        let decls = declarations(&rest[open + 1..close], defines);
        for stop in rest[..open].split(',') {
            let stop = stop.trim();
            let at = match stop {
                "from" => Some(0.0),
                "to" => Some(1.0),
                s => s.strip_suffix('%').and_then(|p| p.trim().parse::<f32>().ok()).map(|p| p / 100.0),
            };
            if let Some(at) = at {
                out.push((at, decls.clone()));
            }
        }
        rest = &rest[close + 1..];
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// `value` with each identifier naming a `@define` replaced by its value.
fn substitute(value: &str, defines: &HashMap<String, String>) -> String {
    if defines.is_empty() {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_ascii_alphabetic() || c == '_' {
            let mut end = start + c.len_utf8();
            while let Some(&(i, n)) = chars.peek() {
                if n.is_ascii_alphanumeric() || n == '_' || n == '-' {
                    end = i + n.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let word = &value[start..end];
            out.push_str(defines.get(word).map_or(word, String::as_str));
        } else {
            out.push(c);
        }
    }
    out
}

/// One selector of a selector list; `None` when it cannot match a HUD panel.
fn selector(text: &str) -> Option<Selector> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (mut compounds, mut combinators) = (Vec::new(), Vec::new());
    let mut pending = None;
    let spaced = text.replace('>', " > ");
    for token in spaced.split_whitespace() {
        if token == ">" {
            pending = Some(Combinator::Child);
            continue;
        }
        if !compounds.is_empty() {
            combinators.push(pending.take().unwrap_or(Combinator::Descendant));
        }
        compounds.push(compound(token)?);
    }
    let specificity = compounds.iter().map(Compound::specificity).sum();
    Some(Selector { compounds, combinators, specificity })
}

fn compound(text: &str) -> Option<Compound> {
    let mut c = Compound::default();
    let bytes = text.as_bytes();
    let ident_end = |from: usize| bytes[from..].iter().position(|&b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).map_or(bytes.len(), |p| from + p);
    let mut i = 0;
    if bytes.first() == Some(&b'*') {
        i = 1;
    } else if bytes.first().is_some_and(|b| b.is_ascii_alphabetic()) {
        let end = ident_end(0);
        c.tag = Some(text[..end].to_owned());
        i = end;
    }
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                let end = ident_end(i + 1);
                c.classes.push(text[i + 1..end].to_owned());
                i = end;
            }
            b'#' => {
                let end = ident_end(i + 1);
                c.id = Some(text[i + 1..end].to_owned());
                i = end;
            }
            b':' => {
                let start = if bytes.get(i + 1) == Some(&b':') { i + 2 } else { i + 1 };
                let end = ident_end(start);
                let name = text[start..end].to_ascii_lowercase();
                if bytes.get(end) == Some(&b'(') {
                    let close = text[end..].find(')').map(|p| end + p)?;
                    if name == "not" {
                        for inner in text[end + 1..close].split(',') {
                            c.not.push(compound(inner.trim())?);
                        }
                    } else {
                        c.never = true;
                    }
                    i = close + 1;
                } else {
                    match PanelState::named(&name) {
                        Some(state) => c.states.push(state),
                        None => c.never = true,
                    }
                    i = end;
                }
            }
            _ => return None,
        }
    }
    Some(c)
}

impl Compound {
    fn specificity(&self) -> u32 {
        let own = u32::from(self.id.is_some()) * 100 + (self.classes.len() + self.states.len()) as u32 * 10 + u32::from(self.tag.is_some());
        own + self.not.iter().map(Compound::specificity).sum::<u32>() + u32::from(self.never) * 10
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defines_carry_across_sheets_and_into_rules_and_keyframes() {
        let mut defines = HashMap::new();
        parse("@define t-color: #ead18a; @define size: 42px;", &mut defines);
        let sheet = parse(
            "/* x */ @define half: size;\
             .a.b:not(.c) > Label, #x { color: t-color; font-size: half; width: fill-parent-flow( 1 ); }\
             @keyframes pop { 0% { opacity: 0; } to { opacity: 1; } }\
             .d:hover { color: red; } .e:focus { color: red; } .f:descendantfocus { color: red; }",
            &mut defines,
        );
        assert_eq!(sheet.rules.len(), 5);
        let r = &sheet.rules[0];
        assert_eq!(r.decls[0], Decl { name: "color".into(), value: "#ead18a".into() });
        assert_eq!(r.decls[1].value, "42px", "a define of a define");
        assert_eq!(r.decls[2].value, "fill-parent-flow( 1 )");
        assert_eq!(r.selector.combinators, [Combinator::Child]);
        let first = &r.selector.compounds[0];
        assert_eq!((first.classes.clone(), first.not[0].classes.clone()), (vec!["a".to_owned(), "b".to_owned()], vec!["c".to_owned()]));
        assert_eq!(r.selector.specificity, 31);
        assert_eq!(sheet.rules[1].selector.compounds[0].id.as_deref(), Some("x"));
        assert_eq!(sheet.rules[2].selector.compounds[0].states, [PanelState::Hover]);
        assert_eq!(sheet.rules[3].selector.compounds[0].states, [PanelState::Focus]);
        assert!(sheet.rules[4].selector.compounds[0].never, "a state Panorama panels here are never in");
        assert_eq!(sheet.keyframes["pop"].iter().map(|f| f.0).collect::<Vec<_>>(), [0.0, 1.0]);
    }

    #[test]
    fn imports_are_read_in_order_and_commented_ones_skipped() {
        let text = "@import url(\"s2r://panorama/styles/csgostyles.vcss\");\n/* @import url(\"x.vcss\"); */\n@import url('panorama/styles/b.vcss');\n.a { width: 1px; }";
        assert_eq!(imports(text), ["s2r://panorama/styles/csgostyles.vcss", "panorama/styles/b.vcss"]);
        assert_eq!(parse(text, &mut HashMap::new()).rules.len(), 1, "an import is no rule");
    }

    #[test]
    fn a_value_short_of_a_bracket_ends_at_its_semicolon() {
        let d = declarations("background-color: gradient( linear, from( red, to(blue) ); width: 10px;", &HashMap::new());
        assert_eq!(d.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["background-color", "width"]);
    }

    #[test]
    fn the_text_follows_the_image_list() {
        let mut data = vec![1, 2, 3, 4, 1, 0];
        data.extend_from_slice(b"panorama/images/a.vtex\0");
        data.extend_from_slice(&[0, 2, 0, 2, 9, 9, 9, 9]);
        data.extend_from_slice(b"@define x: 1px;");
        assert_eq!(text_of(&data), Some("@define x: 1px;"));
    }
}
