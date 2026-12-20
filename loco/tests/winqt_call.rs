#[path = "common/frame.rs"]
mod wire;

use loco::winqt::{CallEvent, CallKind, Push, ReplySource};
use serde_json::Value as Json;
use wire::round_trip;

#[test]
fn invite_and_canceled_are_notices_without_server_or_token_data() {
    let fixture: Json = serde_json::from_str(include_str!("../vectors/winqt_call.json")).unwrap();
    let rows = fixture["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, kind) in rows.iter().zip([CallKind::Invite, CallKind::Canceled]) {
        let (packet, _) = round_trip(row, "S>C", "MSG");
        let Push::Msg(msg) = Push::from_packet(&packet).unwrap() else {
            panic!("expected MSG")
        };
        let mut log = msg.chat_log;
        assert_eq!(log.kind, 51);
        assert_eq!(log.message, log.attachment);
        assert!(ReplySource::from_log(&log).is_err());
        let event = log.call_event().unwrap();
        assert_eq!(event.kind, kind);
        assert_eq!(event.call_id, "999999999999999999");
        assert_eq!(event.duration, 0);
        let debug = format!("{event:?} {log:?}");
        for private in ["cdrToken", "XXXX", "csIP", "multiPort"] {
            assert!(!debug.contains(private));
        }
        log.message.clear();
        assert_eq!(log.call_event(), Some(event));
        log.kind = 1;
        assert_eq!(log.call_event(), None);
    }
}

#[test]
fn unknown_kind_preserves_string_id_and_duration() {
    let event = CallEvent::parse(r#"{"type":"other","callId":"001","duration":42}"#).unwrap();
    assert_eq!(event.kind, CallKind::Other("other".into()));
    assert_eq!(event.call_id, "001");
    assert_eq!(event.duration, 42);
    for invalid in [r#"{"type":"invite"}"#, r#"{"callId":"1"}"#, r#"{"type":"invite","callId":1}"#] {
        assert!(CallEvent::parse(invalid).is_err());
    }
}
