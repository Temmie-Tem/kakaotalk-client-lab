//! Cross-check the public API against the Go-generated fixtures.

use std::cell::RefCell;
use std::fmt::{Debug, Write};
use std::sync::LazyLock;
use std::time::Duration;

use loco::booking::*;
use loco::bson::Document;
use loco::secure::{HANDSHAKE_SIZE, PUBLIC_KEY_DER};
use loco::{reply_status, Error, Header, Packet, Producer, SecureV3};
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::{Oaep, RsaPrivateKey, RsaPublicKey};
use serde_json::{json, Value};

static LOCO: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/vectors/loco.json")))
        .unwrap()
});
static BOOKING: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/vectors/booking.json")))
        .unwrap()
});

fn cases(file: &Value, section: &str, check: impl Fn(&Value)) {
    let entries = file[section].as_array().unwrap();
    assert!(!entries.is_empty(), "{section}");
    for case in entries {
        check(case);
    }
    println!("{section} total checked = {}", entries.len());
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").unwrap();
    }
    text
}

fn bytes(field: &Value) -> Vec<u8> {
    let text = field.as_str().unwrap();
    assert_eq!(text.len() % 2, 0);
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn string(field: &Value) -> String {
    field.as_str().unwrap().to_owned()
}

fn number<T: TryFrom<i64>>(field: &Value) -> T
where
    T::Error: Debug,
{
    field.as_i64().unwrap().try_into().unwrap()
}

fn header(row: &Value) -> Header {
    Header {
        packet_id: number(&row["packet_id"]),
        status: number(&row["status"]),
        method: string(&row["method"]),
        body_type: number(&row["body_type"]),
        body_len: number(&row["body_len"]),
    }
}

// Only successful vectors carry an expected output. Build it lazily.
fn check_result<T: PartialEq + Debug>(
    row: &Value,
    got: loco::Result<T>,
    expected: impl FnOnce() -> T,
) {
    let want = match row.get("error") {
        Some(code) => Err(code.as_str().unwrap()),
        None => Ok(expected()),
    };
    assert_eq!(got.map_err(|e| e.code()), want, "{row}");
}

#[test]
fn header_marshal() {
    cases(&LOCO, "header_marshal", |row| {
        check_result(row, header(row).encode().map(|b| hex(&b)), || {
            string(&row["hex"])
        });
    });
}

#[test]
fn packet_marshal() {
    cases(&LOCO, "packet_marshal", |row| {
        let packet = Packet {
            header: header(row),
            body: bytes(&row["body_hex"]),
        };
        let got = packet.encode(number(&row["max_body"]));
        check_result(row, got, || bytes(&row["hex"]));
    });
}

#[test]
fn header_parse() {
    cases(&LOCO, "header_parse", |row| {
        let got = Header::parse(&bytes(&row["hex"]), number(&row["max_body"]));
        check_result(row, got, || header(&row["header"]));
    });
}

fn secure(row: &Value) -> SecureV3 {
    SecureV3::with_key(bytes(&row["key"]).try_into().unwrap(), number(&row["max"]))
}

#[test]
fn secure_encrypt() {
    cases(&LOCO, "secure_encrypt", |row| {
        let nonce = bytes(&row["nonce"]).try_into().unwrap();
        let got = secure(row).encrypt_with_nonce(&bytes(&row["plaintext"]), nonce);
        check_result(row, got, || bytes(&row["envelope"]));
    });
}

#[test]
fn secure_decrypt() {
    cases(&LOCO, "secure_decrypt", |row| {
        check_result(row, secure(row).decrypt(&bytes(&row["envelope"])), || {
            bytes(&row["plaintext"])
        });
    });
}

#[test]
fn handshake() {
    let row = &LOCO["handshake"];
    let prefix = bytes(&row["prefix"]);
    let real = SecureV3::new(0).handshake().unwrap();
    assert_eq!(real.len(), HANDSHAKE_SIZE);
    assert_eq!(real.len(), number::<usize>(&row["length"]));
    assert_eq!(&real[..12], prefix);
    assert_eq!(PUBLIC_KEY_DER, bytes(&row["public_key_der"]));

    let private = RsaPrivateKey::from_pkcs1_der(&bytes(&row["test_private_der"])).unwrap();
    let public = RsaPublicKey::from_pkcs1_der(&bytes(&row["test_public_der"])).unwrap();
    assert_eq!(public, private.to_public_key());
    let decrypt = |ct: &[u8]| private.decrypt(Oaep::new::<sha1::Sha1>(), ct).unwrap();
    let key = bytes(&row["test_key"]);
    assert_eq!(decrypt(&bytes(&row["test_ciphertext"])), key);

    let session = SecureV3::with_key(key.as_slice().try_into().unwrap(), 0);
    let wrapped = session.handshake_with(&public).unwrap();
    assert_eq!(wrapped.len(), HANDSHAKE_SIZE);
    assert_eq!(&wrapped[..12], prefix);
    assert_eq!(decrypt(&wrapped[12..]), key);
    println!("handshake total checked = 1");
}

#[test]
fn producer() {
    cases(&LOCO, "producer", |row| {
        let mut producer = Producer::new(number(&row["max_body"]), number(&row["max_buffer"]));
        for (i, step) in row["steps"].as_array().unwrap().iter().enumerate() {
            let events = RefCell::new(Vec::new());
            let result = producer.feed(
                &bytes(&step["chunk"]),
                |h| events.borrow_mut().push(format!("H {}", h.method)),
                |p| events.borrow_mut().push(format!("P {} {}", p.header.method, hex(&p.body))),
            );
            let name = &row["name"];
            assert_eq!(json!(events.into_inner()), step["events"], "{name} step {i}");
            assert_eq!(json!(producer.buffered()), step["buffered"], "{name} step {i}");
            let code = result.as_ref().err().map(Error::code);
            assert_eq!(json!(code), step["error"], "{name} step {i}");
        }
    });
}

// Every nonempty body in these fixtures was produced by the Go BSON driver.
fn bson_body(row: &Value) -> Vec<u8> {
    let body = bytes(&row["body"]);
    if !body.is_empty() {
        assert_eq!(Document::decode(&body).unwrap().encode(), body, "{}", row["name"]);
    }
    body
}

#[test]
fn status() {
    cases(&LOCO, "status", |row| {
        let packet = Packet {
            body: bson_body(row),
            ..Packet::default()
        };
        check_result(row, reply_status(&packet), || number(&row["status"]));
    });
}

#[test]
fn getconf_request() {
    cases(&BOOKING, "getconf_request", |row| {
        let request = GetConfRequest {
            mccmnc: string(&row["mccmnc"]),
            model: string(&row["model"]),
            os: string(&row["os"]),
            user_id: number(&row["user_id"]),
        };
        assert_eq!(request.encode(), bson_body(row), "{}", row["name"]);
    });
}

#[test]
fn checkin_request() {
    cases(&BOOKING, "checkin_request", |row| {
        let request = CheckinRequest {
            user_id: number(&row["user_id"]),
            os: string(&row["os"]),
            ntype: number(&row["ntype"]),
            app_ver: string(&row["app_ver"]),
            mccmnc: string(&row["mccmnc"]),
            lang: string(&row["lang"]),
            country_iso: string(&row["country_iso"]),
            use_sub: row["use_sub"].as_bool().unwrap(),
        };
        assert_eq!(request.encode(), bson_body(row), "{}", row["name"]);
    });
}

#[test]
fn booking_targets() {
    cases(&BOOKING, "booking_targets", |row| {
        let got = decode_booking_targets(&bson_body(row));
        if row["error"] == true {
            assert!(matches!(got, Err(Error::Malformed(_))), "{row}");
        } else {
            let (hosts, ports) = got.unwrap();
            assert_eq!(json!(hosts), row["hosts"], "{}", row["name"]);
            assert_eq!(json!(ports), row["ports"], "{}", row["name"]);
        }
    });
}

#[test]
fn checkin_endpoint() {
    cases(&BOOKING, "checkin_endpoint", |row| {
        let got = decode_checkin_endpoint(&bson_body(row));
        if row["error"] == true {
            assert!(matches!(got, Err(Error::Malformed(_))), "{row}");
        } else {
            let expected = (string(&row["host"]), number(&row["port"]));
            assert_eq!(got.unwrap(), expected, "{}", row["name"]);
        }
    });
}

#[test]
fn getconf_timers() {
    cases(&BOOKING, "getconf_timers", |row| {
        let body = bson_body(row);
        let ping = Duration::from_secs(number(&row["fg_ping_secs"]));
        let timeout = Duration::from_secs(number(&row["recv_header_timeout_secs"]));
        assert_eq!(decode_fg_ping_interval(&body), ping, "{}", row["name"]);
        assert_eq!(decode_recv_header_timeout(&body), timeout, "{}", row["name"]);
    });
}

#[test]
fn checkin_cache_expire() {
    cases(&BOOKING, "checkin_cache_expire", |row| {
        let expected = Duration::from_secs(number(&row["secs"]));
        assert_eq!(decode_checkin_cache_expire(&bson_body(row)), expected, "{}", row["name"]);
    });
}
