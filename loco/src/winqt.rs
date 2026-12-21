//! Windows Qt request bodies for plain LOCO frames inside TLS.

pub mod attachment;
mod call;
mod card;
mod edit;
mod emoticon;
mod flat_json;
mod forward;
pub(crate) mod media;
mod meta;
mod openchat;
pub(crate) mod pilsner;
pub use pilsner::{PilsnerFrame, ZertStatus};
pub(crate) use reaction::PILSNER;
mod reaction;
mod readstate;
mod reply;
pub mod token;
pub(crate) mod upload;

pub use attachment::{
    display_text, display_url, Attachment, Layout, Mention, MiniEmoji, MiniEmojis, MultiPhoto, Photo,
    Poll, Profile, Rendition, Resource, VoiceRoomEvent,
};
pub use call::{CallEvent, CallKind};
pub use card::{Card, CardButton, CardItem, CardThumbnail};
pub use edit::{deletemsg, getmsgs, modifymsg, DeleteMsgReply, Feed, GetMsgsReply, ModifyMsgReply};
pub use emoticon::{emoticon_urls, write_emoticon, Emoticon, EmoticonKind, EmoticonSpec};
pub use forward::{forward, try_forward, write_share, ForwardReply};
pub(crate) use forward::validate_forward_type;
pub use media::{mship, ship, ship_photo, writemedia_file, writemedia_photo, writemedia_photos, MediaInfo, UploadedPhoto};
pub use meta::{Bot, BotUser, ChatMeta, MyReaction, Reaction, VoiceRoomMeta};
pub use openchat::*;
pub use reaction::{pilsner_headers, reaction_add, reaction_remove, validate_reaction_item, ReactionRequest};
pub use readstate::{syncmsg, ChatOnRoomReply, SyncMsgReply};
pub use reply::{write_reply, Reply, ReplySource};

use crate::bson::{Document, Value};
use crate::profile::ClientProfile;
use crate::{Error, Packet, Result};
use rand_core::{OsRng, RngCore};

pub use crate::booking::decode_checkin_endpoint as checkin_endpoint;

// Inferred from one int32 userId and zero-valued int32 lastTokenId and lbk.
// Preserve larger values without truncation.
fn compact_int(n: i64) -> Value {
    i32::try_from(n).map_or(Value::Int64(n), Value::Int32)
}

fn ids(values: &[i64]) -> Value {
    Value::Array(values.iter().copied().map(Value::Int64).collect())
}

/// The observed userId was int32. An int64 fallback is inferred.
pub fn checkin(profile: &ClientProfile, user_id: i64) -> Document {
    Document::new()
        .push("MCCMNC", Value::String(profile.mccmnc.into()))
        .push("appVer", Value::String(profile.app_ver.into()))
        .push("countryISO", Value::String(profile.country_iso.into()))
        .push("lang", Value::String(profile.lang.into()))
        .push("ntype", Value::Int32(profile.ntype))
        .push("os", Value::String(profile.os.into()))
        .push("useSub", Value::Bool(true))
        .push("userId", compact_int(user_id))
        .sorted()
}

pub struct LoginList {
    pub duuid: String,
    pub oauth_token: String,
    pub chat_ids: Vec<i64>,
    pub max_ids: Vec<i64>,
    pub last_token_id: i64,
    pub lbk: i64,
    pub rp: [u8; 6],
    pub pcst: i32,
}

impl LoginList {
    /// Both arrays were empty and both cursors were int32 zero. We infer
    /// int64 array elements and int32 cursors whenever they fit, else int64.
    pub fn to_document(&self, profile: &ClientProfile) -> Document {
        Document::new()
            .push("MCCMNC", Value::String(profile.mccmnc.into()))
            .push("appVer", Value::String(profile.app_ver.into()))
            .push("chatIds", ids(&self.chat_ids))
            .push("dtype", Value::Int32(profile.dtype))
            .push("duuid", Value::String(self.duuid.clone()))
            .push("lang", Value::String(profile.lang.into()))
            .push("lastTokenId", compact_int(self.last_token_id))
            .push("lbk", compact_int(self.lbk))
            .push("maxIds", ids(&self.max_ids))
            .push("ntype", Value::Int32(profile.ntype))
            .push("oauthToken", Value::String(self.oauth_token.clone()))
            .push("os", Value::String(profile.os.into()))
            .push("pcst", Value::Int32(self.pcst))
            .push("prtVer", Value::String(profile.prt_ver.into()))
            .push(
                "rp",
                Value::Binary {
                    subtype: 0,
                    data: self.rp.to_vec(),
                },
            )
            .sorted()
    }
}

pub fn setst(st: i32) -> Document {
    Document::new().push("st", Value::Int32(st))
}

pub fn blsync(pr: i32, r: i32) -> Document {
    Document::new()
        .push("pr", Value::Int32(pr))
        .push("r", Value::Int32(r))
}

pub fn getmetas(cs: &[i64]) -> Document {
    Document::new().push("cs", ids(cs))
}

fn compact_ids(values: &[i64]) -> Value {
    Value::Array(values.iter().copied().map(compact_int).collect())
}

pub use member as member_request;

pub fn member(chat_id: i64, member_ids: &[i64]) -> Document {
    Document::new()
        .push("chatId", compact_int(chat_id))
        .push("memberIds", compact_ids(member_ids))
}

pub fn gettoken() -> Document {
    Document::new().push("ts", compact_ids(&[3, 4, 10, 9, 11, 12, 18]))
}

pub fn mchatlogs(chat_ids: &[i64], sinces: &[i64]) -> Document {
    Document::new()
        .push("chatIds", compact_ids(chat_ids))
        .push("sinces", compact_ids(sinces))
}

pub fn ping() -> Document {
    Document::new()
}

fn room(chat_id: i64) -> Document {
    Document::new().push("chatId", Value::Int64(chat_id))
}

pub fn chatonroom(chat_id: i64, token: i32) -> Document {
    room(chat_id).push("token", Value::Int32(token))
}

pub fn notiread(chat_id: i64, watermark: i64) -> Document {
    room(chat_id)
        .push("notiRead", Value::Bool(true))
        .push("watermark", Value::Int64(watermark))
}

/// ACTION type 1 announces typing independently of WRITE.
pub fn action(chat_id: i64, kind: i32) -> Document {
    room(chat_id).push("type", Value::Int32(kind))
}

pub fn validate_text(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(Error::EmptyText);
    }
    Ok(())
}

pub fn write(chat_id: i64, msg: &str, msg_id: i32) -> Document {
    write_body(chat_id, msg, msg_id, 1, String::new())
}

pub fn validate_raw(kind: i32, msg: &str, extra: Option<&serde_json::Value>) -> Result<String> {
    use serde_json::Value as Json;

    // Server-issued card signatures must not be resent or modified.
    fn signed(value: &Json) -> bool {
        match value {
            Json::Object(map) => map.iter().any(|(k, v)| matches!(k.as_str(), "A" | "K" | "ka") || signed(v)),
            Json::Array(items) => items.iter().any(signed),
            _ => false,
        }
    }

    if kind <= 0 || kind & 0x4000 != 0 { return Err(Error::RawRejected("invalid or deleted type")); }
    if msg.chars().nth(4000).is_some() { return Err(Error::RawRejected("msg exceeds 4000 characters")); }
    let compact = match extra {
        None => String::new(),
        Some(v) if !v.is_object() => return Err(Error::RawRejected("extra must be an object")),
        Some(v) if signed(v) => return Err(Error::RawRejected("signature field in extra")),
        Some(v) => v.to_string(),
    };
    if compact.len() > 8192 { return Err(Error::RawRejected("extra exceeds 8192 bytes")); }
    if msg.trim().is_empty() && matches!(compact.as_str(), "" | "{}") {
        return Err(Error::RawRejected("blank msg requires nonempty extra"));
    }
    Ok(compact)
}

pub fn write_raw(chat_id: i64, kind: i32, msg: &str, extra: String, msg_id: i32) -> Document {
    write_body(chat_id, msg, msg_id, kind, extra)
}

fn write_body(chat_id: i64, msg: &str, msg_id: i32, kind: i32, extra: String) -> Document {
    room(chat_id)
        .push("extra", Value::String(extra))
        .push("msg", Value::String(msg.into()))
        .push("msgId", Value::Int32(msg_id))
        .push("scope", Value::Int32(1))
        .push("type", Value::Int32(kind))
        .sorted()
}

/// [추정] Choose a positive int32 seed. The official derivation is unknown.
pub fn generate_msg_id() -> i32 {
    loop {
        let id = (OsRng.next_u32() & i32::MAX as u32) as i32;
        if id > 0 {
            return id;
        }
    }
}

pub(crate) fn optional_int(doc: &Document, key: &'static str) -> Result<Option<i64>> {
    match doc.get(key) {
        Some(Value::Int32(n)) => Ok(Some(i64::from(*n))),
        Some(Value::Int64(n)) => Ok(Some(*n)),
        None | Some(Value::Null) => Ok(None),
        _ => Err(Error::Malformed(key)),
    }
}

fn int(doc: &Document, key: &'static str) -> Result<i64> {
    optional_int(doc, key)?.ok_or(Error::Malformed(key))
}

fn narrow(n: i64, key: &'static str) -> Result<i32> {
    i32::try_from(n).map_err(|_| Error::Malformed(key))
}

pub(crate) fn kind(doc: &Document) -> Result<i32> {
    narrow(int(doc, "type")?, "type")
}

fn text(doc: &Document, key: &'static str) -> Result<String> {
    Ok(optional_text(doc, key)?.unwrap_or_default())
}

fn optional_text(doc: &Document, key: &'static str) -> Result<Option<String>> {
    match doc.get(key) {
        Some(Value::String(s)) => Ok(Some(s.clone())),
        None | Some(Value::Null) => Ok(None),
        _ => Err(Error::Malformed(key)),
    }
}

fn flag(doc: &Document, key: &'static str) -> Result<bool> {
    Ok(optional_flag(doc, key)?.unwrap_or(false))
}

fn optional_flag(doc: &Document, key: &'static str) -> Result<Option<bool>> {
    match doc.get(key) {
        Some(Value::Bool(b)) => Ok(Some(*b)),
        None | Some(Value::Null) => Ok(None),
        _ => Err(Error::Malformed(key)),
    }
}

/// Missing optional numeric and string fields default to zero and empty.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatLog {
    pub log_id: i64,
    pub chat_id: i64,
    pub author_id: i64,
    pub kind: i32,
    pub send_at: i64,
    pub message: String,
    pub attachment: String,
    pub prev_id: i64,
    pub msg_id: i64,
    pub revision: i32,
    pub scope: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplement: Option<String>,
    #[serde(default)]
    pub referer: i32,
}

impl std::fmt::Debug for ChatLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Raw attachments and call notices can include signatures or tokens.
        let message = if matches!(self.kind, 51 | 52) { "[redacted]".into() } else { display_text(&self.message) };
        let attachment = "[redacted]";
        f.debug_struct("ChatLog")
            .field("log_id", &self.log_id)
            .field("chat_id", &self.chat_id)
            .field("author_id", &self.author_id)
            .field("kind", &self.kind)
            .field("send_at", &self.send_at)
            .field("message", &message)
            .field("attachment", &attachment)
            .field("prev_id", &self.prev_id)
            .field("msg_id", &self.msg_id)
            .field("revision", &self.revision)
            .field("scope", &self.scope)
            .field("thread_id", &self.thread_id)
            .finish()
    }
}

impl ChatLog {
    pub fn parse(doc: &Document) -> Result<Self> {
        Self::with_envelope(doc, None, None)
    }

    /// History can contain a direct chat log or a MSG-style envelope.
    pub(crate) fn from_row(row: &Document) -> Result<Self> {
        match row.get("chatLog") {
            Some(Value::Document(log)) => Self::with_envelope(
                log,
                optional_int(row, "chatId")?,
                optional_int(row, "logId")?,
            ),
            None => Self::parse(row),
            _ => Err(Error::Malformed("chatLog")),
        }
    }

    fn with_envelope(doc: &Document, chat: Option<i64>, log: Option<i64>) -> Result<Self> {
        let identity = |key, outer| {
            let inner = optional_int(doc, key)?;
            let id = inner.or(outer).ok_or(Error::Malformed(key))?;
            if id <= 0 || outer.is_some_and(|n| n != id) {
                return Err(Error::Malformed(key));
            }
            Ok(id)
        };
        let number = |key| optional_int(doc, key).map(Option::unwrap_or_default);
        let supplement = optional_text(doc, "supplement")?;
        // Keep the original JSON. Prefer the BSON fields when both forms exist.
        let mut scope = number32(doc, "scope")?;
        let mut thread_id = optional_int(doc, "threadId")?;
        if let Some(raw) = &supplement {
            if let Ok(fields) = flat_json::nested_object(raw) {
                scope = scope.or_else(|| fields.number("scope"));
                thread_id = thread_id.or_else(|| fields.number("threadId"));
            }
        }
        let mut log = Self {
            log_id: identity("logId", log)?,
            chat_id: identity("chatId", chat)?,
            author_id: number("authorId")?,
            kind: kind(doc)?,
            send_at: number("sendAt")?,
            message: text(doc, "message")?,
            attachment: text(doc, "attachment")?,
            prev_id: number("prevId")?,
            msg_id: number("msgId")?,
            revision: narrow(number("revision")?, "revision")?,
            referer: narrow(number("referer")?, "referer")?,
            scope: scope.unwrap_or_default(),
            thread_id,
            supplement,
        };
        if log.is_deleted() {
            log.mark_deleted();
        }
        Ok(log)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsgPush {
    pub chat_id: i64,
    pub log_id: i64,
    pub chat_log: ChatLog,
    pub no_seen: bool,
    pub silence: bool,
    pub push_alert: Option<bool>,
    pub author_nickname: Option<String>,
    pub noti_read: Option<bool>,
    pub link_id: Option<i64>,
}

impl MsgPush {
    pub fn parse(doc: &Document) -> Result<Self> {
        let Some(Value::Document(inner)) = doc.get("chatLog") else {
            return Err(Error::Malformed("chatLog"));
        };
        let chat_id = int(doc, "chatId")?;
        let chat_log = ChatLog::with_envelope(inner, Some(chat_id), optional_int(doc, "logId")?)?;
        Ok(Self {
            chat_id,
            log_id: chat_log.log_id,
            chat_log,
            no_seen: flag(doc, "noSeen")?,
            silence: flag(doc, "silence")?,
            author_nickname: optional_text(doc, "authorNickname")?,
            link_id: optional_int(doc, "li")?,
            noti_read: optional_flag(doc, "notiRead")?,
            push_alert: optional_flag(doc, "pushAlert")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteReply {
    pub chat_id: i64,
    pub log_id: i64,
    pub send_at: i64,
    pub msg_id: i64,
    pub prev_id: i64,
}

impl WriteReply {
    /// A plain WRITE may return only metadata. Prefer server-rewritten fields
    /// whenever a full chatLog is present, including explicitly empty strings.
    pub(crate) fn confirmed_log(
        &self,
        request: &Document,
        response: &Document,
        user_id: i64,
    ) -> Result<ChatLog> {
        let mut log = match response.get("chatLog") {
            Some(Value::Document(inner)) => {
                let mut log = ChatLog::from_row(response)?;
                if log.chat_id != self.chat_id || log.log_id != self.log_id
                    || inner.get("msgId").is_some() && log.msg_id != self.msg_id
                {
                    return Err(Error::Malformed("WRITE chatLog identity"));
                }
                if log.scope == 0 && inner.get("scope").is_none() {
                    log.scope = number32(request, "scope")?.unwrap_or_default();
                }
                if log.thread_id.is_none() && inner.get("threadId").is_none() {
                    log.thread_id = optional_int(request, "threadId")?;
                }
                if inner.get("message").is_none() {
                    log.message = text(request, "msg")?;
                }
                if inner.get("attachment").is_none() {
                    log.attachment = text(request, "extra")?;
                }
                log
            }
            _ => ChatLog {
                chat_id: self.chat_id,
                log_id: self.log_id,
                author_id: user_id,
                kind: kind(request)?,
                send_at: self.send_at,
                message: text(request, "msg")?,
                attachment: text(request, "extra")?,
                prev_id: self.prev_id,
                msg_id: self.msg_id,
                revision: 0,
                referer: 0,
                scope: number32(request, "scope")?.unwrap_or_default(),
                thread_id: optional_int(request, "threadId")?,
                supplement: optional_text(request, "supplement")?,
            },
        };
        if log.author_id == 0 {
            log.author_id = user_id;
        }
        log.msg_id = self.msg_id;
        Ok(log)
    }

    pub fn parse(doc: &Document) -> Result<Self> {
        // [관찰] Type 26 returns the send metadata inside a full chatLog.
        let (chat_id, log_id, metadata) = match doc.get("chatLog") {
            Some(Value::Document(inner)) if doc.get("msgId").is_none() => {
                let log = ChatLog::from_row(doc)?;
                (log.chat_id, log.log_id, inner)
            }
            _ => (int(doc, "chatId")?, int(doc, "logId")?, doc),
        };
        Ok(Self {
            chat_id,
            log_id,
            send_at: int(metadata, "sendAt")?,
            msg_id: int(metadata, "msgId")?,
            prev_id: optional_int(metadata, "prevId")?.unwrap_or_default(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecUnread {
    pub chat_id: i64,
    pub user_id: i64,
    pub watermark: i64,
    pub service_id: Option<i64>,
}

impl DecUnread {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            chat_id: int(doc, "chatId")?,
            user_id: int(doc, "userId")?,
            watermark: int(doc, "watermark")?,
            service_id: optional_int(doc, "serviceId")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncAction {
    pub user_id: i64,
    pub chat_id: i64,
    pub kind: i32,
    pub log_id: i64,
}

impl SyncAction {
    pub fn parse(doc: &Document) -> Result<Self> {
        Ok(Self {
            user_id: int(doc, "userId")?,
            chat_id: int(doc, "chatId")?,
            kind: kind(doc)?,
            log_id: int(doc, "logId")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Push {
    Pilsner(PilsnerFrame),
    Msg(MsgPush),
    SyncModMsg(ModifyMsgReply),
    SyncDlMsg(DeleteMsgReply),
    DecUnread(DecUnread),
    /// Identified by the session using its own account ID.
    SelfDecUnread(DecUnread),
    SyncAction(SyncAction),
    MemberJoined(MemberFeed),
    MemberLeft(MemberFeed),
    MemberKicked(MemberFeed),
    Kicked(MemberFeed),
    SyncMemType(SetMemTypeReply),
    SyncLinkUp(Box<OpenLink>),
    LinkUpdated(Box<OpenLink>),
    StaffOnlyTalk { chat_id: i64, log_id: i64, event_type: i32 },
    VoiceRoom { chat_id: i64, revision: i64, meta: VoiceRoomMeta },
    MemberTypeChanged(MemberFeed),
    SyncLinkPf(SyncLinkProfile),
    Hidden(RewritesReply),
    Reactions {
        chat_id: i64,
        link_id: Option<i64>,
        log_id: i64,
        revision: i64,
        reactions: Vec<Reaction>,
        mine: Option<Vec<MyReaction>>,
    },
    Bots { chat_id: i64, bots: Vec<Bot>, author_id: i64, revision: i64 },
    BotChanged { chat_id: i64, log_id: i64, added: bool, bot: BotUser, by: BotUser },
    Notice { chat_id: i64, log_id: i64, web_link: String },
    Feed { chat_id: i64, log_id: i64, feed_type: i32 },
    ChatMeta { chat_id: i64, metas: Vec<ChatMeta> },
    Other { method: String, body: Document },
}

impl Push {
    pub fn parse(method: &str, body: Document) -> Result<Self> {
        Ok(match method {
            "SYNCLINKUP" => Self::SyncLinkUp(Box::new(OpenLink::from_reply(&body)?)),
            "LNKUPDATED" => Self::LinkUpdated(Box::new(OpenLink::from_reply(&body)?)),
            "SYNCMEMT" => Self::SyncMemType(SetMemTypeReply::parse(&body)?),
            "KICKED" => {
                let log = ChatLog::from_row(&body)?;
                if int(&body, "chatId")? != log.chat_id {
                    return Err(Error::Malformed("KICKED chatId"));
                }
                Self::Kicked(MemberFeed::parse(&log, 6)?)
            }
            "SYNCLINKPF" => Self::SyncLinkPf(SyncLinkProfile::parse(&body)?),
            "REWRITES" => Self::Hidden(RewritesReply::parse(&body)?),
            "CHGLOGMETA" if optional_int(&body, "type")? == Some(2) => Self::reactions(&body)?,
            "CHGMETA" => {
                if let Some(Value::Document(meta)) = body.get("meta") {
                    match optional_int(meta, "type")? {
                        Some(21) => return Self::bots(&body, meta),
                        Some(t @ (16 | 17)) => return Self::voice_room(&body, meta, t),
                        _ => (),
                    }
                }
                Self::Other { method: method.into(), body }
            }
            "CHGMOMETAS" => Self::chat_meta(&body)?,
            "NEWMEM" => Self::MemberJoined(MemberFeed::parse(&ChatLog::from_row(&body)?, 4)?),
            "DELMEM" => Self::MemberLeft(MemberFeed::parse(&ChatLog::from_row(&body)?, 2)?),
            "KICKMEM" => Self::MemberKicked(KickMemReply::parse(&body)?.feed),
            "SETMEMTYPE" => Self::MemberTypeChanged(SetMemTypeReply::parse(&body)?.feed),
            "FEED" => Self::feed(&ChatLog::from_row(&body)?)?,
            "MSG" => Self::Msg(MsgPush::parse(&body)?),
            "SYNCMODMSG" => Self::SyncModMsg(ModifyMsgReply::push(&body)?),
            "SYNCDLMSG" => Self::SyncDlMsg(DeleteMsgReply::push(&body)?),
            "DECUNREAD" => Self::DecUnread(DecUnread::parse(&body)?),
            "SYNCACTION" => Self::SyncAction(SyncAction::parse(&body)?),
            _ => Self::Other { method: method.into(), body },
        })
    }

    pub fn from_packet(packet: &Packet) -> Result<Self> {
        Self::parse(&packet.header.method, Document::decode(&packet.body)?)
    }
}

#[test]
fn raw_write_limits() {
    use serde_json::json;
    for kind in [0, 0x4001] {
        assert!(validate_raw(kind, "ok", None).is_err());
    }
    assert!(validate_raw(1, "ok", Some(&json!([]))).is_err());
    assert!(validate_raw(1, "  ", Some(&json!({}))).is_err());
    assert_eq!(validate_raw(1, &"😺".repeat(4000), None).unwrap(), "");
    assert!(validate_raw(1, &"😺".repeat(4001), None).is_err());
    let payload = "😺".repeat(2046);
    assert_eq!(validate_raw(1, "", Some(&json!({"x":payload}))).unwrap().len(), 8192);
    assert!(validate_raw(1, "", Some(&json!({"x":format!("{payload}x")}))).is_err());
}

#[test]
fn raw_signature_keys_are_exact() {
    use serde_json::json;
    for key in ["A", "K", "ka"] {
        let extra = json!({"items":[{key:null}]});
        assert_eq!(validate_raw(71, "", Some(&extra)).unwrap_err().code(), "raw_rejected");
    }
    assert!(validate_raw(71, "", Some(&json!({"a":1,"k":1,"KA":1,"Alt":1}))).is_ok());
}
