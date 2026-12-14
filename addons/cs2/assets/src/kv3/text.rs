//! Text KeyValues3: the `<!-- kv3 … -->` header, then one value. Objects hold `key = value`
//! members, arrays comma-separated values (a trailing comma allowed); strings are quoted (or
//! `"""` multi-line), numbers integer or decimal, plus `true` / `false` / `null`, `#[hex]` blobs
//! and flagged values (`resource:"…"`, the flag dropped). `//` and `/* */` comments are skipped.

use super::{MAX_DEPTH, Value};
use crate::error::{Result, malformed};

const WHAT: &str = "KV3 text";

/// Parses a text KV3 document.
pub fn parse_text(text: &str) -> Result<Value> {
    let mut p = Parser { s: text.as_bytes(), at: 0 };
    p.skip_space()?;
    if p.rest().starts_with(b"<!--") {
        let end = find(p.rest(), b"-->").ok_or_else(|| malformed(WHAT, "unterminated header"))?;
        p.at += end + 3;
    }
    let value = p.value(0)?;
    p.skip_space()?;
    if p.at < p.s.len() {
        return Err(p.error("text after the root value"));
    }
    Ok(value)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &[u8] {
        self.s.get(self.at..).unwrap_or_default()
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn error(&self, what: &str) -> crate::Error {
        malformed(WHAT, format!("{what} at byte {}", self.at))
    }

    fn skip_space(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.at += 1,
                Some(b'/') if self.rest().starts_with(b"//") => {
                    self.at += find(self.rest(), b"\n").unwrap_or(self.rest().len());
                }
                Some(b'/') if self.rest().starts_with(b"/*") => {
                    let end = find(self.rest(), b"*/").ok_or_else(|| self.error("unterminated comment"))?;
                    self.at += end + 2;
                }
                _ => return Ok(()),
            }
        }
    }

    fn expect(&mut self, c: u8) -> Result<()> {
        self.skip_space()?;
        if self.peek() != Some(c) {
            return Err(self.error(&format!("expected '{}'", c as char)));
        }
        self.at += 1;
        Ok(())
    }

    fn value(&mut self, depth: u32) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deep"));
        }
        self.skip_space()?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::String),
            Some(b'#') => self.blob(),
            Some(c) if c == b'-' || c == b'+' || c == b'.' || c.is_ascii_digit() => self.number(),
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let word = self.identifier();
                self.skip_space()?;
                if self.peek() == Some(b':') {
                    // A flagged value: `resource:"…"`.
                    self.at += 1;
                    return self.value(depth + 1);
                }
                match word.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    "null" => Ok(Value::Null),
                    _ => Err(self.error(&format!("unknown word {word}"))),
                }
            }
            _ => Err(self.error("expected a value")),
        }
    }

    fn identifier(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.')) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.at]).into_owned()
    }

    fn object(&mut self, depth: u32) -> Result<Value> {
        self.expect(b'{')?;
        let mut members = Vec::new();
        loop {
            self.skip_space()?;
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Value::Object(members));
                }
                Some(b'"') => {
                    let key = self.string()?;
                    self.expect(b'=')?;
                    members.push((key, self.value(depth + 1)?));
                }
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                    let key = self.identifier();
                    self.expect(b'=')?;
                    members.push((key, self.value(depth + 1)?));
                }
                _ => return Err(self.error("expected a key or '}'")),
            }
            self.skip_space()?;
            if self.peek() == Some(b',') {
                self.at += 1;
            }
        }
    }

    fn array(&mut self, depth: u32) -> Result<Value> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        loop {
            self.skip_space()?;
            if self.peek() == Some(b']') {
                self.at += 1;
                return Ok(Value::Array(items));
            }
            items.push(self.value(depth + 1)?);
            self.skip_space()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {}
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn string(&mut self) -> Result<String> {
        if self.rest().starts_with(b"\"\"\"") {
            self.at += 3;
            let end = find(self.rest(), b"\"\"\"").ok_or_else(|| self.error("unterminated multi-line string"))?;
            let s = String::from_utf8_lossy(&self.rest()[..end]).trim_matches('\n').trim_end_matches('\r').to_owned();
            self.at += end + 3;
            return Ok(s);
        }
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let c = self.peek().ok_or_else(|| self.error("unterminated string"))?;
            self.at += 1;
            match c {
                b'"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let e = self.peek().ok_or_else(|| self.error("unterminated string"))?;
                    self.at += 1;
                    out.push(match e {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        other => other,
                    });
                }
                c => out.push(c),
            }
        }
    }

    fn number(&mut self) -> Result<Value> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E')) {
            self.at += 1;
        }
        let text = std::str::from_utf8(&self.s[start..self.at]).map_err(|_| self.error("number"))?;
        if !text.contains(['.', 'e', 'E']) {
            if let Ok(i) = text.parse::<i64>() {
                return Ok(Value::Int(i));
            }
            if let Ok(u) = text.parse::<u64>() {
                return Ok(Value::UInt(u));
            }
        }
        text.parse::<f64>().map(Value::Float).map_err(|_| self.error(&format!("bad number {text}")))
    }

    fn blob(&mut self) -> Result<Value> {
        self.at += 1;
        self.expect(b'[')?;
        let mut bytes = Vec::new();
        let mut digits = Vec::new();
        loop {
            let c = self.peek().ok_or_else(|| self.error("unterminated blob"))?;
            self.at += 1;
            match c {
                b']' => break,
                c if c.is_ascii_hexdigit() => digits.push(c),
                c if c.is_ascii_whitespace() => {}
                _ => return Err(self.error("bad blob byte")),
            }
            if digits.len() == 2 {
                let pair = std::str::from_utf8(&digits).map_err(|_| self.error("bad blob byte"))?;
                bytes.push(u8::from_str_radix(pair, 16).map_err(|_| self.error("bad blob byte"))?);
                digits.clear();
            }
        }
        Ok(Value::Blob(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_model_keyvalues_shape() {
        let text = "<!-- kv3 encoding:text:version{e21c7f3c} format:vmdlkeys4:version{9f5c1002} -->\n{\n\t// list\n\tBoneConstraintList = \n\t[\n\t\t{\n\t\t\t_class = \"CTiltTwistConstraint\"\n\t\t\tm_slaves = [ { m_nBoneHash = 2957772116 m_flWeight = -0.5 }, ]\n\t\t\tm_qOffset = [ 0.0, -0.0, -1.5e-1, 0.9885218 ]\n\t\t\tm_bOn = true /* note */ m_res = resource:\"a/b.vmat\"\n\t\t\tm_blob = #[ 0A ff ]\n\t\t},\n\t]\n}";
        let v = parse_text(text).expect("parses");
        let c = &v.array("BoneConstraintList")[0];
        assert_eq!(c.str("_class"), Some("CTiltTwistConstraint"));
        let slave = &c.array("m_slaves")[0];
        assert_eq!((slave.int("m_nBoneHash"), slave.float("m_flWeight")), (Some(2_957_772_116), Some(-0.5)));
        assert_eq!(c.floats("m_qOffset"), vec![0.0, -0.0, -0.15, 0.9885218]);
        assert_eq!((c.get("m_bOn"), c.str("m_res")), (Some(&Value::Bool(true)), Some("a/b.vmat")));
        assert_eq!(c.get("m_blob").and_then(Value::as_blob), Some(&[0x0A, 0xFF][..]));
        assert!(parse_text("{ a = [1, 2 }").is_err());
        assert!(parse_text("{ a = \"open }").is_err());
    }
}
