//! Minimal independent TLS peer. No host resolution, even in the TCP version.
use super::{loopback_alpn, Duplex, Peer, TIMEOUT};
use crate::common::{server_alpn, Pipes};
use loco::http::{Client, Request, Response};
use loco::{winqt, Error, Result};
use rustls::{ServerConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::TcpStream;

pub fn local(
    req: &Request<'_>, h2: bool,
    serve: impl FnOnce(StreamOwned<ServerConnection, Box<dyn Duplex>>) + Send + 'static,
) -> Result<Response> {
    let (peer, roots, handle) = loopback_alpn(req.host, h2, serve);
    let result = match peer {
        Peer::Tcp(target) => {
            let socket = TcpStream::connect_timeout(&target.connect_addr, TIMEOUT).unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            socket.set_write_timeout(Some(TIMEOUT)).unwrap();
            req.send_over(socket, roots)
        }
        Peer::Pipes(stream) => req.send_over(stream, roots),
    };
    handle.join().unwrap();
    result
}

pub(super) fn read(stream: &mut impl Read, n: usize) -> Vec<u8> {
    let mut data = vec![0; n];
    stream.read_exact(&mut data).unwrap();
    data
}

pub(super) fn frame(stream: &mut impl Read, kind: u8, flags: u8, id: u8) -> Vec<u8> {
    let head = read(stream, 9);
    assert_eq!(head[3..], [kind, flags, 0, 0, 0, id]);
    assert_eq!(head[0], 0);
    read(stream, usize::from(head[1]) * 256 + usize::from(head[2]))
}

pub(super) fn send(stream: &mut impl Write, kind: u8, flags: u8, id: u8, bytes: &[u8]) {
    let n = bytes.len();
    let mut out = vec![0, (n >> 8) as u8, n as u8, kind, flags, 0, 0, 0, id];
    out.extend_from_slice(bytes);
    stream.write_all(&out).unwrap();
    stream.flush().unwrap();
}

pub(super) fn preface(stream: &mut impl Read) {
    assert_eq!(read(stream, 24), b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
    assert_eq!(frame(stream, 4, 0, 0), [0, 2, 0, 0, 0, 0]);
}

pub(super) fn start(s: &mut (impl Read + Write), settings: &[u8]) {
    preface(s);
    send(s, 4, 0, 0, settings);
    assert!(frame(s, 4, 1, 0).is_empty());
}

pub(super) fn shutdown(s: &mut impl Read) {
    assert_eq!(frame(s, 7, 0, 0), [0; 8]);
    assert_eq!(s.read(&mut [0]).unwrap(), 0); // TLS close_notify
}

#[test]
fn alpn_required_for_both_hosts() {
    for host in ["talkboard.kakao.com", "talk-pilsner.kakao.com"] {
        let req = Request::new("GET", host, "/", vec![]);
        let result = local(&req, false, |mut stream| {
            assert!(matches!(stream.read(&mut [0]), Ok(0) | Err(_)));
            assert_eq!(stream.conn.alpn_protocol(), None);
        });
        assert!(matches!(result, Err(Error::H2Required)));
    }
}

#[test]
fn reaction_headers_in_order_empty_stream_and_continued_response() {
    let reaction = winqt::reaction_remove(7, 42, "abc", "*/*", "token-device");
    let req = reaction.as_http().unwrap();
    let mut expected = b"\x83\x87\x41\x16talk-pilsner.kakao.com\x04".to_vec();
    assert!(req.path.len() < 127);
    expected.push(req.path.len() as u8);
    expected.extend_from_slice(req.path.as_bytes());
    expected.extend_from_slice(b"\x0f\x04\x03*/*\x0f\x08\x0ctoken-device\x00\x0atalk-agent\x0ewin_qt/26.11.0\x00\x0dtalk-language\x02ko");
    let result = local(&req, true, move |mut s| {
        start(&mut s, &[]);
        assert_eq!(s.conn.alpn_protocol(), Some(b"h2".as_slice()));
        assert_eq!(s.conn.server_name(), Some("talk-pilsner.kakao.com"));
        assert_eq!(frame(&mut s, 1, 5, 1), expected);
        send(&mut s, 4, 1, 0, &[]);
        send(&mut s, 6, 0, 0, b"12345678");
        assert_eq!(frame(&mut s, 6, 1, 0), b"12345678");
        // Padded HEADERS with priority, then a split content-length literal.
        send(&mut s, 1, 40, 1, &[1, 0, 0, 0, 0, 0, 0x88, 0x0f, 0]);
        send(&mut s, 9, 4, 1, &[13, 1, b'2']);
        send(&mut s, 0, 8, 1, b"\x01ok\0");
        for id in [0, 1] { assert_eq!(frame(&mut s, 8, 0, id), [0, 0, 0, 4]); }
        send(&mut s, 1, 5, 1, &[]); // empty trailers
    }).unwrap();
    assert_eq!(result.status, 200);
    assert_eq!(result.headers, [("content-length".into(), "2".into())]);
    assert_eq!(result.body, b"ok");
}

#[test]
fn request_continuation_and_independent_flow_windows() {
    let mut req = Request::new("POST", "talkboard.kakao.com", "/", vec![7; 65540]);
    req.headers.push(("x-test", "x".repeat(17000)));
    let response = local(&req, true, |mut s| {
        // Start with a 3-byte stream window and allow 20,000-byte frames.
        start(&mut s, &[0, 4, 0, 0, 0, 3, 0, 5, 0, 0, 0x4e, 0x20]);
        let first = frame(&mut s, 1, 0, 1);
        assert_eq!(first.len(), 16384);
        assert!(first.starts_with(b"\x83\x87\x41\x13talkboard.kakao.com\x84"));
        assert!(frame(&mut s, 9, 4, 1).iter().all(|b| *b == b'x'));
        assert_eq!(frame(&mut s, 0, 0, 1), [7; 3]);
        send(&mut s, 8, 0, 1, &65537u32.to_be_bytes());
        for n in [20000, 20000, 20000, 5532] {
            assert_eq!(frame(&mut s, 0, 0, 1), vec![7; n]);
        }
        send(&mut s, 8, 0, 0, &5u32.to_be_bytes());
        assert_eq!(frame(&mut s, 0, 1, 1), [7; 5]);
        send(&mut s, 7, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]);
        send(&mut s, 1, 5, 1, &[0x89]);
    }).unwrap();
    assert_eq!(response.status, 204);
}

#[test]
fn reset_goaway_and_invalid_frames_stop_without_retry() {
    for (kind, id, payload, expected) in [
        (3, 1, &[0, 0, 0, 8][..], Error::H2Reset(8)),
        (7, 0, &[0, 0, 0, 0, 0, 0, 0, 1], Error::H2GoAway(1)),
        (8, 1, &[0, 0, 0, 0], Error::Malformed("HTTP/2")),
        (4, 0, &[0, 5, 0, 0, 0, 1], Error::Malformed("HTTP/2")),
        (9, 1, &[], Error::Malformed("HTTP/2")),
    ] {
        let req = Request::new("GET", "talkboard.kakao.com", "/", vec![]);
        let result = local(&req, true, move |mut s| {
            start(&mut s, &[]);
            frame(&mut s, 1, 5, 1);
            send(&mut s, kind, 0, id, payload);
        });
        assert_eq!(result.err(), Some(expected));
    }
}

#[test]
fn alpn_alert_is_an_explicit_h2_error() {
    let name = "talkboard.kakao.com";
    let mut roots = rustls::RootCertStore::empty();
    let server = server_alpn(name, &mut roots, vec![b"http/1.1".to_vec()]);
    let (client, peer) = Pipes::pair();
    let handle = std::thread::spawn(move || {
        let mut s = StreamOwned::new(server, peer);
        let error = s.read(&mut [0]).unwrap_err();
        assert!(matches!(error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()),
            Some(rustls::Error::NoApplicationProtocol)));
        // A pipe may write only the first TLS record on handshake failure.
        while s.conn.wants_write() {
            s.conn.write_tls(&mut s.sock).unwrap();
        }
    });
    let req = Request::new("GET", name, "/", vec![]);
    assert_eq!(req.send_over(client, roots).err(), Some(Error::H2Required));
    handle.join().unwrap();
}

#[test]
fn oversized_inbound_frame_rejected_before_payload() {
    let req = Request::new("GET", "talkboard.kakao.com", "/", vec![]);
    let result = local(&req, true, |mut s| {
        start(&mut s, &[]);
        frame(&mut s, 1, 5, 1);
        s.write_all(&[0, 0x40, 1, 1, 4, 0, 0, 0, 1]).unwrap();
        s.flush().unwrap();
    });
    assert_eq!(result.err(), Some(Error::Malformed("HTTP/2")));
}

pub(super) const PILSNER: &str = "talk-pilsner.kakao.com";
const BOARD: &str = "talkboard.kakao.com";
pub(super) type Server = StreamOwned<ServerConnection, Pipes>;

/// Exactly one handshake per supplied name. No DNS or fallback connector.
pub(super) fn fixture<const N: usize>(hosts: [&'static str; N]) -> (Client<Pipes>, [Server; N]) {
    let mut endpoints = Vec::new();
    let servers = hosts.map(|host| {
        let mut roots = rustls::RootCertStore::empty();
        let protocols = if host == "kage.talk.kakao.com" { vec![] } else { vec![b"h2".to_vec()] };
        let tls = server_alpn(host, &mut roots, protocols);
        let (client, server) = Pipes::pair();
        endpoints.push((host, client, roots));
        StreamOwned::new(tls, server)
    });
    let mut endpoints = endpoints.into_iter();
    let client = Client::with_connector(move |host| {
        let (expected, stream, roots) = endpoints.next().expect("unexpected reconnect");
        assert_eq!(host, expected);
        Ok((stream, Some(roots)))
    });
    (client, servers)
}

#[test]
fn independent_origins_reuse_streams_and_both_hpack_tables() {
    let (mut client, [pilsner, board]) = fixture([PILSNER, BOARD]);
    let serve = |mut s: Server, host: &'static str, ids: &'static [u8]| std::thread::spawn(move || {
        start(&mut s, &[]);
        assert_eq!(s.conn.server_name(), Some(host));
        for &id in ids {
            let block = frame(&mut s, 1, 5, id);
            if id == 1 {
                // Insert :authority at dynamic index 62. Insert x: a on the
                // independent response table and queue PING in the same record.
                let mut expected = vec![0x82, 0x87, 0x41, host.len() as u8];
                expected.extend_from_slice(host.as_bytes());
                expected.push(0x84);
                assert_eq!(block, expected);
                let mut batch = Vec::new();
                send(&mut batch, 1, 5, id, b"\x88\x40\x01x\x01a");
                send(&mut batch, 6, 0, 0, b"12345678");
                s.write_all(&batch).unwrap();
                assert_eq!(frame(&mut s, 6, 1, 0), b"12345678");
            } else {
                assert_eq!(block, [0x82, 0x87, 0xbe, 0x84]);
                send(&mut s, 1, 1, id, &[0x88]);
                send(&mut s, 9, 4, id, &[0xbe]);
            }
        }
        shutdown(&mut s);
    });
    let a = serve(pilsner, PILSNER, &[1, 3, 5]);
    let b = serve(board, BOARD, &[1, 3]);
    for host in [PILSNER, BOARD, PILSNER, BOARD, PILSNER] {
        let r = client.send(&Request::new("GET", host, "/", vec![])).unwrap();
        assert_eq!(r.headers, [("x".into(), "a".into())]);
    }
    drop(client);
    a.join().unwrap();
    b.join().unwrap();
}

#[test]
fn idle_goaway_reopens_before_next_post() {
    let (mut client, [mut old, mut new]) = fixture([PILSNER; 2]);
    let handle = std::thread::spawn(move || {
        start(&mut old, &[]);
        frame(&mut old, 1, 5, 1);
        let mut batch = Vec::new();
        send(&mut batch, 1, 5, 1, &[0x89]);
        send(&mut batch, 7, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]);
        old.write_all(&batch).unwrap();
        assert_eq!(old.read(&mut [0]).unwrap(), 0);
        start(&mut new, &[]);
        assert!(frame(&mut new, 1, 4, 1).starts_with(b"\x83\x87\x41"));
        assert_eq!(frame(&mut new, 0, 1, 1), b"post");
        send(&mut new, 1, 5, 1, &[0x88]);
        shutdown(&mut new);
    });
    assert_eq!(client.send(&Request::new("GET", PILSNER, "/", vec![])).unwrap().status, 204);
    assert_eq!(client.send(&Request::new("POST", PILSNER, "/", b"post".to_vec())).unwrap().status, 200);
    drop(client);
    handle.join().unwrap();
}

#[test]
fn reset_preserves_connection_and_idle_settings_resize_encoder() {
    let (mut client, [mut s]) = fixture([BOARD]);
    let handle = std::thread::spawn(move || {
        start(&mut s, &[]);
        frame(&mut s, 1, 5, 1);
        let mut batch = Vec::new();
        send(&mut batch, 3, 0, 1, &8u32.to_be_bytes());
        send(&mut batch, 8, 0, 1, &3u32.to_be_bytes());
        send(&mut batch, 4, 0, 0, &[0, 1, 0, 0, 0, 0]);
        s.write_all(&batch).unwrap();
        frame(&mut s, 4, 1, 0);
        assert_eq!(frame(&mut s, 1, 5, 3), b"\x20\x82\x87\x01\x13talkboard.kakao.com\x84");
        send(&mut s, 1, 5, 3, &[0x88]);
        shutdown(&mut s);
    });
    let req = Request::new("GET", BOARD, "/", vec![]);
    assert_eq!(client.send(&req).err(), Some(Error::H2Reset(8)));
    assert_eq!(client.send(&req).unwrap().status, 200);
    drop(client);
    handle.join().unwrap();
}

#[test]
fn failed_post_is_never_replayed_and_next_call_reconnects() {
    for goaway in [false, true] {
        let (mut client, [mut old, mut new]) = fixture([PILSNER; 2]);
        let handle = std::thread::spawn(move || {
            start(&mut old, &[]);
            frame(&mut old, 1, 5, 1);
            send(&mut old, 1, 5, 1, &[0x88]);
            frame(&mut old, 1, 4, 3);
            assert_eq!(frame(&mut old, 0, 1, 3), b"once");
            if goaway { send(&mut old, 7, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0]); }
            drop(old);
            start(&mut new, &[]);
            frame(&mut new, 1, 5, 1);
            send(&mut new, 1, 5, 1, &[0x89]);
            shutdown(&mut new);
        });
        let get = Request::new("GET", PILSNER, "/", vec![]);
        client.send(&get).unwrap();
        let error = client.send(&Request::new("POST", PILSNER, "/", b"once".to_vec())).err();
        if goaway { assert_eq!(error, Some(Error::H2GoAway(0))); }
        else { assert!(matches!(error, Some(Error::Io(_)))); }
        assert_eq!(client.send(&get).unwrap().status, 204);
        drop(client);
        handle.join().unwrap();
    }
}

#[test]
fn flow_control_carries_connection_credit_and_resets_stream_credit() {
    let (mut client, [mut s]) = fixture([PILSNER]);
    let handle = std::thread::spawn(move || {
        start(&mut s, &[0, 4, 0, 0, 0xff, 0xfe]); // stream credit 65534
        frame(&mut s, 1, 4, 1);
        for _ in 0..3 { assert_eq!(frame(&mut s, 0, 0, 1).len(), 16384); }
        assert_eq!(frame(&mut s, 0, 1, 1).len(), 16382);
        for id in [1, 3] {
            if id == 3 {
                frame(&mut s, 1, 4, 3);
                assert_eq!(frame(&mut s, 0, 0, 3), [2]); // one connection byte remains
                send(&mut s, 8, 0, 0, &2u32.to_be_bytes());
                assert_eq!(frame(&mut s, 0, 1, 3), [2, 2]);
            }
            send(&mut s, 1, 4, id, &[0x88]);
            for flags in [0, 0, 1] {
                send(&mut s, 0, flags, id, &[7; 16384]);
                assert_eq!(frame(&mut s, 8, 0, 0), 16384u32.to_be_bytes());
                if flags == 0 { assert_eq!(frame(&mut s, 8, 0, id), 16384u32.to_be_bytes()); }
            }
        }
        shutdown(&mut s);
    });
    for body in [vec![1; 65534], vec![2; 3]] {
        let response = client.send(&Request::new("POST", PILSNER, "/", body)).unwrap();
        assert_eq!(response.body, vec![7; 49152]);
    }
    drop(client);
    handle.join().unwrap();
}

#[test]
fn idle_timeout_preserves_partial_frame_until_next_read() {
    let (mut client, [mut s]) = fixture([PILSNER]);
    let handle = std::thread::spawn(move || {
        start(&mut s, &[]);
        frame(&mut s, 1, 5, 1);
        let mut batch = Vec::new();
        send(&mut batch, 1, 5, 1, &[0x88]);
        send(&mut batch, 6, 0, 0, b"fragment");
        let tail = batch.split_off(batch.len() - 3);
        s.write_all(&batch).unwrap();
        // Only finish the pending PING after the idle probe has returned.
        frame(&mut s, 1, 5, 3);
        s.write_all(&tail).unwrap();
        assert_eq!(frame(&mut s, 6, 1, 0), b"fragment");
        send(&mut s, 1, 5, 3, &[0x89]);
        shutdown(&mut s);
    });
    let req = Request::new("GET", PILSNER, "/", vec![]);
    assert_eq!(client.send(&req).unwrap().status, 200);
    assert_eq!(client.send(&req).unwrap().status, 204);
    drop(client);
    handle.join().unwrap();
}
