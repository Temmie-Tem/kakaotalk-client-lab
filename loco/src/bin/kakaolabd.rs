//! Sole blocking Session owner. IPC workers can inspect a snapshot while offline.
#[path = "kakaolabd/commands.rs"]
mod commands;
#[path = "kakaolabd/events.rs"]
mod events;
#[path = "kakaolabd/ipc.rs"]
mod ipc;

use commands::{failure, success, Rate};
use ipc::{Hub, Job, Server};
use loco::local::{log, Account};
use loco::session::{Kickout, Session, SessionConfig, SyncState};
use loco::supervisor::{self, Driver, State};
use loco::transport::TimedStream;
use loco::{state, Error, Result};
use rand_core::{OsRng, RngCore};
use std::env;
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

struct Daemon {
    account: Account,
    kickout: Arc<OnceLock<Kickout>>,
    initial: Option<SessionConfig>,
    last_target: Option<(String, u16)>,
    user: i64,
    renew: bool,
    start: Instant,
    hub: Hub,
    jobs: Option<Receiver<Job>>,
    rate: Rate,
}

fn http_tick_enabled(setting: Option<&str>) -> bool {
    setting != Some("0")
}

// Session::login can renew on LOGINLIST -950 whenever a handle is present.
// Remove the handle before *each* login unless the owner explicitly opted in.
fn prepare_login(cfg: &mut SessionConfig, renew: bool, path: &Path) -> Result<()> {
    if !renew { cfg.renewal = None; }
    cfg.http_tick = http_tick_enabled(env::var("KAKAOLAB_HTTP_TICK").ok().as_deref());
    cfg.sync_state = state::load(path, cfg.user_id).map_err(|_| Error::Malformed("sync state load failed"))?;
    Ok(())
}

fn persist(path: &Path, user: i64, sync: &SyncState) -> Result<()> {
    state::save(path, user, sync).map_err(|_| Error::Malformed("sync state save failed"))
}

fn serve_session<S: TimedStream>(
    session: &mut Session<S>, jobs: Receiver<Job>, hub: &Hub, rate: &mut Rate,
    mut save: impl FnMut(&SyncState) -> Result<()>
) -> Result<()> {
    use loco::winqt::Push;
    loop {
        // Poll LOCO between commands, including during a burst of IPC requests.
        let push = session.next_event(Duration::from_millis(100))?;
        let changed = session.take_control_update();
        if changed || push.as_ref().is_some_and(|p| !matches!(p,
            Push::Pilsner(_) | Push::SyncAction(_) | Push::Other { .. }
            | Push::DecUnread(_) | Push::ChatMeta { .. }
        )) {
            save(session.sync_state())?;
        }
        if let Some(event) = push.as_ref().and_then(|p| events::push(session.sync_state(), p)) {
            hub.publish(event);
        }

        let Ok(Job { id, command, reply }) = jobs.try_recv() else { continue };
        if let commands::Command::Inspect { chat_id, log_id } = command {
            let _ = reply.try_send(commands::inspect(id, session.sync_state(), chat_id, log_id));
            continue;
        }
        let writes = command.writes();
        if writes && rate.record(Instant::now()).is_err() {
            let _ = reply.try_send(failure(Some(id), "rate_limited", "daemon write limit reached"));
            continue;
        }
        let mut reaction = None;
        let result = command.execute(session, |event| reaction = Some(event));
        if let Some(event) = reaction.as_ref().and_then(|p| events::push(session.sync_state(), p)) {
            hub.publish(event);
        }
        // Persist confirmed writes and consumed message IDs even on a lost ACK.
        let saved = if writes { save(session.sync_state()) } else { Ok(()) };
        match result {
            Err(error) => {
                let _ = reply.try_send(failure(Some(id), error.code(), &events::reason(&error)));
                // Keep server WRITE details out of state broadcasts and shutdown logs.
                let error = match error {
                    Error::WriteRejected { status, .. } => *status,
                    other => other,
                };
                if supervisor::ends_session(&error) { return Err(error); }
            }
            Ok(value) => {
                let response = if saved.is_err() {
                    failure(Some(id), "storage", "sync save failed, delivery uncertain")
                } else {
                    success(id, value)
                };
                let _ = reply.try_send(response);
            }
        }
        saved?;
    }
}

impl Driver for Daemon {
    type Session = Session;
    fn connect(&mut self, resume: bool) -> Result<Session> {
        let path = self.account.state_path();
        let mut cfg = match self.initial.take() {
            Some(cfg) => cfg,
            None => {
                let mut cfg = self.account.reload().map_err(|_| Error::Malformed("session configuration changed or unavailable"))?;
                prepare_login(&mut cfg, self.renew, &path)?;
                cfg
            }
        };
        if resume { cfg.resume_target = self.last_target.take(); }
        self.kickout = cfg.kickout.clone();
        let (session, login) = Session::login(cfg)?;
        if !matches!(login.get("chatDatas"), Some(loco::bson::Value::Array(_))) {
            return Err(Error::Malformed("LOGINLIST chatDatas"));
        }
        persist(&path, self.user, session.sync_state())?;
        if let Some(status) = session.zert_status().filter(|s| s.status != 0) {
            return Err(Error::Status(status.status));
        }
        self.last_target = Some(session.loco_target().clone());
        Ok(session)
    }

    fn online(&mut self, mut session: Session) -> Error {
        let path = self.account.state_path();
        let save = |sync: &SyncState| persist(&path, self.user, sync);
        let error = serve_session(&mut session, self.jobs.take().unwrap(), &self.hub, &mut self.rate, save).unwrap_err();
        self.hub.cache_offline(session.sync_state());
        if let Err(storage) = save(session.sync_state()) {
            log(events::reason(&storage));
            if !matches!(error, Error::SessionEnded("KICKOUT")) { return storage; }
        }
        error
    }

    fn transition(&mut self, state: State) {
        let tx = if state == State::Online {
            let (tx, rx) = mpsc::sync_channel(8);
            self.jobs = Some(rx);
            Some(tx)
        } else { None };
        let event = events::state(&state, self.user, self.kickout.get());
        log(&event);
        self.hub.transition(event, tx);
    }
    fn now(&self) -> Duration { self.start.elapsed() }
    fn sleep(&mut self, wait: Duration) { std::thread::sleep(wait); }
    fn jitter(&mut self) -> u32 { OsRng.next_u32() }
}

fn run() -> std::result::Result<ExitCode, Box<dyn std::error::Error>> {
    let max = match env::var("KAKAOLAB_WRITES_PER_MINUTE") {
        Err(env::VarError::NotPresent) => 20,
        other => other.ok().and_then(|s| s.parse().ok()).filter(|n| (1..=20).contains(n))
            .ok_or("KAKAOLAB_WRITES_PER_MINUTE must be 1..=20")?,
    };
    let renew = env::var("KAKAOLAB_AUTO_RENEW").as_deref() == Ok("1");
    let (account, mut cfg) = Account::open()?;
    let user = cfg.user_id;
    prepare_login(&mut cfg, renew, &account.state_path())?;
    let hub = Hub::new(events::state(&State::Connecting, user, None));
    hub.cache_offline(&cfg.sync_state);
    let mut daemon = Daemon { account, initial: Some(cfg), last_target: None, user, renew, start: Instant::now(), hub: hub.clone(),
        kickout: Arc::default(), jobs: None, rate: Rate::new(max) };
    let _server = Server::start(user, hub)?;
    let error = supervisor::run(&mut daemon);
    if error == Error::SessionEnded("KICKOUT") && env::var("KAKAOLAB_KICKOUT_OK").as_deref() == Ok("1") {
        return Ok(ExitCode::SUCCESS);
    }
    // Keep the detailed stopped event as the last line on KICKOUT.
    if daemon.kickout.get().is_some() { return Ok(ExitCode::FAILURE); }
    Err(events::reason(&error).into())
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(error) => { log(error); ExitCode::FAILURE }
    }
}

#[cfg(test)]
#[path = "../../tests/common/mod.rs"]
mod common;
#[cfg(test)]
#[path = "../../tests/common/session.rs"]
mod harness;
#[cfg(test)]
#[path = "kakaolabd/actor_tests.rs"]
mod actor_tests;
