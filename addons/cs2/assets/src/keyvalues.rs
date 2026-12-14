//! KeyValues 1 text (`scripts/items/items_game.txt`, `resource/csgo_*.txt`): quoted or bare
//! keys, each followed by a quoted or bare value or a `{ … }` block; `//` comments and
//! `[$PLATFORM]` conditions are skipped. UTF-8, or UTF-16LE with its byte order mark.

use crate::error::{Result, malformed};

const WHAT: &str = "KeyValues";
/// Nesting deeper than this is refused instead of exhausting the stack.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Block(Vec<(String, Value)>),
}

impl Value {
    /// The first member named `key` (case-insensitively).
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.members().iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Str(s) => Some(s),
            Value::Block(_) => None,
        }
    }

    /// A block's members; none for a string.
    pub fn members(&self) -> &[(String, Value)] {
        match self {
            Value::Block(m) => m,
            Value::Str(_) => &[],
        }
    }

    /// The members of every block named `key` (`items_game` repeats some top-level sections).
    pub fn all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a (String, Value)> + 'a {
        self.members().iter().filter(move |(k, _)| k.eq_ignore_ascii_case(key)).flat_map(|(_, v)| v.members())
    }
}

/// Parses a document: its top-level pairs as one block.
pub fn parse(bytes: &[u8]) -> Result<Value> {
    let text = decode(bytes);
    let mut p = Parser { s: text.as_bytes(), at: 0 };
    let members = p.block(0, true)?;
    Ok(Value::Block(members))
}

fn decode(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

enum Token {
    Open,
    Close,
    Text(String),
    End,
}

impl Parser<'_> {
    fn error(&self, what: &str) -> crate::Error {
        malformed(WHAT, format!("{what} at byte {}", self.at))
    }

    fn skip(&mut self) {
        while let Some(&c) = self.s.get(self.at) {
            if c.is_ascii_whitespace() {
                self.at += 1;
            } else if self.s[self.at..].starts_with(b"//") {
                while self.s.get(self.at).is_some_and(|&c| c != b'\n') {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    fn token(&mut self) -> Result<Token> {
        loop {
            self.skip();
            match self.s.get(self.at) {
                None => return Ok(Token::End),
                Some(b'{') => {
                    self.at += 1;
                    return Ok(Token::Open);
                }
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Token::Close);
                }
                // A platform condition after a key or value.
                Some(b'[') => {
                    while self.s.get(self.at).is_some_and(|&c| c != b']') {
                        self.at += 1;
                    }
                    self.at += 1;
                }
                Some(b'"') => {
                    self.at += 1;
                    let mut out = Vec::new();
                    loop {
                        let &c = self.s.get(self.at).ok_or_else(|| self.error("unterminated string"))?;
                        self.at += 1;
                        match c {
                            b'"' => break,
                            b'\\' => {
                                let &e = self.s.get(self.at).ok_or_else(|| self.error("unterminated string"))?;
                                self.at += 1;
                                out.push(match e {
                                    b'n' => b'\n',
                                    b't' => b'\t',
                                    other => other,
                                });
                            }
                            c => out.push(c),
                        }
                    }
                    return Ok(Token::Text(String::from_utf8_lossy(&out).into_owned()));
                }
                Some(_) => {
                    let start = self.at;
                    while self.s.get(self.at).is_some_and(|&c| !c.is_ascii_whitespace() && !matches!(c, b'{' | b'}' | b'"')) {
                        self.at += 1;
                    }
                    return Ok(Token::Text(String::from_utf8_lossy(&self.s[start..self.at]).into_owned()));
                }
            }
        }
    }

    /// Pairs up to the block's `}` (or the end, at the top).
    fn block(&mut self, depth: usize, top: bool) -> Result<Vec<(String, Value)>> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deep"));
        }
        let mut members = Vec::new();
        loop {
            let key = match self.token()? {
                Token::Text(k) => k,
                Token::Close if !top => return Ok(members),
                Token::End if top => return Ok(members),
                Token::Open if top && members.is_empty() => {
                    // A document wrapped in a bare block.
                    let inner = self.block(depth + 1, false)?;
                    members.extend(inner);
                    continue;
                }
                _ => return Err(self.error("expected a key")),
            };
            let value = match self.token()? {
                Token::Text(v) => Value::Str(v),
                Token::Open => Value::Block(self.block(depth + 1, false)?),
                _ => return Err(self.error(&format!("no value for {key}"))),
            };
            members.push((key, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_items_game_and_localization_shapes() {
        let text = b"\"items_game\"\n{\n\t\"paint_kits\" // kits\n\t{\n\t\t\"38\" { \"name\" \"aa_fade\" \"style\" \"6\" }\n\t}\n\t\"paint_kits\" { \"39\" { name aa_x } }\n\tkey \"say \\\"hi\\\"\" [$WIN32]\n}";
        let doc = parse(text).expect("parses");
        let root = doc.get("items_game").expect("root");
        let kits: Vec<&str> = root.all("paint_kits").filter_map(|(_, v)| v.str("name")).collect();
        assert_eq!(kits, ["aa_fade", "aa_x"]);
        assert_eq!(root.str("KEY"), Some("say \"hi\""));
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("\"a\" \"\u{416}\"".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(parse(&utf16).expect("parses").str("a"), Some("\u{416}"));
        assert!(parse(b"\"a\" { \"b\" ").is_err());
    }
}
