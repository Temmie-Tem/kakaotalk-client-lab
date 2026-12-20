//! One prepare and one Kage upload per item. Never log signed URLs or keys.
mod image;

use super::{pilsner_headers, reaction::PILSNER, MediaInfo};
use crate::http::{Request, Response};
use crate::profile::ClientProfile;
use crate::{Error, Result};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;

const KAGE: &str = "kage.talk.kakao.com";
const INVALID: Error = Error::Malformed("media upload");

pub(crate) struct Local<'a> {
    path: &'a Path,
    pub name: &'a str,
    pub dimensions: Option<(i32,i32)>,
    extension: String,
    size: i32,
    sha1: String,
}

impl<'a> Local<'a> {
    pub fn inspect(path: &'a Path, photo: bool) -> Result<Self> {
        let name = path.file_name().and_then(|n| n.to_str()).ok_or(INVALID)?;
        let extension = path.extension().and_then(|s| s.to_str()).ok_or(INVALID)?.to_ascii_lowercase();
        if extension.is_empty() || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Malformed("media extension"));
        }
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() { return Err(INVALID); }
        if meta.len() > i32::MAX as u64 { return Err(Error::BodyTooLarge); }
        let dimensions = if photo {
            let dims = image::dimensions(BufReader::new(&file), &extension)?;
            file.rewind()?;
            Some(dims)
        } else { None };
        // Hash without buffering a bundle or an unqualified large file.
        let mut hash = Sha1::new();
        let size = io::copy(&mut file.take(meta.len()+1), &mut hash)?;
        if size != meta.len() { return Err(INVALID); }
        Ok(Self { path, name, extension, dimensions, size: size as i32, sha1: format!("{:x}", hash.finalize()) })
    }

    pub fn info(&self) -> MediaInfo<'_> {
        MediaInfo { sha1: &self.sha1, extension: &self.extension, size: self.size }
    }

    pub fn upload(&self, chat: i64, profile: &ClientProfile, auth: &str,
        mut send: impl FnMut(&Request<'_>) -> Result<Response>) -> Result<Prepared> {
        let request = prepare(chat, &self.info(), self.dimensions.is_some(), profile, auth);
        let prepared = Prepared::parse(&success(send(&request)?)?, self.size as u64)?;
        let mut bytes = Vec::new();
        File::open(self.path)?.take(self.size as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() != self.size as usize || format!("{:x}", Sha1::digest(&bytes)) != self.sha1 {
            return Err(Error::Malformed("media changed since SHIP"));
        }
        let boundary = format!("------------------------{}", random(22)?);
        let filename = format!("{}.{}", random(12)?, self.extension);
        let request = multipart(&prepared, &bytes, &self.extension, &boundary, &filename)?;
        drop(bytes);
        confirm(&success(send(&request)?)?, &filename, self.size as usize)?;
        Ok(prepared)
    }
}

fn success(response: Response) -> Result<Vec<u8>> {
    if response.status != 200 { return Err(Error::HttpStatus(response.status)); }
    Ok(response.body)
}

fn prepare(chat: i64, item: &MediaInfo<'_>, photo: bool, profile: &ClientProfile, auth: &str) -> Request<'static> {
    let body = serde_json::json!({
        "chatId": chat,
        "extension": item.extension,
        "mediaType": if photo { "image" } else { "file" },
        "size": item.size,
    }).to_string().into_bytes();
    Request {
        method: "POST", host: PILSNER, path: "/messaging/files/v1/prepare",
        headers: pilsner_headers(profile, "*/*", auth, Some(("application/json", body.len()))),
        body,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Prepared {
    url: String,
    pub resource: String,
    pub upload_key: String,
    pub resource_type: String,
    chunk_size: u64,
    need_ready: bool,
}

impl Prepared {
    fn parse(bytes: &[u8], size: u64) -> Result<Self> {
        let p: Self = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if p.need_ready { return Err(Error::UploadNotObserved("needReady")); }
        if size > p.chunk_size { return Err(Error::UploadNotObserved("chunked")); }
        if p.resource.is_empty() || p.resource_type.is_empty() || p.upload_key.is_empty() {
            return Err(INVALID);
        }
        p.path()?;
        Ok(p)
    }

    fn path(&self) -> Result<&str> {
        // Preserve percent escapes, query ordering and finalize exactly as signed.
        self.url.strip_prefix("https://kage.talk.kakao.com")
            .filter(|p| p.starts_with('/') && !p.contains('#') && p.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or(INVALID)
    }
}

fn random(len: usize) -> Result<String> {
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let mut buf = [0; 32];
        OsRng.try_fill_bytes(&mut buf).map_err(|_| Error::Crypto("random filename"))?;
        for b in buf {
            if b < 248 {
                out.push(ALNUM[b as usize % 62] as char);
                if out.len() == len { break; }
            }
        }
    }
    Ok(out)
}

fn multipart<'a>(p: &'a Prepared, bytes: &[u8], ext: &str, boundary: &str, filename: &str) -> Result<Request<'a>> {
    let mime = match ext {
        "png" => "image/png",
        "jpeg" | "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    };
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"offset\"\r\n\r\n0\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file_1\"; filename=\"{filename}\"\r\n\
         Content-Type: {mime}\r\n\r\n"
    ).into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok(Request {
        method: "POST", host: KAGE, path: p.path()?,
        headers: vec![
            ("Host", KAGE.into()),
            ("Accept", "*/*".into()),
            ("Content-Length", body.len().to_string()),
            ("Content-Type", format!("multipart/form-data; boundary={boundary}")),
        ],
        body,
    })
}

fn confirm(body: &[u8], expected: &str, size: usize) -> Result<()> {
    #[derive(Deserialize)]
    struct Info { filename: String, length: usize, content_type: String }
    #[derive(Deserialize)]
    struct Upload { msg: String, info: [Info; 1] }
    let Upload { msg, info: [item] } = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if msg != "ok" || item.filename != expected || item.length != size || item.content_type.is_empty() {
        return Err(INVALID);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
