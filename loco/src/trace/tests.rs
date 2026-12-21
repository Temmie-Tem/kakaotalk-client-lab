use super::*;
use std::fs;
use std::path::PathBuf;

struct Fixture(PathBuf, Trace);

impl Fixture {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("loco-{tag}-{}.trace.jsonl", std::process::id()));
        let trace = Trace::open(&path, "test-device").unwrap();
        Self(path, trace)
    }

    fn read(&self) -> Vec<Json> {
        let text = fs::read_to_string(&self.0).unwrap();
        assert!(text.ends_with('\n'));
        text.lines().map(|s| serde_json::from_str(s).unwrap()).collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) { fs::remove_file(&self.0).unwrap(); }
}

#[test]
fn ordered_bson_duplicates_nested_types_and_exact_hex() {
    let f = Fixture::new("ordered");
    let doc = Document::new()
        .push("z", Value::Int64(17))
        .push("z", Value::Int32(17))
        .push("a", Value::Array(vec![
            Value::Binary { subtype: 2, data: vec![0, 255] },
            Value::Document(Document::new().push("b", Value::Timestamp(u64::MAX))),
            Value::Null,
        ]));
    let packet = Packet::request(9, "MSG", doc.encode());
    f.1.packet("recv", &packet);
    let line = &f.read()[0];
    assert_eq!(line["body_hex"], hex(&packet.body));
    assert_eq!(line["body"], json!([
        ["z","i64",17], ["z","i32",17], ["a","array",[
            ["binary",{"subtype":2,"hex":"00ff"}],
            ["doc",[["b","timestamp",u64::MAX]]], ["null",null]
        ]]
    ]));
    assert_eq!(fs::metadata(&f.0).unwrap().permissions().mode() & 0o777, 0o600);
    let again = Trace::open(&f.0, "test-device").unwrap();
    again.packet("send", &packet);
    assert_eq!(f.read().len(), 2);
}

#[test]
fn credentials_masked_in_both_tree_and_hex_fail_closed_on_invalid_bson() {
    let f = Fixture::new("masked");
    let mut fields = Document::new();
    for key in ["oauthToken", "refreshToken", "accessToken", "password", "token", "pw"] {
        fields = fields.push(key, Value::String("private!".into()));
    }
    let doc = Document::new().push("nested", Value::Array(vec![
        Value::Document(fields), Value::String("test-device".into())
    ])).push("uploadKey", Value::String("visible".into()));
    let mut p = Packet::request(2, "LOGINLIST", doc.encode());
    f.1.packet("send", &p);
    p.body.pop();
    f.1.packet("recv", &p);
    let lines = f.read();
    let text = fs::read_to_string(&f.0).unwrap();
    for secret in ["private!", "test-device"] {
        assert!(!text.contains(secret) && !text.contains(&hex(secret.as_bytes())));
    }
    assert_eq!(text.matches("<masked:8>").count(), 6);
    assert!(text.contains("<duuid>") && text.contains("visible"));
    assert!(lines[0]["body_hex"].as_str().unwrap().contains(&hex(b"<masked:8>")));
    assert!(lines[1]["body_hex"].is_null() && lines[1]["body"].is_null());
}

#[test]
fn authorization_renewal_bodies_and_generated_http_headers() {
    let f = Fixture::new("http");
    let h = Http {
        trace: f.1.clone(), id: 7, remote: Some("127.0.0.1:444".parse().unwrap()),
        tls: None, alpn: None,
    };
    let mut req = Request::new("POST", "local.test", "/win_qt/account/renew_token.json",
        b"grant_type=refresh_token&refresh_token=SECRET".to_vec());
    req.headers.push(("AuThOrIzAtIoN", "my-SECRET-test-device".into()));
    let wire = req.serialize().unwrap();
    h.request(&req, None, &wire[..wire.len() - req.body.len()]);
    h.response(&req, None, &Response {
        status: 200, headers: vec![("X".into(),"test-device".into())],
        body: br#"{"access_token":"SECRET","refresh_token":"SECRET","status":0}"#.to_vec(),
    });
    let text = fs::read_to_string(&f.0).unwrap();
    assert!(!text.contains("SECRET") && !text.contains("test-device"));
    let lines = f.read();
    assert_eq!(lines[0]["headers"], json!([
        ["Host","local.test"], ["Connection","close"],
        ["AuThOrIzAtIoN","<access:9>-<duuid:11>"], ["Content-Length",req.body.len().to_string()]
    ]));
    assert_eq!(lines[1]["headers"][0][1], "<duuid>");
    assert_eq!(lines[1]["remote"], "127.0.0.1:444");
    assert_eq!(text.matches("<masked:6>").count(), 3);
}

#[test]
fn response_cap_hex_utf8_and_exact_device_match() {
    let f = Fixture::new("cap");
    let req = Request::new("GET", "local.test", "/", vec![]);
    let bytes = vec![0xff; 65537];
    let body = f.1.body(&req, &bytes, true);
    assert_eq!(body["len"], 65537);
    assert_eq!(body["truncated"], true);
    assert_eq!(body["hex"].as_str().unwrap().len(), 131072);
    let text = "a".repeat(65535) + "한";
    let body = f.1.body(&req, text.as_bytes(), true);
    assert_eq!(body["utf8"].as_str().unwrap().len(), 65535);
    let body = f.1.body(&req, br#"["test-device","/url/test-device","id"]"#, false);
    assert_eq!(body["utf8"], r#"["<duuid>","/url/test-device","id"]"#);
}

#[test]
fn multipart_exact_head_and_digest_exclude_delimiter_and_payload() {
    let head = "--x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a\"\r\n\r\n";
    let bytes = format!("{head}abc\r\n--x--\r\n");
    let summary = multipart(bytes.as_bytes(), "multipart/form-data; boundary=\"x\"", "dev").unwrap();
    assert_eq!(summary, json!({
        "multipart":true, "head":head, "len":bytes.len(), "file_len":3,
        "sha1":"a9993e364706816aba3e25717850c26c9cd0d89d"
    }));
    assert!(multipart(bytes.as_bytes(), "multipart/form-data; boundary=bad", "dev").is_none());
}

#[test]
fn http_scope_is_request_local_and_restored_on_error() {
    let f = Fixture::new("scope");
    let a = Request::new("GET", "local.test", "/", vec![]);
    let b = Request::new("GET", "local.test", "/", vec![]);
    assert!(Trace::current(&a).is_none());
    let result = f.1.dispatch(&a, |req| {
        assert!(Trace::current(req).is_some());
        assert!(Trace::current(&b).is_none());
        f.1.dispatch(&b, |other| {
            assert!(Trace::current(other).is_some());
            assert!(Trace::current(req).is_none());
            Ok(Response { status: 204, headers: vec![], body: vec![] })
        })?;
        assert!(Trace::current(req).is_some());
        Err(crate::Error::HttpStatus(404))
    });
    assert_eq!(result.err(), Some(crate::Error::HttpStatus(404)));
    assert!(Trace::current(&a).is_none());
    assert_eq!(fs::metadata(&f.0).unwrap().len(), 0);
}

#[test]
fn http_tick_bodies_stay_out_of_traces() {
    let f = Fixture::new("http-tick");
    for path in ["/talk/friends/sync?since=0", "/win_qt/friends/diff.json", "/talk/account/more_settings?since=0", "/ping"] {
        let req = Request::new("POST", "local.test", path, vec![]);
        assert_eq!(f.1.body(&req, b"friend_ids=%5B42%5D", false)["masked"], true);
        assert_eq!(f.1.body(&req, br#"{"friends":[{"userId":42}]}"#, true)["masked"], true);
    }
}
