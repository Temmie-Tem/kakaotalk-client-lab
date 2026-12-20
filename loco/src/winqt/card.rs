//! Receive-only type-71 templates. Keep display fields, never the P.A signature.

use super::{display_text, display_url, ChatLog};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq)]
pub struct Card {
    pub kind: Option<String>,
    pub service: Option<String>,
    pub summary: String,
    pub header: Option<String>,
    pub item: Option<CardItem>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// P.FW describes the template's forwardability, not how this log arrived.
    pub forwardable: Option<bool>,
    pub thumbnails: Vec<CardThumbnail>,
    pub buttons: Vec<CardButton>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CardItem {
    pub title: Option<String>,
    pub description: Option<String>,
    pub image: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CardThumbnail {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub url: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CardButton {
    pub text: String,
    pub link: Option<String>,
    pub receiver_only: Option<bool>,
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn dimension(value: &Value) -> Option<u32> {
    value.as_u64()?.try_into().ok()
}

impl Card {
    pub fn summary(&self) -> String {
        let title = self.title.as_deref().filter(|s| !s.is_empty())
            .or(self.header.as_deref())
            .or_else(|| self.description.as_deref().filter(|s| {
                self.service.as_deref() == Some("chatbot") && !s.is_empty()
            }))
            .unwrap_or(&self.summary);
        if self.service.as_deref() == Some("talk_minigame") {
            let button = self.buttons.first().map_or(title, |b| &b.text);
            format!("[미니게임] {}", display_text(button))
        } else if self.service.as_deref() == Some("gift") {
            let item = self.item.as_ref().and_then(|i| i.title.as_deref()).unwrap_or(title);
            format!("[선물] {}", display_text(item))
        } else {
            format!("[card] {} (buttons: {})", display_text(title), self.buttons.len())
        }
    }

    /// Unknown or malformed templates still have the chat message as a preview.
    pub fn parse(attachment: &str, message: &str) -> Self {
        let root: Value = serde_json::from_str(attachment).unwrap_or_default();
        Self::from_value(&root, message)
    }

    pub(super) fn from_value(root: &Value, message: &str) -> Self {
        let (p, c) = (&root["P"], &root["C"]);
        let td = &c["TI"]["TD"];
        let thumbnails = items(&c["THL"]).filter_map(|item| {
            let th = &item["TH"];
            let width = dimension(&th["W"]);
            let height = dimension(&th["H"]);
            let url = text(&th["THU"]);
            (width.is_some() || height.is_some() || url.is_some())
                .then_some(CardThumbnail { width, height, url })
        }).collect();
        let buttons = items(&c["BUL"]).filter_map(|item| {
            let links = &item["L"];
            Some(CardButton {
                text: text(&item["BU"]["T"])?,
                receiver_only: item["BU"]["SR"].as_str().map(|role| role == "receiver"),
                link: text(&links["LPC"]).filter(|s| !s.is_empty())
                    .or_else(|| text(&links["LMO"]))
                    .or_else(|| text(&links["LCP"])),
            })
        }).collect();
        Self {
            kind: text(&p["TP"]),
            service: text(&p["SID"]),
            summary: text(&p["ME"]).unwrap_or_else(|| message.into()),
            header: text(&c["HD"]["TD"]["T"]),
            item: c["IMT"].as_object().map(|_| {
                let imt = &c["IMT"];
                CardItem {
                    title: text(&imt["TD"]["T"]),
                    description: text(&imt["TD"]["D"]),
                    image: text(&imt["THU"]),
                }
            }),
            title: text(&td["T"]),
            description: text(&td["D"]),
            forwardable: p["FW"].as_bool(),
            thumbnails,
            buttons,
        }
    }
}

impl ChatLog {
    /// Both markers were present on the win_qt bot welcome message.
    pub fn is_bot_message(&self) -> bool {
        self.referer == 5 && serde_json::from_str::<Value>(&self.attachment)
            .is_ok_and(|v| v["bot"] == "cb")
    }

    pub fn card(&self) -> Option<Card> {
        (self.kind == 71).then(|| Card::parse(&self.attachment, &self.message))
    }
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Card").field(&self.summary()).finish()
    }
}

impl std::fmt::Debug for CardButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CardButton")
            .field("text", &display_text(&self.text))
            .field("link", &self.link.as_deref().map(display_url))
            .field("receiver_only", &self.receiver_only)
            .finish()
    }
}

impl std::fmt::Debug for CardThumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CardThumbnail")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("url", &self.url.as_deref().map(display_url))
            .finish()
    }
}
