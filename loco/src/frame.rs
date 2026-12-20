//! 22-byte LOCO packet header and packet encoding. Spec §2.

use crate::{Error, Result};

pub const HEADER_SIZE: usize = 22;
pub const METHOD_FIELD_SIZE: usize = 11;
pub const DEFAULT_MAX_BODY: u32 = 16 << 20;
pub const BODY_TYPE_BSON: u8 = 0;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Header {
    pub packet_id: u32,
    pub status: u16,
    pub method: String,
    pub body_type: u8,
    pub body_len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Packet {
    pub header: Header,
    pub body: Vec<u8>,
}

fn effective_max(max_body: u32) -> u32 {
    if max_body == 0 {
        DEFAULT_MAX_BODY
    } else {
        max_body
    }
}

impl Header {
    /// Method: 1..=11 bytes of ASCII without NUL, zero-padded on the wire.
    pub fn encode(&self) -> Result<[u8; HEADER_SIZE]> {
        let method = self.method.as_bytes();
        if method.is_empty()
            || method.len() > METHOD_FIELD_SIZE
            || method.iter().any(|&b| b == 0 || b > 0x7f)
        {
            return Err(Error::InvalidMethod);
        }
        let mut out = [0u8; HEADER_SIZE];
        out[0..4].copy_from_slice(&self.packet_id.to_le_bytes());
        out[4..6].copy_from_slice(&self.status.to_le_bytes());
        out[6..6 + method.len()].copy_from_slice(method);
        out[17] = self.body_type;
        out[18..22].copy_from_slice(&self.body_len.to_le_bytes());
        Ok(out)
    }

    /// Parses the first 22 bytes of `src`; later bytes are ignored.
    /// `max_body == 0` means [`DEFAULT_MAX_BODY`].
    pub fn parse(src: &[u8], max_body: u32) -> Result<Header> {
        if src.len() < HEADER_SIZE {
            return Err(Error::InvalidFrame);
        }
        let field = &src[6..17];
        let end = field.iter().position(|&b| b == 0).unwrap_or(METHOD_FIELD_SIZE);
        if end == 0 || field[..end].iter().any(|&b| b > 0x7f) || field[end..].iter().any(|&b| b != 0) {
            return Err(Error::InvalidMethod);
        }
        let body_len = u32::from_le_bytes(src[18..22].try_into().unwrap());
        if body_len > effective_max(max_body) {
            return Err(Error::BodyTooLarge);
        }
        Ok(Header {
            packet_id: u32::from_le_bytes(src[0..4].try_into().unwrap()),
            status: u16::from_le_bytes(src[4..6].try_into().unwrap()),
            // Checked ASCII above, so this cannot fail.
            method: String::from_utf8(field[..end].to_vec()).map_err(|_| Error::InvalidMethod)?,
            body_type: src[17],
            body_len,
        })
    }
}

impl Packet {
    /// A BSON request packet with status 0.
    pub fn request(packet_id: u32, method: &str, body: Vec<u8>) -> Packet {
        Packet {
            header: Header { packet_id, status: 0, method: method.to_owned(), body_type: BODY_TYPE_BSON, body_len: 0 },
            body,
        }
    }

    /// Encodes header and body. The header's `body_len` is ignored and
    /// derived from `body`.
    pub fn encode(&self, max_body: u32) -> Result<Vec<u8>> {
        if self.body.len() as u64 > effective_max(max_body) as u64 {
            return Err(Error::BodyTooLarge);
        }
        let mut header = self.header.clone();
        header.body_len = self.body.len() as u32;
        let mut out = Vec::with_capacity(HEADER_SIZE + self.body.len());
        out.extend_from_slice(&header.encode()?);
        out.extend_from_slice(&self.body);
        Ok(out)
    }
}
