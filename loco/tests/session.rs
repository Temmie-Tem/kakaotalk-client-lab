mod common;

use loco::state;

#[path = "common/session.rs"]
mod harness;

use std::io::{Read, Write};
use std::time::Duration;

use common::TIMEOUT;
use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{Delays, MsgIdCounter, Session, SessionConfig, SyncState};
use loco::transport::TimedStream;
use loco::winqt::{self, EmoticonSpec, Push};
use loco::Error;
use rustls::{ServerConnection, StreamOwned};

fn messaging<S: Read + Write>(mut stream: StreamOwned<ServerConnection, S>) {
    let login = request(&mut stream, 2, "LOGINLIST");
    assert_eq!(stream.conn.server_name(), Some("kakao.com"));
    assert_eq!(login.get("duuid"), Some(&Value::String("test-device".into())));
    assert_eq!(login.get("oauthToken"), Some(&Value::String("test-token".into())));
    let welcome = status(0).push("chatDatas", Value::Array(vec![]));
    stream.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();
    let write = request(&mut stream, 3, "WRITE");
    let Some(Value::Int32(id)) = write.get("msgId") else {
        panic!("expected int32 msgId")
    };
    assert!(*id > 0);
    assert_eq!(write, winqt::write(7, "outgoing", *id));
    let log = Document::new()
        .push("authorId", Value::Int64(17))
        .push("type", Value::Int32(1))
        .push("message", Value::String("incoming".into()));
    let msg = status(0)
        .push("chatId", Value::Int64(7))
        .push("logId", Value::Int64(80))
        .push("chatLog", Value::Document(log));
    let reply = status(0)
        .push("chatId", Value::Int64(7))
        .push("logId", Value::Int64(81))
        .push("msgId", Value::Int64(i64::from(*id)))
        .push("sendAt", Value::Int32(1000))
        .push("prevId", Value::Int64(80));
    let combined = [
        frame(401, "MSG", msg),
        frame(97, "BLSYNC", status(0)),
        frame(3, "WRITE", reply),
    ].concat();
    stream.write_all(&combined).unwrap();
    exchange(&mut stream, 4, "CHATONROOM", winqt::chatonroom(7, 0));
    exchange(&mut stream, 5, "NOTIREAD", winqt::notiread(7, 81));
    assert_eq!(request(&mut stream, 6, "SYNCMSG"), winqt::syncmsg(7, 2, 0, 81));
    let sync = status(0).push("isOK", Value::Bool(true)).push("chatLogs", Value::Null);
    stream.write_all(&frame(6, "SYNCMSG", sync)).unwrap();
    assert_eq!(request(&mut stream, 7, "ACTION"), winqt::action(7, 1));
    stream.write_all(&frame(7, "ACTION", status(-31))).unwrap();

    exchange(&mut stream, 8, "PING", winqt::ping());
    assert_eq!(request(&mut stream, 9, "PING"), winqt::ping());
    let read = status(0)
        .push("chatId", Value::Int64(7))
        .push("userId", Value::Int64(17))
        .push("watermark", Value::Int64(81));
    // A push can end next_event before the PING reply arrives.
    stream.write_all(&frame(96, "DECUNREAD", read)).unwrap();
    assert_eq!(request(&mut stream, 10, "NOTIREAD"), winqt::notiread(7, 81));
    let replies = [frame(9, "PING", status(0)), frame(10, "NOTIREAD", status(0))];
    stream.write_all(&replies.concat()).unwrap();
    stream.flush().unwrap();
}

// Raw one-WRITE path for the original transport test only.
fn raw_write<S: TimedStream>(session: &mut Session<S>) -> winqt::WriteReply {
    let body = winqt::write(7, "outgoing", winqt::generate_msg_id());
    let packet = session.send_request("WRITE", body).unwrap();
    winqt::WriteReply::parse(&Document::decode(&packet.body).unwrap()).unwrap()
}

fn exercise<S: TimedStream>(session: &mut Session<S>, login: Document) {
    assert_eq!(login.get("chatDatas"), Some(&Value::Array(vec![])));
    let reply = raw_write(session);
    assert_eq!((reply.log_id, reply.prev_id), (81, 80));
    let Some(Push::Msg(msg)) = session.next_event(Duration::ZERO).unwrap() else {
        panic!("missing queued MSG")
    };
    assert_eq!((msg.chat_id, msg.log_id, msg.chat_log.author_id), (7, 80, 17));
    assert_eq!(msg.chat_log.message, "incoming");
    assert_eq!(
        session.next_event(Duration::ZERO).unwrap(),
        Some(Push::Other { method: "BLSYNC".into(), body: status(0) })
    );
    assert_eq!(session.next_event(Duration::from_millis(10)).unwrap(), None);
    session.open_room(7).unwrap();
    assert_eq!(session.send_request("ACTION", winqt::action(7, 1)), Err(Error::Status(-31)));
    let Some(Push::DecUnread(read)) = session.next_event(TIMEOUT).unwrap() else {
        panic!("expected a push after two periodic PINGs")
    };
    assert_eq!((read.chat_id, read.user_id, read.watermark), (7, 17, 81));
    session.mark_read(7, 81).unwrap();
    assert_eq!(session.next_event(Duration::ZERO).unwrap(), None);
}

#[test]
fn two_tls_connections_interleaved_pushes_and_periodic_ping() {
    run(Case::Raw);
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Raw,
    Full,
    Manual,
    Emoticon,
    Reply,
    Forward,
    Reload,
    Reject,
}

fn run(case: Case) -> SyncState {
    run_with_state(case, SyncState::default())
}

fn run_with_state(case: Case, previous: SyncState) -> SyncState {
    let mut cfg = SessionConfig::new(WIN_QT, 42, "test-device".into(), "test-token".into());
    cfg.delays = Delays::ZERO;
    cfg.sync_state = previous;
    match case {
        Case::Raw => {
            cfg.profile.ping_interval_secs = 1;
            cfg.post_login = false;
        }
        Case::Full => {
            cfg.sync_state.last_log_id.insert(8, 15);
            cfg.sync_state.meta_revision.insert(7, 3);
            cfg.sync_state.rooms.entry(7).or_default().metas_parsed = true;
            cfg.known_user_ids.insert(25);
            cfg.write_limits.min_interval = Duration::ZERO;
            cfg.write_limits.per_minute = 4;
            cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(i32::MAX - 1).unwrap());
        }
        Case::Manual => {
            cfg.auto_read = false;
        }
        Case::Reply => {
            cfg.post_login = false;
            cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(41).unwrap());
        }
        Case::Reload | Case::Reject => {
            cfg.post_login = false;
            cfg.write_limits.min_interval = Duration::ZERO;
        }
        Case::Forward => {
            cfg.post_login = false;
            cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(41).unwrap());
            cfg.write_limits.min_interval = Duration::ZERO;
            cfg.write_limits.per_minute = 1;
        }
        Case::Emoticon => {
            cfg.post_login = false;
            cfg.sync_state.last_log_id.insert(7, 80);
            cfg.write_limits.min_interval = Duration::ZERO;
            cfg.write_limits.per_minute = 1;
        }
    }
    run_session(cfg, case)
}

#[test]
fn startup_paired_requests_sync_mixed_writes_and_open_room_reads() {
    run(Case::Full);
}

#[test]
fn empty_lists_manual_receipts_and_minimum_write_interval() {
    run(Case::Manual);
}

#[test]
fn emoticon_opens_room_sends_one_write_and_shares_text_limit() {
    assert_eq!(Delays::default().emoticon, Duration::from_secs(2));
    assert_eq!(Delays::ZERO.emoticon, Duration::ZERO);
    run(Case::Emoticon);
}

#[test]
fn startup_push_is_quotable_and_rejected_write_consumes_its_id() {
    run(Case::Reply);
}

#[test]
fn forward_alone_advances_target_and_shares_write_limit_without_consuming_msg_id() {
    run(Case::Forward);
}

#[test]
fn rejects_unsupported_forward_and_blank_writes_before_any_room_or_send_io() {
    run(Case::Reject);
}

#[test]
fn persisted_history_push_and_forward_ack_can_supply_sources_after_login() {
    let first = run(Case::Forward);
    let dir = std::env::temp_dir().join(format!("loco-reload-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = state::path_for(&dir.join("test")).with_extension("state");
    state::save(&path, 42, &first).unwrap();
    let restored = state::load(&path, 42).unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert_eq!(first, restored);
    let second = run_with_state(Case::Reload, restored);
    assert_eq!(second.recent_logs.get(7, 82).unwrap().message, "answer");
}

fn room(id: i64, kind: &str, peers: &[i32], last: i64, revision: i64) -> Value {
    Value::Document(Document::new()
        .push("c", Value::Int64(id))
        .push("t", Value::String(kind.into()))
        .push("i", Value::Array(peers.iter().copied().map(Value::Int32).collect()))
        .push("ll", Value::Int64(last))
        .push("mmr", Value::Int64(revision)))
}

fn message(chat: i64, log: i64) -> Document {
    let inner = Document::new()
        .push("authorId", Value::Int64(17))
        .push("type", Value::Int32(1))
        .push("message", Value::String("hello".into()));
    status(0)
        .push("chatId", Value::Int64(chat))
        .push("logId", Value::Int64(log))
        .push("chatLog", Value::Document(inner))
}

fn written(stream: &mut impl Read, id: u32, log: i64) -> Vec<u8> {
    let doc = request(stream, id, "WRITE");
    let Some(Value::Int32(msg_id)) = doc.get("msgId") else {
        panic!("expected int32 msgId")
    };
    assert_eq!(doc, winqt::write(7, "text", *msg_id));
    write_reply(id, log, *msg_id)
}

fn write_reply(id: u32, log: i64, msg_id: i32) -> Vec<u8> {
    let reply = status(0)
        .push("chatId", Value::Int64(7))
        .push("logId", Value::Int64(log))
        .push("sendAt", Value::Int32(101))
        .push("msgId", Value::Int64(i64::from(msg_id)));
    frame(id, "WRITE", reply)
}

impl Scenario for Case {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        if self == Self::Raw {
            return messaging(s);
        }
        request(&mut s, 2, "LOGINLIST");
        let chats = if self == Self::Full {
            vec![
                room(8, "PlusChat", &[17, 25, 26], 31, 5),
                room(7, "DirectChat", &[17], 70, 3),
            ]
        } else {
            vec![]
        };
        let welcome = status(0).push("chatDatas", Value::Array(chats));
        if self == Self::Reply {
            s.write_all(&frame(402, "MSG", message(7, 80))).unwrap();
            s.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();
            // Synthetic raw request to check the shared counter only.
            exchange(&mut s, 3, "WRITEMEDIA", Document::new().push("msgId", Value::Int32(41)));
            exchange(&mut s, 4, "CHATONROOM", winqt::chatonroom(7, 0));
            exchange(&mut s, 5, "NOTIREAD", winqt::notiread(7, 80));
            exchange(&mut s, 6, "ACTION", winqt::action(7, 1));
            let source = winqt::ReplySource {
                log_id: 80,
                user_id: 17,
                kind: 1,
                message: "hello".into(),
            };
            let expected = winqt::write_reply(7, &source, "answer", None, 42);
            assert_eq!(request(&mut s, 7, "WRITE"), expected);
            s.write_all(&frame(7, "WRITE", status(-31))).unwrap();
            s.flush().unwrap();
            return;
        }
        s.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();
        if self == Self::Reject {
            // No rejected request may consume a packet ID or open a room.
            exchange(&mut s, 3, "SETST", winqt::setst(2));
            return;
        }
        if self == Self::Reload {
            // No source is re-delivered on this connection.
            exchange(&mut s, 3, "MCHATLOGS", winqt::mchatlogs(&[7, 8], &[81, 91]));
            exchange(&mut s, 4, "CHATONROOM", winqt::chatonroom(7, 0));
            exchange(&mut s, 5, "NOTIREAD", winqt::notiread(7, 81));
            exchange(&mut s, 6, "ACTION", winqt::action(7, 1));
            let source = winqt::ReplySource {
                log_id: 81, user_id: 17, kind: 1, message: "hello".into(),
            };
            assert_eq!(request(&mut s, 7, "WRITE"), winqt::write_reply(7, &source, "answer", None, 41));
            s.write_all(&write_reply(7, 82, 41)).unwrap();
            exchange(&mut s, 8, "NOTIREAD", winqt::notiread(7, 82));
            let forward = request(&mut s, 9, "FORWARD");
            assert_eq!(forward.get("fromChatId"), Some(&Value::Int64(7)));
            assert_eq!(forward.get("fromLogId"), Some(&Value::Int64(80)));
            assert_eq!(forward.get("extra"), Some(&Value::String(r#"{"k":"photo","f":true}"#.into())));
            s.write_all(&frame(9, "FORWARD", status(-203))).unwrap();
            s.flush().unwrap();
            return;
        }
        if self == Self::Forward {
            assert_eq!(request(&mut s, 3, "MCHATLOGS"), winqt::mchatlogs(&[7], &[0]));
            s.write_all(&frame(402, "MSG", message(7, 81))).unwrap();
            let original = Document::new()
                .push("chatId", Value::Int64(7))
                .push("logId", Value::Int64(80))
                .push("authorId", Value::Int64(17))
                .push("type", Value::Int32(2))
                .push("message", Value::String("사진".into()))
                .push("attachment", Value::String(r#"{"k":"photo","f":true}"#.into()));
            let log = winqt::ChatLog::parse(&original).unwrap();
            let history = status(0).push("chatLogs", Value::Array(vec![Value::Document(original)]));
            s.write_all(&frame(3, "MCHATLOGS", history)).unwrap();
            assert_eq!(request(&mut s, 4, "FORWARD"), winqt::forward(8, &log).unwrap());
            let inner = Document::new()
                .push("type", Value::Int32(2))
                .push("message", Value::String("사진".into()))
                .push("attachment", Value::String(r#"{"k":"rewritten"}"#.into()))
                .push("msgId", Value::Int64(80));
            let ack = status(0)
                .push("chatId", Value::Int64(8))
                .push("logId", Value::Int64(91))
                .push("chatLog", Value::Document(inner));
            s.write_all(&frame(4, "FORWARD", ack)).unwrap();
            exchange(&mut s, 5, "SETST", winqt::setst(2));
            return;
        }
        if self == Self::Emoticon {
            exchange(&mut s, 3, "CHATONROOM", winqt::chatonroom(7, 0));
            exchange(&mut s, 4, "NOTIREAD", winqt::notiread(7, 80));
            exchange(&mut s, 5, "ACTION", winqt::action(7, 1));
            let body = request(&mut s, 6, "WRITE");
            let Some(&Value::Int32(id)) = body.get("msgId") else {
                panic!("missing int32 msgId")
            };
            assert!(id > 0);
            let spec = EmoticonSpec::new("123.emot_001.webp");
            assert_eq!(body, winqt::write_emoticon(7, &spec, Some("함께"), id));
            s.write_all(&write_reply(6, 81, id)).unwrap();
            exchange(&mut s, 7, "NOTIREAD", winqt::notiread(7, 81));
            // Rejected sends must not issue another CHATONROOM or ACTION.
            exchange(&mut s, 8, "SETST", winqt::setst(2));
            return;
        }
        exchange(&mut s, 3, "SETST", winqt::setst(1));
        if self == Self::Manual {
            exchange(&mut s, 4, "GETTOKEN", winqt::gettoken());
            assert_eq!(request(&mut s, 5, "BLSYNC"), winqt::blsync(1, 1));
            exchange(&mut s, 6, "CHATONROOM", winqt::chatonroom(7, 0));
            exchange(&mut s, 7, "NOTIREAD", winqt::notiread(7, 0));
            assert_eq!(request(&mut s, 8, "SYNCMSG"), winqt::syncmsg(7, 0, 0, 0));
            let sync = status(0).push("isOK", Value::Bool(true)).push("chatLogs", Value::Null);
            s.write_all(&frame(8, "SYNCMSG", sync)).unwrap();
            exchange(&mut s, 9, "ACTION", winqt::action(7, 1));
            let reply = written(&mut s, 10, 82);
            s.write_all(&[frame(444, "MSG", message(7, 81)), reply].concat()).unwrap();
            exchange(&mut s, 11, "NOTIREAD", winqt::notiread(7, 82));
        } else {
            exchange(&mut s, 4, "GETMETAS", winqt::getmetas(&[8]));
            // One rustls read must contain the complete pair, even for small IDs.
            let mut pair = [0; 4096];
            let n = s.read(&mut pair).unwrap();
            let expected = [
                frame(5, "MEMBER", winqt::member(8, &[26])),
                frame(6, "GETTOKEN", winqt::gettoken()),
            ].concat();
            assert_eq!(&pair[..n], expected);
            let replies = [frame(6, "GETTOKEN", status(0)), frame(5, "MEMBER", status(0))];
            s.write_all(&replies.concat()).unwrap();
            assert_eq!(request(&mut s, 7, "BLSYNC"), winqt::blsync(1, 1));
            assert_eq!(request(&mut s, 8, "MCHATLOGS"), winqt::mchatlogs(&[8, 7], &[15, 0]));
            let logs = vec![
                Value::Document(message(7, 75)),
                Value::Document(Document::new()
                    .push("chatId", Value::Int64(7))
                    .push("logId", Value::Int64(72))
                    .push("authorId", Value::Int64(18))
                    .push("type", Value::Int32(25))),
                Value::Document(message(8, 22)),
            ];
            let history = status(0).push("chatLogs", Value::Array(logs));
            s.write_all(&frame(8, "MCHATLOGS", history)).unwrap();
            exchange(&mut s, 9, "CHATONROOM", winqt::chatonroom(7, 0));
            exchange(&mut s, 10, "NOTIREAD", winqt::notiread(7, 75));
            exchange(&mut s, 11, "ACTION", winqt::action(7, 1));
            let reply = written(&mut s, 12, 82);
            let pushes = [frame(402, "MSG", message(8, 40)), frame(403, "MSG", message(7, 81))];
            s.write_all(&pushes.concat()).unwrap();
            // The receipt must not depend on the WRITE reply or next_event.
            assert_eq!(request(&mut s, 13, "NOTIREAD"), winqt::notiread(7, 81));
            s.write_all(&[reply, frame(13, "NOTIREAD", status(0))].concat()).unwrap();
            exchange(&mut s, 14, "NOTIREAD", winqt::notiread(7, 82));
            exchange(&mut s, 15, "ACTION", winqt::action(7, 1));
            let reply = written(&mut s, 16, 83);
            s.write_all(&reply).unwrap();
            exchange(&mut s, 17, "NOTIREAD", winqt::notiread(7, 83));
            exchange(&mut s, 18, "ACTION", winqt::action(7, 1));
            let source = winqt::ReplySource {
                log_id: 72,
                user_id: 18,
                kind: 25,
                message: "이모티콘".into(),
            };
            let spec = EmoticonSpec::new("123.emot_001.webp");
            let expected = winqt::write_reply(7, &source, "reply", Some(&spec), 1);
            assert_eq!(request(&mut s, 19, "WRITE"), expected);
            let inner = Document::new()
                .push("type", Value::Int32(26))
                .push("attachment", Value::String(r#"{"src_logId":72,"server":true}"#.into()))
                .push("sendAt", Value::Int32(101))
                .push("msgId", Value::Int64(1));
            let ack = status(0)
                .push("chatId", Value::Int64(7))
                .push("logId", Value::Int64(84))
                .push("chatLog", Value::Document(inner));
            s.write_all(&frame(19, "WRITE", ack)).unwrap();
            exchange(&mut s, 20, "NOTIREAD", winqt::notiread(7, 84));
            exchange(&mut s, 21, "ACTION", winqt::action(7, 1));
            assert_eq!(request(&mut s, 22, "WRITE"), winqt::write_emoticon(7, &spec, None, 2));
            s.write_all(&write_reply(22, 85, 2)).unwrap();
            exchange(&mut s, 23, "NOTIREAD", winqt::notiread(7, 85));
        }
        let id = if self == Self::Full { 24 } else { 12 };
        assert_eq!(request(&mut s, id, "SETST"), winqt::setst(2));
        let stop = if self == Self::Full { "KICKOUT" } else { "CHANGESVR" };
        let odd = status(0).push("reason", Value::String("3".into())).push("errMsg", Value::Bool(true));
        s.write_all(&frame(901, stop, odd)).unwrap();
        s.flush().unwrap();
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, login: Document) {
        if self == Self::Raw {
            return exercise(session, login);
        }
        if self == Self::Reject {
            let mut log = winqt::MsgPush::parse(&message(7, 80)).unwrap().chat_log;
            let quote = winqt::ReplySource::from_log(&log).unwrap();
            for text in ["", " \t\n", "\u{3000}"] {
                assert_eq!(session.send_text(7, text), Err(Error::EmptyText));
                assert_eq!(session.send_reply(7, &quote, text, None), Err(Error::EmptyText));
                let raw = winqt::write_reply(7, &quote, text, None, 99);
                assert_eq!(session.send_request("WRITE", raw), Err(Error::EmptyText));
                assert_eq!(session.send_request("WRITE", winqt::write(7, text, 99)), Err(Error::EmptyText));
            }
            for kind in [3, 20, 26, 51, 71] {
                log.kind = kind;
                let raw = Document::new().push("type", Value::Int32(kind));
                let error = Error::UnsupportedForwardType(kind);
                assert_eq!(session.forward(8, &log), Err(error.clone()));
                assert_eq!(session.send_request("FORWARD", raw), Err(error));
            }
            // Text is shared via WRITE. A raw type-1 FORWARD is still invalid.
            let raw = Document::new().push("type", Value::Int32(1));
            assert_eq!(session.send_request("FORWARD", raw), Err(Error::UnsupportedForwardType(1)));
            log.kind = 1;
            log.message.clear();
            assert_eq!(session.forward(8, &log), Err(Error::EmptyText));
            assert_eq!(session.sync_state(), &SyncState::default());
            session.send_request("SETST", winqt::setst(2)).unwrap();
            return;
        }
        if self == Self::Reload {
            session.send_request("MCHATLOGS", winqt::mchatlogs(&[7, 8], &[81, 91])).unwrap();
            assert_eq!(session.forward_source(8, 80), None);
            assert_eq!(session.reply_source(8, 81), None);
            assert_eq!(session.forward_source(8, 91).unwrap().attachment, r#"{"k":"rewritten"}"#);
            assert_eq!(session.reply_source(8, 91).unwrap().user_id, 42);
            let quote = session.reply_source(7, 81).unwrap().clone();
            session.send_reply(7, &quote, "answer", None).unwrap();
            let photo = session.forward_source(7, 80).unwrap().clone();
            assert_eq!(session.forward(8, &photo), Err(Error::Status(-203)));
            assert_eq!(session.sync_state().last_log(8), 91);
            return;
        }
        if self == Self::Forward {
            session.send_request("MCHATLOGS", winqt::mchatlogs(&[7], &[0])).unwrap();
            assert_eq!(session.forward_source(7, 81).unwrap().message, "hello");
            assert_eq!(session.forward_source(8, 80), None);
            let source = session.forward_source(7, 80).unwrap().clone();
            assert!(source.is_forwarded());
            assert_eq!(session.forward(8, &source).unwrap(), 91);
            assert_eq!(session.sync_state().last_log(7), 81);
            assert_eq!(session.sync_state().last_log(8), 91);
            assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 41);
            assert_eq!(session.forward(8, &source), Err(Error::RateLimited));
            assert_eq!(session.send_text(7, "limited"), Err(Error::RateLimited));
            session.send_request("SETST", winqt::setst(2)).unwrap();
            return;
        }
        if self == Self::Reply {
            assert_eq!(session.reply_source(8, 80), None);
            let source = session.reply_source(7, 80).unwrap().clone();
            let raw = Document::new().push("msgId", Value::Int32(41));
            session.send_request("WRITEMEDIA", raw).unwrap();
            assert_eq!(session.send_reply(7, &source, "answer", None), Err(Error::Status(-31)));
            assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 43);
            assert_eq!(session.sync_state().last_log(7), 80);
            return;
        }
        if self == Self::Emoticon {
            let spec = EmoticonSpec::new("123.emot_001.webp");
            // The server still expects CHATONROOM for room 7 as request 3.
            // Unsupported specs must not open room 8 or consume the one WRITE.
            for (kind, width, height) in [
                ("large", 360, 360),
                (spec.kind.as_str(), 300, 540),
                (spec.kind.as_str(), 540, 300),
                (spec.kind.as_str(), 540, 540),
            ] {
                let unsupported = EmoticonSpec {
                    kind: kind.into(),
                    width,
                    height,
                    ..spec.clone()
                };
                assert!(matches!(
                    session.send_emoticon(8, &unsupported, None),
                    Err(Error::Malformed(_))
                ));
            }
            let reply = session.send_emoticon(7, &spec, Some("함께")).unwrap();
            assert_eq!(reply.log_id, 81);
            assert_eq!(session.sync_state().last_log(7), 81);
            assert_eq!(session.send_text(8, "limited"), Err(Error::RateLimited));
            assert_eq!(session.send_emoticon(8, &spec, None), Err(Error::RateLimited));
            session.send_request("SETST", winqt::setst(2)).unwrap();
            return;
        }
        if self == Self::Full {
            let state = session.sync_state();
            assert_eq!(state.last_log(7), 75);
            assert_eq!(state.last_log(8), 31);
            assert_eq!(state.meta_revision[&8], 5);
            assert_eq!(session.reply_source(7, 75).unwrap().message, "hello");
            assert_eq!(session.reply_source(8, 72), None);
            assert_eq!(session.reply_source(8, 31), None); // LOGINLIST cursor only
            assert_eq!(session.forward_source(8, 31), None);
        } else {
            session.open_room(7).unwrap();
        }
        let reply = session.send_text(7, "text").unwrap();
        assert_eq!(reply.log_id, 82);
        assert_eq!(session.sync_state().last_log(7), 82);
        let sent = session.reply_source(7, 82).unwrap();
        assert_eq!((sent.user_id, sent.message.as_str()), (42, "text"));
        if self == Self::Full {
            assert_eq!(session.sync_state().last_log(8), 40);
            let Some(Push::Msg(closed)) = session.next_event(Duration::ZERO).unwrap() else {
                panic!("missing closed room push")
            };
            assert_eq!(closed.chat_id, 8);
            assert_eq!(reply.msg_id, i64::from(i32::MAX - 1));
            assert_eq!(session.reply_source(7, 81).unwrap().user_id, 17);
            let second = session.send_text(7, "text").unwrap();
            assert_eq!((second.log_id, second.msg_id), (83, i64::from(i32::MAX)));
            let source = session.reply_source(7, 72).unwrap().clone();
            let spec = EmoticonSpec::new("123.emot_001.webp");
            let reply = session.send_reply(7, &source, "reply", Some(&spec)).unwrap();
            assert_eq!((reply.log_id, reply.msg_id), (84, 1));
            assert_eq!(session.reply_source(7, 84).unwrap().message, "reply");
            let cached = session.forward_source(7, 84).unwrap();
            assert_eq!(cached.attachment, r#"{"src_logId":72,"server":true}"#);
            assert_eq!(cached.reply().unwrap().src_log_id, 72);
            let icon = session.send_emoticon(7, &spec, None).unwrap();
            assert_eq!((icon.log_id, icon.msg_id), (85, 2));
            assert_eq!(session.send_reply(7, &source, "limited", None), Err(Error::RateLimited));
            assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 3);
        }
        let Some(Push::Msg(open)) = session.next_event(Duration::ZERO).unwrap() else {
            panic!("missing open room push")
        };
        assert_eq!(open.chat_id, 7);
        assert_eq!(session.send_text(8, "limited"), Err(Error::RateLimited));
        assert_eq!(
            session.send_request("WRITE", winqt::write(7, "limited", 2)),
            Err(Error::RateLimited)
        );
        let end = session.send_request("SETST", winqt::setst(2));
        let stop = if self == Self::Full { "KICKOUT" } else { "CHANGESVR" };
        assert_eq!(end, Err(Error::SessionEnded(stop)));
        if self == Self::Full {
            let kick = session.kickout.get().unwrap();
            assert!(kick.reason.is_none() && kick.message.is_none());
        }
        assert_eq!(session.send_text(7, "stop"), Err(Error::SessionEnded(stop)));
    }
}

#[path = "common/http_tick.rs"]
mod http_tick;

#[path = "common/renewal.rs"]
mod renewal;

#[test]
fn activity_and_idle_presence_across_direct_resume_with_saved_cursor() {
    use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
    use std::time::Instant;
    use loco::transport::TlsTarget;

    let clock = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    let mut roots = rustls::RootCertStore::empty();
    let ticket = common::server("ticket-loco.kakao.com", &mut roots);
    let cold = common::server("kakao.com", &mut roots);
    let resume = common::server("kakao.com", &mut roots);
    let (c1, s1) = common::Pipes::pair();
    let (c2, s2) = common::Pipes::pair();
    let (c3, s3) = common::Pipes::pair();
    let route = "127.0.0.1:9001".parse().unwrap();
    let chat = "127.0.0.1:9002".parse().unwrap();
    let peer = std::thread::spawn(move || {
        harness::ticket(StreamOwned::new(ticket, s1), chat, 42);
        let mut s = StreamOwned::new(cold, s2);
        let login = request(&mut s, 2, "LOGINLIST");
        assert_eq!(login.get("bg"), None);
        let welcome = status(0).push("chatDatas", Value::Array(vec![]));
        s.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();
        exchange(&mut s, 3, "SETST", winqt::setst(1));
        exchange(&mut s, 4, "GETTOKEN", winqt::gettoken());
        assert_eq!(request(&mut s, 5, "BLSYNC"), winqt::blsync(1, 1));
        exchange(&mut s, 6, "PING", winqt::ping());
        assert_eq!(request(&mut s, 7, "SETST"), winqt::setst(2));
        // Delay the SETST reply until another request proves next_event returned.
        assert_eq!(request(&mut s, 8, "PING"), winqt::ping());
        s.write_all(&[frame(7, "SETST", status(0)), frame(8, "PING", status(0))].concat()).unwrap();

        exchange(&mut s, 9, "PING", winqt::ping());
        exchange(&mut s, 10, "CHATONROOM", winqt::chatonroom(7, 0));
        exchange(&mut s, 11, "NOTIREAD", winqt::notiread(7, 0));
        assert_eq!(request(&mut s, 12, "SYNCMSG"), winqt::syncmsg(7, 0, 0, 0));
        let sync = status(0).push("isOK", Value::Bool(true)).push("chatLogs", Value::Null);
        s.write_all(&frame(12, "SYNCMSG", sync)).unwrap();
        assert_eq!(request(&mut s, 13, "SETST"), winqt::setst(1));
        exchange(&mut s, 14, "ACTION", winqt::action(7, 1));
        // WRITE must arrive before we acknowledge the presence change.
        let reply = written(&mut s, 15, 81);
        s.write_all(&[frame(13, "SETST", status(0)), reply].concat()).unwrap();
        exchange(&mut s, 16, "NOTIREAD", winqt::notiread(7, 81));
        exchange(&mut s, 17, "NOTIREAD", winqt::notiread(7, 81));
        exchange(&mut s, 18, "PING", winqt::ping());
        exchange(&mut s, 19, "SETST", winqt::setst(2));
        exchange(&mut s, 20, "PING", winqt::ping());

        let mut s = StreamOwned::new(resume, s3);
        let bg = request(&mut s, 2, "LOGINLIST");
        assert_eq!(s.conn.server_name(), Some("kakao.com"));
        assert_eq!(bg.encode(), login.push("bg", Value::Bool(true)).sorted().encode());
        let welcome = status(0).push("chatDatas", Value::Array(vec![room(7, "MultiChat", &[17], 31, 5)]));
        s.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();
        exchange(&mut s, 3, "GETTOKEN", winqt::gettoken());
        exchange(&mut s, 4, "MCHATLOGS", winqt::mchatlogs(&[7], &[15]));
        let created = Document::new().push("chatId", Value::Int64(8))
            .push("type", Value::String("MultiChat".into())).push("lastLogId", Value::Int64(33));
        let push = Document::new().push("chatId", Value::Int64(8)).push("chatRoom", Value::Document(created));
        s.write_all(&frame(401, "SYNCCREATE", push)).unwrap();
        exchange(&mut s, 5, "PING", winqt::ping());
        exchange(&mut s, 6, "SETST", winqt::setst(1));
        for id in [7, 8] {
            let reply = written(&mut s, id, 80 + i64::from(id));
            s.write_all(&reply).unwrap();
        }
        exchange(&mut s, 9, "PING", winqt::ping());
        exchange(&mut s, 10, "SETST", winqt::setst(2));
        exchange(&mut s, 11, "PING", winqt::ping());
    });
    let config = || {
        let mut cfg = SessionConfig::new(WIN_QT, 42, "test-device".into(), "test-token".into());
        cfg.checkin_target = Some(TlsTarget { connect_addr: route, server_name: "ticket-loco.kakao.com".into() });
        cfg.root_store = Some(roots.clone());
        cfg.delays = Delays { away: Delays::default().away, ..Delays::ZERO };
        cfg.write_limits.min_interval = Duration::ZERO;
        let now = clock.clone();
        cfg.room_clock = Arc::new(move || start + Duration::from_secs(now.load(Ordering::SeqCst)));
        cfg
    };
    let calls = Arc::new(AtomicU64::new(0));
    let mut cfg = config();
    cfg.write_limits.per_minute = 1;
    cfg.http_tick = true;
    let count = calls.clone();
    cfg.media_transport = Box::new(move |req| {
        assert_eq!(req.method, "GET");
        let body = match count.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert_eq!(req.path, "/talk/account/more_settings?since=0&lastCalledAt=0");
                r#"{"since":1}"#
            }
            1 => {
                assert_eq!(req.path, "/talk/friends/sync?since=0");
                r#"{"syncTime":1}"#
            }
            _ => panic!("unexpected HTTP"),
        };
        Ok(loco::http::Response { status: 200, body: body.into(), headers: vec![] })
    });
    let mut sockets = [(route, c1), (chat, c2), (chat, c3)].into_iter();
    let mut dial = |addr| {
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let (expected, socket) = sockets.next().unwrap();
        assert_eq!(addr, expected);
        Ok(socket)
    };
    let (mut session, _) = Session::login_with_dialer(cfg, &mut dial).unwrap();
    let tick = |s: &mut Session<common::Pipes>, seconds| {
        clock.store(seconds, Ordering::SeqCst);
        assert_eq!(s.next_event(Duration::ZERO).unwrap(), None);
    };
    tick(&mut session, 179);
    session.send_request("PING", winqt::ping()).unwrap();
    tick(&mut session, 180);
    session.send_request("PING", winqt::ping()).unwrap();
    tick(&mut session, 360);
    session.send_request("PING", winqt::ping()).unwrap();
    session.open_room(7).unwrap();
    session.send_text(7, "text").unwrap();
    tick(&mut session, 361);
    session.mark_read(7, 81).unwrap();
    session.close_room(7);
    tick(&mut session, 539);
    session.send_request("PING", winqt::ping()).unwrap();
    tick(&mut session, 540);
    session.send_request("PING", winqt::ping()).unwrap();

    let mut cfg = config();
    cfg.resume_target = Some(session.loco_target().clone());
    cfg.http_tick = true;
    cfg.pilsner_zert = true;
    cfg.pilsner_listen = true;
    // Only the opted-in stream reopens: no login GETs and no zert check.
    let listened = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = listened.clone();
    cfg.media_transport = Box::new(move |req| {
        assert_eq!(req.path, "/listen", "unexpected resume HTTP");
        count.fetch_add(1, Ordering::SeqCst);
        Ok(loco::http::Response { status: 200, headers: vec![], body: vec![] })
    });
    cfg.sync_state.last_log_id.insert(7, 15);
    drop(session);
    let (mut session, _) = Session::login_with_dialer(cfg, dial).unwrap();
    assert_eq!(listened.load(Ordering::SeqCst), 1);
    assert!(matches!(session.next_event(TIMEOUT).unwrap(), Some(Push::Other { method, .. }) if method == "SYNCCREATE"));
    assert!(session.take_control_update());
    assert_eq!(session.sync_state().last_log(8), 33);
    tick(&mut session, 800);
    session.send_request("PING", winqt::ping()).unwrap();
    session.send_request("WRITE", winqt::write(7, "text", 41)).unwrap();
    tick(&mut session, 900);
    session.send_request("WRITE", winqt::write(7, "text", 42)).unwrap();
    tick(&mut session, 1079);
    session.send_request("PING", winqt::ping()).unwrap();
    tick(&mut session, 1080);
    session.send_request("PING", winqt::ping()).unwrap();
    peer.join().unwrap();
}
