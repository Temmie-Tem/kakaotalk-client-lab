mod common;
#[path = "common/session.rs"]
mod harness;
#[path = "../examples/live/state.rs"]
mod state;

use std::io::{Read, Write};
use std::sync::LazyLock;

use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, Attachment, Bot, Push};
use loco::{Header, Packet};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;

const CHAT: i64 = 1_111_111_111_111_111;
const BOT: i64 = 555_555_555;
const BY: i64 = 123_456_789;
static BOTS: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_bot.json")).unwrap()
});
static POLL: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_poll.json")).unwrap()
});

fn wire(fixture: &Json, i: usize) -> Vec<u8> {
    let hex = fixture["vectors"][i]["hex"].as_str().unwrap();
    (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

fn push(fixture: &Json, i: usize) -> Push {
    let bytes = wire(fixture, i);
    let header = Header::parse(&bytes, 0).unwrap();
    let body = bytes[loco::frame::HEADER_SIZE..].to_vec();
    assert_eq!(body.len(), header.body_len as usize);
    Push::from_packet(&Packet { header, body }).unwrap()
}

#[test]
fn bot_pushes_and_both_member_frames() {
    let Push::Bots { chat_id: CHAT, bots, author_id: BY, revision } = push(&BOTS, 0)
        else { panic!("expected bots") };
    assert_eq!(bots, [Bot { pid: BOT, uid: BY }]);
    let Push::Bots { bots, revision: next, .. } = push(&BOTS, 7) else { panic!("removed") };
    assert!(bots.is_empty() && next > revision);
    for (index, id) in [(1, 120), (4, 121)] {
        let packet = Packet::request(id, "MEMBER", winqt::member_request(CHAT, &[BOT]).encode());
        assert_eq!(packet.encode(0).unwrap(), wire(&BOTS, index));
    }
    for i in [3, 8] {
        let Push::BotChanged { chat_id: CHAT, added, bot, by, .. } = push(&BOTS, i)
            else { panic!("expected bot change") };
        assert_eq!(added, i == 3);
        assert_eq!((bot.user_id, bot.nick.as_str()), (BOT, "채팅봇"));
        assert_eq!((by.user_id, by.nick.as_str()), (BY, "상대"));
    }
    let Push::Msg(msg) = push(&BOTS, 6) else { panic!("bot welcome") };
    let mut log = msg.chat_log;
    assert!(log.is_bot_message());
    assert_eq!(log.author_id, BOT);
    let card = log.card().unwrap();
    assert_eq!(card.service.as_deref(), Some("chatbot"));
    assert!(card.summary().contains("안녕하세요"));
    assert!(!card.summary().contains("profile_id"));
    log.referer = 0;
    assert!(!log.is_bot_message());
    log.referer = 5;
    log.attachment = r#"{"C":{"bot":"cb"}}"#.into();
    assert!(!log.is_bot_message());
}

#[test]
fn unrelated_meta_is_preserved_and_malformed_bots_fail() {
    let body = |t| Document::new().push("meta", Value::Document(Document::new()
        .push("type", Value::Int32(t)).push("content", Value::String("{}".into()))));
    assert!(matches!(Push::parse("CHGMETA", body(20)), Ok(Push::Other { .. })));
    assert!(Push::parse("CHGMETA", body(21)).is_err());
}

#[test]
fn poll_card_and_notice() {
    let Push::ChatMeta { chat_id: CHAT, metas } = push(&POLL, 0) else { panic!("meta") };
    let summary = metas[0].summary();
    assert!(summary.contains("type=POLL subject=투표 closed_at=2026-12-20T16:00:00.000Z"));
    assert!(matches!(push(&POLL, 1), Push::Notice { chat_id: CHAT, .. }));
    let Push::Msg(msg) = push(&POLL, 2) else { panic!("poll") };
    let attachment = msg.chat_log.parsed_attachment().unwrap();
    assert_eq!(attachment.summary(), "[투표] 투표 (복수선택) 1.항목1 2.항목2");
}

#[test]
fn poll_numeric_slots_empty_values_and_fallbacks() {
    let raw = r#"{"P":{"SID":"talk_vote"},"TID":"voteactive_other","C":{
        "hd":{"txt":"Lunch"},"option_txt_10":{"txt":"last"},
        "option_txt_02":{"txt":"  "},"option_txt_3":{"txt":"first"},
        "option_rank_3":{"txt":"9"},"options_04":{},"option_txt_05":{},
        "option_txt_06":{"txt":"https://example.test/a?private"}}}"#;
    assert_eq!(Attachment::parse(100, raw, "").unwrap().summary(),
        "[투표] Lunch 9.first 6.example.test/a 10.last");
    assert!(!Attachment::parse(100, &raw.replace("talk_vote","other"), "").unwrap()
        .summary().starts_with("[투표]"));
}

#[derive(Clone)]
struct Playback;

impl Scenario for Playback {
    fn serve<S: Read + Write>(self, mut stream: StreamOwned<ServerConnection, S>) {
        request(&mut stream, 2, "LOGINLIST");
        stream.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        for i in [0, 3, 3] {
            stream.write_all(&wire(&BOTS, i)).unwrap();
        }
        stream.flush().unwrap();
        assert_eq!(request(&mut stream, 3, "MEMBER"), winqt::member_request(CHAT, &[BOT]));
        let mut reply = wire(&BOTS, 2);
        reply[..4].copy_from_slice(&3u32.to_le_bytes());
        stream.write_all(&reply).unwrap();
        for i in [6, 7, 8, 0] {
            stream.write_all(&wire(&BOTS, i)).unwrap();
        }
        stream.flush().unwrap();
        exchange(&mut stream, 4, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        for i in [0, 3, 3, 6, 7, 8, 0] {
            assert_eq!(session.next_event(common::TIMEOUT).unwrap(), Some(push(&BOTS, i)));
            if i == 6 {
                assert_eq!(session.sync_state().bots[&CHAT].bots, [Bot { pid: BOT, uid: BY }]);
            }
        }
        assert!(session.sync_state().bots[&CHAT].bots.is_empty());
        session.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn one_lookup_for_duplicate_add_and_revisioned_removal_survives_reload() {
    let mut cfg = SessionConfig::new(WIN_QT, 42, "dummy".into(), "dummy".into());
    cfg.post_login = false;
    let synced = run_session(cfg, Playback);
    let path = state::path_for(&std::env::temp_dir().join(format!("bots-{}", std::process::id())));
    state::save(&path, 42, &synced).unwrap();
    assert_eq!(state::load(&path, 42).unwrap(), synced);
    std::fs::remove_file(path).unwrap();
}
