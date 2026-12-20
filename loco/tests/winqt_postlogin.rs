use loco::bson::Value;
use loco::session::Delays;
use loco::winqt;
use loco::Packet;
use serde_json::Value as Json;

#[test]
fn six_observed_post_login_requests() {
    let fixture: Json =
        serde_json::from_str(include_str!("../vectors/winqt_postlogin.json")).unwrap();
    let chats = &fixture["loginlist_chatdatas_summary"];
    let direct = chats[0]["c"].as_i64().unwrap();
    let plus = chats[1]["c"].as_i64().unwrap();
    let member = chats[1]["i"][0].as_i64().unwrap();
    let requests = [
        ("SETST", winqt::setst(1)),
        ("GETMETAS", winqt::getmetas(&[plus])),
        ("MEMBER", winqt::member(plus, &[member])),
        ("GETTOKEN", winqt::gettoken()),
        ("BLSYNC", winqt::blsync(1, 1)),
        ("MCHATLOGS", winqt::mchatlogs(&[direct, plus], &[0, 0])),
    ];
    let rows = fixture["requests"].as_array().unwrap();
    assert_eq!(rows.len(), requests.len());
    let mut offsets = Delays::default().post_login.into_iter();
    let mut offset = std::time::Duration::ZERO;
    for ((method, body), row) in requests.into_iter().zip(rows) {
        if method != "GETTOKEN" {
            offset = offsets.next().unwrap();
        }
        assert_eq!(row["t_after_loginlist_reply"], offset.as_secs_f64());
        assert_eq!(row["method"], method);
        assert_eq!(row["same_write_as_previous"], method == "GETTOKEN");
        let id = u32::try_from(row["packet_id"].as_u64().unwrap()).unwrap();
        let packet = Packet::request(id, method, body.encode());
        let hex = row["hex"].as_str().unwrap();
        let expected: Vec<_> = (0..hex.len()).step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        assert_eq!(packet.encode(0).unwrap(), expected, "{method}");
    }
}

#[test]
fn each_cursor_and_member_id_uses_its_own_width() {
    let large = 1 + i64::from(i32::MAX);
    let ids = [i64::from(i32::MAX), large];
    let expected = Value::Array(vec![Value::Int32(i32::MAX), Value::Int64(large)]);
    assert_eq!(winqt::member(large, &ids).get("memberIds"), Some(&expected));
    let doc = winqt::mchatlogs(&ids, &ids);
    assert_eq!(doc.get("chatIds"), Some(&expected));
    assert_eq!(doc.get("sinces"), Some(&expected));
}
