mod common;
#[path = "common/session.rs"]
mod harness;

use std::io::{Read, Write};
use std::sync::LazyLock;

use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{MsgIdCounter, Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, Attachment, MediaInfo, MsgPush, MyReaction, Push, Reaction, UploadedPhoto};
use loco::{reply_status, Packet, Producer};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_media_send.json")).unwrap()
});

const CHAT: i64 = 1_111_111_111_111_111;
const PHOTO: i64 = 3_999_974_209_723_584_513;
const FILE: i64 = 3_999_974_463_982_292_993;
const OTHER: i64 = 3_999_973_246_668_005_377;
const NOTICE: i64 = 3_999_975_037_686_947_604;
const HFAC: &str = "1:XXXXXXXX";
const RESOURCE: &str = "XXXXXX/XXXXXXXXXXX/XXXXXXXXXXXXXXXXXXXXXX/XXXXXXXXXXXX.XXX";

fn wire(i: usize) -> Vec<u8> {
    let hex = FIXTURE["vectors"][i]["hex"].as_str().unwrap();
    (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

fn packet(i: usize) -> Packet {
    let mut producer = Producer::default();
    let mut packets = Vec::new();
    producer.feed(&wire(i), |_| (), |p| packets.push(p)).unwrap();
    assert_eq!(producer.buffered(), 0);
    assert_eq!(packets.len(), 1);
    packets.pop().unwrap()
}

fn photos(counter: MsgIdCounter) -> Document {
    winqt::writemedia_photos(CHAT, &[
        UploadedPhoto { width: 400, height: 300, hfac: HFAC, resource: RESOURCE },
        UploadedPhoto { width: 300, height: 400, hfac: HFAC, resource: RESOURCE },
    ], counter)
}

fn file(counter: MsgIdCounter) -> Document {
    winqt::writemedia_file(CHAT, "filetest.txt", HFAC, RESOURCE, counter)
}

#[test]
fn replay_all_frames_and_rebuild_every_client_request() {
    let rows = FIXTURE["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 18);
    let mut counter = MsgIdCounter::new(813427151).unwrap();
    let mut sent = 0;
    for (i, row) in rows.iter().enumerate() {
        let p = packet(i);
        assert_eq!(row["packet_id"], p.header.packet_id);
        assert_eq!(row["method"], p.header.method);
        let doc = Document::decode(&p.body).unwrap();
        assert_eq!(doc.encode(), p.body);
        if row["dir"] == "C>S" {
            sent += 1;
            let body = match (p.header.method.as_str(), p.header.packet_id) {
                ("MSHIP", 92) => winqt::mship(CHAT, &[
                    MediaInfo { sha1: "c5d5e440f92200093d5423517e170fce44255194", extension: "png", size: 123089 },
                    MediaInfo { sha1: "1c9eb195a44cb9e2d6e7006da56b74a597cd17b0", extension: "png", size: 137798 },
                ]),
                ("SHIP", 99) => winqt::ship(CHAT, &MediaInfo {
                    sha1: "4792991c5502b351d5d4bc5575ed0967579af88f", extension: "txt", size: 26,
                }),
                ("WRITEMEDIA", 93) => photos(counter),
                ("WRITEMEDIA", 100) => file(counter),
                ("NOTIREAD", 94) => winqt::notiread(CHAT, PHOTO),
                ("NOTIREAD", 101) => winqt::notiread(CHAT, FILE),
                _ => panic!("unexpected request"),
            };
            let rebuilt = Packet::request(p.header.packet_id, &p.header.method, body.encode());
            assert_eq!(rebuilt.encode(0).unwrap(), wire(i));
            if p.header.method == "WRITEMEDIA" { counter.take(); }
        } else {
            assert_eq!(row["dir"], "S>C");
            assert_eq!(p.encode(0).unwrap(), wire(i));
            if p.header.method == "FEED" {
                assert!(doc.get("status").is_none());
            } else {
                assert_eq!(reply_status(&p), Ok(0));
            }
            if p.header.method == "WRITEMEDIA" {
                let log = MsgPush::parse(&doc).unwrap().chat_log;
                assert_eq!(log.msg_id, i64::from(counter.peek() - 1));
                match log.parsed_attachment().unwrap() {
                    Attachment::MultiPhoto(g) => {
                        assert_eq!(log.log_id, PHOTO);
                        assert_eq!(g.photos.len(), 2);
                        assert!(!g.truncated);
                        assert_eq!(g.photos[0].caption, None);
                        assert_eq!(g.photos[1].resource.size, Some(137798));
                    }
                    Attachment::File { checksum, .. } => {
                        assert_eq!(log.log_id, FILE);
                        assert_eq!(checksum, None);
                        assert_eq!(log.parsed_attachment().unwrap().summary(), "[파일] filetest.txt (26 B)");
                    }
                    _ => panic!(),
                }
            }
        }
    }
    assert_eq!((sent, counter.peek()), (6, 813427153));
}

#[test]
fn reaction_queries_match_http_notes() {
    let item = "1200509_029";
    let now = 1797771310;
    for (key, request) in [
        ("reaction_add", winqt::reaction_add(CHAT, OTHER, item, now, "*/*", "placeholder")),
        ("reaction_remove", winqt::reaction_remove(CHAT, OTHER, item, "*/*", "placeholder")),
    ] {
        let note = FIXTURE["http"][key].as_str().unwrap();
        let expected = note.strip_prefix("POST ").unwrap().split(" ;").next().unwrap()
            .replace("...", "https://talk-pilsner.kakao.com")
            .replace("<unix seconds now>", &now.to_string());
        assert_eq!(request.url, expected.replace("<c>", &CHAT.to_string())
            .replace("<l>", &OTHER.to_string()).replace("<itemId>", item));
        assert_eq!(request.method, "POST");
        assert!(request.body.is_empty());
        assert_eq!(request.headers, [
            ("accept", "*/*".into()), ("authorization", "placeholder".into()),
            ("talk-agent", "win_qt/26.11.0".into()), ("talk-language", "ko".into()),
        ]);
    }
    let special = winqt::reaction_add(1, 2, "a&b\"한", 3, "", "");
    assert!(special.url.contains("add=2%3aa%26b%22%ed%95%9c&tag="));
    assert!(special.url.ends_with("%22a%26b%5c%22%ed%95%9c%22%7d"));
}

#[test]
fn four_reaction_pushes_preserve_null_and_empty_selections() {
    for (i, log_id, revision, item, alt, own, removed) in [
        (6, PHOTO, 3999974364709863026, "1200509_037", "체크", false, false),
        (7, PHOTO, 3999974409179477416, "1200509_037", "체크", false, true),
        (14, OTHER, 3999974760164495926, "1200509_029", "사랑", true, false),
        (15, OTHER, 3999974860587981326, "1200509_029", "사랑", true, true),
    ] {
        let reactions = if removed { vec![] } else {
            vec![Reaction { kind: 2, item: item.into(), count: 1, alt: Some(alt.into()) }]
        };
        let mine = own.then(|| if removed { vec![] } else { vec![MyReaction { kind: 2, item: item.into() }] });
        assert_eq!(Push::from_packet(&packet(i)).unwrap(), Push::Reactions {
            chat_id: CHAT, link_id: None, log_id, revision, reactions, mine,
        });
    }
}

#[test]
fn notice_and_metadata_use_distinct_bson_and_embedded_ids() {
    let Push::Notice { chat_id, log_id, web_link } = Push::from_packet(&packet(16)).unwrap() else { panic!() };
    assert_eq!((chat_id, log_id), (CHAT, NOTICE));
    assert!(web_link.starts_with("https://talkboard.kakao.com/notice/"));
    assert!(web_link.ends_with("?chatId=111111111111111"));
    assert!(!winqt::display_text(&web_link).contains('?'));
    let Push::ChatMeta { chat_id, metas } = Push::from_packet(&packet(17)).unwrap() else { panic!() };
    assert_eq!(chat_id, CHAT);
    assert_eq!(metas.len(), 1);
    let m = &metas[0];
    assert_eq!((m.t, m.revision), (1, 117818745320570880));
    assert_eq!(m.json["revision"], m.revision);
    assert_eq!(m.json["owner_id"], 987654321);
    assert_eq!(m.notice(), Some(true));
    assert_eq!(m.notice_type(), Some("FILE"));
}

fn feed(feed_type: i32) -> Document {
    let log = Document::new().push("type", Value::Int32(0)).push("logId", Value::Int64(NOTICE + 1))
        .push("message", Value::String(format!(r#"{{"feedType":{feed_type},"logId":{PHOTO}}}"#)));
    Document::new().push("chatId", Value::Int64(CHAT)).push("chatLog", Value::Document(log))
}

#[test]
fn generic_feeds_and_unrelated_metadata() {
    for feed_type in [14, 25, 777] {
        assert_eq!(Push::parse("FEED", feed(feed_type)).unwrap(),
            Push::Feed { chat_id: CHAT, log_id: NOTICE + 1, feed_type });
    }
    let doc = Document::new().push("type", Value::Int32(9));
    assert!(matches!(Push::parse("CHGLOGMETA", doc), Ok(Push::Other { .. })));
}

#[derive(Clone)]
struct Playback;

impl Scenario for Playback {
    fn serve<S: Read + Write>(self, mut stream: StreamOwned<ServerConnection, S>) {
        request(&mut stream, 2, "LOGINLIST");
        stream.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        for (id, index) in [(3, 2), (4, 10)] {
            assert_eq!(request(&mut stream, id, "WRITEMEDIA").encode(), packet(index).body);
            stream.write_all(&frame(id, "WRITEMEDIA", Document::decode(&packet(index + 1).body).unwrap())).unwrap();
        }
        for i in [6, 7, 6, 14, 15, 16, 17] {
            stream.write_all(&wire(i)).unwrap();
        }
        stream.write_all(&frame(900, "FEED", feed(14))).unwrap();
        stream.flush().unwrap();
        exchange(&mut stream, 5, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        for build in [photos, file] {
            let counter = session.sync_state().msg_id_counter.unwrap();
            session.send_request("WRITEMEDIA", build(counter)).unwrap();
        }
        assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 813427153);
        for i in [6, 7, 6, 14, 15, 16, 17] {
            let event = session.next_event(common::TIMEOUT).unwrap().unwrap();
            assert_eq!(event, Push::from_packet(&packet(i)).unwrap());
            let recent = &session.sync_state().recent_logs;
            let rx = recent.reactions(CHAT, PHOTO).unwrap();
            assert_eq!(rx.reactions.len(), usize::from(rx.revision == 3999974364709863026));
            if i == 7 { assert!(rx.reactions.is_empty()); }
            assert!(recent.reactions(CHAT, OTHER).is_none());
            assert!(recent.reactions(CHAT + 1, PHOTO).is_none());
        }
        let state = session.sync_state();
        assert_eq!(state.last_log(CHAT), NOTICE);
        assert_eq!(state.recent_logs.reactions(CHAT, PHOTO).unwrap().revision, 3999974409179477416);
        assert_eq!(state.read_position(CHAT), 0);
        assert!(session.reply_source(CHAT, NOTICE).is_none());
        assert!(matches!(session.next_event(common::TIMEOUT).unwrap(), Some(Push::Feed {feed_type: 14, ..})));
        let recent = &session.sync_state().recent_logs;
        assert!(recent.get(CHAT, PHOTO).unwrap().is_deleted());
        assert!(recent.reactions(CHAT, PHOTO).is_none());
        session.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn session_dispatch_counter_and_revision_aware_cache() {
    let mut cfg = SessionConfig::new(WIN_QT, 987654321, "dummy".into(), "dummy".into());
    cfg.post_login = false;
    cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(813427151).unwrap());
    let log = MsgPush::parse(&Document::decode(&packet(3).body).unwrap()).unwrap().chat_log;
    cfg.sync_state.recent_logs.remember(log);
    run_session(cfg, Playback);
}
