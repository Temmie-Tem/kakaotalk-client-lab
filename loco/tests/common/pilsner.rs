//! A single Pilsner TLS peer alongside the two LOCO fixture connections.
use super::{harness, http};
use harness::{request, run_session, status, Scenario};
use http::{frame, send, Server, PILSNER};
use loco::bson::{Document, Value};
use loco::http::Request;
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{Push, ZertStatus};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;
use std::io::{Read, Write};
use std::time::Duration;

const VECTOR: &str = include_str!("../../vectors/winqt_pilsner_session.json");
const PREPARE: &str = "/messaging/files/v1/prepare";
const FIRST: &[u8] = b"\0\0\0\x0b\x0a\x01a\x12\x01c\x1a\x01X\x20\x2a";
const SECOND: &[u8] = b"\0\0\0\x0b\x0a\x01b\x12\x01c\x1a\x01Y\x20\x2a";

#[derive(Clone, Copy)]
struct Case {
    zert: bool,
    listen: bool,
}

impl Scenario for Case {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        let welcome = status(0).push("chatDatas", Value::Array(vec![]));
        s.write_all(&harness::frame(2, "LOGINLIST", welcome)).unwrap();
        s.flush().unwrap();
        harness::exchange(&mut s, 3, "PING", loco::winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        assert_eq!(session.zert_status(), self.zert.then_some(&ZertStatus {
            certificate_status: "NONE".into(), interval: 1800, status: 0,
        }));
        if self.listen {
            if self.zert {
                // A partial HTTP/2 frame must survive this short read.
                assert!(session.poll_pilsner().is_none());
                let r = session.send_http(&Request::new("POST", PILSNER, PREPARE, b"post".to_vec())).unwrap();
                assert_eq!(r.headers, [("x".into(), "a".into())]);
                assert_eq!(r.body, b"part1part2");
            }
            for (topic, payload) in [("a", "X"), ("b", "Y")] {
                let Some(Push::Pilsner(event)) = session.next_event(Duration::from_secs(3)).unwrap()
                    else { panic!("missing {topic}") };
                assert_eq!(event.topic, topic);
                assert_eq!(event.payload_utf8(), Some(payload));
                assert_eq!(event.user_id, 42);
            }
            // Poll once the queue is empty to release any deferred credit.
            assert!(session.poll_pilsner().is_none());
            // A reset or normal end must leave the next request usable.
            for _ in 0..2 {
                assert_eq!(session.send_http(&Request::new("GET", PILSNER, "/", vec![])).unwrap().status, 204);
                assert!(session.poll_pilsner().is_none());
            }
        }
        session.send_request("PING", loco::winqt::ping()).unwrap();
    }
}

fn config() -> SessionConfig {
    let mut cfg = SessionConfig::new(WIN_QT, 42, "device".into(), "token".into());
    cfg.post_login = false;
    cfg
}

#[test]
fn default_login_does_not_call_http() {
    let mut cfg = config();
    assert!(!cfg.pilsner_zert && !cfg.pilsner_listen);
    cfg.media_transport = Box::new(|_| panic!("unexpected HTTP"));
    run_session(cfg, Case { zert: false, listen: false });
}

fn expect_get(s: &mut Server, id: u8, path: &str) {
    let mut block = if id == 1 {
        b"\x82\x87\x41\x16talk-pilsner.kakao.com".to_vec()
    } else {
        b"\x82\x87\xbe".to_vec()
    };
    block.extend([4, path.len() as u8]);
    block.extend_from_slice(path.as_bytes());
    block.extend_from_slice(b"\x0f\x04\x03*/*");
    if path == "/listen" { block.extend_from_slice(b"\x00\x14talk-last-subscribed\x010"); }
    block.extend_from_slice(b"\x0f\x08\x0ctoken-device\x00\x0atalk-agent\x0ewin_qt/26.11.0\x00\x0dtalk-language\x02ko");
    assert_eq!(frame(s, 1, 5, id), block);
}

fn credit(s: &mut Server, id: u8, size: usize) {
    assert_eq!(frame(s, 8, 0, 0), (size as u32).to_be_bytes());
    if id != 0 { assert_eq!(frame(s, 8, 0, id), (size as u32).to_be_bytes()); }
}

fn zert(s: &mut Server) {
    let v: Json = serde_json::from_str(VECTOR).unwrap();
    expect_get(s, 1, v["zert_status"]["request"]["path"].as_str().unwrap());
    let body = v["zert_status"]["response"]["body"].as_str().unwrap().as_bytes();
    send(s, 1, 4, 1, &[0x88]);
    send(s, 0, 1, 1, body);
    credit(s, 0, body.len());
}

fn run(case: Case, serve: impl FnOnce(&mut Server) + Send + 'static) -> Vec<Json> {
    let mut cfg = config();
    cfg.pilsner_zert = case.zert;
    cfg.pilsner_listen = case.listen;
    let path = std::env::temp_dir().join(format!("loco-pilsner-{}-{}-{}", std::process::id(), case.zert, case.listen));
    cfg.enable_trace(&path).unwrap();
    let (client, [mut s]) = http::fixture([PILSNER]);
    cfg.set_media_client(client);
    let peer = std::thread::spawn(move || {
        http::start(&mut s, &[0, 4, 0, 0, 0, 2]);
        serve(&mut s);
        http::shutdown(&mut s);
    });
    run_session(cfg, case);
    peer.join().unwrap();
    let trace = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(!trace.contains("token-device"));
    trace.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn zert_only_once_without_listen() {
    run(Case { zert: true, listen: false }, zert);
}

#[test]
fn same_connection_interleaves_prepare_and_listen_then_resets_only_listen() {
    let rows = run(Case { zert: true, listen: true }, |s| {
        zert(s);
        expect_get(s, 3, "/listen");
        // Fill a 1 MiB record with unknown field 5 (length 1048557).
        // Completing it needs repeated credit on both receive windows.
        let mut large = (1048576u32 - 4).to_be_bytes().to_vec();
        large.extend_from_slice(&FIRST[4..]);
        large.extend_from_slice(b"\x2a\xed\xff\x3f");
        large.resize(1048576, 0);
        let mut batch = vec![];
        // Insert x:a in the shared response HPACK table, then start DATA.
        send(&mut batch, 1, 4, 3, b"\x88\x40\x01x\x01a");
        send(&mut batch, 0, 0, 3, &large[..2]);
        s.write_all(&batch[..batch.len()-1]).unwrap();
        s.flush().unwrap();

        let post = frame(s, 1, 4, 5);
        assert!(post.starts_with(b"\x83\x87\xbe") && post.ends_with(PREPARE.as_bytes()));
        assert_eq!(frame(s, 0, 0, 5), b"po");
        s.write_all(&batch[batch.len()-1..]).unwrap();
        s.flush().unwrap();
        credit(s, 3, 2);
        // Updating GET credit must not unblock the POST.
        send(s, 8, 0, 3, &2u32.to_be_bytes());
        send(s, 0, 8, 3, &[&[1], &large[2..7], &[0]].concat());
        credit(s, 3, 7);
        send(s, 8, 0, 5, &2u32.to_be_bytes());
        assert_eq!(frame(s, 0, 1, 5), b"st");
        send(s, 1, 4, 5, b"\x88\xbe");
        send(s, 0, 0, 5, b"part1");
        credit(s, 5, 5);
        let events = [&large[7..], SECOND].concat();
        for (i, part) in events.chunks(16384).enumerate() {
            send(s, 0, 0, 3, part);
            // Backpressure above 1 MiB applies only to /listen.
            credit(s, if i < 63 { 3 } else { 0 }, part.len());
        }
        send(s, 0, 1, 5, b"part2");
        credit(s, 0, 5);
        assert_eq!(frame(s, 8, 0, 3), 16392u32.to_be_bytes());
        frame(s, 1, 5, 7);
        send(s, 3, 0, 3, &8u32.to_be_bytes());
        send(s, 1, 5, 7, &[0x89]);
        frame(s, 1, 5, 9);
        send(s, 1, 5, 9, &[0x89]);
    });
    let requests: Vec<_> = rows.iter().filter(|r| r["event"] == "http" && r["direction"] == "send").collect();
    assert_eq!(requests.len(), 5);
    assert!(requests.iter().all(|r| r["connection_id"] == requests[0]["connection_id"]));
    assert_eq!(requests[1]["path"], "/listen");
    assert_eq!(requests[2]["stream_id"], 5);
    let events: Vec<_> = rows.iter().filter(|r| r["event"] == "pilsner_frame").collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["topic"], "a");
    assert_eq!(events[1]["topic"], "b");
    assert!(events.iter().all(|r| r["payload_len"] == 1 && r["content_type"] == "c" && r.get("payload").is_none()));
    assert_eq!(rows.iter().filter(|r| r["event"] == "pilsner_end").count(), 1);
}

#[test]
fn listen_only_idle_events_and_end_in_split_trailers() {
    let rows = run(Case { zert: false, listen: true }, |s| {
        expect_get(s, 1, "/listen");
        send(s, 1, 4, 1, &[0x88]);
        send(s, 0, 0, 1, &FIRST[..3]);
        credit(s, 1, 3);
        std::thread::sleep(Duration::from_millis(30));
        send(s, 0, 0, 1, &[&FIRST[3..], SECOND].concat());
        credit(s, 1, FIRST.len() - 3 + SECOND.len());
        send(s, 1, 1, 1, &[]);
        frame(s, 1, 5, 3);
        send(s, 9, 4, 1, &[]);
        send(s, 1, 5, 3, &[0x89]);
        frame(s, 1, 5, 5);
        send(s, 1, 5, 5, &[0x89]);
    });
    assert!(rows.iter().any(|r| r["event"] == "pilsner_end" && r["reason"] == "END_STREAM"));
}
