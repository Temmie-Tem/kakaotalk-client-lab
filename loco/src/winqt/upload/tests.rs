use super::*;
use crate::bson::{Document, Value};
use crate::profile::WIN_QT;
use crate::session::MsgIdCounter;
use crate::winqt::{ship_photo, writemedia_photo, UploadedPhoto};
use serde_json::Value as Json;
use std::sync::LazyLock;

static VECTOR: LazyLock<Json> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../vectors/winqt_upload.json")).unwrap()
});

#[test]
fn single_photo_from_notes_only_no_full_frame() {
    assert!(VECTOR["notes"]["single_photo"].as_str().unwrap().contains("photo:{height,hfac,resource,resourceType"));
    let item = MediaInfo { sha1: &"a".repeat(40), extension: "png", size: 30866 };
    assert_eq!(ship_photo(7, &item), Document::new()
        .push("c", Value::Int64(7)).push("cs", Value::String(item.sha1.into()))
        .push("e", Value::String("png".into())).push("s", Value::Int32(30866)).push("t", Value::Int32(2)));
    let photo = UploadedPhoto { width: 400, height: 300, hfac: "key", resource: "path" };
    let expected = Document::new()
        .push("chatId", Value::Int64(7))
        .push("extra", Value::String(String::new()))
        .push("msg", Value::String(String::new()))
        .push("msgId", Value::Int32(41))
        .push("photo", Value::Document(Document::new()
            .push("height", Value::Int32(300))
            .push("hfac", Value::String("key".into()))
            .push("resource", Value::String("path".into()))
            .push("resourceType", Value::String("vk".into()))
            .push("width", Value::Int32(400))))
        .push("scope", Value::Int32(1))
        .push("type", Value::Int32(2));
    assert_eq!(writemedia_photo(7, &photo, MsgIdCounter::new(41).unwrap()), expected);
}

#[test]
fn all_header_lists_and_prepare_pairs() {
    for (key, mime) in [
        ("get", None), ("post_rx_do", None), ("post_json", Some("application/json")),
        ("post_form", Some("application/x-www-form-urlencoded")),
    ] {
        let headers = pilsner_headers(&WIN_QT, "*/*", "<access_token>-<duuid>", mime.map(|m| (m, 42)));
        let rows = headers.iter().map(|(k, v)| format!("{k}: {v}").replace("length: 42", "length: <n>")).collect::<Vec<_>>();
        assert_eq!(VECTOR["pilsner_headers"][key], serde_json::json!(rows));
    }
    for row in VECTOR["prepare"].as_array().unwrap() {
        let raw = row["request"]["body"].as_str().unwrap();
        let fields: Json = serde_json::from_str(raw).unwrap();
        let item = MediaInfo {
            sha1: "", extension: fields["extension"].as_str().unwrap(), size: fields["size"].as_i64().unwrap() as i32,
        };
        let req = prepare(fields["chatId"].as_i64().unwrap(), &item, fields["mediaType"] == "image", &WIN_QT, "a-b");
        assert_eq!(req.body, raw.as_bytes());
        assert_eq!(row["request"]["url"], format!("https://{}{}", req.host, req.path));
        let prepared = Prepared::parse(row["response"]["body"].as_str().unwrap().as_bytes(), item.size as u64).unwrap();
        assert_eq!(prepared.url, format!("https://{KAGE}{}", prepared.path().unwrap()));
        let filename = format!("XXXXXXXXXXXX.{}", item.extension);
        confirm(row["upload_response"].as_str().unwrap().as_bytes(), &filename, item.size as usize).unwrap();
    }
}

#[test]
fn exact_offset_zero_multipart() {
    let row = &VECTOR["prepare"][3];
    let p = Prepared::parse(row["response"]["body"].as_str().unwrap().as_bytes(), 26).unwrap();
    let file = &VECTOR["upload"];
    let data = file["file"]["content"].as_str().unwrap().as_bytes();
    let boundary = "------------------------CVb18FDoAuOZd3RXSlFqKj";
    let req = multipart(&p, data, "txt", boundary, "XXXXXXXXXXXX.txt").unwrap();
    assert_eq!(file["request_headers"], serde_json::json!(req.headers));
    let hex = file["body_hex"].as_str().unwrap();
    let bytes = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect::<Vec<_>>();
    assert_eq!(req.body, bytes);
    let mut wire = format!("POST {} HTTP/1.1\r\n", p.path().unwrap());
    for header in file["request_headers"].as_array().unwrap() {
        wire.push_str(&format!("{}: {}\r\n", header[0].as_str().unwrap(), header[1].as_str().unwrap()));
    }
    wire.push_str("\r\n");
    assert_eq!(req.serialize().unwrap(), [wire.as_bytes(), &bytes].concat());
}

#[test]
fn unobserved_or_invalid_upload_stops() {
    let row = &VECTOR["prepare"][0];
    let raw = row["response"]["body"].as_str().unwrap();
    assert!(Prepared::parse(raw.as_bytes(), 4194304).is_ok());
    assert!(matches!(Prepared::parse(raw.as_bytes(), 4194305), Err(Error::UploadNotObserved("chunked"))));
    assert!(matches!(Prepared::parse(raw.replace("false", "true").as_bytes(), 1), Err(Error::UploadNotObserved("needReady"))));
    assert!(Prepared::parse(raw.replace(".com/", ".com.invalid/").as_bytes(), 1).is_err());
    let ok = row["upload_response"].as_str().unwrap();
    for bad in [ok.replace("ok", "failed"), ok.replace("30866", "30865"), ok.replace(".png", ".gif")] {
        assert!(confirm(bad.as_bytes(), "XXXXXXXXXXXX.png", 30866).is_err());
    }
}

#[test]
fn full_sized_single_part_and_mime_types() {
    let row = &VECTOR["prepare"][0];
    let p = Prepared::parse(row["response"]["body"].as_str().unwrap().as_bytes(), 4194304).unwrap();
    let data = vec![0xab; 4194304];
    let req = multipart(&p, &data, "bin", "boundary", "XXXXXXXXXXXX.bin").unwrap();
    assert!(req.serialize().unwrap().ends_with(&req.body));
    for (ext, mime) in [
        ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"),
        ("png", "image/png"), ("webp", "image/webp"), ("bin", "application/octet-stream"),
    ] {
        let req = multipart(&p, b"x", ext, "boundary", &format!("XXXXXXXXXXXX.{ext}")).unwrap();
        assert!(String::from_utf8(req.body).unwrap().contains(&format!("Content-Type: {mime}\r\n\r\nx")));
    }
}
