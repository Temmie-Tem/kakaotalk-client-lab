mod common;
#[path = "common/session.rs"]
mod harness;
#[path = "../examples/live/state.rs"]
mod state;

use std::io::{Read, Write};
use std::sync::LazyLock;
use std::time::Duration;

use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{ChatKind, Delays, MsgIdCounter, Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, Attachment, ChatLogInfo, CommentScope, OpenMember, Push};
use loco::{Header, Packet};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;

const OM: i64 = 33_333_333_333_333_333;
const OD: i64 = 44_444_444_444_444_444;
const DIRECT: i64 = 111_111_111_111_111;
const HOST: i64 = 987_654_321;
const GROUP_USER: i64 = 7_777_777_777_777_777_777;
const PROFILE_USER: i64 = 8_888_888_888_888_888_888;
const LI: i32 = 111_111_111;
const PLI: i32 = 222_222_222;
const MSG: i32 = 813_427_154;
const JOIN: i64 = 4_000_034_392_333_015_041;
const MENTION: i64 = 4_000_037_686_732_314_626;
const PARENT: i64 = 4_000_038_206_095_249_409;
const TARGET: i64 = 4_000_038_896_109_541_377;
const BOTH: i64 = 4_000_040_056_857_055_233;
const OD_JOIN: i64 = 4_000_044_525_535_645_697;
const DM: i64 = 4_000_044_527_112_704_001;

static DATA: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_openchat2.json")).unwrap()
});

fn wire(i: usize) -> Vec<u8> {
    let hex = DATA["vectors"][i]["hex"].as_str().unwrap();
    (0..hex.len()).step_by(2)
        .map(|n| u8::from_str_radix(&hex[n..n+2], 16).unwrap()).collect()
}

// Row 66 contains SYNCMSG, a second SYNCMSG, and MEMBER in one buffer.
fn packets(i: usize) -> Vec<Packet> {
    let bytes = wire(i);
    let mut rest = bytes.as_slice();
    let mut packets = vec![];
    while !rest.is_empty() {
        let header = Header::parse(rest, 0).unwrap();
        let n = loco::frame::HEADER_SIZE + header.body_len as usize;
        let body = Document::decode(&rest[loco::frame::HEADER_SIZE..n]).unwrap().encode();
        let packet = Packet { header, body };
        assert_eq!(packet.encode(0).unwrap(), &rest[..n]);
        packets.push(packet);
        rest = &rest[n..];
    }
    let row = &DATA["vectors"][i];
    assert_eq!(row["packet_id"], packets[0].header.packet_id);
    assert_eq!(row["method"], packets[0].header.method);
    packets
}

fn doc(i: usize) -> Document {
    Document::decode(&packets(i)[0].body).unwrap()
}

fn push(i: usize) -> Push {
    Push::from_packet(&packets(i)[0]).unwrap()
}

fn message(i: usize) -> winqt::ChatLog {
    let Push::Msg(msg) = push(i) else { panic!("row {i}") };
    msg.chat_log
}

#[test]
fn all_packets_round_trip_and_all_client_requests_match_exact_bytes() {
    let rows = DATA["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 87);
    let mut counts = [0, 0];
    for (i, row) in rows.iter().enumerate() {
        let packets = packets(i);
        if row["dir"] == "S>C" {
            counts[1] += packets.len();
            for packet in packets {
                assert_eq!(loco::reply_status(&packet), Ok(0));
                let body = Document::decode(&packet.body).unwrap();
                match packet.header.method.as_str() {
                    "SYNCMSG" => { winqt::SyncMsgReply::parse(&body).unwrap(); }
                    "WRITE" => { winqt::WriteReply::parse(&body).unwrap(); }
                    "CHATONROOM" => { winqt::ChatOnRoomReply::parse(&body).unwrap(); }
                    "JOININFO" => { winqt::JoinInfoReply::parse(&body).unwrap(); }
                    "JOINLINK" => { winqt::JoinLinkReply::parse(&body).unwrap(); }
                    "MEMBER" => {
                        let Some(Value::Array(rows)) = body.get("members") else { panic!() };
                        for member in rows {
                            let Value::Document(member) = member else { panic!() };
                            OpenMember::parse(member).unwrap();
                        }
                    }
                    "NOTIREAD" | "ACTION" => assert_eq!(body, status(0)),
                    _ => assert!(!matches!(Push::from_packet(&packet).unwrap(), Push::Other { .. })),
                }
            }
            continue;
        }
        counts[0] += packets.len();
        let mut rebuilt = Vec::new();
        for packet in packets {
            let id = packet.header.packet_id;
            let (method, body) = match id {
                14 => ("ACTION", winqt::action(DIRECT, 1)),
                55 | 85 => ("MEMBER", winqt::member(OM, &[GROUP_USER])),
                56 => ("NOTIREAD", winqt::notiread_open(OM, LI, JOIN)),
                58 => ("SYNCMSG", winqt::syncmsg(OM, 1, 4_000_033_737_727_037_441, JOIN)),
                60 => ("NOTIREAD", winqt::notiread_open(OM, LI, MENTION)),
                62 | 64..=67 => ("ACTION", winqt::action_open(OM, LI)),
                63 => ("SYNCMSG", winqt::syncmsg(OM, 1, JOIN, MENTION)),
                68 => ("WRITE", winqt::write_mention(OM, GROUP_USER, "오픈닉넴", " hi", MSG)),
                69 => ("NOTIREAD", winqt::notiread_open(OM, LI, PARENT)),
                70 => ("SYNCMSG", winqt::syncmsg(OM, 1, MENTION, PARENT)),
                71 => ("NOTIREAD", winqt::notiread_open(OM, LI, 4_000_038_778_929_076_225)),
                73 => ("NOTIREAD", winqt::notiread_open(OM, LI, TARGET)),
                74 => ("SYNCMSG", winqt::syncmsg(OM, 2, PARENT, TARGET)),
                77 => ("WRITE", winqt::write_comment(OM, PARENT, "pc comment", CommentScope::ThreadOnly, MSG+1)),
                78 => ("WRITE", winqt::write_comment(OM, PARENT, "pc comment both", CommentScope::AlsoInRoom, MSG+2)),
                79 => ("NOTIREAD", winqt::notiread_open(OM, LI, BOTH)),
                80 => ("SYNCMSG", winqt::syncmsg(OM, 2, TARGET, BOTH)),
                81 => ("REWRITES", winqt::rewrites(OM, LI, &[ChatLogInfo { log_id: TARGET, kind: 25 }]).unwrap()),
                86 => ("JOININFO", winqt::joininfo(PLI)),
                87 => ("JOINLINK", winqt::joinlink(PLI, 1)),
                88 => ("MEMBER", winqt::member(OD, &[PROFILE_USER])),
                89 => ("CHATONROOM", winqt::chatonroom_open(OD, 1_797_779_666, 1_797_779_666)),
                90 => ("NOTIREAD", winqt::notiread_open(OD, PLI, OD_JOIN)),
                91 | 92 => ("SYNCMSG", winqt::syncmsg(OD, 1, 0, OD_JOIN)),
                93 => ("MEMBER", winqt::member(OD, &[HOST])),
                94 => ("WRITE", winqt::write(OD, "dm hello", MSG+3)),
                95 | 96 => ("SYNCMSG", winqt::syncmsg(OD, 0, OD_JOIN, OD_JOIN)),
                97 => ("NOTIREAD", winqt::notiread_open(OD, PLI, DM)),
                98 | 99 => ("SYNCMSG", winqt::syncmsg(OD, 1, OD_JOIN, DM)),
                _ => panic!("unexpected request {id}"),
            };
            rebuilt.extend(frame(id, method, body));
        }
        assert_eq!(rebuilt, wire(i), "row {i}");
    }
    assert_eq!(counts, [37, 52]);
}

#[test]
fn mentions_preserve_character_counts_whitespace_and_user_identity() {
    let log = message(8);
    assert!(log.mentions(HOST));
    assert!(!log.mentions(GROUP_USER));
    let Some(Attachment::Text { mentions, .. }) = log.parsed_attachment() else { panic!() };
    assert_eq!(mentions, [winqt::Mention { at: vec![1], len: 3, user_id: HOST }]);
    let body = winqt::write_mention(OM, HOST, "한🦀", " @한🦀", MSG);
    assert_eq!(body.get("msg"), Some(&Value::String("@한🦀  @한🦀".into())));
    assert_eq!(body.get("extra"), Some(&Value::String(
        r#"{"mentions":[{"at":[1,2],"len":2,"user_id":987654321}]}"#.into())));
}

#[test]
fn comments_keep_supplement_and_sticker_metadata() {
    for i in [32, 37] {
        let log = message(i);
        assert_eq!((log.scope, log.thread_id), (3, Some(PARENT)));
        assert_eq!(log.supplement.as_deref(), Some(r#"{"scope":3,"threadId":4000038206095249409}"#));
    }
    let log = message(37);
    let sticker = log.emoticon().unwrap();
    assert_eq!((sticker.width, sticker.height, sticker.xcon_version), (Some(300), Some(540), Some(1)));
    assert_eq!(sticker.kid.unwrap(), [61]);
    assert!(log.parsed_attachment().unwrap().summary().contains("300×540"));
    let log = message(84);
    assert_eq!(log.emoticon().unwrap().kid.unwrap(), [1393]);
    let view = log.parsed_attachment().unwrap();
    assert!(view.summary().contains("DM hi") && view.summary().contains("4415471.emot_001.webp"));
    assert!(matches!(view, Attachment::Emoticon { .. }));
}

#[test]
fn blind_feed_distinguishes_announcement_from_original() {
    let reply = winqt::RewritesReply::parse(&doc(51)).unwrap();
    assert_eq!(reply.cover_type, "openchat_blind");
    assert!(!reply.hidden);
    assert_eq!(reply.log_id, TARGET);
    assert_ne!(reply.chat_log.log_id, TARGET);
    assert_eq!(reply.chat_log_infos, [ChatLogInfo { log_id: TARGET, kind: 25 }]);
    assert_eq!(push(51), Push::parse("FEED", doc(51)).unwrap());
    assert!(winqt::rewrites(OM, LI, &[]).is_err());
    assert!(winqt::rewrites(OM, LI, &vec![reply.chat_log_infos[0].clone(); 31]).is_err());
    assert!(winqt::RewritesReply::parse(&doc(0)).is_err());
}

#[test]
fn profiles_and_join_metadata_are_link_local() {
    let Push::SyncLinkPf(change) = push(53) else { panic!() };
    assert_eq!((change.chat_id, change.link_id), (OM, LI.into()));
    assert_eq!(change.direct_chat, None);
    assert_eq!(change.olu.opt, Some(1_797_779_486));
    let member = change.olu.member;
    assert_eq!((member.user_id, member.mt, member.ptp, member.pli), (GROUP_USER, Some(2), Some(16), Some(PLI.into())));
    let reply = doc(55);
    let Some(Value::Array(rows)) = reply.get("members") else { panic!() };
    let Value::Document(row) = &rows[0] else { panic!() };
    assert_eq!(OpenMember::parse(row).unwrap(), member);
    let info = winqt::JoinInfoReply::parse(&doc(57)).unwrap();
    assert_eq!((info.mcnt, info.rt, info.rc, info.uechk), (None, 0, 0, false));
    assert_eq!((info.ol.link_type, info.ol.link_id, info.ol.pa), (1, PLI.into(), None));
    assert_eq!(info.ol.oc.as_ref().unwrap().t, 1);
    assert_eq!(info.ol.oc.as_ref().unwrap().description, "");
    assert!(info.ol.op.as_ref().unwrap().tags.is_none());
    let joined = winqt::JoinLinkReply::parse(&doc(59)).unwrap();
    assert!(info.ol == joined.ol);
    assert_eq!(joined.chat_id, OD);
    assert_eq!(joined.olu.member.user_id, HOST);
    assert_eq!(joined.members, [joined.ol.host]);
    assert_eq!(joined.member_watermarks, [(PROFILE_USER, OD_JOIN-1), (HOST, OD_JOIN)]);
    assert_eq!(winqt::SyncMsgReply::parse(&doc(68)).unwrap().link_id, Some(PLI.into()));
    let Push::Msg(msg) = push(84) else { panic!() };
    assert_eq!((msg.chat_id, msg.link_id), (OD, Some(PLI.into())));
}

fn playback(s: &mut (impl Read + Write), id: u32, i: usize) {
    let method = &packets(i)[0].header.method;
    assert_eq!(request(s, id, method), doc(i));
    s.write_all(&frame(id, method, doc(i+1))).unwrap();
    s.flush().unwrap();
}

fn config() -> SessionConfig {
    let mut cfg = SessionConfig::new(WIN_QT, HOST, "dummy".into(), "dummy".into());
    cfg.post_login = false;
    cfg.delays = Delays::ZERO;
    cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(MSG).unwrap());
    cfg.write_limits.min_interval = Duration::ZERO;
    cfg
}

#[derive(Clone)]
struct Group;

impl Scenario for Group {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        let room = Document::new().push("c", Value::Int64(OM)).push("t", Value::String("OM".into()))
            .push("li", Value::Int64(LI.into())).push("ll", Value::Int64(JOIN));
        let login = status(0).push("chatDatas", Value::Array(vec![Value::Document(room)]));
        s.write_all(&frame(2, "LOGINLIST", login)).unwrap();
        playback(&mut s, 3, 85);
        exchange(&mut s, 4, "CHATONROOM", winqt::chatonroom_open(OM, 0, 0));
        playback(&mut s, 5, 3);
        for (n, i) in [11, 15, 17, 19, 21, 23, 25].into_iter().enumerate() {
            playback(&mut s, n as u32 + 6, i);
        }
        let own = status(0).push("type", Value::Int32(2)).push("chatId", Value::Int64(OM))
            .push("logId", Value::Int64(PARENT)).push("revision", Value::Int64(1))
            .push("content", Value::String(r#"{"rx":[]}"#.into()))
            .push("extra", Value::String(r#"{"myRx":[{"k":2,"o":"own"}]}"#.into()));
        s.write_all(&frame(1000, "CHGLOGMETA", own)).unwrap();
        for i in [29, 30, 32, 37] { s.write_all(&wire(i)).unwrap(); }
        s.flush().unwrap();
        // Read replies may be interleaved with the next message.
        playback(&mut s, 13, 33);
        playback(&mut s, 14, 38);
        playback(&mut s, 15, 42);
        playback(&mut s, 16, 44);
        playback(&mut s, 17, 46);
        s.write_all(&frame(1001, "FEED", doc(51))).unwrap();
        for i in [52, 53] { s.write_all(&wire(i)).unwrap(); }
        s.flush().unwrap();
        playback(&mut s, 18, 54);
        exchange(&mut s, 19, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let next = |s: &mut Session<S>| s.next_event(common::TIMEOUT).unwrap().unwrap();
        session.typing(DIRECT).unwrap();
        session.open_room(OM).unwrap();
        for _ in 0..4 { session.typing(OM).unwrap(); }
        session.send_mention(OM, GROUP_USER, "오픈닉넴", " hi").unwrap();
        assert!(session.sync_state().recent_logs.get(OM, PARENT).unwrap().mentions(GROUP_USER));
        assert!(matches!(next(session), Push::Reactions { mine: Some(_), .. }));
        for i in [29, 30] {
            let Push::Reactions { mine, link_id, .. } = next(session) else { panic!() };
            assert_eq!((mine, link_id), (None, Some(LI.into())));
            let rx = session.sync_state().recent_logs.reactions(OM, PARENT).unwrap();
            assert_eq!(rx.mine.as_ref().unwrap()[0].item, "own");
            assert_eq!(rx.reactions.is_empty(), i == 30);
        }
        for i in [32, 37] { assert_eq!(next(session), push(i)); }
        let only = session.send_comment(OM, PARENT, "pc comment", CommentScope::ThreadOnly).unwrap();
        let log = session.sync_state().recent_logs.get(OM, only.log_id).unwrap();
        assert_eq!((log.scope, log.thread_id), (2, Some(PARENT)));
        assert_eq!(session.sync_state().read_position(OM), TARGET);
        session.send_comment(OM, PARENT, "pc comment both", CommentScope::AlsoInRoom).unwrap();
        assert_eq!(session.sync_state().read_position(OM), BOTH);
        assert_eq!(next(session), push(51));
        assert!(session.sync_state().is_hidden(OM, TARGET));
        assert!(!session.sync_state().is_hidden(OD, TARGET));
        assert_eq!(session.sync_state().recent_logs.get(OM, TARGET), Some(&message(37)));
        for (i, ptp, pli) in [(52, 1, None), (53, 16, Some(PLI.into()))] {
            assert_eq!(next(session), push(i));
            let user = &session.sync_state().member(OM, GROUP_USER).unwrap().profile;
            assert_eq!((user.nickname.as_str(), user.mt, user.ptp, user.pli), ("상대", Some(2), Some(ptp), pli));
            assert_eq!(session.link_id(OM), Some(LI.into()));
        }
        session.send_request("MEMBER", doc(54)).unwrap();
        session.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn group_typing_receipts_reactions_and_persistent_hidden_set() {
    let synced = run_session(config(), Group);
    let path = state::path_for(&std::env::temp_dir().join(format!("oc2-{}", std::process::id())));
    state::save(&path, HOST, &synced).unwrap();
    assert_eq!(state::load(&path, HOST).unwrap(), synced);
    std::fs::remove_file(path).unwrap();
}

#[derive(Clone)]
struct OpenDirect;

impl Scenario for OpenDirect {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        for (id, i) in [(3, 56), (4, 58), (5, 60), (6, 62), (7, 64)] {
            playback(&mut s, id, i);
        }
        assert_eq!(request(&mut s, 8, "SYNCMSG"), doc(66));
        s.write_all(&frame(8, "SYNCMSG", doc(68))).unwrap();
        exchange(&mut s, 9, "ACTION", winqt::action_open(OD, PLI));
        s.write_all(&wire(84)).unwrap();
        s.flush().unwrap();
        exchange(&mut s, 10, "NOTIREAD", winqt::notiread_open(OD, PLI, message(84).log_id));
        exchange(&mut s, 11, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        session.send_request("JOININFO", winqt::joininfo(PLI)).unwrap();
        session.send_request("JOINLINK", winqt::joinlink(PLI, 1)).unwrap();
        assert_eq!(session.chat_kind(OD), Some(ChatKind::OpenDirect));
        assert_eq!(session.link_id(OD), Some(PLI.into()));
        assert_eq!(session.sync_state().nickname(OD, HOST), Some("호스트"));
        assert_eq!(session.sync_state().nickname(OD, PROFILE_USER), Some("상대"));
        assert!(session.sync_state().member(OD, GROUP_USER).is_none());
        session.send_request("MEMBER", winqt::member(OD, &[PROFILE_USER])).unwrap();
        session.open_room(OD).unwrap();
        session.typing(OD).unwrap();
        assert_eq!(session.next_event(common::TIMEOUT).unwrap(), Some(push(84)));
        session.send_request("PING", winqt::ping()).unwrap();
        assert_eq!(session.sync_state().read_position(OD), message(84).log_id);
    }
}

#[test]
fn open_direct_keeps_profile_link_through_open_sync_and_message() {
    run_session(config(), OpenDirect);
}

#[test]
fn supplement_can_fill_missing_fields_without_overriding_bson() {
    let row = Document::new().push("chatId", Value::Int64(OM))
        .push("logId", Value::Int64(TARGET)).push("type", Value::Int32(1))
        .push("supplement", Value::String(message(32).supplement.unwrap()));
    let log = winqt::ChatLog::parse(&row).unwrap();
    assert_eq!((log.scope, log.thread_id), (3, Some(PARENT)));
    let row = row.push("threadId", Value::Int64(MENTION)).push("scope", Value::Int32(2));
    let log = winqt::ChatLog::parse(&row).unwrap();
    assert_eq!((log.scope, log.thread_id), (2, Some(MENTION)));
}

#[derive(Clone)]
struct History;

impl Scenario for History {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        s.write_all(&wire(53)).unwrap();
        s.write_all(&wire(52)).unwrap();
        s.flush().unwrap();
        assert_eq!(request(&mut s, 3, "MCHATLOGS"), winqt::mchatlogs(&[OM], &[0]));
        // A blind feed can precede its original in a history page.
        let logs = [51, 37].map(|i| doc(i).get("chatLog").unwrap().clone());
        let page = status(0).push("chatLogs", Value::Array(logs.into()));
        s.write_all(&frame(3, "MCHATLOGS", page)).unwrap();
        s.write_all(&wire(37)).unwrap();
        let feed = serde_json::json!({
            "feedType": 26, "coverType": "openchat_blind", "logId": PARENT, "hidden": false,
            "chatLogInfos": [{"logId": PARENT, "type": 1}, {"logId": MENTION, "type": 1}]
        });
        let log = Document::new().push("logId", Value::Int64(BOTH+1)).push("type", Value::Int32(0))
            .push("message", Value::String(feed.to_string()));
        let envelope = status(0).push("chatId", Value::Int64(OM)).push("chatLog", Value::Document(log));
        s.write_all(&frame(1002, "MSG", envelope)).unwrap();
        s.flush().unwrap();
        exchange(&mut s, 4, "PING", winqt::ping());
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        for i in [53, 52] {
            assert_eq!(session.next_event(common::TIMEOUT).unwrap(), Some(push(i)));
        }
        let profile = &session.sync_state().member(OM, GROUP_USER).unwrap().profile;
        assert_eq!((profile.ptp, profile.pli), (Some(1), None));
        session.send_request("MCHATLOGS", winqt::mchatlogs(&[OM], &[0])).unwrap();
        assert!(session.sync_state().is_hidden(OM, TARGET));
        assert_eq!(session.next_event(common::TIMEOUT).unwrap(), Some(push(37)));
        assert!(session.sync_state().is_hidden(OM, TARGET));
        assert!(!session.sync_state().recent_logs.get(OM, TARGET).unwrap().is_deleted());
        assert!(matches!(session.next_event(common::TIMEOUT).unwrap(), Some(Push::Hidden(_))));
        for id in [PARENT, MENTION, TARGET] {
            assert!(session.sync_state().is_hidden(OM, id));
            assert!(!session.sync_state().is_hidden(OD, id));
        }
        session.send_request("PING", winqt::ping()).unwrap();
    }
}

#[test]
fn history_cover_survives_redelivery_and_profile_change_clears_pli() {
    run_session(config(), History);
}
