mod common;
#[path = "common/session.rs"]
mod harness;

use std::io::{Read, Write};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::TIMEOUT;
use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::session::{Delays, MsgIdCounter, RecentLogs, Session, SessionConfig};
use loco::transport::TimedStream;
use loco::winqt::{self, ChatLog, DeleteMsgReply, Feed, GetMsgsReply, ModifyMsgReply, Push};
use loco::{reply_status, Error, Packet, Producer};
use rustls::{ServerConnection, StreamOwned};
use serde_json::Value as Json;

static FIXTURE: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../vectors/winqt_edit_delete.json")).unwrap()
});

const CHAT: i64 = 1_111_111_111_111_111;
const ME: i64 = 987_654_321;
const PEER: i64 = 123_456_789;
const BEFORE: i64 = 3_999_959_645_831_979_009;
const OWN: i64 = 3_999_960_522_803_662_849;
const EDIT: i64 = 3_999_960_608_626_073_601;
const DELETE: i64 = 3_999_960_721_226_358_785;
const SECOND: i64 = 3_999_960_929_273_663_490;
const DELETED: i64 = 3_999_961_066_904_657_225;
const SHARED: i64 = 3_999_961_323_219_472_386;
const CHANGED: &str = "edit test changed";

fn wire(index: usize) -> Vec<u8> {
    let hex = FIXTURE["vectors"][index]["hex"].as_str().unwrap();
    (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn packets(bytes: &[u8]) -> Vec<Packet> {
    let mut producer = Producer::default();
    let mut packets = Vec::new();
    producer.feed(bytes, |_| (), |packet| packets.push(packet)).unwrap();
    assert_eq!(producer.buffered(), 0);
    packets
}

fn body(index: usize) -> Document {
    let frames = packets(&wire(index));
    assert_eq!(frames.len(), 1);
    Document::decode(&frames[0].body).unwrap()
}

#[test]
fn replay_every_packet_including_coalesced_notiread_syncmsg() {
    let rows = FIXTURE["vectors"].as_array().unwrap();
    assert_eq!(rows.len(), 45);
    let mut total = 0;
    let mut modified = None;
    let mut latest = BEFORE;
    for (index, row) in rows.iter().enumerate() {
        let bytes = wire(index);
        let packets = packets(&bytes);
        assert_eq!(packets.len(), if index == 4 { 2 } else { 1 });
        assert_eq!(packets[0].header.method, row["method"]);
        assert_eq!(packets[0].header.packet_id, row["packet_id"].as_u64().unwrap() as u32);
        let mut rebuilt = Vec::new();
        for packet in packets {
            total += 1;
            let method = packet.header.method.as_str();
            let id = packet.header.packet_id;
            let doc = Document::decode(&packet.body).unwrap();
            if row["dir"] == "C>S" {
                let request = match (method, id) {
                    ("CHATONROOM", 37) => winqt::chatonroom(CHAT, 1_797_759_836),
                    ("SYNCMSG", 38 | 40) => winqt::syncmsg(CHAT, 1, 3_999_956_842_401_128_449, BEFORE),
                    ("SYNCMSG", 53) => winqt::syncmsg(CHAT, 7, BEFORE, SECOND),
                    ("NOTIREAD", _) => winqt::notiread(CHAT, latest),
                    ("ACTION", _) => winqt::action(CHAT, 1),
                    ("WRITE", 42) => winqt::write(CHAT, "edit test original", 813_427_148),
                    ("WRITE", 51) => winqt::write(CHAT, "delete test", 813_427_149),
                    ("WRITE", 55) => winqt::write_share(CHAT, CHANGED, 813_427_150),
                    ("MODIFYMSG", 48) => winqt::modifymsg(CHAT, OWN, CHANGED, 1),
                    ("DELETEMSG", 54) => winqt::deletemsg(CHAT, SECOND),
                    ("GETMSGS", 46) => winqt::getmsgs(CHAT, &[EDIT]),
                    ("GETMSGS", 49) => winqt::getmsgs(CHAT, &[OWN]),
                    other => panic!("unexpected request {other:?}"),
                };
                rebuilt.extend(frame(id, method, request));
                continue;
            }
            assert_eq!(row["dir"], "S>C");
            assert_eq!(reply_status(&packet), Ok(0));
            rebuilt.extend(frame(id, method, doc.clone()));
            match method {
                "CHATONROOM" => {
                    let room = winqt::ChatOnRoomReply::parse(&doc).unwrap();
                    assert_eq!(room.l, Some(BEFORE));
                    assert!(room.member_watermarks.is_empty());
                }
                "SYNCMSG" => {
                    let sync = winqt::SyncMsgReply::parse(&doc).unwrap();
                    assert!(sync.is_ok && sync.chat_logs.is_empty());
                }
                "ACTION" | "NOTIREAD" => assert_eq!(doc, status(0)),
                "WRITE" => {
                    let reply = winqt::WriteReply::parse(&doc).unwrap();
                    assert_eq!(reply.prev_id, latest);
                    latest = reply.log_id;
                }
                "MODIFYMSG" | "SYNCMODMSG" => {
                    let edit = if method == "MODIFYMSG" {
                        ModifyMsgReply::parse(&doc).unwrap()
                    } else {
                        let Push::SyncModMsg(edit) = Push::from_packet(&packet).unwrap() else {
                            panic!("missing edit")
                        };
                        assert!(!edit.no_seen);
                        edit
                    };
                    let (target, text) = if id == 48 { (OWN, CHANGED) } else { (EDIT, "수정 후") };
                    assert_eq!(edit.chat_log.prev_id, latest);
                    assert_eq!((edit.chat_id, edit.chat_log.kind), (CHAT, 0));
                    assert_eq!(edit.feed, Feed {
                        log_id: target, target_revision: Some(1), by_host: None,
                        hidden: Some(true), feed_type: 25,
                    });
                    let log = edit.modified_chat_log;
                    assert_eq!((log.log_id, log.revision, log.message.as_str()), (target, 1, text));
                    assert_ne!(edit.log_id, target);
                    latest = edit.log_id;
                    modified = Some(log);
                }
                "DELETEMSG" | "SYNCDLMSG" => {
                    let delete = if method == "DELETEMSG" {
                        assert!(doc.get("logId").is_none());
                        DeleteMsgReply::parse(&doc).unwrap()
                    } else {
                        let Push::SyncDlMsg(delete) = Push::from_packet(&packet).unwrap() else {
                            panic!("missing deletion")
                        };
                        assert!(!delete.no_seen);
                        delete
                    };
                    assert_eq!((delete.chat_id, delete.chat_log.kind), (CHAT, 0));
                    assert_eq!(delete.chat_log.prev_id, latest);
                    assert_eq!(delete.feed, Feed {
                        log_id: if id == 54 { SECOND } else { DELETE }, target_revision: None,
                        by_host: Some(false), hidden: Some(true), feed_type: 14,
                    });
                    latest = delete.log_id;
                }
                "GETMSGS" => {
                    let reply = GetMsgsReply::parse(&doc).unwrap();
                    assert_eq!(reply.chat_logs, [modified.take().unwrap()]);
                }
                "MSG" | "DECUNREAD" => match Push::from_packet(&packet).unwrap() {
                    Push::Msg(msg) => {
                        assert_eq!(msg.chat_log.prev_id, latest);
                        latest = msg.log_id;
                    }
                    Push::DecUnread(read) => {
                        assert_eq!((read.chat_id, read.user_id, read.watermark), (CHAT, PEER, latest));
                    }
                    other => panic!("unexpected push {other:?}"),
                },
                _ => panic!("unexpected reply {method}"),
            }
        }
        assert_eq!(rebuilt, bytes);
    }
    assert_eq!((total, latest), (46, SHARED));
    assert!(modified.is_none());
}

#[test]
fn parallel_int64_arrays_document_rows_and_lenient_feeds() {
    let get = winqt::getmsgs(7, &[8, 9]);
    assert_eq!(get.get("chatIds"), Some(&Value::Array(vec![Value::Int64(7); 2])));
    assert_eq!(get.get("logIds"), Some(&Value::Array(vec![Value::Int64(8), Value::Int64(9)])));
    let row = body(14);
    let log = ChatLog::parse(match row.get("chatLog").unwrap() {
        Value::Document(log) => log,
        _ => unreachable!(),
    }).unwrap();
    for rows in [row.clone(), Document::new().push("0", Value::Document(row))] {
        let doc = status(0).push("chatLogs", Value::Document(rows));
        assert_eq!(GetMsgsReply::parse(&doc).unwrap().chat_logs, std::slice::from_ref(&log));
    }
    let feed = Feed::parse(r#"{"feedType":777,"logId":7,"hidden":"maybe","new":[{}]}"#).unwrap();
    assert_eq!((feed.feed_type, feed.log_id, feed.hidden, feed.by_host), (777, 7, None, None));
    for (code, description) in [(-210, "type not deletable"), (-211, "already deleted"), (-212, "time limit")] {
        let err = DeleteMsgReply::parse(&status(code)).unwrap_err();
        assert_eq!(err, Error::Status(code));
        assert!(err.to_string().contains(description));
    }
}

fn original() -> ChatLog {
    let mut log = ModifyMsgReply::parse(&body(25)).unwrap().modified_chat_log;
    log.message = "edit test original".into();
    log.revision = 0;
    // The fixture is fixed in time. Only synthetic cache entries use today's clock.
    log.send_at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    log
}

#[test]
fn edit_eligibility_and_tombstones_survive_late_history() {
    let mut recent = RecentLogs::default();
    let mut log = original();
    recent.remember(log.clone());
    assert_eq!(recent.editable(ME, CHAT, OWN, "  "), Err(Error::EmptyText));
    assert_eq!(recent.editable(ME, CHAT, OWN, &log.message), Err(Error::UnchangedText));
    assert_eq!(recent.editable(PEER, CHAT, OWN, CHANGED), Err(Error::NotOwnMessage));
    log.kind = 26;
    for (attach, allowed) in [("", true), (r#","attach_only":false"#, true), (r#","attach_only":true"#, false)] {
        log.attachment = format!(r#"{{"src_logId":7{attach}}}"#);
        recent.remember(log.clone());
        assert_eq!(recent.editable(ME, CHAT, OWN, CHANGED).is_ok(), allowed);
    }
    log.kind = 2;
    recent.remember(log.clone());
    assert_eq!(recent.editable(ME, CHAT, OWN, CHANGED), Err(Error::UnsupportedEditType(2)));
    log.kind = 1;
    log.send_at -= 86_400;
    recent.remember(log);
    assert_eq!(recent.editable(ME, CHAT, OWN, CHANGED), Err(Error::EditExpired));

    let feed = DeleteMsgReply::parse(&body(23)).unwrap();
    recent.remember(feed.chat_log);
    let old = winqt::MsgPush::parse(&body(20)).unwrap().chat_log;
    recent.remember(old.clone());
    recent.remember(old);
    let deleted = recent.get(CHAT, DELETE).unwrap();
    assert!(deleted.is_deleted() && deleted.message.is_empty() && deleted.attachment.is_empty());
    assert!(winqt::ReplySource::from_log(deleted).is_err());
    assert!(deleted.validate_forward().is_err());
}

#[derive(Clone, Copy)]
enum Case {
    Send,
    Receive,
    DuringReply,
}

fn run(case: Case) {
    let mut cfg = SessionConfig::new(WIN_QT, ME, "test-device".into(), "test-token".into());
    cfg.post_login = false;
    cfg.delays = Delays::ZERO;
    cfg.write_limits.min_interval = Duration::ZERO;
    cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(813_427_150).unwrap());
    if matches!(case, Case::Receive) {
        cfg.sync_state.last_log_id.insert(CHAT, SECOND);
        cfg.sync_state.read_watermarks.insert(CHAT, BEFORE);
    }
    let cache = &mut cfg.sync_state.recent_logs;
    cache.remember(original());
    let mut second = original();
    second.log_id = SECOND;
    cache.remember(second);
    for index in [14, 20] {
        cache.remember(winqt::MsgPush::parse(&body(index)).unwrap().chat_log);
    }
    run_session(cfg, case);
}

#[test]
fn modify_then_get_delete_then_write_share_consumes_one_id() {
    run(Case::Send);
}

#[test]
fn cached_edit_during_request_scrubbed_deletion_and_seven_sync_positions() {
    run(Case::Receive);
}

#[test]
fn deletion_during_action_cancels_reply_before_write() {
    run(Case::DuringReply);
}

fn fetched(target: i64, revision: i32, text: &str) -> Document {
    let log = Document::new()
        .push("chatId", Value::Int64(CHAT))
        .push("logId", Value::Int64(target))
        .push("authorId", Value::Int64(ME))
        .push("type", Value::Int32(1))
        .push("message", Value::String(text.into()))
        .push("revision", Value::Int32(revision));
    status(0).push("chatLogs", Value::Array(vec![Value::Document(log)]))
}

impl Scenario for Case {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        match self {
            Case::Send => {
                assert_eq!(request(&mut s, 3, "MODIFYMSG"), body(24));
                s.write_all(&frame(3, "MODIFYMSG", body(25))).unwrap();
                assert_eq!(request(&mut s, 4, "GETMSGS"), body(26));
                s.write_all(&frame(4, "GETMSGS", fetched(OWN, 2, "newer"))).unwrap();
                assert_eq!(request(&mut s, 5, "DELETEMSG"), body(39));
                s.write_all(&frame(5, "DELETEMSG", body(40))).unwrap();
                assert_eq!(request(&mut s, 6, "WRITE"), winqt::write_share(CHAT, "newer", 813_427_150));
                s.write_all(&frame(6, "WRITE", body(43))).unwrap();
                assert_eq!(request(&mut s, 7, "DELETEMSG"), winqt::deletemsg(CHAT, SHARED));
                s.write_all(&frame(7, "DELETEMSG", status(-211))).unwrap();
                exchange(&mut s, 8, "SETST", winqt::setst(2));
            }
            Case::Receive => {
                request(&mut s, 3, "SETST");
                s.write_all(&wire(17)).unwrap();
                assert_eq!(request(&mut s, 4, "GETMSGS"), body(18));
                // The foreground reply arrives before the automatic GETMSGS.
                s.write_all(&frame(3, "SETST", status(0))).unwrap();
                s.write_all(&frame(4, "GETMSGS", fetched(EDIT, 1, "stale tie"))).unwrap();
                s.write_all(&wire(23)).unwrap();
                // Third feed. An older GETMSGS row must not roll back the edit.
                s.write_all(&frame(401, "SYNCMODMSG", body(25))).unwrap();
                assert_eq!(request(&mut s, 5, "GETMSGS"), body(26));
                s.write_all(&frame(5, "GETMSGS", fetched(OWN, 0, "stale"))).unwrap();
                exchange(&mut s, 6, "CHATONROOM", winqt::chatonroom(CHAT, 0));
                exchange(&mut s, 7, "NOTIREAD", winqt::notiread(CHAT, SECOND));
                assert_eq!(request(&mut s, 8, "SYNCMSG"), body(36));
                let sync = status(0).push("isOK", Value::Bool(true))
                    .push("chatLogs", Value::Array(vec![Value::Document(body(20))]));
                s.write_all(&frame(8, "SYNCMSG", sync)).unwrap();
            }
            Case::DuringReply => {
                exchange(&mut s, 3, "CHATONROOM", winqt::chatonroom(CHAT, 0));
                exchange(&mut s, 4, "NOTIREAD", winqt::notiread(CHAT, 0));
                request(&mut s, 5, "ACTION");
                s.write_all(&wire(23)).unwrap();
                s.write_all(&frame(5, "ACTION", status(0))).unwrap();
                exchange(&mut s, 6, "SETST", winqt::setst(2));
            }
        }
        s.flush().unwrap();
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let stale = session.forward_source(CHAT, DELETE).unwrap().clone();
        let quote = session.reply_source(CHAT, DELETE).unwrap().clone();
        match self {
            Case::Send => {
                assert_eq!(session.edit(CHAT, EDIT, "other"), Err(Error::NotOwnMessage));
                assert_eq!(session.delete(CHAT, DELETE), Err(Error::NotOwnMessage));
                assert!(matches!(session.delete(CHAT, 1), Err(Error::MissingLog { .. })));
                assert_eq!(session.edit(CHAT, OWN, " "), Err(Error::EmptyText));
                assert_eq!(session.edit(CHAT, OWN, "edit test original"), Err(Error::UnchangedText));
                let edit = session.edit(CHAT, OWN, CHANGED).unwrap();
                assert_eq!(session.sync_state().last_log(CHAT), edit.log_id);
                assert_eq!(session.reply_source(CHAT, OWN).unwrap().message, "newer");
                assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 813_427_150);
                let delete = session.delete(CHAT, SECOND).unwrap();
                assert_eq!(delete.log_id, DELETED);
                assert!(session.forward_source(CHAT, SECOND).is_none());
                assert_eq!(session.delete(CHAT, SECOND), Err(Error::DeletedMessage));
                assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 813_427_150);
                let source = session.forward_source(CHAT, OWN).unwrap().clone();
                assert_eq!(session.forward(CHAT, &source).unwrap(), SHARED);
                assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 813_427_151);
                assert_eq!(session.sync_state().read_position(CHAT), 0);
                assert_eq!(session.delete(CHAT, SHARED), Err(Error::Status(-211)));
                assert!(session.forward_source(CHAT, SHARED).is_none());
                assert_eq!(session.sync_state().last_log(CHAT), SHARED);
                session.send_request("SETST", winqt::setst(2)).unwrap();
            }
            Case::Receive => {
                session.send_request("SETST", winqt::setst(1)).unwrap();
                assert!(matches!(session.next_event(TIMEOUT).unwrap(), Some(Push::SyncModMsg(_))));
                assert!(matches!(session.next_event(TIMEOUT).unwrap(), Some(Push::SyncDlMsg(_))));
                assert_eq!(session.reply_source(CHAT, EDIT).unwrap().message, "수정 후");
                assert!(session.reply_source(CHAT, DELETE).is_none());
                assert!(session.forward_source(CHAT, DELETE).is_none());
                assert_eq!(session.forward(CHAT, &stale), Err(Error::DeletedMessage));
                assert_eq!(session.send_reply(CHAT, &quote, "answer", None), Err(Error::DeletedMessage));
                let Some(Push::SyncModMsg(edit)) = session.next_event(TIMEOUT).unwrap() else {
                    panic!("missing own edit");
                };
                assert!(session.reply_source(CHAT, edit.log_id).is_none());
                assert!(session.forward_source(CHAT, edit.log_id).is_none());
                session.open_room(CHAT).unwrap();
                assert_eq!(session.sync_state().read_position(CHAT), SECOND);
                assert_eq!(session.reply_source(CHAT, OWN).unwrap().message, CHANGED);
                let recent = &session.sync_state().recent_logs;
                assert_eq!(recent.iter().count(), 7);
                let deleted = recent.get(CHAT, DELETE).unwrap();
                assert!(deleted.is_deleted() && deleted.message.is_empty() && deleted.attachment.is_empty());
            }
            Case::DuringReply => {
                assert_eq!(session.send_reply(CHAT, &quote, "answer", None), Err(Error::DeletedMessage));
                assert_eq!(session.sync_state().msg_id_counter.unwrap().peek(), 813_427_150);
                session.send_request("SETST", winqt::setst(2)).unwrap();
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Uncached {
    open: bool,
}

#[test]
fn only_open_rooms_fetch_uncached_edits_and_late_get_cannot_undo_delete() {
    for open in [false, true] {
        let mut cfg = SessionConfig::new(WIN_QT, ME, "test-device".into(), "test-token".into());
        cfg.post_login = false;
        cfg.delays = Delays::ZERO;
        run_session(cfg, Uncached { open });
    }
}

impl Scenario for Uncached {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        request(&mut s, 2, "LOGINLIST");
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        if self.open {
            exchange(&mut s, 3, "CHATONROOM", winqt::chatonroom(CHAT, 0));
            exchange(&mut s, 4, "NOTIREAD", winqt::notiread(CHAT, 0));
            assert_eq!(request(&mut s, 5, "SYNCMSG"), winqt::syncmsg(CHAT, 0, 0, 0));
            s.write_all(&frame(5, "SYNCMSG", body(3))).unwrap();
        }
        s.write_all(&wire(17)).unwrap();
        if self.open {
            assert_eq!(request(&mut s, 6, "GETMSGS"), body(18));
        }
        let feed = Document::new()
            .push("type", Value::Int32(0))
            .push("message", Value::String(format!(r#"{{"feedType":14,"logId":{EDIT}}}"#)));
        let delete = Document::new()
            .push("chatId", Value::Int64(CHAT))
            .push("logId", Value::Int64(DELETED))
            .push("chatLog", Value::Document(feed));
        s.write_all(&frame(301, "SYNCDLMSG", delete)).unwrap();
        if self.open {
            s.write_all(&frame(6, "GETMSGS", fetched(EDIT, 2, "too late"))).unwrap();
        }
        let read = status(0)
            .push("userId", Value::Int64(ME))
            .push("chatId", Value::Int64(CHAT))
            .push("watermark", Value::Int64(DELETED));
        s.write_all(&frame(302, "DECUNREAD", read)).unwrap();
        exchange(&mut s, if self.open { 7 } else { 3 }, "SETST", winqt::setst(2));
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        if self.open {
            session.open_room(CHAT).unwrap();
        }
        assert!(matches!(session.next_event(TIMEOUT).unwrap(), Some(Push::SyncModMsg(_))));
        assert!(matches!(session.next_event(TIMEOUT).unwrap(), Some(Push::SyncDlMsg(_))));
        assert!(matches!(session.next_event(TIMEOUT).unwrap(), Some(Push::SelfDecUnread(_))));
        let state = session.sync_state();
        let deleted = state.recent_logs.get(CHAT, EDIT).unwrap();
        assert!(deleted.is_deleted() && deleted.message.is_empty() && deleted.attachment.is_empty());
        assert_eq!((state.last_log(CHAT), state.read_position(CHAT)), (DELETED, DELETED));
        assert!(!state.has_unread(CHAT));
        session.send_request("SETST", winqt::setst(2)).unwrap();
    }
}
