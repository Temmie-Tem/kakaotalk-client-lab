//! One owner, one connection per attempt. All time and I/O enter through Driver.
use crate::{Error, Result};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Connecting,
    Online,
    Disconnected(Error),
    Backoff(Duration),
    Stopped(Error),
}

pub trait Driver {
    type Session;
    fn connect(&mut self, resume: bool) -> Result<Self::Session>;
    fn online(&mut self, session: Self::Session) -> Error;
    fn transition(&mut self, state: State);
    fn now(&self) -> Duration;
    fn sleep(&mut self, delay: Duration);
    fn jitter(&mut self) -> u32;
}

/// Errors which also end an established session during an IPC operation.
/// A local write limit, room removal or rejected edit only fails that command.
pub fn ends_session(error: &Error) -> bool {
    matches!(error,
        Error::SessionEnded(_) | Error::Io(_) | Error::H2GoAway(_) | Error::H2Reset(_)
        | Error::Status(-950 | -336 | 401 | 403 | 429) | Error::JoinRateLimited { .. }
        | Error::HttpStatus(401 | 403 | 429 | 500..=599) | Error::ProxyStatus(_))
}

pub fn run(driver: &mut impl Driver) -> Error {
    let mut base = 5_000u64;
    let mut resume = false;
    loop {
        driver.transition(State::Connecting);
        let mut online = Duration::ZERO;
        let error = match driver.connect(std::mem::take(&mut resume)) {
            Err(e) => e,
            Ok(session) => {
                let start = driver.now();
                driver.transition(State::Online);
                let error = driver.online(session);
                online = driver.now().saturating_sub(start);
                if online >= Duration::from_secs(600) {
                    base = 5_000;
                }
                error
            }
        };
        match error {
            Error::SessionEnded("CHANGESVR") => {
                driver.transition(State::Disconnected(error));
                continue;
            }
            Error::Io(_) | Error::H2GoAway(_) | Error::H2Reset(_)
            | Error::HttpStatus(500..=599) | Error::ProxyStatus(500..=599)
            | Error::SessionEnded("LOCO disconnect" | "HTTP/2 connection closed") => (),
            _ => {
                driver.transition(State::Stopped(error.clone()));
                return error;
            }
        }
        driver.transition(State::Disconnected(error));
        if online >= Duration::from_secs(60) {
            resume = true;
            continue;
        }
        // Uniform +0..20%, with jitter retained at the five-minute ceiling.
        let low = base.min(250_000);
        let delay = Duration::from_millis(low + u64::from(driver.jitter()) * (low / 5) / u64::from(u32::MAX));
        base = (base * 2).min(300_000);
        driver.transition(State::Backoff(delay));
        driver.sleep(delay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::ErrorKind::{ConnectionReset, TimedOut};

    #[derive(Default)]
    struct Fake {
        attempts: VecDeque<Result<(u64, Error)>>,
        states: Vec<State>,
        resumes: Vec<bool>,
        waits: Vec<Duration>,
        now: Duration,
        random: u32,
    }

    impl Driver for Fake {
        type Session = (u64, Error);
        fn connect(&mut self, resume: bool) -> Result<Self::Session> {
            self.resumes.push(resume);
            self.attempts.pop_front().expect("unexpected reconnect")
        }
        fn online(&mut self, (seconds, error): Self::Session) -> Error {
            self.now += Duration::from_secs(seconds);
            error
        }
        fn transition(&mut self, state: State) { self.states.push(state); }
        fn now(&self) -> Duration { self.now }
        fn sleep(&mut self, delay: Duration) {
            self.now += delay;
            self.waits.push(delay);
        }
        fn jitter(&mut self) -> u32 { self.random }
    }

    #[test]
    fn jitter_bounds_cap_and_stable_reset() {
        for random in [0, u32::MAX] {
            let mut d = Fake { random, ..Fake::default() };
            d.attempts.extend(vec![Err(Error::Io(ConnectionReset)); 8]);
            d.attempts.extend([Ok((599, Error::Io(ConnectionReset))), Err(Error::Io(ConnectionReset)),
                Ok((600, Error::Io(ConnectionReset))), Err(Error::Io(ConnectionReset)),
                Ok((2, Error::SessionEnded("KICKOUT")))]);
            assert_eq!(run(&mut d), Error::SessionEnded("KICKOUT"));
            let expected = [5, 10, 20, 40, 80, 160, 250, 250, 250, 5].map(|s| Duration::from_millis(s * if random == 0 { 1000 } else { 1200 }));
            assert_eq!(d.waits, expected);
        }
    }

    #[test]
    fn changesvr_once_and_kickout_terminal() {
        let change = Error::SessionEnded("CHANGESVR");
        let kick = Error::SessionEnded("KICKOUT");
        let mut d = Fake { attempts: [Ok((600, change.clone())), Ok((1, kick.clone()))].into(), ..Fake::default() };
        assert_eq!(run(&mut d), kick);
        use State::*;
        assert_eq!(d.states, [Connecting, Online, Disconnected(change), Connecting, Online, Stopped(kick)]);
        assert!(d.waits.is_empty());
        assert_eq!(d.resumes, [false, false]);
    }

    #[test]
    fn login_status_and_server_limits_are_terminal() {
        for error in [Error::Status(-950), Error::Status(-336), Error::Status(-123),
            Error::HttpStatus(401), Error::HttpStatus(429), Error::JoinRateLimited {
                err_msg: String::new(), err_url: String::new(), err_url_label: String::new() }] {
            let mut d = Fake { attempts: [Err(error.clone())].into(), ..Fake::default() };
            assert_eq!(run(&mut d), error);
            assert_eq!(d.states, [State::Connecting, State::Stopped(error.clone())]);
            let mut retry = Fake { attempts: [Ok((60, Error::Io(TimedOut))), Err(error.clone())].into(), ..Fake::default() };
            assert_eq!(run(&mut retry), error);
            assert_eq!(retry.resumes, [false, true]);
            assert!(retry.waits.is_empty());
        }
        assert!(!ends_session(&Error::RateLimited));
        assert!(!ends_session(&Error::Kicked));
    }

    #[test]
    fn long_session_resumes_once_then_backs_off_to_checkin() {
        let timeout = Error::Io(TimedOut);
        let mut d = Fake { attempts: [Ok((60, timeout.clone())), Err(Error::Io(ConnectionReset)), Err(Error::Status(-950))].into(), ..Fake::default() };
        run(&mut d);
        use State::*;
        assert_eq!(d.resumes, [false, true, false]);
        assert_eq!(d.states, [Connecting, Online, Disconnected(timeout),
            Connecting, Disconnected(Error::Io(ConnectionReset)), Backoff(Duration::from_secs(5)),
            Connecting, Stopped(Error::Status(-950))]);
    }

    #[test]
    fn short_session_backs_off_without_resume() {
        let mut d = Fake { attempts: [Ok((59, Error::Io(TimedOut))), Err(Error::Status(-950))].into(), ..Fake::default() };
        assert_eq!(run(&mut d), Error::Status(-950));
        assert_eq!(d.resumes, [false, false]);
        assert_eq!(d.waits, [Duration::from_secs(5)]);
    }
}
