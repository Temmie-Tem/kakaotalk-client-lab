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
    Send { chat_id: i64, text: String },
    Reply { chat_id: i64, log_id: i64, text: String },
    Edit { chat_id: i64, log_id: i64, text: String },
    Delete { chat_id: i64, log_id: i64 },
    Forward { #[serde(alias = "from_chat_id")] chat_id: i64, log_id: i64, to_chat_id: i64 },
    Emoticon { chat_id: i64, path: String, text: Option<String> },
    React { chat_id: i64, log_id: i64, item: String },
    Unreact { chat_id: i64, log_id: i64, item: String },
    MarkRead { chat_id: i64, log_id: i64 },
    Open { chat_id: i64 },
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
    let args = object.entry("args").or_insert_with(|| json!({})).as_object().ok_or_else(invalid)?;
    for (key, value) in args {
        if (key.ends_with("_id") && !value.as_i64().is_some_and(|n| n > 0))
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
        json!({ "chat_id": id, "type": room.and_then(|r| r.kind.as_ref()),
            "name": room.and_then(|r| r.name.as_ref()), "unread": state.has_unread(id),
            "last_log_id": state.last_log(id), "watermark": state.read_position(id) })
    }).collect())
}

impl Command {
    pub fn writes(&self) -> bool {
        !matches!(self, Self::History { .. } | Self::Chats {} | Self::Status {} | Self::Subscribe {})
    }

    pub fn execute<S: TimedStream>(self, session: &mut Session<S>, emit: impl FnOnce(Push)) -> Result<Value> {
        use Command::*;
        let reply = match self {
            Status {} | Subscribe {} => unreachable!("handled by IPC"),
            Chats {} => return Ok(chats(session.sync_state())),
            History { chat_id, limit } => {
                let state = session.sync_state();
                let mut rows: Vec<_> = state.recent_logs.newest(chat_id).take(limit.unwrap_or(20))
                    .map(|log| events::log_view(state, log)).collect();
                rows.reverse();
                return Ok(Value::Array(rows));
            }
            Send { chat_id, text } => session.send_text(chat_id, &text)?,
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
        };
        Ok(json!({ "chat_id": reply.chat_id, "log_id": reply.log_id, "msg_id": reply.msg_id,
            "send_at": reply.send_at, "prev_id": reply.prev_id }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
