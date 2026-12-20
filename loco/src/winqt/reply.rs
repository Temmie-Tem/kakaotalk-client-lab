//! Quote replies (type 26). Only the immediate source is included.

use super::flat_json::{nested_object, quote, JsonValue};
use super::{write_body, ChatLog, Emoticon, EmoticonKind, EmoticonSpec};
use crate::bson::Document;
use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplySource {
    pub log_id: i64,
    pub user_id: i64,
    pub kind: i32,
    pub message: String,
}

/// [추정] PC type 25 used this label. Apply it to 12/20 as well.
/// For a reply, use only its own text, never its attachment.
fn preview(log: &ChatLog) -> &str {
    match log.kind {
        12 | 20 | 25 => "이모티콘",
        _ => &log.message,
    }
}

impl ReplySource {
    pub fn from_log(log: &ChatLog) -> Result<Self> {
        // A voice-call message contains private signaling data, not preview text.
        if log.log_id <= 0 || log.author_id <= 0 || matches!(log.kind, 0 | 51 | 52) || log.is_deleted() {
            return Err(Error::Malformed("reply source"));
        }
        Ok(Self {
            log_id: log.log_id,
            user_id: log.author_id,
            kind: log.kind,
            message: preview(log).into(),
        })
    }
}

pub fn write_reply(
    chat_id: i64,
    source: &ReplySource,
    text: &str,
    emoticon: Option<&EmoticonSpec>,
    msg_id: i32,
) -> Document {
    // [관찰] The attached sticker uses integer dimensions and a smaller key set.
    let attach = emoticon.map_or_else(String::new, |spec| {
        format!(
            concat!(
                r#""attach_content":{{"height":{},"name":{},"path":{},"sound":"","width":{}}},"#,
                r#""attach_only":false,"attach_type":20,"#
            ),
            spec.height,
            quote(&spec.name),
            quote(&spec.path),
            spec.width,
        )
    });
    let extra = format!(
        concat!(
            r#"{{{}"src_linkId":0,"src_logId":{},"src_message":{},"#,
            r#""src_type":{},"src_userId":{}}}"#
        ),
        attach,
        source.log_id,
        quote(&source.message),
        source.kind,
        source.user_id,
    );
    write_body(chat_id, text, msg_id, 26, extra)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub src_log_id: i64,
    pub src_user_id: Option<i64>,
    pub src_type: Option<i32>,
    pub src_message: Option<String>,
    pub attach_type: Option<i32>,
    pub attach_only: Option<bool>,
    pub attach_content: Option<Emoticon>,
    pub emoticon_item_path: Option<String>,
}

impl Reply {
    pub fn parse(attachment: &str) -> Result<Self> {
        let fields = nested_object(attachment)?;
        let src_log_id = fields.number("src_logId")
            .filter(|&id| id > 0)
            .ok_or(Error::Malformed("src_logId"))?;
        let attach_type = fields.number("attach_type");
        let emoticon_item_path = fields.text("emoticonItemPath");
        let attach_content = match fields.get("attach_content") {
            Some(JsonValue::Object(json)) => Emoticon::from_fields(json).ok().map(|mut icon| {
                icon.kind = attach_type.and_then(EmoticonKind::from_type);
                icon.item_path = emoticon_item_path.clone().or(icon.item_path);
                icon
            }),
            _ => None,
        };
        Ok(Self {
            src_log_id,
            src_user_id: fields.number("src_userId"),
            src_type: fields.number("src_type"),
            src_message: fields.text("src_message"),
            attach_type,
            attach_only: match fields.get("attach_only") {
                Some(JsonValue::Bool(b)) => Some(*b),
                _ => None,
            },
            attach_content,
            emoticon_item_path,
        })
    }
}

impl ChatLog {
    pub fn reply(&self) -> Option<Reply> {
        if self.kind != 26 {
            return None;
        }
        Reply::parse(&self.attachment).ok()
    }
}
