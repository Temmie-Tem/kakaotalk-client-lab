use super::events;
use loco::session::{Session, SyncState};
use loco::transport::TimedStream;
use loco::winqt::{EmoticonSpec, Push};
use loco::{Error, Result};
use serde_json::{json, Value};
use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "cmd", content = "args", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Status {},
    Subscribe {},
    Chats {},
    History { chat_id: i64, limit: Option<usize> },
    Inspect { chat_id: i64, log_id: i64 },
    Send { chat_id: i64, text: String },
    SendRaw { chat_id: i64, #[serde(rename = "type")] kind: i32, msg: Option<String>, extra: Option<Value> },
    Reply { chat_id: i64, log_id: i64, text: String },
    Edit { chat_id: i64, log_id: i64, text: String },
    Delete { chat_id: i64, log_id: i64 },
    Forward { #[serde(alias = "from_chat_id")] chat_id: i64, log_id: i64, to_chat_id: i64 },
    Emoticon { chat_id: i64, path: String, text: Option<String> },
    React { chat_id: i64, log_id: i64, item: String },
    Unreact { chat_id: i64, log_id: i64, item: String },
    MarkRead { chat_id: i64, log_id: i64 },
    Open { chat_id: i64 },
    SetMemberType { chat_id: i64, user_id: i64, member_type: i32 },
    Kick { chat_id: i64, user_id: i64 },
    Unkick { chat_id: i64, kid: i64 },
}

pub fn failure(id: Option<u64>, code: &str, message: &str) -> Value {
    json!({ "id": id, "ok": false, "error": { "code": code, "message": message } })
}

pub fn success(id: u64, result: Value) -> Value {
    json!({ "id": id, "ok": true, "result": result })
}

pub fn parse(line: &[u8]) -> std::result::Result<(u64, Command), Value> {
    let mut input: Value = serde_json::from_slice(line)
        .map_err(|_| failure(None, "bad_request", "invalid JSON"))?;
    let id = input.get("id").and_then(Value::as_u64)
        .ok_or_else(|| failure(None, "bad_request", "expected a nonnegative integer id"))?;
    let object = input.as_object_mut().unwrap();
    object.remove("id");
    if matches!(object.get("cmd").and_then(Value::as_str), Some(
        "send_photo" | "send_photos" | "send_file" | "send_media" | "send_video" | "send_audio"
        | "send-photo" | "send-file" | "photo" | "file" | "media"
    )) {
        return Err(failure(Some(id), "not_supported", "media upload is disabled"));
    }
    let invalid = || failure(Some(id), "bad_request", "unknown command or invalid arguments");
    let raw = object.get("cmd").and_then(Value::as_str) == Some("send_raw");
    let args = object.entry("args").or_insert_with(|| json!({})).as_object().ok_or_else(invalid)?;
    // Option fields would otherwise treat an explicit null as an omitted field.
    if raw && args.get("msg").is_some_and(Value::is_null) { return Err(invalid()); }
    if raw && args.get("extra").is_some_and(Value::is_null) {
        return Err(failure(Some(id), "raw_rejected", "extra must be an object"));
    }
    for (key, value) in args {
        if ((key.ends_with("_id") || key == "kid") && !value.as_i64().is_some_and(|n| n > 0))
            || (key == "limit" && !matches!(value.as_u64(), Some(1..=100))) {
            return Err(invalid());
        }
    }
    Ok((id, serde_json::from_value(input).map_err(|_| invalid())?))
}

pub struct Rate {
    max: usize,
    attempts: VecDeque<Instant>,
}
impl Rate {
    pub fn new(max: usize) -> Self {
        Self { max, attempts: VecDeque::new() }
    }
    pub fn record(&mut self, now: Instant) -> Result<()> {
        while self.attempts.front().is_some_and(|&t| now.duration_since(t) >= Duration::from_secs(60)) {
            self.attempts.pop_front();
        }
        if self.attempts.len() >= self.max { return Err(Error::RateLimited); }
        self.attempts.push_back(now);
        Ok(())
    }
}

fn chats(state: &SyncState) -> Value {
    let ids: BTreeSet<_> = state.rooms.keys().chain(state.last_log_id.keys()).chain(state.read_watermarks.keys()).collect();
    Value::Array(ids.into_iter().map(|&id| {
        let room = state.rooms.get(&id);
        let mut row = json!({ "chat_id": id, "type": room.and_then(|r| r.kind.as_ref()),
            "name": room.and_then(|r| r.name.as_ref()), "unread": state.has_unread(id),
            "last_log_id": state.last_log(id), "watermark": state.read_position(id) });
        if room.is_some_and(|r| r.team) { row["team"] = json!(true); }
        row
    }).collect())
}

fn type_name(kind: i32) -> String {
    let name = match kind & !0x4000 {
        0 => "feed",
        1 => "text",
        2 => "photo",
        3 => "video",
        4 => "contact?",
        5 => "audio",
        12 | 20 | 25 => "emoticon",
        17 => "profile",
        18 => "file",
        26 => "reply",
        27 => "multi-photo",
        51 | 52 => "call",
        71 => "card",
        72 => "alimtalk",
        96 => "calendar",
        100 => "template card",
        _ => "unknown",
    };
    if kind & 0x4000 != 0 { format!("deleted:{name}") } else { name.into() }
}

// Only this explicit local lookup may return unmasked attachments.
pub fn inspect(id: u64, state: &SyncState, chat_id: i64, log_id: i64) -> Value {
    let Some(log) = state.recent_logs.get(chat_id, log_id) else {
        return failure(Some(id), "not_found", "log not in cache");
    };
    let mut view = events::log_view(state, log);
    // Preserve whitespace and URLs locally, keeping hidden and deleted bodies omitted.
    if let Some(message) = view.get_mut("message") {
        *message = json!(log.message);
    } else if log.kind == 0 && !log.is_deleted() && !state.is_hidden(log.chat_id, log.log_id) {
        // Feed bodies (host change, joins) are JSON and stay out of events; local inspect parses them.
        view["message"] = serde_json::from_str(&log.message).unwrap_or_else(|_| json!(log.message));
    }
    view["type_name"] = json!(type_name(log.kind));
    view["attachment"] = if log.attachment.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&log.attachment).unwrap_or_else(|_| json!({ "_raw_len": log.attachment.len() }))
    };
    success(id, view)
}

impl Command {
    pub fn writes(&self) -> bool {
        !matches!(self, Self::History { .. } | Self::Inspect { .. } | Self::Chats {} | Self::Status {} | Self::Subscribe {})
    }

    pub fn execute<S: TimedStream>(self, session: &mut Session<S>, emit: impl FnOnce(Push)) -> Result<Value> {
        use Command::*;
        let reply = match self {
            Status {} | Subscribe {} => unreachable!("handled by IPC"),
            Inspect { .. } => unreachable!("handled directly from the cache"),
            Chats {} => return Ok(chats(session.sync_state())),
            History { chat_id, limit } => {
                let state = session.sync_state();
                let mut rows: Vec<_> = state.recent_logs.newest(chat_id).take(limit.unwrap_or(20))
                    .map(|log| events::log_view(state, log)).collect();
                rows.reverse();
                return Ok(Value::Array(rows));
            }
            Send { chat_id, text } => session.send_text(chat_id, &text)?,
            SendRaw { chat_id, kind, msg, extra } => {
                session.send_raw(chat_id, kind, msg.as_deref().unwrap_or_default(), extra.as_ref())?
            }
            Reply { chat_id, log_id, text } => {
                let source = session.reply_source(chat_id, log_id).cloned()
                    .ok_or(Error::MissingLog { chat: chat_id, log: log_id })?;
                session.send_reply(chat_id, &source, &text, None)?
            }
            Edit { chat_id, log_id, text } => {
                let edited = session.edit(chat_id, log_id, &text)?;
                return Ok(json!({ "chat_id": chat_id, "log_id": log_id, "revision": edited.modified_chat_log.revision }));
            }
            Delete { chat_id, log_id } => {
                session.delete(chat_id, log_id)?;
                return Ok(json!({ "chat_id": chat_id, "log_id": log_id }));
            }
            Forward { chat_id, log_id, to_chat_id } => {
                let source = session.forward_source(chat_id, log_id).cloned()
                    .ok_or(Error::MissingLog { chat: chat_id, log: log_id })?;
                let log = session.forward(to_chat_id, &source)?;
                return Ok(json!({ "chat_id": to_chat_id, "log_id": log }));
            }
            Emoticon { chat_id, path, text } => session.send_emoticon(chat_id, &EmoticonSpec::new(path), text.as_deref())?,
            React { chat_id, log_id, ref item } | Unreact { chat_id, log_id, ref item } => {
                let snapshot = if matches!(self, React { .. }) {
                    session.add_reaction(chat_id, log_id, item)?
                } else {
                    session.remove_reaction(chat_id, log_id, item)?
                };
                if let Some(push) = snapshot { emit(push); }
                return Ok(json!({ "chat_id": chat_id, "log_id": log_id }));
            }
            MarkRead { chat_id, log_id } => {
                session.request_read(chat_id, log_id)?;
                return Ok(json!({ "chat_id": chat_id, "log_id": log_id }));
            }
            Open { chat_id } => {
                session.request_open(chat_id)?;
                return Ok(json!({ "chat_id": chat_id }));
            }
            Kick { chat_id, user_id } => {
                let kid = session.kick_member(chat_id, user_id)?;
                return Ok(json!({ "chat_id": chat_id, "user_id": user_id, "kid": kid }));
            }
            Unkick { chat_id, kid } => {
                session.unkick_member(chat_id, kid)?;
                return Ok(json!({ "chat_id": chat_id, "kid": kid }));
            }
            SetMemberType { chat_id, user_id, member_type } => {
                session.set_member_type(chat_id, user_id, member_type)?;
                return Ok(json!({ "chat_id": chat_id, "user_id": user_id, "member_type": member_type }));
            }
        };
        Ok(json!({ "chat_id": reply.chat_id, "log_id": reply.log_id, "msg_id": reply.msg_id,
            "send_at": reply.send_at, "prev_id": reply.prev_id }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_chat_admin_arguments_and_budget() {
        let command = |cmd: &str, args: Value| parse(json!({"id":3,"cmd":cmd,"args":args}).to_string().as_bytes());
        for (cmd, args, target) in [
            ("set_member_type", json!({"chat_id":7,"user_id":8,"member_type":4}), "user_id"),
            ("kick", json!({"chat_id":7,"user_id":8}), "user_id"),
            ("unkick", json!({"chat_id":7,"kid":8}), "kid"),
        ] {
            let (id, parsed) = command(cmd, args.clone()).unwrap();
            assert_eq!(id, 3);
            assert!(parsed.writes());
            for key in ["chat_id", target] {
                for n in [0, -1] {
                    let mut invalid = args.clone();
                    invalid[key] = json!(n);
                    assert_eq!(command(cmd, invalid).unwrap_err()["error"]["code"], "bad_request", "{cmd} {key}={n}");
                }
            }
        }
    }

    #[test]
    fn raw_write_arguments_and_budget() {
        let raw = |args| parse(json!({"id":3,"cmd":"send_raw","args":args}).to_string().as_bytes());
        let (_, cmd) = raw(json!({"chat_id":7,"type":71,"extra":{"P":{}}})).unwrap();
        assert!(cmd.writes());
        assert_eq!(raw(json!({"chat_id":7,"type":1,"msg":false})).unwrap_err()["error"]["code"], "bad_request");
        assert_eq!(raw(json!({"chat_id":7,"type":1,"extra":null})).unwrap_err()["error"]["code"], "raw_rejected");
    }

    #[test]
    fn inspect_parses_all_json_shapes_and_names_deleted_kinds() {
        use loco::bson::{Document, Value as Bson};
        let row = Document::new().push("chatId", Bson::Int64(7)).push("logId", Bson::Int64(8))
            .push("type", Bson::Int32(71)).push("message", Bson::String("a\n  b".into()));
        let mut log = loco::winqt::ChatLog::parse(&row).unwrap();
        let mut state = SyncState::default();
        assert!(!Command::Inspect { chat_id: 7, log_id: 8 }.writes());
        for (raw, expected) in [
            ("", Value::Null), ("null", Value::Null), ("false", json!(false)), ("0", json!(0)),
            (r#""text""#, json!("text")), ("[1,{}]", json!([1,{}])), ("한", json!({"_raw_len":3})),
        ] {
            log.attachment = raw.into();
            state.recent_logs.remember(log.clone());
            let result = inspect(1, &state, 7, 8);
            assert_eq!(result["result"].get("attachment"), Some(&expected));
            assert_eq!(result["result"]["message"], "a\n  b");
            assert_eq!(result["result"]["type_name"], "card");
        }
        let mut feed = log.clone();
        feed.kind = 0;
        feed.message = r#"{"feedType":15}"#.into();
        assert!(events::log_view(&state, &feed).get("message").is_none());
        state.recent_logs.remember(feed);
        assert_eq!(inspect(1, &state, 7, 8)["result"]["message"], json!({"feedType":15}));
        log.kind |= 0x4000;
        state.recent_logs.remember(log);
        let result = inspect(1, &state, 7, 8);
        assert_eq!(result["result"]["type_name"], "deleted:card");
        assert!(result["result"].get("message").is_none());
        assert!(result["result"]["attachment"].is_null());
        assert_eq!(type_name(999), "unknown");
        assert_eq!(type_name(0x4000 | 999), "deleted:unknown");
    }

    #[test]
    fn bounded_history_ids_and_arguments() {
        assert!(matches!(parse(br#"{"id":3,"cmd":"history","args":{"chat_id":7,"limit":100}}"#), Ok((3, Command::History { .. }))));
        for args in [json!({ "chat_id": 2, "limit": 101 }), json!({ "chat_id": 0 }), json!({ "chat_id": 1, "limit": -1 }),
            json!({ "chat_id": 7, "extra": true })] {
            let line = json!({ "id": 8, "cmd": "history", "args": args }).to_string();
            let error = parse(line.as_bytes()).unwrap_err();
            assert_eq!(error["id"], 8);
            assert_eq!(error["error"]["code"], "bad_request");
        }
    }

    #[test]
    fn cap_is_rolling_and_survives_relogin() {
        let mut rate = Rate::new(2);
        let t = Instant::now();
        rate.record(t).unwrap();
        rate.record(t + Duration::from_secs(5)).unwrap();
        assert_eq!(rate.record(t + Duration::from_secs(59)), Err(Error::RateLimited));
        rate.record(t + Duration::from_secs(60)).unwrap();
        assert_eq!(rate.record(t + Duration::from_secs(61)), Err(Error::RateLimited));
    }
}
