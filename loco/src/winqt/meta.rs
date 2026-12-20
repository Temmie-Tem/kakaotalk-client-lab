//! Push metadata has its own revisions, independent of message edits and read cursors.

use super::{display_text, int, narrow, ChatLog, MemberFeed, Push};
use crate::bson::{Document, Value};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bot {
    pub pid: i64,
    pub uid: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct BotUser {
    #[serde(rename = "userId")]
    pub user_id: i64,
    #[serde(rename = "nickName")]
    pub nick: String,
}

impl BotUser {
    fn parse(value: &Json) -> Result<Self> {
        let user: Self = Self::deserialize(value).map_err(|_| Error::Malformed("bot user"))?;
        if user.user_id <= 0 { return Err(Error::Malformed("bot userId")); }
        Ok(user)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    pub kind: i32,
    pub item: String,
    pub count: u64,
    pub alt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyReaction {
    pub kind: i32,
    pub item: String,
}

impl MyReaction {
    fn parse(v: &Json) -> Result<Self> {
        Ok(Self {
            kind: narrow(number(&v["k"], "rx.k")?, "rx.k")?,
            item: v["o"].as_str().ok_or(Error::Malformed("rx.o"))?.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMeta {
    pub t: i32,
    /// Update revision (ur). The sample has equal br, ur and ct.revision.
    pub revision: i64,
    pub json: Json,
}

impl ChatMeta {
    pub fn summary(&self) -> String {
        let mut out = format!("t={} r{}", self.t, self.revision);
        if let Some(notice) = self.notice() {
            out.push_str(&format!(" notice={notice}"));
        }
        if let Some(kind) = self.notice_type() {
            out.push_str(&format!(" type={}", display_text(kind)));
            if kind == "POLL" {
                for key in ["subject", "closed_at"] {
                    if let Some(value) = self.json[key].as_str() {
                        out.push_str(&format!(" {key}={}", display_text(value)));
                    }
                }
            }
        }
        out
    }

    pub fn notice(&self) -> Option<bool> {
        if self.t == 1 { self.json["notice"].as_bool() } else { None }
    }

    pub fn notice_type(&self) -> Option<&str> {
        if self.t == 1 { self.json["type"].as_str() } else { None }
    }
}

fn number(value: &Json, key: &'static str) -> Result<i64> {
    value.as_i64().ok_or(Error::Malformed(key))
}

fn json(doc: &Document, key: &'static str) -> Result<Json> {
    let Some(Value::String(raw)) = doc.get(key) else { return Err(Error::Malformed(key)) };
    serde_json::from_str(raw).map_err(|_| Error::Malformed(key))
}

/// Display fields only. Voice server addresses and URLs stay out of the event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceRoomMeta {
    State { liveon: bool, title: String, call_id: i64, start_time: i64, update_time: i64, blind: bool },
    Count(u64),
}

impl Push {
    pub(super) fn voice_room(body: &Document, meta: &Document, t: i64) -> Result<Self> {
        let content = json(meta, "content")?;
        let state = if t == 16 {
            VoiceRoomMeta::State {
                liveon: content["liveon"].as_bool().ok_or(Error::Malformed("liveon"))?,
                title: content["title"].as_str().ok_or(Error::Malformed("title"))?.into(),
                call_id: number(&content["callId"], "callId")?,
                start_time: number(&content["startTime"], "startTime")?,
                update_time: number(&content["updateTime"], "updateTime")?,
                blind: content["blind"].as_bool().ok_or(Error::Malformed("blind"))?,
            }
        } else {
            VoiceRoomMeta::Count(content["count"].as_u64().ok_or(Error::Malformed("count"))?)
        };
        Ok(Self::VoiceRoom { chat_id: int(body, "chatId")?, revision: int(meta, "revision")?, meta: state })
    }

    pub(super) fn bots(body: &Document, meta: &Document) -> Result<Self> {
        let content = json(meta, "content")?;
        let bots = Vec::<Bot>::deserialize(&content["bots"]).map_err(|_| Error::Malformed("bots"))?;
        let chat_id = int(body, "chatId")?;
        let revision = int(meta, "revision")?;
        if chat_id <= 0 || revision < 0 || bots.iter().any(|b| b.pid <= 0 || b.uid <= 0) {
            return Err(Error::Malformed("bot identity"));
        }
        Ok(Self::Bots { chat_id, bots, author_id: int(meta, "authorId")?, revision })
    }

    pub(super) fn reactions(body: &Document) -> Result<Self> {
        let content = json(body, "content")?;
        let reactions = content["rx"].as_array().ok_or(Error::Malformed("rx"))?
            .iter().map(|v| {
                let MyReaction { kind, item } = MyReaction::parse(v)?;
                Ok(Reaction {
                    kind,
                    item,
                    count: v["c"].as_u64().ok_or(Error::Malformed("rx.c"))?,
                    alt: v["a"]["ko"].as_str().map(str::to_owned),
                })
            }).collect::<Result<_>>()?;
        let mine = match body.get("extra") {
            None | Some(Value::Null) => None,
            _ => Some(json(body, "extra")?["myRx"].as_array().ok_or(Error::Malformed("myRx"))?
                .iter().map(MyReaction::parse).collect::<Result<_>>()?),
        };
        Ok(Self::Reactions {
            link_id: super::optional_int(body, "linkId")?,
            chat_id: int(body, "chatId")?,
            log_id: int(body, "logId")?,
            revision: int(body, "revision")?,
            reactions,
            mine,
        })
    }

    pub(super) fn chat_meta(body: &Document) -> Result<Self> {
        let Some(Value::Array(rows)) = body.get("metas") else { return Err(Error::Malformed("metas")) };
        let metas = rows.iter().map(|row| {
            let Value::Document(row) = row else { return Err(Error::Malformed("meta")) };
            Ok(ChatMeta {
                t: narrow(int(row, "t")?, "t")?,
                revision: int(row, "ur")?,
                json: json(row, "ct")?,
            })
        }).collect::<Result<_>>()?;
        Ok(Self::ChatMeta { chat_id: int(body, "chatId")?, metas })
    }

    pub(crate) fn feed(msg: &ChatLog) -> Result<Self> {
        if msg.kind != 0 {
            return Err(Error::Malformed("FEED chatLog type"));
        }
        let content: Json = serde_json::from_str(&msg.message)
            .map_err(|_| Error::Malformed("FEED message"))?;
        let feed_type = narrow(number(&content["feedType"], "feedType")?, "feedType")?;
        let (chat_id, log_id) = (msg.chat_id, msg.log_id);
        let member_feed = || MemberFeed::from_json(msg, feed_type, &content);
        match feed_type {
            4 => return Ok(Self::MemberJoined(member_feed()?)),
            2 => return Ok(Self::MemberLeft(member_feed()?)),
            6 => return Ok(Self::MemberKicked(member_feed()?)),
            26 => return Ok(Self::Hidden(super::RewritesReply::from_feed(msg, &content)?)),
            11 | 12 | 15 => return Ok(Self::MemberTypeChanged(member_feed()?)),
            27 => return Ok(Self::StaffOnlyTalk {
                chat_id, log_id, event_type: narrow(number(&content["eventType"], "eventType")?, "eventType")?,
            }),
            _ => (),
        }
        if let (23, Some(event @ (1 | 2))) = (feed_type, content["eventType"].as_i64()) {
            return Ok(Self::BotChanged {
                chat_id, log_id, added: event == 1,
                bot: BotUser::parse(&content["bot"])?,
                by: BotUser::parse(&content["eventUser"])?,
            });
        }
        if let (29, Some(web_link)) = (feed_type, content["link"]["WEB"].as_str()) {
            return Ok(Self::Notice { chat_id, log_id, web_link: web_link.into() });
        }
        Ok(Self::Feed { chat_id, log_id, feed_type })
    }
}
