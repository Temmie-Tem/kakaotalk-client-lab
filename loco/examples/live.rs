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
use loco::transport::TransportConfig;
use loco::winqt::{display_text, display_url, validate_text, CallKind, EmoticonSpec, Push};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

enum Mode {
    Renew,
    Listen(Duration, Option<i64>),
    Send(i64, String),
    Photos(i64, Vec<PathBuf>),
    File(i64, PathBuf),
    Reply(i64, i64, String),
    Forward(i64, i64, i64),
    Edit(i64, i64, String),
    Delete(i64, i64),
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
    match args {
        [flag, path] if flag == "--send-file" && media_path(path) => {
            Ok(Mode::File(configured_chat()?, path.into()))
        }
        [flag, ..] if flag == "--send-photo" && args.chunks(2).all(|pair| {
            matches!(pair, [key, path] if key == "--send-photo" && media_path(path))
        }) => {
            Ok(Mode::Photos(configured_chat()?, args.as_chunks::<2>().0.iter().map(|p| PathBuf::from(&p[1])).collect()))
        }
        [flag] if flag == "--renew" => Ok(Mode::Renew),
        [] => Ok(Mode::Listen(Duration::from_secs(180), None)),
        [flag, secs] if flag == "--listen" => Ok(Mode::Listen(seconds(secs)?, None)),
        [a, x, b, y] if a == "--listen" && b == "--open" => {
            Ok(Mode::Listen(seconds(x)?, Some(chat_id(y)?)))
        }
        [a, x, b, y] if a == "--open" && b == "--listen" => {
            Ok(Mode::Listen(seconds(y)?, Some(chat_id(x)?)))
        }
        [flag, chat, text] if flag == "--send" => {
            validate_text(text)?;
            Ok(Mode::Send(chat_id(chat)?, text.clone()))
        }
        [flag, chat, log, text] if flag == "--reply" => {
            validate_text(text)?;
            Ok(Mode::Reply(chat_id(chat)?, log_id(log)?, text.clone()))
        }
        [flag, chat, log, text] if flag == "--edit" => {
            validate_text(text)?;
            Ok(Mode::Edit(chat_id(chat)?, log_id(log)?, text.clone()))
        }
        [flag, chat, log] if flag == "--delete" => {
            Ok(Mode::Delete(chat_id(chat)?, log_id(log)?))
        }
        [flag, from, log, to] if flag == "--forward" => {
            Ok(Mode::Forward(chat_id(from)?, log_id(log)?, chat_id(to)?))
        }
        [flag, chat, path, text @ ..]
            if flag == "--emoticon" && !path.trim().is_empty() && text.len() <= 1 =>
        {
            Ok(Mode::Emoticon(chat_id(chat)?, path.clone(), text.first().cloned()))
        }
        _ => Err(concat!(
            "usage: live [--renew | --listen <secs> [--open <chat_id>] | --send <chat_id> <text> | ",
            "--reply <chat_id> <log_id> <text> | --forward <from_chat_id> <log_id> <to_chat_id> | ",
            "--edit <chat_id> <log_id> <text> | --delete <chat_id> <log_id> | ",
            "--send-photo <path> [--send-photo <path> ...] | --send-file <path> | ",
            "--emoticon <chat_id> <path> [text]]\n",
            "Media sends require KAKAOLAB_CHAT_ID. Share text (1) or photos (2). Edit or delete only your own cached messages. ",
            "Send only owned 360x360 type-20 emoticons. Large emoticons are receive-only.\n",
            "Optional KAKAOLAB_TRACE=<path> appends private JSONL (messages, IDs and URLs). Never commit it.\n",
            "Local debugging only (the proxy may see credentials and messages):\n",
            "  KAKAOLAB_PROXY=host:port  HTTP CONNECT via 127.0.0.1, [::1] or localhost\n",
            "  KAKAOLAB_PROXY_LOCO=1     also tunnel LOCO via that proxy (default off)\n",
            "  KAKAOLAB_CA=<path>        add trusted PEM roots to WebPKI for all TLS"
        ).into()),
    }
}

fn show_members(state: &SyncState, tag: &str, feed: loco::winqt::MemberFeed) {
    let chat = feed.chat_log.chat_id;
    for member in feed.members {
        let name = state.nickname(chat, member.user_id).unwrap_or(&member.nickname);
        let role = member.mt.map(|mt| format!(" mt={mt}")).unwrap_or_default();
        println!("{tag} chat_id={chat} {} ({}){role}",
            display_text(name).escape_debug(), member.user_id);
    }
}

fn run(session: &mut Session, mode: Mode, path: &Path, user: i64) -> Result<()> {
    let (listen, open) = match mode {
        Mode::Renew => unreachable!("renewal is HTTP only"),
        Mode::Photos(chat, paths) => {
            let reply = session.send_photos(chat, &paths)?;
            println!("WRITEMEDIA logId={}", reply.log_id);
            return Ok(());
        }
        Mode::File(chat, path) => {
            let reply = session.send_file(chat, path)?;
            println!("WRITEMEDIA logId={}", reply.log_id);
            return Ok(());
        }
        Mode::Send(id, text) => {
            let reply = session.send_text(id, &text)?;
            println!("{reply:?}");
            return Ok(());
        }
        Mode::Reply(id, log, text) => {
            let source = session.reply_source(id, log).cloned().ok_or_else(|| {
                format!("no quotable log {log} in the recent cache for chat {id}")
            })?;
            let reply = session.send_reply(id, &source, &text, None)?;
            println!("{reply:?}");
            return Ok(());
        }
        Mode::Edit(chat, log, text) => {
            let reply = session.edit(chat, log, &text)?;
            println!("MODIFYMSG chat_id={chat} log_id={log} revision={}", reply.modified_chat_log.revision);
            return Ok(());
        }
        Mode::Delete(chat, log) => {
            session.delete(chat, log)?;
            println!("DELETEMSG chat_id={chat} log_id={log}");
            return Ok(());
        }
        Mode::Forward(from, log, to) => {
            let source = session.forward_source(from, log).cloned().ok_or_else(|| {
                format!("no log {log} in the recent cache for chat {from}")
            })?;
            let log_id = session.forward(to, &source)?;
            let method = if source.kind == 1 { "WRITE" } else { "FORWARD" };
            println!("{method} chat_id={to} log_id={log_id}");
            return Ok(());
        }
        Mode::Emoticon(id, path, text) => {
            let spec = EmoticonSpec::new(path);
            let reply = session.send_emoticon(id, &spec, text.as_deref())?;
            println!("{reply:?}");
            return Ok(());
        }
        Mode::Listen(duration, open) => (duration, open),
    };
    if let Some(id) = open {
        session.open_room(id)?;
        state::save(path, user, session.sync_state())?;
    }
    let end = Instant::now().checked_add(listen).ok_or("invalid seconds")?;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match session.next_event(left)? {
            None => break,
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
            Some(Push::Reactions { chat_id, log_id, revision, reactions, mine, .. }) => {
                let labels = reactions.iter().map(|rx| {
                    let label = display_text(rx.alt.as_deref().unwrap_or(&rx.item));
                    format!("{} ×{}", label.escape_debug(), rx.count)
                }).collect::<Vec<_>>();
                let own = mine.map_or(String::new(), |items| format!(" mine={}", items.len()));
                println!("[reaction] chat_id={chat_id} log_id={log_id} r{revision} [{}]{own}", labels.join(", "));
            }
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
    let user = cfg.user_id;
    let state_path = state::path_for(&path);
    cfg.sync_state = state::load(&state_path, user)?;
    // Reject invalid cached targets before CHECKIN. Session checks again after login.
    let recent = &cfg.sync_state.recent_logs;
    match mode {
        Mode::Forward(chat, log, _) => {
            recent.get(chat, log).ok_or(loco::Error::MissingLog { chat, log })?.validate_forward()?;
        }
        Mode::Edit(chat, log, ref text) => {
            recent.editable(user, chat, log, text)?;
        }
        Mode::Delete(chat, log) => {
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
    let result = run(&mut session, mode, &state_path, user);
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
mod tests {
    use super::*;

    #[test]
    fn one_media_action_for_configured_chat_only() {
        let parse = |args: &[&str]| parse_mode(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), || Ok(77));
        assert!(matches!(parse(&["--send-photo","a","--send-photo","b"]), Ok(Mode::Photos(77, paths))
            if paths == [PathBuf::from("a"),PathBuf::from("b")]));
        assert!(matches!(parse(&["--send-file","f"]), Ok(Mode::File(77,_))));
        for args in [
            &["--send-file","f","--send-photo","a"][..], &["--send-photo","a","--send-file","f"],
            &["--send-file","99","path"], &["--send-photo"], &["--send-photo","--renew"],
            &["--send-file","f","--send-file","g"], &["--send-photo","a","--listen","5"],
        ] { assert!(parse(args).is_err()); }
        assert!(parse_mode(&["--send-file".into(),"f".into()], || Err("no chat".into())).is_err());
    }
}
