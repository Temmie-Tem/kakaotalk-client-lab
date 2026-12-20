//! One request on stream 1 of a fresh connection. No push, retry or reuse.
use super::{hpack, valid_field, Request, Response, MAX_BODY, MAX_METADATA};
use crate::{Error, Result};
use std::io::{Read, Write};

const BAD: Error = Error::Malformed("HTTP/2");
const FRAME: usize = 16384;
const MAX_WINDOW: i64 = 0x7fff_ffff;
const DATA: u8 = 0;
const HEADERS: u8 = 1;
const PRIORITY: u8 = 2;
const RESET: u8 = 3;
const SETTINGS: u8 = 4;
const PUSH_PROMISE: u8 = 5;
const PING: u8 = 6;
const GOAWAY: u8 = 7;
const WINDOW: u8 = 8;
const CONTINUATION: u8 = 9;
const ACK: u8 = 1;
const END_STREAM: u8 = 1;
const END_HEADERS: u8 = 4;

fn regular(key: &str, value: &str) -> bool {
    valid_field(key, value) && !key.bytes().any(|b| b.is_ascii_uppercase())
        && !matches!(key, "connection" | "proxy-connection" | "keep-alive" | "transfer-encoding" | "upgrade")
        && (key != "te" || value == "trailers")
}

pub(super) fn headers(r: &Request<'_>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // [추정] Pseudo-header order is invisible through the proxy.
    for (key, value) in [(":method", r.method), (":scheme", "https"), (":authority", r.host), (":path", r.path)] {
        hpack::encode(&mut out, key, value);
    }
    let mut has_length = false;
    for &(key, ref value) in &r.headers {
        if !regular(key, value) || key == "host" { return Err(BAD); }
        if key == "content-length" {
            if has_length || value != &r.body.len().to_string() { return Err(BAD); }
            has_length = true;
        }
        hpack::encode(&mut out, key, value);
    }
    if out.len() > MAX_METADATA { return Err(Error::BufferTooLarge); }
    Ok(out)
}

fn send(w: &mut impl Write, kind: u8, flags: u8, stream: u32, data: &[u8]) -> Result<()> {
    let mut header = [0; 9];
    header[..3].copy_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
    header[3] = kind;
    header[4] = flags;
    header[5..].copy_from_slice(&stream.to_be_bytes());
    w.write_all(&header)?;
    w.write_all(data)?;
    Ok(())
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

struct Frame {
    kind: u8,
    flags: u8,
    stream: u32,
    data: Vec<u8>,
}

impl Frame {
    fn read(io: &mut impl Read) -> Result<Self> {
        let mut head = [0; 9];
        io.read_exact(&mut head)?;
        let len = (word(&head) >> 8) as usize;
        if len > FRAME { return Err(BAD); }
        let mut data = vec![0; len];
        io.read_exact(&mut data)?;
        Ok(Self { kind: head[3], flags: head[4], stream: word(&head[5..]) & 0x7fff_ffff, data })
    }

    fn payload(&self) -> Result<&[u8]> {
        let mut data = self.data.as_slice();
        if self.flags & 8 != 0 {
            let (&pad, rest) = data.split_first().ok_or(BAD)?;
            data = &rest[..rest.len().checked_sub(pad as usize).ok_or(BAD)?];
        }
        if self.kind == HEADERS && self.flags & 32 != 0 {
            data = data.get(5..).ok_or(BAD)?;
        }
        Ok(data)
    }

    fn block(&self, io: &mut impl Read) -> Result<Vec<u8>> {
        let mut block = self.payload()?.to_vec();
        let mut flags = self.flags;
        while flags & END_HEADERS == 0 {
            let next = Self::read(io)?;
            if next.kind != CONTINUATION || next.stream != 1 { return Err(BAD); }
            if block.len() + next.data.len() > MAX_METADATA { return Err(Error::BufferTooLarge); }
            block.extend(next.data);
            flags = next.flags;
        }
        Ok(block)
    }
}

struct Peer {
    connection: i64,
    stream: i64,
    initial: i64,
    frame: usize,
}

impl Peer {
    fn settings(&mut self, data: &[u8]) -> Result<()> {
        let (items, remainder) = data.as_chunks::<6>();
        if !remainder.is_empty() { return Err(BAD); }
        for item in items {
            let value = word(&item[2..]);
            match u16::from_be_bytes([item[0], item[1]]) {
                2 if value > 1 => return Err(BAD),
                4 => {
                    let n = i64::from(value);
                    self.stream += n - self.initial;
                    if n > MAX_WINDOW || self.stream > MAX_WINDOW { return Err(BAD); }
                    self.initial = n;
                }
                5 => {
                    if !(16384..=0xff_ffff).contains(&value) { return Err(BAD); }
                    self.frame = value as usize;
                }
                _ => (),
            }
        }
        Ok(())
    }

    fn update(&mut self, stream: u32, data: &[u8]) -> Result<()> {
        if data.len() != 4 || stream > 1 { return Err(BAD); }
        let delta = i64::from(word(data)) & MAX_WINDOW;
        let window = if stream == 0 { &mut self.connection } else { &mut self.stream };
        *window += delta;
        if delta == 0 || *window > MAX_WINDOW { return Err(BAD); }
        Ok(())
    }

    fn write_data(&mut self, io: &mut impl Write, body: &mut &[u8]) -> Result<()> {
        while !body.is_empty() && self.connection > 0 && self.stream > 0 {
            let n = self.frame.min(body.len()).min(self.connection.min(self.stream) as usize);
            let chunk = body.split_off(..n).unwrap();
            send(io, DATA, if body.is_empty() { END_STREAM } else { 0 }, 1, chunk)?;
            self.connection -= n as i64;
            self.stream -= n as i64;
        }
        Ok(())
    }
}

fn receive_headers(decoder: &mut hpack::Decoder, block: &[u8], response: &mut Response, end: bool) -> Result<()> {
    let trailers = response.status != 0;
    if trailers && !end { return Err(BAD); }
    let mut fields = decoder.decode(block)?.into_iter();
    let mut status = response.status;
    if !trailers {
        let (key, value) = fields.next().ok_or(BAD)?;
        if key != b":status" || value.len() != 3 { return Err(BAD); }
        status = std::str::from_utf8(&value).map_err(|_| BAD)?.parse().map_err(|_| BAD)?;
        if !(100..600).contains(&status) || status == 101 || (status < 200 && end) { return Err(BAD); }
    }
    for (k, v) in fields {
        let key = String::from_utf8(k).map_err(|_| BAD)?;
        let value = String::from_utf8(v).map_err(|_| BAD)?;
        if !regular(&key, &value) || trailers && key == "content-length" { return Err(BAD); }
        if status >= 200 { response.headers.push((key, value)); }
    }
    if status >= 200 { response.status = status; }
    Ok(())
}

fn finish(response: Response) -> Result<Response> {
    let mut seen = false;
    for (k, v) in &response.headers {
        if k == "content-length" {
            let size = v.parse::<usize>().map_err(|_| BAD)?;
            if seen || !v.bytes().all(|b| b.is_ascii_digit())
                || response.status != 304 && size != response.body.len()
            {
                return Err(BAD);
            }
            seen = true;
        }
    }
    Ok(response)
}

fn start(io: &mut impl Write, headers: &[u8], empty: bool) -> Result<()> {
    io.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")?;
    // [추정] Disable push, retain the RFC defaults for all other settings.
    send(io, SETTINGS, 0, 0, &[0, 2, 0, 0, 0, 0])?;
    let mut parts = headers.chunks(FRAME).peekable();
    let mut kind = HEADERS;
    while let Some(chunk) = parts.next() {
        let mut flags = if parts.peek().is_none() { END_HEADERS } else { 0 };
        if kind == HEADERS && empty { flags |= END_STREAM; }
        send(io, kind, flags, 1, chunk)?;
        kind = CONTINUATION;
    }
    Ok(())
}

pub(super) fn exchange(io: &mut (impl Read + Write), headers: &[u8], mut body: &[u8]) -> Result<Response> {
    start(io, headers, body.is_empty())?;
    // Wait for the initial peer SETTINGS before sending DATA. Later window
    // reductions may leave the stream in debt until another WINDOW_UPDATE.
    let mut peer = Peer { connection: 65535, stream: 65535, initial: 65535, frame: FRAME };
    let mut decoder = hpack::Decoder::new(4096);
    let mut response = Response { status: 0, headers: vec![], body: vec![] };
    let mut first = true;
    let mut acked = false;
    loop {
        io.flush()?;
        let f = Frame::read(io)?;
        let data = &f.data;
        if first && f.kind != GOAWAY && (f.kind != SETTINGS || f.flags & ACK != 0) {
            return Err(BAD);
        }
        first = false;
        let end = f.flags & END_STREAM != 0;
        match (f.kind, f.stream) {
            (SETTINGS, 0) => {
                if f.flags & ACK != 0 {
                    if acked || !data.is_empty() { return Err(BAD); }
                    acked = true;
                } else {
                    peer.settings(data)?;
                    send(io, SETTINGS, ACK, 0, &[])?;
                }
            }
            (WINDOW, id) => peer.update(id, data)?,
            (PING, 0) if data.len() == 8 => {
                if f.flags & ACK == 0 { send(io, PING, ACK, 0, data)?; }
            }
            (RESET, 1) if data.len() == 4 => return Err(Error::H2Reset(word(data))),
            (GOAWAY, 0) if data.len() >= 8 => {
                let code = word(&data[4..]);
                // A graceful shutdown may still finish stream 1.
                if word(data) & 0x7fff_ffff == 0 || code != 0 {
                    return Err(Error::H2GoAway(code));
                }
            }
            (HEADERS, 1) => {
                receive_headers(&mut decoder, &f.block(io)?, &mut response, end)?;
                if end { return finish(response); }
            }
            (DATA, 1) if !matches!(response.status, 0 | 204 | 304) => {
                let payload = f.payload()?;
                if payload.len() > MAX_BODY - response.body.len() { return Err(Error::BodyTooLarge); }
                response.body.extend_from_slice(payload);
                if !data.is_empty() {
                    // Padding also consumes flow-control credit.
                    let update = (data.len() as u32).to_be_bytes();
                    send(io, WINDOW, 0, 0, &update)?;
                    if !end { send(io, WINDOW, 0, 1, &update)?; }
                }
                if end { return finish(response); }
            }
            (PRIORITY, 1..) if data.len() == 5 => (),
            (DATA | HEADERS | PRIORITY | RESET | SETTINGS | PUSH_PROMISE | PING | GOAWAY | CONTINUATION, _) => return Err(BAD),
            _ => (), // Unknown extension frame.
        }
        peer.write_data(io, &mut body)?;
    }
}
