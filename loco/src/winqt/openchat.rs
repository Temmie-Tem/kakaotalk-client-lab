//! Windows group and direct open chat. Link IDs are i64 in replies and i32 on observed requests.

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

/// Typing in OM and OD uses linkId, while NOTIREAD uses li.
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

pub(crate) fn status_error(status: i32, doc: &Document) -> Error {
    // Preserve the status even if the optional help text is malformed.
    let field = |key| text(doc, key).unwrap_or_default();
    match status {
        -810 => Error::Kicked,
        -815 => Error::NotMember,
        -805 => Error::OnlyHostCanDelete,
        -336 => Error::JoinRateLimited {
            err_msg: field("errMsg"),
            err_url: field("errUrl"),
            err_url_label: field("errUrlLabel"),
        },
        n => Error::Status(n),
    }
}

fn success(doc: &Document) -> Result<()> {
    match narrow(int(doc, "status")?, "status")? {
        0 => Ok(()),
        n => Err(status_error(n, doc)),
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
    /// The member's reusable open profile link, distinct from the group link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pli: Option<i64>,
}

impl OpenMember {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            user_id: positive(doc, "userId")?,
            nickname: text(doc, "nickName")?,
            mt: number32(doc, "mt")?,
            ptp: number32(doc, "ptp")?,
            pli: optional_int(doc, "pli")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTag {
    pub t: i32,
    pub c: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenMeta {
    pub tags: Vec<OpenTag>,
}

impl OpenMeta {
    fn parse(doc: &Document) -> Result<Self> {
        let Some(Value::Array(rows)) = doc.get("tags") else { return Err(Error::Malformed("tags")) };
        let tags = rows.iter().map(|v| {
            let Value::Document(tag) = v else { return Err(Error::Malformed("tag")) };
            Ok(OpenTag {
                t: narrow(int(tag, "t")?, "t")?,
                c: super::optional_text(tag, "c")?.ok_or(Error::Malformed("tag.c"))?,
            })
        }).collect::<Result<_>>()?;
        Ok(Self { tags })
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
    pub pa: Option<bool>,
    pub ac: bool,
    pub ex: bool,
    pub ca: i64,
    pub description: Option<String>,
    pub member_limit: Option<i32>,
    pub omt: Option<OpenMeta>,
    pub oc: Option<OpenCard>,
    pub op: Option<OpenProfileInfo>,
    pub searchable: bool,
    pub entry_code: Option<String>,
    pub pv: i64,
}

impl std::fmt::Debug for OpenLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenLink").field("link_id", &self.link_id).finish_non_exhaustive()
    }
}

impl OpenLink {
    pub fn from_reply(reply: &Document) -> Result<Self> {
        success(reply)?;
        Self::parse(nested(reply, "ol")?)
    }

    pub fn parse(ol: &Document) -> Result<Self> {
        let host = OpenLinkUser::parse(nested(ol, "olu")?)?;
        let link_type = narrow(int(ol, "lt")?, "lt")?;
        let (oc, op) = if link_type == 1 {
            let card = nested(ol, "oc")?;
            let profile = nested(ol, "op")?;
            (Some(OpenCard {
                t: narrow(int(card, "t")?, "t")?,
                description: text(nested(card, "co")?, "desc")?,
            }), Some(OpenProfileInfo {
                description: super::optional_text(profile, "desc")?,
                tags: match profile.get("tags") {
                    None | Some(Value::Null) => None,
                    Some(Value::Array(tags)) => Some(tags.iter().map(|v| match v {
                        Value::String(s) => Ok(s.clone()),
                        _ => Err(Error::Malformed("tags")),
                    }).collect::<Result<_>>()?),
                    _ => return Err(Error::Malformed("tags")),
                },
            }))
        } else {
            (None, None)
        };
        Ok(Self {
            link_id: positive(ol, "li")?,
            otk: narrow(int(ol, "otk")?, "otk")?,
            name: text(ol, "ln")?,
            invite_url: text(ol, "lu")?,
            cover_url: text(ol, "liu")?,
            lcu: text(ol, "lcu")?,
            host_pi: host.pi,
            host_fpi: host.fpi,
            host_opi: host.opi,
            host_pv: host.pv,
            host: host.member,
            host_opt: host.opt,
            vt: narrow(int(ol, "vt")?, "vt")?,
            pa: super::optional_flag(ol, "pa")?,
            ac: super::flag(ol, "ac")?,
            ex: super::flag(ol, "ex")?,
            ca: int(ol, "ca")?,
            link_type,
            oc,
            op,
            description: super::optional_text(ol, "desc")?,
            member_limit: number32(ol, "ml")?,
            omt: match ol.get("omt") {
                None | Some(Value::Null) => None,
                _ => Some(OpenMeta::parse(nested(ol, "omt")?)?),
            },
            searchable: super::flag(ol, "sc")?,
            entry_code: super::optional_text(ol, "pc")?,
            pv: int(ol, "pv")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberFeed {
    pub feed_type: i32,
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
        let named = |key: &'static str| -> Result<OpenMember> {
            serde::Deserialize::deserialize(&json[key]).map_err(|_| Error::Malformed(key))
        };
        let members: Vec<OpenMember> = if expected == 15 {
            vec![named("newHost")?, named("prevHost")?]
        } else if expected == 4 {
            serde::Deserialize::deserialize(&json["members"])
                .map_err(|_| Error::Malformed("members"))?
        } else {
            vec![named("member")?]
        };
        if members.is_empty() || members.iter().any(|m| m.user_id <= 0) {
            return Err(Error::Malformed("member identity"));
        }
        Ok(Self { feed_type: expected, chat_log: log.clone(), members })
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
        let Push::MemberTypeChanged(mut feed) = Push::feed(&ChatLog::from_row(doc)?)? else {
            return Err(Error::Malformed("member type feed"));
        };
        let mids = integers(doc, "mids")?;
        let mts = integers(doc, "mts")?;
        let pvs = integers(doc, "pvs")?;
        let mut named = std::mem::take(&mut feed.members);
        let mut seen = std::collections::HashSet::new();
        if positive(doc, "c")? != feed.chat_log.chat_id || mids.len() != mts.len()
            || mids.len() != pvs.len() || mids.iter().any(|&id| id <= 0 || !seen.insert(id))
            || named.iter().any(|m| !seen.contains(&m.user_id))
        {
            return Err(Error::Malformed("member type identity"));
        }
        if feed.feed_type == 15 {
            let role = |id| mids.iter().position(|&mid| mid == id).map(|i| mts[i]);
            if role(named[0].user_id) != Some(1) || role(named[1].user_id) != Some(2)
                || mts.iter().filter(|&&mt| mt == 1).count() != 1
            {
                return Err(Error::Malformed("host transfer"));
            }
        }
        feed.members = mids.into_iter().zip(mts).map(|(user_id, mt)| {
            let mut member = match named.iter().position(|m| m.user_id == user_id) {
                Some(i) => named.swap_remove(i),
                None => OpenMember { user_id, nickname: String::new(), mt: None, ptp: None, pli: None },
            };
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
            | Self::Kicked(f) | Self::MemberTypeChanged(f) => Some(f),
            Self::SyncMemType(change) => Some(&change.feed),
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

/// The prefix inserts one space. Preserve any additional whitespace in rest.
pub fn write_mention(chat: i64, user_id: i64, nickname: &str, rest: &str, msg_id: i32) -> Document {
    let token = format!("@{nickname}");
    let message = format!("{token} {rest}");
    // Count whole occurrences only, so @nick does not also match @nickname.
    let occurrences = message.match_indices(&token).filter(|(start, _)| {
        let head = &message[..*start];
        let tail = &message[start + token.len()..];
        (head.is_empty() || head.ends_with(char::is_whitespace))
            && (tail.is_empty() || tail.starts_with(char::is_whitespace))
    }).count();
    let at = (1..=occurrences).collect();
    let mention = super::Mention { at, len: nickname.chars().count(), user_id };
    let extra = serde_json::json!({"mentions": [mention]}).to_string();
    super::write_body(chat, &message, msg_id, 1, extra)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CommentScope {
    ThreadOnly = 2,
    AlsoInRoom = 3,
}

pub fn write_comment(chat: i64, parent: i64, text: &str, scope: CommentScope, msg_id: i32) -> Document {
    let mut body = room(chat)
        .push("extra", Value::String(String::new()))
        .push("msg", Value::String(text.into()))
        .push("msgId", Value::Int32(msg_id));
    if scope == CommentScope::ThreadOnly {
        body = body.push("noSeen", Value::Bool(true));
    }
    body.push("scope", Value::Int32(scope as i32))
        .push("threadId", Value::Int64(parent))
        .push("type", Value::Int32(1))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatLogInfo {
    #[serde(rename = "logId")]
    pub log_id: i64,
    #[serde(rename = "type")]
    pub kind: i32,
}

pub fn rewrites(chat: i64, link: i32, logs: &[ChatLogInfo]) -> Result<Document> {
    if !(1..=30).contains(&logs.len()) || logs.iter().any(|log| log.log_id <= 0) {
        return Err(Error::Malformed("chatLogInfos"));
    }
    let json = serde_json::to_string(logs).map_err(|_| Error::Malformed("chatLogInfos"))?;
    Ok(room(chat).push("chatLogInfos", Value::String(json)).push("linkId", Value::Int32(link)))
}

/// The feed log and the covered log have different IDs. The observed blind
/// operation has hidden=false even though the UI covers every listed target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewritesReply {
    pub chat_log: ChatLog,
    pub cover_type: String,
    pub hidden: bool,
    pub chat_log_infos: Vec<ChatLogInfo>,
    pub log_id: i64,
}

impl RewritesReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        success(doc)?;
        let log = ChatLog::from_row(doc)?;
        let Push::Hidden(reply) = Push::feed(&log)? else {
            return Err(Error::Malformed("REWRITES feed"));
        };
        Ok(reply)
    }

    pub(super) fn from_feed(log: &ChatLog, json: &serde_json::Value) -> Result<Self> {
        let infos: Vec<ChatLogInfo> = serde::Deserialize::deserialize(&json["chatLogInfos"])
            .map_err(|_| Error::Malformed("chatLogInfos"))?;
        let log_id = json["logId"].as_i64().ok_or(Error::Malformed("logId"))?;
        if !infos.iter().any(|row| row.log_id == log_id)
            || infos.iter().any(|row| row.log_id <= 0 || row.log_id == log.log_id)
        {
            return Err(Error::Malformed("REWRITES targets"));
        }
        Ok(Self {
            chat_log: log.clone(),
            cover_type: json["coverType"].as_str().ok_or(Error::Malformed("coverType"))?.into(),
            hidden: json["hidden"].as_bool().ok_or(Error::Malformed("hidden"))?,
            chat_log_infos: infos,
            log_id,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenLinkUser {
    pub member: OpenMember,
    pub pi: String,
    pub fpi: String,
    pub opi: String,
    pub opt: Option<i32>,
    pub pv: i64,
}

impl OpenLinkUser {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            member: OpenMember {
                user_id: positive(doc, "userId")?,
                nickname: text(doc, "nn")?,
                mt: number32(doc, "lmt")?,
                ptp: number32(doc, "ptp")?,
                pli: optional_int(doc, "pli")?,
            },
            pi: text(doc, "pi")?,
            fpi: text(doc, "fpi")?,
            opi: text(doc, "opi")?,
            opt: number32(doc, "opt")?,
            pv: int(doc, "pv")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SyncLinkProfile {
    pub chat_id: i64,
    pub link_id: i64,
    pub olu: OpenLinkUser,
    pub direct_chat: Option<Document>,
}

impl SyncLinkProfile {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            chat_id: positive(doc, "c")?,
            link_id: positive(doc, "li")?,
            olu: OpenLinkUser::parse(nested(doc, "olu")?)?,
            direct_chat: match doc.get("directChat") {
                None | Some(Value::Null) => None,
                _ => Some(nested(doc, "directChat")?.clone()),
            },
        })
    }
}

pub fn infolink(link: i32) -> Document {
    Document::new().push("lis", Value::Array(vec![Value::Int32(link)]))
}

#[derive(Debug, PartialEq, Eq)]
pub struct InfoLinkReply {
    pub ols: Vec<OpenLink>,
}

impl InfoLinkReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        success(doc)?;
        let Some(Value::Array(rows)) = doc.get("ols") else { return Err(Error::Malformed("ols")) };
        let ols = rows.iter().map(|row| match row {
            Value::Document(link) => OpenLink::parse(link),
            _ => Err(Error::Malformed("ol")),
        }).collect::<Result<_>>()?;
        Ok(Self { ols })
    }
}

/// Only the web route "EW" was observed. No fallback routes or automatic retries.
pub fn joininfo_invite(code: &str, route: &str) -> Document {
    use super::reaction::encode;
    Document::new().push("ei", Value::String(code.into()))
        .push("params", Value::String(format!("l={}&r={}", encode(code), encode(route))))
}

/// Rejoin after removal was lifted. This request has no ptp.
pub fn rejoinlink(link: i32) -> Document {
    joininfo(link)
}

pub fn joininfo(link: i32) -> Document {
    Document::new().push("li", Value::Int32(link))
}

pub fn joinlink(link: i32, ptp: i32) -> Document {
    joininfo(link).push("ptp", Value::Int32(ptp))
}

#[derive(Clone, PartialEq, Eq)]
pub struct OpenCard {
    pub t: i32,
    pub description: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct OpenProfileInfo {
    pub description: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, PartialEq)]
pub struct JoinInfoReply {
    pub category: Option<Document>,
    pub ol: OpenLink,
    pub mcnt: Option<i32>,
    pub rt: i32,
    pub rc: i64,
    pub uechk: bool,
}

impl JoinInfoReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            ol: OpenLink::from_reply(doc)?,
            category: match doc.get("category") {
                None | Some(Value::Null) => None,
                _ => Some(nested(doc, "category")?.clone()),
            },
            mcnt: number32(doc, "mcnt")?,
            rt: narrow(int(doc, "rt")?, "rt")?,
            rc: int(doc, "rc")?,
            uechk: super::flag(doc, "uechk")?,
        })
    }
}

pub struct JoinLinkReply {
    pub chat_id: i64,
    pub ol: OpenLink,
    pub olu: OpenLinkUser,
    pub chat_room: Document,
    pub members: Vec<OpenMember>,
    pub member_watermarks: Vec<(i64, i64)>,
    pub chat_log: ChatLog,
}

impl JoinLinkReply {
    pub fn parse(doc: &Document) -> Result<Self> {
        let ol = OpenLink::from_reply(doc)?;
        let chat_id = positive(doc, "c")?;
        let chat_room = nested(doc, "chatRoom")?;
        let chat_log = ChatLog::from_row(doc)?;
        let users = integers(chat_room, "activeMemberIds")?;
        let marks = integers(chat_room, "watermarks")?;
        if positive(chat_room, "chatId")? != chat_id || chat_log.chat_id != chat_id
            || users.len() != marks.len() || users.iter().any(|&id| id <= 0)
            || marks.iter().any(|&mark| mark < 0)
            || ol.link_type == 1 && text(chat_room, "type")? != "OD"
            || ol.link_type == 2 && text(chat_room, "type")? != "OM"
            || optional_int(chat_room, "li")?.is_some_and(|li| li != ol.link_id)
        {
            return Err(Error::Malformed("JOINLINK identity"));
        }
        let Some(Value::Array(rows)) = chat_room.get("members") else {
            return Err(Error::Malformed("members"));
        };
        let members = rows.iter().map(|v| match v {
            Value::Document(member) => OpenMember::parse(member),
            _ => Err(Error::Malformed("member")),
        }).collect::<Result<_>>()?;
        Ok(Self {
            chat_id, ol, chat_log, members,
            olu: OpenLinkUser::parse(nested(doc, "olu")?)?,
            chat_room: chat_room.clone(),
            member_watermarks: users.into_iter().zip(marks).collect(),
        })
    }
}
