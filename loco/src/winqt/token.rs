//! On-demand win_qt renewal. Never log the file, request, response or token pair.

use crate::http::{Request, Response};
use crate::profile::ClientProfile;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

const HOST: &str = "katalk.kakao.com";
const INVALID: Error = Error::Malformed("renewal response");

pub fn request(profile: &ClientProfile, access: &str, duuid: &str, refresh: &str) -> Request<'static> {
    form(profile, access, duuid, "/win_qt/account/renew_token.json",
        "grant_type=refresh_token&refresh_token=", refresh)
}

pub(crate) fn form<'a>(profile: &ClientProfile, access: &str, duuid: &str,
                   path: &'a str, prefix: &str, value: &str) -> Request<'a> {
    use std::fmt::Write;
    let mut body = String::from(prefix);
    for b in value.bytes() {
        match b {
            b' ' => body.push('+'),
            b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => body.push(b.into()),
            _ => write!(body, "%{b:02X}").unwrap(),
        }
    }
    Request {
        method: "POST",
        host: HOST,
        path,
        headers: vec![
            ("Host", HOST.into()),
            ("Accept", "*/*".into()),
            ("Content-Type", "application/x-www-form-urlencoded".into()),
            ("A", profile.a_header()),
            ("User-Agent", profile.user_agent()),
            ("Authorization", format!("{access}-{duuid}")),
            ("Accept-Language", profile.lang.into()),
            ("Content-Length", body.len().to_string()),
        ],
        body: body.into_bytes(),
    }
}

#[derive(Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
}

pub fn parse(body: &[u8]) -> Result<Tokens> {
    #[derive(Deserialize)]
    struct Status { status: i32 }
    let Status { status } = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if status != 0 {
        return Err(Error::Status(status));
    }
    let pair: Tokens = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if pair.access_token.is_empty() || !pair.access_token.bytes().all(|b| b.is_ascii_graphic())
        || pair.refresh_token.trim().is_empty() || !pair.token_type.eq_ignore_ascii_case("bearer")
    {
        return Err(INVALID);
    }
    Ok(pair)
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SessionFile {
    pub user_id: i64,
    pub duuid: String,
    pub oauth_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl SessionFile {
    pub fn load(path: &Path) -> Result<Self> {
        let invalid = Error::Malformed("session file");
        let data: Self = serde_json::from_slice(&fs::read(path)?).map_err(|_| invalid.clone())?;
        if data.user_id <= 0 || data.duuid.trim().is_empty() || data.oauth_token.trim().is_empty() {
            return Err(invalid);
        }
        Ok(data)
    }
}

/// Bound to a specific account and device. A live LOCO session needs only
/// this handle, not a second copy of the refresh token.
pub struct Renewal {
    path: PathBuf,
    profile: ClientProfile,
    user_id: i64,
    duuid: String,
    pub(crate) network: Option<crate::session::HttpTransport>,
    /// Offline fixture used when no explicit network transport was installed.
    /// Receives credentials, use only a trusted transport.
    pub transport: fn(&Request<'_>) -> Result<Response>,
}

impl Renewal {
    pub(crate) fn new(path: PathBuf, profile: ClientProfile, data: &SessionFile) -> Self {
        Self {
            path,
            profile,
            user_id: data.user_id,
            duuid: data.duuid.clone(),
            network: None,
            transport: |req| req.send(),
        }
    }

    pub(crate) fn renew(&mut self, trace: Option<&crate::Trace>) -> Result<(String, bool)> {
        // Reserve the replacement before spending a rotating credential. Concurrent
        // writers using the same path cannot send the same refresh token.
        let mut name = self.path.as_os_str().to_owned();
        name.push(".renew.tmp");
        let tmp = PathBuf::from(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        let result = (|| {
            let mut data = SessionFile::load(&self.path)?;
            if data.user_id != self.user_id || data.duuid != self.duuid {
                return Err(Error::Malformed("renewal identity"));
            }
            let refresh = data.refresh_token.as_deref().filter(|s| !s.trim().is_empty())
                .ok_or(Error::Malformed("missing refresh_token"))?;
            let req = request(&self.profile, &data.oauth_token, &data.duuid, refresh);
            let send = self.network.as_deref_mut().unwrap_or(&mut self.transport);
            let response = match trace {
                Some(t) => t.dispatch(&req, send),
                None => send(&req),
            }?;
            if response.status != 200 {
                return Err(Error::HttpStatus(response.status));
            }
            let pair = parse(&response.body)?;
            let rotated = refresh != pair.refresh_token;
            data.oauth_token = pair.access_token;
            data.refresh_token = Some(pair.refresh_token);
            if data.extra.contains_key("access_token") {
                data.extra.insert("access_token".into(), data.oauth_token.clone().into());
            }
            if data.extra.contains_key("token_type") {
                data.extra.insert("token_type".into(), pair.token_type.into());
            }
            serde_json::to_writer(&mut file, &data)
                .map_err(|e| Error::Io(e.io_error_kind().unwrap_or(std::io::ErrorKind::InvalidData)))?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &self.path)?;
            Ok((data.oauth_token, rotated))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        let saved = result?;
        #[cfg(unix)]
        File::open(self.path.parent().ok_or(Error::Malformed("session path"))?)?.sync_all()?;
        Ok(saved)
    }
}
