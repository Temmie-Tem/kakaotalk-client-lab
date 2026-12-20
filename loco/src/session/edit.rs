//! Apply confirmed changes before issuing any follow-up request.

use super::{Control, Session};
use crate::bson::{Document, Value};
use crate::transport::TimedStream;
use crate::winqt::{self, DeleteMsgReply, Feed, GetMsgsReply, ModifyMsgReply};
use crate::{Error, Packet, Result};

impl<S: TimedStream> Session<S> {
    /// Edit a cached message once, then refresh it. The confirmed edit remains
    /// in the cache if the subsequent GETMSGS fails.
    pub fn edit(&mut self, chat: i64, log: i64, text: &str) -> Result<ModifyMsgReply> {
        self.edit_request(chat, log, text, None).map(|(_, reply)| reply)
    }

    /// Delete an owned, cached message for everyone. The server enforces its deadline.
    pub fn delete(&mut self, chat: i64, log: i64) -> Result<DeleteMsgReply> {
        self.delete_request(chat, log).map(|(_, reply)| reply)
    }

    pub(super) fn change_request(&mut self, method: &str, body: Document) -> Result<Packet> {
        let chat = winqt::optional_int(&body, "chatId")?.ok_or(Error::Malformed("chatId"))?;
        let log = winqt::optional_int(&body, "logId")?.ok_or(Error::Malformed("logId"))?;
        if method == "DELETEMSG" {
            if body != winqt::deletemsg(chat, log) {
                return Err(Error::Malformed("DELETEMSG body"));
            }
            return self.delete_request(chat, log).map(|(packet, _)| packet);
        }
        let Some(Value::String(text)) = body.get("msg") else {
            return Err(Error::Malformed("msg"));
        };
        self.edit_request(chat, log, text, Some(&body)).map(|(packet, _)| packet)
    }

    fn edit_request(
        &mut self,
        chat: i64,
        log: i64,
        text: &str,
        raw: Option<&Document>,
    ) -> Result<(Packet, ModifyMsgReply)> {
        self.active()?;
        let source = self.state.recent_logs.editable(self.user_id, chat, log, text)?;
        let body = winqt::modifymsg(chat, log, text, source.kind);
        if raw.is_some_and(|request| request != &body) {
            return Err(Error::Malformed("MODIFYMSG body"));
        }
        let id = self.send("MODIFYMSG", &body)?;
        let packet = self.wait_for(vec![(id, "MODIFYMSG")])?;
        let reply = ModifyMsgReply::parse(&Document::decode(&packet.body)?)?;
        if reply.chat_id != chat || reply.feed.log_id != log || reply.feed.feed_type != 25 {
            return Err(Error::Malformed("MODIFYMSG identity"));
        }
        self.record_edit(&reply);
        let packet_get = self.send_request("GETMSGS", winqt::getmsgs(chat, &[log]))?;
        self.merge_getmsgs(chat, log, &packet_get)?;
        Ok((packet, reply))
    }

    fn delete_request(&mut self, chat: i64, log: i64) -> Result<(Packet, DeleteMsgReply)> {
        self.active()?;
        self.state.recent_logs.own_message(self.user_id, chat, log)?;
        let id = self.send("DELETEMSG", &winqt::deletemsg(chat, log))?;
        let result = self.wait_for(vec![(id, "DELETEMSG")]);
        // [문서] Already deleted. Scrub the target without inventing a feed ID.
        if matches!(result, Err(Error::Status(-211))) {
            self.state.recent_logs.mark_deleted(chat, log);
        }
        let packet = result?;
        let reply = DeleteMsgReply::parse(&Document::decode(&packet.body)?)?;
        if reply.chat_id != chat || reply.feed.log_id != log || reply.feed.feed_type != 14 {
            return Err(Error::Malformed("DELETEMSG identity"));
        }
        self.state.advance(chat, reply.log_id);
        self.state.recent_logs.remember(reply.chat_log.clone());
        Ok((packet, reply))
    }

    pub(super) fn record_edit(&mut self, edit: &ModifyMsgReply) {
        self.state.advance(edit.chat_id, edit.log_id);
        self.state.recent_logs.remember(edit.chat_log.clone());
        if edit.feed.feed_type == 25 {
            self.state.recent_logs.apply_edit(edit.modified_chat_log.clone());
        }
    }

    pub(super) fn edit_refresh(&self, chat: i64, feed: &Feed) -> Option<Control> {
        let log = feed.log_id;
        let cached = self.state.recent_logs.get(chat, log);
        let wanted = feed.feed_type == 25 && (self.opened.contains_key(&chat) || cached.is_some())
            && !cached.is_some_and(|row| row.is_deleted());
        wanted.then_some(Control::Get { chat, log })
    }

    pub(super) fn refresh_edit(&mut self, chat: i64, feed: &Feed) -> Result<()> {
        if let Some(control) = self.edit_refresh(chat, feed) {
            self.control(control)?;
        }
        Ok(())
    }

    pub(super) fn merge_getmsgs(&mut self, chat: i64, log: i64, packet: &Packet) -> Result<()> {
        let reply = GetMsgsReply::parse(&Document::decode(&packet.body)?)?;
        if reply.chat_logs.iter().any(|row| row.chat_id != chat || row.log_id != log || row.kind == 0) {
            return Err(Error::Malformed("GETMSGS identity"));
        }
        for row in reply.chat_logs {
            self.state.recent_logs.apply_edit(row);
        }
        Ok(())
    }
}
