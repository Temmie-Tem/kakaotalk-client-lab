#[path = "common/frame.rs"]
mod wire;

use std::sync::LazyLock;

use loco::bson::{Document, Value};
use loco::winqt::{
    emoticon_urls, write_emoticon, Emoticon, EmoticonKind, EmoticonSpec, Push, WriteReply,
};
use loco::{Error, Packet};
use serde_json::Value as Json;
use wire::round_trip;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_emoticon.json")).unwrap()
});

fn frame(index: usize, direction: &str, method: &str) -> (Packet, Vec<u8>) {
    round_trip(&FIXTURE["vectors"][index], direction, method)
}

fn string<'a>(doc: &'a Document, key: &str) -> &'a str {
    let Some(Value::String(s)) = doc.get(key) else {
        panic!("expected string {key}")
    };
    s
}

#[test]
fn desktop_write_and_reply_match() {
    let (request, wire) = frame(0, "C>S", "WRITE");
    let body = Document::decode(&request.body).unwrap();
    let Some(&Value::Int64(chat_id)) = body.get("chatId") else {
        panic!("missing int64 chatId")
    };
    let Some(&Value::Int32(msg_id)) = body.get("msgId") else {
        panic!("missing int32 msgId")
    };
    let extra: Json = serde_json::from_str(string(&body, "extra")).unwrap();
    assert_eq!(extra["width"], "360");
    assert_eq!(extra["height"], "360");
    let field = |key: &str| extra[key].as_str().unwrap().to_owned();
    let spec = EmoticonSpec {
        path: field("path"),
        alt: field("alt"),
        name: field("name"),
        kind: field("type"),
        width: field("width").parse().unwrap(),
        height: field("height").parse().unwrap(),
        sound: field("sound"),
        welcome: extra["welcome"].as_bool().unwrap(),
    };
    assert_eq!(spec, EmoticonSpec::new("4412206.emot_001.webp"));
    let msg = string(&body, "msg");
    assert_eq!(msg, "");
    assert_eq!(msg_id, 813_427_144);
    let doc = write_emoticon(chat_id, &spec, Some(msg), msg_id);
    assert_eq!(doc, write_emoticon(chat_id, &spec, None, msg_id));
    let rebuilt = Packet::request(request.header.packet_id, "WRITE", doc.encode());
    assert_eq!(rebuilt.encode(0).unwrap(), wire);

    let (reply, _) = frame(1, "S>C", "WRITE");
    assert_eq!(reply.header.packet_id, request.header.packet_id);
    let reply = WriteReply::parse(&Document::decode(&reply.body).unwrap()).unwrap();
    assert_eq!(reply.chat_id, chat_id);
    assert_eq!(reply.msg_id, i64::from(msg_id));
    assert_eq!(reply.send_at, 1_797_759_869);
    assert_eq!(reply.log_id, 3_999_878_457_294_868_481);
    assert_eq!(reply.prev_id, 3_999_874_966_098_825_219);
}

#[test]
fn both_phone_messages_keep_their_original_text() {
    let cases = [
        (2, 20, "4445356.emot_004.webp", "image/webp", 0),
        (3, 12, "2214315.emot_005.png", "image/png", 49),
    ];
    for (index, kind, path, mime, length) in cases {
        let (packet, _) = frame(index, "S>C", "MSG");
        let Push::Msg(msg) = Push::from_packet(&packet).unwrap() else {
            panic!("expected MSG")
        };
        assert_eq!(msg.chat_id, 1_111_111_111_111_111);
        let mut log = msg.chat_log;
        assert_eq!(log.author_id, 123_456_789);
        assert_eq!(log.kind, kind);
        let icon = log.emoticon().unwrap();
        let expected = if kind == 12 {
            EmoticonKind::Static
        } else {
            EmoticonKind::Animated
        };
        assert_eq!(icon.kind, Some(expected));
        assert_eq!(icon.xcon_version, None);
        assert_eq!(icon.path, path);
        assert_eq!(icon.alt.as_deref(), Some("카카오 이모티콘"));
        assert_eq!(icon.name.as_deref(), Some("(이모티콘)"));
        assert_eq!(icon.item_path.as_deref(), Some(path));
        assert_eq!(icon.mime.as_deref(), Some(mime));
        assert_eq!((icon.width, icon.height), (None, None));
        assert_eq!(log.message, "z".repeat(length));
        log.kind = 1;
        assert_eq!(log.emoticon(), None);
        log.kind = kind;
        log.attachment = "{}".into();
        assert_eq!(log.emoticon(), None);
        log.attachment = "{".into();
        assert_eq!(log.emoticon(), None);
    }
}

#[test]
fn large_phone_messages_round_trip_with_numeric_dimensions() {
    let fixture: Json =
        serde_json::from_str(include_str!("../vectors/winqt_emoticon_large.json")).unwrap();
    let cases = [
        ("9000064.emot_001.webp", 300, 540),
        ("9000064.emot_015.webp", 540, 300),
        ("9000064.emot_011.webp", 540, 540),
    ];
    let rows = fixture["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), cases.len());
    for (row, (path, width, height)) in rows.iter().zip(cases) {
        let (packet, _) = round_trip(row, "S>C", "MSG");
        let Push::Msg(msg) = Push::from_packet(&packet).unwrap() else {
            panic!("expected MSG")
        };
        let log = msg.chat_log;
        assert_eq!(log.kind, 25);
        assert!(log.message.is_empty());
        let json: Json = serde_json::from_str(&log.attachment).unwrap();
        assert_eq!(json["width"], width);
        assert_eq!(json["height"], height);
        assert_eq!(json["xconVersion"], 1);
        let icon = log.emoticon().unwrap();
        assert_eq!(icon.kind, Some(EmoticonKind::Large));
        assert_eq!(icon.path, path);
        assert_eq!(icon.item_path.as_deref(), Some(path));
        assert_eq!(icon.mime.as_deref(), Some("image/webp"));
        assert_eq!((icon.width, icon.height), (Some(width), Some(height)));
        assert_eq!(icon.xcon_version, Some(1));
    }
}

#[test]
fn dimensions_accept_decimal_strings_and_integers_independently() {
    for input in [
        r#"{"path":"p","width":300,"height":540}"#,
        r#"{"path":"p","width":"300","height":"540"}"#,
        r#"{"path":"p","width":"300","height":540}"#,
        r#"{"path":"p","width":300,"height":"540"}"#,
    ] {
        let icon = Emoticon::parse(input).unwrap();
        assert_eq!((icon.width, icon.height), (Some(300), Some(540)));
        assert_eq!(icon.kind, None);
        assert_eq!(icon.xcon_version, None);
    }
}

#[test]
fn invalid_optional_numbers_preserve_the_other_fields() {
    for invalid in [
        r#""many""#, r#""540px""#, r#""""#, r#""+2""#, r#""-1""#,
        r#""4294967296""#, "4294967296", "0.5", "-7", "true", "null",
    ] {
        let input = format!(
            r#"{{"path":"p","width":{invalid},"height":"540","xconVersion":1}}"#
        );
        let icon = Emoticon::parse(&input).unwrap();
        assert_eq!(icon.path, "p");
        assert_eq!((icon.width, icon.height), (None, Some(540)), "{invalid}");
        assert_eq!(icon.xcon_version, Some(1));
    }
    let icon = Emoticon::parse(
        r#"{"path":"p","width":300,"height":"invalid","xconVersion":9223372036854775808}"#,
    ).unwrap();
    assert_eq!((icon.width, icon.height), (Some(300), None));
    assert_eq!(icon.xcon_version, None);
}

#[test]
fn desktop_extra_escapes_controls_and_preserves_utf8() {
    let controls: String = ('\0'..='\u{1f}').collect();
    let text = format!("따옴표 \" \\ / 😊 {controls}");
    let spec = EmoticonSpec {
        path: text.clone(),
        alt: text.clone(),
        name: text.clone(),
        kind: text.clone(),
        sound: text.clone(),
        width: 540,
        height: 270,
        welcome: true,
    };
    let doc = write_emoticon(7, &spec, Some(&text), 17);
    let doc = Document::decode(&doc.encode()).unwrap();
    assert_eq!(string(&doc, "msg"), text);
    assert_eq!(doc.get("type"), Some(&Value::Int32(20)));
    let json = string(&doc, "extra");
    assert!(json.contains("따옴표") && json.contains('😊'));
    assert!(!json.chars().any(|c| c <= '\u{1f}'));
    let parsed: Json = serde_json::from_str(json).unwrap();
    for key in ["path", "alt", "name", "type", "sound"] {
        assert_eq!(parsed[key], text);
    }
    assert_eq!(parsed["welcome"], true);
    assert_eq!(parsed["msg"], "");
    assert_eq!(parsed["width"], "540");
    assert_eq!(parsed["height"], "270");
    let icon = Emoticon::parse(json).unwrap();
    assert_eq!(icon.path, text);
    assert_eq!((icon.width, icon.height), (Some(540), Some(270)));
}

#[test]
fn flat_attachment_optional_fields_and_unicode() {
    let minimal = Emoticon::parse(r#"{"path":"p"}"#).unwrap();
    assert_eq!(minimal.path, "p");
    assert_eq!((minimal.alt, minimal.name, minimal.mime), (None, None, None));
    let icon = Emoticon::parse(r#"
        { "p\u0061th" : "p\/q", "alt":"\uD83D\uDE0A\uD55C",
          "height":360,"width":"180","name":null,
          "other":-0.13E+5, "welcome":false, "active":true }
    "#).unwrap();
    assert_eq!(icon.path, "p/q");
    assert_eq!(icon.alt.as_deref(), Some("😊한"));
    assert_eq!((icon.width, icon.height), (Some(180), Some(360)));
    assert_eq!(icon.name, None);
}

#[test]
fn server_repeated_item_path_is_accepted_only_when_equal() {
    let icon = Emoticon::parse(r#"{"path":"1.emot_001.png","emoticonItemPath":"1.emot_001.png","width":540,"name":"n","emoticonItemPath":"1.emot_001.png","xconVersion":1,"type":"image/png","height":540}"#).unwrap();
    assert_eq!((icon.path.as_str(), icon.width, icon.height), ("1.emot_001.png", Some(540), Some(540)));
    assert!(Emoticon::parse(r#"{"path":"a","path":"b"}"#).is_err());
    assert!(Emoticon::parse(r#"{"path":"a","width":1,"width":1}"#).is_err());
}

#[test]
fn malformed_attachments_are_rejected() {
    for input in [
        "", "null", "[]", "{}", r#"{"path":null}"#, r#"{"path":1}"#,
        r#"{"path":" "}"#, r#"{"path":"p","path":"q"}"#, r#"{"path":"p",}"#,
        r#"{"path":"p"}x"#, r#"{"path":"p""name":"n"}"#, "{\"path\":\"\n\"}",
        r#"{"path":"\q"}"#, r#"{"path":"\ud800"}"#, r#"{"path":"\ud800\u0041"}"#,
        r#"{"path":"\udc00"}"#, r#"{"path":"\u8z0a"}"#, r#"{"path":"\u1"#,
        r#"{"path":"p","x":01}"#, r#"{"path":"p","x":1.}"#,
        r#"{"path":"p","x":-}"#, r#"{"path":"p","x":1e-}"#,
        r#"{"path":"p","x":trueX}"#,
    ] {
        assert!(Emoticon::parse(input).is_err(), "{input:?}");
    }
    for nested in [r#"{"path":"p","z":[]}"#, r#"{"path":"p","z":{}}"#] {
        assert_eq!(Emoticon::parse(nested), Err(Error::Malformed("nested attachment JSON")));
    }
}

#[test]
fn asset_urls_require_a_catalogue_filename() {
    for (path, thumb) in [
        ("4445356.emot_004.webp", "4445356.thum_004.png"),
        ("2214315.emot_005.png", "2214315.thum_005.png"),
    ] {
        let (image, thumbnail) = emoticon_urls(path).unwrap();
        assert_eq!(image, format!("https://item.kakaocdn.net/dw/{path}"));
        assert_eq!(thumbnail, format!("https://item.kakaocdn.net/dw/{thumb}"));
    }
    for path in [
        "", ".emot_003.png", "123.emot_03.png", "1.emot_0000.png", "1.emot_abc.png",
        "2.thum_003.png", "../2.emot_003.png", "3.emot_001.", "3.emot_001.png?q",
        "1.emot_007.png.exe", "3.emot_001.png#x", "4.emot_003.png/other",
    ] {
        assert_eq!(emoticon_urls(path), None, "{path}");
    }
}
