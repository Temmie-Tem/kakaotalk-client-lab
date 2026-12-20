mod common;
#[path = "common/session.rs"]
mod harness;

use std::io::{Read, Write};
use std::sync::LazyLock;

use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{Delays, Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, Attachment, InfoLinkReply, JoinInfoReply, JoinLinkReply, Push, VoiceRoomMeta};
use loco::{Error, Header, Packet};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;

const CHAT: i64 = 33_333_333_333_333_333;
const ME: i64 = 987_654_321;
const PEER: i64 = 7_777_777_777_777_777_777;
const LINK: i32 = 111_111_111;
const TOKEN: i32 = 1_797_777_885;

static DATA: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_openchat3.json")).unwrap()
});

fn wire(i: usize) -> Vec<u8> {
    let hex = DATA["vectors"][i]["hex"].as_str().unwrap();
    (0..hex.len()).step_by(2)
        .map(|n| u8::from_str_radix(&hex[n..n+2], 16).unwrap()).collect()
}

fn packet(i: usize) -> Packet {
    let bytes = wire(i);
    let header = Header::parse(&bytes, 0).unwrap();
    let body = Document::decode(&bytes[loco::frame::HEADER_SIZE..]).unwrap().encode();
    let packet = Packet { header, body };
    assert_eq!(packet.encode(0).unwrap(), bytes);
    packet
}

fn doc(i: usize) -> Document {
    Document::decode(&packet(i).body).unwrap()
}

fn push(i: usize) -> Push {
    Push::from_packet(&packet(i)).unwrap()
}

fn message(i: usize) -> winqt::MsgPush {
    let Push::Msg(msg) = push(i) else { panic!("MSG {i}") };
    msg
}

#[test]
fn round_trip_all_frames_and_rebuild_client_packets() {
    let rows = DATA["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 47);
    for (i, row) in rows.iter().enumerate() {
        let p = packet(i);
        assert_eq!(row["packet_id"], p.header.packet_id);
        assert_eq!(row["method"], p.header.method);
        if row["dir"] == "S>C" {
            match i {
                4 | 38 | 42 => assert_eq!(InfoLinkReply::parse(&doc(i)).unwrap().ols.len(), 1),
                9 | 12 | 17 | 22 | 34 => assert_eq!(doc(i), status(0)),
                30 => assert_eq!(JoinInfoReply::parse(&doc(i)), Err(Error::Kicked)),
                32 => assert!(JoinInfoReply::parse(&doc(i)).is_ok()),
                36 | 40 => assert_eq!(loco::reply_status(&p), Ok(-805)),
                44 => assert_eq!(winqt::ChatOnRoomReply::parse(&doc(i)), Err(Error::NotMember)),
                46 => assert!(matches!(JoinLinkReply::parse(&doc(i)), Err(Error::JoinRateLimited { .. }))),
                _ => assert!(!matches!(push(i), Push::Other { .. })),
            }
            continue;
        }
        let body = match i {
            3 | 37 | 41 => winqt::infolink(LINK),
            8 | 11 | 16 | 21 | 33 => {
                let log = match i {
                    33 => push(28).member_feed().unwrap().chat_log.log_id,
                    _ => message(i-1).log_id,
                };
                winqt::notiread_open(CHAT, LINK, log)
            }
            29 | 31 => winqt::joininfo_invite("XXXXXXXX", "EW"),
            // Both buggy requests are checked with the guarded host builder below.
            35 | 39 => continue,
            43 => winqt::chatonroom_open(CHAT, TOKEN, TOKEN),
            45 => winqt::rejoinlink(LINK),
            _ => panic!("unexpected request {i}"),
        };
        assert_eq!(frame(p.header.packet_id, &p.header.method, body), wire(i), "row {i}");
    }
}

#[test]
fn link_visibility_and_roles_follow_the_wire() {
    let Push::SyncLinkUp(before) = push(0) else { panic!() };
    assert_eq!(before.host.user_id, ME);
    assert_eq!(before.member_limit, Some(100));
    assert!(before.entry_code.is_some());
    assert!(!format!("{before:?}").contains(before.entry_code.as_ref().unwrap()));
    let Push::SyncMemType(change) = push(2) else { panic!() };
    assert_eq!(change.feed.feed_type, 15);
    let members = &change.feed.members;
    assert_eq!((members[0].user_id, members[0].mt, &*members[0].nickname), (PEER, Some(1), "상대"));
    assert_eq!((members[1].user_id, members[1].mt, &*members[1].nickname), (ME, Some(2), "호스트"));
    assert_eq!(change.pvs, [0, 0]);
    let after = InfoLinkReply::parse(&doc(4)).unwrap().ols.remove(0);
    assert_eq!(after.host.user_id, PEER);
    assert_eq!(after.member_limit, None);
    assert!(after.entry_code.is_none() && after.omt.is_none());
    assert_eq!(Some(after.otk), change.otk);
    let Push::LinkUpdated(update) = push(25) else { panic!() };
    assert_eq!(update.name, "loco test 1");
    assert_eq!(update.description.as_deref(), Some("테스트"));
    assert_eq!(update.omt.as_ref().unwrap().tags, [winqt::OpenTag { t: 1, c: "테스트".into() }]);
    let info = JoinInfoReply::parse(&doc(32)).unwrap();
    assert_eq!(info.ol.omt, update.omt);
    assert_eq!(info.ol.member_limit, Some(100));
    assert_eq!((info.mcnt, info.rt, info.rc, info.uechk), (Some(1), 0, 0, false));
    assert!(info.category.unwrap().get("name").is_some());
    for (i, kind, role) in [(5, 11, 4), (6, 12, 2), (26, 11, 4)] {
        let Push::SyncMemType(change) = push(i) else { panic!() };
        assert_eq!((change.feed.feed_type, change.feed.members[0].mt), (kind, Some(role)));
    }
    assert!(matches!(push(23), Push::StaffOnlyTalk { chat_id: CHAT, event_type: 2, .. }));
    assert!(matches!(push(28), Push::Kicked(f) if f.members[0].user_id == ME));
}

#[test]
fn mismatched_roles_and_envelopes_are_rejected() {
    for roles in [vec![1], vec![2, 1], vec![1, 1]] {
        let mut bad = status(0).push("mts", Value::Array(roles.into_iter().map(Value::Int32).collect()));
        for key in ["chatLog", "c", "li", "mids", "pvs"] {
            bad = bad.push(key, doc(2).get(key).unwrap().clone());
        }
        assert!(Push::parse("SYNCMEMT", bad).is_err());
    }
    let bad = Document::new().push("chatId", Value::Int64(CHAT+1))
        .push("chatLog", doc(28).get("chatLog").unwrap().clone());
    assert!(Push::parse("KICKED", bad).is_err());
    assert_eq!(winqt::joininfo_invite("A&B", "Q").get("params"), Some(&Value::String("l=A%26B&r=Q".into())));
}

#[test]
fn display_only_voice_room_cards_and_photo() {
    let game = message(7).chat_log.card().unwrap();
    assert_eq!(game.service.as_deref(), Some("talk_minigame"));
    assert_eq!(game.summary(), "[미니게임] 사다리 타기");
    let photo = message(10);
    assert_eq!((photo.push_alert, photo.chat_log.msg_id), (Some(false), 0));
    assert!(matches!(photo.chat_log.parsed_attachment(), Some(Attachment::Photo(p)) if p.width == Some(744)));
    for (i, live, count, duration) in [(13, true, 1, 0), (19, false, 0, 11)] {
        let Push::VoiceRoom { meta: VoiceRoomMeta::State { liveon, call_id, .. }, .. } = push(i)
            else { panic!() };
        assert_eq!(liveon, live);
        let n = if live { 14 } else { 18 };
        assert!(matches!(push(n), Push::VoiceRoom { meta: VoiceRoomMeta::Count(c), .. } if c == count));
        let log = message(if live { 15 } else { 20 }).chat_log;
        let view = log.parsed_attachment().unwrap();
        assert_eq!(Attachment::parse(52, "", &log.message), Some(view.clone()));
        assert!(view.summary().contains(if live { "초대" } else { "종료" }));
        assert!(!format!("{log:?}{view:?}").contains("csIP"));
        assert!(matches!(view, Attachment::VoiceRoom { call_id: id, duration: d, .. }
            if id == call_id.to_string() && d == duration));
    }
    let reminder = message(27).chat_log.parsed_attachment().unwrap();
    assert_eq!(reminder.summary(), "[투표 알림] 투표가 30분 뒤 종료됩니다.");
    let Attachment::Layout(layout) = reminder else { panic!() };
    assert_eq!(layout.links.len(), 4);
}

#[derive(Clone, Copy)]
enum Replay {
    Transfer,
    HostRejected,
    Refresh,
    KickDuringOpen,
}

fn playback(s: &mut (impl Read + Write), id: u32, i: usize) {
    let method = packet(i).header.method;
    assert_eq!(request(s, id, &method), doc(i));
    s.write_all(&frame(id, &method, doc(i+1))).unwrap();
    s.flush().unwrap();
}

// Synthetic success envelope using the earlier JOINLINK layout. The only
// li-only reply in this capture is the rate-limit error.
fn joined_room() -> Document {
    let room = Document::new()
        .push("type", Value::String("OM".into()))
        .push("chatId", Value::Int64(CHAT))
        .push("activeMemberIds", Value::Array(vec![Value::Int64(ME)]))
        .push("watermarks", Value::Array(vec![Value::Int64(0)]))
        .push("members", Value::Array(vec![]));
    let me = Document::new()
        .push("userId", Value::Int64(ME))
        .push("nn", Value::String("member".into()))
        .push("lmt", Value::Int32(2))
        .push("pv", Value::Int64(0));
    let log = Document::new()
        .push("chatId", Value::Int64(CHAT))
        .push("logId", Value::Int64(4_000_052_834_939_361_282))
        .push("type", Value::Int32(0));
    status(0)
        .push("c", Value::Int64(CHAT))
        .push("chatRoom", Value::Document(room))
        .push("ol", doc(32).get("ol").unwrap().clone())
        .push("olu", Value::Document(me))
        .push("chatLog", Value::Document(log))
}

impl Scenario for Replay {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        let room = Document::new().push("c", Value::Int64(CHAT))
            .push("t", Value::String("OM".into())).push("li", Value::Int64(LINK.into()));
        let login = status(0).push("chatDatas", Value::Array(vec![Value::Document(room)]));
        s.write_all(&frame(2, "LOGINLIST", login)).unwrap();
        s.write_all(&wire(0)).unwrap();
        s.flush().unwrap();
        match self {
            Self::Transfer => {
                // A newer author nickname must not suppress the earlier host change.
                for i in [1, 7, 2, 2] { s.write_all(&wire(i)).unwrap(); }
                s.flush().unwrap();
                playback(&mut s, 3, 3);
                for i in [5, 6, 24, 25, 26, 28] { s.write_all(&wire(i)).unwrap(); }
                s.flush().unwrap();
                // The next packet after KICKED must be an explicit client request.
                for (id, i) in [(4, 29), (5, 31), (6, 43), (7, 45)] { playback(&mut s, id, i); }
                exchange(&mut s, 8, "SETST", winqt::setst(2));
            }
            Self::KickDuringOpen => {
                request(&mut s, 3, "CHATONROOM");
                s.write_all(&wire(28)).unwrap();
                s.write_all(&frame(3, "CHATONROOM", status(0))).unwrap();
                s.flush().unwrap();
                assert_eq!(request(&mut s, 4, "JOINLINK"), doc(45));
                s.write_all(&frame(4, "JOINLINK", joined_room())).unwrap();
                s.flush().unwrap();
                exchange(&mut s, 5, "SETST", winqt::setst(2));
            }
            Self::HostRejected => {
                playback(&mut s, 3, 35);
                exchange(&mut s, 4, "SETST", winqt::setst(2));
            }
            Self::Refresh => {
                playback(&mut s, 3, 37);
                exchange(&mut s, 4, "SETST", winqt::setst(2));
            }
        }
        s.flush().unwrap();
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let next = |s: &mut Session<S>| s.next_event(common::TIMEOUT).unwrap().unwrap();
        assert_eq!(session.deletelink(CHAT), Err(Error::OnlyHostCanDelete));
        assert_eq!(next(session), push(0));
        assert_eq!(session.own_role(CHAT), Some(1));
        let old = session.deletelink(CHAT).unwrap();
        for i in [35, 39] {
            assert_eq!(frame(packet(i).header.packet_id, "DELETELINK", old.clone()), wire(i));
        }
        assert_eq!(session.deletelink(CHAT+1), Err(Error::OnlyHostCanDelete));
        match self {
            Self::Transfer => {
                assert_eq!(next(session), push(1));
                assert_eq!(next(session), push(7));
                for (i, role) in [(2, 2), (2, 2), (5, 4), (6, 2), (24, 2), (25, 2), (26, 4)] {
                    assert_eq!(next(session), push(i));
                    assert_eq!(session.own_role(CHAT), Some(role));
                    assert_eq!(session.sync_state().member(CHAT, PEER).unwrap().profile.mt, Some(1));
                    assert_eq!(session.deletelink(CHAT), Err(Error::OnlyHostCanDelete));
                }
                assert_eq!(session.sync_state().member(CHAT, PEER).unwrap().profile.ptp, Some(16));
                assert_eq!(session.leave_open_chat(CHAT), Err(Error::MemberLeaveNotObserved));
                assert_eq!(session.send_request("DELETELINK", old), Err(Error::OnlyHostCanDelete));
                assert_eq!(next(session), push(28));
                assert_eq!(session.own_role(CHAT), None);
                assert!(session.sync_state().is_read_only(CHAT));
                assert!(!session.sync_state().is_read_only(CHAT+1));
                assert!(!session.sync_state().member(CHAT, ME).unwrap().active);
                assert_eq!(session.send_text(CHAT, "blocked"), Err(Error::Kicked));
                assert_eq!(session.send_request("WRITE", winqt::write(CHAT, "blocked", 1)), Err(Error::Kicked));
                assert_eq!(session.typing(CHAT), Err(Error::Kicked));
                assert_eq!(session.send_request("JOININFO", doc(29)), Err(Error::Kicked));
                session.send_request("JOININFO", doc(31)).unwrap();
                assert!(session.sync_state().is_read_only(CHAT));
                assert_eq!(session.send_request("CHATONROOM", doc(43)), Err(Error::NotMember));
                let err = session.send_request("JOINLINK", doc(45)).unwrap_err();
                let Error::JoinRateLimited { err_msg, err_url, err_url_label } = err else { panic!() };
                for (key, value) in [("errMsg", err_msg), ("errUrl", err_url), ("errUrlLabel", err_url_label)] {
                    assert_eq!(doc(46).get(key), Some(&Value::String(value)));
                }
                assert!(session.sync_state().is_read_only(CHAT));
            }
            Self::KickDuringOpen => {
                assert_eq!(session.open_room(CHAT), Err(Error::Kicked));
                assert_eq!(next(session), push(28));
                assert!(session.sync_state().is_read_only(CHAT));
                session.send_request("JOINLINK", winqt::rejoinlink(LINK)).unwrap();
                assert!(!session.sync_state().is_read_only(CHAT));
                assert_eq!(session.own_role(CHAT), Some(2));
                assert_eq!(session.deletelink(CHAT), Err(Error::OnlyHostCanDelete));
            }
            Self::HostRejected => {
                assert_eq!(session.leave_open_chat(CHAT), Err(Error::OnlyHostCanDelete));
                assert_eq!(session.deletelink(CHAT), Err(Error::OnlyHostCanDelete));
            }
            Self::Refresh => {
                session.send_request("INFOLINK", winqt::infolink(LINK)).unwrap();
                assert_eq!(session.own_role(CHAT), Some(2));
                assert_eq!(session.send_request("DELETELINK", old), Err(Error::OnlyHostCanDelete));
            }
        }
        session.send_request("SETST", winqt::setst(2)).unwrap();
    }
}

fn replay(case: Replay) {
    let mut cfg = SessionConfig::new(WIN_QT, ME, "dummy".into(), "dummy".into());
    cfg.post_login = false;
    cfg.delays = Delays::ZERO;
    run_session(cfg, case);
}

#[test]
fn transfer_refreshes_once_and_kick_blocks_writes_without_join_retries() {
    replay(Replay::Transfer);
}

#[test]
fn host_rejection_revokes_delete_permission() {
    replay(Replay::HostRejected);
}

#[test]
fn infolink_alone_revokes_stale_host_permission() {
    replay(Replay::Refresh);
}

#[test]
fn kick_during_room_open_suppresses_receipt_until_explicit_rejoin() {
    replay(Replay::KickDuringOpen);
}
