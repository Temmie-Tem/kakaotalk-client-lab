use super::commands::{failure, inspect, parse, success, Command};
use loco::local::{check_socket, lock_file, runtime_dir};
use loco::session::SyncState;
use serde_json::{json, Value};
use std::fs::{self, File, Permissions};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_LINE: u64 = 65536;
const MAX_CLIENTS: usize = 32;
const EVENTS: usize = 64;

pub struct Job {
    pub id: u64,
    pub command: Command,
    pub reply: SyncSender<Value>,
}

struct Subscriber {
    send: SyncSender<Arc<str>>,
    dropped: Arc<AtomicBool>,
}

struct Subscription {
    events: Receiver<Arc<str>>,
    dropped: Arc<AtomicBool>,
}

struct Shared {
    state: Value,
    offline_cache: Arc<SyncState>,
    commands: Option<SyncSender<Job>>,
    subscribers: Vec<Subscriber>,
}

#[derive(Clone)]
pub struct Hub(Arc<Mutex<Shared>>);

impl Shared {
    fn publish(&mut self, event: &Value) {
        if self.subscribers.is_empty() { return; }
        let line: Arc<str> = event.to_string().into();
        self.subscribers.retain(|sub| match sub.send.try_send(line.clone()) {
            Err(TrySendError::Full(_)) => {
                sub.dropped.store(true, Ordering::Release);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
            Ok(()) => true,
        });
    }
}

impl Hub {
    pub fn new(state: Value) -> Self {
        Self(Arc::new(Mutex::new(Shared {
            state, offline_cache: Arc::default(), commands: None, subscribers: vec![],
        })))
    }

    pub fn cache_offline(&self, state: &SyncState) {
        let snapshot = Arc::new(state.clone());
        self.0.lock().unwrap().offline_cache = snapshot;
    }

    // Replace the whole queue at login. Requests must never cross sessions.
    pub fn transition(&self, state: Value, commands: Option<SyncSender<Job>>) {
        let mut guard = self.0.lock().unwrap();
        if commands.is_some() { guard.offline_cache = Arc::default(); }
        guard.commands = commands;
        guard.publish(&state);
        guard.state = state;
    }

    pub fn publish(&self, event: Value) {
        self.0.lock().unwrap().publish(&event);
    }

    fn subscribe(&self) -> Subscription {
        let mut guard = self.0.lock().unwrap();
        let (send, events) = mpsc::sync_channel(EVENTS);
        let dropped = Arc::new(AtomicBool::new(false));
        send.try_send(guard.state.to_string().into()).unwrap();
        guard.subscribers.push(Subscriber { send, dropped: dropped.clone() });
        Subscription { events, dropped }
    }

    fn dispatch(&self, id: u64, command: Command) -> Value {
        let offline = || failure(Some(id), "offline", "session is not online");
        let (reply, wait) = mpsc::sync_channel(1);
        {
            let guard = self.0.lock().unwrap();
            if matches!(command, Command::Status {}) { return success(id, guard.state.clone()); }
            let Some(tx) = &guard.commands else {
                let Command::Inspect { chat_id, log_id } = command else { return offline() };
                let cache = guard.offline_cache.clone();
                drop(guard);
                return inspect(id, &cache, chat_id, log_id);
            };
            match tx.try_send(Job { id, command, reply }) {
                Err(TrySendError::Full(_)) => return failure(Some(id), "rate_limited", "command queue full"),
                Err(TrySendError::Disconnected(_)) => return offline(),
                Ok(()) => (),
            }
        }
        wait.recv().unwrap_or_else(|_| offline())
    }

    fn serve(&self, stream: UnixStream) -> io::Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        self.serve_io(&stream, &stream, || stream.set_read_timeout(Some(Duration::from_millis(1))))
    }

    fn serve_io(&self, reader: impl Read, mut writer: impl Write, on_subscribe: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.by_ref().take(MAX_LINE + 1).read_until(b'\n', &mut line)? == 0 { return Ok(()); }
            if line.len() as u64 > MAX_LINE || !line.ends_with(b"\n") {
                return writeln!(writer, "{}", failure(None, "bad_request", "expected one JSON line up to 64 KiB"));
            }
            let answer = match parse(&line) {
                Err(e) => e,
                Ok((id, Command::Subscribe {})) => {
                    on_subscribe()?;
                    let sub = self.subscribe();
                    let result = sub.stream(id, &mut reader, &mut writer);
                    self.0.lock().unwrap().subscribers.retain(|s| !Arc::ptr_eq(&s.dropped, &sub.dropped));
                    return result;
                }
                Ok((id, cmd)) => self.dispatch(id, cmd),
            };
            let mut bytes = serde_json::to_vec(&answer)?;
            bytes.push(b'\n');
            writer.write_all(&bytes)?;
        }
    }
}

impl Subscription {
    fn stream(&self, id: u64, reader: &mut impl Read, stream: &mut impl Write) -> io::Result<()> {
        writeln!(stream, "{}", success(id, json!({ "subscribed": true })))?;

        loop {
            if self.dropped.load(Ordering::Acquire) {
                return writeln!(stream, "{}", json!({ "event": "error", "error": { "code": "slow_subscriber", "message": "event queue full" } }));
            }
            match self.events.recv_timeout(Duration::from_secs(1)) {
                Ok(line) => writeln!(stream, "{line}")?,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // Detect a departed watcher even when the session is idle.
                    match reader.read(&mut [0]) {
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => (),
                        _ => return Ok(()),
                    }
                }
            }
        }
    }
}

pub struct Server {
    path: PathBuf,
    _lock: File,
    stop: Arc<AtomicBool>,
    accept: Option<thread::JoinHandle<()>>,
}

fn bind(path: &Path) -> io::Result<UnixListener> {
    match check_socket(path) {
        Ok(()) => match UnixStream::connect(path) {
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => fs::remove_file(path)?,
            _ => return Err(io::Error::new(ErrorKind::AddrInUse, "socket already in use")),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    check_socket(path)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

impl Server {
    pub fn start(user: i64, hub: Hub) -> io::Result<Self> {
        let dir = runtime_dir()?;
        let lock = lock_file(&dir.join(format!("{user}.sock.lock")))?;
        let path = dir.join(format!("{user}.sock"));
        let listener = bind(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let accept = thread::Builder::new().spawn(move || {
            let mut clients: Vec<thread::JoinHandle<()>> = vec![];
            while !flag.load(Ordering::Acquire) {
                clients.retain(|t| !t.is_finished());
                match listener.accept() {
                    Ok((stream, _)) if clients.len() < MAX_CLIENTS => {
                        let hub = hub.clone();
                        if let Ok(t) = thread::Builder::new().spawn(move || { let _ = hub.serve(stream); }) {
                            clients.push(t);
                        }
                    }
                    Ok(_) => (),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(20)),
                    Err(_) => thread::sleep(Duration::from_millis(200)),
                }
            }
            // Let healthy subscribers flush the terminal state without waiting
            // for idle command connections or a blocked subscriber indefinitely.
            hub.0.lock().unwrap().subscribers.clear();
            let deadline = Instant::now() + Duration::from_secs(1);
            while clients.iter().any(|t| !t.is_finished()) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
        })?;
        Ok(Self { path, _lock: lock, stop, accept: Some(accept) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.accept.take() { let _ = t.join(); }
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hub() -> Hub { Hub::new(json!({ "event": "state", "state": "connecting" })) }

    #[test]
    fn inspect_offline_uses_only_this_chat_and_preserves_reply_source_in_events() {
        use loco::bson::{Document, Value as Bson};
        use loco::winqt::{MsgPush, Push};
        let log = Document::new().push("type", Bson::Int32(26))
            .push("attachment", Bson::String(r#"{"src_logId":9007199254740993,"k":"local"}"#.into()));
        let row = Document::new().push("chatId", Bson::Int64(7)).push("logId", Bson::Int64(8))
            .push("chatLog", Bson::Document(log));
        let msg = MsgPush::parse(&row).unwrap();
        let mut state = SyncState::default();
        state.recent_logs.remember(msg.chat_log.clone());
        let event = crate::events::push(&state, &Push::Msg(msg)).unwrap();
        assert_eq!(event["chat_log"]["src_log_id"], 9007199254740993_i64);
        assert!(event["chat_log"].get("attachment").is_none());
        assert!(!event.to_string().contains("local"));

        let hub = hub();
        hub.cache_offline(&state);
        hub.transition(json!({ "state": "backoff" }), None);
        let input = br#"{"id":1,"cmd":"inspect","args":{"chat_id":7,"log_id":8}}
{"id":2,"cmd":"inspect","args":{"chat_id":9,"log_id":8}}
{"id":3,"cmd":"inspect","args":{"chat_id":7,"log_id":0}}
"#;
        let mut bytes = vec![];
        hub.serve_io(&input[..], &mut bytes, || Ok(())).unwrap();
        let rows: Vec<Value> = bytes.lines().map(|s| serde_json::from_str(&s.unwrap()).unwrap()).collect();
        let mut expected = event["chat_log"].clone();
        expected["type_name"] = json!("reply");
        expected["attachment"] = json!({"src_logId":9007199254740993_i64,"k":"local"});
        assert_eq!(rows[0], success(1, expected));
        assert_eq!(rows[1]["error"]["code"], "not_found");
        assert_eq!(rows[2]["error"]["code"], "bad_request");
    }

    #[test]
    fn multiple_requests_errors_and_offline_status() {
        let input = br#"bad
{"id":7,"cmd":"status","args":{}}
{"id":8,"cmd":"chats"}
{"id":9,"cmd":"send_photo","args":{"path":"unused"}}
{"id":10,"cmd":"send","args":{"chat_id":7,"text":"x"}}
"#;
        let mut bytes = vec![];
        hub().serve_io(&input[..], &mut bytes, || Ok(())).unwrap();
        let rows: Vec<Value> = bytes.lines().map(|line| serde_json::from_str(&line.unwrap()).unwrap()).collect();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["error"]["code"], "bad_request");
        assert_eq!(rows[1]["id"], 7);
        assert_eq!(rows[1]["result"]["state"], "connecting");
        assert_eq!(rows[2]["error"]["code"], "offline");
        assert_eq!(rows[3]["error"]["code"], "not_supported");
        assert_eq!(rows[4]["error"]["code"], "offline");
    }

    #[test]
    fn oversized_line_closes_without_dispatch() {
        let mut bytes = vec![];
        hub().serve_io(&vec![b'x'; MAX_LINE as usize + 10][..], &mut bytes, || Ok(())).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["error"]["code"], "bad_request");
    }

    #[test]
    fn subscription_over_pipes_gets_ack_state_and_push() {
        let hub = hub();
        let (reader, mut send) = io::pipe().unwrap();
        let (recv, writer) = io::pipe().unwrap();
        let worker = hub.clone();
        let t = thread::spawn(move || worker.serve_io(reader, writer, || Ok(())));
        writeln!(send, "{}", json!({ "id": 7, "cmd": "subscribe", "args": {} })).unwrap();
        let mut lines = BufReader::new(recv).lines().map(|s| serde_json::from_str::<Value>(&s.unwrap()).unwrap());
        assert_eq!(lines.next().unwrap(), success(7, json!({ "subscribed": true })));
        assert_eq!(lines.next().unwrap()["state"], "connecting");
        hub.publish(json!({ "event": "message", "chat_id": 42 }));
        assert_eq!(lines.next().unwrap()["chat_id"], 42);
        hub.transition(json!({ "event": "state", "state": "stopped", "reason": "KICKOUT" }), None);
        hub.0.lock().unwrap().subscribers.clear();
        assert_eq!(lines.next().unwrap()["reason"], "KICKOUT");
        drop(send);
        t.join().unwrap().unwrap();
    }

    #[test]
    fn fanout_drops_only_slow_watcher_and_sends_final_error() {
        let hub = hub();
        let fast = hub.subscribe();
        let slow = hub.subscribe();
        fast.events.recv().unwrap();
        for n in 0..=EVENTS {
            let event = json!({ "event": "typing", "log_id": n });
            hub.publish(event.clone());
            assert_eq!(&*fast.events.try_recv().unwrap(), event.to_string());
        }
        assert_eq!(hub.0.lock().unwrap().subscribers.len(), 1);
        let mut bytes = vec![];
        slow.stream(7, &mut io::empty(), &mut bytes).unwrap();
        let last = bytes.lines().last().unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&last).unwrap()["error"]["code"], "slow_subscriber");
    }

    #[test]
    fn busy_queue_fails_fast_and_old_jobs_never_replay() {
        let hub = hub();
        let (tx, rx) = mpsc::sync_channel(1);
        tx.try_send(Job { id: 1, command: Command::Chats {}, reply: mpsc::sync_channel(1).0 }).unwrap();
        hub.transition(json!({ "state": "online" }), Some(tx));
        assert_eq!(hub.dispatch(2, Command::Chats {})["error"]["code"], "rate_limited");
        drop(rx);
        assert_eq!(hub.dispatch(3, Command::Chats {})["error"]["code"], "offline");
        let (tx, rx) = mpsc::sync_channel(1);
        hub.transition(json!({ "state": "online" }), Some(tx));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn socket_path_checks_and_stale_restart() {
        let path = std::env::temp_dir().join(format!("loco-{}.sock", std::process::id()));
        File::create_new(&path).unwrap();
        assert!(bind(&path).is_err());
        fs::remove_file(&path).unwrap();
        let listener = match bind(&path) {
            Ok(l) => l,
            Err(e) if e.raw_os_error() == Some(1) => {
                eprintln!("Unix bind denied, socket metadata checked separately using socketpair");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        check_socket(&path).unwrap();
        assert!(bind(&path).is_err());
        drop(listener);
        drop(bind(&path).unwrap());
        fs::set_permissions(&path, Permissions::from_mode(0o666)).unwrap();
        assert!(check_socket(&path).is_err());
        fs::remove_file(path).unwrap();
    }
}
