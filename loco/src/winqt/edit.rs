//! Message changes use a new feed log ID and retain the target's original ID.

use super::flat_json::{nested_object, JsonValue};
use super::{ids, int, narrow, optional_int, room, ChatLog, MsgPush};
use crate::bson::{Document, Value};
use crate::{Error, Result};

pub fn modifymsg(chat_id: i64, log_id: i64, msg: &str, kind: i32) -> Document {
    room(chat_id)
        .push("extra", Value::String("{}".into()))
        .push("logId", Value::Int64(log_id))
        .push("msg", Value::String(msg.into()))
        .push("type", Value::Int32(kind))
        .sorted()
}

pub fn deletemsg(chat_id: i64, log_id: i64) -> Document {
    room(chat_id).push("logId", Value::Int64(log_id))
}

pub fn getmsgs(chat_id: i64, log_ids: &[i64]) -> Document {
    Document::new()
        .push("chatIds", Value::Array(vec![Value::Int64(chat_id); log_ids.len()]))
        .push("logIds", ids(log_ids))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feed {
    pub log_id: i64,
    pub target_revision: Option<i32>,
    pub by_host: Option<bool>,
    pub hidden: Option<bool>,
    pub feed_type: i32,
}

impl Feed {
    pub fn parse(message: &str) -> Result<Self> {
        let fields = nested_object(message)?;
        let boolean = |key| match fields.get(key) {
            Some(JsonValue::Bool(b)) => Some(*b),
            _ => None,
        };
        Ok(Self {
            log_id: fields.number("logId").filter(|&id| id > 0)
                .ok_or(Error::Malformed("feed logId"))?,
            target_revision: fields.number("targetRevision"),
            by_host: boolean("byHost"),
            hidden: boolean("hidden"),
            feed_type: fields.number("feedType").ok_or(Error::Malformed("feedType"))?,
        })
    }
}

impl ChatLog {
    pub fn feed(&self) -> Option<Feed> {
        if self.kind != 0 {
            return None;
        }
        Feed::parse(&self.message).ok()
    }

    /// [문서] mooo GROUP-EDITS-DELETIONS.md, also used for local tombstones.
    pub fn is_deleted(&self) -> bool {
        self.kind & 0x4000 != 0
    }

    pub(crate) fn editable_type(&self) -> bool {
        self.kind == 1 || self.kind == 26 && nested_object(&self.attachment).is_ok_and(|fields| {
            matches!(fields.get("attach_only"), None | Some(JsonValue::Bool(false)))
        })
    }

    pub(crate) fn mark_deleted(&mut self) {
        self.kind |= 0x4000;
        self.message.clear();
        self.attachment.clear();
        self.supplement = None;
    }
}

fn success(status: i64) -> Result<i32> {
    let status = narrow(status, "status")?;
    if status != 0 {
        return Err(Error::Status(status));
    }
    Ok(status)
}

fn feed_envelope(doc: &Document, expected: i32) -> Result<(MsgPush, Feed)> {
    let msg = MsgPush::parse(doc)?;
    let feed = msg.chat_log.feed().ok_or(Error::Malformed("change feed"))?;
    if feed.log_id == msg.log_id || matches!(feed.feed_type, 14 | 25) && feed.feed_type != expected {
        return Err(Error::Malformed("change feed identity"));
    }
    Ok((msg, feed))
}

/// MODIFYMSG and SYNCMODMSG share a payload. log_id is the feed ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModifyMsgReply {
    pub chat_id: i64,
    pub log_id: i64,
    pub chat_log: ChatLog,
    pub feed: Feed,
    pub modified_chat_log: ChatLog,
    pub no_seen: bool,
    pub status: i32,
}

impl ModifyMsgReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        Self::from_body(doc, int(doc, "status")?)
    }

    pub(super) fn push(doc: &Document) -> Result<Self> {
        Self::from_body(doc, optional_int(doc, "status")?.unwrap_or_default())
    }

    fn from_body(doc: &Document, status: i64) -> Result<Self> {
        let status = success(status)?;
        let (msg, feed) = feed_envelope(doc, 25)?;
        let Some(Value::Document(inner)) = doc.get("modifiedChatLog") else {
            return Err(Error::Malformed("modifiedChatLog"));
        };
        let modified_chat_log = ChatLog::with_envelope(inner, Some(msg.chat_id), Some(feed.log_id))?;
        if modified_chat_log.kind == 0 {
            return Err(Error::Malformed("modifiedChatLog type"));
        }
        Ok(Self {
            chat_id: msg.chat_id,
            log_id: msg.log_id,
            chat_log: msg.chat_log,
            feed,
            modified_chat_log,
            no_seen: msg.no_seen,
            status,
        })
    }
}

/// DELETEMSG omits the outer logId. SYNCDLMSG supplies it as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteMsgReply {
    pub chat_id: i64,
    pub log_id: i64,
    pub chat_log: ChatLog,
    pub feed: Feed,
    pub no_seen: bool,
    pub status: i32,
}

impl DeleteMsgReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        Self::from_body(doc, int(doc, "status")?)
    }

    pub(super) fn push(doc: &Document) -> Result<Self> {
        Self::from_body(doc, optional_int(doc, "status")?.unwrap_or_default())
    }

    fn from_body(doc: &Document, status: i64) -> Result<Self> {
        let status = success(status)?;
        let (msg, feed) = feed_envelope(doc, 14)?;
        Ok(Self {
            chat_id: msg.chat_id,
            log_id: msg.log_id,
            chat_log: msg.chat_log,
            feed,
            no_seen: msg.no_seen,
            status,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetMsgsReply {
    pub chat_logs: Vec<ChatLog>,
    pub status: i32,
}

impl GetMsgsReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        let status = success(int(doc, "status")?)?;
        let chat_logs = match doc.get("chatLogs") {
            Some(Value::Array(rows)) => rows.iter().map(parse_row).collect::<Result<_>>()?,
            Some(Value::Document(row)) if row.get("chatLog").is_some() || row.get("logId").is_some() => {
                vec![ChatLog::from_row(row)?]
            }
            Some(Value::Document(rows)) => rows.values().map(parse_row).collect::<Result<_>>()?,
            Some(Value::Null) => Vec::new(),
            _ => return Err(Error::Malformed("chatLogs")),
        };
        Ok(Self { chat_logs, status })
    }
}

fn parse_row(row: &Value) -> Result<ChatLog> {
    let Value::Document(row) = row else {
        return Err(Error::Malformed("chatLogs"));
    };
    ChatLog::from_row(row)
}
