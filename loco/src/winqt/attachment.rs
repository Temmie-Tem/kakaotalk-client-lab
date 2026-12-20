//! Receive-only views. Keep wire URLs for callers, never include their queries in previews.

use super::{forward, Card, ChatLog, Emoticon, EmoticonKind};
use serde_json::Value;
use std::collections::BTreeMap;

fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}

#[derive(Clone, PartialEq, Eq)]
pub enum Attachment {
    Text {
        message: String,
        urls: Option<Vec<String>>,
        emojis: Option<MiniEmojis>,
        mentions: Vec<Mention>,
        shared: bool,
    },
    Emoticon { icon: Emoticon, message: String },
    Photo(Photo),
    MultiPhoto(MultiPhoto),
    Video {
        normal: Rendition,
        high: Option<Rendition>,
        expire: Option<u64>,
        rsc: Option<String>,
        hfac: Option<String>,
        rt: Option<String>,
    },
    Voice { duration_ms: Option<u64>, resource: Resource },
    File { name: Option<String>, size: Option<u64>, checksum: Option<String>, resource: Resource },
    Contact { name: Option<String>, vcard: Resource },
    Profile(Profile),
    Layout(Layout),
    Card(Card),
    VoiceRoom { event: VoiceRoomEvent, call_id: String, duration: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub enum VoiceRoomEvent {
    #[serde(rename = "vr_invite")]
    Invite,
    #[serde(rename = "vr_bye")]
    Bye,
}

/// Positions count occurrences starting at one. Length excludes the @ and space.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Mention {
    pub at: Vec<usize>,
    pub len: usize,
    pub user_id: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MiniEmojis {
    pub total_len: Option<u64>,
    pub total_item: Option<u64>,
    pub items: Option<Vec<MiniEmoji>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MiniEmoji {
    /// One-based occurrence numbers, not string offsets.
    pub at: Option<Vec<u64>>,
    pub id: Option<String>,
    pub len: Option<u64>,
}

impl MiniEmojis {
    fn parse(v: &Value) -> Option<Self> {
        v.as_object()?;
        Some(Self {
            total_len: v["total_len"].as_u64(),
            total_item: v["total_item"].as_u64(),
            items: v["items"].as_array().map(|items| {
                items.iter().filter(|item| item.is_object()).map(|item| MiniEmoji {
                    at: item["at"].as_array().map(|at| {
                        at.iter().filter_map(Value::as_u64).filter(|&n| n > 0).collect()
                    }),
                    id: string(&item["id"]),
                    len: item["len"].as_u64(),
                }).collect()
            }),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Profile {
    pub user_id: Option<i64>,
    pub nickname: Option<String>,
    pub status_message: Option<String>,
    pub profile_image_url: Option<String>,
    pub full_profile_image_url: Option<String>,
    // accessPermit is deliberately excluded from the display model.
}

#[derive(Clone, PartialEq, Eq)]
pub struct Resource {
    pub key: Option<String>,
    pub url: Option<String>,
    pub size: Option<u64>,
    pub expire: Option<u64>,
    pub rsc: Option<String>,
    pub hfac: Option<String>,
    pub rt: Option<String>,
}

impl Resource {
    fn parse(v: &Value) -> Self {
        Self {
            key: string(&v["k"]),
            url: string(&v["url"]),
            size: v["s"].as_u64(),
            expire: v["expire"].as_u64(),
            rsc: string(&v["rsc"]),
            hfac: string(&v["hfac"]),
            rt: string(&v["rt"]),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Rendition {
    pub key: Option<String>,
    pub url: Option<String>,
    pub size: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub duration_secs: Option<u64>,
    pub checksum: Option<String>,
}

impl Rendition {
    fn parse(v: &Value, [key, url, size, w, h, d, cs]: [&str; 7]) -> Self {
        Self {
            key: string(&v[key]),
            url: string(&v[url]),
            size: v[size].as_u64(),
            width: v[w].as_u64(),
            height: v[h].as_u64(),
            duration_secs: v[d].as_u64(),
            checksum: string(&v[cs]),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Photo {
    pub resource: Resource,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub mime: Option<String>,
    pub checksum: Option<String>,
    pub caption: Option<String>,
    pub thumbnail_url: Option<String>,
    pub thumbnail_width: Option<u64>,
    pub thumbnail_height: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct MultiPhoto {
    pub photos: Vec<Photo>,
    /// Only present arrays participate. PC WRITEMEDIA replies omit cmtl.
    pub truncated: bool,
    pub expire: Option<u64>,
    pub ct_meta: Option<String>,
}

impl MultiPhoto {
    fn parse(v: &Value) -> Self {
        let columns = ["kl", "hl", "wl", "mtl", "sl", "cmtl", "imageUrls", "thumbnailUrls",
            "thumbnailHeights", "thumbnailWidths", "rscl", "hfacl", "rtl"];
        let lengths = columns.iter().filter_map(|&key| v[key].as_array().map(Vec::len));
        let count = lengths.clone().min().unwrap_or(0);
        let expire = v["expire"].as_u64();
        let photos = (0..count).map(|i| Photo {
            resource: Resource {
                key: string(&v["kl"][i]),
                url: string(&v["imageUrls"][i]),
                size: v["sl"][i].as_u64(),
                expire,
                rsc: string(&v["rscl"][i]),
                hfac: string(&v["hfacl"][i]),
                rt: string(&v["rtl"][i]),
            },
            width: v["wl"][i].as_u64(),
            height: v["hl"][i].as_u64(),
            mime: string(&v["mtl"][i]),
            checksum: None,
            caption: string(&v["cmtl"][i]),
            thumbnail_url: string(&v["thumbnailUrls"][i]),
            thumbnail_width: v["thumbnailWidths"][i].as_u64(),
            thumbnail_height: v["thumbnailHeights"][i].as_u64(),
        }).collect();
        Self { photos, truncated: lengths.max().unwrap_or(0) != count, expire, ct_meta: string(&v["ctMeta"]) }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Layout {
    pub template: Option<String>,
    pub title: Option<String>,
    pub links: BTreeMap<String, String>,
    pub poll: Option<Poll>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Poll {
    pub setting: Option<String>,
    pub options: Vec<(u32, String)>,
}

impl Poll {
    fn parse(c: &Value) -> Self {
        let mut slots = BTreeMap::new();
        for (key, item) in c.as_object().into_iter().flatten() {
            let Some(suffix) = key.strip_prefix("option_txt_") else { continue };
            let Ok(slot) = suffix.parse::<u32>() else { continue };
            let Some(text) = item["txt"].as_str().filter(|s| !s.trim().is_empty()) else { continue };
            let rank = c[format!("option_rank_{suffix}")]["txt"].as_str()
                .and_then(|s| s.parse().ok()).unwrap_or(slot);
            slots.insert(slot, (rank, text.to_owned()));
        }
        Self { setting: string(&c["setting_01"]["txt"]), options: slots.into_values().collect() }
    }

    fn summary(&self, heading: Option<&str>) -> String {
        use std::fmt::Write;
        let mut out = label("투표", heading);
        if let Some(setting) = self.setting.as_deref().filter(|s| !s.trim().is_empty()) {
            write!(out, " ({})", display_text(setting)).unwrap();
        }
        for (rank, text) in &self.options {
            write!(out, " {rank}.{}", display_text(text)).unwrap();
        }
        out
    }
}

impl Layout {
    fn parse(v: &Value) -> Self {
        let c = &v["C"];
        let mut title = string(&c["TXT-t1"]["txt"]).filter(|s| !s.trim().is_empty());
        let mut links = BTreeMap::new();
        // Follow the layout for components with IDs, then include unlisted components.
        let mut pending: Vec<_> = v["L"]["children"].as_array().into_iter().flatten().rev().collect();
        let mut seen = std::collections::BTreeSet::new();
        let ordered = std::iter::from_fn(|| {
            let node = pending.pop()?;
            if let Some(children) = node["children"].as_array() {
                pending.extend(children.iter().rev());
            }
            Some(node)
        }).filter_map(|node| node["id"].as_str());
        let remaining = c.as_object().into_iter().flat_map(|map| map.keys().map(String::as_str));
        for id in ordered.chain(remaining).filter(|&id| seen.insert(id)) {
            let component = &c[id];
            title = title.or_else(|| string(&component["txt"]).filter(|s| !s.trim().is_empty()));
            let buttons = component["buttons"].as_array().into_iter().flatten();
            for item in std::iter::once(component).chain(buttons) {
                for key in ["SCHA", "SCHI", "WEBMO", "WEBPC", "SCHW", "SCHM"] {
                    if let Some(url) = item["link"][key].as_str().filter(|s| !s.is_empty()) {
                        links.entry(key.into()).or_insert_with(|| url.into());
                    }
                }
            }
        }
        let template = string(&v["TID"]);
        let poll = (v["P"]["SID"] == "talk_vote"
            && template.as_deref().is_some_and(|s| s.starts_with("voteactive_")))
            .then(|| Poll::parse(c));
        if poll.is_some() {
            title = string(&c["hd"]["txt"]);
        } else if template.as_deref() == Some("votealert_txt_01") {
            title = string(&v["P"]["ME"]).or_else(|| string(&c["desc"]["txt"]));
        }
        Self { template, title, links, poll }
    }
}

/// Display a URL without user info, query parameters or fragments.
pub fn display_url(url: &str) -> &str {
    let path = url.trim().split(['?', '#']).next().unwrap_or_default();
    let rest = path.split_once("://").map_or(path, |(_, rest)| rest);
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let host = rest.split('/').next().unwrap_or_default();
    match host.rfind('@') {
        Some(i) => &rest[i + 1..],
        None => rest,
    }
}

/// Flatten display text and limit embedded URLs to host and path.
pub fn display_text(text: &str) -> String {
    text.split_whitespace().map(|word| {
        if word.contains("://") || word.starts_with("//")
            || word.split_once('?').is_some_and(|(prefix, _)| prefix.contains(['.', '/']))
        {
            display_url(word)
        } else {
            word
        }
    }).collect::<Vec<_>>().join(" ")
}

fn label(tag: &str, value: Option<&str>) -> String {
    let text = display_text(value.unwrap_or_default());
    if text.is_empty() { format!("[{tag}]") } else { format!("[{tag}] {text}") }
}

impl Attachment {
    /// Unsupported logs and malformed stickers have no view. Other invalid JSON acts like an empty object.
    pub fn parse(kind: i32, attachment: &str, message: &str) -> Option<Self> {
        if let Some(kind) = EmoticonKind::from_type(kind) {
            let mut icon = Emoticon::parse(attachment).ok()?;
            icon.kind = Some(kind);
            return Some(Self::Emoticon { icon, message: message.into() });
        }
        let v: Value = serde_json::from_str(attachment).unwrap_or_default();
        Some(match kind {
            1 => Self::Text {
                message: message.into(),
                urls: v["urls"].as_array().map(|a| a.iter().filter_map(string).collect()),
                emojis: MiniEmojis::parse(&v["emojis"]),
                mentions: v["mentions"].as_array().into_iter().flatten()
                    .filter_map(|m| <Mention as serde::Deserialize>::deserialize(m).ok())
                    .filter(|m| m.user_id > 0 && m.len > 0 && !m.at.is_empty() && !m.at.contains(&0))
                    .collect(),
                shared: forward::is_forwarded(attachment),
            },
            2 => Self::Photo(Photo {
                resource: Resource::parse(&v),
                width: v["w"].as_u64(),
                height: v["h"].as_u64(),
                mime: string(&v["mt"]),
                checksum: string(&v["cs"]),
                caption: string(&v["cmt"]),
                thumbnail_url: string(&v["thumbnailUrl"]),
                thumbnail_width: v["thumbnailWidth"].as_u64(),
                thumbnail_height: v["thumbnailHeight"].as_u64(),
            }),
            3 => {
                let high = ["tkh", "urlh", "sh", "wh", "hh", "dh", "csh"];
                Self::Video {
                    normal: Rendition::parse(&v, ["tk", "url", "s", "w", "h", "d", "cs"]),
                    high: high.iter().any(|&k| !v[k].is_null()).then(|| Rendition::parse(&v, high)),
                    expire: v["expire"].as_u64(),
                    rsc: string(&v["rsc"]),
                    hfac: string(&v["hfac"]),
                    rt: string(&v["rt"]),
                }
            }
            4 => Self::Contact { name: string(&v["name"]), vcard: Resource::parse(&v) },
            5 => Self::Voice { duration_ms: v["d"].as_u64(), resource: Resource::parse(&v) },
            17 => Self::Profile(Profile {
                user_id: v["userId"].as_i64(),
                nickname: string(&v["nickName"]),
                status_message: string(&v["statusMessage"]),
                profile_image_url: string(&v["profileImageUrl"]),
                full_profile_image_url: string(&v["fullProfileImageUrl"]),
            }),
            18 => Self::File {
                name: string(&v["name"]),
                size: v["size"].as_u64(),
                checksum: string(&v["cs"]),
                resource: Resource::parse(&v),
            },
            27 => Self::MultiPhoto(MultiPhoto::parse(&v)),
            52 => {
                let parse = |v: &Value| Some(Self::VoiceRoom {
                    event: serde::Deserialize::deserialize(&v["type"]).ok()?,
                    call_id: string(&v["callId"])?,
                    duration: v["duration"].as_u64()?,
                });
                parse(&v).or_else(|| parse(&serde_json::from_str(message).ok()?))?
            }
            71 => Self::Card(Card::from_value(&v, message)),
            100 => Self::Layout(Layout::parse(&v)),
            _ => return None,
        })
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Text { message, urls, emojis, .. } => {
                if let Some(url) = urls.as_ref().and_then(|urls| urls.first()) {
                    label("링크", Some(display_url(url)))
                } else if emojis.is_some() {
                    label("미니 이모티콘", Some(message))
                } else {
                    display_text(message)
                }
            }
            Self::Emoticon { icon, message } => {
                let mut tag = format!("이모티콘 {}", display_text(&icon.path));
                if let (Some(w), Some(h)) = (icon.width, icon.height) {
                    tag.push_str(&format!(" {w}×{h}"));
                }
                label(&tag, Some(message))
            }
            Self::Photo(_) => "[사진]".into(),
            Self::MultiPhoto(group) => {
                let warning = if group.truncated { " (배열 길이 불일치)" } else { "" };
                format!("[사진 {}장]{warning}", group.photos.len())
            }
            Self::Video { normal, high, .. } => normal.duration_secs
                .or_else(|| high.as_ref()?.duration_secs)
                .map_or_else(|| "[동영상]".into(), |d| format!("[동영상 {}:{:02}]", d / 60, d % 60)),
            Self::Voice { duration_ms, .. } => duration_ms
                .map_or_else(|| "[음성]".into(), |ms| format!("[음성 {}s]", ms.div_ceil(1000))),
            Self::File { name, size, resource, .. } => {
                let name = label("파일", name.as_deref());
                match size.or(resource.size) {
                    Some(n) => format!("{name} ({n} B)"),
                    None => name,
                }
            }
            Self::Contact { name, .. } => label("연락처", name.as_deref()),
            Self::Profile(p) => label("프로필", p.nickname.as_deref()),
            Self::Layout(l) => {
                if let Some(poll) = &l.poll {
                    return poll.summary(l.title.as_deref());
                }
                let tag = match l.template.as_deref() {
                    Some("kakaomap2") => "지도",
                    Some("votealert_txt_01") => "투표 알림",
                    _ => "템플릿",
                };
                label(tag, l.title.as_deref())
            }
            Self::VoiceRoom { event: VoiceRoomEvent::Invite, .. } => "[보이스룸] 초대".into(),
            Self::VoiceRoom { event: VoiceRoomEvent::Bye, duration, .. } => format!("[보이스룸] 종료 ({duration}s)"),
            Self::Card(card) => card.summary(),
        }
    }
}

impl std::fmt::Debug for Attachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Attachment").field(&self.summary()).finish()
    }
}

impl ChatLog {
    pub fn mentions(&self, user_id: i64) -> bool {
        matches!(self.parsed_attachment(), Some(Attachment::Text { mentions, .. })
            if mentions.iter().any(|m| m.user_id == user_id))
    }

    pub fn parsed_attachment(&self) -> Option<Attachment> {
        Attachment::parse(self.kind, &self.attachment, &self.message)
    }
}
