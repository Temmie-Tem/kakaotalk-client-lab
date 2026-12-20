//! Windows room membership, read positions and single-room history.

use super::{int, narrow, optional_int, room, ChatLog};
use crate::bson::{Document, Value};
use crate::{Error, Result};

pub fn syncmsg(chat_id: i64, cnt: i32, cur: i64, max: i64) -> Document {
    room(chat_id)
        .push("cnt", Value::Int32(cnt))
        .push("cur", if cur == 0 { Value::Int32(0) } else { Value::Int64(cur) })
        .push("max", Value::Int64(max))
}

/// Keep the wire names for fields whose meaning is still uncertain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatOnRoomReply {
    pub c: Option<i64>,
    pub u: Option<i64>,
    pub ca: Option<i64>,
    pub l: Option<i64>,
    pub t: Option<String>,
    pub o: Option<i64>,
    pub jsi: Option<i64>,
    pub mr: Option<String>,
    pub sui: Option<i64>,
    pub member_watermarks: Vec<(i64, i64)>,
    pub f: Option<bool>,
    pub i: Option<i64>,
    pub ti: Option<i64>,
    pub status: i32,
}

impl ChatOnRoomReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        let status = narrow(optional_int(doc, "status")?.unwrap_or_default(), "status")?;
        if status != 0 { return Err(super::status_error(status, doc)); }
        let number = |key| optional_int(doc, key).ok().flatten();
        let string = |key| match doc.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        };
        let array = |key| match doc.get(key) {
            Some(Value::Array(items)) => items.as_slice(),
            _ => &[],
        };
        let integer = |v: &Value| match v {
            Value::Int64(n) => Some(*n),
            Value::Int32(n) => Some(i64::from(*n)),
            _ => None,
        };
        // Zip before filtering so a malformed slot cannot shift another user's mark.
        let member_watermarks = array("a").iter().zip(array("w"))
            .filter_map(|(user, mark)| Some((integer(user)?, integer(mark)?)))
            .filter(|&(user, mark)| user > 0 && mark >= 0)
            .collect();
        Ok(Self {
            c: optional_int(doc, "c")?,
            u: number("u"),
            ca: number("ca"),
            l: number("l"),
            t: string("t"),
            o: number("o"),
            jsi: number("jsi"),
            mr: string("mr"),
            sui: number("sui"),
            member_watermarks,
            f: match doc.get("f") {
                Some(Value::Bool(b)) => Some(*b),
                _ => None,
            },
            i: number("i"),
            ti: number("ti"),
            status,
        })
    }

    pub fn own_watermark(&self, user_id: i64) -> Option<i64> {
        self.member_watermarks.iter()
            .find_map(|&(user, mark)| (user == user_id).then_some(mark))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncMsgReply {
    pub is_ok: bool,
    pub link_id: Option<i64>,
    pub chat_logs: Vec<ChatLog>,
    pub last_token_id: Option<i64>,
    pub status: i32,
}

impl SyncMsgReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        let status = narrow(int(doc, "status")?, "status")?;
        if status != 0 {
            return Err(Error::Status(status));
        }
        let Some(Value::Bool(is_ok)) = doc.get("isOK") else {
            return Err(Error::Malformed("isOK"));
        };
        let mut chat_logs = Vec::new();
        match doc.get("chatLogs") {
            Some(Value::Array(rows)) => {
                for row in rows {
                    let Value::Document(row) = row else {
                        return Err(Error::Malformed("chatLogs"));
                    };
                    chat_logs.push(ChatLog::from_row(row)?);
                }
            }
            None | Some(Value::Null) => (),
            _ => return Err(Error::Malformed("chatLogs")),
        }
        Ok(Self {
            is_ok: *is_ok,
            link_id: optional_int(doc, "li")?,
            chat_logs,
            last_token_id: optional_int(doc, "lastTokenId")?,
            status,
        })
    }
}
