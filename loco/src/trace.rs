//! Local diagnostics contain private identifiers, messages, signed URLs and upload
//! keys even after masking. Never commit a trace. No environment or network access.

use crate::bson::{Document, Value};
use crate::http::{Request, Response};
use crate::{Packet, Result};
use rustls::ClientConnection;
use serde_json::{json, Value as Json};
use sha1::{Digest, Sha1};
use std::cell::{Cell, RefCell};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub(crate) struct Trace(Arc<Sink>, Option<Arc<(SocketAddr, String)>>);

struct Sink {
    file: Mutex<File>,
    duuid: String,
    start: Instant,
    epoch: f64,
}

fn wall() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[usize::from(b >> 4)] as char);
        out.push(DIGITS[usize::from(b & 15)] as char);
    }
    out
}

// The public synchronous media and renewal callbacks accept only &Request.
// Bind the sink to exactly that request during dispatch, restoring on unwind.
// Independent requests on the same thread must never inherit its trace.
thread_local! {
    // The disabled path checks one pointer. No RefCell or Arc access.
    static TARGET: Cell<*const ()> = const { Cell::new(std::ptr::null()) };
    static ACTIVE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

impl Trace {
    pub(crate) fn open(path: &Path, duuid: &str) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::other("trace must be a private regular file (0600)"));
        }
        Ok(Self(Arc::new(Sink {
            file: Mutex::new(file), duuid: duuid.into(), start: Instant::now(), epoch: wall(),
        }), None))
    }

    pub(crate) fn via(mut self, peer: SocketAddr, authority: String) -> Self {
        self.1 = Some(Arc::new((peer, authority)));
        self
    }

    pub(crate) fn dispatch(
        &self,
        req: &Request<'_>,
        send: impl FnOnce(&Request<'_>) -> Result<Response>,
    ) -> Result<Response> {
        struct Restore(*const (), Option<Trace>);
        impl Drop for Restore {
            fn drop(&mut self) {
                TARGET.set(self.0);
                ACTIVE.set(self.1.take());
            }
        }
        let _guard = Restore(
            TARGET.replace(std::ptr::from_ref(req).cast()),
            ACTIVE.replace(Some(self.clone())),
        );
        send(req)
    }

    #[inline]
    pub(crate) fn current(req: &Request<'_>) -> Option<Self> {
        if TARGET.get() != std::ptr::from_ref(req).cast() { return None; }
        ACTIVE.with_borrow(Clone::clone)
    }

    // Timestamp the observation before conversion or hashing a large upload.
    fn event(&self, event: &str, direction: &str, mut fields: Json) -> Json {
        if let Some(route) = &self.1 {
            fields["remote"] = json!(route.0);
            fields["proxied_to"] = json!(route.1);
        }
        fields["event"] = event.into();
        fields["direction"] = direction.into();
        fields["ts"] = wall().into();
        fields["mono"] = (self.0.epoch + self.0.start.elapsed().as_secs_f64()).into();
        fields
    }

    fn emit(&self, fields: Json) {
        let mut file = self.0.file.lock().unwrap();
        let mut line = serde_json::to_vec(&fields).unwrap();
        line.push(b'\n');
        // A trace failure must never turn a delivered request into a retry.
        if let Err(e) = file.write_all(&line).and_then(|_| file.flush()) {
            crate::local::log(format_args!("trace write failed: {e}"));
        }
    }

    pub(crate) fn pilsner(&self, frame: &crate::winqt::PilsnerFrame) {
        self.emit(self.event("pilsner_frame", "recv", json!({
            "topic": frame.topic, "content_type": frame.content_type, "payload_len": frame.payload.len(),
        })));
    }

    pub(crate) fn pilsner_end(&self, reason: &str) {
        self.emit(self.event("pilsner_end", "recv", json!({ "reason": reason })));
    }

    pub(crate) fn packet(&self, direction: &str, packet: &Packet) {
        let h = &packet.header;
        let mut fields = self.event("loco", direction, json!({
            "packet_id": h.packet_id, "status": h.status, "method": h.method,
            "body_type": h.body_type,
        }));
        // Raw hex must not bypass redaction. Keep the original bytes whenever
        // possible. Fail closed on BSON we cannot inspect.
        let (tree, raw) = match Document::decode(&packet.body) {
            Ok(mut doc) => {
                let mut masked = false;
                let tree = self.document(&mut doc, &mut masked);
                let raw = if masked { hex(&doc.encode()) } else { hex(&packet.body) };
                (tree, Json::String(raw))
            }
            Err(_) if packet.body.is_empty() => (Json::Null, "".into()),
            Err(_) => (Json::Null, Json::Null),
        };
        fields["body"] = tree;
        fields["body_hex"] = raw;
        self.emit(fields);
    }

    fn document(&self, doc: &mut Document, masked: &mut bool) -> Json {
        Json::Array(doc.fields_mut().iter_mut().map(|(name, v)| {
            let (kind, value) = self.value(name, v, masked);
            Json::Array(vec![name.clone().into(), kind.into(), value])
        }).collect())
    }

    fn value(&self, key: &str, v: &mut Value, masked: &mut bool) -> (&'static str, Json) {
        use Value::*;
        match v {
            String(s) => {
                const SECRET: [&str; 6] = [
                    "oauthToken", "refreshToken", "accessToken", "password", "token", "pw",
                ];
                if SECRET.iter().any(|k| key.eq_ignore_ascii_case(k)) {
                    *s = format!("<masked:{}>", s.len());
                    *masked = true;
                } else if s == &self.0.duuid || key.eq_ignore_ascii_case("duuid") {
                    *s = "<duuid>".into();
                    *masked = true;
                }
                ("str", s.clone().into())
            }
            Document(d) => ("doc", self.document(d, masked)),
            Array(a) => ("array", Json::Array(a.iter_mut().map(|item| {
                let (tag, value) = self.value("", item, masked);
                Json::Array(vec![tag.into(), value])
            }).collect())),
            Binary { subtype, data } => ("binary", json!({"subtype": subtype, "hex": hex(data)})),
            Double(x) if !x.is_finite() => ("f64", x.to_string().into()),
            Double(x) => ("f64", (*x).into()),
            Int32(n) => ("i32", (*n).into()),
            Int64(n) => ("i64", (*n).into()),
            DateTime(n) => ("datetime", (*n).into()),
            Timestamp(n) => ("timestamp", (*n).into()),
            Bool(b) => ("bool", (*b).into()),
            ObjectId(b) => ("objectid", hex(b).into()),
            Decimal128(b) => ("decimal128", hex(b).into()),
            Null => ("null", Json::Null),
            Undefined => ("undefined", Json::Null),
        }
    }
}

pub(crate) struct Http {
    trace: Trace,
    id: u64,
    remote: Option<SocketAddr>,
    tls: Option<String>,
    alpn: Option<String>,
}

impl Http {
    pub(crate) fn new(trace: Trace, remote: Option<SocketAddr>, conn: &ClientConnection) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            trace, remote, id: NEXT.fetch_add(1, Ordering::Relaxed),
            tls: conn.protocol_version().map(|v| format!("{v:?}")),
            alpn: conn.alpn_protocol().map(|p| String::from_utf8_lossy(p).into_owned()),
        }
    }

    pub(crate) fn same_sink(current: Option<&Self>, next: Option<&Trace>) -> bool {
        match (current, next) {
            (None, None) => true,
            (Some(c), Some(t)) => Arc::ptr_eq(&c.trace.0, &t.0),
            _ => false,
        }
    }

    fn header(&self, name: &str, value: &str) -> Json {
        let device = &self.trace.0.duuid;
        let value = if name.eq_ignore_ascii_case("authorization") {
            let (access, id) = value.strip_suffix(device).and_then(|v| v.strip_suffix('-'))
                .map(|v| (v, device.as_str())).or_else(|| value.rsplit_once('-')).unwrap_or((value, ""));
            format!("<access:{}>-<duuid:{}>", access.len(), id.len())
        } else if value == device {
            "<duuid>".into()
        } else {
            value.into()
        };
        json!([name, value])
    }

    fn exchange(&self, req: &Request<'_>, stream: Option<u32>, direction: &str) -> Json {
        self.trace.event("http", direction, json!({
            "connection_id": self.id, "stream_id": stream, "host": req.host,
            "remote": self.remote, "tls": self.tls, "alpn": self.alpn,
            "protocol": if stream.is_some() { "h2" } else { "HTTP/1.1" },
            "method": req.method, "path": req.path,
        }))
    }

    pub(crate) fn request(&self, req: &Request<'_>, stream: Option<u32>, wire: &[u8]) {
        let mut fields = self.exchange(req, stream, "send");
        fields["headers"] = if stream.is_some() {
            // Same order as Encoder::prefix and h2::headers.
            [(":method", req.method), (":scheme", "https"), (":authority", req.host), (":path", req.path)]
                .into_iter()
                .chain(req.headers.iter().map(|(k, v)| (*k, v.as_str())))
                .map(|(k, v)| self.header(k, v))
                .collect()
        } else {
            // Include synthesized fields in their actual positions.
            std::str::from_utf8(wire).unwrap().lines().skip(1)
                .filter_map(|line| line.split_once(": "))
                .map(|(k, v)| self.header(k, v))
                .collect()
        };
        let multipart_type = req.headers.iter().find(|(k, v)| {
            k.eq_ignore_ascii_case("content-type")
                && v.trim_start().get(..10).is_some_and(|s| s.eq_ignore_ascii_case("multipart/"))
        });
        fields["body"] = if let Some((_, mime)) = multipart_type {
            multipart(&req.body, mime, &self.trace.0.duuid)
                .unwrap_or_else(|| json!({"multipart": true, "len": req.body.len()}))
        } else {
            self.trace.body(req, &req.body, false)
        };
        self.trace.emit(fields);
    }

    pub(crate) fn response(&self, req: &Request<'_>, stream: Option<u32>, response: &Response) {
        let mut fields = self.exchange(req, stream, "recv");
        fields["status"] = response.status.into();
        fields["headers"] = response.headers.iter().map(|(k, v)| self.header(k, v)).collect();
        fields["body"] = self.trace.body(req, &response.body, true);
        self.trace.emit(fields);
    }

    pub(crate) fn frame(&self, direction: &str, kind: u8, flags: u8, stream: u32, data: &[u8]) {
        let mut fields = self.trace.event("h2_frame", direction, json!({
            "connection_id": self.id, "type": kind, "flags": flags,
            "stream_id": stream, "length": data.len(),
        }));
        if kind == 4 {
            fields["settings"] = data.as_chunks::<6>().0.iter().map(|p| {
                json!([u16::from_be_bytes([p[0], p[1]]), u32::from_be_bytes(p[2..].try_into().unwrap())])
            }).collect();
        }
        self.trace.emit(fields);
    }
}

impl Trace {
    fn body(&self, req: &Request<'_>, bytes: &[u8], response: bool) -> Json {
        const CAP: usize = 64 * 1024;
        let len = bytes.len();
        let path = req.path.split('?').next().unwrap_or_default();
        if matches!(path, "/ping" | "/talk/friends/sync" | "/talk/account/more_settings" | "/win_qt/friends/diff.json") {
            return json!({"len": len, "masked": true});
        }
        let renewal = path == "/win_qt/account/renew_token.json";
        let device = &self.0.duuid;
        // Renewal also carries credentials in the form and JSON response.
        let mut sanitized;
        let bytes = if renewal && !response {
            let prefix = b"grant_type=refresh_token&refresh_token=";
            let Some(secret) = bytes.strip_prefix(prefix) else { return json!({"len": len, "masked": true}); };
            sanitized = prefix.to_vec();
            sanitized.extend_from_slice(format!("<masked:{}>",secret.len()).as_bytes());
            &sanitized
        } else if bytes == device.as_bytes() {
            b"<duuid>".as_slice()
        } else if let Ok(mut value) = serde_json::from_slice::<Json>(bytes) {
            if scrub(&mut value, device, renewal) {
                sanitized = serde_json::to_vec(&value).unwrap();
                &sanitized
            } else { bytes }
        } else if renewal {
            return json!({"len": len, "masked": true});
        } else { bytes };
        let truncated = response && bytes.len() > CAP;
        let prefix = if truncated { &bytes[..CAP] } else { bytes };
        let mut body = json!({"len": len, "truncated": truncated});
        if let Ok(text) = std::str::from_utf8(bytes) {
            body["utf8"] = text[..text.floor_char_boundary(prefix.len())].into();
        } else {
            body["hex"] = hex(prefix).into();
        }
        body
    }
}

fn scrub(v: &mut Json, device: &str, renewal: bool) -> bool {
    let mut changed = false;
    match v {
        Json::String(s) if s == device => {
            *s = "<duuid>".into();
            changed = true;
        }
        Json::Object(map) => for (key, item) in map {
            if renewal && matches!(key.as_str(), "access_token" | "refresh_token" | "oauth_token") {
                *item = format!("<masked:{}>", item.as_str().map_or(0, str::len)).into();
                changed = true;
            } else {
                changed |= scrub(item, device, renewal);
            }
        },
        Json::Array(items) => for item in items { changed |= scrub(item, device, renewal); },
        _ => (),
    }
    changed
}

// Kage sends form fields followed by one final file. Walk the part headers,
// never search arbitrary file data for a header or fall back to a body dump.
fn multipart(body: &[u8], mime: &str, device: &str) -> Option<Json> {
    let boundary = mime.split(';').skip(1).find_map(|p| {
        let (key, value) = p.split_once('=')?;
        key.trim().eq_ignore_ascii_case("boundary").then(|| value.trim().trim_matches('"'))
    })?;
    let delimiter = format!("--{boundary}\r\n");
    let tail = format!("\r\n--{boundary}--");
    let mut rest = body.strip_suffix(b"\r\n").unwrap_or(body).strip_suffix(tail.as_bytes())?;
    let mut head = String::new();
    loop {
        rest = rest.strip_prefix(delimiter.as_bytes())?;
        let end = rest.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let headers = std::str::from_utf8(&rest[..end]).ok()?;
        head.push_str(&delimiter);
        head.push_str(headers);
        rest = &rest[end..];
        if headers.to_ascii_lowercase().contains("filename=") {
            return Some(json!({
                "multipart": true, "head": head, "len": body.len(), "file_len": rest.len(),
                "sha1": format!("{:x}", Sha1::digest(rest)),
            }));
        }
        let pos = rest.windows(2).position(|w| w == b"\r\n")?;
        let value = std::str::from_utf8(&rest[..pos]).ok()?;
        head.push_str(if value == device { "<duuid>" } else { value });
        head.push_str("\r\n");
        rest = &rest[pos + 2..];
    }
}

#[cfg(test)]
mod tests;
