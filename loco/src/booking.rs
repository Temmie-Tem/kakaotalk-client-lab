//! GETCONF and CHECKIN bodies. These routines perform no network I/O.

use std::time::Duration;

use crate::bson::{lookup, Document, Value};
use crate::{Error, Result};

pub const HOST: &str = "booking-loco.kakao.com";
pub const BOOKING_PORT: u16 = 443;
pub const GET_CONF_COMMAND: &str = "GETCONF";
pub const CHECKIN_COMMAND: &str = "CHECKIN";
pub const DEFAULT_PORT: u16 = 995;
pub const DEFAULT_PING_INTERVAL_SECS: u64 = 180;
pub const DEFAULT_RECV_HEADER_TIMEOUT_SECS: u64 = 20;

const MALFORMED: Error = Error::Malformed("booking reply");

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GetConfRequest {
    pub mccmnc: String,
    pub model: String,
    pub os: String,
    pub user_id: i64,
}

impl GetConfRequest {
    pub fn encode(&self) -> Vec<u8> {
        Document::new()
            .push("MCCMNC", Value::String(self.mccmnc.clone()))
            .push("model", Value::String(self.model.clone()))
            .push("os", Value::String(self.os.clone()))
            .push("userId", Value::Int64(self.user_id))
            .encode()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckinRequest {
    pub user_id: i64,
    pub os: String,
    pub ntype: i32,
    pub app_ver: String,
    pub mccmnc: String,
    pub lang: String,
    pub country_iso: String,
    pub use_sub: bool,
}

impl CheckinRequest {
    pub fn encode(&self) -> Vec<u8> {
        Document::new()
            .push("userId", Value::Int64(self.user_id))
            .push("os", Value::String(self.os.clone()))
            .push("ntype", Value::Int32(self.ntype))
            .push("appVer", Value::String(self.app_ver.clone()))
            .push("MCCMNC", Value::String(self.mccmnc.clone()))
            .push("lang", Value::String(self.lang.clone()))
            .push("countryISO", Value::String(self.country_iso.clone()))
            .push("useSub", Value::Bool(self.use_sub))
            .encode()
    }
}

fn host(value: Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn port(n: i64) -> Option<u16> {
    u16::try_from(n).ok().filter(|&p| p != 0)
}

fn integer(value: Value) -> Option<i64> {
    match value {
        Value::Int32(n) => Some(i64::from(n)),
        Value::Int64(n) => Some(n),
        _ => None,
    }
}

/// Both arrays must exist. Only an empty list of usable ports gets a default.
pub fn decode_booking_targets(body: &[u8]) -> Result<(Vec<String>, Vec<u16>)> {
    let Some(Value::Array(lsl)) = lookup(body, &["ticket", "lsl"]) else {
        return Err(MALFORMED);
    };
    let Some(Value::Array(values)) = lookup(body, &["wifi", "ports"]) else {
        return Err(MALFORMED);
    };
    let hosts: Vec<_> = lsl.into_iter().filter_map(host).collect();
    if hosts.is_empty() {
        return Err(MALFORMED);
    }
    let mut ports: Vec<_> = values
        .into_iter()
        .filter_map(|v| match v {
            Value::Int32(n) => port(i64::from(n)),
            _ => None,
        })
        .collect();
    if ports.is_empty() {
        ports.push(DEFAULT_PORT);
    }
    Ok((hosts, ports))
}

fn wifi_timer(body: &[u8], name: &str, default: u64) -> Duration {
    Duration::from_secs(match lookup(body, &["wifi", name]) {
        Some(Value::Int32(n)) if n > 0 => n as u64,
        _ => default,
    })
}

pub fn decode_fg_ping_interval(body: &[u8]) -> Duration {
    wifi_timer(body, "fgPingItv", DEFAULT_PING_INTERVAL_SECS)
}

pub fn decode_recv_header_timeout(body: &[u8]) -> Duration {
    wifi_timer(body, "recvHeaderTimeout", DEFAULT_RECV_HEADER_TIMEOUT_SECS)
}

pub fn decode_checkin_endpoint(body: &[u8]) -> Result<(String, u16)> {
    let name = lookup(body, &["host"]).and_then(host).ok_or(MALFORMED)?;
    let number = lookup(body, &["port"])
        .and_then(integer)
        .and_then(port)
        .ok_or(MALFORMED)?;
    Ok((name, number))
}

/// Zero disables route reuse.
pub fn decode_checkin_cache_expire(body: &[u8]) -> Duration {
    match lookup(body, &["cacheExpire"]).and_then(integer) {
        Some(n) if n > 0 => {
            // Go multiplies in signed 64-bit nanoseconds. A negative result
            // after overflow also means no reuse, represented here by zero.
            let nanos = n.wrapping_mul(1_000_000_000);
            Duration::from_nanos(nanos.max(0) as u64)
        }
        _ => Duration::ZERO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_order_and_duplicates_survive_filtering() {
        let hosts = Value::Array(vec![Value::String("a".into()), Value::String("a".into())]);
        let ports = Value::Array(vec![
            Value::Int32(0),
            Value::Int32(65535),
            Value::Int64(443),
            Value::Int32(1),
            Value::Int32(1),
        ]);
        let body = Document::new()
            .push("ticket", Value::Document(Document::new().push("lsl", hosts)))
            .push("wifi", Value::Document(Document::new().push("ports", ports)))
            .encode();
        let (hosts, ports) = decode_booking_targets(&body).unwrap();
        assert_eq!(hosts, ["a", "a"]);
        assert_eq!(ports, [65535, 1, 1]);
    }

    #[test]
    fn raw_lookup_stops_after_the_first_match() {
        let mut body = Document::new()
            .push("cacheExpire", Value::Int64(12))
            .push("cacheExpire", Value::Int32(24))
            .push("unused", Value::Bool(false))
            .encode();
        let last = body.len() - 2;
        body[last] = 2;
        assert!(Document::decode(&body).is_err());
        assert_eq!(decode_checkin_cache_expire(&body), Duration::from_secs(12));
    }

    #[test]
    fn overflowing_cache_duration_cannot_extend_reuse() {
        let body = Document::new().push("cacheExpire", Value::Int64(i64::MAX)).encode();
        assert_eq!(decode_checkin_cache_expire(&body), Duration::ZERO);
    }

    #[test]
    fn invalid_bodies_use_booking_errors_and_timer_defaults() {
        for body in [&[][..], &[6, 0, 0, 0, 3, 0]] {
            assert_eq!(decode_booking_targets(body), Err(MALFORMED));
            assert_eq!(decode_checkin_endpoint(body), Err(MALFORMED));
            assert_eq!(decode_fg_ping_interval(body), Duration::from_secs(180));
            assert_eq!(decode_recv_header_timeout(body), Duration::from_secs(20));
            assert_eq!(decode_checkin_cache_expire(body), Duration::ZERO);
        }
    }
}
