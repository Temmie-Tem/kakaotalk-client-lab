//! Bodyless rx/do uses the same ordered headers as a Pilsner GET.
use crate::http::{Request, Response};
use crate::profile::{ClientProfile, WIN_QT};
use crate::{Error, Result};
use serde_json::json;

pub(crate) const PILSNER: &str = "talk-pilsner.kakao.com";

/// Mini-emoticon IDs have two nonempty ASCII decimal components, e.g. 1200509_029.
pub fn validate_reaction_item(item: &str) -> Result<()> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match item.split_once('_') {
        Some((pack, index)) if digits(pack) && digits(index) => Ok(()),
        _ => Err(Error::Malformed("reaction item")),
    }
}

/// Supply the combined access_token-duuid value. Never log these headers.
pub fn pilsner_headers(
    profile: &ClientProfile,
    accept: &str,
    authorization: &str,
    body: Option<(&str, usize)>,
) -> Vec<(&'static str, String)> {
    let mut headers = vec![("accept", accept.into())];
    if let Some((mime, _)) = body {
        headers.push(("content-type", mime.into()));
    }
    headers.extend([
        ("authorization", authorization.into()),
        ("talk-agent", format!("{}/{}", profile.os, profile.app_ver)),
        ("talk-language", profile.lang.into()),
    ]);
    if let Some((_, size)) = body {
        headers.push(("content-length", size.to_string()));
    }
    headers
}

impl ReactionRequest {
    pub fn as_http(&self) -> Result<Request<'_>> {
        let path = self.url.strip_prefix("https://talk-pilsner.kakao.com")
            .filter(|p| p.starts_with('/')).ok_or(Error::Malformed("rx/do URL"))?;
        Ok(Request {
            method: self.method, host: PILSNER, path,
            headers: self.headers.clone(), body: self.body.to_vec(),
        })
    }

    /// Standalone exchange. For session reuse pass `as_http()?` to `Session::send_http`.
    pub fn send(&self) -> Result<Response> {
        self.as_http()?.send()
    }
}

pub struct ReactionRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: &'static [u8],
}

pub(super) fn encode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
    out
}

pub fn reaction_add(
    chat_id: i64,
    log_id: i64,
    item: &str,
    unix_seconds: u64,
    accept: &str,
    authorization: &str,
) -> ReactionRequest {
    request(chat_id, log_id, item, Some(unix_seconds), accept, authorization)
}

pub fn reaction_remove(
    chat_id: i64,
    log_id: i64,
    item: &str,
    accept: &str,
    authorization: &str,
) -> ReactionRequest {
    request(chat_id, log_id, item, None, accept, authorization)
}

fn request(
    chat_id: i64,
    log_id: i64,
    item: &str,
    add_at: Option<u64>,
    accept: &str,
    authorization: &str,
) -> ReactionRequest {
    let (op, revision, tag) = match add_at {
        Some(now) => ("add", now, json!({"chatId": chat_id, "objectCode": item})),
        None => ("remove", 0, json!({"chatId": chat_id})),
    };
    let base = "https://talk-pilsner.kakao.com/emoticon/chat/rx/do";
    let item = encode(item);
    let tag = encode(&tag.to_string());
    ReactionRequest {
        method: "POST",
        url: format!("{base}?chatId={chat_id}&logId={log_id}&revision={revision}&{op}=2%3a{item}&tag={tag}"),
        headers: pilsner_headers(&WIN_QT, accept, authorization, None),
        body: b"",
    }
}
