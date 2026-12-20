//! Client identity and HTTP header values.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientProfile {
    pub os: &'static str,
    pub app_ver: &'static str,
    pub lang: &'static str,
    pub country_iso: &'static str,
    pub mccmnc: &'static str,
    pub ntype: i32,
    pub dtype: i32,
    pub prt_ver: &'static str,
    pub os_version: &'static str,
    pub http_base: &'static str,
    /// [관찰] Time from LOGINLIST to the first PING in winqt_messaging.json.
    pub ping_interval_secs: u64,
}

pub const WIN_QT: ClientProfile = ClientProfile {
    os: "win_qt",
    app_ver: "26.11.0",
    lang: "ko",
    country_iso: "KR",
    mccmnc: "999",
    ntype: 0,
    dtype: 2,
    prt_ver: "1.0",
    os_version: "10.0.26300",
    http_base: "https://katalk.kakao.com/win_qt/",
    ping_interval_secs: 600,
};

impl ClientProfile {
    pub fn a_header(&self) -> String {
        format!("{}/{}/{}", self.os, self.app_ver, self.lang)
    }

    /// Windows desktop User-Agent format.
    pub fn user_agent(&self) -> String {
        format!("KT/{} Wd/{} {}", self.app_ver, self.os_version, self.lang)
    }
}
