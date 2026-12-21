//! Room metadata and open-chat identities are scoped to a chat, including on reload.

use std::collections::{BTreeMap, BTreeSet};

use super::{Session, SyncState};
use crate::bson::{Document, Value};
use crate::transport::TimedStream;
use crate::winqt::{self, optional_int, ChatLog, OpenLink, OpenMember, Push};
use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Direct,
    Multi,
    OpenMulti,
    OpenDirect,
    Other(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoomInfo {
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub team: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub metas_parsed: bool,
    pub link_id: Option<i64>,
    pub opt: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otk: Option<i32>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub last_host_change: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<i64, CachedMember>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden_logs: BTreeSet<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CachedMember {
    pub profile: OpenMember,
    pub active: bool,
    // Do not let a duplicate join or a history page roll back a newer nickname.
    pub last_log_id: i64,
    // A nickname update may arrive before the role push for an earlier log.
    #[serde(default)]
    pub last_role_log_id: i64,
    // A lookup can still be in flight when the same ID leaves and rejoins.
    #[serde(default)]
    pub last_join_id: i64,
}

impl<S: TimedStream> Session<S> {
    /// The active member in this OM room, independent of who created it.
    pub fn own_role(&self, chat: i64) -> Option<i32> {
        let room = self.state.rooms.get(&chat)?;
        if room.read_only || room.kind.as_deref() != Some("OM") { return None; }
        let member = room.members.get(&self.user_id)?;
        member.active.then_some(member.profile.mt).flatten()
    }

    /// Guard construction too. A cached request must still pass the send-time check.
    pub fn deletelink(&self, chat: i64) -> Result<Document> {
        if self.own_role(chat) != Some(1) { return Err(Error::OnlyHostCanDelete); }
        let li = self.state.wire_link(chat)?.ok_or(Error::OnlyHostCanDelete)?;
        Ok(Document::new().push("li", Value::Int32(li)))
    }

    /// Hosts delete and leave. No member leave packet has been observed.
    pub fn leave_open_chat(&mut self, chat: i64) -> Result<crate::Packet> {
        if self.own_role(chat) != Some(1) { return Err(Error::MemberLeaveNotObserved); }
        self.send_request("DELETELINK", self.deletelink(chat)?)
    }

    pub(super) fn delete_target(&self, body: &Document) -> Result<i64> {
        let li = optional_int(body, "li")?.ok_or(Error::Malformed("li"))?;
        let mut rooms = self.state.rooms.iter().filter(|(_, room)| room.link_id == Some(li));
        let (&chat, _) = rooms.next().ok_or(Error::OnlyHostCanDelete)?;
        if rooms.next().is_some() || *body != self.deletelink(chat)? {
            return Err(Error::OnlyHostCanDelete);
        }
        Ok(chat)
    }

    pub(super) fn mark_read_only(&mut self, chat: i64) {
        self.close_room(chat);
        let room = self.state.rooms.entry(chat).or_default();
        room.read_only = true;
        let me = room.user(self.user_id);
        me.active = false;
        me.profile.mt = None;
    }

    pub(super) fn merge_infolink(&mut self, link: i64, packet: &crate::Packet) -> Result<()> {
        let reply = winqt::InfoLinkReply::parse(&Document::decode(&packet.body)?)?;
        let [ol] = reply.ols.as_slice() else { return Err(Error::Malformed("INFOLINK ols")) };
        if ol.link_id != link { return Err(Error::Malformed("INFOLINK li")); }
        self.state.link_update(ol);
        Ok(())
    }
}

impl RoomInfo {
    pub(super) fn apply_meta(&mut self, meta: &Document) -> bool {
        match (optional_int(meta, "type"), meta.get("content")) {
            (Ok(Some(3)), Some(Value::String(name))) => self.name = Some(name.clone()),
            (Ok(Some(15)), _) => self.team = true,
            _ => return false,
        }
        true
    }

    fn apply_metas(&mut self, metas: &[Value]) {
        for meta in metas {
            if let Value::Document(meta) = meta { self.apply_meta(meta); }
        }
        self.metas_parsed = true;
    }

    fn apply_link(&mut self, link: &OpenLink) {
        // [추정] Ignore snapshots older than the transfer, including late replies.
        if self.otk.is_some_and(|old| old > link.otk) { return; }
        self.otk = Some(link.otk);
        self.name = Some(link.name.clone());
        for cached in self.members.values_mut() {
            if cached.profile.mt == Some(1) && cached.profile.user_id != link.host.user_id {
                cached.profile.mt = Some(2);
            }
        }
        self.user(link.host.user_id).profile.mt = link.host.mt;
        self.profile(link.host.clone());
    }

    fn user(&mut self, user_id: i64) -> &mut CachedMember {
        self.members.entry(user_id).or_insert_with(|| CachedMember {
            profile: OpenMember { user_id, nickname: String::new(), mt: None, ptp: None, pli: None },
            active: true,
            last_log_id: 0,
            last_role_log_id: 0,
            last_join_id: 0,
        })
    }

    fn profile(&mut self, update: OpenMember) {
        let profile = &mut self.user(update.user_id).profile;
        if !update.nickname.is_empty() {
            profile.nickname = update.nickname;
        }
        profile.mt = update.mt.or(profile.mt);
        if update.ptp.is_some() {
            profile.ptp = update.ptp;
            profile.pli = update.pli;
        }
    }

    fn ids(&mut self, doc: &Document, key: &str) {
        if let Some(Value::Array(ids)) = doc.get(key) {
            for id in ids {
                let id = match id {
                    Value::Int64(n) => *n,
                    Value::Int32(n) => i64::from(*n),
                    _ => continue,
                };
                if id > 0 {
                    self.user(id).active = true;
                }
            }
        }
    }
}

impl SyncState {
    pub fn is_read_only(&self, chat: i64) -> bool {
        self.rooms.get(&chat).is_some_and(|room| room.read_only)
    }

    pub(super) fn link_update(&mut self, link: &OpenLink) {
        if link.link_type != 2 { return; }
        for room in self.rooms.values_mut().filter(|room| room.link_id == Some(link.link_id)
            && matches!(room.kind.as_deref(), None | Some("OM")))
        {
            room.kind = Some("OM".into());
            room.apply_link(link);
        }
    }

    /// Only a new live host-transfer push triggers a lookup. No lookups from history.
    pub(super) fn sync_roles(&mut self, change: &winqt::SetMemTypeReply) -> Result<bool> {
        let chat = change.feed.chat_log.chat_id;
        if self.chat_kind(chat).is_some_and(|kind| kind != ChatKind::OpenMulti) {
            return Err(Error::Malformed("SYNCMEMT room"));
        }
        self.observe_link(chat, change.link_id)?;
        let room = self.rooms.entry(chat).or_default();
        room.kind = Some("OM".into());
        let log = change.feed.chat_log.log_id;
        if change.feed.feed_type != 15 || log <= room.last_host_change { return Ok(false); }
        room.last_host_change = log;
        room.otk = room.otk.max(change.otk);
        Ok(true)
    }

    pub fn chat_kind(&self, chat: i64) -> Option<ChatKind> {
        Some(match self.rooms.get(&chat)?.kind.as_deref()? {
            "DirectChat" | "Direct" => ChatKind::Direct,
            "MultiChat" | "Multi" => ChatKind::Multi,
            "OM" => ChatKind::OpenMulti,
            "OD" => ChatKind::OpenDirect,
            other => ChatKind::Other(other.into()),
        })
    }

    pub fn link_id(&self, chat: i64) -> Option<i64> {
        self.rooms.get(&chat)?.link_id
    }

    pub fn member(&self, chat: i64, user: i64) -> Option<&CachedMember> {
        self.rooms.get(&chat)?.members.get(&user)
    }

    /// Resolve at display time, even for older logs and departed members.
    pub fn nickname(&self, chat: i64, user: i64) -> Option<&str> {
        let name = self.member(chat, user)?.profile.nickname.as_str();
        (!name.is_empty()).then_some(name)
    }

    pub fn is_hidden(&self, chat: i64, log: i64) -> bool {
        self.rooms.get(&chat).is_some_and(|room| room.hidden_logs.contains(&log))
    }

    pub(super) fn hide(&mut self, feed: &winqt::RewritesReply) {
        if feed.cover_type == "openchat_blind" {
            let room = self.rooms.entry(feed.chat_log.chat_id).or_default();
            room.hidden_logs.extend(feed.chat_log_infos.iter().map(|info| info.log_id));
        }
    }

    pub(super) fn is_open_chat(&self, chat: i64) -> bool {
        self.rooms.get(&chat).is_some_and(|room| match room.kind.as_deref() {
            Some("OM" | "OD") => true,
            None => room.link_id.is_some(),
            _ => false,
        })
    }

    // A link alone does not distinguish OD from OM. Keep it until t arrives.
    pub(super) fn observe_link(&mut self, chat: i64, link: i64) -> Result<()> {
        let room = self.rooms.entry(chat).or_default();
        if link <= 0 || room.link_id.is_some_and(|old| old != link)
            || !matches!(room.kind.as_deref(), None | Some("OM" | "OD"))
        {
            return Err(Error::Malformed("open chat link"));
        }
        room.link_id = Some(link);
        Ok(())
    }

    pub(super) fn profile_change(&mut self, push: &winqt::SyncLinkProfile) -> Result<()> {
        self.observe_link(push.chat_id, push.link_id)?;
        let cursor = self.last_log(push.chat_id);
        let room = self.rooms.entry(push.chat_id).or_default();
        let cached = room.user(push.olu.member.user_id);
        cached.last_log_id = cached.last_log_id.max(cursor);
        // Invalidate an older join's in-flight MEMBER lookup.
        cached.last_join_id = 0;
        room.profile(push.olu.member.clone());
        Ok(())
    }

    pub(super) fn joined(&mut self, reply: winqt::JoinLinkReply) -> Result<()> {
        let chat = reply.chat_id;
        self.room_info(chat, &reply.chat_room)?;
        self.observe_link(chat, reply.ol.link_id)?;
        let room = self.rooms.entry(chat).or_default();
        room.opt = reply.olu.opt.or(room.opt);
        room.read_only = false;
        let me = room.user(reply.olu.member.user_id);
        me.active = true;
        me.last_role_log_id = reply.chat_log.log_id;
        me.last_log_id = me.last_log_id.max(reply.chat_log.log_id);
        room.apply_link(&reply.ol);
        room.profile(reply.olu.member);
        self.advance(chat, reply.chat_log.log_id);
        self.recent_logs.remember(reply.chat_log);
        Ok(())
    }

    pub(super) fn wire_link(&self, chat: i64) -> Result<Option<i32>> {
        if !self.is_open_chat(chat) { return Ok(None); }
        self.link_id(chat).filter(|&n| n > 0).and_then(|n| i32::try_from(n).ok())
            .map(Some).ok_or(Error::Malformed("open chat li"))
    }

    pub(super) fn receipt(&self, chat: i64, mark: i64) -> Result<Document> {
        Ok(match self.wire_link(chat)? {
            Some(link) => winqt::notiread_open(chat, link, mark),
            None => winqt::notiread(chat, mark),
        })
    }

    /// Merge partial lists, CHATONROOM and the long form chatRoom.
    pub(super) fn room_info(&mut self, chat: i64, doc: &Document) -> Result<()> {
        let kind = doc.get("t").or_else(|| doc.get("type"));
        let link = optional_int(doc, "li")?.filter(|&n| n > 0);
        let name = doc.get("name").or_else(|| doc.get("chatName")).or_else(|| doc.get("n"));
        if !matches!(kind, Some(Value::String(_))) && !matches!(name, Some(Value::String(_))) && link.is_none() && !self.rooms.contains_key(&chat) {
            return Ok(());
        }
        let room = self.rooms.entry(chat).or_default();
        if let Some(Value::String(t)) = kind {
            if room.kind.as_ref().is_some_and(|old| old != t) {
                *room = RoomInfo::default();
            }
            // Discard untyped NEWMEM profiles when a regular room is identified.
            if room.kind.is_none() && !matches!(t.as_str(), "OM" | "OD") { room.members.clear(); }
            room.kind = Some(t.clone());
        }
        if let Some(Value::String(name)) = name {
            room.name = Some(name.clone());
        }
        if let Some(id) = link {
            if room.link_id.is_some_and(|old| old != id) {
                return Err(Error::Malformed("open chat link"));
            }
            room.link_id = Some(id);
        }
        if matches!(room.kind.as_deref(), Some("OM" | "OD")) {
            if let Some(token) = optional_int(doc, "o")?.and_then(|n| i32::try_from(n).ok()) {
                self.room_tokens.insert(chat, token);
            }
            room.opt = winqt::number32(doc, "opt")?.or(room.opt);
            room.ids(doc, "a");
            room.ids(doc, "activeMemberIds");
            room.ids(doc, "i");
            if let Some(Value::Array(members)) = doc.get("members") {
                for entry in members {
                    if let Value::Document(member) = entry {
                        room.profile(OpenMember::parse(member)?);
                    }
                }
            }
        } else if matches!(doc.get("activeMemberIds"), Some(Value::Array(_))) {
            // Replace only on an explicit snapshot. Partial LOGINLIST rows omit it.
            room.members.clear();
            room.ids(doc, "activeMemberIds");
        }
        Ok(())
    }

    pub(super) fn sync_create(&mut self, body: &Document) -> Result<()> {
        let Some(Value::Document(doc)) = body.get("chatRoom") else {
            return Err(Error::Malformed("SYNCCREATE chatRoom"));
        };
        let chat = optional_int(body, "chatId")?.filter(|&id| id > 0)
            .ok_or(Error::Malformed("SYNCCREATE chatId"))?;
        if optional_int(doc, "chatId")? != Some(chat) || !matches!(doc.get("type"), Some(Value::String(_))) {
            return Err(Error::Malformed("SYNCCREATE room"));
        }
        let last = optional_int(doc, "lastLogId")?.unwrap_or(0);
        self.room_info(chat, doc)?;
        self.advance(chat, last);
        if let Some(Value::Array(metas)) = doc.get("metas") {
            self.rooms.entry(chat).or_default().apply_metas(metas);
        }
        Ok(())
    }

    pub(super) fn getmetas(&mut self, reply: &Document) {
        let Some(Value::Array(rows)) = reply.get("mss") else { return };
        for row in rows {
            let Value::Document(row) = row else { continue };
            let Ok(Some(chat)) = optional_int(row, "c") else { continue };
            if let (Some(room), Some(Value::Array(metas))) = (self.rooms.get_mut(&chat), row.get("ms")) {
                room.apply_metas(metas);
            }
        }
    }

    pub(super) fn room_list(&mut self, reply: &Document) -> Result<()> {
        for key in ["chatDatas", "chatRooms", "chats"] {
            if let Some(Value::Array(rows)) = reply.get(key) {
                for row in rows {
                    let Value::Document(doc) = row else { return Err(Error::Malformed(key)) };
                    let id = optional_int(doc, "c")?.or(optional_int(doc, "chatId")?)
                        .filter(|&n| n > 0).ok_or(Error::Malformed("chat id"))?;
                    self.room_info(id, doc)?;
                }
            }
        }
        if let Some(Value::Document(doc)) = reply.get("chatRoom") {
            let chat = optional_int(doc, "chatId")?.filter(|&n| n > 0)
                .ok_or(Error::Malformed("chatId"))?;
            self.room_info(chat, doc)?;
            if let Some(Value::Document(ol)) = reply.get("ol") {
                let link = OpenLink::parse(ol)?;
                self.observe_link(chat, link.link_id)?;
                let room = self.rooms.entry(chat).or_default();
                room.opt = link.host_opt.or(room.opt);
                room.apply_link(&link);
            }
        }
        Ok(())
    }

    pub(super) fn member_reply(&mut self, chat: i64, reply: &Document, joined: Option<(i64, i64)>) -> Result<()> {
        if !self.is_open_chat(chat) && !(joined.is_some() && self.chat_kind(chat).is_none()) {
            return Ok(());
        }
        if optional_int(reply, "chatId")? != Some(chat) {
            return Err(Error::Malformed("MEMBER chatId"));
        }
        let Some(Value::Array(rows)) = reply.get("members") else {
            return Err(Error::Malformed("members"));
        };
        let members = rows.iter().map(|row| {
            let Value::Document(doc) = row else { return Err(Error::Malformed("member")) };
            let member = OpenMember::parse(doc)?;
            if joined.is_some_and(|(id, _)| id != member.user_id) {
                return Err(Error::Malformed("MEMBER userId"));
            }
            Ok(member)
        }).collect::<Result<Vec<_>>>()?;
        let cursor = self.last_log(chat);
        let room = self.rooms.entry(chat).or_default();
        for mut member in members {
            let old = room.user(member.user_id);
            if !old.active || joined.is_some_and(|(_, log)| log != old.last_join_id) {
                continue;
            }
            if joined.is_none() {
                // Profile snapshot fetched at login takes precedence over catch-up history.
                old.last_log_id = old.last_log_id.max(cursor);
            } else if joined.is_some_and(|(_, log)| log < old.last_log_id) {
                // A newer push can arrive while the lookup is pending.
                member.nickname.clear();
                member.mt = old.profile.mt.or(member.mt);
                if old.profile.ptp.is_some() {
                    member.ptp = old.profile.ptp;
                    member.pli = old.profile.pli;
                }
            }
            room.profile(member);
        }
        Ok(())
    }

    pub(super) fn author(&mut self, chat: i64, user: i64, log: i64, name: Option<&str>) {
        if user <= 0 || !self.is_open_chat(chat) { return; }
        let cached = self.rooms.entry(chat).or_default().user(user);
        if log > cached.last_log_id {
            if let Some(name) = name.filter(|s| !s.is_empty()) {
                cached.profile.nickname = name.into();
            }
            cached.last_log_id = log;
            cached.active = true;
        }
    }

    /// Return only new join IDs. Historical rows never trigger lookups.
    pub(super) fn membership(&mut self, event: &Push, history: bool) -> Vec<i64> {
        let (feed, joining, leaving) = match event {
            Push::MemberJoined(f) => (f, true, false),
            Push::Kicked(f) | Push::MemberKicked(f) | Push::MemberLeft(f) => (f, false, true),
            Push::MemberTypeChanged(f) => (f, false, false),
            Push::SyncMemType(change) => (&change.feed, false, false),
            _ => return vec![],
        };
        let chat = feed.chat_log.chat_id;
        let log = feed.chat_log.log_id;
        // NEWMEM can precede room metadata. Keep its IDs local to this chat
        // without inferring a room type or link from a membership feed.
        if !matches!(self.chat_kind(chat), None | Some(ChatKind::OpenMulti | ChatKind::OpenDirect)) { return vec![]; }
        let room = self.rooms.entry(chat).or_default();
        let mut lookups = Vec::new();
        for member in &feed.members {
            let cached = room.user(member.user_id);
            // A history row has no parallel role arrays. A live push can fill
            // them even when a newer chat message already updated the nickname.
            if matches!(event, Push::SyncMemType(_)) {
                if log <= cached.last_role_log_id { continue; }
                cached.last_role_log_id = log;
                cached.profile.mt = member.mt;
            }
            if cached.last_log_id >= log { continue; }
            if joining || leaving || member.mt.is_some() {
                cached.last_role_log_id = log;
            }
            if joining {
                cached.last_join_id = log;
                if !history { lookups.push(member.user_id); }
                // A host profile from ol can precede its own initial history row.
                if !history || cached.last_log_id != 0 {
                    cached.profile.mt = None;
                    cached.profile.ptp = None;
                    cached.profile.pli = None;
                }
            }
            if leaving { cached.profile.mt = None; }
            cached.active = !leaving;
            cached.last_log_id = log;
            room.profile(member.clone());
        }
        lookups
    }

    pub(super) fn history_feed(&mut self, log: &ChatLog) {
        if log.kind != 0 { return; }
        match Push::feed(log) {
            Ok(Push::Hidden(feed)) => self.hide(&feed),
            Ok(event) if self.is_open_chat(log.chat_id) => { self.membership(&event, true); }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_create_merges_team_room_and_preserves_newer_cursor() {
        let mut state = SyncState::default();
        let meta = |kind, content: &str| Value::Document(Document::new()
            .push("type", Value::Int32(kind)).push("revision", Value::Int64(1))
            .push("authorId", Value::Int64(42)).push("content", Value::String(content.into()))
            .push("updatedAt", Value::Int64(100)));
        let room = Document::new().push("chatId", Value::Int64(7))
            .push("type", Value::String("MultiChat".into())).push("lastLogId", Value::Int64(21))
            .push("members", Value::Array(vec![]))
            .push("activeMemberIds", Value::Array(vec![Value::Int64(42), Value::Int32(17)]))
            .push("watermarks", Value::Array(vec![Value::Int64(21), Value::Int64(0)]))
            .push("metas", Value::Array(vec![meta(3, "loco team"),
                meta(15, r#"{"warehouse":true,"hostId":42,"revision":1}"#)]));
        let body = |id| Document::new().push("chatId", Value::Int64(id))
            .push("hostId", Value::Int64(42)).push("chatRoom", Value::Document(room.clone()));
        assert!(state.sync_create(&body(8)).is_err());
        assert!(state.rooms.is_empty());
        state.sync_create(&body(7)).unwrap();
        assert_eq!(state.chat_kind(7), Some(ChatKind::Multi));
        assert_eq!(state.rooms[&7].name.as_deref(), Some("loco team"));
        assert!(state.rooms[&7].team);
        assert_eq!(state.last_log(7), 21);
        state.advance(7, 22);
        state.sync_create(&body(7)).unwrap();
        assert_eq!(state.last_log(7), 22);
        state.room_info(7, &Document::new().push("t", Value::String("MultiChat".into()))).unwrap();
        assert!(state.member(7, 42).unwrap().active && state.member(7, 17).unwrap().active);
    }

    #[test]
    fn open_receipts_never_truncate_a_link_or_fall_back_to_direct() {
        let mut state = SyncState::default();
        let room = Document::new().push("t", Value::String("OM".into()))
            .push("a", Value::Array(vec![Value::Int64(99)]));
        state.room_info(7, &room).unwrap();
        assert!(state.member(7, 99).unwrap().active);
        assert!(state.receipt(7, 10).is_err());
        let large = i64::from(i32::MAX) + 1;
        state.room_info(7, &room.push("li", Value::Int64(large))).unwrap();
        assert_eq!(state.link_id(7), Some(large));
        assert!(state.receipt(7, 10).is_err());
        assert_eq!(state.receipt(8, 10).unwrap(), winqt::notiread(8, 10));
    }

    #[test]
    fn author_updates_are_room_local_and_keep_roles() {
        let mut state = SyncState::default();
        let room = Document::new().push("t", Value::String("OM".into()));
        for chat in [7, 8] {
            state.room_info(chat, &room).unwrap();
            state.author(chat, 42, 100, Some("initial"));
        }
        state.rooms.get_mut(&7).unwrap().user(42).profile.mt = Some(4);
        state.author(7, 42, 102, Some("renamed"));
        state.author(7, 42, 101, Some("old"));
        assert_eq!(state.nickname(7, 42), Some("renamed"));
        assert_eq!(state.member(7, 42).unwrap().profile.mt, Some(4));
        assert_eq!(state.nickname(8, 42), Some("initial"));
    }
}
