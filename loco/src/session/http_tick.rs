//! Session-only Pilsner cursors and the katalk friend set. Never part of SyncState.
use super::{media, Renewal, Session, TimedStream};
use crate::http::Request;
use crate::winqt::{pilsner_headers, token, PILSNER};
use crate::{Error, Result, Trace};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(super) struct State {
    sync_time: u64,
    since: u64,
    called: u128,
    friends: BTreeSet<i64>,
}

#[derive(Clone, Copy)]
enum Call { Ping, Sync, Settings, Diff }

#[derive(Deserialize)]
#[serde(untagged)]
enum Friend {
    Id(i64),
    Object { #[serde(rename = "userId")] user_id: i64 },
}

impl Friend {
    fn id(self) -> i64 {
        match self { Self::Id(id) | Self::Object { user_id: id } => id }
    }
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    status: i32,
}

#[derive(Deserialize)]
struct Settings { since: u64 }

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Changes {
    sync_time: Option<u64>,
    #[serde(alias = "added_friends")]
    friends: Vec<Friend>,
    #[serde(alias = "deleted_ids")]
    purged_friends: Vec<Friend>,
}

impl State {
    fn path(&self, call: Call) -> String {
        match call {
            Call::Ping => "/ping".into(),
            Call::Sync => format!("/talk/friends/sync?since={}", self.sync_time),
            Call::Settings => format!("/talk/account/more_settings?since={}&lastCalledAt={}", self.since, self.called),
            Call::Diff => "/win_qt/friends/diff.json".into(),
        }
    }

    fn apply(&mut self, call: Call, body: &[u8]) -> Result<()> {
        // A rejection can omit or null out the normal response fields.
        const INVALID: Error = Error::Malformed("HTTP tick");
        let Status { status } = serde_json::from_slice(body).map_err(|_| INVALID)?;
        if status != 0 { return Err(Error::Status(status)); }
        match call {
            Call::Ping => (),
            Call::Settings => self.since = serde_json::from_slice::<Settings>(body).map_err(|_| INVALID)?.since,
            Call::Sync | Call::Diff => {
                let delta: Changes = serde_json::from_slice(body).map_err(|_| INVALID)?;
                if matches!(call, Call::Sync) { self.sync_time = delta.sync_time.ok_or(INVALID)?; }
                self.friends.extend(delta.friends.into_iter().map(Friend::id));
                for deleted in delta.purged_friends { self.friends.remove(&deleted.id()); }
            }
        }
        Ok(())
    }

    fn run(&mut self, client: &mut media::Client, renewal: &mut Option<Renewal>, trace: Option<&Trace>,
           calls: &[Call]) -> Result<()> {
        let mut renewed = false;
        for &call in calls {
            let path = self.path(call);
            loop {
                let profile = &client.profile;
                let req = if matches!(call, Call::Diff) {
                    token::form(profile, &client.access, &client.duuid, &path,
                        "friend_ids=", &serde_json::to_string(&self.friends).unwrap())
                } else {
                    let auth = format!("{}-{}", client.access, client.duuid);
                    Request { method: "GET", host: PILSNER, path: &path, body: vec![],
                        headers: pilsner_headers(profile, "*/*", &auth, None) }
                };
                if matches!(call, Call::Settings) {
                    self.called = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
                }
                let response = (client.send)(&req)?;
                if response.status == 401 && !renewed && renewal.is_some() {
                    client.renew(renewal, trace)?;
                    renewed = true;
                    continue;
                }
                if response.status != 200 { return Err(Error::HttpStatus(response.status)); }
                self.apply(call, &response.body)?;
                break;
            }
        }
        Ok(())
    }

    pub(super) fn login(mut self, client: &mut media::Client, renewal: &mut Option<Renewal>,
                        trace: Option<&Trace>) -> Option<Self> {
        let result = self.run(client, renewal, trace, &[Call::Settings, Call::Sync]);
        self.after(result)
    }

    fn after(self, result: Result<()>) -> Option<Self> {
        if let Err(error) = result {
            let status = match error {
                Error::HttpStatus(code) => i32::from(code),
                Error::Status(code) => code,
                _ => 0, // No usable status.
            };
            crate::local::log(format_args!("HTTP tick status={status}"));
            if matches!(status, 401 | 429 | -336) { return None; }
        }
        Some(self)
    }
}

impl<S: TimedStream> Session<S> {
    pub(super) fn run_http_tick(&mut self) -> Result<()> {
        use Call::*;
        let Some(mut state) = self.http_tick.take() else { return Ok(()) };
        let mut client = self.media.take().unwrap();
        let mut renewal = self.renewal.take();
        let trace = self.trace.clone();
        let mut loco = Ok(());
        // The blocking HTTP timeout alone can consume the PING deadline.
        // Keep reading control replies and queue pushes until the worker returns.
        let result = std::thread::scope(|scope| {
            let worker = std::thread::Builder::new().spawn_scoped(scope, || {
                state.run(&mut client, &mut renewal, trace.as_ref(), &[Ping, Sync, Settings, Diff])
            })?;
            while !worker.is_finished() && self.pending.values().any(|(_, due)| due.is_some()) {
                loco = self.receive(Instant::now() + Duration::from_millis(10))
                    .and_then(|packet| packet.map_or(Ok(()), |p| self.push(&p)));
                if loco.is_err() { break; }
            }
            worker.join().unwrap()
        });
        self.media = Some(client);
        self.renewal = renewal;
        self.http_tick = state.after(result);
        loco
    }
}
