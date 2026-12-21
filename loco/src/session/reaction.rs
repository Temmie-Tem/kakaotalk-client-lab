//! Pilsner acknowledges the change over HTTP. LOCO carries the optional snapshot.
use super::{Session, TimedStream};
use crate::winqt::{self, Push};
use crate::{Error, Result};
use std::io::ErrorKind;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

impl<S: TimedStream> Session<S> {
    /// Add one mini-emoticon. Success returns the next matching reaction snapshot
    /// if received within three seconds, or `None` if only HTTP confirmed it.
    pub fn add_reaction(&mut self, chat_id: i64, log_id: i64, item: &str) -> Result<Option<Push>> {
        self.send_reaction(chat_id, log_id, item, true)
    }

    /// Remove one mini-emoticon, with the same optional snapshot as [Self::add_reaction].
    pub fn remove_reaction(&mut self, chat_id: i64, log_id: i64, item: &str) -> Result<Option<Push>> {
        self.send_reaction(chat_id, log_id, item, false)
    }

    fn send_reaction(&mut self, chat: i64, log: i64, item: &str, add: bool) -> Result<Option<Push>> {
        self.active()?;
        winqt::validate_reaction_item(item)?;
        if chat <= 0 || log <= 0 { return Err(Error::Malformed("reaction target")); }
        // LOGINLIST can supply a cursor even when there is no room metadata.
        if !self.opened.contains_key(&chat) && !self.state.rooms.contains_key(&chat)
            && !self.state.last_log_id.contains_key(&chat)
        {
            return Err(Error::Malformed("unknown chat"));
        }
        self.writes.check(Instant::now())?;
        self.enter_room(chat)?;
        // KICKED can also arrive while waiting for the opening NOTIREAD.
        if self.state.is_read_only(chat) { return Err(Error::Kicked); }

        let media = self.media.as_ref().unwrap();
        let auth = format!("{}-{}", media.access, media.duuid);
        let request = if add {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)
                .map_err(|_| Error::Malformed("reaction timestamp"))?;
            winqt::reaction_add(chat, log, item, now.as_secs(), "*/*", &auth)
        } else {
            winqt::reaction_remove(chat, log, item, "*/*", &auth)
        };
        let http = request.as_http()?;
        self.record_write()?;
        let response = self.send_http(&http)?;
        if response.status != 200 { return Err(Error::HttpStatus(response.status)); }
        let body: serde_json::Value = serde_json::from_slice(&response.body)
            .map_err(|_| Error::Malformed("reaction response"))?;
        let status = body["status"].as_i64().and_then(|n| i32::try_from(n).ok())
            .ok_or(Error::MissingStatus)?;
        if status != 0 { return Err(Error::Status(status)); }

        self.wait_reaction(chat, log)
    }

    fn wait_reaction(&mut self, chat: i64, log: i64) -> Result<Option<Push>> {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let packet = match self.receive(deadline) {
                Ok(Some(packet)) => packet,
                Ok(None) => continue,
                // The POST already succeeded. A closed LOCO stream prevents
                // further actions, but does not undo that acknowledgement.
                Err(Error::Io(ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted)) => {
                    self.ended = Some("LOCO disconnect");
                    return Ok(None);
                }
                Err(e) => return Err(e),
            };
            // Apply normal state updates, taking only a newly queued matching
            // snapshot. Older snapshots and unrelated pushes stay in order.
            let before = self.queued.len();
            self.push(&packet)?;
            if self.queued.len() > before && matches!(self.queued.back(),
                Some(Push::Reactions { chat_id, log_id, .. }) if *chat_id == chat && *log_id == log)
            {
                return Ok(self.queued.pop_back());
            }
        }
        Ok(None)
    }
}
