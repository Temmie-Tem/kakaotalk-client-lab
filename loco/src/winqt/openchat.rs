//! Windows group open chat. Link IDs are i64 in replies and i32 on observed requests.

use super::{ids, int, narrow, optional_int, room, text, ChatLog, Push};
use crate::bson::{Document, Value};
use crate::{Error, Result};

pub fn chatonroom_open(chat: i64, opt: i32, token: i32) -> Document {
    room(chat).push("opt", Value::Int32(opt)).push("token", Value::Int32(token))
}

pub fn notiread_open(chat: i64, link: i32, watermark: i64) -> Document {
    room(chat)
        .push("li", Value::Int32(link))
        .push("notiRead", Value::Bool(true))
        .push("watermark", Value::Int64(watermark))
}

pub fn action_open(chat: i64, link: i32) -> Document {
    room(chat).push("linkId", Value::Int32(link)).push("type", Value::Int32(1))
}

/// Pair each user with its role so mids and mts cannot get out of step.
pub fn setmemtype(chat: i64, link: i32, changes: &[(i64, i32)]) -> Document {
    let (users, roles): (Vec<_>, Vec<_>) = changes.iter()
        .map(|&(user, role)| (user, Value::Int32(role))).unzip();
    Document::new()
        .push("c", Value::Int64(chat))
        .push("li", Value::Int32(link))
        .push("mids", ids(&users))
        .push("mts", Value::Array(roles))
}

pub fn kickmem(chat: i64, link: i32, member: i64, r: bool) -> Document {
    Document::new()
        .push("c", Value::Int64(chat))
        .push("li", Value::Int32(link))
        .push("mid", Value::Int64(member))
        .push("r", Value::Bool(r))
}

pub fn kldelitem(chat: i64, kid: i64, link: i32) -> Document {
    Document::new()
        .push("c", Value::Int64(chat))
        .push("kid", Value::Int64(kid))
        .push("li", Value::Int32(link))
}

pub struct LinkSettings<'a> {
    pub category_id: i32,
    pub description: &'a str,
    pub friends_nickname_duplicable: bool,
    pub cover_url: &'a str,
    pub name: &'a str,
    pub searchable: bool,
}

impl LinkSettings<'_> {
    fn common(&self) -> Document {
        Document::new()
            .push("categoryId", Value::Int32(self.category_id))
            .push("desc", Value::String(self.description.into()))
            .push("friendsNicknameDuplicable", Value::Bool(self.friends_nickname_duplicable))
            .push("lip", Value::String(self.cover_url.into()))
            .push("ln", Value::String(self.name.into()))
            .push("sc", Value::Bool(self.searchable))
    }
}

/// Only the group (lt=2) creation shape was observed.
pub fn createlink(settings: &LinkSettings<'_>, aptp: bool, ptp: i32, ri: i32) -> Document {
    settings.common()
        .push("aptp", Value::Bool(aptp))
        .push("lt", Value::Int32(2))
        .push("ptp", Value::Int32(ptp))
        .push("ri", Value::Int32(ri))
        .sorted()
}

pub struct LinkUpdate<'a> {
    pub ac: bool,
    pub disabled_auto_hide: bool,
    pub disabled_staff_all_mention: bool,
    pub guest_url_access: bool,
    pub gvr: bool,
    pub link_writable: bool,
    pub member_limit: i32,
    pub entry_code: &'a str,
}

pub fn updatelink(link: i32, settings: &LinkSettings<'_>, update: &LinkUpdate<'_>) -> Document {
    settings.common()
        .push("ac", Value::Bool(update.ac))
        .push("disabledAutoHide", Value::Bool(update.disabled_auto_hide))
        .push("disabledStaffAllMention", Value::Bool(update.disabled_staff_all_mention))
        .push("guestUrlAccess", Value::Bool(update.guest_url_access))
        .push("gvr", Value::Bool(update.gvr))
        .push("li", Value::Int32(link))
        .push("linkWritable", Value::Bool(update.link_writable))
        .push("ml", Value::Int32(update.member_limit))
        .push("pc", Value::String(update.entry_code.into()))
        .sorted()
}

fn success(doc: &Document) -> Result<()> {
    match narrow(int(doc, "status")?, "status")? {
        0 => Ok(()),
        n => Err(Error::Status(n)),
    }
}

fn positive(doc: &Document, key: &'static str) -> Result<i64> {
    let id = int(doc, key)?;
    if id <= 0 { return Err(Error::Malformed(key)); }
    Ok(id)
}

fn nested<'a>(doc: &'a Document, key: &'static str) -> Result<&'a Document> {
    match doc.get(key) {
        Some(Value::Document(d)) => Ok(d),
        _ => Err(Error::Malformed(key)),
    }
}

pub(crate) fn number32(doc: &Document, key: &'static str) -> Result<Option<i32>> {
    optional_int(doc, key)?.map(|n| narrow(n, key)).transpose()
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OpenMember {
    #[serde(rename = "userId")]
    pub user_id: i64,
    #[serde(rename = "nickName")]
    pub nickname: String,
    pub mt: Option<i32>,
    pub ptp: Option<i32>,
}

impl OpenMember {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            user_id: positive(doc, "userId")?,
            nickname: text(doc, "nickName")?,
            mt: number32(doc, "mt")?,
            ptp: number32(doc, "ptp")?,
        })
    }
}

/// Do not derive Debug or persist the entry code and invitation URL.
#[derive(Clone, PartialEq, Eq)]
pub struct OpenLink {
    pub link_id: i64,
    pub otk: i32,
    pub name: String,
    pub invite_url: String,
    pub cover_url: String,
    pub lcu: String,
    pub host: OpenMember,
    pub host_pi: String,
    pub host_fpi: String,
    pub host_opi: String,
    pub host_pv: i64,
    pub host_opt: Option<i32>,
    pub vt: i32,
    pub link_type: i32,
    pub pa: bool,
    pub ac: bool,
    pub ex: bool,
    pub ca: i64,
    pub description: String,
    pub member_limit: i32,
    pub searchable: bool,
    pub entry_code: Option<String>,
    pub pv: i64,
}

impl OpenLink {
    pub fn from_reply(reply: &Document) -> Result<Self> {
        success(reply)?;
        Self::parse(nested(reply, "ol")?)
    }

    pub fn parse(ol: &Document) -> Result<Self> {
        let host = nested(ol, "olu")?;
        Ok(Self {
            link_id: positive(ol, "li")?,
            otk: narrow(int(ol, "otk")?, "otk")?,
            name: text(ol, "ln")?,
            invite_url: text(ol, "lu")?,
            cover_url: text(ol, "liu")?,
            lcu: text(ol, "lcu")?,
            host_pi: text(host, "pi")?,
            host_fpi: text(host, "fpi")?,
            host_opi: text(host, "opi")?,
            host_pv: int(host, "pv")?,
            host: OpenMember {
                user_id: positive(host, "userId")?,
                nickname: text(host, "nn")?,
                mt: number32(host, "lmt")?,
                ptp: number32(host, "ptp")?,
            },
            host_opt: number32(host, "opt")?,
            vt: narrow(int(ol, "vt")?, "vt")?,
            pa: super::flag(ol, "pa")?,
            ac: super::flag(ol, "ac")?,
            ex: super::flag(ol, "ex")?,
            ca: int(ol, "ca")?,
            link_type: narrow(int(ol, "lt")?, "lt")?,
            description: text(ol, "desc")?,
            member_limit: narrow(int(ol, "ml")?, "ml")?,
            searchable: super::flag(ol, "sc")?,
            entry_code: super::optional_text(ol, "pc")?,
            pv: int(ol, "pv")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberFeed {
    pub chat_log: ChatLog,
    pub members: Vec<OpenMember>,
}

impl MemberFeed {
    pub(crate) fn parse(log: &ChatLog, expected: i32) -> Result<Self> {
        let json: serde_json::Value = serde_json::from_str(&log.message)
            .map_err(|_| Error::Malformed("member feed"))?;
        Self::from_json(log, expected, &json)
    }

    pub(super) fn from_json(log: &ChatLog, expected: i32, json: &serde_json::Value) -> Result<Self> {
        if log.kind != 0 || json["feedType"] != expected {
            return Err(Error::Malformed("member feed type"));
        }
        let members: Vec<OpenMember> = if expected == 4 {
            serde::Deserialize::deserialize(&json["members"])
                .map_err(|_| Error::Malformed("members"))?
        } else {
            vec![serde::Deserialize::deserialize(&json["member"])
                .map_err(|_| Error::Malformed("member"))?]
        };
        if members.is_empty() || members.iter().any(|m| m.user_id <= 0) {
            return Err(Error::Malformed("member identity"));
        }
        Ok(Self { chat_log: log.clone(), members })
    }
}

fn integers(doc: &Document, key: &'static str) -> Result<Vec<i64>> {
    let Some(Value::Array(items)) = doc.get(key) else { return Err(Error::Malformed(key)) };
    items.iter().map(|v| match v {
        Value::Int32(n) => Ok(i64::from(*n)),
        Value::Int64(n) => Ok(*n),
        _ => Err(Error::Malformed(key)),
    }).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetMemTypeReply {
    pub feed: MemberFeed,
    pub link_id: i64,
    pub pvs: Vec<i64>,
    pub otk: Option<i32>,
}

impl SetMemTypeReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        success(doc)?;
        let mut feed = MemberFeed::parse(&ChatLog::from_row(doc)?, 11)?;
        let mids = integers(doc, "mids")?;
        let mts = integers(doc, "mts")?;
        let pvs = integers(doc, "pvs")?;
        if positive(doc, "c")? != feed.chat_log.chat_id || mids.len() != mts.len()
            || !mids.contains(&feed.members[0].user_id) || mids.iter().any(|&id| id <= 0)
        {
            return Err(Error::Malformed("SETMEMTYPE identity"));
        }
        let named = feed.members.remove(0);
        feed.members = mids.into_iter().zip(mts).map(|(user_id, mt)| {
            let mut member = if user_id == named.user_id { named.clone() }
                else { OpenMember { user_id, nickname: String::new(), mt: None, ptp: None } };
            member.mt = Some(narrow(mt, "mts")?);
            Ok(member)
        }).collect::<Result<_>>()?;
        Ok(Self {
            feed,
            link_id: positive(doc, "li")?,
            pvs,
            otk: number32(doc, "otk")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KickMemReply {
    pub feed: MemberFeed,
    pub kid: i64,
}

impl KickMemReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        success(doc)?;
        let feed = MemberFeed::parse(&ChatLog::from_row(doc)?, 6)?;
        let kid = positive(doc, "kid")?;
        if kid != feed.members[0].user_id || positive(doc, "chatId")? != feed.chat_log.chat_id {
            return Err(Error::Malformed("KICKMEM identity"));
        }
        Ok(Self { feed, kid })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct KlDelItemReply {
    pub err_msg: Option<String>,
}

impl KlDelItemReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        success(doc)?;
        Ok(Self { err_msg: super::optional_text(doc, "errMsg")? })
    }
}

impl Push {
    pub fn member_feed(&self) -> Option<&MemberFeed> {
        match self {
            Self::MemberJoined(f) | Self::MemberLeft(f) | Self::MemberKicked(f)
            | Self::MemberTypeChanged(f) => Some(f),
            _ => None,
        }
    }
}

impl ChatLog {
    /// A history row carries the feed JSON but no SETMEMTYPE parallel arrays.
    pub fn member_event(&self) -> Option<Push> {
        if self.kind != 0 { return None; }
        Push::feed(self).ok().filter(|event| event.member_feed().is_some())
    }
}
