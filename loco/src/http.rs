//! Session-scoped HTTP/2 and single-exchange HTTP/1.1 over verified TLS.
//! Request and response deliberately have no Debug implementation.

mod h2;
mod hpack;

use crate::transport::{tcp, verified_tls, Route, TimedStream, TransportConfig};
use crate::{Error, Result, Trace};
use crate::trace::Http;
use rustls::RootCertStore;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAX_BODY: usize = 1024 * 1024;
const MAX_METADATA: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const INVALID: Error = Error::Malformed("HTTP");

pub struct Request<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    /// HTTP/1.1 adds Host and Content-Length if omitted. For HTTP/2, supply
    /// lowercase regular fields only. Their order is preserved.
    pub headers: Vec<(&'a str, String)>,
    pub body: Vec<u8>,
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

fn valid_field(name: &str, value: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && value.bytes().all(|b| b == b'\t' || !b.is_ascii_control())
}

const H2_HOSTS: [&str; 2] = ["talk-pilsner.kakao.com", "talkboard.kakao.com"];

pub(crate) fn requires_h2(host: &str) -> bool {
    H2_HOSTS.iter().any(|h| host.eq_ignore_ascii_case(h))
}

type Connector<S> = Box<dyn FnMut(&str) -> Result<(S, Option<RootCertStore>)> + Send>;

pub(crate) trait StreamHandler: Send {
    fn data(&mut self, bytes: &[u8]) -> Result<()>;
    fn end(&mut self, error: Option<Error>);
}

/// One lazy HTTP/2 connection per supported origin. Dropping the
/// client closes both. HTTP/1.1 connections are never cached.
pub struct Client<S: TimedStream = TcpStream> {
    connect: Connector<S>,
    proxy: Option<SocketAddr>,
    connections: [Option<h2::Connection<S>>; H2_HOSTS.len()],
}

impl Default for Client {
    fn default() -> Self { Self::with_transport(TransportConfig::default()) }
}

impl Client {
    pub fn with_transport(config: TransportConfig) -> Self {
        Self::with_dialer(config, tcp)
    }
}

impl<S: TimedStream> Client<S> {
    /// Inject the raw TCP dialer, retaining CONNECT, TLS and connection reuse.
    pub fn with_dialer(
        config: TransportConfig,
        mut dial: impl FnMut(SocketAddr) -> std::io::Result<S> + Send + 'static,
    ) -> Self {
        let proxy = config.http_proxy();
        let mut client = Self::with_connector(move |host| {
            let route = Route::new(host, 443, proxy)?;
            Ok((route.open(&mut dial)?, config.roots()))
        });
        client.proxy = proxy;
        client
    }

    /// Supply connected streams and optional replacement roots for local fixtures.
    /// HTTP/2 sets the read deadline. The connector must bound writes.
    pub fn with_connector(
        connect: impl FnMut(&str) -> Result<(S, Option<RootCertStore>)> + Send + 'static,
    ) -> Self {
        Self { connect: Box::new(connect), proxy: None, connections: [None, None] }
    }

    pub fn send(&mut self, request: &Request<'_>) -> Result<Response> {
        self.dispatch(request, None)
    }

    pub(crate) fn stream(&mut self, request: &Request<'_>, handler: Box<dyn StreamHandler>) -> Result<Response> {
        if request.method != "GET" || !request.body.is_empty() || !requires_h2(request.host) {
            return Err(INVALID);
        }
        self.dispatch(request, Some(handler))
    }

    // A healthy startup connection must survive a long pre-action wait.
    // EOF, GOAWAY and other retirement conditions still take precedence.
    pub(crate) fn retain_connection(&mut self, host: &str) {
        if let Some(index) = H2_HOSTS.iter().position(|h| host.eq_ignore_ascii_case(h)) {
            if let Some(conn) = &mut self.connections[index] { conn.keep_alive = true; }
        }
    }

    pub(crate) fn poll(&mut self) {
        for conn in self.connections.iter_mut().flatten() {
            conn.poll();
        }
    }

    fn dispatch(&mut self, request: &Request<'_>, handler: Option<Box<dyn StreamHandler>>) -> Result<Response> {
        let headers = request.wire_headers()?;
        let trace = Trace::current(request).map(|t| match self.proxy {
            Some(addr) => t.via(addr, format!("{}:443", request.host)),
            None => t,
        });
        let Some(index) = H2_HOSTS.iter().position(|h| request.host.eq_ignore_ascii_case(h)) else {
            let (stream, roots) = (self.connect)(request.host)?;
            let trace = trace.map(|t| (t, stream.remote_addr()));
            return request.exchange(stream, roots, &headers, trace);
        };
        let slot = &mut self.connections[index];
        // Only replace an old connection *before* handing it a request.
        if slot.as_mut().is_some_and(|conn| !conn.reusable(trace.as_ref())) {
            *slot = None;
        }
        if slot.is_none() {
            let (stream, roots) = (self.connect)(request.host)?;
            stream.set_read_timeout(Some(TIMEOUT))?;
            let trace = trace.map(|t| (t, stream.remote_addr()));
            *slot = Some(h2::Connection::open(stream, request.host, roots, trace)?);
        }
        let conn = slot.as_mut().unwrap();
        let result = conn.request(request, &headers, handler);
        if conn.retired() { *slot = None; }
        result
    }
}

impl<'a> Request<'a> {
    /// HTTP/1.1 defaults to explicit connection close. HTTP/2 has no such field.
    pub fn new(method: &'a str, host: &'a str, path: &'a str, body: Vec<u8>) -> Self {
        Self {
            method,
            host,
            path,
            body,
            headers: if requires_h2(host) { vec![] } else { vec![("Connection", "close".into())] },
        }
    }

    fn validate(&self) -> Result<()> {
        if !matches!(self.method, "GET" | "POST")
            || !self.path.starts_with('/')
            || !self.path.bytes().all(|b| b.is_ascii_graphic())
            || self.host.is_empty()
            || !self.host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        {
            return Err(INVALID);
        }
        // SHIP sizes are i32. The server's chunkSize gates actual uploads.
        // Keep the independent 1 MiB response budget, even for Kage.
        let limit = if self.host == "kage.talk.kakao.com" {
            i32::MAX as usize + MAX_METADATA
        } else {
            MAX_BODY
        };
        if self.body.len() > limit {
            return Err(Error::BodyTooLarge);
        }
        Ok(())
    }

    /// HTTP/1.1 only. HTTP/2 framing depends on peer settings.
    pub fn serialize(&self) -> Result<Vec<u8>> {
        if requires_h2(self.host) { return Err(Error::H2Required); }
        let mut out = self.wire_headers()?;
        out.extend_from_slice(&self.body);
        Ok(out)
    }

    fn wire_headers(&self) -> Result<Vec<u8>> {
        self.validate()?;
        if requires_h2(self.host) { return h2::headers(self); }
        let mut out = format!("{} {} HTTP/1.1\r\n", self.method, self.path).into_bytes();
        let length = self.body.len().to_string();
        let mut has_length = false;
        let mut has_host = false;
        if !self.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Host")) {
            write!(out, "Host: {}\r\n", self.host)?;
        }
        for (name, value) in &self.headers {
            if !valid_field(name, value) || name.eq_ignore_ascii_case("Transfer-Encoding") {
                return Err(INVALID);
            }
            if name.eq_ignore_ascii_case("Host") {
                if has_host || value != self.host { return Err(INVALID); }
                has_host = true;
            }
            if name.eq_ignore_ascii_case("Content-Length") {
                if has_length || value != &length { return Err(INVALID); }
                has_length = true;
            }
            if name.eq_ignore_ascii_case("Connection") && !value.eq_ignore_ascii_case("close") {
                return Err(INVALID);
            }
            write!(out, "{name}: {value}\r\n")?;
        }
        if !has_length && (self.method == "POST" || !self.body.is_empty()) {
            write!(out, "Content-Length: {length}\r\n")?;
        }
        out.extend_from_slice(b"\r\n");
        if out.len() > MAX_METADATA { return Err(Error::BufferTooLarge); }
        Ok(out)
    }

    /// Standalone exchange. Use Client or Session::send_http for reuse.
    pub fn send(&self) -> Result<Response> {
        Client::default().send(self)
    }

    /// An already connected, timeout-configured stream, e.g. a local TLS fixture.
    pub fn send_over(&self, stream: impl Read + Write, roots: RootCertStore) -> Result<Response> {
        self.exchange(stream, Some(roots), &self.wire_headers()?, Trace::current(self).map(|t| (t, None)))
    }

    fn exchange(
        &self,
        stream: impl Read + Write,
        roots: Option<RootCertStore>,
        bytes: &[u8],
        trace: Option<(Trace, Option<SocketAddr>)>,
    ) -> Result<Response> {
        if requires_h2(self.host) {
            return h2::Connection::open(stream, self.host, roots, trace)?.request(self, bytes, None);
        }
        let mut tls = verified_tls(stream, self.host.into(), roots, vec![b"http/1.1".to_vec()])?;
        let trace = trace.map(|(t, peer)| Http::new(t, peer, &tls.conn));
        tls.write_all(bytes)?;
        tls.write_all(&self.body)?;
        tls.flush()?;
        if let Some(t) = &trace { t.request(self, None, bytes); }
        let result = parse(&mut tls);
        if let (Some(t), Ok(resp)) = (&trace, &result) { t.response(self, None, resp); }
        tls.conn.send_close_notify();
        let _ = tls.flush();
        result
    }
}

// The same budget covers status, headers, chunk framing and trailers.
fn line(reader: &mut impl BufRead, remaining: &mut usize) -> Result<String> {
    let mut buf = Vec::new();
    let n = reader.take(*remaining as u64).read_until(b'\n', &mut buf)?;
    *remaining -= n;
    if !buf.ends_with(b"\r\n") {
        return Err(if *remaining == 0 { Error::BufferTooLarge } else { INVALID });
    }
    buf.truncate(n - 2);
    String::from_utf8(buf).map_err(|_| INVALID)
}

pub(crate) fn fields(reader: &mut impl BufRead, budget: &mut usize) -> Result<Vec<(String, String)>> {
    let mut headers = Vec::new();
    loop {
        let row = line(reader, budget)?;
        if row.is_empty() { return Ok(headers); }
        let (key, value) = row.split_once(':').ok_or(INVALID)?;
        if !valid_field(key, value) { return Err(INVALID); }
        headers.push((key.into(), value.trim().into()));
    }
}

fn append(reader: &mut impl Read, body: &mut Vec<u8>, size: usize) -> Result<()> {
    if size > MAX_BODY - body.len() { return Err(Error::BodyTooLarge); }
    let offset = body.len();
    body.resize(offset + size, 0);
    reader.read_exact(&mut body[offset..])?;
    Ok(())
}

pub(crate) fn status_line(reader: &mut impl BufRead, budget: &mut usize) -> Result<u16> {
    let row = line(reader, budget)?;
    if row.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
        return Err(INVALID);
    }
    let mut parts = row.splitn(3, ' ');
    if !matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0")) { return Err(INVALID); }
    let code = parts.next().filter(|s| s.len() == 3).ok_or(INVALID)?;
    let status: u16 = code.parse().map_err(|_| INVALID)?;
    if !(100..600).contains(&status) { return Err(INVALID); }
    Ok(status)
}

fn parse(stream: impl Read) -> Result<Response> {
    let mut reader = BufReader::new(stream);
    let mut budget = MAX_METADATA;
    let (status, headers) = loop {
        let status = status_line(&mut reader, &mut budget)?;
        if status == 101 { return Err(INVALID); }
        let headers = fields(&mut reader, &mut budget)?;
        if status >= 200 { break (status, headers); }
    };
    let mut length = None;
    let mut chunked = false;
    for (key, value) in &headers {
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() || !value.bytes().all(|b| b.is_ascii_digit()) { return Err(INVALID); }
            length = Some(value.parse::<usize>().map_err(|_| INVALID)?);
        } else if key.eq_ignore_ascii_case("Transfer-Encoding") {
            if chunked || !value.eq_ignore_ascii_case("chunked") { return Err(INVALID); }
            chunked = true;
        }
    }
    if chunked && length.is_some() { return Err(INVALID); }
    let mut body = Vec::new();
    if !matches!(status, 204 | 304) {
        if let Some(size) = length {
            append(&mut reader, &mut body, size)?;
        } else if chunked {
            loop {
                let row = line(&mut reader, &mut budget)?;
                let hex = row.split(';').next().ok_or(INVALID)?;
                if !hex.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(INVALID); }
                let size = usize::from_str_radix(hex, 16).map_err(|_| INVALID)?;
                if size == 0 {
                    fields(&mut reader, &mut budget)?;
                    break;
                }
                append(&mut reader, &mut body, size)?;
                if !line(&mut reader, &mut budget)?.is_empty() { return Err(INVALID); }
            }
        } else {
            reader.take(MAX_BODY as u64 + 1).read_to_end(&mut body)?;
            if body.len() > MAX_BODY { return Err(Error::BodyTooLarge); }
        }
    }
    Ok(Response { status, headers, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_headers_and_framing() {
        let mut r = Request::new("GET", "local.test", "/?q=x", vec![0, 1]);
        r.headers = vec![
            ("x-One", "a".into()),
            ("hOsT", "local.test".into()),
            ("content-length", "2".into()),
            ("Connection", "close".into()),
        ];
        assert_eq!(r.serialize().unwrap(), b"GET /?q=x HTTP/1.1\r\nx-One: a\r\nhOsT: local.test\r\ncontent-length: 2\r\nConnection: close\r\n\r\n\0\x01");
        r.headers.clear();
        assert_eq!(r.serialize().unwrap(), b"GET /?q=x HTTP/1.1\r\nHost: local.test\r\nContent-Length: 2\r\n\r\n\0\x01");
        for pair in [("X", "a\r\nb"), ("Content-Length", "1"), ("Host", "other"), ("Transfer-Encoding", "chunked")] {
            r.headers = vec![(pair.0, pair.1.into())];
            assert!(r.serialize().is_err());
        }
    }

    #[test]
    fn response_framing() {
        let r = parse(&b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 401 Nope\r\nX: a\r\ncontent-length: 2\r\n\r\n\xff!"[..]).unwrap();
        assert_eq!(r.status, 401);
        assert_eq!(r.headers[0], ("X".into(), "a".into()));
        assert_eq!(r.body, [255, 33]);
        let r = parse(&b"HTTP/1.1 200 OK\r\ntransfer-encoding: Chunked\r\n\r\n1;x=y\r\na\r\n2\r\nbc\r\n0\r\nX: end\r\n\r\n"[..]).unwrap();
        assert_eq!(r.body, b"abc");
        assert_eq!(parse(&b"HTTP/1.0 200 OK\r\n\r\nxyz"[..]).unwrap().body, b"xyz");
    }

    #[test]
    fn malformed_truncated_and_oversized() {
        for rest in [
            "Content-Length: 3\r\n\r\nx",
            "Content-Length: 1048577\r\n\r\n",
            "Content-Length: 0\r\nContent-Length: 0\r\n\r\n",
            "Transfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n",
            "Transfer-Encoding: chunked\r\n\r\n1\r\naX\r\n0\r\n\r\n",
            "Transfer-Encoding: chunked\r\n\r\n100001\r\n",
            "Transfer-Encoding: chunked\r\n\r\n0\r\n",
            "Bad header\r\n\r\n",
        ] {
            assert!(parse(format!("HTTP/1.1 200 OK\r\n{rest}").as_bytes()).is_err());
        }
        assert!(parse(&b"HTTP/1.1 bad\r\n\r\n"[..]).is_err());
        assert!(matches!(parse(&vec![b'x'; MAX_METADATA][..]), Err(Error::BufferTooLarge)));
    }
}
