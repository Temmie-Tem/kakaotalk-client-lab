//! Ordered BSON documents for LOCO. All wire lengths are signed little-endian i32.

use crate::{Error, Result};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document(Vec<(String, Value)>);

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Double(f64),
    String(String),
    Document(Document),
    Array(Vec<Value>),
    Binary { subtype: u8, data: Vec<u8> },
    Undefined,
    ObjectId([u8; 12]),
    Bool(bool),
    DateTime(i64),
    Null,
    Int32(i32),
    Timestamp(u64),
    Int64(i64),
    Decimal128([u8; 16]),
}

impl Document {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a field, preserving duplicates. BSON keys cannot contain NUL.
    #[must_use]
    pub fn push(mut self, key: impl Into<String>, value: Value) -> Self {
        let key = key.into();
        assert!(!key.contains('\0'), "NUL in BSON key");
        self.0.push((key, value));
        self
    }

    /// Stably sort this document by key bytes, leaving nested values intact.
    #[must_use]
    pub fn sorted(mut self) -> Self {
        self.0.sort_by(|(a, _), (b, _)| a.as_bytes().cmp(b.as_bytes()));
        self
    }

    /// Return the first matching field, as in Go's Raw.LookupErr.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub(crate) fn fields_mut(&mut self) -> &mut [(String, Value)] {
        &mut self.0
    }

    pub(crate) fn values(&self) -> impl Iterator<Item = &Value> {
        self.0.iter().map(|(_, value)| value)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_container(out, |out| {
            for (key, value) in &self.0 {
                value.write(key, out);
            }
        });
    }

    /// Decode one complete document, allowing up to 100 nested containers.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        Self::read(bytes, 0)
    }

    fn read(bytes: &[u8], depth: usize) -> Result<Self> {
        let mut fields = Vec::new();
        let mut input = Reader::document(bytes)?;
        while !input.0.is_empty() {
            let (key, field) = input.element()?;
            fields.push((utf8(key)?.to_owned(), field.decode(depth)?));
        }
        Ok(Self(fields))
    }
}

fn length(n: usize) -> [u8; 4] {
    i32::try_from(n)
        .expect("BSON length exceeds i32")
        .to_le_bytes()
}

fn write_container(out: &mut Vec<u8>, write_fields: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    write_fields(out);
    out.push(0);
    let size = length(out.len() - start);
    out[start..start + 4].copy_from_slice(&size);
}

impl Value {
    fn write(&self, key: &str, out: &mut Vec<u8>) {
        out.push(match self {
            Self::Double(_) => 0x01,
            Self::String(_) => 0x02,
            Self::Document(_) => 0x03,
            Self::Array(_) => 0x04,
            Self::Binary { .. } => 0x05,
            Self::Undefined => 0x06,
            Self::ObjectId(_) => 0x07,
            Self::Bool(_) => 0x08,
            Self::DateTime(_) => 0x09,
            Self::Null => 0x0a,
            Self::Int32(_) => 0x10,
            Self::Timestamp(_) => 0x11,
            Self::Int64(_) => 0x12,
            Self::Decimal128(_) => 0x13,
        });
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        match self {
            Self::Double(n) => out.extend_from_slice(&n.to_le_bytes()),
            Self::String(s) => {
                out.extend_from_slice(&length(s.len() + 1));
                out.extend_from_slice(s.as_bytes());
                out.push(0);
            }
            Self::Document(doc) => doc.write(out),
            Self::Array(values) => write_container(out, |out| {
                for (i, value) in values.iter().enumerate() {
                    value.write(&i.to_string(), out);
                }
            }),
            Self::Binary { subtype, data } => {
                // Legacy subtype 2 includes a second length inside the payload.
                let extra = if *subtype == 2 { 4 } else { 0 };
                out.extend_from_slice(&length(data.len() + extra));
                out.push(*subtype);
                if *subtype == 2 {
                    out.extend_from_slice(&length(data.len()));
                }
                out.extend_from_slice(data);
            }
            Self::Undefined | Self::Null => {}
            Self::ObjectId(bytes) => out.extend_from_slice(bytes),
            Self::Bool(b) => out.push(u8::from(*b)),
            Self::DateTime(n) | Self::Int64(n) => out.extend_from_slice(&n.to_le_bytes()),
            Self::Int32(n) => out.extend_from_slice(&n.to_le_bytes()),
            Self::Timestamp(n) => out.extend_from_slice(&n.to_le_bytes()),
            Self::Decimal128(bytes) => out.extend_from_slice(bytes),
        }
    }
}

fn utf8(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| Error::Bson("invalid UTF-8"))
}

fn fixed<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    bytes.try_into().map_err(|_| Error::Bson("invalid field size"))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn document(bytes: &'a [u8]) -> Result<Self> {
        let mut input = Self(bytes);
        if input.length()? != bytes.len() {
            return Err(Error::Bson("document length mismatch"));
        }
        // Reserve the final NUL so a key or value cannot consume it.
        let fields = input.0
            .strip_suffix(&[0])
            .ok_or(Error::Bson("missing document NUL"))?;
        Ok(Self(fields))
    }

    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let (head, tail) = self.0
            .split_at_checked(size)
            .ok_or(Error::Bson("truncated field"))?;
        self.0 = tail;
        Ok(head)
    }

    fn length(&mut self) -> Result<usize> {
        let n = i32::from_le_bytes(fixed(self.take(4)?)?);
        usize::try_from(n).map_err(|_| Error::Bson("negative length"))
    }

    fn element(&mut self) -> Result<(&'a [u8], Field<'a>)> {
        let tag = self.take(1)?[0];
        let end = self.0
            .iter()
            .position(|&b| b == 0)
            .ok_or(Error::Bson("missing key NUL"))?;
        let key = &self.take(end + 1)?[..end];
        let size = match tag {
            0x01 | 0x09 | 0x11 | 0x12 => 8,
            0x02 => self.length()?,
            0x03 | 0x04 => Reader(self.0).length()?,
            0x05 => self.length()? + 1, // include the subtype
            0x06 | 0x0a => 0,
            0x07 => 12,
            0x08 => 1,
            0x10 => 4,
            0x13 => 16,
            _ => return Err(Error::Bson("unknown type")),
        };
        Ok((key, Field { tag, bytes: self.take(size)? }))
    }
}

struct Field<'a> {
    tag: u8,
    bytes: &'a [u8],
}

impl Field<'_> {
    fn decode(self, depth: usize) -> Result<Value> {
        // Bound recursion even when many small containers fit in one packet.
        if depth >= 100 && matches!(self.tag, 0x03 | 0x04) {
            return Err(Error::Bson("nesting too deep"));
        }
        let bytes = self.bytes;
        Ok(match self.tag {
            0x01 => Value::Double(f64::from_le_bytes(fixed(bytes)?)),
            0x02 => {
                let text = bytes
                    .strip_suffix(&[0])
                    .ok_or(Error::Bson("missing string NUL"))?;
                Value::String(utf8(text)?.to_owned())
            }
            0x03 => Value::Document(Document::read(bytes, depth + 1)?),
            0x04 => {
                let mut input = Reader::document(bytes)?;
                let mut values = Vec::new();
                while !input.0.is_empty() {
                    let (key, field) = input.element()?;
                    utf8(key)?;
                    values.push(field.decode(depth + 1)?);
                }
                Value::Array(values)
            }
            0x05 => {
                let subtype = bytes[0];
                let mut data = Reader(&bytes[1..]);
                if subtype == 2 && data.length()? != data.0.len() {
                    return Err(Error::Bson("legacy binary length mismatch"));
                }
                Value::Binary { subtype, data: data.0.to_vec() }
            }
            0x06 => Value::Undefined,
            0x07 => Value::ObjectId(fixed(bytes)?),
            0x08 => match bytes[0] {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(Error::Bson("invalid boolean")),
            },
            0x09 => Value::DateTime(i64::from_le_bytes(fixed(bytes)?)),
            0x0a => Value::Null,
            0x10 => Value::Int32(i32::from_le_bytes(fixed(bytes)?)),
            0x11 => Value::Timestamp(u64::from_le_bytes(fixed(bytes)?)),
            0x12 => Value::Int64(i64::from_le_bytes(fixed(bytes)?)),
            0x13 => Value::Decimal128(fixed(bytes)?),
            _ => return Err(Error::Bson("unknown type")),
        })
    }
}

// Booking uses bson.Raw.LookupErr. Stop at the first match at each level,
// skipping unrelated values by their wire sizes without decoding them.
pub(crate) fn lookup(mut bytes: &[u8], path: &[&str]) -> Option<Value> {
    for (i, name) in path.iter().enumerate() {
        let mut input = Reader(bytes);
        let size = input.length().ok()?.checked_sub(5)?;
        // A missing suffix need not prevent reading a complete earlier field.
        input.0 = &input.0[..size.min(input.0.len())];
        loop {
            let (key, field) = input.element().ok()?;
            if key != name.as_bytes() {
                continue;
            }
            if i + 1 == path.len() {
                return field.decode(0).ok();
            }
            if field.tag != 0x03 {
                return None;
            }
            bytes = field.bytes;
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_invalid(bytes: &[u8]) {
        assert!(matches!(Document::decode(bytes), Err(Error::Bson(_))), "{bytes:?}");
    }

    fn document(fields: &[u8]) -> Vec<u8> {
        let mut bytes = length(fields.len() + 5).to_vec();
        bytes.extend_from_slice(fields);
        bytes.push(0);
        bytes
    }

    #[test]
    fn sorting_is_stable_and_opt_in() {
        let doc = Document::new()
            .push("a", Value::Int32(2))
            .push("Z", Value::Null)
            .push("a", Value::Int32(1));
        let sorted = doc.clone().sorted();
        assert_eq!(Document::decode(&doc.encode()).unwrap(), doc);
        assert_ne!(doc.encode(), sorted.encode());
        assert_eq!(sorted, Document::new()
            .push("Z", Value::Null)
            .push("a", Value::Int32(2))
            .push("a", Value::Int32(1)));
    }

    #[test]
    fn all_types_round_trip() {
        let inner = Document::new().push("한글", Value::String("a\0🙂".into()));
        let doc = Document::new()
            .push("f", Value::Double(-1.25))
            .push("s", Value::String(String::new()))
            .push("d", Value::Document(inner))
            .push("a", Value::Array(vec![Value::Null, Value::Array(vec![])]))
            .push("b", Value::Binary { subtype: 0x80, data: vec![0, 1, 255] })
            .push("u", Value::Undefined)
            .push("o", Value::ObjectId([12; 12]))
            .push("t", Value::Bool(true))
            .push("f", Value::Bool(false))
            .push("date", Value::DateTime(-123456))
            .push("", Value::Null)
            .push("i", Value::Int32(i32::MIN))
            .push("ts", Value::Timestamp(u64::MAX))
            .push("l", Value::Int64(i64::MAX))
            .push("n", Value::Decimal128([0xab; 16]));
        let decoded = Document::decode(&doc.encode()).unwrap();
        assert_eq!(decoded, doc);
        assert_eq!(decoded.get("f"), Some(&Value::Double(-1.25)));
        assert_eq!(decoded.get("absent"), None);
        assert_eq!(Document::new().encode(), [5, 0, 0, 0, 0]);
    }

    #[test]
    fn array_keys_are_parsed_but_not_used_as_indices() {
        let doc = Document::new().push("a", Value::Array(vec![Value::Null, Value::Bool(true)]));
        let mut bytes = document(b"\x04a\0\x0c\0\0\0\x0a0\0\x081\0\x01\0");
        assert_eq!(doc.encode(), bytes);
        bytes[12] = b'x';
        bytes[15] = b'x';
        assert_eq!(Document::decode(&bytes).unwrap(), doc);
        bytes[12] = 0xff;
        assert_invalid(&bytes);
    }

    #[test]
    fn legacy_binary_has_two_lengths() {
        let doc = Document::new().push("b", Value::Binary { subtype: 2, data: vec![42] });
        let mut bytes = document(b"\x05b\0\x05\0\0\0\x02\x01\0\0\0*");
        assert_eq!(doc.encode(), bytes);
        assert_eq!(Document::decode(&bytes).unwrap(), doc);
        bytes[12] = 0;
        assert_invalid(&bytes);
    }

    #[test]
    fn rejects_bad_document_boundaries() {
        let bytes = document(b"\x03a\0\x05\0\0\0\0");
        for end in 0..bytes.len() {
            assert_invalid(&bytes[..end]);
        }
        assert_invalid(&[bytes.as_slice(), &[0]].concat());
        assert_invalid(&[4, 0, 0, 0]);
        assert_invalid(&[5, 0, 0, 0, 1]);
        assert_invalid(&[255, 255, 255, 255, 0]);
        assert_invalid(&document(b"\x03a\0\x06\0\0\0\0"));
        assert_invalid(&document(b"\x04a\0\x05\0\0\0x"));
    }

    #[test]
    fn rejects_malformed_elements() {
        for fields in [
            &b"\x0ak"[..],                   // key cannot borrow document NUL
            b"\x0a\xff\0",                   // non-UTF-8 key
            b"\x02s\0\0\0\0\0",              // zero string length
            b"\x02s\0\x02\0\0\0\xff\0",      // non-UTF-8 string
            b"\x02s\0\x01\0\0\0x",           // missing NUL
            b"\x02s\0\xff\xff\xff\x7f",      // oversized string
            b"\x05b\0\xff\xff\xff\xff\0",    // negative binary length
            b"\x05b\0\0\0\0\0",              // missing subtype
            b"\x05b\0\x01\0\0\0\0",          // missing binary data
            b"\x08b\0\x02",                  // invalid boolean
            b"\x10i\0\x01\0\0",              // truncated integer
            b"\x14k\0",                      // unsupported tag
            b"\0\0",                         // premature document terminator
        ] {
            assert_invalid(&document(fields));
        }
    }

    #[test]
    fn limits_recursive_descent() {
        let mut bytes = document(&[]);
        for _ in 0..101 {
            bytes = document(&[&b"\x03d\0"[..], &bytes].concat());
        }
        assert_invalid(&bytes);
    }
}
