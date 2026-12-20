//! Offline cross-checks against the sanitized Windows Qt observation.

use std::sync::LazyLock;

use loco::bson::{Document, Value};
use loco::frame::{Header, Packet, BODY_TYPE_BSON, HEADER_SIZE};
use loco::profile::WIN_QT;
use loco::winqt::{self, LoginList};
use serde_json::Value as Json;

static VECTOR: LazyLock<Json> =
    LazyLock::new(|| serde_json::from_str(include_str!("../vectors/winqt.json")).unwrap());

fn bytes(hex: &Json) -> Vec<u8> {
    let text = hex.as_str().unwrap();
    assert_eq!(text.len() % 2, 0);
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn metadata(direction: &str, method: &str) -> &'static Json {
    VECTOR["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["dir"] == direction && row["method"] == method)
        .unwrap()
}

fn decode(direction: &str, method: &str, hex: &Json) -> Document {
    let raw = bytes(hex);
    let row = metadata(direction, method);
    let header = Header::parse(&raw, 0).unwrap();
    assert_eq!(header.method, method);
    assert_eq!(row["packet_id"], header.packet_id);
    assert_eq!(row["body_len"], header.body_len);
    assert_eq!(header.body_type, BODY_TYPE_BSON);
    assert_eq!(header.status, 0);
    assert_eq!(raw.len(), HEADER_SIZE + header.body_len as usize);
    let doc = Document::decode(&raw[HEADER_SIZE..]).unwrap();
    let packet = Packet {
        header,
        body: doc.encode(),
    };
    assert_eq!(packet.encode(0).unwrap(), raw, "{method}");
    doc
}

fn assert_request(method: &str, doc: Document, hex: &Json) {
    let row = metadata("C>S", method);
    let id = u32::try_from(row["packet_id"].as_u64().unwrap()).unwrap();
    let packet = Packet::request(id, method, doc.encode());
    assert_eq!(packet.encode(0).unwrap(), bytes(hex), "{method}");
}

fn login() -> LoginList {
    let placeholders = &VECTOR["placeholders"];
    LoginList {
        duuid: placeholders["duuid"].as_str().unwrap().into(),
        oauth_token: placeholders["oauthToken"].as_str().unwrap().into(),
        chat_ids: vec![],
        max_ids: vec![],
        last_token_id: 0,
        lbk: 0,
        rp: [0, 0, 0xff, 0xff, 0, 0],
        pcst: 1,
    }
}

#[test]
fn profile_matches_http() {
    let http = &VECTOR["http"][0];
    assert_eq!(http["base"], WIN_QT.http_base);
    assert_eq!(http["headers"]["A"], WIN_QT.a_header());
    assert_eq!(http["headers"]["User-Agent"], WIN_QT.user_agent());
}

#[test]
fn all_six_wire_frames_round_trip() {
    decode("C>S", "CHECKIN", &VECTOR["checkin_request"]);
    decode("C>S", "LOGINLIST", &VECTOR["loginlist_request"]);
    for (method, hex) in VECTOR["requests"].as_object().unwrap() {
        decode("C>S", method, hex);
    }
    let response = bytes(&VECTOR["checkin_response"]);
    let doc = decode("S>C", "CHECKIN", &VECTOR["checkin_response"]);
    assert_eq!(doc.get("status"), Some(&Value::Int32(0)));
    assert_eq!(
        winqt::checkin_endpoint(&response[HEADER_SIZE..]).unwrap(),
        ("121.53.219.102".into(), 995)
    );
}

#[test]
fn checkin_and_loginlist_match() {
    let user_id = VECTOR["placeholders"]["userId"].as_i64().unwrap();
    assert_request(
        "CHECKIN",
        winqt::checkin(&WIN_QT, user_id),
        &VECTOR["checkin_request"],
    );
    assert_request(
        "LOGINLIST",
        login().to_document(&WIN_QT),
        &VECTOR["loginlist_request"],
    );
}

#[test]
fn post_login_requests_match() {
    let requests = &VECTOR["requests"];
    assert_request("SETST", winqt::setst(1), &requests["SETST"]);
    assert_request("BLSYNC", winqt::blsync(1, 1), &requests["BLSYNC"]);

    // The fixture has no placeholder for cs. Keep its ID local to the fixture.
    let metas = decode("C>S", "GETMETAS", &requests["GETMETAS"]);
    let Some(Value::Array(cs)) = metas.get("cs") else {
        panic!("missing cs")
    };
    let [Value::Int64(id)] = cs.as_slice() else {
        panic!("expected one int64")
    };
    assert_request("GETMETAS", winqt::getmetas(&[*id]), &requests["GETMETAS"]);
}

#[test]
fn inferred_integer_widths_preserve_values() {
    let above = i64::from(i32::MAX) + 1;
    let below = i64::from(i32::MIN) - 1;
    for (n, expected) in [
        (above, Value::Int64(above)),
        (below, Value::Int64(below)),
        (i64::from(i32::MAX), Value::Int32(i32::MAX)),
        (i64::from(i32::MIN), Value::Int32(i32::MIN)),
    ] {
        let checkin = winqt::checkin(&WIN_QT, n);
        assert_eq!(checkin.get("userId"), Some(&expected));
        let doc = LoginList {
            last_token_id: n,
            lbk: n,
            ..login()
        }
        .to_document(&WIN_QT);
        assert_eq!(doc.get("lastTokenId"), Some(&expected));
        assert_eq!(doc.get("lbk"), Some(&expected));
    }
}

#[test]
fn id_arrays_preserve_order_and_int64_width() {
    let login = LoginList {
        chat_ids: vec![42, 1],
        max_ids: vec![2, i64::MAX],
        ..login()
    };
    let doc = login.to_document(&WIN_QT);
    let chats = Value::Array(vec![Value::Int64(42), Value::Int64(1)]);
    let maxima = Value::Array(vec![Value::Int64(2), Value::Int64(i64::MAX)]);
    assert_eq!(doc.get("chatIds"), Some(&chats));
    assert_eq!(doc.get("maxIds"), Some(&maxima));
    assert_eq!(winqt::getmetas(&login.chat_ids).get("cs"), Some(&chats));
}
