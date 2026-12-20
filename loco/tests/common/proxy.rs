//! The raw dialers below supply only pipes. No Internet or host lookup required.
use super::{harness, http, Pipes};
use loco::bson::Value;
use loco::http::{Client, Request};
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig};
use loco::transport::{default_root_store, TransportConfig};
use loco::Error;
use rcgen::{BasicConstraints, Certificate, CertificateParams, IsCa, KeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::fs;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread;

const PROXY: &str = "127.0.0.1:8080";
const KAGE: &str = "kage.talk.kakao.com";

fn check_proxy(addr: SocketAddr) {
    assert_eq!(addr.to_string(), PROXY);
}

fn dialer<const N: usize>(streams: [Pipes; N])
    -> impl Fn(SocketAddr) -> std::io::Result<Pipes> + Clone
{
    let streams = Arc::new(Mutex::new(streams.into_iter()));
    move |addr| {
        check_proxy(addr);
        Ok(streams.lock().unwrap().next().expect("unexpected tunnel"))
    }
}

fn expect_connect(s: &mut Pipes, dest: &str) {
    let expected = format!("CONNECT {dest} HTTP/1.1\r\nHost: {dest}\r\n\r\n");
    assert_eq!(http::read(s, expected.len()), expected.as_bytes());
}

fn tunnel(mut s: Pipes, dest: &str, tls: ServerConnection) -> http::Server {
    expect_connect(&mut s, dest);
    s.write_all(b"HTTP/1.1 200 Connection established\r\nX: local\r\n\r\n").unwrap();
    StreamOwned::new(tls, s)
}

struct Ca(Certificate, KeyPair);

impl Ca {
    fn new() -> Self {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate().unwrap();
        Self(params.self_signed(&key).unwrap(), key)
    }

    fn config(&self, tag: &str, loco: bool) -> TransportConfig {
        let path = std::env::temp_dir().join(format!("loco-{tag}-{}.pem", std::process::id()));
        let bundle = Ca::new().0.pem() + &self.0.pem();
        fs::File::create_new(&path).unwrap().write_all(bundle.as_bytes()).unwrap();
        let config = TransportConfig::new(Some(PROXY), loco, Some(&path)).unwrap();
        fs::remove_file(path).unwrap();
        config
    }

    fn server(&self, host: &str) -> ServerConnection {
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec![host.into()]).unwrap()
            .signed_by(&key, &self.0, &self.1).unwrap();
        let der = PrivatePkcs8KeyDer::from(key.serialize_der());
        #[expect(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let version = if host == KAGE { &rustls::version::TLS12 } else { &rustls::version::TLS13 };
        let mut config = ServerConfig::builder_with_provider(provider.into())
            .with_protocol_versions(&[version]).unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], der.into()).unwrap();
        if matches!(host, http::PILSNER | "talkboard.kakao.com") {
            config.alpn_protocols.push(b"h2".to_vec());
        }
        ServerConnection::new(config.into()).unwrap()
    }
}

#[test]
fn proxy_is_strictly_loopback_and_requires_a_port() {
    for s in [PROXY, "localhost:80", "[::1]:3128", "::1:443"] {
        TransportConfig::new(Some(s), false, None).unwrap();
    }
    for s in ["", "localhost", "localhost:0", "localhost:+80", "localhost:65536",
        "127.0.0.2:8080", "0.0.0.0:80", "[::]:80", "proxy.test:443", "localhost.:80",
        "http://127.0.0.1:80", "localhost:80/", "user@localhost:80", "localhost:80\r\n"] {
        assert_eq!(TransportConfig::new(Some(s), false, None).err(), Some(Error::InvalidProxy));
    }
    assert_eq!(TransportConfig::new(None, true, None).err(), Some(Error::InvalidProxy));
}

#[test]
fn connect_status_and_headers_fail_before_tls() {
    for (response, error) in [
        ("HTTP/1.1 407 Auth required\r\n\r\n".into(), Error::ProxyStatus(407)),
        ("HTTP/1.1 204 Nope\r\n\r\n".into(), Error::ProxyStatus(204)),
        ("HTTP/1.1 2000 OK\r\n\r\n".into(), Error::Malformed("HTTP")),
        ("HTTP/1.1 200 OK\r\n".into(), Error::Malformed("HTTP")),
        (format!("HTTP/1.1 200 OK\r\nX: {}\r\n\r\n", "x".repeat(16384)), Error::BufferTooLarge),
    ] {
        let (client, mut server) = Pipes::pair();
        let handle = thread::spawn(move || {
            expect_connect(&mut server, "unresolved.invalid:443");
            server.write_all(response.as_bytes()).unwrap();
        });
        let config = TransportConfig::new(Some(PROXY), false, None).unwrap();
        let mut http = Client::with_dialer(config, dialer([client]));
        let req = Request::new("GET", "unresolved.invalid", "/", vec![]);
        assert_eq!(http.send(&req).err(), Some(error));
        handle.join().unwrap();
    }
}

#[test]
fn kage_tls12_through_connect_preserves_sni_and_rejects_wrong_name_or_unknown_ca() {
    let ca = Ca::new();
    let config = ca.config("kage-proxy", false);
    for (host, trusted, good) in [(KAGE, true, true), ("wrong.invalid", true, false), (KAGE, false, false)] {
        let (client, server) = Pipes::pair();
        let tls = ca.server(host);
        let req = Request::new("GET", KAGE, "/test", vec![]);
        let expected = req.serialize().unwrap();
        let handle = thread::spawn(move || {
            let mut s = tunnel(server, "kage.talk.kakao.com:443", tls);
            if good {
                assert_eq!(http::read(&mut s, expected.len()), expected);
                assert_eq!(s.conn.server_name(), Some(KAGE));
                assert_eq!(s.conn.alpn_protocol(), None);
                assert_eq!(s.conn.protocol_version(), Some(rustls::ProtocolVersion::TLSv1_2));
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
                s.flush().unwrap();
            } else {
                assert!(matches!(s.read(&mut [0]), Ok(0) | Err(_)));
            }
        });
        let config = if trusted { config.clone() } else { TransportConfig::new(Some(PROXY), false, None).unwrap() };
        let mut http = Client::with_dialer(config, dialer([client]));
        let result = http.send(&req);
        if good {
            assert_eq!(result.unwrap().body, b"ok");
        } else {
            assert_eq!(result.err(), Some(Error::Io(std::io::ErrorKind::InvalidData)));
        }
        handle.join().unwrap();
    }
}

#[test]
fn both_loco_legs_and_persistent_h2_have_independent_tunnel_traces() {
    let ca = Ca::new();
    let config = ca.config("session-proxy", true);
    let mut cfg = SessionConfig::new(WIN_QT, 42, "device".into(), "test".into());
    cfg.post_login = false;
    let path = std::env::temp_dir().join(format!("loco-proxy-{}.trace.jsonl", std::process::id()));
    cfg.enable_trace(&path).unwrap();
    let (a, ticket) = Pipes::pair();
    let (b, chat) = Pipes::pair();
    let (c, pilsner) = Pipes::pair();
    let handle = thread::spawn(move || {
        let mut t = tunnel(ticket, "ticket-loco.kakao.com:995", ca.server("ticket-loco.kakao.com"));
        harness::request(&mut t, 1, "CHECKIN");
        assert_eq!(t.conn.server_name(), Some("ticket-loco.kakao.com"));
        let endpoint = harness::status(0)
            .push("host", Value::String("chat.invalid".into()))
            .push("port", Value::Int32(9001));
        t.write_all(&harness::frame(1, "CHECKIN", endpoint)).unwrap();
        t.flush().unwrap();
        drop(t);
        let mut s = tunnel(chat, "chat.invalid:9001", ca.server("kakao.com"));
        harness::request(&mut s, 2, "LOGINLIST");
        assert_eq!(s.conn.server_name(), Some("kakao.com"));
        assert_eq!(s.conn.alpn_protocol(), None);
        let welcome = harness::status(0).push("chatDatas", Value::Array(vec![]));
        s.write_all(&harness::frame(2, "LOGINLIST", welcome)).unwrap();
        s.flush().unwrap();
        let mut h = tunnel(pilsner, "talk-pilsner.kakao.com:443", ca.server(http::PILSNER));
        http::start(&mut h, &[]);
        assert_eq!(h.conn.server_name(), Some(http::PILSNER));
        assert_eq!(h.conn.alpn_protocol(), Some(b"h2".as_slice()));
        for id in [1, 3] {
            http::frame(&mut h, 1, 5, id);
            http::send(&mut h, 1, 5, id, &[0x88]);
        }
        http::shutdown(&mut h);
    });
    cfg.set_transport_with_http_dialer(config, dialer([c]));
    assert_eq!(cfg.root_store.as_ref().unwrap().len(), default_root_store().len() + 2);
    let (mut session, _) = Session::login_with_dialer(cfg, dialer([a, b])).unwrap();
    for _ in 0..2 {
        assert_eq!(session.send_http(&Request::new("GET", http::PILSNER, "/", vec![])).unwrap().status, 200);
    }
    drop(session);
    handle.join().unwrap();
    let trace = fs::read_to_string(&path).unwrap();
    fs::remove_file(path).unwrap();
    let mut ids = Vec::new();
    for line in trace.lines() {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(event["remote"], PROXY);
        let dest = match event["method"].as_str() {
            Some("CHECKIN") => "ticket-loco.kakao.com:995",
            Some("LOGINLIST") => "chat.invalid:9001",
            _ => "talk-pilsner.kakao.com:443",
        };
        assert_eq!(event["proxied_to"], dest);
        if event["event"] == "http" {
            ids.push(event["connection_id"].as_u64().unwrap());
        }
    }
    assert_eq!(ids.len(), 4);
    assert!(ids.iter().all(|id| *id == ids[0]));
}

#[test]
fn unset_is_direct_and_http_proxy_alone_keeps_loco_direct() {
    let direct: SocketAddr = "127.0.0.1:9090".parse().unwrap();
    for proxy in [None, Some(PROXY)] {
        let config = TransportConfig::new(proxy, false, None).unwrap();
        let mut cfg = SessionConfig::new(WIN_QT, 42, "device".into(), "test".into());
        cfg.set_transport(config.clone());
        assert!(cfg.root_store.is_none());
        cfg.checkin_target = Some(loco::transport::TlsTarget {
            connect_addr: direct,
            server_name: "ticket.invalid".into(),
        });
        let (client, mut server) = Pipes::pair();
        let mut one = Some(client);
        let handle = thread::spawn(move || {
            assert_eq!(http::read(&mut server, 1), [22]); // TLS handshake, no CONNECT
        });
        assert!(Session::login_with_dialer(cfg, |addr| {
            assert_eq!(addr, direct);
            Ok(one.take().unwrap())
        }).is_err());
        handle.join().unwrap();
        if proxy.is_none() {
            let (client, mut server) = Pipes::pair();
            let mut one = Some(client);
            let handle = thread::spawn(move || assert_eq!(http::read(&mut server, 1), [22]));
            let mut http = Client::with_dialer(config, move |addr| {
                assert_eq!(addr.to_string(), "127.0.0.1:443");
                Ok(one.take().unwrap())
            });
            assert!(http.send(&Request::new("GET", "127.0.0.1", "/", vec![])).is_err());
            handle.join().unwrap();
        }
    }
}

#[test]
fn empty_or_malformed_ca_bundle_is_an_error() {
    let path = std::env::temp_dir().join(format!("loco-bad-ca-{}.pem", std::process::id()));
    for invalid in ["", "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n"] {
        fs::File::create_new(&path).unwrap().write_all(invalid.as_bytes()).unwrap();
        let result = TransportConfig::new(None, false, Some(&path));
        fs::remove_file(&path).unwrap();
        assert_eq!(result.err(), Some(Error::InvalidCa));
    }
}

#[test]
fn file_renewal_and_talkboard_use_the_configured_http_proxy() {
    let ca = Ca::new();
    let config = ca.config("renewal-proxy", false);
    let dir = std::env::temp_dir().join(format!("loco-proxy-renew-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("dummy.json");
    let data = r#"{"user_id":42,"duuid":"device","oauth_token":"old","refresh_token":"first"}"#;
    fs::write(&path, data).unwrap();
    let mut cfg = SessionConfig::from_file(WIN_QT, &path).unwrap();
    let (a, renewal) = Pipes::pair();
    let (b, board) = Pipes::pair();
    cfg.set_transport_with_http_dialer(config, dialer([a, b]));
    let handle = thread::spawn(move || {
        let mut r = tunnel(renewal, "katalk.kakao.com:443", ca.server("katalk.kakao.com"));
        let request = loco::winqt::token::request(&WIN_QT, "old", "device", "first");
        let expected = request.serialize().unwrap();
        assert_eq!(http::read(&mut r, expected.len()), expected);
        assert_eq!(r.conn.server_name(), Some("katalk.kakao.com"));
        assert_eq!(r.conn.alpn_protocol(), None);
        let body = r#"{"status":0,"access_token":"new","refresh_token":"second","token_type":"bearer"}"#;
        write!(r, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        r.flush().unwrap();

        let mut h = tunnel(board, "talkboard.kakao.com:443", ca.server("talkboard.kakao.com"));
        http::start(&mut h, &[]);
        assert_eq!(h.conn.server_name(), Some("talkboard.kakao.com"));
        assert_eq!(h.conn.alpn_protocol(), Some(b"h2".as_slice()));
        http::frame(&mut h, 1, 5, 1);
        http::send(&mut h, 1, 5, 1, &[0x88]);
        http::shutdown(&mut h);
    });
    assert!(cfg.renew_token().unwrap());
    assert_eq!(cfg.oauth_token, "new");
    let req = Request::new("GET", "talkboard.kakao.com", "/", vec![]);
    assert_eq!((cfg.media_transport)(&req).unwrap().status, 200);
    drop(cfg);
    handle.join().unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
