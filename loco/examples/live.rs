//! Opt-in client for an authorized account. Never log session data.

#[path = "live/state.rs"]
mod state;

use std::env;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use loco::bson::Value;
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig, SyncState};
use loco::transport::{TimedStream, TransportConfig};
use loco::winqt::{display_text, display_url, validate_reaction_item, validate_text, CallKind, EmoticonSpec, Push};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Mode {
    Renew,
    Listen(Duration, Option<i64>),
    Action(Option<Duration>, Action),
}

#[cfg_attr(test, derive(Debug, PartialEq))]
enum Action {
    Send(i64, String),
    Photos(i64, Vec<PathBuf>),
    File(i64, PathBuf),
    Reply(i64, i64, String),
    Forward(i64, i64, i64),
    Edit(i64, i64, String),
    Delete(i64, i64),
    Reaction { chat: i64, log: i64, item: String, add: bool },
    Emoticon(i64, String, Option<String>),
}

fn chat_id(value: &str) -> Result<i64> {
    value.parse().ok().filter(|&n| n > 0).ok_or_else(|| "invalid chat_id".into())
}

fn mode() -> Result<Mode> {
    let args: Vec<_> = env::args().skip(1).collect();
    parse_mode(&args, || {
        chat_id(&env::var("KAKAOLAB_CHAT_ID").map_err(|_| "KAKAOLAB_CHAT_ID is unset")?)
    })
}

fn parse_mode(args: &[String], configured_chat: impl FnOnce() -> Result<i64>) -> Result<Mode> {
    let media_path = |s: &str| !s.trim().is_empty() && !s.starts_with("--");
    let seconds = |s: &str| s.parse().map(Duration::from_secs).map_err(|_| "invalid seconds");
    let log_id = |s: &str| s.parse().ok().filter(|&n| n > 0).ok_or("invalid log_id");
    let (wait, args) = match args {
        [flag] if flag == "--renew" => return Ok(Mode::Renew),
        [] => return Ok(Mode::Listen(Duration::from_secs(180), None)),
        [flag, secs] if flag == "--listen" => return Ok(Mode::Listen(seconds(secs)?, None)),
        [a, x, b, y] if a == "--listen" && b == "--open" => {
            return Ok(Mode::Listen(seconds(x)?, Some(chat_id(y)?)));
        }
        [a, x, b, y] if a == "--open" && b == "--listen" => {
            return Ok(Mode::Listen(seconds(y)?, Some(chat_id(x)?)));
        }
        [flag, secs, rest @ ..] if flag == "--wait" => {
            let secs = secs.parse::<u64>().ok().filter(|n| (1..=1800).contains(n)).ok_or(USAGE)?;
            (Some(Duration::from_secs(secs)), rest)
        }
        _ => (None, args),
    };
    let action = match args {
        [flag, path] if flag == "--send-file" && media_path(path) => {
            Action::File(configured_chat()?, path.into())
        }
        [flag, ..] if flag == "--send-photo" && args.chunks(2).all(|pair| {
            matches!(pair, [key, path] if key == "--send-photo" && media_path(path))
        }) => {
            Action::Photos(configured_chat()?, args.as_chunks::<2>().0.iter().map(|p| PathBuf::from(&p[1])).collect())
        }
        [flag, chat, text] if flag == "--send" => {
            validate_text(text)?;
            Action::Send(chat_id(chat)?, text.clone())
        }
        [flag, chat, log, text] if flag == "--reply" => {
            validate_text(text)?;
            Action::Reply(chat_id(chat)?, log_id(log)?, text.clone())
        }
        [flag, chat, log, text] if flag == "--edit" => {
            validate_text(text)?;
            Action::Edit(chat_id(chat)?, log_id(log)?, text.clone())
        }
        [flag, chat, log] if flag == "--delete" => {
            Action::Delete(chat_id(chat)?, log_id(log)?)
        }
        [flag, chat, log, item] if flag == "--react" || flag == "--unreact" => {
            validate_reaction_item(item)?;
            Action::Reaction {
                chat: chat_id(chat)?, log: log_id(log)?, item: item.clone(), add: flag == "--react",
            }
        }
        [flag, from, log, to] if flag == "--forward" => {
            Action::Forward(chat_id(from)?, log_id(log)?, chat_id(to)?)
        }
        [flag, chat, path, text @ ..]
            if flag == "--emoticon" && !path.trim().is_empty() && text.len() <= 1 =>
        {
            Action::Emoticon(chat_id(chat)?, path.clone(), text.first().cloned())
        }
        _ => return Err(USAGE.into()),
    };
    Ok(Mode::Action(wait, action))
}

const USAGE: &str = concat!(
    "usage: live [--renew | --listen <secs> [--open <chat_id>]]\n",
    "       live [--wait <secs>] <action>\n",
    "--wait listens for 1..=1800 seconds after login before one action.\n",
    "Actions: --send <chat_id> <text> | ",
    "--reply <chat_id> <log_id> <text> | --forward <from_chat_id> <log_id> <to_chat_id> | ",
    "--edit <chat_id> <log_id> <text> | --delete <chat_id> <log_id> | ",
    "--react <chat_id> <log_id> <item> | --unreact <chat_id> <log_id> <item> | ",
    "--send-photo <path> [--send-photo <path> ...] | --send-file <path> | ",
    "--emoticon <chat_id> <path> [text]\n",
    "Reaction items use digits_digits. Observed items include 1200509_029 사랑 and 1200509_037 체크.\n",
    "Media sends require KAKAOLAB_CHAT_ID. Share text (1) or photos (2). Edit or delete only your own cached messages. ",
    "Send only owned 360x360 type-20 emoticons. Large emoticons are receive-only.\n",
    "Experimental, independent and off by default (after LOGINLIST):\n",
    "  KAKAOLAB_PILSNER_ZERT=1   GET certificate status once\n",
    "  KAKAOLAB_PILSNER_LISTEN=1 keep /listen open alongside prepare\n",
    "Optional KAKAOLAB_TRACE=<path> appends private JSONL (messages, IDs and URLs). Never commit it.\n",
    "Local debugging only (the proxy may see credentials and messages):\n",
    "  KAKAOLAB_PROXY=host:port  HTTP CONNECT via 127.0.0.1, [::1] or localhost\n",
    "  KAKAOLAB_PROXY_LOCO=1     also tunnel LOCO via that proxy (default off)\n",
    "  KAKAOLAB_CA=<path>        add trusted PEM roots to WebPKI for all TLS"
);

fn show_members(state: &SyncState, tag: &str, feed: loco::winqt::MemberFeed) {
    let chat = feed.chat_log.chat_id;
    for member in feed.members {
        let name = state.nickname(chat, member.user_id).unwrap_or(&member.nickname);
        let role = member.mt.map(|mt| format!(" mt={mt}")).unwrap_or_default();
        println!("{tag} chat_id={chat} {} ({}){role}",
            display_text(name).escape_debug(), member.user_id);
    }
}

fn run<S: TimedStream>(session: &mut Session<S>, mode: Mode, path: &Path, user: i64) -> Result<()> {
    let (wait, action) = match mode {
        Mode::Renew => unreachable!("renewal is HTTP only"),
        Mode::Listen(duration, open) => return listen(session, duration, open, path, user),
        Mode::Action(wait, action) => (wait, action),
    };
    if let Some(duration) = wait {
        listen(session, duration, None, path, user)?;
    }
    match action {
        Action::Photos(chat, paths) => {
            let reply = session.send_photos(chat, &paths)?;
            println!("WRITEMEDIA logId={}", reply.log_id);
        }
        Action::File(chat, path) => {
            let reply = session.send_file(chat, path)?;
            println!("WRITEMEDIA logId={}", reply.log_id);
        }
        Action::Send(id, text) => {
            let reply = session.send_text(id, &text)?;
            println!("{reply:?}");
        }
        Action::Reply(id, log, text) => {
            let source = session.reply_source(id, log).cloned().ok_or_else(|| {
                format!("no quotable log {log} in the recent cache for chat {id}")
            })?;
            let reply = session.send_reply(id, &source, &text, None)?;
            println!("{reply:?}");
        }
        Action::Edit(chat, log, text) => {
            let reply = session.edit(chat, log, &text)?;
            println!("MODIFYMSG chat_id={chat} log_id={log} revision={}", reply.modified_chat_log.revision);
        }
        Action::Delete(chat, log) => {
            session.delete(chat, log)?;
            println!("DELETEMSG chat_id={chat} log_id={log}");
        }
        Action::Reaction { chat, log, item, add } => {
            let snapshot = if add {
                session.add_reaction(chat, log, &item)?
            } else {
                session.remove_reaction(chat, log, &item)?
            };
            println!("PILSNER rx/do HTTP 200 status=0");
            if let Some(push) = snapshot { show_reaction(push); }
        }
        Action::Forward(from, log, to) => {
            let source = session.forward_source(from, log).cloned().ok_or_else(|| {
                format!("no log {log} in the recent cache for chat {from}")
            })?;
            let log_id = session.forward(to, &source)?;
            let method = if source.kind == 1 { "WRITE" } else { "FORWARD" };
            println!("{method} chat_id={to} log_id={log_id}");
        }
        Action::Emoticon(id, path, text) => {
            let spec = EmoticonSpec::new(path);
            let reply = session.send_emoticon(id, &spec, text.as_deref())?;
            println!("{reply:?}");
        }
    }
    Ok(())
}

fn show_reaction(push: Push) {
    if let Push::Reactions { chat_id, log_id, revision, reactions, mine, .. } = push {
        let labels = reactions.iter().map(|rx| {
            let label = display_text(rx.alt.as_deref().unwrap_or(&rx.item));
            format!("{} ×{}", label.escape_debug(), rx.count)
        }).collect::<Vec<_>>();
        let own = mine.map_or(String::new(), |items| format!(" mine={}", items.len()));
        println!("[reaction] chat_id={chat_id} log_id={log_id} r{revision} [{}]{own}", labels.join(", "));
    }
}

fn show_pilsner(frame: loco::winqt::PilsnerFrame) {
    println!("PILSNER {} {} ({} bytes)", frame.topic.escape_debug(),
        frame.content_type.escape_debug(), frame.payload.len());
}

fn listen<S: TimedStream>(
    session: &mut Session<S>, duration: Duration, open: Option<i64>, path: &Path, user: i64,
) -> Result<()> {
    if let Some(id) = open {
        session.open_room(id)?;
        state::save(path, user, session.sync_state())?;
    }
    let end = Instant::now().checked_add(duration).ok_or("invalid seconds")?;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match session.next_event(left)? {
            None => break,
            Some(Push::Pilsner(frame)) => {
                show_pilsner(frame);
                continue;
            }
            Some(Push::Msg(msg)) => {
                if let Some(name) = session.sync_state().nickname(msg.chat_id, msg.chat_log.author_id) {
                    print!("[{}] ", display_text(name).escape_debug());
                }
                if msg.push_alert == Some(false) {
                    print!("(no alert) ");
                }
                if let Some(parent) = msg.chat_log.thread_id {
                    print!("[comment→{parent}] ");
                }
                if msg.chat_log.is_bot_message() {
                    print!("[bot msg] ");
                }
                let shared = if msg.chat_log.is_forwarded() { "[shared] " } else { "" };
                if session.sync_state().is_hidden(msg.chat_id, msg.log_id) {
                    println!("(관리자가 가린 메시지)");
                } else if msg.chat_log.kind == 51 {
                    // Even malformed or unknown events must never print the raw JSON.
                    let notice = match msg.chat_log.call_event().map(|event| event.kind) {
                        Some(CallKind::Invite) => "invite",
                        Some(CallKind::Canceled) => "canceled",
                        _ => "notice",
                    };
                    println!("{shared}MSG chat_id={} voice call {notice}", msg.chat_id);
                } else if let Some(attachment) = msg.chat_log.parsed_attachment() {
                    println!("{shared}MSG chat_id={} author_id={} type={} {}",
                        msg.chat_id, msg.chat_log.author_id, msg.chat_log.kind,
                        attachment.summary().escape_debug());
                } else if msg.chat_log.kind == 52 {
                    println!("[보이스룸] chat_id={}", msg.chat_id);
                } else if let Some(reply) = msg.chat_log.reply() {
                    println!(
                        "{shared}MSG chat_id={} reply to {}: {}",
                        msg.chat_id, reply.src_log_id, display_text(&msg.chat_log.message).escape_debug()
                    );
                } else {
                    println!(
                        "{shared}MSG chat_id={} author_id={} type={} message={:?}",
                        msg.chat_id, msg.chat_log.author_id, msg.chat_log.kind, display_text(&msg.chat_log.message)
                    );
                }
            }
            Some(Push::Hidden(feed)) => {
                for info in feed.chat_log_infos {
                    if session.sync_state().is_hidden(feed.chat_log.chat_id, info.log_id) {
                        println!("MSG chat_id={} log_id={} (관리자가 가린 메시지)",
                            feed.chat_log.chat_id, info.log_id);
                    }
                }
            }
            Some(Push::SyncLinkUp(link) | Push::LinkUpdated(link)) => {
                println!("[link] li={} name={:?} desc={:?}", link.link_id,
                    display_text(&link.name), display_text(link.description.as_deref().unwrap_or_default()));
            }
            Some(Push::SyncMemType(change)) => show_members(session.sync_state(), "[role]", change.feed),
            Some(Push::Kicked(feed)) => show_members(session.sync_state(), "[kicked]", feed),
            Some(Push::StaffOnlyTalk { chat_id, event_type, .. }) => {
                println!("[staff-only talk] chat_id={chat_id} event={event_type}");
            }
            Some(Push::VoiceRoom { chat_id, meta, .. }) => {
                use loco::winqt::VoiceRoomMeta;
                match meta {
                    VoiceRoomMeta::State { liveon, title, .. } => {
                        println!("[보이스룸] chat_id={chat_id} live={liveon} {:?}", display_text(&title));
                    }
                    VoiceRoomMeta::Count(n) => println!("[보이스룸] chat_id={chat_id} count={n}"),
                }
            }
            Some(Push::SyncLinkPf(profile)) => {
                let user = profile.olu.member;
                println!("[profile] chat_id={} {} ({})", profile.chat_id,
                    display_text(&user.nickname).escape_debug(), user.user_id);
            }
            Some(push @ Push::Reactions { .. }) => show_reaction(push),
            Some(Push::Bots { chat_id, bots, revision, .. }) => {
                println!("[bots] chat_id={chat_id} r{revision} count={}", bots.len());
            }
            Some(Push::BotChanged { chat_id, added, bot, by, .. }) => {
                let tag = if added { "[bot+]" } else { "[bot-]" };
                println!("{tag} chat_id={chat_id} {} ({}) by {} ({})",
                    display_text(&bot.nick).escape_debug(), bot.user_id,
                    display_text(&by.nick).escape_debug(), by.user_id);
            }
            Some(Push::Notice { chat_id, log_id, web_link }) => {
                println!("[notice] chat_id={chat_id} log_id={log_id} {}", display_url(&web_link).escape_debug());
            }
            Some(Push::Feed { chat_id, log_id, feed_type }) => {
                println!("[feed] chat_id={chat_id} log_id={log_id} type={feed_type}");
            }
            Some(Push::ChatMeta { chat_id, metas }) => {
                for meta in metas {
                    println!("[meta] chat_id={chat_id} {}", meta.summary().escape_debug());
                }
                continue;
            }
            Some(Push::SyncModMsg(edit)) => {
                let log = edit.modified_chat_log;
                if session.sync_state().is_hidden(log.chat_id, log.log_id) {
                    println!("(관리자가 가린 메시지)");
                } else if edit.feed.feed_type == 25 && !matches!(log.kind, 51 | 52) {
                    println!("[edited r{}] {}", log.revision, display_text(&log.message).escape_debug());
                }
            }
            Some(Push::SyncDlMsg(delete)) => {
                if delete.feed.feed_type == 14 {
                    println!("[deleted {}]", delete.feed.log_id);
                }
            }
            Some(Push::SelfDecUnread(read)) => {
                println!("push DECUNREAD (own device) chat_id={}", read.chat_id);
            }
            Some(Push::DecUnread(_)) => {
                println!("push DECUNREAD");
                continue;
            }
            Some(Push::SyncAction(action)) => {
                let name = session.sync_state().nickname(action.chat_id, action.user_id).unwrap_or("");
                let tag = if action.kind == 1 { "[typing]" } else { "[activity]" };
                println!("{tag} chat_id={} {} ({}) type={}", action.chat_id,
                    display_text(name).escape_debug(), action.user_id, action.kind);
                continue;
            }
            Some(Push::MemberJoined(f)) => show_members(session.sync_state(), "[join]", f),
            Some(Push::MemberLeft(f)) => show_members(session.sync_state(), "[leave]", f),
            Some(Push::MemberKicked(f)) => show_members(session.sync_state(), "[kick]", f),
            Some(Push::MemberTypeChanged(f)) => show_members(session.sync_state(), "[role]", f),
            // Session stops on KICKOUT or CHANGESVR, even during a request.
            Some(Push::Other { method, .. }) => {
                println!("push {method}");
                continue;
            }
        }
        state::save(path, user, session.sync_state())?;
    }
    if let Some(id) = open {
        session.close_room(id);
    }
    println!("listen window over");
    Ok(())
}

fn live() -> Result<()> {
    let mode = mode()?;
    let proxy = env::var_os("KAKAOLAB_PROXY");
    let proxy = proxy.as_deref().map(|s| s.to_str().ok_or(loco::Error::InvalidProxy)).transpose()?;
    let proxy_loco = match env::var("KAKAOLAB_PROXY_LOCO").as_deref() {
        Ok("1") => true,
        Ok("0") | Err(env::VarError::NotPresent) => false,
        _ => return Err("KAKAOLAB_PROXY_LOCO must be 0 or 1".into()),
    };
    let ca = env::var_os("KAKAOLAB_CA");
    let transport = TransportConfig::new(proxy, proxy_loco, ca.as_deref().map(Path::new))?;
    let path = PathBuf::from(env::var_os("KAKAOLAB_SESSION").ok_or("KAKAOLAB_SESSION is unset")?);
    let mut cfg = SessionConfig::from_file(WIN_QT, &path)?;
    if proxy.is_some() || ca.is_some() {
        cfg.set_transport(transport);
    }
    if let Some(path) = env::var_os("KAKAOLAB_TRACE") {
        cfg.enable_trace(Path::new(&path))?;
    }
    if matches!(mode, Mode::Renew) {
        let rotated = cfg.renew_token()?;
        println!("renewed=true refresh_rotated={rotated}");
        return Ok(());
    }
    cfg.pilsner_zert = env::var("KAKAOLAB_PILSNER_ZERT").as_deref() == Ok("1");
    cfg.pilsner_listen = env::var("KAKAOLAB_PILSNER_LISTEN").as_deref() == Ok("1");
    let user = cfg.user_id;
    let state_path = state::path_for(&path);
    cfg.sync_state = state::load(&state_path, user)?;
    // Reject invalid cached targets before CHECKIN. Session checks again after login.
    let recent = &cfg.sync_state.recent_logs;
    match mode {
        Mode::Action(_, Action::Forward(chat, log, _)) => {
            recent.get(chat, log).ok_or(loco::Error::MissingLog { chat, log })?.validate_forward()?;
        }
        Mode::Action(_, Action::Edit(chat, log, ref text)) => {
            recent.editable(user, chat, log, text)?;
        }
        Mode::Action(_, Action::Delete(chat, log)) => {
            recent.own_message(user, chat, log)?;
        }
        _ => (),
    }
    let (mut session, login) = Session::login(cfg)?;
    let Some(Value::Array(chats)) = login.get("chatDatas") else {
        return Err("missing LOGINLIST chatDatas".into());
    };
    println!("chat count: {}", chats.len());
    println!("SETST ok");
    state::save(&state_path, user, session.sync_state())?;
    session.drain_pilsner(show_pilsner);
    let result = run(&mut session, mode, &state_path, user);
    // An upload error can follow a successful prepare with interleaved events.
    session.drain_pilsner(show_pilsner);
    // Keep a confirmed WRITE cursor even if the subsequent receipt failed.
    let saved = state::save(&state_path, user, session.sync_state());
    result?;
    saved?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    match live() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;
#[cfg(test)]
#[path = "../tests/common/session.rs"]
mod harness;

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Mode> {
        parse_mode(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), || Ok(77))
    }

    #[test]
    fn wait_accepts_each_action_and_preserves_its_arguments() {
        for args in [
            &["--send", "7", "hello"][..],
            &["--reply", "7", "8", "answer"],
            &["--edit", "7", "8", "new"],
            &["--delete", "7", "8"],
            &["--react", "7", "8", "1200509_029"],
            &["--unreact", "7", "8", "1200509_037"],
            &["--forward", "7", "8", "9"],
            &["--emoticon", "7", "sticker"],
            &["--emoticon", "7", "sticker", "caption"],
            &["--send-photo", "a"],
            &["--send-photo", "a", "--send-photo", "b"],
            &["--send-file", "f"],
        ] {
            let Mode::Action(None, expected) = parse(args).unwrap() else { panic!("{args:?}") };
            for secs in [1, 270, 1800] {
                let value = secs.to_string();
                let input = [&["--wait", &value][..], args].concat();
                let Mode::Action(Some(wait), action) = parse(&input).unwrap() else { panic!("{input:?}") };
                assert_eq!(wait, Duration::from_secs(secs));
                assert_eq!(action, expected);
            }
        }
    }

    #[test]
    fn wait_requires_bounded_seconds_and_exactly_one_action() {
        for secs in ["", "-1", "0", "1801", "1.5", "abc", "18446744073709551616"] {
            assert!(matches!(parse(&["--wait", secs, "--send", "7", "hi"]), Err(e) if e.to_string() == USAGE));
        }
        for args in [
            &["--wait"][..],
            &["--wait", "1"],
            &["--wait", "1", "--renew"],
            &["--renew", "--wait", "1"],
            &["--wait", "1", "--listen", "5"],
            &["--listen", "5", "--wait", "1"],
            &["--wait", "1", "--listen", "5", "--open", "7"],
            &["--wait", "1", "--open", "7", "--listen", "5"],
            &["--wait", "1", "--wait", "2", "--send-file", "f"],
            &["--send", "7", "hi", "--wait", "1"],
            &["--wait", "1", "--send-photo", "a", "--send-file", "f"],
            &["--wait", "1", "--send", "7", "hi", "--delete", "7", "8"],
            &["--react", "7", "8", "1200509_029", "--unreact", "7", "8", "1200509_029"],
            &["--react", "7", "8", "1200509_"],
            &["--unreact", "7", "8", "1200509_037&add=1"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        assert!(matches!(parse(&[]), Ok(Mode::Listen(d, None)) if d.as_secs() == 180));
        assert!(matches!(parse(&["--renew"]), Ok(Mode::Renew)));
        assert!(matches!(parse(&["--listen", "1801", "--open", "7"]),
            Ok(Mode::Listen(d, Some(7))) if d.as_secs() == 1801));
    }

    #[test]
    fn wait_processes_a_push_before_replying_once() {
        use std::io::{Read, Write};
        use harness::{exchange, frame, request, run_session, status, Scenario};
        use loco::bson::Document;
        use loco::session::{Delays, MsgIdCounter};
        use loco::winqt::{self, ReplySource};
        use rustls::{ServerConnection, StreamOwned};

        #[derive(Clone)]
        struct WaitReply;

        impl Scenario for WaitReply {
            fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
                request(&mut s, 2, "LOGINLIST");
                let welcome = status(0).push("chatDatas", Value::Array(vec![]));
                let start = Instant::now();
                s.write_all(&frame(2, "LOGINLIST", welcome)).unwrap();

                // Only the listen phase can populate the cache before reply_source runs.
                let log = Document::new()
                    .push("authorId", Value::Int64(17))
                    .push("type", Value::Int32(1))
                    .push("message", Value::String("hello".into()));
                let msg = status(0)
                    .push("chatId", Value::Int64(7))
                    .push("logId", Value::Int64(80))
                    .push("chatLog", Value::Document(log));
                s.write_all(&frame(402, "MSG", msg)).unwrap();
                s.flush().unwrap();

                exchange(&mut s, 3, "CHATONROOM", winqt::chatonroom(7, 0));
                assert!(start.elapsed() >= Duration::from_secs(1));
                exchange(&mut s, 4, "NOTIREAD", winqt::notiread(7, 80));
                exchange(&mut s, 5, "ACTION", winqt::action(7, 1));
                let source = ReplySource { log_id: 80, user_id: 17, kind: 1, message: "hello".into() };
                assert_eq!(request(&mut s, 6, "WRITE"), winqt::write_reply(7, &source, "answer", None, 42));
                let ack = status(0)
                    .push("chatId", Value::Int64(7))
                    .push("logId", Value::Int64(81))
                    .push("sendAt", Value::Int32(101))
                    .push("msgId", Value::Int64(42));
                s.write_all(&frame(6, "WRITE", ack)).unwrap();
                exchange(&mut s, 7, "NOTIREAD", winqt::notiread(7, 81));
            }

            fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
                let mode = parse(&["--wait", "1", "--reply", "7", "80", "answer"]).unwrap();
                let dir = env::temp_dir().join(format!("loco-wait-{}", std::process::id()));
                std::fs::create_dir(&dir).unwrap();
                let path = dir.join("state");
                let result = run(session, mode, &path, 42);
                let saved = state::load(&path, 42);
                std::fs::remove_dir_all(dir).unwrap();
                result.unwrap();
                assert_eq!(saved.unwrap().last_log_id.get(&7), Some(&80));
            }
        }

        let mut cfg = SessionConfig::new(WIN_QT, 42, "test-device".into(), "test-token".into());
        cfg.post_login = false;
        cfg.delays = Delays::ZERO;
        cfg.sync_state.msg_id_counter = Some(MsgIdCounter::new(42).unwrap());
        let final_state = run_session(cfg, WaitReply);
        assert_eq!(final_state.last_log_id.get(&7), Some(&81));
    }

    #[test]
    fn one_media_action_for_configured_chat_only() {
        assert!(matches!(parse(&["--send-photo","a","--send-photo","b"]), Ok(Mode::Action(None, Action::Photos(77, paths)))
            if paths == [PathBuf::from("a"),PathBuf::from("b")]));
        assert!(matches!(parse(&["--send-file","f"]), Ok(Mode::Action(None, Action::File(77,_)))));
        for args in [
            &["--send-file","f","--send-photo","a"][..], &["--send-photo","a","--send-file","f"],
            &["--send-file","99","path"], &["--send-photo"], &["--send-photo","--renew"],
            &["--send-file","f","--send-file","g"], &["--send-photo","a","--listen","5"],
        ] { assert!(parse(args).is_err()); }
        assert!(parse_mode(&["--send-file".into(),"f".into()], || Err("no chat".into())).is_err());
    }
}
