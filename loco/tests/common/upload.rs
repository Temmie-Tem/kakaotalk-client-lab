//! End-to-end media session with local LOCO, Pilsner and Kage TLS peers.
use super::{harness, http};
use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::http::Response;
use loco::profile::WIN_QT;
use loco::session::{Delays, MsgIdCounter, Session, SessionConfig};
use loco::transport::TimedStream;
use loco::{winqt, Error};
use rustls::{ServerConnection, StreamOwned};
use serde_json::json;
use std::cell::Cell;
use std::fs;
use std::io::{Read, Write};
use std::time::Duration;

const FILE: &[u8] = b"kakaolab file upload test\n";
const A: &[u8] = b"GIF89a\x90\x01\x2c\x01";
const B: &[u8] = b"GIF87a\x2c\x01\x90\x01!";
const ITEMS: [&[u8]; 4] = [FILE, A, B, A];

thread_local! {
    static STEP: Cell<usize> = const { Cell::new(0) };
}

fn media_http(mut pilsner: http::Server, uploads: [http::Server; 4]) {
    http::start(&mut pilsner, &[]);
    for (index, mut s) in uploads.into_iter().enumerate() {
        let bytes = ITEMS[index];
        let path = format!("/offset-up/{index}/?signature=Z%2B%2f&finalize=true");
        let (ext, kind, mime) = if index == 0 { ("txt", "file", "text/plain") } else { ("gif", "image", "image/gif") };
        let id = 1 + 2 * index as u8;
        let body = json!({ "chatId": 7, "extension": ext, "mediaType": kind, "size": bytes.len() }).to_string();
        let block = http::frame(&mut pilsner, 1, 4, id);
        assert!(block.starts_with(b"\x83\x87"));
        assert_eq!(http::frame(&mut pilsner, 0, 1, id), body.as_bytes());
        let reply = json!({
            "url": format!("https://kage.talk.kakao.com{path}"),
            "resource": format!("res{index}"), "uploadKey": format!("key{index}"),
            "resourceType": format!("type{index}"), "chunkSize": 4194304, "needReady": false,
        }).to_string();
        http::send(&mut pilsner, 1, 4, id, &[0x88]);
        http::send(&mut pilsner, 0, 1, id, reply.as_bytes());
        http::frame(&mut pilsner, 8, 0, 0);

        let mut raw = Vec::new();
        while !raw.ends_with(b"\r\n\r\n") {
            assert!(raw.len() < 1024);
            raw.push(http::read(&mut s, 1)[0]);
        }
        assert_eq!(s.conn.alpn_protocol(), None);
        let head = std::str::from_utf8(&raw).unwrap();
        let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")).unwrap()
            .parse::<usize>().unwrap();
        let prefix = format!("POST {path} HTTP/1.1\r\nHost: kage.talk.kakao.com\r\nAccept: */*\r\nContent-Length: {length}\r\nContent-Type: multipart/form-data; boundary=");
        let boundary = head.strip_prefix(&prefix).unwrap().strip_suffix("\r\n\r\n").unwrap();
        assert_eq!(boundary.len(), 46);
        assert!(boundary.strip_prefix(&"-".repeat(24)).unwrap().bytes().all(|b| b.is_ascii_alphanumeric()));
        let body = http::read(&mut s, length);
        // Mid-upload, before replying to Kage: no GOAWAY, EOF or close_notify.
        pilsner.sock.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        assert_eq!(pilsner.read(&mut [0]).unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        pilsner.sock.set_read_timeout(Some(super::TIMEOUT)).unwrap();
        http::send(&mut pilsner, 6, 0, 0, b"upload!!");
        let text = String::from_utf8_lossy(&body);
        let filename = text.split_once("filename=\"").unwrap().1.split('"').next().unwrap();
        let stem = filename.strip_suffix(&format!(".{ext}")).unwrap();
        assert_eq!(stem.len(), 12);
        assert!(stem.bytes().all(|b| b.is_ascii_alphanumeric()));
        let mut expected = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"offset\"\r\n\r\n0\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file_1\"; filename=\"{filename}\"\r\n\
             Content-Type: {mime}\r\n\r\n"
        ).into_bytes();
        expected.extend_from_slice(bytes);
        expected.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        assert_eq!(body, expected);
        let reply = json!({ "info": [ { "filename": filename, "content_type": kind, "length": bytes.len() }], "msg": "ok"}).to_string();
        write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}", reply.len()).unwrap();
        s.flush().unwrap();
        assert_eq!(s.read(&mut [0]).unwrap(), 0);
        assert_eq!(http::frame(&mut pilsner, 6, 1, 0), b"upload!!");
    }
    // The same Pilsner connection is still usable after WRITEMEDIA and NOTIREAD.
    let reaction = http::frame(&mut pilsner, 1, 5, 9);
    assert!(reaction.starts_with(b"\x83\x87\xbe"));
    http::send(&mut pilsner, 1, 5, 9, &[0x88]);
    http::shutdown(&mut pilsner);
}

#[derive(Clone)]
struct Media;

fn assert_row(value: &Value, index: usize) {
    let Value::Document(row) = value else { panic!("missing media document") };
    assert_eq!(row.get("hfac"), Some(&Value::String(format!("key{index}"))));
    assert_eq!(row.get("resource"), Some(&Value::String(format!("res{index}"))));
    assert_eq!(row.get("resourceType"), Some(&Value::String(format!("type{index}"))));
    if index == 0 {
        assert_eq!(row.get("name"), Some(&Value::String("filetest.txt".into())));
    } else {
        assert_eq!(row.get("width"), Some(&Value::Int32(if index == 2 { 300 } else { 400 })));
    }
}

impl Scenario for Media {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        exchange(&mut s, 3, "CHATONROOM", winqt::chatonroom(7, 0));
        exchange(&mut s, 4, "NOTIREAD", winqt::notiread(7, 0));
        for (n, kind) in [18, 2, 27].into_iter().enumerate() {
            let id = 5 + n as u32 * 4;
            let method = if kind == 27 { "MSHIP" } else { "SHIP" };
            exchange(&mut s, id, "ACTION", winqt::action(7, 1));
            let ship = request(&mut s, id + 1, method);
            assert_eq!(ship.get("t"), Some(&Value::Int32(kind)));
            if kind == 18 {
                assert_eq!(ship, winqt::ship(7, &winqt::MediaInfo {
                    sha1: "4792991c5502b351d5d4bc5575ed0967579af88f", extension: "txt", size: 26,
                }));
            } else if kind == 27 {
                assert_eq!(ship.get("sl"), Some(&Value::Array(vec![Value::Int32(11), Value::Int32(10)])));
            }
            s.write_all(&frame(id + 1, method, status(0).push("rd", Value::Bool(true)))).unwrap();
            let write = request(&mut s, id + 2, "WRITEMEDIA");
            let msg_id = 41 + n as i32;
            let log_id = 91 + n as i64;
            assert_eq!(write.get("msgId"), Some(&Value::Int32(msg_id)));
            assert_eq!(write.get("type"), Some(&Value::Int32(kind)));
            match kind {
                18 => assert_row(write.get("file").unwrap(), 0),
                2 => assert_row(write.get("photo").unwrap(), 1),
                _ => {
                    let Some(Value::Array(rows)) = write.get("photos") else { panic!() };
                    assert_eq!(rows.len(), 2);
                    assert_row(&rows[0], 2);
                    assert_row(&rows[1], 3);
                }
            }
            let log = Document::new().push("type", Value::Int32(kind))
                .push("msgId", Value::Int64(msg_id.into())).push("sendAt", Value::Int32(1000));
            let reply = status(0).push("chatId", Value::Int64(7)).push("logId", Value::Int64(log_id))
                .push("chatLog", Value::Document(log));
            s.write_all(&frame(id + 2, "WRITEMEDIA", reply)).unwrap();
            exchange(&mut s, id + 3, "NOTIREAD", winqt::notiread(7, log_id));
        }
    }

    fn check<S: TimedStream>(self, client: &mut Session<S>, _: Document) {
        let dir = std::env::temp_dir().join(format!("loco-media-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let (file, a, b) = (dir.join("filetest.txt"), dir.join("a.gif"), dir.join("b.GIF"));
        fs::write(&file, FILE).unwrap();
        fs::write(&a, A).unwrap();
        fs::write(&b, B).unwrap();
        assert!(client.send_photos(7, &[&a, &file]).is_err());
        assert_eq!(client.send_file(7, &file).unwrap().log_id, 91);
        assert_eq!(client.send_photos(7, &[&a]).unwrap().log_id, 92);
        assert_eq!(client.send_photos(7, &[&b, &a]).unwrap().log_id, 93);
        assert_eq!(client.send_file(7, &file), Err(Error::RateLimited));
        assert_eq!(client.sync_state().msg_id_counter.unwrap().peek(), 44);
        assert_eq!(client.sync_state().read_position(7), 93);
        assert_eq!(client.sync_state().recent_logs.get(7, 93).unwrap().kind, 27);
        let reaction = winqt::reaction_remove(7, 93, "abc", "*/*", "dummy-device");
        assert_eq!(client.send_http(&reaction.as_http().unwrap()).unwrap().status, 200);
        for path in [file, a, b] { fs::remove_file(path).unwrap(); }
        fs::remove_dir(dir).unwrap();
    }
}

#[test]
fn serial_session_keeps_pilsner_open_through_kage_and_reuses_it_for_reaction() {
    let mut cfg = SessionConfig::new(WIN_QT, 42, "device".into(), "dummy".into());
    cfg.post_login = false;
    cfg.delays = Delays::ZERO;
    cfg.write_limits.min_interval = Duration::ZERO;
    cfg.write_limits.per_minute = 3;
    const KAGE: &str = "kage.talk.kakao.com";
    let (mut http, [pilsner, a, b, c, d]) = http::fixture([http::PILSNER, KAGE, KAGE, KAGE, KAGE]);
    let handle = std::thread::spawn(move || media_http(pilsner, [a, b, c, d]));
    cfg.media_transport = Box::new(move |req| {
        if req.host == http::PILSNER && !req.body.is_empty() {
            assert_eq!(req.path, "/messaging/files/v1/prepare");
            assert_eq!(req.headers[2], ("authorization", "dummy-device".into()));
        }
        http.send(req)
    });
    cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(41).unwrap());
    run_session(cfg, Media);
    handle.join().unwrap();
}

#[derive(Clone)]
struct Unobserved;

impl Scenario for Unobserved {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        exchange(&mut s, 3, "CHATONROOM", winqt::chatonroom(7, 0));
        exchange(&mut s, 4, "NOTIREAD", winqt::notiread(7, 0));
        for (id, rd) in [(5, false), (7, true)] {
            exchange(&mut s, id, "ACTION", winqt::action(7, 1));
            request(&mut s, id + 1, "SHIP");
            let reply = status(0).push("rd", Value::Bool(rd));
            s.write_all(&frame(id + 1, "SHIP", reply)).unwrap();
        }
        exchange(&mut s, 9, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, client: &mut Session<S>, _: Document) {
        let path = std::env::temp_dir().join(format!("loco-unobserved-{}.txt", std::process::id()));
        fs::File::create_new(&path).unwrap().write_all(FILE).unwrap();
        for reason in ["rd=false", "needReady"] {
            assert_eq!(client.send_file(7, &path), Err(Error::UploadNotObserved(reason)));
            assert_eq!(client.sync_state().msg_id_counter.unwrap().peek(), 41);
        }
        fs::remove_file(path).unwrap();
        assert_eq!(STEP.get(), 1);
        client.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn unobserved_paths_stop_before_upload_or_counter_consumption() {
    STEP.set(0);
    let mut cfg = SessionConfig::new(WIN_QT, 42, "device".into(), "dummy".into());
    cfg.post_login = false;
    cfg.delays = Delays::ZERO;
    cfg.media_transport = Box::new(|req| {
        assert_eq!(req.host, "talk-pilsner.kakao.com");
        STEP.set(STEP.get() + 1);
        let response = json!({
            "url": "https://kage.talk.kakao.com/offset-up/x", "resource": "r", "uploadKey": "k",
            "resourceType": "vk", "chunkSize": 4194304, "needReady": true,
        });
        Ok(Response { status: 200, headers: vec![], body: response.to_string().into_bytes() })
    });
    cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(41).unwrap());
    run_session(cfg, Unobserved);
}
