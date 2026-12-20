//! Blocking HTTP/2 with one active stream per connection and no server push.
use super::{Http, Trace, SocketAddr, hpack, valid_field, Request, Response, MAX_BODY, MAX_METADATA};
use crate::{Error, Result};
use crate::transport::{verified_tls, TimedStream};
use rustls::{ClientConnection, RootCertStore, StreamOwned};
use std::io::{BufRead, ErrorKind, Read, Write};
use std::time::{Duration, Instant};

// [추정] Retire idle connections on the next use after five minutes.
const IDLE: Duration = Duration::from_secs(300);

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
    // Validate before dialing. The connection supplies the HPACK prefix
    // (:method, :scheme, :authority) after processing peer settings.
    hpack::encode(&mut out, ":path", r.path);
    let mut has_length = false;
    for &(key, ref value) in &r.headers {
        if !regular(key, value) || key == "host" { return Err(BAD); }
        if key == "content-length" {
            if has_length || value != &r.body.len().to_string() { return Err(BAD); }
            has_length = true;
        }
        hpack::encode(&mut out, key, value);
    }
    // Reserve the literal authority and bounded integer prefixes for the
    // table size update, method, scheme, name index and value length.
    if out.len() + r.host.len() + 16 > MAX_METADATA { return Err(Error::BufferTooLarge); }
    Ok(out)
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

    fn block<S: Read + Write>(&self, wire: &mut Wire<S>) -> Result<Vec<u8>> {
        let mut block = self.payload()?.to_vec();
        let mut flags = self.flags;
        while flags & END_HEADERS == 0 {
            let next = wire.read()?;
            if next.kind != CONTINUATION || next.stream != self.stream { return Err(BAD); }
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
    blocked: bool,
    encoder: hpack::Encoder,
}

impl Peer {
    fn settings(&mut self, data: &[u8]) -> Result<()> {
        let (items, remainder) = data.as_chunks::<6>();
        if !remainder.is_empty() { return Err(BAD); }
        for item in items {
            let value = word(&item[2..]);
            match u16::from_be_bytes([item[0], item[1]]) {
                1 => self.encoder.limit(value as usize),
                3 => self.blocked = value == 0,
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
        if data.len() != 4 { return Err(BAD); }
        let delta = i64::from(word(data)) & MAX_WINDOW;
        let window = if stream == 0 { &mut self.connection } else { &mut self.stream };
        *window += delta;
        if delta == 0 || *window > MAX_WINDOW { return Err(BAD); }
        Ok(())
    }

    fn write_data<S: Read + Write>(&mut self, wire: &mut Wire<S>, id: u32, body: &mut &[u8]) -> Result<()> {
        while !body.is_empty() && self.connection > 0 && self.stream > 0 {
            let n = self.frame.min(body.len()).min(self.connection.min(self.stream) as usize);
            let chunk = body.split_off(..n).unwrap();
            wire.send(DATA, if body.is_empty() { END_STREAM } else { 0 }, id, chunk)?;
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

// All frame I/O, including CONTINUATION, the idle probe and GOAWAY.
struct Wire<S: Read + Write> {
    io: StreamOwned<ClientConnection, S>,
    pending: Vec<u8>,
    trace: Option<Box<Http>>,
}

impl<S: Read + Write> Wire<S> {
    fn send(&mut self, kind: u8, flags: u8, stream: u32, data: &[u8]) -> Result<()> {
        let mut header = [0; 9];
        header[..3].copy_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
        header[3] = kind;
        header[4] = flags;
        header[5..].copy_from_slice(&stream.to_be_bytes());
        self.io.write_all(&header)?;
        self.io.write_all(data)?;
        if let Some(t) = &self.trace { t.frame("send", kind, flags, stream, data); }
        Ok(())
    }

    // Preserve partial frames when the idle probe times out mid-record.
    fn read(&mut self) -> Result<Frame> {
        let pending = &mut self.pending;
        let io = &mut self.io;
        loop {
            let needed = if pending.len() < 9 {
                9
            } else {
                let len = (word(pending) >> 8) as usize;
                if len > FRAME { return Err(BAD); }
                if pending.len() == 9 + len { break; }
                9 + len
            };
            let buf = io.fill_buf()?;
            if buf.is_empty() { return Err(Error::Io(ErrorKind::UnexpectedEof)); }
            let n = buf.len().min(needed - pending.len());
            pending.extend_from_slice(&buf[..n]);
            io.consume(n);
        }
        let frame = Frame {
            kind: pending[3],
            flags: pending[4],
            stream: word(&pending[5..]) & 0x7fff_ffff,
            data: pending[9..].to_vec(),
        };
        pending.clear();
        if let Some(t) = &self.trace { t.frame("recv", frame.kind, frame.flags, frame.stream, &frame.data); }
        Ok(frame)
    }

    fn send_headers(&mut self, id: u32, headers: &[u8], empty: bool) -> Result<()> {
        let mut parts = headers.chunks(FRAME).peekable();
        let mut kind = HEADERS;
        while let Some(chunk) = parts.next() {
            let mut flags = if parts.peek().is_none() { END_HEADERS } else { 0 };
            if kind == HEADERS && empty { flags |= END_STREAM; }
            self.send(kind, flags, id, chunk)?;
            kind = CONTINUATION;
        }
        Ok(())
    }
}

pub(super) struct Connection<S: Read + Write> {
    wire: Wire<S>,
    peer: Peer,
    decoder: hpack::Decoder,
    acked: bool,
    next: u32,
    draining: bool,
    broken: bool,
    last_used: Instant,
}

impl<S: Read + Write> Connection<S> {
    pub(super) fn open(stream: S, host: &str, roots: Option<RootCertStore>, trace: Option<(Trace, Option<SocketAddr>)>) -> Result<Self> {
        let mut io = verified_tls(stream, host.into(), roots, vec![b"h2".to_vec()]).map_err(|e| {
            use rustls::{AlertDescription, Error as TlsError};
            let reason = e.get_ref().and_then(|cause| cause.downcast_ref::<TlsError>());
            if matches!(reason, Some(TlsError::AlertReceived(AlertDescription::NoApplicationProtocol)
                | TlsError::NoApplicationProtocol))
            {
                Error::H2Required
            } else {
                Error::from(e)
            }
        })?;
        if io.conn.alpn_protocol() != Some(b"h2") { return Err(Error::H2Required); }
        io.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n")?;
        // [추정] Disable push, retain the RFC defaults for all other settings.
        let trace = trace.map(|(t, peer)| Box::new(Http::new(t, peer, &io.conn)));
        let mut wire = Wire { io, trace, pending: Vec::new() };
        wire.send(SETTINGS, 0, 0, &[0, 2, 0, 0, 0, 0])?;
        wire.io.flush()?;
        let mut conn = Self {
            wire,
            peer: Peer {
                connection: 65535, stream: 65535, initial: 65535, frame: FRAME,
                blocked: false, encoder: hpack::Encoder::new(),
            },
            decoder: hpack::Decoder::new(4096),
            acked: false,
            next: 1,
            draining: false,
            broken: false,
            last_used: Instant::now(),
        };
        let first = conn.wire.read()?;
        if first.kind != GOAWAY && (first.kind != SETTINGS || first.flags & ACK != 0) {
            return Err(BAD);
        }
        conn.control(first, None)?;
        conn.wire.io.flush()?;
        Ok(conn)
    }

    pub(super) fn retired(&self) -> bool {
        self.broken || self.draining || self.next > 0x7fff_ffff
    }

    // With no active stream, late window updates and resets on closed streams
    // are harmless. Peer SETTINGS still change the next stream's initial credit.
    fn control(&mut self, f: Frame, active: Option<u32>) -> Result<()> {
        let data = &f.data;
        let closed = f.stream % 2 == 1 && f.stream < self.next && Some(f.stream) != active;
        match (f.kind, f.stream) {
            (SETTINGS, 0) => {
                if f.flags & ACK != 0 {
                    if self.acked || !data.is_empty() { return Err(BAD); }
                    self.acked = true;
                } else {
                    if active.is_none() { self.peer.stream = self.peer.initial; }
                    self.peer.settings(data)?;
                    self.wire.send(SETTINGS, ACK, 0, &[])?;
                }
            }
            (WINDOW | RESET, _) if closed && data.len() == 4 => (),
            (WINDOW, id) if id == 0 || active == Some(id) => self.peer.update(id, data)?,
            (PING, 0) if data.len() == 8 => {
                if f.flags & ACK == 0 { self.wire.send(PING, ACK, 0, data)?; }
            }
            (RESET, id) if active == Some(id) && data.len() == 4 => {
                return Err(Error::H2Reset(word(data)));
            }
            (GOAWAY, 0) if data.len() >= 8 => {
                self.draining = true;
                let code = word(&data[4..]);
                let last = word(data) & 0x7fff_ffff;
                // Never create another stream after GOAWAY. A graceful peer
                // may still finish an already accepted request.
                if code != 0 || active.is_none_or(|id| id > last) {
                    return Err(Error::H2GoAway(code));
                }
            }
            (PRIORITY, 1..) if data.len() == 5 => (),
            (DATA | HEADERS | PRIORITY | RESET | SETTINGS | PUSH_PROMISE | PING | GOAWAY | WINDOW | CONTINUATION, _) => return Err(BAD),
            _ => (), // Unknown extension frame.
        }
        Ok(())
    }

    pub(super) fn request(&mut self, request: &Request<'_>, headers: &[u8]) -> Result<Response> {
        let result = self.exchange(request, headers);
        self.last_used = Instant::now();
        self.broken = !matches!(result, Ok(_) | Err(Error::H2Reset(_)));
        result
    }

    fn exchange(&mut self, request: &Request<'_>, headers: &[u8]) -> Result<Response> {
        while self.peer.blocked {
            let f = self.wire.read()?;
            self.control(f, None)?;
            self.wire.io.flush()?;
        }
        let id = self.next;
        self.next += 2;
        self.peer.stream = self.peer.initial;
        let mut body = request.body.as_slice();
        let mut block = self.peer.encoder.prefix(request.method, request.host);
        block.extend_from_slice(headers);
        self.wire.send_headers(id, &block, body.is_empty())?;
        if let Some(t) = &self.wire.trace { t.request(request, Some(id), headers); }
        let mut response = Response { status: 0, headers: vec![], body: vec![] };
        loop {
            self.peer.write_data(&mut self.wire, id, &mut body)?;
            self.wire.io.flush()?;
            let f = self.wire.read()?;
            let end = f.flags & END_STREAM != 0;
            match f.kind {
                HEADERS if f.stream == id => {
                    let block = f.block(&mut self.wire)?;
                    receive_headers(&mut self.decoder, &block, &mut response, end)?;
                }
                DATA if f.stream == id && !matches!(response.status, 0 | 204 | 304) => {
                    let payload = f.payload()?;
                    if payload.len() > MAX_BODY - response.body.len() { return Err(Error::BodyTooLarge); }
                    response.body.extend_from_slice(payload);
                    if !f.data.is_empty() {
                        // Restore credit immediately, including padding and
                        // connection credit for the last DATA of every stream.
                        let update = (f.data.len() as u32).to_be_bytes();
                        self.wire.send(WINDOW, 0, 0, &update)?;
                        if !end { self.wire.send(WINDOW, 0, id, &update)?; }
                    }
                }
                _ => {
                    self.control(f, Some(id))?;
                    continue;
                }
            }
            if end {
                if !body.is_empty() {
                    // Early final response while our send window was blocked.
                    self.wire.send(RESET, 0, id, &0u32.to_be_bytes())?;
                }
                self.wire.io.flush()?;
                let response = finish(response)?;
                if let Some(t) = &self.wire.trace { t.response(request, Some(id), &response); }
                return Ok(response);
            }
        }
    }
}

impl<S: TimedStream> Connection<S> {
    pub(super) fn reusable(&mut self, trace: Option<&Trace>) -> bool {
        // An injected client can outlive its session. Never keep writing to
        // the previous session's file after the request scope has changed.
        if !Http::same_sink(self.wire.trace.as_deref(), trace) {
            let io = &self.wire.io;
            self.wire.trace = trace.map(|t| Box::new(Http::new(t.clone(), io.sock.remote_addr(), &io.conn)));
        }
        if self.retired() || self.last_used.elapsed() > IDLE { return false; }
        let result = self.drain();
        let restored = self.wire.io.sock.set_read_timeout(Some(super::TIMEOUT));
        self.broken = result.is_err() || restored.is_err();
        !self.retired()
    }

    fn drain(&mut self) -> Result<()> {
        self.wire.io.sock.set_read_timeout(Some(Duration::from_millis(2)))?;
        loop {
            match self.wire.read() {
                Err(Error::Io(ErrorKind::WouldBlock | ErrorKind::TimedOut)) => return Ok(()),
                frame => self.control(frame?, None)?,
            }
            self.wire.io.flush()?;
        }
    }
}

impl<S: Read + Write> Drop for Connection<S> {
    fn drop(&mut self) {
        if !self.broken {
            // Push is disabled, so we processed no peer-initiated streams.
            let _ = self.wire.send(GOAWAY, 0, 0, &[0; 8]);
        }
        self.wire.io.conn.send_close_notify();
        let _ = self.wire.io.flush();
    }
}
