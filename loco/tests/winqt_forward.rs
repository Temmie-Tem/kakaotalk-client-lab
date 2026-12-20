#[path = "common/frame.rs"]
mod wire;

use std::sync::LazyLock;

use loco::bson::{Document, Value};
use loco::winqt::{forward, try_forward, ChatLog, ForwardReply, MsgPush};
use loco::{Error, Packet};
use serde_json::Value as Json;
use wire::round_trip;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_forward.json")).unwrap()
});

fn received(index: usize) -> ChatLog {
    let (packet, _) = round_trip(&FIXTURE["vectors"][index], "S>C", "MSG");
    let doc = Document::decode(&packet.body).unwrap();
    MsgPush::parse(&doc).unwrap().chat_log
}

#[test]
fn shared_text_and_photo_keep_their_types_but_the_reply_is_unmarked() {
    assert_eq!(FIXTURE["vectors"].as_array().unwrap().len(), 6);
    let text = received(0);
    assert_eq!(text.kind, 1);
    assert_eq!(text.attachment, r#"{"f":true}"#);
    assert!(text.is_forwarded());

    let photo = received(1);
    assert_eq!(photo.kind, 2);
    assert_eq!(photo.message, "사진");
    assert!(photo.is_forwarded());

    let answer = received(2);
    assert_eq!(answer.kind, 26);
    assert!(!answer.is_forwarded());
    let quote = answer.reply().unwrap();
    assert_eq!(quote.src_log_id, photo.log_id);
    assert_eq!(quote.src_type, Some(2));
    assert_eq!(quote.src_message.as_deref(), Some("사진"));
}

#[test]
fn desktop_photo_forward_and_rewritten_acknowledgement() {
    let rows = &FIXTURE["vectors"];
    let photo = received(1);
    let (request, wire) = round_trip(&rows[3], "C>S", "FORWARD");
    let body = forward(photo.chat_id, &photo).unwrap();
    let packet = Packet::request(request.header.packet_id, "FORWARD", body.encode());
    assert_eq!(packet.encode(0).unwrap(), wire);

    let (ack, _) = round_trip(&rows[4], "S>C", "FORWARD");
    assert_eq!(ack.header.packet_id, request.header.packet_id);
    let doc = Document::decode(&ack.body).unwrap();
    let reply = ForwardReply::parse(&doc).unwrap();
    assert_eq!(reply.status, 0);
    assert!(reply.no_seen);
    assert_eq!(reply.chat_id, photo.chat_id);
    assert_eq!(reply.log_id, 3_999_901_217_467_420_673);
    let log = reply.chat_log;
    assert_eq!((log.chat_id, log.log_id), (reply.chat_id, reply.log_id));
    assert_eq!(log.msg_id, photo.log_id);
    assert_eq!(log.kind, photo.kind);
    assert_eq!(log.message, photo.message);
    assert!(!log.is_forwarded());
    let original: Json = serde_json::from_str(&photo.attachment).unwrap();
    let returned: Json = serde_json::from_str(&log.attachment).unwrap();
    assert_eq!(returned["k"], original["k"]);
    assert_ne!(returned["expire"], original["expire"]);
    for key in ["f", "rsc", "hfac", "rt"] {
        assert!(original.get(key).is_some());
        assert!(returned.get(key).is_none());
    }
}

#[test]
fn only_a_top_level_boolean_counts_and_forward_preserves_the_original_string() {
    let mut source = received(1);
    for extra in [
        "", "{}", r#"{"f":false}"#, r#"{"f":"true"}"#, r#"{"f":1}"#,
        r#"{"nested":{"f":true}}"#, r#"{"f":true,"f":false}"#, r#"{"f":true}!"#,
    ] {
        source.attachment = extra.into();
        assert!(!source.is_forwarded());
    }
    source.attachment = r#"{ "items": [{}], "f" : true }"#.into();
    assert!(source.is_forwarded());
    source.chat_id = 7;
    source.log_id = 80;
    let body = forward(8, &source).unwrap();
    assert_eq!(body.get("chatId"), Some(&Value::Int64(8)));
    assert_eq!(body.get("fromChatId"), Some(&Value::Int64(7)));
    assert_eq!(body.get("fromLogId"), Some(&Value::Int64(80)));
    assert_eq!(body.get("msgId"), Some(&Value::Int64(80)));
    assert_eq!(body.get("extra"), Some(&Value::String(source.attachment)));
}

#[test]
fn empty_shared_text_is_a_real_incoming_message() {
    let log = received(5);
    assert_eq!(log.kind, 1);
    assert_eq!(log.message, "");
    assert_eq!(log.attachment, r#"{"f":true}"#);
    assert!(log.is_forwarded());
    assert!(log.card().is_none());
}

#[test]
fn only_photos_are_supported_and_negative_status_needs_no_chat_log() {
    let mut source = received(0);
    for kind in [1, 3, 12, 20, 25, 26, 51, 71, 999] {
        source.kind = kind;
        assert_eq!(forward(8, &source), Err(Error::UnsupportedForwardType(kind)));
        assert_eq!(try_forward(8, &source), Err(Error::UnsupportedForwardType(kind)));
    }
    let doc = Document::new().push("status", Value::Int32(-203));
    let error = ForwardReply::parse(&doc).unwrap_err();
    assert_eq!(error, Error::Status(-203));
    assert!(error.to_string().contains("text FORWARD"));
}

fn template(index: usize) -> ChatLog {
    let row = &FIXTURE["forwarded_templates"][index];
    // The sanitized excerpts omit the two envelope IDs.
    let doc = Document::new()
        .push("chatId", Value::Int64(7))
        .push("logId", Value::Int64(80))
        .push("authorId", Value::Int64(row["authorId"].as_i64().unwrap()))
        .push("msgId", Value::Int64(row["msgId"].as_i64().unwrap()))
        .push("type", Value::Int64(row["type"].as_i64().unwrap()))
        .push("message", Value::String(row["message"].as_str().unwrap().into()))
        .push("attachment", Value::String(row["attachment"].as_str().unwrap().into()));
    ChatLog::parse(&doc).unwrap()
}

#[test]
fn forwarded_templates_describe_capability_and_never_debug_the_signature() {
    assert_eq!(FIXTURE["forwarded_templates"].as_array().unwrap().len(), 2);
    for (index, service, label, link) in [
        (0, "plusfriend_tms", "운영정책 확인하기", "http://www.kakao.com/policy/oppolicy"),
        (1, "openchat_weblink", "오픈채팅 링크 열기", "https://open.kakao.com/o/XXXXXXXX?rt=T"),
    ] {
        let log = template(index);
        let card = log.card().unwrap();
        assert_eq!(card.kind.as_deref(), Some("Feed"));
        assert_eq!(card.service.as_deref(), Some(service));
        assert_eq!(card.summary, log.message);
        assert_eq!(card.title.as_ref(), Some(&log.message));
        assert_eq!(card.forwardable, Some(true));
        assert!(!log.is_forwarded());
        assert_eq!(try_forward(8, &log), Err(Error::UnsupportedForwardType(71)));
        let json: Json = serde_json::from_str(&log.attachment).unwrap();
        let code = json["P"]["A"]["code"].as_str().unwrap();
        assert!(!format!("{log:?} {card:?}").contains(code));
        assert_eq!(card.buttons.len(), 1);
        assert_eq!(card.buttons[0].text, label);
        assert_eq!(card.buttons[0].link.as_deref(), Some(link));
        if index == 0 {
            assert!(card.description.unwrap().contains("오픈채팅 이용제한 7일"));
            assert!(card.thumbnails.is_empty());
        } else {
            assert_eq!(card.description.as_deref(), Some(""));
            assert_eq!(card.thumbnails.len(), 1);
            let th = &card.thumbnails[0];
            assert_eq!((th.width, th.height), (Some(300), Some(150)));
            assert_eq!(th.url.as_deref(), Some("https://iopen.kakaocdn.net/img/og/v1/ko_scrap_sv_05.png"));
        }
    }
}

#[test]
fn cards_survive_malformed_or_partial_fields_and_prefer_pc_links() {
    let mut log = template(0);
    for extra in ["", "{", "null", "[]", r#"{"P":{"ME":false},"C":{"TI":null}}"#] {
        log.attachment = extra.into();
        let card = log.card().unwrap();
        assert_eq!(card.summary, log.message);
        assert!(card.title.is_none());
        assert!(card.buttons.is_empty());
    }
    log.attachment = r#"{
        "f":true,"P":{"FW":false,"ME":"preview","other":{}},
        "C":{"THL":[null,{"TH":{"W":-1,"H":32,"THU":null}}],
             "BUL":[{},null,{"BU":{"T":"both"},"L":{"LPC":"pc","LMO":"mobile"}},
                    {"BU":{"T":"fallback"},"L":{"LPC":null,"LMO":"mobile"}},
                    {"BU":{"T":"app"},"L":{"LCA":"app"}}]}}"#.into();
    assert!(log.is_forwarded());
    let card = log.card().unwrap();
    assert_eq!(card.forwardable, Some(false));
    assert_eq!(card.summary, "preview");
    assert_eq!(card.thumbnails.len(), 1);
    let th = &card.thumbnails[0];
    assert_eq!((th.width, th.height, &th.url), (None, Some(32), &None));
    let links: Vec<_> = card.buttons.iter().map(|b| b.link.as_deref()).collect();
    assert_eq!(links, [Some("pc"), Some("mobile"), None]);
}
