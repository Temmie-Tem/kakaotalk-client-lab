mod common;
#[path = "common/session.rs"]
mod harness;
#[path = "common/frame.rs"]
mod wire;

use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use common::TIMEOUT;
use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, ChatLog, ChatOnRoomReply, Push, SyncMsgReply};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;
use wire::round_trip;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_readstate.json")).unwrap()
});

const CHAT: i64 = 1_111_111_111_111_111;
const ME: i64 = 987_654_321;
const PEER: i64 = 123_456_789;
const TOKEN: i32 = 1_797_759_836;
const CUR: i64 = 3_999_907_541_815_152_641;
const FIRST: i64 = 3_999_951_729_133_510_657;
const SECOND: i64 = 3_999_956_842_401_128_449;
const THIRD: i64 = 3_999_959_645_831_979_009;

fn server_body(index: usize, method: &str) -> Document {
    let (packet, _) = round_trip(&FIXTURE["vectors"][index], "S>C", method);
    Document::decode(&packet.body).unwrap()
}

#[test]
fn replay_all_36_frames_and_rebuild_client_requests() {
    let rows = FIXTURE["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 36);
    // The prior open is outside these 36 frames. Its o is given in the notes.
    let mut token = TOKEN;
    let mut latest = 0;
    let mut cur = None;
    let mut counts = [4, 1].into_iter();
    let mut alerts = [None, None, Some(false)].into_iter();
    let mut services = [None, Some(0), None].into_iter();
    let mut sync_tokens = [3_999_951_981_206_278_406, 3_999_957_014_871_981_793].into_iter();
    let mut read_requests = 0;
    for row in rows {
        let method = row["method"].as_str().unwrap();
        let dir = row["dir"].as_str().unwrap();
        let (packet, bytes) = round_trip(row, dir, method);
        let doc = Document::decode(&packet.body).unwrap();
        if dir == "C>S" {
            let body = match method {
                "CHATONROOM" => winqt::chatonroom(CHAT, token),
                "NOTIREAD" => winqt::notiread(CHAT, latest),
                "SYNCMSG" => {
                    let start = cur.replace(latest).unwrap();
                    winqt::syncmsg(CHAT, counts.next().unwrap(), start, latest)
                }
                "SETST" | "PING" | "MCHATLOGS" => continue,
                _ => panic!("unexpected request {method}"),
            };
            assert_eq!(frame(packet.header.packet_id, method, body), bytes);
            read_requests += 1;
            continue;
        }
        assert_eq!(dir, "S>C");
        match method {
            "CHATONROOM" => {
                let r = ChatOnRoomReply::parse(&doc).unwrap();
                assert_eq!((r.c, r.u, r.l, r.i), (Some(CHAT), Some(PEER), Some(FIRST), Some(PEER)));
                assert_eq!(r.ca, Some(1_797_615_312_000));
                assert_eq!(r.t.as_deref(), Some("DirectChat"));
                assert_eq!(r.mr.as_deref(), Some("{}"));
                assert_eq!((r.jsi, r.sui, r.f, r.ti), (Some(0), Some(0), Some(true), Some(5)));
                assert_eq!(r.member_watermarks, [(PEER, FIRST), (ME, CUR)]);
                cur = r.own_watermark(ME);
                assert_eq!(cur, Some(CUR));
                token = i32::try_from(r.o.unwrap()).unwrap();
                assert_eq!(token, TOKEN);
            }
            "SYNCMSG" => {
                let reply = SyncMsgReply::parse(&doc).unwrap();
                assert!(reply.is_ok && reply.chat_logs.is_empty());
                assert_eq!(reply.last_token_id, sync_tokens.next());
                assert_eq!(reply.status, 0);
            }
            "MSG" | "DECUNREAD" | "SYNCACTION" => match Push::from_packet(&packet).unwrap() {
                Push::Msg(msg) => {
                    assert_eq!(msg.chat_id, CHAT);
                    assert_eq!(msg.push_alert, alerts.next().unwrap());
                    latest = msg.log_id;
                }
                Push::DecUnread(read) => {
                    assert_eq!((read.chat_id, read.user_id, read.watermark), (CHAT, ME, latest));
                    assert_eq!(read.service_id, services.next().unwrap());
                }
                Push::SyncAction(action) => {
                    assert_eq!((action.chat_id, action.user_id, action.kind), (CHAT, PEER, 1));
                }
                other => panic!("unexpected push {other:?}"),
            },
            "SETST" | "PING" | "NOTIREAD" => assert_eq!(doc, status(0)),
            "MCHATLOGS" => {
                assert_eq!(doc.get("chatLogs"), Some(&Value::Array(vec![])));
                assert_eq!(doc.get("eof"), Some(&Value::Bool(true)));
            }
            _ => panic!("unexpected reply {method}"),
        }
    }
    assert_eq!((read_requests, latest, cur), (5, THIRD, Some(SECOND)));
    assert_eq!((alerts.len(), services.len(), sync_tokens.len(), counts.len()), (0, 0, 0, 0));
}

#[test]
fn partial_room_reply_preserves_member_indices_and_integer_widths() {
    let doc = status(0)
        .push("o", Value::Int32(42))
        .push("a", Value::Array(vec![Value::Null, Value::Int32(7), Value::Int64(8)]))
        .push("w", Value::Array(vec![Value::Int64(500), Value::Int32(12)]))
        .push("t", Value::Null);
    let r = ChatOnRoomReply::parse(&doc).unwrap();
    assert_eq!((r.o, r.t.as_deref()), (Some(42), None));
    assert_eq!(r.member_watermarks, [(7, 12)]);
    assert_eq!(r.own_watermark(8), None);
}

fn log_row(id: i64) -> Document {
    Document::new()
        .push("chatId", Value::Int64(CHAT))
        .push("logId", Value::Int64(id))
        .push("authorId", Value::Int64(PEER))
        .push("type", Value::Int32(1))
}

#[test]
fn sync_arrays_accept_direct_rows_and_msg_envelopes() {
    let direct = log_row(FIRST);
    let envelope = server_body(22, "MSG");
    let doc = status(0)
        .push("isOK", Value::Bool(false))
        .push("chatLogs", Value::Array(vec![Value::Document(direct), Value::Document(envelope)]));
    let reply = SyncMsgReply::parse(&doc).unwrap();
    assert!(!reply.is_ok);
    assert_eq!(reply.chat_logs.iter().map(|log| log.log_id).collect::<Vec<_>>(), [FIRST, SECOND]);
    assert_eq!(reply.last_token_id, None);
    let malformed = status(0).push("isOK", Value::Bool(true)).push("chatLogs", Value::Int32(1));
    assert!(SyncMsgReply::parse(&malformed).is_err());
}

#[derive(Clone)]
struct ReadState(Arc<AtomicU64>);

impl Scenario for ReadState {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        s.write_all(&frame(401, "MSG", server_body(6, "MSG"))).unwrap();
        assert_eq!(request(&mut s, 3, "CHATONROOM"), winqt::chatonroom(CHAT, 0));
        s.write_all(&frame(3, "CHATONROOM", server_body(10, "CHATONROOM"))).unwrap();
        exchange(&mut s, 4, "NOTIREAD", winqt::notiread(CHAT, FIRST));
        assert_eq!(request(&mut s, 5, "SYNCMSG"), winqt::syncmsg(CHAT, 4, CUR, FIRST));
        s.write_all(&frame(5, "SYNCMSG", server_body(14, "SYNCMSG"))).unwrap();

        // SETST barriers make an extra request at any idle or early tick visible.
        exchange(&mut s, 6, "SETST", winqt::setst(2));
        s.write_all(&frame(402, "MSG", server_body(22, "MSG"))).unwrap();
        exchange(&mut s, 7, "NOTIREAD", winqt::notiread(CHAT, SECOND));
        exchange(&mut s, 8, "SETST", winqt::setst(2));
        assert_eq!(request(&mut s, 9, "SYNCMSG"), winqt::syncmsg(CHAT, 1, FIRST, SECOND));
        // Exercise the array response in place of the observed null.
        let history = status(0)
            .push("isOK", Value::Bool(true))
            .push("chatLogs", Value::Array(vec![Value::Document(log_row(FIRST - 1))]));
        s.write_all(&frame(9, "SYNCMSG", history)).unwrap();
        exchange(&mut s, 10, "SETST", winqt::setst(1));
        exchange(&mut s, 11, "SETST", winqt::setst(2));
        for (index, method) in [(31, "DECUNREAD"), (33, "MSG"), (34, "DECUNREAD"), (35, "DECUNREAD")] {
            s.write_all(&frame(400 + index as u32, method, server_body(index, method))).unwrap();
            if index == 33 {
                // A peer reading the very same log must not clear our badge.
                let peer = status(0)
                    .push("chatId", Value::Int64(CHAT))
                    .push("userId", Value::Int64(PEER))
                    .push("watermark", Value::Int64(THIRD));
                s.write_all(&frame(410, "DECUNREAD", peer)).unwrap();
            }
        }
        // A late notification from another device cannot move us backwards.
        s.write_all(&frame(411, "DECUNREAD", server_body(31, "DECUNREAD"))).unwrap();
        // No traffic on close, closed-room MSG, self read or subsequent ticks.
        assert_eq!(request(&mut s, 12, "CHATONROOM"), winqt::chatonroom(CHAT, TOKEN));
        let room = status(0).push("l", Value::Int64(THIRD + 1));
        s.write_all(&frame(12, "CHATONROOM", room)).unwrap();
        exchange(&mut s, 13, "NOTIREAD", winqt::notiread(CHAT, THIRD + 1));
        assert_eq!(request(&mut s, 14, "SYNCMSG"), winqt::syncmsg(CHAT, 0, THIRD, THIRD + 1));
        s.write_all(&frame(14, "SYNCMSG", server_body(26, "SYNCMSG"))).unwrap();
        s.flush().unwrap();
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let time = |seconds| self.0.store(seconds, Ordering::SeqCst);
        let poll = |s: &mut Session<S>| assert_eq!(s.next_event(Duration::ZERO).unwrap(), None);
        let event = |s: &mut Session<S>| s.next_event(TIMEOUT).unwrap().unwrap();
        let presence = |s: &mut Session<S>, st| {
            s.send_request("SETST", winqt::setst(st)).unwrap();
        };
        assert!(matches!(event(session), Push::Msg(m) if m.log_id == FIRST));
        assert!(session.sync_state().has_unread(CHAT));
        time(23);
        session.open_room(CHAT).unwrap();
        session.open_room(CHAT).unwrap();
        assert_eq!(session.sync_state().room_tokens[&CHAT], TOKEN);
        assert!(!session.sync_state().has_unread(CHAT));
        time(23 + 60);
        poll(session);
        time(23 + 580);
        presence(session, 2);
        assert!(matches!(event(session), Push::Msg(m) if m.log_id == SECOND));
        time(23 + 599);
        poll(session);
        presence(session, 2);
        assert_eq!(session.sync_state().read_position(CHAT), SECOND);
        time(23 + 600);
        poll(session);
        presence(session, 1);
        assert!(session.forward_source(CHAT, FIRST - 1).is_some());
        time(23 + 660);
        poll(session);
        session.close_room(CHAT);
        let closed = loco::Error::Malformed("closed room");
        assert_eq!(session.mark_read(CHAT, SECOND), Err(closed.clone()));
        let sync = winqt::syncmsg(CHAT, 0, SECOND, SECOND);
        assert_eq!(session.send_request("SYNCMSG", sync), Err(closed));
        presence(session, 2);
        assert!(matches!(event(session), Push::SelfDecUnread(r) if r.watermark == SECOND));
        assert!(matches!(event(session), Push::Msg(m) if m.push_alert == Some(false)));
        assert!(session.sync_state().has_unread(CHAT));
        assert!(matches!(event(session), Push::DecUnread(r) if r.user_id == PEER));
        assert!(session.sync_state().has_unread(CHAT));
        assert!(matches!(event(session), Push::SelfDecUnread(r) if r.service_id == Some(0)));
        assert!(!session.sync_state().has_unread(CHAT));
        assert!(matches!(event(session), Push::SelfDecUnread(r) if r.service_id.is_none()));
        assert!(matches!(event(session), Push::SelfDecUnread(r) if r.watermark == SECOND));
        assert_eq!(session.sync_state().read_position(CHAT), THIRD);
        time(23 + 960);
        poll(session);
        session.open_room(CHAT).unwrap();
        assert_eq!(session.sync_state().read_position(CHAT), THIRD + 1);
    }
}

#[test]
fn closed_open_idle_new_log_tick_close_self_read_and_reopen() {
    let clock = Arc::new(AtomicU64::new(0));
    let case = ReadState(clock.clone());
    let mut cfg = SessionConfig::new(WIN_QT, ME, "test-device".into(), "test-token".into());
    cfg.post_login = false;
    cfg.profile.ping_interval_secs = 0; // This peer scripts room ticks only.
    let start = Instant::now();
    cfg.room_clock = Arc::new(move || start + Duration::from_secs(clock.load(Ordering::SeqCst)));
    // The window starts after three cached logs. The lower bound is excluded.
    for id in CUR..=CUR + 3 {
        cfg.sync_state.recent_logs.remember(ChatLog::parse(&log_row(id)).unwrap());
    }
    cfg.sync_state.room_tokens.insert(CHAT + 1, 42);
    cfg.sync_state.read_watermarks.insert(CHAT, CUR - 1);
    let state = run_session(cfg, case);
    assert_eq!(state.room_tokens[&(CHAT + 1)], 42);
}
