mod common;
#[path = "common/session.rs"]
mod harness;
use loco::state;

use std::io::{Read, Write};
use std::sync::LazyLock;

use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{ChatKind, Delays, MsgIdCounter, Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, Push};
use loco::{Error, Header, Packet};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;

const CHAT: i64 = 33_333_333_333_333_333;
const HOST: i64 = 987_654_321;
const USER: i64 = 7_777_777_777_777_777_777;
const LINK: i32 = 111_111_111;
const TOKEN: i32 = 1_797_777_885;
const MSG: i32 = 813_427_153;
const COVER: &str = "https://open.kakaocdn.net/dn/XXXXXX/XXXXXXXXXX/XXXXXXXXXXXXXXXXXXXXXX/img.jpg";

static DATA: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_openchat.json")).unwrap()
});

fn wire(i: usize) -> Vec<u8> {
    let hex = DATA["vectors"][i]["hex"].as_str().unwrap();
    (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i+2], 16).unwrap()).collect()
}

fn packet(i: usize) -> Packet {
    let bytes = wire(i);
    let header = Header::parse(&bytes, 0).unwrap();
    let body = bytes[loco::frame::HEADER_SIZE..].to_vec();
    assert_eq!(body.len(), header.body_len as usize);
    Packet { header, body }
}

fn doc(i: usize) -> Document {
    Document::decode(&packet(i).body).unwrap()
}

fn push(i: usize) -> Push {
    Push::from_packet(&packet(i)).unwrap()
}

#[test]
fn every_client_frame_matches_including_widths_order_and_header() {
    let settings = winqt::LinkSettings {
        category_id: 3, description: "", friends_nickname_duplicable: true,
        cover_url: COVER, name: "loco test", searchable: false,
    };
    let update = winqt::LinkUpdate {
        ac: true, disabled_auto_hide: true, disabled_staff_all_mention: true,
        guest_url_access: true, gvr: true, link_writable: true, member_limit: 100,
        entry_code: "abc123",
    };
    let vectors = DATA["vectors"].as_array().unwrap();
    assert_eq!(vectors.len(), 55);
    for (i, row) in vectors.iter().enumerate() {
        if row["dir"] != "C>S" { continue; }
        let (method, body) = match i {
            0 => ("CREATELINK", winqt::createlink(&settings, true, 1, 1_797_800_059)),
            2 => ("MCHATLOGS", winqt::mchatlogs(&[CHAT], &[0])),
            4 | 43 => ("CHATONROOM", winqt::chatonroom_open(CHAT, TOKEN, TOKEN)),
            6 | 17 | 22 | 26 | 32 | 45 | 53 => {
                let watermark = match i {
                    6 => 4_000_029_585_654_026_586,
                    17 => 4_000_031_237_477_257_217,
                    22 => 4_000_031_323_461_441_537,
                    26 => 4_000_031_408_303_822_849,
                    32 => 4_000_031_653_630_470_048,
                    45 => 4_000_033_737_727_037_441,
                    53 => 4_000_034_392_333_015_041,
                    _ => unreachable!(),
                };
                ("NOTIREAD", winqt::notiread_open(CHAT, LINK, watermark))
            }
            8 => ("UPDATELINK", winqt::updatelink(LINK, &settings, &update)),
            11 | 37 | 39 | 51 => ("MEMBER", winqt::member(CHAT, &[USER])),
            13 => ("ACTION", winqt::action_open(CHAT, LINK)),
            15 => ("WRITE", winqt::write(CHAT, "host hello", MSG)),
            28 => ("SETMEMTYPE", winqt::setmemtype(CHAT, LINK, &[(USER, 4)])),
            41 => ("KICKMEM", winqt::kickmem(CHAT, LINK, USER, false)),
            48 => ("KLDELITEM", winqt::kldelitem(CHAT, USER, LINK)),
            _ => panic!("unexpected request {i}"),
        };
        let id = row["packet_id"].as_u64().unwrap() as u32;
        assert_eq!(frame(id, method, body), wire(i), "frame {i} {method}");
    }
}

#[test]
fn open_links_and_host_replies() {
    let created = winqt::OpenLink::from_reply(&doc(1)).unwrap();
    assert_eq!((created.link_id, created.link_type, created.otk), (LINK.into(), 2, TOKEN));
    assert_eq!((created.name.as_str(), created.cover_url.as_str()), ("loco test", COVER));
    assert_eq!(created.invite_url, "https://open.kakao.com/o/XXXXXXXX");
    assert_eq!((created.host.user_id, created.host.mt, created.host.ptp), (HOST, Some(1), Some(1)));
    assert_eq!(created.host.nickname, "호스트");
    assert_eq!((created.host_opt, created.member_limit, created.pv), (Some(TOKEN), Some(100), i64::MAX));
    assert!(!created.searchable && created.entry_code.is_none());
    let update = winqt::OpenLink::from_reply(&doc(9)).unwrap();
    assert_eq!(update.entry_code.as_deref(), Some("abc123"));
    assert_ne!(update.otk, created.otk);
    assert_eq!(update.host_opt, created.host_opt);

    let roles = winqt::SetMemTypeReply::parse(&doc(29)).unwrap();
    assert_eq!(roles.link_id, i64::from(LINK));
    assert_eq!(roles.pvs, [i64::MAX]);
    assert_eq!(roles.otk, None);
    assert_eq!(roles.feed.chat_log.author_id, HOST);
    assert_eq!(roles.feed.members[0].user_id, USER);
    assert_eq!(roles.feed.members[0].mt, Some(4));
    assert_eq!(winqt::KickMemReply::parse(&doc(42)).unwrap().kid, USER);
    assert_eq!(winqt::KlDelItemReply::parse(&doc(49)).unwrap().err_msg, None);
    assert_eq!(winqt::KlDelItemReply::parse(&status(-1)), Err(Error::Status(-1)));
}

#[test]
fn malformed_or_inconsistent_members_fail() {
    let raw = doc(29);
    let mut reply = status(0).push("c", Value::Int64(CHAT))
        .push("li", Value::Int64(LINK.into())).push("mts", Value::Array(vec![]));
    for key in ["chatLog", "mids", "pvs"] {
        reply = reply.push(key, raw.get(key).unwrap().clone());
    }
    assert!(winqt::SetMemTypeReply::parse(&reply).is_err());
    let kick = status(0).push("chatId", Value::Int64(CHAT)).push("kid", Value::Int64(HOST))
        .push("chatLog", doc(42).get("chatLog").unwrap().clone());
    assert!(winqt::KickMemReply::parse(&kick).is_err());
    assert!(Push::parse("NEWMEM", doc(35)).is_err());
    assert!(Push::parse("DELMEM", doc(10)).is_err());
    assert!(winqt::OpenLink::from_reply(&status(-1)).is_err());
}

#[test]
fn incoming_messages_and_activity() {
    for i in [20, 24, 31, 34] {
        let Push::SyncAction(a) = push(i) else { panic!("activity") };
        assert_eq!((a.chat_id, a.user_id, a.kind), (CHAT, USER, 1));
        assert!(a.log_id > 0);
    }
    for i in [21, 25] {
        let Push::Msg(m) = push(i) else { panic!("message") };
        assert_eq!(m.author_nickname.as_deref(), Some("상대"));
        assert_eq!((m.noti_read, m.link_id), (Some(true), Some(LINK.into())));
        assert_eq!(m.chat_log.author_id, USER);
        if i == 25 {
            assert_eq!(m.chat_log.kind, 12);
            assert_eq!(m.chat_log.emoticon().unwrap().path, "2221613.emot_001.png");
            assert!(m.chat_log.parsed_attachment().unwrap().summary().contains("2221613.emot_001.png"));
        }
    }
    let kick = doc(42);
    assert_eq!(Push::parse("FEED", kick).unwrap(), push(42));
}

fn playback(s: &mut (impl Read + Write), id: u32, i: usize) {
    let method = packet(i).header.method;
    assert_eq!(request(s, id, &method), doc(i));
    s.write_all(&frame(id, &method, doc(i+1))).unwrap();
    s.flush().unwrap();
}

fn config() -> SessionConfig {
    let mut cfg = SessionConfig::new(WIN_QT, HOST, "dummy".into(), "dummy".into());
    cfg.post_login = false;
    cfg.delays = Delays::ZERO;
    cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(MSG).unwrap());
    cfg
}

#[derive(Clone)]
struct Playback;

impl Scenario for Playback {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        s.flush().unwrap();
        // Synthetic local server only. Pair the captured chatRoom with its sibling ol.
        playback(&mut s, 3, 0);
        playback(&mut s, 4, 2);
        playback(&mut s, 5, 4);
        playback(&mut s, 6, 6);
        s.write_all(&wire(10)).unwrap();
        s.write_all(&wire(10)).unwrap();
        s.flush().unwrap();
        playback(&mut s, 7, 11);
        playback(&mut s, 8, 13);
        playback(&mut s, 9, 15);
        playback(&mut s, 10, 17);
        for i in [19, 20, 21] { s.write_all(&wire(i)).unwrap(); }
        s.flush().unwrap();
        playback(&mut s, 11, 22);
        s.write_all(&wire(24)).unwrap();
        s.write_all(&wire(25)).unwrap();
        s.flush().unwrap();
        playback(&mut s, 12, 26);
        playback(&mut s, 13, 28);
        for i in [35, 36] { s.write_all(&wire(i)).unwrap(); }
        s.flush().unwrap();
        playback(&mut s, 14, 37);
        playback(&mut s, 15, 41);
        playback(&mut s, 16, 43);
        playback(&mut s, 17, 45);
        playback(&mut s, 18, 48);
        s.write_all(&wire(50)).unwrap();
        s.flush().unwrap();
        playback(&mut s, 19, 51);
        exchange(&mut s, 20, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let next = |s: &mut Session<S>| s.next_event(common::TIMEOUT).unwrap().unwrap();
        session.send_request("CREATELINK", doc(0)).unwrap();
        assert_eq!(session.chat_kind(CHAT), Some(ChatKind::OpenMulti));
        assert_eq!(session.link_id(CHAT), Some(LINK.into()));
        session.send_request("MCHATLOGS", doc(2)).unwrap();
        assert_eq!(session.sync_state().member(CHAT, HOST).unwrap().profile.mt, Some(1));
        session.open_room(CHAT).unwrap();
        let first = next(session);
        assert_eq!(first, push(10));
        assert_eq!(next(session), first);
        session.send_text(CHAT, "host hello").unwrap();
        let profile = &session.sync_state().member(CHAT, USER).unwrap().profile;
        assert_eq!((profile.mt, profile.ptp), (Some(2), Some(1)));
        assert_eq!(next(session), push(19));
        let before = session.sync_state().clone();
        assert_eq!(next(session), push(20));
        assert_eq!(session.sync_state(), &before);
        for i in [21, 24, 25] { assert_eq!(next(session), push(i)); }
        // The peer still expects packet 13 next, with the captured promotion.
        for mt in [1, 3] {
            assert!(matches!(session.set_member_type(CHAT, USER, mt), Err(Error::Malformed(_))));
        }
        assert!(matches!(session.kick_member(CHAT, HOST), Err(Error::Malformed(_))));
        session.set_member_type(CHAT, USER, 4).unwrap();
        assert_eq!(next(session), push(29));
        assert_eq!(session.sync_state().member(CHAT, USER).unwrap().profile.mt, Some(4));
        assert_eq!(next(session), push(35));
        assert!(!session.sync_state().member(CHAT, USER).unwrap().active);
        assert_eq!(next(session), push(36));
        assert_eq!(session.sync_state().member(CHAT, USER).unwrap().profile.mt, None);
        assert_eq!(session.sync_state().nickname(CHAT, USER), Some("오픈닉"));
        let kid = session.kick_member(CHAT, USER).unwrap();
        assert_eq!(kid, USER);
        assert_eq!(next(session), push(42));
        let member = session.sync_state().member(CHAT, USER).unwrap();
        assert!(!member.active);
        assert_eq!(member.profile.ptp, Some(2));
        session.close_room(CHAT);
        session.open_room(CHAT).unwrap();
        session.unkick_member(CHAT, kid).unwrap();
        assert_eq!(next(session), push(50));
        assert_eq!(session.set_member_type(CHAT, USER, 4), Err(Error::RateLimited));
        session.send_request("PING", winqt::ping()).unwrap();
        let Push::MemberJoined(old) = first else { panic!("join") };
        let old = &old.members[0];
        assert_eq!(old.nickname, "상대");
        assert_eq!(session.sync_state().nickname(CHAT, old.user_id), Some("테오픈닉"));
        assert_eq!(session.sync_state().nickname(CHAT+1, USER), None);
        assert_eq!(session.sync_state().member(CHAT, USER).unwrap().profile.mt, Some(2));
    }
}

#[test]
fn session_looks_up_each_join_once_and_persists_current_identity() {
    let mut cfg = config();
    cfg.write_limits.min_interval = std::time::Duration::ZERO;
    cfg.write_limits.per_minute = 4; // One text plus three management writes.
    let synced = run_session(cfg, Playback);
    let path = state::path_for(&std::env::temp_dir().join(format!("om-{}", std::process::id())));
    state::save(&path, HOST, &synced).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("https://open.kakao.com"));
    assert_eq!(state::load(&path, HOST).unwrap(), synced);
    std::fs::remove_file(path).unwrap();
}

#[derive(Clone)]
struct LoginRooms;

impl Scenario for LoginRooms {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        let row = |id, kind: &str| Document::new()
            .push("c", Value::Int64(id)).push("t", Value::String(kind.into()));
        let chats = vec![
            Value::Document(row(CHAT, "OM").push("li", Value::Int64(LINK.into()))
                .push("o", Value::Int64(TOKEN.into()))
                .push("i", Value::Array(vec![Value::Int64(USER)]))),
            Value::Document(row(7, "DirectChat")),
            Value::Document(row(8, "MultiChat")),
            Value::Document(row(9, "PlusChat")),
        ];
        s.write_all(&frame(2, "LOGINLIST", status(0).push("chatDatas", Value::Array(chats)))).unwrap();
        s.flush().unwrap();
        exchange(&mut s, 3, "SETST", winqt::setst(1));
        assert_eq!(request(&mut s, 4, "MEMBER"), doc(11));
        assert_eq!(request(&mut s, 5, "GETTOKEN"), winqt::gettoken());
        // The first response of the pair must be merged even though GETTOKEN returns last.
        s.write_all(&frame(4, "MEMBER", doc(12))).unwrap();
        s.write_all(&frame(5, "GETTOKEN", status(0))).unwrap();
        s.flush().unwrap();
        assert_eq!(request(&mut s, 6, "BLSYNC"), winqt::blsync(1, 1));
        exchange(&mut s, 7, "MCHATLOGS", winqt::mchatlogs(&[CHAT, 7, 8, 9], &[0; 4]));
        playback(&mut s, 8, 4);
        playback(&mut s, 9, 6);
        request(&mut s, 10, "LCHATLIST");
        let extra = Document::new().push("chatId", Value::Int64(10))
            .push("type", Value::String("OM".into())).push("li", Value::Int32(42));
        let page = status(0).push("chatRooms", Value::Array(vec![Value::Document(extra)]));
        s.write_all(&frame(10, "LCHATLIST", page)).unwrap();
        s.flush().unwrap();
        exchange(&mut s, 11, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        assert_eq!(session.chat_kind(7), Some(ChatKind::Direct));
        assert_eq!(session.chat_kind(8), Some(ChatKind::Multi));
        assert_eq!(session.chat_kind(9), Some(ChatKind::Other("PlusChat".into())));
        assert_eq!(session.chat_kind(10), None);
        assert_eq!(session.sync_state().nickname(CHAT, USER), Some("상대"));
        session.open_room(CHAT).unwrap();
        assert!(session.sync_state().member(CHAT, HOST).unwrap().active);
        session.send_request("LCHATLIST", Document::new()).unwrap();
        assert_eq!(session.link_id(10), Some(42));
        assert_eq!(session.link_id(CHAT), Some(LINK.into()));
        session.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn login_and_partial_chat_lists_preserve_room_scopes_and_paired_member_reply() {
    let mut cfg = config();
    cfg.post_login = true;
    run_session(cfg, LoginRooms);
}

#[derive(Clone)]
struct LateLookup;

impl Scenario for LateLookup {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        s.flush().unwrap();
        // No type or link at login. CHATONROOM supplies t, then MSG supplies li.
        assert_eq!(request(&mut s, 3, "CHATONROOM"), winqt::chatonroom(CHAT, 0));
        s.write_all(&frame(3, "CHATONROOM", doc(5))).unwrap();
        s.write_all(&wire(10)).unwrap();
        s.flush().unwrap();
        assert_eq!(request(&mut s, 4, "MEMBER"), doc(11));
        for i in [21, 35, 36] { s.write_all(&wire(i)).unwrap(); }
        s.flush().unwrap();
        assert_eq!(request(&mut s, 5, "MEMBER"), doc(37));
        s.write_all(&frame(4, "MEMBER", doc(12))).unwrap();
        s.write_all(&wire(34)).unwrap();
        s.write_all(&frame(5, "MEMBER", doc(38))).unwrap();
        s.write_all(&wire(10)).unwrap();
        s.flush().unwrap();
        request(&mut s, 6, "MCHATLOGS");
        let old = doc(10).get("chatLog").unwrap().clone();
        let page = status(0).push("chatLogs", Value::Array(vec![old]));
        s.write_all(&frame(6, "MCHATLOGS", page)).unwrap();
        s.flush().unwrap();
        exchange(&mut s, 7, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        session.send_request("CHATONROOM", winqt::chatonroom(CHAT, 0)).unwrap();
        assert_eq!(session.chat_kind(CHAT), Some(ChatKind::OpenMulti));
        assert_eq!(session.link_id(CHAT), None);
        for i in [10, 21, 35, 36, 34] {
            assert_eq!(session.next_event(common::TIMEOUT).unwrap(), Some(push(i)));
        }
        assert_eq!(session.link_id(CHAT), Some(LINK.into()));
        let m = session.sync_state().member(CHAT, USER).unwrap();
        assert_eq!(m.profile.nickname, "오픈닉");
        assert_eq!(m.profile.ptp, None);
        assert_eq!(session.next_event(common::TIMEOUT).unwrap(), Some(push(10)));
        session.send_request("MCHATLOGS", doc(2)).unwrap();
        let m = session.sync_state().member(CHAT, USER).unwrap();
        assert_eq!(m.profile.nickname, "오픈닉");
        assert_eq!(m.profile.ptp, Some(2));
        session.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn stale_lookup_duplicate_and_history_cannot_undo_rejoin() {
    run_session(config(), LateLookup);
}
