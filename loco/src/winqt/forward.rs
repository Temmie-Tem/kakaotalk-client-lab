//! Windows shares text via WRITE and photos via FORWARD.

use super::flat_json::{nested_object, JsonValue};
use super::{int, narrow, room, ChatLog, MsgPush};
use crate::bson::{Document, Value};
use crate::{Error, Result};

/// [관찰] Text sharing uses the literal string "null" and the WRITE counter.
pub fn write_share(chat_id: i64, text: &str, msg_id: i32) -> Document {
    super::write_body(chat_id, text, msg_id, 1, "null".into())
        .push("noSeen", Value::Bool(true))
        .sorted()
}

/// [관찰] Only photo FORWARD succeeded on win_qt. Text returned -203.
pub(crate) fn validate_forward_type(kind: i32) -> Result<()> {
    match kind {
        2 => Ok(()),
        _ => Err(Error::UnsupportedForwardType(kind)),
    }
}

/// Checked constructor, also available as [`try_forward`].
pub fn forward(chat_id: i64, source: &ChatLog) -> Result<Document> {
    try_forward(chat_id, source)
}

/// [관찰] FORWARD uses the source logId as its int64 msgId.
pub fn try_forward(chat_id: i64, source: &ChatLog) -> Result<Document> {
    validate_forward_type(source.kind)?;
    Ok(room(chat_id)
        .push("extra", Value::String(source.attachment.clone()))
        .push("fromChatId", Value::Int64(source.chat_id))
        .push("fromLogId", Value::Int64(source.log_id))
        .push("msg", Value::String(source.message.clone()))
        .push("msgId", Value::Int64(source.log_id))
        .push("noSeen", Value::Bool(true))
        .push("type", Value::Int32(source.kind))
        .sorted())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardReply {
    pub chat_id: i64,
    pub log_id: i64,
    pub chat_log: ChatLog,
    pub no_seen: bool,
    pub status: i32,
}

impl ForwardReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        let status = narrow(int(doc, "status")?, "status")?;
        if status != 0 {
            return Err(Error::Status(status));
        }
        let msg = MsgPush::parse(doc)?;
        Ok(Self {
            chat_id: msg.chat_id,
            log_id: msg.log_id,
            chat_log: msg.chat_log,
            no_seen: msg.no_seen,
            status,
        })
    }
}

impl ChatLog {
    pub fn validate_forward(&self) -> Result<()> {
        if self.is_deleted() {
            return Err(Error::DeletedMessage);
        }
        match self.kind {
            1 => super::validate_text(&self.message),
            kind => validate_forward_type(kind),
        }
    }

    /// Only a top-level boolean marks a shared MSG. The FORWARD ack may omit it.
    /// A type-71 template's P.FW is a capability, not evidence of sharing.
    pub fn is_forwarded(&self) -> bool {
        is_forwarded(&self.attachment)
    }
}

pub(super) fn is_forwarded(attachment: &str) -> bool {
    nested_object(attachment)
        .is_ok_and(|fields| matches!(fields.get("f"), Some(JsonValue::Bool(true))))
}
