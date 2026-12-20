#[path = "../examples/live/state.rs"]
mod state;

use std::fs;
use std::io::ErrorKind;

use loco::session::SyncState;

#[test]
fn private_state_round_trip_and_account_binding() {
    let dir = std::env::temp_dir().join(format!("loco-sync-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    assert_eq!(state::path_for(&dir.join("dummy.json")), dir.join("dummy.json.sync.json"));
    let path = dir.join("dummy.state");
    let mut cursors = state::load(&path, 42).unwrap();
    assert_eq!(cursors, SyncState::default());
    cursors.last_log_id.insert(i64::MAX, i64::MAX - 1);
    cursors.meta_revision.insert(9, 0);
    cursors.room_tokens.insert(9, 1_797_759_836);
    cursors.read_watermarks.insert(9, i64::MAX - 1);
    state::save(&path, 42, &cursors).unwrap();
    assert_eq!(state::load(&path, 42).unwrap(), cursors);
    assert_eq!(state::load(&path, 43).unwrap_err().kind(), ErrorKind::InvalidData);
    cursors.meta_revision.insert(9, 5);
    state::save(&path, 42, &cursors).unwrap();
    assert_eq!(state::load(&path, 42).unwrap(), cursors);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    fs::write(&path, b"{").unwrap();
    assert_eq!(state::load(&path, 42).unwrap_err().kind(), ErrorKind::InvalidData);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn old_state_seeds_once_and_saved_counter_resumes() {
    let dir = std::env::temp_dir().join(format!("loco-counter-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("counter.state");
    let old = r#"{"user_id":42,"last_log_id":{"7":8},"meta_revision":{}}"#;
    fs::write(&path, old).unwrap();
    let mut cursors = state::load(&path, 42).unwrap();
    assert_eq!(cursors.msg_id_counter, None);
    assert!(cursors.room_tokens.is_empty());
    assert_eq!(cursors.read_position(7), 0);
    assert!(cursors.has_unread(7));
    let id = cursors.msg_id_counter.get_or_insert_default().take();
    assert!(id > 0);
    state::save(&path, 42, &cursors).unwrap();
    let loaded = state::load(&path, 42).unwrap();
    assert_eq!(loaded.last_log(7), 8);
    assert_eq!(loaded.msg_id_counter.unwrap().take(), id.checked_add(1).unwrap_or(1));

    for invalid in ["0", "-1", "2147483648", "1.5", r#""123""#] {
        let data = format!(r#"{},"next_msg_id":{invalid}}}"#, old.strip_suffix('}').unwrap());
        fs::write(&path, data).unwrap();
        assert_eq!(state::load(&path, 42).unwrap_err().kind(), ErrorKind::InvalidData);
    }
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn recent_logs_evict_by_id_per_chat_and_exclude_call_signaling() {
    use loco::bson::{Document, Value};
    use loco::session::RECENT_LOGS_PER_CHAT;
    use loco::winqt::ChatLog;

    let dir = std::env::temp_dir().join(format!("loco-recent-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("recent.state");
    let mut state = SyncState::default();
    let mut log = ChatLog::parse(&Document::new()
        .push("chatId", Value::Int64(8))
        .push("logId", Value::Int64(1))
        .push("type", Value::Int32(1))
        .push("authorId", Value::Int64(17))
        .push("message", Value::String("hello".into()))).unwrap();
    state.recent_logs.remember(log.clone());
    log.chat_id = 7;
    let newest = RECENT_LOGS_PER_CHAT as i64 + 1;
    for id in (1..=newest).rev() {
        log.log_id = id;
        state.recent_logs.remember(log.clone());
    }
    log.log_id = newest;
    log.message = "updated".into();
    state.recent_logs.remember(log.clone());
    assert_eq!(state.recent_logs.iter().count(), RECENT_LOGS_PER_CHAT + 1);
    assert_eq!(state.recent_logs.get(7, 1), None);
    assert_eq!(state.recent_logs.get(8, 1).unwrap().message, "hello");
    assert_eq!(state.recent_logs.get(7, newest), Some(&log));
    let selection = loco::winqt::MyReaction { kind: 2, item: "1200509_029".into() };
    let update = loco::session::ReactionState {
        revision: 1, reactions: vec![], mine: Some(vec![selection.clone()]),
    };
    state.recent_logs.update_reactions(7, newest, update);
    state.recent_logs.update_reactions(7, newest, loco::session::ReactionState {
        revision: 2, reactions: vec![], mine: None,
    });
    state.recent_logs.remember(log.clone());
    assert_eq!(state.recent_logs.reactions(7, newest).unwrap().mine, Some(vec![selection]));

    log.log_id += 1;
    log.kind = 51;
    log.message = r#"{"cdrToken":"private-marker"}"#.into();
    log.attachment = log.message.clone();
    state.recent_logs.remember(log.clone());
    assert!(state.recent_logs.get(7, log.log_id).is_none());
    state::save(&path, 42, &state).unwrap();
    let data = fs::read_to_string(&path).unwrap();
    assert!(!data.contains("private-marker"));
    assert_eq!(state::load(&path, 42).unwrap(), state);

    // Apply the same rules when loading an oversized file or a stale call row.
    let mut data: serde_json::Value = serde_json::from_str(&data).unwrap();
    let rows = data["recent_logs"].as_array_mut().unwrap();
    rows.push(serde_json::json!(log));
    log.kind = 1;
    log.log_id = 1;
    log.message.clear();
    log.attachment.clear();
    rows.push(serde_json::json!(log));
    fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    assert_eq!(state::load(&path, 42).unwrap(), state);
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
