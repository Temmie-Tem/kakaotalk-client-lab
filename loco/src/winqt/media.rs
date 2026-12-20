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
    ship_one(chat_id, file, 18)
}

pub fn ship_photo(chat_id: i64, photo: &MediaInfo<'_>) -> Document {
    ship_one(chat_id, photo, 2)
}

fn ship_one(chat_id: i64, file: &MediaInfo<'_>, kind: i32) -> Document {
    Document::new()
        .push("c", Value::Int64(chat_id))
        .push("cs", Value::String(file.sha1.into()))
        .push("e", Value::String(file.extension.into()))
        .push("s", Value::Int32(file.size))
        .push("t", Value::Int32(kind))
}

pub struct UploadedPhoto<'a> {
    pub height: i32,
    pub width: i32,
    pub hfac: &'a str,
    pub resource: &'a str,
}

fn uploaded(hfac: &str, resource: &str, resource_type: &str) -> Document {
    Document::new()
        .push("hfac", Value::String(hfac.into()))
        .push("resource", Value::String(resource.into()))
        .push("resourceType", Value::String(resource_type.into()))
}

impl UploadedPhoto<'_> {
    pub(crate) fn row(&self, resource_type: &str) -> Document {
        uploaded(self.hfac, self.resource, resource_type)
            .push("height", Value::Int32(self.height))
            .push("width", Value::Int32(self.width))
            .sorted()
    }
}

pub(crate) fn photo_rows(chat_id: i64, mut rows: Vec<Document>, counter: MsgIdCounter) -> Document {
    let (kind, key, value) = if rows.len() == 1 {
        (2, "photo", Value::Document(rows.remove(0)))
    } else {
        (27, "photos", Value::Array(rows.into_iter().map(Value::Document).collect()))
    };
    write_body(chat_id, "", counter.peek(), kind, String::new()).push(key, value).sorted()
}

/// Shape from winqt_upload.json notes.single_photo. No full frame was retained.
pub fn writemedia_photo(chat_id: i64, photo: &UploadedPhoto<'_>, counter: MsgIdCounter) -> Document {
    photo_rows(chat_id, vec![photo.row("vk")], counter)
}

/// Preview the counter. Session::send consumes the wire ID exactly once.
pub fn writemedia_photos(chat_id: i64, photos: &[UploadedPhoto<'_>], counter: MsgIdCounter) -> Document {
    photo_rows(chat_id, photos.iter().map(|p| p.row("vk")).collect(), counter)
}

pub fn writemedia_file(
    chat_id: i64, name: &str, hfac: &str, resource: &str, counter: MsgIdCounter,
) -> Document {
    file_body(chat_id, name, hfac, resource, "vk", counter)
}

pub(crate) fn file_body(
    chat_id: i64, name: &str, hfac: &str, resource: &str, resource_type: &str, counter: MsgIdCounter,
) -> Document {
    let file = uploaded(hfac, resource, resource_type).push("name", Value::String(name.into())).sorted();
    write_body(chat_id, "", counter.peek(), 18, String::new())
        .push("file", Value::Document(file))
        .sorted()
}
