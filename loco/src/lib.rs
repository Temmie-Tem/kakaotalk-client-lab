//! LOCO framing and BSON, Windows Qt over TLS, and mooo-compatible SecureV3.
//! See `spec/LOCO.ko.md` for the observed Windows profile.

pub mod booking;
pub mod bson;
pub mod frame;
pub mod local;
pub mod state;
pub mod supervisor;
pub mod http;
pub mod producer;
pub mod profile;
pub mod secure;
pub mod session;
mod trace;
use trace::Trace;
pub mod transport;
pub mod winqt;

pub use frame::{Header, Packet};
pub use producer::Producer;
pub use secure::SecureV3;

use std::fmt;

/// One error type for the crate. `code()` gives a stable name that matches
/// the names used in the test vectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidMethod,
    BodyTooLarge,
    InvalidFrame,
    InvalidKey,
    InvalidEnvelope,
    CiphertextTooLarge,
    BufferTooLarge,
    ProducerFailed,
    MissingStatus,
    RateLimited,
    Kicked,
    NotMember,
    OnlyHostCanDelete,
    MemberLeaveNotObserved,
    JoinRateLimited {
        err_msg: String,
        err_url: String,
        err_url_label: String,
    },
    EmptyText,
    RawRejected(&'static str),
    DeletedMessage,
    NotOwnMessage,
    UnchangedText,
    EditExpired,
    UnsupportedEditType(i32),
    MissingLog { chat: i64, log: i64 },
    UnsupportedForwardType(i32),
    SessionEnded(&'static str),
    Status(i32),
    WriteRejected { status: Box<Error>, err_msg: String },
    HttpStatus(u16),
    InvalidProxy,
    InvalidCa,
    ProxyStatus(u16),
    H2Required,
    H2Reset(u32),
    H2GoAway(u32),
    UploadNotObserved(&'static str),
    Io(std::io::ErrorKind),
    Bson(&'static str),
    Malformed(&'static str),
    Crypto(&'static str),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::InvalidMethod => "invalid_method",
            Error::BodyTooLarge => "body_too_large",
            Error::InvalidFrame => "invalid_frame",
            Error::InvalidKey => "invalid_key",
            Error::InvalidEnvelope => "invalid_envelope",
            Error::CiphertextTooLarge => "ciphertext_too_large",
            Error::BufferTooLarge => "buffer_too_large",
            Error::ProducerFailed => "producer_failed",
            Error::MissingStatus => "missing_status",
            Error::Kicked => "kicked",
            Error::NotMember => "not_member",
            Error::OnlyHostCanDelete => "only_host_can_delete",
            Error::MemberLeaveNotObserved => "member_leave_not_observed",
            Error::JoinRateLimited { .. } => "join_rate_limited",
            Error::RateLimited => "rate_limited",
            Error::EmptyText => "empty_text",
            Error::RawRejected(_) => "raw_rejected",
            Error::DeletedMessage => "deleted_message",
            Error::NotOwnMessage => "not_own_message",
            Error::UnchangedText => "unchanged_text",
            Error::EditExpired => "edit_expired",
            Error::UnsupportedEditType(_) => "unsupported_edit_type",
            Error::MissingLog { .. } => "missing_log",
            Error::UnsupportedForwardType(_) => "unsupported_forward_type",
            Error::SessionEnded(_) => "session_ended",
            Error::H2Required => "h2_required",
            Error::H2Reset(_) => "h2_reset",
            Error::H2GoAway(_) => "h2_goaway",
            Error::UploadNotObserved(_) => "upload_not_observed",
            Error::InvalidProxy => "invalid_proxy",
            Error::InvalidCa => "invalid_ca",
            Error::ProxyStatus(_) => "proxy_status",
            Error::HttpStatus(_) => "http_status",
            Error::Status(_) => "status",
            Error::WriteRejected { status, .. } => status.code(),
            Error::Io(_) => "io",
            Error::Bson(_) => "bson",
            Error::Malformed(_) => "malformed",
            Error::Crypto(_) => "crypto",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::SessionEnded(method) => write!(f, "loco: session ended by {method}"),
            Error::EmptyText => write!(f, "loco: text and replies must contain non-whitespace text"),
            Error::RawRejected(reason) => write!(f, "loco: raw WRITE rejected ({reason})"),
            Error::WriteRejected { status, err_msg } => match **status {
                Error::JoinRateLimited { .. } => write!(f, "loco: join rate limited (-336) {err_msg}"),
                _ => write!(f, "{status}: {err_msg}"),
            },
            Error::MissingLog { chat, log } => write!(
                f, "loco: no cached log {log} in chat {chat}, use --listen to sync recent logs first"
            ),
            Error::DeletedMessage => write!(f, "loco: message has been deleted"),
            Error::NotOwnMessage => write!(f, "loco: only your own messages can be edited or deleted"),
            Error::UnchangedText => write!(f, "loco: edited text is unchanged"),
            Error::EditExpired => write!(f, "loco: edit requires a send time within the past 24 hours"),
            Error::UnsupportedEditType(kind) => write!(
                f, "loco: cannot edit type {kind}, use text or a reply that contains text"
            ),
            Error::UnsupportedForwardType(kind) => write!(
                f, "loco: cannot forward type {kind}, use WRITE for text (1) and FORWARD for photos (2)"
            ),
            Error::Kicked => write!(f, "loco: removed from open chat (-810)"),
            Error::NotMember => write!(f, "loco: not a room member (-815)"),
            Error::OnlyHostCanDelete => write!(f, "loco: only the current host can delete the room (-805)"),
            Error::MemberLeaveNotObserved => write!(f, "loco: member leave command has not been observed"),
            Error::JoinRateLimited { err_msg, .. } => write!(
                f, "loco: join rate limited (-336) {}", winqt::display_text(err_msg)
            ),
            Error::Status(-203) => write!(
                f, "loco: reply status -203 (request rejected, observed for text FORWARD)"
            ),
            // [문서] ../sources/mooo/research/bridge/GROUP-EDITS-DELETIONS.md
            Error::Status(-210) => write!(f, "loco: reply status -210 (type not deletable)"),
            Error::Status(-211) => write!(f, "loco: reply status -211 (already deleted)"),
            Error::Status(-212) => write!(f, "loco: reply status -212 (deletion time limit expired)"),
            Error::H2Required => write!(f, "loco: HTTP/2 requires ALPN h2"),
            Error::H2Reset(code) => write!(f, "loco: HTTP/2 RST_STREAM {code}"),
            Error::H2GoAway(code) => write!(f, "loco: HTTP/2 GOAWAY {code}"),
            Error::UploadNotObserved(reason) => write!(f, "loco: upload not observed ({reason})"),
            Error::InvalidProxy => write!(f, "loco: local debugging requires a proxy at 127.0.0.1:port, [::1]:port or localhost:port"),
            Error::InvalidCa => write!(f, "loco: expected at least one valid PEM CA certificate"),
            Error::ProxyStatus(status) => write!(f, "loco: proxy CONNECT returned HTTP {status}"),
            Error::HttpStatus(status) => write!(f, "loco: HTTP status {status}"),
            Error::Status(status) => write!(f, "loco: reply status {status}"),
            Error::Io(kind) => write!(f, "loco: {kind}"),
            Error::Bson(why) => write!(f, "loco: bson: {why}"),
            Error::Malformed(what) => write!(f, "loco: malformed {what}"),
            Error::Crypto(what) => write!(f, "loco: crypto: {what}"),
            other => write!(f, "loco: {}", other.code().replace('_', " ")),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Reads the BSON `status` field every LOCO reply body carries. It may be an
/// int32, or an int64 within int32 range; anything else is `MissingStatus`.
/// The header status field is a different thing and is not consulted.
pub fn reply_status(packet: &Packet) -> Result<i32> {
    let doc = bson::Document::decode(&packet.body).map_err(|_| Error::MissingStatus)?;
    match doc.get("status") {
        Some(bson::Value::Int32(v)) => Ok(*v),
        Some(bson::Value::Int64(v)) => i32::try_from(*v).map_err(|_| Error::MissingStatus),
        _ => Err(Error::MissingStatus),
    }
}
