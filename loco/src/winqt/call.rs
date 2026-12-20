//! Voice-call notices only. No signaling, media or delivery reports.

use super::flat_json::nested_object;
use super::ChatLog;
use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallKind {
    Invite,
    Canceled,
    Other(String),
}

/// Keep only display metadata. Neither server addresses nor cdrToken belong here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallEvent {
    pub kind: CallKind,
    pub call_id: String,
    pub duration: i64,
}

impl CallEvent {
    pub fn parse(json: &str) -> Result<Self> {
        let fields = nested_object(json)?;
        let kind = match fields.text("type").as_deref() {
            Some("invite") => CallKind::Invite,
            Some("canceled") => CallKind::Canceled,
            Some(other) if !other.is_empty() => CallKind::Other(other.into()),
            _ => return Err(Error::Malformed("call type")),
        };
        let call_id = fields.text("callId")
            .filter(|s| !s.is_empty())
            .ok_or(Error::Malformed("callId"))?;
        Ok(Self {
            kind,
            call_id,
            duration: fields.number("duration").unwrap_or_default(),
        })
    }
}

impl ChatLog {
    pub fn call_event(&self) -> Option<CallEvent> {
        if self.kind != 51 {
            return None;
        }
        CallEvent::parse(&self.message)
            .or_else(|_| CallEvent::parse(&self.attachment))
            .ok()
    }
}
