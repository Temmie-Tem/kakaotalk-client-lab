#[path = "common/frame.rs"]
mod wire;

use std::sync::LazyLock;

use loco::bson::{Document, Value};
use loco::winqt::{
    write_reply, ChatLog, EmoticonKind, EmoticonSpec, MsgPush, Reply, ReplySource, WriteReply,
};
use loco::Packet;
use serde_json::Value as Json;
use wire::round_trip;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_reply.json")).unwrap()
});

fn received(row: &Json, method: &str) -> ChatLog {
    let (packet, _) = round_trip(row, "S>C", method);
    let doc = Document::decode(&packet.body).unwrap();
    MsgPush::parse(&doc).unwrap().chat_log
}

#[test]
fn phone_replies_include_text_previews_and_optional_sticker() {
    let rows = FIXTURE["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 10);
    let cases = [
        (0, 3_999_874_966_098_825_219, 987_654_321, 1, "loco rust test 1", "텍스트 답장"),
        (
            3, 3_999_879_531_270_547_457, 123_456_789, 12,
            "정적 이모티콘 이모티콘과 함께 채팅", "이모티콘 함께 채팅 답장",
        ),
        (4, 3_999_892_270_949_879_809, 987_654_321, 26, "reply test 1", "답장에 답장"),
        (9, 3_999_893_648_048_934_913, 987_654_321, 26, "emoticon reply 3", "(이모티콘)"),
    ];
    for (index, id, author, kind, preview, text) in cases {
        let log = received(&rows[index], "MSG");
        assert_eq!(log.kind, 26);
        assert_eq!(log.message, text);
        let reply = log.reply().unwrap();
        assert_eq!(reply.src_log_id, id);
        assert_eq!(reply.src_user_id, Some(author));
        assert_eq!(reply.src_type, Some(kind));
        assert_eq!(reply.src_message.as_deref(), Some(preview));
        if index == 9 {
            let path = "2227397.emot_002.png";
            assert_eq!(reply.attach_only, Some(true));
            assert_eq!(reply.attach_type, Some(12));
            assert_eq!(reply.emoticon_item_path.as_deref(), Some(path));
            let icon = reply.attach_content.unwrap();
            assert_eq!(icon.kind, Some(EmoticonKind::Static));
            assert_eq!(icon.path, path);
            assert_eq!(icon.mime.as_deref(), Some("image/png"));
            assert_eq!((icon.width, icon.height), (None, None));
        } else {
            assert_eq!(reply.attach_only, None);
            assert_eq!(reply.attach_content, None);
        }
    }
}

#[test]
fn desktop_requests_from_real_sources_and_full_write_acknowledgements() {
    let large: Json =
        serde_json::from_str(include_str!("../vectors/winqt_emoticon_large.json")).unwrap();
    let rows = &FIXTURE["vectors"];
    let cases = [
        (1, received(&large["vectors"][2], "MSG"), "reply test 1", 813_427_145),
        (5, received(&rows[4], "MSG"), "reply to reply 2", 813_427_146),
        (7, received(&rows[3], "MSG"), "emoticon reply 3", 813_427_147),
    ];
    for (index, log, text, id) in cases {
        let (request, wire) = round_trip(&rows[index], "C>S", "WRITE");
        let source = ReplySource::from_log(&log).unwrap();
        let path = "4412206.emot_001.webp";
        let spec = (index == 7).then(|| EmoticonSpec::new(path));
        let doc = write_reply(log.chat_id, &source, text, spec.as_ref(), id);
        let packet = Packet::request(request.header.packet_id, "WRITE", doc.encode());
        assert_eq!(packet.encode(0).unwrap(), wire);

        let (ack, _) = round_trip(&rows[index + 1], "S>C", "WRITE");
        assert_eq!(ack.header.packet_id, request.header.packet_id);
        let doc = Document::decode(&ack.body).unwrap();
        let sent = WriteReply::parse(&doc).unwrap();
        assert_eq!(sent.msg_id, i64::from(id));
        assert_eq!(sent.chat_id, log.chat_id);
        let log = MsgPush::parse(&doc).unwrap().chat_log;
        assert_eq!((sent.log_id, sent.send_at, sent.prev_id), (log.log_id, log.send_at, log.prev_id));
        assert_eq!(log.message, text);
        assert_eq!(ReplySource::from_log(&log).unwrap().message, text);
        let reply = log.reply().unwrap();
        assert_eq!(reply.src_log_id, source.log_id);
        assert_eq!(reply.src_type, Some(source.kind));
        assert_eq!(reply.src_user_id, Some(source.user_id));
        assert_eq!(reply.src_message, Some(source.message));
        if spec.is_some() {
            assert_eq!(reply.attach_only, Some(false));
            assert_eq!(reply.attach_type, Some(20));
            assert_eq!(reply.emoticon_item_path.as_deref(), Some(path));
            let icon = reply.attach_content.unwrap();
            assert_eq!(icon.kind, Some(EmoticonKind::Animated));
            assert_eq!(icon.path, path);
            assert_eq!(icon.item_path.as_deref(), Some(path));
            assert_eq!((icon.width, icon.height), (Some(360), Some(360)));
        } else {
            assert_eq!(reply.attach_type, None);
            assert_eq!(reply.attach_content, None);
        }
    }
}

#[test]
fn required_id_optional_fields_escaping_and_bounded_nesting() {
    let reply = Reply::parse(r#"{"src_spoilers":[{"offset":1}],"src_logId":7}"#).unwrap();
    assert_eq!(reply.src_log_id, 7);
    assert_eq!((reply.src_type, reply.src_user_id, reply.src_message), (None, None, None));
    for invalid in [
        "{}", r#"{"src_logId":0}"#, r#"{"src_logId":1,"src_logId":2}"#,
        r#"{"src_logId":9223372036854775808}"#, r#"{"src_logId":1,"src_spoilers":[1,]}"#,
    ] {
        assert!(Reply::parse(invalid).is_err());
    }
    let deep = format!(r#"{{"src_logId":1,"x":{}{}}}"#, "[".repeat(64), "]".repeat(64));
    assert!(Reply::parse(&deep).is_err());
    let mut log = received(&FIXTURE["vectors"][0], "MSG");
    log.kind = 1;
    assert!(log.reply().is_none());
    log.message = "한글 \" \\ \n🙂".into();
    let source = ReplySource::from_log(&log).unwrap();
    let doc = write_reply(log.chat_id, &source, "answer", None, 12);
    let Some(Value::String(json)) = doc.get("extra") else {
        panic!("expected extra")
    };
    assert_eq!(Reply::parse(json).unwrap().src_message, Some(log.message));
}
