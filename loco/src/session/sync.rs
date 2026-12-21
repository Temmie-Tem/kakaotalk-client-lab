use std::collections::{BTreeMap, HashSet};

use crate::bson::{Document, Value};
use crate::winqt::{optional_int, validate_text, Bot, ChatLog, Feed, MyReaction, Reaction, ReplySource};
use crate::{Error, Result};

/// The next positive int32 to put on the wire, independent of LOCO packet IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsgIdCounter(i32);

impl Default for MsgIdCounter {
    fn default() -> Self {
        Self(crate::winqt::generate_msg_id())
    }
}

impl MsgIdCounter {
    pub fn new(next: i32) -> Result<Self> {
        if next <= 0 {
            return Err(Error::Malformed("next_msg_id"));
        }
        Ok(Self(next))
    }

    pub fn peek(self) -> i32 {
        self.0
    }

    pub fn take(&mut self) -> i32 {
        let id = self.0;
        self.0 = id.checked_add(1).unwrap_or(1);
        id
    }
}

/// [추정] Keep the highest log IDs, independent of push/history arrival order.
pub const RECENT_LOGS_PER_CHAT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReactionState {
    pub revision: i64,
    pub reactions: Vec<Reaction>,
    pub mine: Option<Vec<MyReaction>>,
}

#[derive(Clone, PartialEq, Eq)]
struct CachedLog {
    original: ChatLog,
    reactions: Option<ReactionState>,
    quote: Option<ReplySource>,
    // A deletion may arrive before the target in a history page.
    deletes: Option<i64>,
}

impl CachedLog {
    fn mark_deleted(&mut self) {
        self.original.mark_deleted();
        self.quote = None;
        self.reactions = None;
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct RecentLogs(BTreeMap<i64, BTreeMap<i64, CachedLog>>);

impl std::fmt::Debug for RecentLogs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecentLogs").field("chats", &self.0.len()).finish()
    }
}

impl RecentLogs {
    /// Use the same filtering and eviction on reload as for incoming logs.
    pub fn remember(&mut self, mut log: ChatLog) {
        if matches!(log.kind, 51 | 52) || log.chat_id <= 0 || log.log_id <= 0 {
            return;
        }
        let logs = self.0.entry(log.chat_id).or_default();
        if let Some(old) = logs.get(&log.log_id) {
            // An unversioned row can still fill missing metadata, but an edit
            // must advance revision and a deletion always wins.
            let stale = old.original.revision > log.revision
                || old.original.revision > 0 && old.original.revision == log.revision;
            if old.original.is_deleted() || !log.is_deleted() && stale {
                return;
            }
        }
        if log.is_deleted() || logs.values().any(|row| row.deletes == Some(log.log_id)) {
            log.mark_deleted();
        }
        let deletes = log.feed().filter(|feed| feed.feed_type == 14).map(|feed| feed.log_id);
        if let Some(target) = deletes.and_then(|id| logs.get_mut(&id)) {
            target.mark_deleted();
        }
        let quote = ReplySource::from_log(&log).ok();
        let reactions = if log.is_deleted() {
            None
        } else {
            logs.get_mut(&log.log_id).and_then(|old| old.reactions.take())
        };
        logs.insert(log.log_id, CachedLog { original: log, quote, deletes, reactions });
        if logs.len() > RECENT_LOGS_PER_CHAT {
            logs.pop_first();
        }
    }

    pub fn reactions(&self, chat: i64, log: i64) -> Option<&ReactionState> {
        self.0.get(&chat)?.get(&log)?.reactions.as_ref()
    }

    pub fn update_reactions(&mut self, chat: i64, log: i64, mut update: ReactionState) {
        let Some(row) = self.0.get_mut(&chat).and_then(|logs| logs.get_mut(&log)) else { return };
        if row.original.is_deleted() { return }
        if let Some(old) = &mut row.reactions {
            if old.revision >= update.revision { return }
            // A peer update has null extra. Only an explicit myRx replaces our selection.
            if update.mine.is_none() {
                update.mine = old.mine.take();
            }
        }
        row.reactions = Some(update);
    }

    pub(super) fn apply_edit(&mut self, log: ChatLog) {
        if log.is_deleted() || self.get(log.chat_id, log.log_id).is_none_or(|old| log.revision > old.revision) {
            self.remember(log);
        }
    }

    pub(super) fn mark_deleted(&mut self, chat: i64, log: i64) {
        if let Some(row) = self.0.get_mut(&chat).and_then(|rows| rows.get_mut(&log)) {
            row.mark_deleted();
        }
    }

    pub(super) fn check_source(&self, chat: i64, log: i64) -> Result<()> {
        let Some(rows) = self.0.get(&chat) else { return Ok(()) };
        match rows.get(&log) {
            Some(row) if row.original.is_deleted() => Err(Error::DeletedMessage),
            Some(row) if row.original.kind == 0 => Err(Error::Malformed("feed source")),
            None if rows.values().any(|row| row.deletes == Some(log)) => Err(Error::DeletedMessage),
            _ => Ok(()),
        }
    }

    pub fn own_message(&self, user: i64, chat: i64, log: i64) -> Result<&ChatLog> {
        self.check_source(chat, log)?;
        let target = self.get(chat, log).ok_or(Error::MissingLog { chat, log })?;
        if user <= 0 || target.author_id != user {
            return Err(Error::NotOwnMessage);
        }
        Ok(target)
    }

    pub fn editable(&self, user: i64, chat: i64, log: i64, text: &str) -> Result<&ChatLog> {
        let target = self.own_message(user, chat, log)?;
        validate_text(text)?;
        if !target.editable_type() {
            return Err(Error::UnsupportedEditType(target.kind));
        }
        if text == target.message {
            return Err(Error::UnchangedText);
        }
        // [문서] ../sources/mooo/research/bridge/GROUP-EDITS-DELETIONS.md:22-25
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::EditExpired)?.as_secs();
        let sent = u64::try_from(target.send_at).map_err(|_| Error::EditExpired)?;
        if sent == 0 || sent > now || now - sent >= 86_400 {
            return Err(Error::EditExpired);
        }
        Ok(target)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ChatLog> {
        self.0.values().flat_map(|logs| logs.values().map(|log| &log.original))
    }

    pub fn newest(&self, chat: i64) -> impl Iterator<Item = &ChatLog> {
        self.0.get(&chat).into_iter().flat_map(|logs| logs.values().rev().map(|row| &row.original))
    }

    pub fn get(&self, chat: i64, log: i64) -> Option<&ChatLog> {
        Some(&self.0.get(&chat)?.get(&log)?.original)
    }

    pub(super) fn count_between(&self, chat: i64, cur: i64, max: i64) -> i32 {
        // Bounded by RECENT_LOGS_PER_CHAT, including after a state reload.
        self.0.get(&chat).map_or(0, |logs| {
            logs.keys().filter(|&&id| cur < id && id <= max).count() as i32
        })
    }

    pub(super) fn quote(&self, chat: i64, log: i64) -> Option<&ReplySource> {
        self.0.get(&chat)?.get(&log)?.quote.as_ref()
    }
}

/// The empty list is also revisioned so a late addition cannot undo removal.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BotList {
    pub revision: i64,
    pub bots: Vec<Bot>,
}

/// Per-account cursors. A log position is independent of the user's read watermark.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct SyncState {
    pub last_log_id: BTreeMap<i64, i64>,
    pub meta_revision: BTreeMap<i64, i64>,
    pub rooms: BTreeMap<i64, super::RoomInfo>,
    pub room_tokens: BTreeMap<i64, i32>,
    pub read_watermarks: BTreeMap<i64, i64>,
    pub msg_id_counter: Option<MsgIdCounter>,
    pub recent_logs: RecentLogs,
    pub bots: BTreeMap<i64, BotList>,
}

#[derive(Default)]
pub(super) struct LoginPlan {
    pub metas: Vec<i64>,
    pub members: Vec<(i64, Vec<i64>)>,
    pub chat_ids: Vec<i64>,
    pub sinces: Vec<i64>,
}

fn array<'a>(doc: &'a Document, key: &'static str) -> Result<&'a [Value]> {
    match doc.get(key) {
        Some(Value::Array(values)) => Ok(values),
        None | Some(Value::Null) => Ok(&[]),
        _ => Err(Error::Malformed(key)),
    }
}

fn positive(doc: &Document, key: &'static str) -> Result<i64> {
    optional_int(doc, key)?
        .filter(|&id| id > 0)
        .ok_or(Error::Malformed(key))
}

impl SyncState {
    pub fn last_log(&self, chat: i64) -> i64 {
        self.last_log_id.get(&chat).copied().unwrap_or_default()
    }

    pub fn read_position(&self, chat: i64) -> i64 {
        self.read_watermarks.get(&chat).copied().unwrap_or_default()
    }

    pub fn has_unread(&self, chat: i64) -> bool {
        self.last_log(chat) > self.read_position(chat)
    }

    pub(super) fn read_through(&mut self, chat: i64, watermark: i64) {
        let current = self.read_watermarks.entry(chat).or_default();
        *current = (*current).max(watermark);
    }

    pub(super) fn advance(&mut self, chat: i64, log: i64) {
        let current = self.last_log_id.entry(chat).or_default();
        *current = (*current).max(log);
    }

    pub(super) fn login_plan(
        &mut self,
        login: &Document,
        previous: &Self,
        mut known: HashSet<i64>,
    ) -> Result<LoginPlan> {
        self.room_list(login)?;
        let mut plan = LoginPlan::default();
        let mut candidates = Vec::new();
        for entry in array(login, "chatDatas")? {
            let Value::Document(chat) = entry else {
                return Err(Error::Malformed("chatDatas"));
            };
            let id = if chat.get("c").is_some() {
                positive(chat, "c")?
            } else {
                positive(chat, "chatId")?
            };
            plan.chat_ids.push(id);
            // Always request the pre-login cursor, even if a push just advanced it.
            plan.sinces.push(previous.last_log(id));
            let last = match optional_int(chat, "ll")? {
                Some(last) => last,
                None => optional_int(chat, "s")?.unwrap_or(0),
            };
            let nested = match chat.get("l") {
                Some(Value::Document(log)) => optional_int(log, "logId")?.unwrap_or(0),
                _ => 0,
            };
            self.advance(id, last.max(nested));
            if let Some(mmr) = optional_int(chat, "mmr")? {
                let changed = previous.meta_revision.get(&id).copied().unwrap_or(0) != mmr;
                let room = self.rooms.entry(id).or_default();
                // A resumed login can advance mmr without fetching the new metas.
                if changed { room.metas_parsed = false; }
                if changed || (mmr > 0 && !room.metas_parsed) {
                    plan.metas.push(id);
                }
                self.meta_revision.insert(id, mmr);
            }
            let users = array(chat, "i")?
                .iter()
                .map(|v| match v {
                    Value::Int32(n) => Ok(i64::from(*n)),
                    Value::Int64(n) => Ok(*n),
                    _ => Err(Error::Malformed("chatData.i")),
                })
                .collect::<Result<Vec<_>>>()?;
            if self.chat_kind(id) == Some(super::ChatKind::Direct) {
                known.extend(users);
            } else {
                candidates.push((id, users));
            }
        }
        // A DirectChat later in the list may establish an earlier group's peer.
        for (id, mut users) in candidates {
            users.retain(|user| !known.contains(user));
            if !users.is_empty() {
                plan.members.push((id, users));
            }
        }
        Ok(plan)
    }

    pub(super) fn history(&mut self, doc: &Document) -> Result<Vec<(i64, Feed)>> {
        let mut edits = Vec::new();
        for row in array(doc, "chatLogs")? {
            let Value::Document(log) = row else {
                return Err(Error::Malformed("chatLogs"));
            };
            self.advance(positive(log, "chatId")?, positive(log, "logId")?);
            // Cursor-only rows are still useful, even without a quotable log.
            if let Ok(log) = ChatLog::from_row(log) {
                if let Some(feed) = log.feed().filter(|f| f.feed_type == 25) {
                    edits.push((log.chat_id, feed));
                }
                self.history_feed(&log);
                self.recent_logs.remember(log);
            }
        }
        Ok(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_starts_positive_increments_and_wraps() {
        assert!(MsgIdCounter::default().peek() > 0);
        assert!(MsgIdCounter::new(0).is_err());
        assert!(MsgIdCounter::new(-1).is_err());
        let mut ids = MsgIdCounter::new(i32::MAX - 1).unwrap();
        assert_eq!(ids.take(), i32::MAX - 1);
        assert_eq!(ids.take(), i32::MAX);
        assert_eq!(ids.take(), 1);
        assert_eq!(ids.peek(), 2);
    }
}
