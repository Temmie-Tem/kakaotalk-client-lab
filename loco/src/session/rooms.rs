//! Room metadata and open-chat identities are scoped to a chat, including on reload.

use std::collections::BTreeMap;

use super::SyncState;
use crate::bson::{Document, Value};
use crate::winqt::{self, optional_int, ChatLog, OpenLink, OpenMember, Push};
use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatKind {
    Direct,
    Multi,
    OpenMulti,
    Other(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RoomInfo {
    pub kind: Option<String>,
    pub link_id: Option<i64>,
    pub opt: Option<i32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<i64, CachedMember>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CachedMember {
    pub profile: OpenMember,
    pub active: bool,
    // Do not let a duplicate join or a history page roll back a newer nickname.
    pub last_log_id: i64,
    // A lookup can still be in flight when the same ID leaves and rejoins.
    #[serde(default)]
    pub last_join_id: i64,
}

impl RoomInfo {
    fn user(&mut self, user_id: i64) -> &mut CachedMember {
        self.members.entry(user_id).or_insert_with(|| CachedMember {
            profile: OpenMember { user_id, nickname: String::new(), mt: None, ptp: None },
            active: true,
            last_log_id: 0,
            last_join_id: 0,
        })
    }

    fn profile(&mut self, update: OpenMember) {
        let profile = &mut self.user(update.user_id).profile;
        if !update.nickname.is_empty() {
            profile.nickname = update.nickname;
        }
        profile.mt = update.mt.or(profile.mt);
        profile.ptp = update.ptp.or(profile.ptp);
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
    pub fn chat_kind(&self, chat: i64) -> Option<ChatKind> {
        Some(match self.rooms.get(&chat)?.kind.as_deref()? {
            "DirectChat" | "Direct" => ChatKind::Direct,
            "MultiChat" | "Multi" => ChatKind::Multi,
            "OM" => ChatKind::OpenMulti,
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

    pub(super) fn is_om(&self, chat: i64) -> bool {
        self.rooms.get(&chat).and_then(|r| r.kind.as_deref()) == Some("OM")
    }

    pub(super) fn wire_link(&self, chat: i64) -> Result<Option<i32>> {
        if !self.is_om(chat) { return Ok(None); }
        self.link_id(chat).filter(|&n| n > 0).and_then(|n| i32::try_from(n).ok())
            .map(Some).ok_or(Error::Malformed("OM li"))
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
        if !matches!(kind, Some(Value::String(_))) && link.is_none() && !self.rooms.contains_key(&chat) {
            return Ok(());
        }
        let room = self.rooms.entry(chat).or_default();
        if let Some(Value::String(t)) = kind {
            if room.kind.as_ref().is_some_and(|old| old != t) {
                *room = RoomInfo::default();
            }
            if t != "OM" { room.members.clear(); }
            room.kind = Some(t.clone());
        }
        room.link_id = link.or(room.link_id);
        if room.kind.as_deref() == Some("OM") {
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
        }
        Ok(())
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
                let room = self.rooms.entry(chat).or_default();
                room.link_id = Some(link.link_id);
                room.opt = link.host_opt.or(room.opt);
                room.profile(link.host);
            }
        }
        Ok(())
    }

    pub(super) fn member_reply(&mut self, chat: i64, reply: &Document, joined: Option<(i64, i64)>) -> Result<()> {
        if !self.is_om(chat) && !(joined.is_some() && self.chat_kind(chat).is_none()) {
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
                member.ptp = old.profile.ptp.or(member.ptp);
            }
            room.profile(member);
        }
        Ok(())
    }

    pub(super) fn author(&mut self, chat: i64, user: i64, log: i64, name: Option<&str>) {
        if user <= 0 || !self.is_om(chat) { return; }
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
            Push::MemberKicked(f) | Push::MemberLeft(f) => (f, false, true),
            Push::MemberTypeChanged(f) => (f, false, false),
            _ => return vec![],
        };
        let chat = feed.chat_log.chat_id;
        let log = feed.chat_log.log_id;
        // NEWMEM can precede room metadata. Keep its IDs local to this chat
        // without inferring a room type or link from a membership feed.
        if !matches!(self.chat_kind(chat), None | Some(ChatKind::OpenMulti)) { return vec![]; }
        let room = self.rooms.entry(chat).or_default();
        let mut lookups = Vec::new();
        for member in &feed.members {
            let cached = room.user(member.user_id);
            if cached.last_log_id >= log { continue; }
            if joining {
                cached.last_join_id = log;
                if !history { lookups.push(member.user_id); }
                // A host profile from ol can precede its own initial history row.
                if !history || cached.last_log_id != 0 {
                    cached.profile.mt = None;
                    cached.profile.ptp = None;
                }
            }
            if leaving { cached.profile.mt = None; }
            cached.active = !leaving;
            cached.last_log_id = log;
            room.profile(member.clone());
        }
        lookups
    }

    pub(super) fn history_member(&mut self, log: &ChatLog) {
        if log.kind == 0 && self.is_om(log.chat_id) {
            if let Some(event) = log.member_event() {
                self.membership(&event, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
