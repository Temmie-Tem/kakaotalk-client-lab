//! Desktop WRITE metadata and the attachment objects seen in MSG.

use super::flat_json::{object, quote, Fields, JsonValue};
use super::{write_body, ChatLog};
use crate::bson::Document;
use crate::{Error, Result};

/// Observed PNG (12), WebP with optional text (20), and large animated WebP (25).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum EmoticonKind {
    Static = 12,
    Animated = 20,
    Large = 25,
}

impl EmoticonKind {
    pub(super) fn from_type(kind: i32) -> Option<Self> {
        match kind {
            12 => Some(Self::Static),
            20 => Some(Self::Animated),
            25 => Some(Self::Large),
            _ => None,
        }
    }
}

const DESKTOP_KIND: &str = "animated-sticker/digital-item";
const DESKTOP_SIZE: u32 = 360;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmoticonSpec {
    pub path: String,
    pub alt: String,
    pub name: String,
    pub kind: String,
    pub width: u32,
    pub height: u32,
    pub sound: String,
    pub welcome: bool,
}

impl EmoticonSpec {
    /// Observed Windows animated sticker defaults.
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            alt: "카카오 이모티콘".into(),
            name: "(이모티콘)".into(),
            kind: DESKTOP_KIND.into(),
            width: DESKTOP_SIZE,
            height: DESKTOP_SIZE,
            sound: String::new(),
            welcome: false,
        }
    }

    /// Only the 360 × 360 type-20 desktop WRITE has been observed.
    pub(crate) fn validate_send(&self) -> Result<()> {
        if self.path.trim().is_empty() {
            return Err(Error::Malformed("emoticon path"));
        }
        if self.kind != DESKTOP_KIND || self.width != DESKTOP_SIZE || self.height != DESKTOP_SIZE {
            return Err(Error::Malformed("unsupported desktop emoticon kind or size"));
        }
        Ok(())
    }

    fn extra(&self) -> String {
        // [추정] Keep the inner msg empty. Accompanying text uses BSON msg.
        format!(
            concat!(
                r#"{{"alt":{},"height":"{}","msg":"","name":{},"path":{},"#,
                r#""sound":{},"type":{},"welcome":{},"width":"{}"}}"#
            ),
            quote(&self.alt),
            self.height,
            quote(&self.name),
            quote(&self.path),
            quote(&self.sound),
            quote(&self.kind),
            self.welcome,
            self.width,
        )
    }
}

pub fn write_emoticon(
    chat_id: i64,
    spec: &EmoticonSpec,
    text: Option<&str>,
    msg_id: i32,
) -> Document {
    write_body(
        chat_id,
        text.unwrap_or_default(),
        msg_id,
        EmoticonKind::Animated as i32,
        spec.extra(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emoticon {
    /// Present when decoded from a chat log. The attachment alone lacks this number.
    pub kind: Option<EmoticonKind>,
    pub path: String,
    pub alt: Option<String>,
    pub name: Option<String>,
    pub item_path: Option<String>,
    pub mime: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub xcon_version: Option<i64>,
    pub kid: Option<Vec<i64>>,
}

impl Emoticon {
    /// Parse a sticker attachment, including its optional kid array. Each dimension accepts an unsigned decimal
    /// integer or digit string. Invalid or overflowing dimensions become None.
    pub fn parse(attachment: &str) -> Result<Self> {
        Self::from_fields(&object(attachment)?)
    }

    pub(super) fn from_fields(fields: &Fields<'_>) -> Result<Self> {
        let size = |key: &str| {
            let digits = match fields.get(key)? {
                JsonValue::Text(s) => s.as_str(),
                JsonValue::Number(n) => *n,
                _ => return None,
            };
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u32>().ok()
        };
        let path = fields.text("path")
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::Malformed("emoticon path"))?;
        Ok(Self {
            kind: None,
            path,
            alt: fields.text("alt"),
            name: fields.text("name"),
            item_path: fields.text("emoticonItemPath"),
            mime: fields.text("type"),
            width: size("width"),
            height: size("height"),
            xcon_version: fields.number("xconVersion"),
            kid: match fields.get("kid") {
                Some(JsonValue::Kids(ids)) => Some(ids.clone()),
                _ => None,
            },
        })
    }
}

impl ChatLog {
    /// Classify by the BSON type, independently of file extension and dimensions.
    pub fn emoticon(&self) -> Option<Emoticon> {
        let kind = EmoticonKind::from_type(self.kind)?;
        let mut icon = Emoticon::parse(&self.attachment).ok()?;
        icon.kind = Some(kind);
        Some(icon)
    }
}

/// Construct asset URLs without fetching them.
pub fn emoticon_urls(path: &str) -> Option<(String, String)> {
    let (pack, tail) = path.split_once(".emot_")?;
    let (index, ext) = tail.split_once('.')?;
    if pack.is_empty()
        || !pack.bytes().all(|b| b.is_ascii_digit())
        || index.len() != 3
        || !index.bytes().all(|b| b.is_ascii_digit())
        || ext.is_empty()
        || !ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    let base = "https://item.kakaocdn.net/dw/";
    Some((
        format!("{base}{path}"),
        format!("{base}{pack}.thum_{index}.png"),
    ))
}
