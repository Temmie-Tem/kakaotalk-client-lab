//! HTTP request descriptions only. The vector names accept and authorization
//! without supplying either value, so both are caller inputs. Do not log them.

use crate::profile::WIN_QT;
use serde_json::json;

pub struct ReactionRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: [(&'static str, String); 4],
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
        headers: [
            ("accept", accept.into()),
            ("authorization", authorization.into()),
            ("talk-agent", format!("{}/{}", WIN_QT.os, WIN_QT.app_ver)),
            ("talk-language", WIN_QT.lang.into()),
        ],
        body: b"",
    }
}
