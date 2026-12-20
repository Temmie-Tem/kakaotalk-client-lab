use std::sync::LazyLock;

use loco::bson::{Document, Value};
use loco::frame::HEADER_SIZE;
use loco::profile::WIN_QT;
use loco::winqt::{self, ChatLog, DecUnread, MsgPush, Push, SyncAction, WriteReply};
use loco::{reply_status, Header, Packet};
use serde_json::Value as Json;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_messaging.json")).unwrap()
});

fn frames(direction: &str) -> impl Iterator<Item = (Packet, Document, bool, Vec<u8>)> + '_ {
    FIXTURE["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(move |row| row["dir"] == direction)
        .map(|row| {
            let hex = row["hex"].as_str().unwrap();
            let wire: Vec<_> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let header = Header::parse(&wire, 0).unwrap();
            assert_eq!(row["method"], header.method);
            assert_eq!(row["packet_id"], header.packet_id);
            assert_eq!(wire.len(), HEADER_SIZE + header.body_len as usize);
            let doc = Document::decode(&wire[HEADER_SIZE..]).unwrap();
            let packet = Packet { header, body: doc.encode() };
            assert_eq!(packet.encode(0).unwrap(), wire);
            (packet, doc, row["push"].as_bool().unwrap(), wire)
        })
}

#[test]
fn all_client_frames_match() {
    let mut count = 0;
    for (packet, doc, push, wire) in frames("C>S") {
        assert!(!push);
        let small = |k| match doc.get(k) {
            Some(Value::Int32(n)) => *n,
            _ => panic!("expected int32 {k}"),
        };
        let large = |k| match doc.get(k) {
            Some(Value::Int64(n)) => *n,
            _ => panic!("expected int64 {k}"),
        };
        let method = packet.header.method.as_str();
        let request = match method {
            "SETST" => winqt::setst(small("st")),
            "PING" => winqt::ping(),
            "CHATONROOM" => winqt::chatonroom(large("chatId"), small("token")),
            "NOTIREAD" => winqt::notiread(large("chatId"), large("watermark")),
            "ACTION" => winqt::action(large("chatId"), small("type")),
            "WRITE" => {
                let Some(Value::String(text)) = doc.get("msg") else {
                    panic!("missing message")
                };
                winqt::write(large("chatId"), text, small("msgId"))
            }
            _ => panic!("unhandled request {method}"),
        };
        let rebuilt = Packet::request(packet.header.packet_id, method, request.encode());
        assert_eq!(rebuilt.encode(0).unwrap(), wire, "{method}");
        count += 1;
    }
    assert_eq!(count, 10);
}

#[test]
fn all_server_replies_and_pushes_match() {
    let ids = &FIXTURE["placeholders"];
    let chat_id = ids["chatId"].as_i64().unwrap();
    let user_id = ids["userId"].as_i64().unwrap();
    let written = 3_999_864_304_748_482_561;
    let received = 3_999_864_454_333_114_369;
    let (mut replies, mut pushes) = (0, 0);
    for (packet, doc, push, _) in frames("S>C") {
        assert_eq!(reply_status(&packet), Ok(0));
        let method = packet.header.method.as_str();
        if !push {
            match method {
                "WRITE" => assert_eq!(WriteReply::parse(&doc).unwrap(), WriteReply {
                    chat_id,
                    log_id: written,
                    send_at: 1_797_758_182,
                    msg_id: 1_827_531_260,
                    prev_id: 3_999_768_383_759_077_377,
                }),
                "PING" | "SETST" | "NOTIREAD" | "ACTION" => {
                    assert_eq!(doc, Document::new().push("status", Value::Int32(0)));
                }
                _ => panic!("unhandled reply {method}"),
            }
            replies += 1;
            continue;
        }
        let expected = match method {
            "DECUNREAD" => Push::DecUnread(DecUnread {
                chat_id,
                user_id,
                watermark: written,
                service_id: None,
            }),
            "SYNCACTION" => Push::SyncAction(SyncAction {
                chat_id,
                user_id,
                kind: 1,
                log_id: 3_999_864_421_550_434_305,
            }),
            "MSG" => {
                let chat_log = ChatLog {
                    chat_id,
                    log_id: received,
                    author_id: ids["authorId"].as_i64().unwrap(),
                    kind: 1,
                    send_at: 1_797_758_199,
                    message: "zzzzzz".into(),
                    attachment: "{}".into(),
                    prev_id: written,
                    msg_id: 314_470_844,
                    revision: 0,
                    scope: 1,
                    thread_id: None,
                    supplement: None,
                    referer: 0,
                };
                let Some(Value::Document(inner)) = doc.get("chatLog") else {
                    panic!("missing chatLog")
                };
                assert_eq!(ChatLog::parse(inner).unwrap(), chat_log);
                Push::Msg(MsgPush {
                    chat_id,
                    log_id: received,
                    chat_log,
                    no_seen: false,
                    silence: false,
                    push_alert: None,
                    author_nickname: None,
                    noti_read: None,
                    link_id: None,
                })
            }
            _ => panic!("unhandled push {method}"),
        };
        assert_eq!(Push::from_packet(&packet).unwrap(), expected);
        pushes += 1;
    }
    assert_eq!((replies, pushes), (9, 3));
}

#[test]
fn optional_fields_widths_and_identity() {
    let inner = Document::new()
        .push("type", Value::Int64(1))
        .push("sendAt", Value::Int64(i64::from(i32::MAX) + 1));
    let envelope = |log| Document::new()
        .push("chatId", Value::Int32(7))
        .push("logId", Value::Int32(8))
        .push("chatLog", Value::Document(log));
    let msg = MsgPush::parse(&envelope(inner.clone())).unwrap();
    assert_eq!((msg.chat_log.chat_id, msg.chat_log.log_id), (7, 8));
    assert_eq!(msg.chat_log.send_at, 2_147_483_648);
    assert!(msg.chat_log.message.is_empty() && !msg.silence);
    assert!(MsgPush::parse(&envelope(inner.clone().push("chatId", Value::Int64(9)))).is_err());
    assert!(MsgPush::parse(&envelope(inner.push("logId", Value::Int32(9)))).is_err());
    let huge = Document::new().push("type", Value::Int64(i64::MAX));
    assert!(MsgPush::parse(&envelope(huge)).is_err());
    assert!(Push::parse("MSG", Document::new()).is_err());
    let unknown = Document::new().push("key", Value::Null);
    assert_eq!(Push::parse("UNKNOWN", unknown.clone()).unwrap(), Push::Other {
        method: "UNKNOWN".into(),
        body: unknown,
    });
}

#[test]
fn observed_ping_offset_and_generated_message_ids() {
    let timeline = FIXTURE["frames"].as_array().unwrap();
    let time = |method: &str| {
        timeline.iter().find(|r| r["method"] == method && r["dir"] == "C>S")
            .unwrap()["t"].as_f64().unwrap()
    };
    assert_eq!(time("PING") - time("LOGINLIST"), WIN_QT.ping_interval_secs as f64);
    for _ in 0..16 {
        assert!(winqt::generate_msg_id() > 0);
    }
}
