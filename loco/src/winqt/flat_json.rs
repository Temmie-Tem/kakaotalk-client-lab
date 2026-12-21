//! LOCO attachment JSON. Standalone stickers allow a kid array, replies and calls allow bounded nesting.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::{Error, Result};

const INVALID: Error = Error::Malformed("attachment JSON");

pub(super) fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", c as u32).unwrap(),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(super) enum JsonValue<'a> {
    Text(String),
    Number(&'a str),
    Bool(bool),
    Null,
    Object(Fields<'a>),
    Array,
    Kids(Vec<i64>),
}

pub(super) struct Fields<'a>(BTreeMap<String, JsonValue<'a>>);

impl<'a> Fields<'a> {
    pub fn get(&self, key: &str) -> Option<&JsonValue<'a>> {
        self.0.get(key)
    }

    pub fn text(&self, key: &str) -> Option<String> {
        match self.get(key)? {
            JsonValue::Text(s) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn number<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        match self.get(key)? {
            JsonValue::Number(n) => n.parse().ok(),
            _ => None,
        }
    }
}

pub(super) fn object(input: &str) -> Result<Fields<'_>> {
    parse(input, 0)
}

pub(super) fn nested_object(input: &str) -> Result<Fields<'_>> {
    parse(input, 16)
}

fn parse(input: &str, depth: usize) -> Result<Fields<'_>> {
    let mut reader = Reader(input);
    reader.space();
    let fields = reader.object(depth, depth == 0)?;
    reader.space();
    if !reader.0.is_empty() {
        return Err(INVALID);
    }
    Ok(fields)
}

struct Reader<'a>(&'a str);

impl<'a> Reader<'a> {
    fn object(&mut self, depth: usize, sticker: bool) -> Result<Fields<'a>> {
        let mut fields = BTreeMap::new();
        self.require('{')?;
        self.space();
        if !self.take('}') {
            loop {
                let key = self.string()?;
                self.space();
                self.require(':')?;
                self.space();
                let value = if sticker && key == "kid" && self.0.starts_with('[') {
                    let mut ids = serde_json::Deserializer::from_str(self.0).into_iter::<Vec<i64>>();
                    let kids = ids.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
                    self.0 = &self.0[ids.byte_offset()..];
                    JsonValue::Kids(kids)
                } else {
                    self.value(depth)?
                };
                // The server appends emoticonItemPath even when the sender supplied it.
                let repeated = matches!((fields.get(&key), &value),
                    (Some(JsonValue::Text(old)), JsonValue::Text(new)) if old == new);
                if !repeated && fields.insert(key, value).is_some() {
                    return Err(Error::Malformed("duplicate attachment JSON key"));
                }
                self.space();
                if self.take('}') {
                    break;
                }
                self.require(',')?;
                self.space();
            }
        }
        Ok(Fields(fields))
    }

    // Validate array elements (spoilers, ports, recLog) without retaining them.
    fn array(&mut self, depth: usize) -> Result<()> {
        self.require('[')?;
        self.space();
        if !self.take(']') {
            loop {
                self.value(depth)?;
                self.space();
                if self.take(']') {
                    break;
                }
                self.require(',')?;
                self.space();
            }
        }
        Ok(())
    }

    fn space(&mut self) {
        self.0 = self.0.trim_start_matches([' ', '\t', '\n', '\r']);
    }

    fn take(&mut self, c: char) -> bool {
        if let Some(rest) = self.0.strip_prefix(c) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn require(&mut self, c: char) -> Result<()> {
        self.take(c).then_some(()).ok_or(INVALID)
    }

    fn next(&mut self) -> Result<char> {
        let mut chars = self.0.chars();
        let c = chars.next().ok_or(INVALID)?;
        self.0 = chars.as_str();
        Ok(c)
    }

    fn hex_quad(&mut self) -> Result<u32> {
        let mut value = 0;
        for _ in 0..4 {
            value = value * 16 + self.next()?.to_digit(16).ok_or(INVALID)?;
        }
        Ok(value)
    }

    fn unicode(&mut self) -> Result<char> {
        let high = self.hex_quad()?;
        let code = if (0xd800..=0xdbff).contains(&high) {
            self.require('\\')?;
            self.require('u')?;
            let low = self.hex_quad()?;
            if !(0xdc00..=0xdfff).contains(&low) {
                return Err(INVALID);
            }
            0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00)
        } else {
            high
        };
        char::from_u32(code).ok_or(INVALID)
    }

    fn string(&mut self) -> Result<String> {
        self.require('"')?;
        let mut text = String::new();
        loop {
            let c = match self.next()? {
                '"' => return Ok(text),
                '\0'..='\u{1f}' => return Err(INVALID),
                '\\' => match self.next()? {
                    c @ ('"' | '\\' | '/') => c,
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => self.unicode()?,
                    _ => return Err(INVALID),
                },
                c => c,
            };
            text.push(c);
        }
    }

    fn digits(&mut self) -> Result<()> {
        let rest = self.0.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() == self.0.len() {
            return Err(INVALID);
        }
        self.0 = rest;
        Ok(())
    }

    fn number(&mut self) -> Result<&'a str> {
        let start = self.0;
        self.take('-');
        if !self.take('0') {
            self.digits()?;
        }
        if self.take('.') {
            self.digits()?;
        }
        if self.take('e') || self.take('E') {
            if !self.take('+') {
                self.take('-');
            }
            self.digits()?;
        }
        Ok(&start[..start.len() - self.0.len()])
    }

    fn value(&mut self, depth: usize) -> Result<JsonValue<'a>> {
        match self.0.chars().next() {
            Some('"') => Ok(JsonValue::Text(self.string()?)),
            Some('-' | '0'..='9') => Ok(JsonValue::Number(self.number()?)),
            Some('[' | '{') if depth == 0 => Err(Error::Malformed("nested attachment JSON")),
            Some('{') => self.object(depth - 1, false).map(JsonValue::Object),
            Some('[') => self.array(depth - 1).map(|_| JsonValue::Array),
            _ => {
                for (token, value) in [
                    ("true", JsonValue::Bool(true)),
                    ("false", JsonValue::Bool(false)),
                    ("null", JsonValue::Null),
                ] {
                    if let Some(rest) = self.0.strip_prefix(token) {
                        self.0 = rest;
                        return Ok(value);
                    }
                }
                Err(INVALID)
            }
        }
    }
}
