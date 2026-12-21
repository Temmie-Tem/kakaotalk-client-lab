//! Only synthetic credentials, pipes and locally generated TLS certificates.
use super::{frame, request, status};
use crate::common::{server, Pipes};
use crate::harness::ticket;
use loco::bson::Value;
use loco::http::{Request, Response};
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig};
use loco::transport::{LocoConn, TlsTarget};
use loco::winqt::token;
use loco::Error;
use rustls::{RootCertStore, StreamOwned};
use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::thread;

const OLD: &str = r#"{"user_id":42,"duuid":"device","oauth_token":"old","refresh_token":"first","extra":{"keep":1}}"#;
const NEW: &[u8] = br#"{"status":0,"access_token":"new","refresh_token":"second","token_type":"bearer"}"#;

struct Fixture(PathBuf);

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("loco-renew-{}-{tag}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("dummy.json");
        fs::write(&path, OLD).unwrap();
        Self(path)
    }

    fn config(&self) -> SessionConfig {
        let mut cfg = SessionConfig::from_file(WIN_QT, &self.0).unwrap();
        cfg.post_login = false;
        if let Some(handle) = &mut cfg.renewal {
            handle.transport = |req| {
                assert!(req.serialize().unwrap() == token::request(&WIN_QT, "old", "device", "first").serialize().unwrap());
                Ok(response(200, NEW))
            };
        }
        cfg
    }

    fn check_saved(&self) {
        let data: serde_json::Value = serde_json::from_slice(&fs::read(&self.0).unwrap()).unwrap();
        assert!(data["oauth_token"] == "new" && data["refresh_token"] == "second");
        assert_eq!(data["extra"]["keep"], 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&self.0).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_file(&self.0).unwrap();
        fs::remove_dir(self.0.parent().unwrap()).unwrap();
    }
}

fn response(status: u16, body: &[u8]) -> Response {
    Response { status, headers: vec![], body: body.into() }
}

#[test]
fn form_and_headers_are_byte_exact() {
    let req = token::request(&WIN_QT, "old", "device", "a+b/= &한");
    let expected = concat!(
        "POST /win_qt/account/renew_token.json HTTP/1.1\r\n",
        "Host: katalk.kakao.com\r\nAccept: */*\r\n",
        "Content-Type: application/x-www-form-urlencoded\r\n",
        "A: win_qt/26.11.0/ko\r\nUser-Agent: KT/26.11.0 Wd/10.0.26300 ko\r\n",
        "Authorization: old-device\r\nAccept-Language: ko\r\nContent-Length: 63\r\n\r\n",
        "grant_type=refresh_token&refresh_token=a%2Bb%2F%3D+%26%ED%95%9C"
    );
    assert!(req.serialize().unwrap() == expected.as_bytes());
}

#[test]
fn response_status_before_fields_and_no_partial_rotation() {
    assert!(matches!(token::parse(br#"{"status":-123}"#), Err(Error::Status(-123))));
    let pair = token::parse(NEW).unwrap();
    assert!(pair.access_token == "new" && pair.refresh_token == "second" && pair.token_type == "bearer");
    for invalid in ["{}", r#"{"status":0}"#,
        r#"{"status":0,"access_token":"x","refresh_token":"","token_type":"bearer"}"#,
        r#"{"status":0,"access_token":"x\r\n","refresh_token":"y","token_type":"bearer"}"#] {
        assert!(token::parse(invalid.as_bytes()).is_err());
    }
    let f = Fixture::new("errors");
    let mut cfg = f.config();
    cfg.renewal.as_mut().unwrap().transport = |_| Ok(response(401, NEW));
    assert_eq!(cfg.renew_token(), Err(Error::HttpStatus(401)));
    cfg.renewal.as_mut().unwrap().transport = |_| Ok(response(200, br#"{"status":-4}"#));
    assert_eq!(cfg.renew_token(), Err(Error::Status(-4)));
    assert!(cfg.oauth_token == "old" && fs::read_to_string(&f.0).unwrap() == OLD);
}

#[test]
fn old_session_atomic_rotation_and_stale_identity() {
    let f = Fixture::new("file");
    let original = fs::File::open(&f.0).unwrap();
    let mut cfg = f.config();
    assert!(cfg.renew_token().unwrap());
    assert!(cfg.oauth_token == "new");
    f.check_saved();
    assert!(std::io::read_to_string(original).unwrap() == OLD);
    cfg.renewal.as_mut().unwrap().transport = |req: &Request<'_>| {
        assert!(req.serialize().unwrap() == token::request(&WIN_QT, "new", "device", "second").serialize().unwrap());
        Ok(response(200, NEW))
    };
    assert!(!cfg.renew_token().unwrap());
    fs::write(&f.0, OLD.replace("42", "43")).unwrap();
    assert!(cfg.renew_token().is_err());
    fs::write(&f.0, r#"{"user_id":42,"duuid":"device","oauth_token":"old"}"#).unwrap();
    let mut legacy = f.config();
    assert!(legacy.renewal.is_none());
    assert!(legacy.renew_token().is_err());
}

// Each retry starts a fresh CHECKIN. Creating the peers lazily also makes
// any unexpected retry fail immediately instead of timing out.
#[derive(Clone, Copy, PartialEq)]
enum Case { Normal, BlockSave, MemberError, NoRefresh }

fn login_case(tag: &str, codes: &[i32], case: Case) {
    let f = Fixture::new(tag);
    let mut cfg = f.config();
    let tmp = f.0.with_file_name("dummy.json.renew.tmp");
    if case == Case::BlockSave {
        fs::write(&tmp, "occupied").unwrap();
        cfg.renewal.as_mut().unwrap().transport = |_| panic!("no writable replacement");
    }
    if case == Case::NoRefresh {
        cfg.renewal = None;
    }
    if case == Case::MemberError {
        cfg.renewal.as_mut().unwrap().transport = |_| panic!("unrelated status triggered renewal");
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], 9001));
    cfg.checkin_target = Some(TlsTarget { connect_addr: addr, server_name: "ticket-loco.kakao.com".into() });
    let mut peers = Vec::new();
    let mut calls = 0;
    let result = Session::login_with(cfg, |target, _| {
        let attempt = calls / 2;
        let checkin = calls % 2 == 0;
        let code = codes[attempt];
        if attempt == 1 { f.check_saved(); }
        calls += 1;
        let (client, peer) = Pipes::pair();
        let mut roots = RootCertStore::empty();
        let tls = server(&target.server_name, &mut roots);
        peers.push(thread::spawn(move || {
            let mut stream = StreamOwned::new(tls, peer);
            if checkin {
                ticket(stream, addr, 42);
                return;
            }
            let login = request(&mut stream, 2, "LOGINLIST");
            let expected = if attempt == 0 { "old" } else { "new" };
            assert!(login.get("oauthToken") == Some(&Value::String(expected.into())));
            if case == Case::MemberError {
                let log = status(0)
                    .push("type", Value::Int32(0))
                    .push("logId", Value::Int64(23))
                    .push("message", Value::String(serde_json::json!({
                        "feedType":23,"eventType":1,
                        "eventUser":{"userId":1,"nickName":"peer"},
                        "bot":{"userId":2,"nickName":"bot"}
                    }).to_string()));
                let feed = status(0).push("chatId", Value::Int64(1))
                    .push("chatLog", Value::Document(log));
                stream.write_all(&frame(90, "FEED", feed)).unwrap();
                request(&mut stream, 3, "MEMBER");
                stream.write_all(&frame(3, "MEMBER", status(code))).unwrap();
                stream.flush().unwrap();
                return;
            }
            stream.write_all(&frame(2, "LOGINLIST", status(code))).unwrap();
            if code == 0 {
                request(&mut stream, 3, "PING");
                stream.write_all(&frame(3, "PING", status(0))).unwrap();
            }
            stream.flush().unwrap();
        }));
        LocoConn::from_stream(client, target.server_name, roots)
    });
    assert_eq!(calls, 2 * codes.len());
    if case == Case::BlockSave {
        assert!(matches!(result, Err(Error::Io(std::io::ErrorKind::AlreadyExists))));
        assert!(fs::read_to_string(&f.0).unwrap() == OLD);
        fs::remove_file(tmp).unwrap();
    } else if codes.last() == Some(&0) {
        let (mut session, _) = result.unwrap();
        if codes.len() == 1 {
            assert!(session.renew_token().unwrap());
            f.check_saved();
        }
        session.send_request("PING", loco::winqt::ping()).unwrap();
    } else {
        assert_eq!(result.err(), Some(Error::Status(*codes.last().unwrap())));
    }
    for peer in peers { peer.join().unwrap(); }
}

#[test]
fn login_expiry_retries_once_only_after_persistence() {
    login_case("retry", &[-950, 0], Case::Normal);
    login_case("stop", &[-950, -950], Case::Normal);
    login_case("other", &[-401], Case::Normal);
    login_case("legacy", &[-950], Case::NoRefresh);
    login_case("blocked", &[-950], Case::BlockSave);
}

#[test]
fn explicit_renewal_keeps_original_loco_connection() {
    login_case("explicit", &[0], Case::Normal);
}

#[test]
fn interleaved_member_error_does_not_renew() {
    login_case("member", &[-950], Case::MemberError);
}

#[test]
fn http_tick_renews_once_and_replays_only_the_unauthorized_request() {
    let f = Fixture::new("tick");
    let mut cfg = f.config();
    cfg.http_tick = true;
    super::http_tick::run(cfg, 4, |step, req| {
        let auth = if step < 2 { "old-device" } else { "new-device" };
        assert!(req.headers.contains(&("authorization", auth.into())));
        match step {
            0 => (200, r#"{"since":1}"#),
            1 | 2 => {
                assert_eq!(req.path, "/talk/friends/sync?since=0");
                if step == 1 { (401, "{}") } else { (200, r#"{"syncTime":1}"#) }
            }
            _ => { assert_eq!(req.path, "/ping"); (429, "{}") }
        }
    });
    f.check_saved();
}
