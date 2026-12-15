//! Dependency-free JSON reader for FreeHand hook payloads.
//!
//! FreeHand pipes a small JSON object into the hook process on stdin. The
//! payload is tiny, but the exact key names have shifted between harness
//! versions (`command` vs `cmd`, `cwd` vs `workdir`, flat vs nested), so the
//! reader exposes a "find this key anywhere in the document" helper instead of
//! hard-coding one shape.
//!
//! Only reading is needed, so this is a strict recursive-descent parser with no
//! allocations beyond the parsed tree.

use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

impl Json {
    /// Direct object lookup.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(map) => map.get(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Breadth-first search that only matches scalar values: a key holding an
    /// object or array is skipped so the search keeps looking for the real
    /// value. Payloads such as `{"input": {"cmd": "ls"}}` rely on this.
    pub fn find_scalar(&self, keys: &[&str]) -> Option<&Json> {
        let mut queue: VecDeque<&Json> = VecDeque::new();
        queue.push_back(self);
        while let Some(node) = queue.pop_front() {
            match node {
                Json::Obj(map) => {
                    let mut hit = None;
                    for key in keys {
                        if let Some(value) = map.get(*key) {
                            if !matches!(value, Json::Null | Json::Obj(_) | Json::Arr(_)) {
                                hit = Some(value);
                                break;
                            }
                        }
                    }
                    if hit.is_some() {
                        return hit;
                    }
                    for value in map.values() {
                        queue.push_back(value);
                    }
                }
                Json::Arr(items) => {
                    for value in items {
                        queue.push_back(value);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// [`Json::find_scalar`] with numbers and booleans coerced to text.
    pub fn find_text(&self, keys: &[&str]) -> Option<String> {
        match self.find_scalar(keys)? {
            Json::Str(s) => Some(s.clone()),
            Json::Num(n) => Some(format_number(*n)),
            Json::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{}", n)
    }
}

/// Parse a JSON document. Trailing garbage after the top-level value is ignored
/// so that a payload with a stray log line appended still works.
pub fn parse(input: &str) -> Result<Json, String> {
    let mut parser = Parser {
        chars: input.chars().collect(),
        pos: 0,
    };
    parser.skip_ws()?;
    let value = parser.value()?;
    Ok(value)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn skip_ws(&mut self) -> Result<(), String> {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.pos += 1;
        }
        Ok(())
    }

    fn eat(&mut self, c: char) -> Result<(), String> {
        self.skip_ws()?;
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(format!("expected `{}`, found {:?}", c, self.peek()))
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        self.skip_ws()?;
        match self.peek() {
            Some('{') => self.object(),
            Some('[') => self.array(),
            Some('"') => Ok(Json::Str(self.string()?)),
            Some('t') => self.keyword("true", Json::Bool(true)),
            Some('f') => self.keyword("false", Json::Bool(false)),
            Some('n') => self.keyword("null", Json::Null),
            Some(c) if c == '-' || c.is_ascii_digit() => self.number(),
            other => Err(format!(
                "unexpected character {:?} at offset {}",
                other, self.pos
            )),
        }
    }

    fn keyword(&mut self, word: &str, value: Json) -> Result<Json, String> {
        for expected in word.chars() {
            if self.peek() != Some(expected) {
                return Err(format!("expected `{}`, found {:?}", word, self.peek()));
            }
            self.pos += 1;
        }
        Ok(value)
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if matches!(c, '-' | '+' | '.' | 'e' | 'E') || c.is_ascii_digit())
        {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        text.parse::<f64>()
            .map(Json::Num)
            .map_err(|e| format!("invalid number `{}`: {}", text, e))
    }

    fn string(&mut self) -> Result<String, String> {
        self.eat('"')?;
        let mut out = String::new();
        loop {
            let c = self
                .peek()
                .ok_or_else(|| "unterminated string".to_string())?;
            self.pos += 1;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let esc = self
                        .peek()
                        .ok_or_else(|| "unterminated escape".to_string())?;
                    self.pos += 1;
                    match esc {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        '/' => out.push('/'),
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'u' => out.push(self.unicode_escape()?),
                        other => return Err(format!("unsupported escape `\\{}`", other)),
                    }
                }
                other => out.push(other),
            }
        }
    }

    /// Decode `\uXXXX`, combining UTF-16 surrogate pairs when present.
    fn unicode_escape(&mut self) -> Result<char, String> {
        let first = self.hex4()?;
        if !(0xD800..0xDC00).contains(&first) {
            return char::from_u32(first).ok_or_else(|| format!("bad escape `\\u{:04X}`", first));
        }
        // High surrogate: expect a low surrogate right after.
        if self.peek() == Some('\\') && self.chars.get(self.pos + 1) == Some(&'u') {
            self.pos += 2;
            let second = self.hex4()?;
            if (0xDC00..0xE000).contains(&second) {
                let combined = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                return char::from_u32(combined).ok_or_else(|| "bad surrogate pair".to_string());
            }
        }
        Ok('\u{FFFD}')
    }

    fn hex4(&mut self) -> Result<u32, String> {
        if self.pos + 4 > self.chars.len() {
            return Err("truncated \\u escape".to_string());
        }
        let text: String = self.chars[self.pos..self.pos + 4].iter().collect();
        self.pos += 4;
        u32::from_str_radix(&text, 16).map_err(|e| format!("bad \\u escape `{}`: {}", text, e))
    }

    fn object(&mut self) -> Result<Json, String> {
        self.eat('{')?;
        let mut map = BTreeMap::new();
        self.skip_ws()?;
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Json::Obj(map));
        }
        loop {
            self.skip_ws()?;
            let key = self.string()?;
            self.eat(':')?;
            let value = self.value()?;
            map.insert(key, value);
            self.skip_ws()?;
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                }
                Some('}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(map));
                }
                other => return Err(format!("expected `,` or `}}`, found {:?}", other)),
            }
        }
    }

    fn array(&mut self) -> Result<Json, String> {
        self.eat('[')?;
        let mut items = Vec::new();
        self.skip_ws()?;
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.skip_ws()?;
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                }
                Some(']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                other => return Err(format!("expected `,` or `]`, found {:?}", other)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use super::Json;

    #[test]
    fn parses_flat_payload() {
        let json = parse(r#"{"session":"abc","cwd":"/tmp/x","command":"ls -la"}"#).unwrap();
        assert_eq!(json.find_text(&["command"]).as_deref(), Some("ls -la"));
        assert_eq!(json.find_text(&["cwd"]).as_deref(), Some("/tmp/x"));
        assert_eq!(json.find_text(&["session"]).as_deref(), Some("abc"));
    }

    #[test]
    fn finds_nested_and_aliased_keys() {
        let json = parse(r#"{"meta":{"session_id":"s1"},"input":{"cmd":"rg todo"}}"#).unwrap();
        assert_eq!(
            json.find_text(&["session", "session_id"]).as_deref(),
            Some("s1")
        );
        assert_eq!(
            json.find_text(&["command", "cmd"]).as_deref(),
            Some("rg todo")
        );
    }

    #[test]
    fn shallow_key_wins_over_nested() {
        let json = parse(r#"{"command":"outer","extra":{"command":"inner"}}"#).unwrap();
        assert_eq!(json.find_text(&["command"]).as_deref(), Some("outer"));
    }

    #[test]
    fn escapes_and_unicode() {
        let json = parse(r#"{"command":"echo \"hi\" \u00e9 \uD83D\uDE00"}"#).unwrap();
        assert_eq!(
            json.find_text(&["command"]).as_deref(),
            Some("echo \"hi\" é \u{1F600}")
        );
    }

    #[test]
    fn ignores_trailing_noise() {
        let json = parse("{\"command\":\"ls\"}\n<trailing log line>").unwrap();
        assert_eq!(json.find_text(&["command"]).as_deref(), Some("ls"));
    }

    #[test]
    fn container_values_do_not_shadow_the_real_value() {
        let json = parse(r#"{"input":{"workdir":"/tmp","cmd":"ls"}}"#).unwrap();
        assert_eq!(json.find_text(&["command", "cmd"]).as_deref(), Some("ls"));
        let shadowed = parse(r#"{"command":{"nested":"x"},"cmd":"pwd"}"#).unwrap();
        assert_eq!(
            shadowed.find_text(&["command", "cmd"]).as_deref(),
            Some("pwd")
        );
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(parse("not json at all").is_err());
        assert!(parse("{\"command\": }").is_err());
        assert!(parse("{\"command\": \"unterminated").is_err());
    }

    #[test]
    fn null_values_are_skipped() {
        let json = parse(r#"{"command":null,"cmd":"pwd"}"#).unwrap();
        assert_eq!(json.find_text(&["command", "cmd"]).as_deref(), Some("pwd"));
        assert!(matches!(json.get("command"), Some(Json::Null)));
    }
}
