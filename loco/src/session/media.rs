//! Serial LOCO → HTTP → LOCO media sends.
use super::{ClientProfile, Session, TimedStream, WriteReply};
use crate::bson::{Document, Value};
use crate::http::{Request, Response};
use crate::winqt::{self, media, upload::Local, UploadedPhoto};
use crate::{Error, Result};
use std::path::Path;
use std::time::Instant;

pub(super) struct Client {
    pub profile: ClientProfile,
    pub duuid: String,
    pub access: String,
    pub send: super::HttpTransport,
}

impl Client {
    pub(super) fn renew(&mut self, renewal: &mut Option<super::Renewal>, trace: Option<&crate::Trace>) -> Result<bool> {
        let renewal = renewal.as_mut().ok_or(Error::Malformed("missing refresh_token"))?;
        let (access, rotated) = renewal.renew(trace)?;
        self.access = access;
        Ok(rotated)
    }
}

impl<S: TimedStream> Session<S> {
    /// Share the session's Pilsner or Talkboard connection, e.g. with
    /// `session.send_http(&reaction.as_http()?)`. Headers come from the caller.
    pub fn send_http(&mut self, request: &Request<'_>) -> Result<Response> {
        self.active()?;
        if !crate::http::requires_h2(request.host) { return Err(Error::H2Required); }
        (self.media.as_mut().unwrap().send)(request)
    }

    /// One photo is type 2. A longer slice is one type-27 message, in slice order.
    pub fn send_photos(&mut self, chat_id: i64, paths: &[impl AsRef<Path>]) -> Result<WriteReply> {
        self.send_media(chat_id, paths, true)
    }

    pub fn send_file(&mut self, chat_id: i64, path: impl AsRef<Path>) -> Result<WriteReply> {
        self.send_media(chat_id, &[path], false)
    }

    fn send_media(&mut self, chat: i64, paths: &[impl AsRef<Path>], photo: bool) -> Result<WriteReply> {
        self.active()?;
        if paths.is_empty() || chat <= 0 { return Err(Error::Malformed("media target")); }
        if self.state.is_read_only(chat) { return Err(Error::Kicked); }
        self.writes.check(Instant::now())?;
        let items = paths.iter().map(|p| Local::inspect(p.as_ref(), photo)).collect::<Result<Vec<_>>>()?;
        let info = items.iter().map(Local::info).collect::<Vec<_>>();
        let (method, ship) = match info.as_slice() {
            [one] if photo => ("SHIP", winqt::ship_photo(chat, one)),
            [one] => ("SHIP", winqt::ship(chat, one)),
            many => ("MSHIP", winqt::mship(chat, many)),
        };
        self.begin_media(chat, self.delays.emoticon)?;
        let packet = self.send_request(method, ship)?;
        match Document::decode(&packet.body)?.get("rd") {
            Some(Value::Bool(true)) => (),
            Some(Value::Bool(false)) => return Err(Error::UploadNotObserved("rd=false")),
            _ => return Err(Error::Malformed("SHIP rd")),
        }
        if self.state.is_read_only(chat) { return Err(Error::Kicked); }

        let client = self.media.as_mut().unwrap();
        let auth = format!("{}-{}", client.access, client.duuid);
        let mut rows = Vec::new();
        let counter = self.state.msg_id_counter.unwrap_or_default();
        for item in items {
            let p = item.upload(chat, &client.profile, &auth, &mut client.send)?;
            let Some((width, height)) = item.dimensions else {
                let body = media::file_body(chat, item.name, &p.upload_key, &p.resource, &p.resource_type, counter);
                return self.commit_media(chat, body, counter.peek());
            };
            let photo = UploadedPhoto { width, height, hfac: &p.upload_key, resource: &p.resource };
            rows.push(photo.row(&p.resource_type));
        }
        self.commit_media(chat, media::photo_rows(chat, rows, counter), counter.peek())
    }

    fn commit_media(&mut self, chat: i64, body: Document, id: i32) -> Result<WriteReply> {
        self.record_write()?;
        let (_, reply) = self.finish_write("WRITEMEDIA", body, chat, id.into())?;
        self.mark_read(chat, reply.log_id)?;
        Ok(reply)
    }
}
