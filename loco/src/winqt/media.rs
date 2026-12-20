//! Pure LOCO builders. Resource and hfac values come from an already completed upload.

use super::write_body;
use crate::bson::{Document, Value};
use crate::session::MsgIdCounter;

pub struct MediaInfo<'a> {
    pub sha1: &'a str,
    pub extension: &'a str,
    pub size: i32,
}

pub fn mship(chat_id: i64, photos: &[MediaInfo<'_>]) -> Document {
    let checksums = photos.iter().map(|p| Value::String(p.sha1.into())).collect();
    let extensions = photos.iter().map(|p| Value::String(p.extension.into())).collect();
    let sizes = photos.iter().map(|p| Value::Int32(p.size)).collect();
    Document::new()
        .push("c", Value::Int64(chat_id))
        .push("csl", Value::Array(checksums))
        .push("el", Value::Array(extensions))
        .push("sl", Value::Array(sizes))
        .push("t", Value::Int32(27))
}

pub fn ship(chat_id: i64, file: &MediaInfo<'_>) -> Document {
    Document::new()
        .push("c", Value::Int64(chat_id))
        .push("cs", Value::String(file.sha1.into()))
        .push("e", Value::String(file.extension.into()))
        .push("s", Value::Int32(file.size))
        .push("t", Value::Int32(18))
}

pub struct UploadedPhoto<'a> {
    pub height: i32,
    pub width: i32,
    pub hfac: &'a str,
    pub resource: &'a str,
}

fn uploaded(hfac: &str, resource: &str) -> Document {
    Document::new()
        .push("hfac", Value::String(hfac.into()))
        .push("resource", Value::String(resource.into()))
        .push("resourceType", Value::String("vk".into()))
}

/// Preview the counter. Session::send consumes the wire ID exactly once.
pub fn writemedia_photos(chat_id: i64, photos: &[UploadedPhoto<'_>], counter: MsgIdCounter) -> Document {
    let rows = photos.iter().map(|p| {
        Value::Document(uploaded(p.hfac, p.resource)
            .push("height", Value::Int32(p.height))
            .push("width", Value::Int32(p.width))
            .sorted())
    }).collect();
    write_body(chat_id, "", counter.peek(), 27, String::new())
        .push("photos", Value::Array(rows))
        .sorted()
}

/// As for photos, only sending advances the shared WRITE/WRITEMEDIA counter.
pub fn writemedia_file(
    chat_id: i64,
    name: &str,
    hfac: &str,
    resource: &str,
    counter: MsgIdCounter,
) -> Document {
    let file = uploaded(hfac, resource).push("name", Value::String(name.into())).sorted();
    write_body(chat_id, "", counter.peek(), 18, String::new())
        .push("file", Value::Document(file))
        .sorted()
}
