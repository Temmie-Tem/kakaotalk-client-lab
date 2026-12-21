use super::*;
use commands::Command;
use harness::{exchange, frame, request, run_session, status, Scenario};
use loco::bson::{Document, Value};
use loco::profile::WIN_QT;
use loco::winqt;
use rustls::{ServerConnection, StreamOwned};
use serde_json::json;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Fake {
    done: mpsc::SyncSender<()>,
    wait: Arc<Mutex<Receiver<()>>>,
}

impl Scenario for Fake {
    fn serve<S: Read + Write>(self, mut peer: StreamOwned<ServerConnection, S>) {
        request(&mut peer, 2, "LOGINLIST");
        let chat = Document::new().push("c", Value::Int64(7))
            .push("t", Value::String("Direct".into()))
            .push("name", Value::String("test".into()))
            .push("ll", Value::Int64(42));
        let welcome = status(0).push("chatDatas", Value::Array(vec![Value::Document(chat)]));
        let log = Document::new().push("authorId", Value::Int64(17))
            .push("type", Value::Int32(1)).push("message", Value::String("hello".into()))
            .push("attachment", Value::String("private attachment".into()));
        let push = status(0).push("chatId", Value::Int64(7)).push("logId", Value::Int64(42))
            .push("chatLog", Value::Document(log));
        peer.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();
        peer.write_all(&frame(100, "MSG", push)).unwrap();
        peer.flush().unwrap();
        exchange(&mut peer, 3, "CHATONROOM", winqt::chatonroom(7, 0));
        exchange(&mut peer, 4, "NOTIREAD", winqt::notiread(7, 40));
        // Rejected input for room 8 consumes no packets before the valid WRITE to room 9.
        exchange(&mut peer, 5, "CHATONROOM", winqt::chatonroom(9, 0));
        exchange(&mut peer, 6, "NOTIREAD", winqt::notiread(9, 0));
        exchange(&mut peer, 7, "ACTION", winqt::action(9, 1));
        assert_eq!(request(&mut peer, 8, "WRITE"), winqt::write_raw(9, 1, "", r#"{"x":1}"#.into(), 41));
        let rejection = status(-203).push("errMsg", Value::String("test reason".into()));
        peer.write_all(&frame(8, "WRITE", rejection)).unwrap();
        self.wait.lock().unwrap().recv_timeout(common::TIMEOUT).unwrap();
        let kick = status(0).push("reason", Value::Int32(3))
            .push("errMsg", Value::String("모바일 카카오톡에서 원격 로그아웃 하였습니다.".into()));
        peer.write_all(&frame(101, "KICKOUT", kick)).unwrap();
        peer.flush().unwrap();
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let (tx, jobs) = mpsc::sync_channel(8);
        let (reply, responses) = mpsc::sync_channel(8);
        let commands = [
            Command::MarkRead { chat_id: 7, log_id: 40 },
            Command::History { chat_id: 7, limit: Some(1) },
            Command::Chats {},
            Command::SendRaw { chat_id: 8, kind: 71, msg: None, extra: Some(json!({"P":{"A":{}}})) },
            Command::Inspect { chat_id: 7, log_id: 42 },
            Command::Inspect { chat_id: 8, log_id: 42 },
            Command::SendRaw { chat_id: 9, kind: 1, msg: None, extra: Some(json!({"x":1})) },
            Command::Send { chat_id: 7, text: "over cap".into() },
        ];
        let count = commands.len();
        for (id, command) in commands.into_iter().enumerate() {
            tx.try_send(Job { id: id as u64, command, reply: reply.clone() }).unwrap();
        }
        let worker = std::thread::spawn(move || {
            let mut rows = vec![];
            for _ in 0..count {
                rows.push(responses.recv_timeout(common::TIMEOUT).unwrap());
            }
            self.done.send(()).unwrap();
            rows
        });
        let mut saved = SyncState::default();
        let hub = Hub::new(json!({"state":"online"}));
        let result = serve_session(session, jobs, &hub, &mut Rate::new(3), |state| {
            saved = state.clone();
            Ok(())
        });
        assert_eq!(result, Err(Error::SessionEnded("KICKOUT")));
        let stopped = State::Stopped(result.unwrap_err());
        let event = events::state(&stopped, 12, session.kickout.get());
        assert_eq!(event["reason"], "KICKOUT");
        assert_eq!(event["kick_reason"], 3);
        assert_eq!(event["kick_message"], "모바일 카카오톡에서 원격 로그아웃 하였습니다.");
        assert_eq!(session.typing(7), Err(Error::SessionEnded("KICKOUT")));
        let rows = worker.join().unwrap();
        assert_eq!(rows[0]["ok"], true);
        assert_eq!(rows[1]["result"][0]["message"], "hello");
        assert!(!rows[1].to_string().contains("private attachment"));
        assert_eq!(rows[2]["result"][0]["name"], "test");
        assert_eq!(rows[2]["result"][0]["type"], "Direct");
        assert!(rows[2]["result"][0].get("team").is_none());
        assert_eq!(rows[2]["result"][0]["unread"], true);
        assert_eq!(rows[3]["error"]["code"], "raw_rejected");
        assert_eq!(rows[6]["error"]["code"], "status");
        let reason = rows[6]["error"]["message"].as_str().unwrap();
        assert!(reason.contains("-203") && reason.contains("test reason"));
        assert_eq!(rows[7]["error"]["code"], "rate_limited");
        assert!(rows[1]["result"][0].get("attachment").is_none());
        let mut expected = rows[1]["result"][0].clone();
        expected["type_name"] = json!("text");
        expected["attachment"] = json!({ "_raw_len": 18 });
        assert_eq!(rows[4], success(4, expected));
        assert_eq!(rows[5]["error"]["code"], "not_found");
        assert_eq!(saved.read_position(7), 40);
        assert_eq!(saved.last_log(7), 42);
    }
}

#[test]
fn one_session_serves_cache_and_explicit_read_then_observes_kickout() {
    let (done, wait) = mpsc::sync_channel(1);
    let mut cfg = SessionConfig::new(WIN_QT, 12, "test-device".into(), "test-token".into());
    cfg.post_login = false;
    cfg.delays = loco::session::Delays::ZERO;
    cfg.sync_state.msg_id_counter = Some(loco::session::MsgIdCounter::new(41).unwrap());
    run_session(cfg, Fake { done, wait: Arc::new(Mutex::new(wait)) });
}

#[test]
fn kickout_keeps_zero_and_omits_missing_fields() {
    let stopped = State::Stopped(Error::SessionEnded("KICKOUT"));
    let kick = Kickout { reason: Some(0), message: None };
    let event = events::state(&stopped, 7, Some(&kick));
    assert_eq!(event["kick_reason"], 0);
    assert!(event.get("kick_message").is_none());
    let event = events::state(&stopped, 7, Some(&Kickout::default()));
    assert!(event.get("kick_reason").is_none() && event.get("kick_message").is_none());
}

#[test]
fn stop_state_never_includes_server_help_text_or_urls() {
    let error = Error::JoinRateLimited {
        err_msg: "secret".into(), err_url: "secret".into(), err_url_label: "secret".into(),
    };
    let event = events::state(&State::Stopped(error), 7, None);
    assert_eq!(event["status"], -336);
    assert!(!event.to_string().contains("secret"));
}

#[test]
fn http_tick_defaults_on_unless_disabled() {
    assert!(http_tick_enabled(None));
    assert!(http_tick_enabled(Some("1")));
    assert!(!http_tick_enabled(Some("0")));
}

#[test]
fn reconnect_loads_saved_cursor_and_requires_explicit_renewal_opt_in() {
    let root = env::temp_dir().join(format!("loco-actor-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let config = root.join("dummy.json");
    std::fs::write(&config, br#"{"user_id":7,"duuid":"demo","oauth_token":"dummy","refresh_token":"fixture"}"#).unwrap();
    let path = state::path_for(&config);
    let mut saved = SyncState::default();
    saved.last_log_id.insert(9, 100);
    for renew in [false, true, false] {
        persist(&path, 7, &saved).unwrap();
        let mut cfg = SessionConfig::from_file(WIN_QT, &config).unwrap();
        assert!(cfg.renewal.is_some());
        prepare_login(&mut cfg, renew, &path).unwrap();
        assert_eq!(cfg.renewal.is_some(), renew);
        assert_eq!(cfg.sync_state, saved);
        *saved.last_log_id.get_mut(&9).unwrap() += 1;
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[derive(Clone, Copy)]
struct TeamRoom { first: bool }

impl Scenario for TeamRoom {
    fn serve<S: Read + Write>(self, mut peer: StreamOwned<ServerConnection, S>) {
        request(&mut peer, 2, "LOGINLIST");
        let room = Document::new().push("c", Value::Int64(7))
            .push("t", Value::String("MultiChat".into())).push("mmr", Value::Int64(5));
        let login = status(0).push("chatDatas", Value::Array(vec![Value::Document(room)]));
        peer.write_all(&frame(2, "LOGINLIST", login)).unwrap();
        exchange(&mut peer, 3, "SETST", winqt::setst(1));
        let mut id = 4;
        if self.first {
            assert_eq!(request(&mut peer, id, "GETMETAS"), winqt::getmetas(&[7]));
            let name = Document::new().push("type", Value::Int32(3)).push("content", Value::String("team".into()));
            let team = Document::new().push("type", Value::Int32(15));
            let row = Document::new().push("c", Value::Int64(7))
                .push("ms", Value::Array(vec![Value::Document(name), Value::Document(team)]));
            let reply = status(0).push("mss", Value::Array(vec![Value::Document(row)]));
            peer.write_all(&frame(id, "GETMETAS", reply)).unwrap();
            id += 1;
        }
        exchange(&mut peer, id, "GETTOKEN", winqt::gettoken());
        request(&mut peer, id + 1, "BLSYNC");
        exchange(&mut peer, id + 2, "MCHATLOGS", winqt::mchatlogs(&[7], &[0]));
        if !self.first {
            let name = Document::new().push("type", Value::Int32(3)).push("content", Value::String("new".into()));
            let change = Document::new().push("chatId", Value::Int64(7)).push("meta", Value::Document(name));
            peer.write_all(&frame(100, "CHGMETA", change)).unwrap();
        }
        peer.flush().unwrap();
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        let chats = Command::Chats {}.execute(session, |_| unreachable!()).unwrap();
        assert_eq!(chats[0]["name"], "team");
        assert_eq!(chats[0]["team"], true);
        if !self.first {
            session.next_event(common::TIMEOUT).unwrap();
            assert!(session.take_control_update());
            assert_eq!(session.sync_state().rooms[&7].name.as_deref(), Some("new"));
        }
    }
}

#[test]
fn old_room_fetches_metas_once_even_with_current_revision() {
    let path = env::temp_dir().join(format!("loco-metas-{}.state", std::process::id()));
    std::fs::write(&path, r#"{"user_id":12,"last_log_id":{},"meta_revision":{"7":5},"rooms":{"7":{"kind":"MultiChat"}}}"#).unwrap();
    for first in [true, false] {
        let mut cfg = SessionConfig::new(WIN_QT, 12, "device".into(), "test".into());
        cfg.delays = loco::session::Delays::ZERO;
        cfg.sync_state = state::load(&path, 12).unwrap();
        let saved = run_session(cfg, TeamRoom { first });
        state::save(&path, 12, &saved).unwrap();
    }
    std::fs::remove_file(path).unwrap();
}
