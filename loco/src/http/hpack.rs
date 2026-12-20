//! RFC 7541. Only the origin's :authority is indexed on outbound streams.
use super::MAX_METADATA;
use crate::{Error, Result};
use std::{collections::VecDeque, sync::LazyLock};

const BAD: Error = Error::Malformed("HPACK");
type Field = (Vec<u8>, Vec<u8>);

// Appendix A, indices start at 1.
#[rustfmt::skip]
const STATIC: [(&str, &str); 61] = [
    (":authority",""), (":method","GET"), (":method","POST"), (":path","/"),
    (":path","/index.html"), (":scheme","http"), (":scheme","https"),
    (":status","200"), (":status","204"), (":status","206"), (":status","304"),
    (":status","400"), (":status","404"), (":status","500"), ("accept-charset",""),
    ("accept-encoding","gzip, deflate"), ("accept-language",""), ("accept-ranges",""),
    ("accept",""), ("access-control-allow-origin",""), ("age",""), ("allow",""),
    ("authorization",""), ("cache-control",""), ("content-disposition",""),
    ("content-encoding",""), ("content-language",""), ("content-length",""),
    ("content-location",""), ("content-range",""), ("content-type",""), ("cookie",""),
    ("date",""), ("etag",""), ("expect",""), ("expires",""), ("from",""), ("host",""),
    ("if-match",""), ("if-modified-since",""), ("if-none-match",""), ("if-range",""),
    ("if-unmodified-since",""), ("last-modified",""), ("link",""), ("location",""),
    ("max-forwards",""), ("proxy-authenticate",""), ("proxy-authorization",""),
    ("range",""), ("referer",""), ("refresh",""), ("retry-after",""), ("server",""),
    ("set-cookie",""), ("strict-transport-security",""), ("transfer-encoding",""),
    ("user-agent",""), ("vary",""), ("via",""), ("www-authenticate",""),
];

fn integer(out: &mut Vec<u8>, tag: u8, mask: u8, mut n: usize) {
    if n < mask as usize {
        out.push(tag | n as u8);
        return;
    }
    out.push(tag | mask);
    n -= mask as usize;
    while n >= 128 {
        out.push(128 | n as u8);
        n >>= 7;
    }
    out.push(n as u8);
}

fn literal(out: &mut Vec<u8>, s: &str) {
    integer(out, 0, 127, s.len());
    out.extend_from_slice(s.as_bytes());
}

pub(super) fn encode(out: &mut Vec<u8>, name: &str, value: &str) {
    if let Some(i) = STATIC.iter().position(|p| p == &(name, value)) {
        integer(out, 128, 127, i + 1);
        return;
    }
    if let Some(i) = STATIC.iter().position(|p| p.0 == name) {
        integer(out, 0, 15, i + 1);
    } else {
        out.push(0);
        literal(out, name);
    }
    literal(out, value);
}

/// The connection is bound to a single host. Keep at most one entry (62),
/// never credentials, paths or arbitrary user headers.
pub(super) struct Encoder {
    capacity: usize,
    resize: bool,
    authority: Option<String>,
}

impl Encoder {
    const AUTHORITY_COST: usize = 32 + ":authority".len();

    pub(super) fn new() -> Self {
        Self { capacity: 4096, resize: false, authority: None }
    }

    pub(super) fn limit(&mut self, limit: usize) {
        // We need no extra capacity if the peer later raises its limit.
        if limit < self.capacity {
            self.capacity = limit;
            self.resize = true;
            if self.authority.as_ref().is_some_and(|h| h.len() + Self::AUTHORITY_COST > limit) {
                self.authority = None;
            }
        }
    }

    pub(super) fn prefix(&mut self, method: &str, host: &str) -> Vec<u8> {
        let mut out = Vec::new();
        if self.resize {
            integer(&mut out, 32, 31, self.capacity);
            self.resize = false;
        }
        encode(&mut out, ":method", method);
        encode(&mut out, ":scheme", "https");
        if self.authority.as_deref() == Some(host) {
            integer(&mut out, 128, 127, STATIC.len() + 1);
        } else if self.authority.is_none() && host.len() + Self::AUTHORITY_COST <= self.capacity {
            out.push(0x41); // incremental indexing, static name 1
            literal(&mut out, host);
            self.authority = Some(host.into());
        } else {
            encode(&mut out, ":authority", host);
        }
        out
    }
}

// Appendix B in symbol order, including EOS. Canonical codes are assigned
// by increasing length, then increasing symbol number.
#[rustfmt::skip]
const LENGTHS: [u8; 257] = [
    13, 23, 28, 28, 28, 28, 28, 28, 28, 24, 30, 28, 28, 30, 28, 28,
    28, 28, 28, 28, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    6, 10, 10, 12, 13, 6, 8, 11, 10, 10, 8, 11, 8, 6, 6, 6,
    5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 15, 6, 12, 10,
    13, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 8, 7, 8, 13, 19, 13, 14, 6,
    15, 5, 6, 5, 6, 5, 6, 6, 6, 5, 7, 7, 6, 6, 6, 5,
    6, 7, 6, 5, 5, 6, 7, 7, 7, 7, 7, 15, 11, 14, 13, 28,
    20, 22, 20, 20, 22, 22, 22, 23, 22, 23, 23, 23, 23, 23, 24, 23,
    24, 24, 22, 23, 24, 23, 23, 23, 23, 21, 22, 23, 22, 23, 23, 24,
    22, 21, 20, 22, 22, 23, 23, 21, 23, 22, 22, 24, 21, 22, 23, 23,
    21, 21, 22, 21, 23, 22, 23, 23, 20, 22, 22, 22, 23, 22, 22, 23,
    26, 26, 20, 19, 22, 23, 22, 25, 26, 26, 26, 27, 27, 26, 24, 25,
    19, 21, 26, 27, 27, 26, 27, 24, 21, 21, 26, 26, 28, 27, 27, 27,
    20, 24, 20, 21, 22, 21, 21, 23, 22, 22, 25, 25, 24, 24, 26, 23,
    26, 27, 26, 26, 27, 27, 27, 27, 27, 28, 27, 27, 27, 27, 27, 26,
    30,
];

#[derive(Default)]
struct Node {
    next: [usize; 2],
    symbol: Option<usize>,
}

static TREE: LazyLock<Vec<Node>> = LazyLock::new(|| {
    let mut nodes = vec![Node::default()];
    let mut code = 0u32;
    for len in 1..=30 {
        code <<= 1;
        for (symbol, &bits) in LENGTHS.iter().enumerate() {
            if len != bits { continue; }
            let mut node = 0;
            for shift in (0..len).rev() {
                let bit = ((code >> shift) & 1) as usize;
                if nodes[node].next[bit] == 0 {
                    nodes[node].next[bit] = nodes.len();
                    nodes.push(Node::default());
                }
                node = nodes[node].next[bit];
            }
            nodes[node].symbol = Some(symbol);
            code += 1;
        }
    }
    nodes
});

fn huffman(input: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut node = 0;
    let mut tail = 0u32;
    let mut bits = 0;
    for byte in input {
        for shift in (0..8).rev() {
            let bit = (byte >> shift) & 1;
            node = TREE[node].next[bit as usize];
            tail = (tail << 1) | u32::from(bit);
            bits += 1;
            if let Some(symbol) = TREE[node].symbol {
                out.push(u8::try_from(symbol).map_err(|_| BAD)?); // EOS in payload
                node = 0;
                tail = 0;
                bits = 0;
            }
        }
    }
    if bits > 7 || tail != (1 << bits) - 1 { return Err(BAD); }
    Ok(out)
}

fn number(input: &mut &[u8], mask: u8) -> Result<usize> {
    let mut n = usize::from(input.split_off_first().ok_or(BAD)? & mask);
    if n < mask as usize { return Ok(n); }
    for shift in (0..usize::BITS).step_by(7) {
        let b = *input.split_off_first().ok_or(BAD)?;
        let v = usize::from(b & 127);
        if v > (usize::MAX - n) >> shift { return Err(BAD); }
        n += v << shift;
        if b < 128 { return Ok(n); }
    }
    Err(BAD)
}

fn string(input: &mut &[u8]) -> Result<Vec<u8>> {
    let coded = input.first().ok_or(BAD)? & 128 != 0;
    let len = number(input, 127)?;
    let bytes = input.split_off(..len).ok_or(BAD)?;
    if coded { huffman(bytes) } else { Ok(bytes.to_vec()) }
}

pub(super) struct Decoder {
    table: VecDeque<Field>,
    size: usize,
    capacity: usize,
    limit: usize,
}

fn cost((name, value): &Field) -> usize { name.len() + value.len() + 32 }

impl Decoder {
    pub(super) fn new(limit: usize) -> Self {
        Self { table: VecDeque::new(), size: 0, capacity: limit, limit }
    }

    fn lookup(&self, index: usize) -> Result<Field> {
        let i = index.checked_sub(1).ok_or(BAD)?;
        if let Some(&(k, v)) = STATIC.get(i) {
            return Ok((k.into(), v.into()));
        }
        self.table.get(i - STATIC.len()).cloned().ok_or(BAD)
    }

    fn evict(&mut self) {
        while self.size > self.capacity {
            self.size -= cost(&self.table.pop_back().unwrap());
        }
    }

    pub(super) fn decode(&mut self, mut input: &[u8]) -> Result<Vec<Field>> {
        let mut result = Vec::new();
        let mut budget = MAX_METADATA;
        while let Some(&tag) = input.first() {
            let field = match tag {
                128.. => self.lookup(number(&mut input, 127)?)?,
                32..=63 => {
                    let n = number(&mut input, 31)?;
                    if !result.is_empty() || n > self.limit { return Err(BAD); }
                    self.capacity = n;
                    self.evict();
                    continue;
                }
                _ => {
                    let insert = tag & 64 != 0;
                    let index = number(&mut input, if insert { 63 } else { 15 })?;
                    let name = if index == 0 { string(&mut input)? } else { self.lookup(index)?.0 };
                    let pair = (name, string(&mut input)?);
                    if insert {
                        self.size += cost(&pair);
                        self.table.push_front(pair.clone());
                        self.evict();
                    }
                    pair
                }
            };
            budget = budget.checked_sub(cost(&field)).ok_or(Error::BufferTooLarge)?;
            result.push(field);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
