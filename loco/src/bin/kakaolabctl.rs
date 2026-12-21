//! Local IPC only. The CLI never needs the session file.
use loco::local::{check_socket, runtime_dir};
use serde_json::{json, Value};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const USAGE: &str = "usage: kakaolabctl status|chats|watch|history CHAT [1..100]|inspect CHAT LOG|send CHAT TEXT|send-raw CHAT JSON|reply CHAT LOG TEXT|react CHAT LOG ITEM|unreact CHAT LOG ITEM|member-type CHAT USER 2|4|kick CHAT USER|unkick CHAT KID";

fn socket() -> Result<PathBuf> {
    let dir = runtime_dir()?;
    if let Some(value) = env::var_os("KAKAOLAB_USER_ID") {
        let id = positive(value.to_str().ok_or("invalid KAKAOLAB_USER_ID")?)?;
        return Ok(dir.join(format!("{id}.sock")));
    }
    let mut path = None;
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if p.extension().is_some_and(|ext| ext == "sock") {
            if path.is_some() { return Err("multiple sockets, set KAKAOLAB_USER_ID".into()); }
            path = Some(p);
        }
    }
    path.ok_or_else(|| "no daemon socket found".into())
}

fn positive(s: &str) -> Result<i64> {
    s.parse().ok().filter(|&n| n > 0).ok_or_else(|| USAGE.into())
}

fn request(args: &[String]) -> Result<Value> {
    let Some((cmd, rest)) = args.split_first() else { return Err(USAGE.into()) };
    let (cmd, args) = match (cmd.as_str(), rest) {
        (name @ ("status" | "chats"), []) => (name, json!({})),
        ("watch", []) => ("subscribe", json!({})),
        ("history", [chat, n @ ..]) if n.len() <= 1 => {
            let limit = n.first().map(|s| positive(s)).transpose()?.unwrap_or(20);
            if limit > 100 { return Err(USAGE.into()); }
            ("history", json!({ "chat_id": positive(chat)?, "limit": limit }))
        }
        ("inspect", [chat, log]) => ("inspect", json!({ "chat_id": positive(chat)?, "log_id": positive(log)? })),
        ("kick", [chat, user]) => ("kick", json!({ "chat_id": positive(chat)?, "user_id": positive(user)? })),
        ("unkick", [chat, kid]) => ("unkick", json!({ "chat_id": positive(chat)?, "kid": positive(kid)? })),
        ("member-type", [chat, user, mt]) => ("set_member_type", json!({ "chat_id": positive(chat)?, "user_id": positive(user)?,
            "member_type": match mt.as_str() { "2" => 2, "4" => 4, _ => return Err(USAGE.into()) } })),
        ("send", [chat, text]) => ("send", json!({ "chat_id": positive(chat)?, "text": text })),
        ("send-raw", [chat, spec]) => {
            let mut args: Value = serde_json::from_str(spec)?;
            let fields = args.as_object_mut().ok_or(USAGE)?;
            if fields.insert("chat_id".into(), positive(chat)?.into()).is_some() {
                return Err(USAGE.into());
            }
            ("send_raw", args)
        }
        ("reply", [chat, log, text]) => ("reply", json!({ "chat_id": positive(chat)?, "log_id": positive(log)?, "text": text })),
        (name @ ("react" | "unreact"), [chat, log, item]) => (name, json!({ "chat_id": positive(chat)?, "log_id": positive(log)?, "item": item })),
        _ => return Err(USAGE.into()),
    };
    Ok(json!({ "id": 1, "cmd": cmd, "args": args }))
}

fn exchange(reader: impl std::io::Read, mut writer: impl Write, request: Value, mut out: impl Write) -> Result<()> {
    writeln!(writer, "{request}")?;
    let mut lines = BufReader::new(reader).lines();
    let first = lines.next().ok_or("daemon disconnected")??;
    let response: Value = serde_json::from_str(&first)?;
    if response["id"] != 1 || response["ok"] != true {
        return Err(response["error"].to_string().into());
    }
    if request["cmd"] == "inspect" {
        writeln!(out, "{:#}", response["result"])?;
        return Ok(());
    }
    if request["cmd"] != "subscribe" {
        writeln!(out, "{}", response["result"])?;
        return Ok(());
    }
    for line in lines {
        let line = line?;
        let event: Value = serde_json::from_str(&line)?;
        writeln!(out, "{event}")?;
        if event["event"] == "error" || event["state"] == "stopped" {
            return Err("subscription ended".into());
        }
    }
    Err("daemon disconnected".into())
}

fn run() -> Result<()> {
    let req = request(&env::args().skip(1).collect::<Vec<_>>())?;
    let path = socket()?;
    check_socket(&path)?;
    let stream = UnixStream::connect(path)?;
    exchange(&stream, &stream, req, std::io::stdout().lock())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("{e}"); ExitCode::FAILURE }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_and_limits() {
        let parse = |args: &[&str]| request(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(parse(&["watch"]).unwrap()["cmd"], "subscribe");
        assert_eq!(parse(&["inspect", "7", "8"]).unwrap(), json!({"id":1,"cmd":"inspect","args":{"chat_id":7,"log_id":8}}));
        assert!(parse(&["inspect", "7", "0"]).is_err());
        assert_eq!(parse(&["reply", "7", "8", "a\nb"]).unwrap()["args"], json!({ "chat_id": 7, "log_id": 8, "text": "a\nb" }));
        assert!(parse(&["history", "7", "101"]).is_err());
        assert!(parse(&["send", "-1", "oops"]).is_err());
        assert_eq!(parse(&["send-raw", "7", r#"{"type":1,"msg":"a  b","extra":{"x":1}}"#]).unwrap(),
            json!({"id":1,"cmd":"send_raw","args":{"chat_id":7,"type":1,"msg":"a  b","extra":{"x":1}}}));
        for spec in ["[", "[]", r#"{"chat_id":9,"type":1}"#] {
            assert!(parse(&["send-raw", "7", spec]).is_err());
        }
        assert_eq!(parse(&["unreact", "7", "8", "1_2"]).unwrap()["args"]["item"], "1_2");
        for (mt, value) in [("2", 2), ("4", 4)] {
            assert_eq!(parse(&["member-type", "7", "8", mt]).unwrap(),
                json!({"id":1,"cmd":"set_member_type","args":{"chat_id":7,"user_id":8,"member_type":value}}));
        }
        for mt in ["0", "1", "3", "5", "host"] {
            assert!(parse(&["member-type", "7", "8", mt]).is_err());
        }
        assert_eq!(parse(&["kick", "7", "8"]).unwrap(), json!({"id":1,"cmd":"kick","args":{"chat_id":7,"user_id":8}}));
        assert_eq!(parse(&["unkick", "7", "8"]).unwrap(), json!({"id":1,"cmd":"unkick","args":{"chat_id":7,"kid":8}}));
        assert!(parse(&["member-type", "7", "0", "4"]).is_err());
        assert!(parse(&["kick", "7", "-1"]).is_err());
        assert!(parse(&["unkick", "7", "0"]).is_err());
    }

    #[test]
    fn replies_and_stream_errors() {
        for (cmd, reply, ok, expected) in [
            ("chats", "{\"id\":1,\"ok\":true,\"result\":[7]}\n", true, "[7]\n"),
            ("inspect", r#"{"id":1,"ok":true,"result":{"attachment":{"k":"local"}}}"#, true,
                "{\n  \"attachment\": {\n    \"k\": \"local\"\n  }\n}\n"),
            ("send", "{\"id\":1,\"ok\":false,\"error\":{\"code\":\"offline\"}}\n", false, ""),
            ("subscribe", "{\"id\":1,\"ok\":true}\n{\"event\":\"message\"}\n{\"event\":\"error\"}\n", false, "{\"event\":\"message\"}\n{\"event\":\"error\"}\n")
        ] {
            let mut sent = vec![];
            let mut out = vec![];
            assert_eq!(exchange(reply.as_bytes(), &mut sent, json!({ "cmd": cmd }), &mut out).is_ok(), ok);
            assert_eq!(out, expected.as_bytes());
        }
    }
}
