//! Explicit display fields only. Never serialize raw BSON, credentials, signed
//! attachments, call signaling, access codes or Pilsner response bodies.
use loco::session::{Kickout, SyncState};
use loco::supervisor::State;
use loco::winqt::{display_text, display_url, ChatLog, Push, VoiceRoomMeta};
use loco::Error;
use serde_json::{json, Value};

pub fn reason(error: &Error) -> String {
    match error {
        Error::JoinRateLimited { .. } => "join rate limited (-336)".into(),
        Error::SessionEnded(method) => method.to_string(),
        _ => error.to_string(),
    }
}

pub fn state(state: &State, user: i64, kickout: Option<&Kickout>) -> Value {
    let (name, error) = match state {
        State::Connecting => ("connecting", None),
        State::Online => ("online", None),
        State::Disconnected(e) => ("disconnected", Some(e)),
        State::Backoff(_) => ("backoff", None),
        State::Stopped(e) => ("stopped", Some(e)),
    };
    let mut v = json!({ "event": "state", "state": name, "user_id": user });
    if let State::Backoff(wait) = state { v["delay_ms"] = json!(wait.as_millis()); }
    if let (State::Stopped(Error::SessionEnded("KICKOUT")), Some(kick)) = (state, kickout) {
        if let Some(n) = kick.reason { v["kick_reason"] = json!(n); }
        if let Some(msg) = &kick.message { v["kick_message"] = json!(msg); }
    }
    if let Some(e) = error {
        v["reason"] = json!(reason(e));
        v["code"] = json!(e.code());
        v["status"] = match e {
            Error::Status(n) => json!(n),
            Error::HttpStatus(n) | Error::ProxyStatus(n) => json!(n),
            Error::JoinRateLimited { .. } => json!(-336),
            Error::Kicked => json!(-810),
            Error::NotMember => json!(-815),
            Error::OnlyHostCanDelete => json!(-805),
            _ => Value::Null,
        };
    }
    v
}

pub fn log_view(state: &SyncState, log: &ChatLog) -> Value {
    let hidden = state.is_hidden(log.chat_id, log.log_id);
    let mut v = json!({ "chat_id": log.chat_id, "log_id": log.log_id, "kind": log.kind,
        "author_id": log.author_id, "send_at": log.send_at, "msg_id": log.msg_id, "prev_id": log.prev_id,
        "revision": log.revision, "scope": log.scope, "thread_id": log.thread_id,
        "hidden": hidden, "deleted": log.is_deleted() });
    if !hidden && !log.is_deleted() && !matches!(log.kind, 0 | 51 | 52) {
        v["message"] = json!(display_text(&log.message));
        v["forwarded"] = json!(log.is_forwarded());
        if let Some(reply) = log.reply() { v["src_log_id"] = json!(reply.src_log_id); }
        if let Some(rx) = state.recent_logs.reactions(log.chat_id, log.log_id) { v["reactions"] = json!(rx); }
    }
    v
}

pub fn push(state: &SyncState, push: &Push) -> Option<Value> {
    use Push::*;
    Some(match push {
        Msg(m) => json!({ "event": "message", "chat_id": m.chat_id, "log_id": m.log_id,
            "chat_log": log_view(state, &m.chat_log), "no_seen": m.no_seen, "silence": m.silence,
            "push_alert": m.push_alert, "author_nickname": m.author_nickname, "noti_read": m.noti_read, "link_id": m.link_id }),
        SyncModMsg(m) => json!({ "event": "message", "action": "edit", "chat_id": m.chat_id, "log_id": m.feed.log_id,
            "feed_log_id": m.log_id, "chat_log": log_view(state, &m.modified_chat_log) }),
        SyncDlMsg(m) => json!({ "event": "message", "action": "delete", "chat_id": m.chat_id, "log_id": m.feed.log_id, "feed_log_id": m.log_id }),
        DecUnread(r) | SelfDecUnread(r) => json!({ "event": "read", "chat_id": r.chat_id, "user_id": r.user_id,
            "watermark": r.watermark, "service_id": r.service_id, "own": matches!(push, SelfDecUnread(_)) }),
        SyncAction(a) => json!({ "event": "typing", "user_id": a.user_id, "chat_id": a.chat_id, "kind": a.kind, "log_id": a.log_id }),
        Reactions { chat_id, link_id, log_id, revision, reactions, mine } => json!({ "event": "reaction",
            "chat_id": chat_id, "link_id": link_id, "log_id": log_id, "revision": revision, "reactions": reactions, "mine": mine }),
        MemberJoined(_) | MemberLeft(_) | MemberKicked(_) | Kicked(_) | MemberTypeChanged(_) | SyncMemType(_) => {
            let feed = push.member_feed()?;
            let action = match push {
                MemberJoined(_) => "join", MemberLeft(_) => "leave", MemberKicked(_) => "kick", Kicked(_) => "kicked", _ => "role",
            };
            json!({ "event": "member", "action": action, "chat_id": feed.chat_log.chat_id,
                "log_id": feed.chat_log.log_id, "feed_type": feed.feed_type, "members": feed.members })
        }
        SyncLinkUp(l) | LinkUpdated(l) => json!({ "event": "openchat", "action": "link", "link_id": l.link_id,
            "name": l.name, "description": l.description, "host": l.host, "otk": l.otk }),
        StaffOnlyTalk { chat_id, log_id, event_type } => json!({ "event": "openchat", "action": "staff_only",
            "chat_id": chat_id, "log_id": log_id, "event_type": event_type }),
        VoiceRoom { chat_id, revision, meta } => {
            let meta = match meta {
                VoiceRoomMeta::State { liveon, title, call_id, start_time, update_time, blind } => json!({
                    "liveon": liveon, "title": title, "call_id": call_id, "start_time": start_time, "update_time": update_time, "blind": blind }),
                VoiceRoomMeta::Count(count) => json!({ "count": count }),
            };
            json!({ "event": "openchat", "action": "voice_room", "chat_id": chat_id, "revision": revision, "meta": meta })
        }
        SyncLinkPf(p) => json!({ "event": "openchat", "action": "profile", "chat_id": p.chat_id, "link_id": p.link_id, "member": p.olu.member }),
        Hidden(f) => json!({ "event": "openchat", "action": "hidden", "chat_id": f.chat_log.chat_id,
            "log_id": f.log_id, "chat_log_infos": f.chat_log_infos, "cover_type": f.cover_type, "hidden": f.hidden }),
        Bots { chat_id, bots, author_id, revision } => json!({ "event": "openchat", "action": "bots", "chat_id": chat_id,
            "bots": bots, "author_id": author_id, "revision": revision }),
        BotChanged { chat_id, log_id, added, bot, by } => json!({ "event": "openchat", "action": "bot_changed", "chat_id": chat_id,
            "log_id": log_id, "added": added, "bot": { "user_id": bot.user_id, "nick": bot.nick }, "by": { "user_id": by.user_id, "nick": by.nick } }),
        Notice { chat_id, log_id, web_link } => json!({ "event": "openchat", "action": "notice", "chat_id": chat_id,
            "log_id": log_id, "web_link": display_url(web_link) }),
        Feed { chat_id, log_id, feed_type } => json!({ "event": "message", "action": "feed", "chat_id": chat_id, "log_id": log_id, "feed_type": feed_type }),
        ChatMeta { chat_id, metas } => json!({ "event": "openchat", "action": "meta", "chat_id": chat_id,
            "metas": metas.iter().map(|m| json!({ "t": m.t, "revision": m.revision, "summary": m.summary() })).collect::<Vec<_>>() }),
        Pilsner(_) | Other { .. } => return None,
    })
}
