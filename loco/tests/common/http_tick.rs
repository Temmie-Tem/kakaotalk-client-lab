use super::*;
use loco::http::{Request, Response};
use std::sync::{Arc, atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst}};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
struct Clock(Arc<AtomicU64>, &'static str);

impl Scenario for Clock {
    fn serve<S: Read + Write>(self, mut s: StreamOwned<ServerConnection, S>) {
        let login = request(&mut s, 2, "LOGINLIST");
        assert_eq!(login.get("oauthToken"), Some(&Value::String(self.1.into())));
        s.write_all(&frame(2, "LOGINLIST", status(0))).unwrap();
        for id in [3, 6] {
            exchange(&mut s, id, "GETTOKEN", winqt::gettoken());
            exchange(&mut s, id + 1, "PING", winqt::ping());
            exchange(&mut s, id + 2, "GETTOKEN", winqt::gettoken());
        }
    }

    fn check<S: TimedStream>(self, session: &mut Session<S>, _: Document) {
        for second in [600, 1200] {
            self.0.store(second - 1, SeqCst);
            assert!(session.next_event(Duration::ZERO).unwrap().is_none());
            session.send_request("GETTOKEN", winqt::gettoken()).unwrap();
            self.0.store(second, SeqCst);
            assert!(session.next_event(Duration::ZERO).unwrap().is_none());
            session.send_request("GETTOKEN", winqt::gettoken()).unwrap();
        }
    }
}

fn config() -> SessionConfig {
    let mut cfg = SessionConfig::new(WIN_QT, 42, "device".into(), "old".into());
    cfg.http_tick = true;
    cfg
}

pub(super) fn run(mut cfg: SessionConfig, count: usize,
                  mut reply: impl FnMut(usize, &Request<'_>) -> (u16, &'static str) + Send + 'static) {
    cfg.post_login = false;
    cfg.write_limits.per_minute = 0;
    let clock = Arc::new(AtomicU64::new(0));
    let case = Clock(clock.clone(), if cfg.renewal.is_some() { "new" } else { "old" });
    let start = Instant::now();
    cfg.room_clock = Arc::new(move || start + Duration::from_secs(clock.load(SeqCst)));
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    cfg.media_transport = Box::new(move |req| {
        let (status, body) = reply(counter.fetch_add(1, SeqCst), req);
        Ok(Response { status, body: body.into(), headers: vec![] })
    });
    run_session(cfg, case);
    assert_eq!(requests.load(SeqCst), count);
}

#[test]
fn periodic_ping_with_traffic_chains_two_http_ticks() {
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let mut lower = now();
    let mut prior = 0..=0;
    run(config(), 10, move |step, req| {
        if matches!(step, 5 | 9) {
            let ids = if step == 5 { "7%2C9" } else { "9%2C11" };
            let body = format!("friend_ids=%5B{ids}%5D");
            assert!(req.serialize().unwrap() == format!(concat!(
                "POST /win_qt/friends/diff.json HTTP/1.1\r\nHost: katalk.kakao.com\r\nAccept: */*\r\n",
                "Content-Type: application/x-www-form-urlencoded\r\nA: win_qt/26.11.0/ko\r\n",
                "User-Agent: KT/26.11.0 Wd/10.0.26300 ko\r\nAuthorization: old-device\r\n",
                "Accept-Language: ko\r\nContent-Length: {}\r\n\r\n{}"), body.len(), body).as_bytes());
            return (200, r#"{"status":0,"deleted_ids":[7],"added_friends":[{"userId":11}]}"#);
        }
        assert_eq!((req.method, req.host), ("GET", "talk-pilsner.kakao.com"));
        assert!(req.headers == winqt::pilsner_headers(&WIN_QT, "*/*", "old-device", None));
        assert!(req.body.is_empty());
        let body = match step {
            0 | 4 | 8 => {
                let (path, called) = req.path.split_once("&lastCalledAt=").unwrap();
                assert_eq!(path, format!("/talk/account/more_settings?since={}", step / 4));
                let ms = called.parse::<u128>().unwrap();
                assert!(prior.contains(&ms));
                prior = lower..=now();
                std::thread::sleep(Duration::from_millis(2));
                lower = now();
                if step == 0 { r#"{"status":0,"since":1,"unknown":true}"# } else { r#"{"status":0,"since":2}"# }
            }
            1 | 3 | 7 => {
                assert_eq!(req.path, format!("/talk/friends/sync?since={}", (step + 1) / 4 * 10));
                match step {
                    1 => r#"{"status":0,"syncTime":10,"friends":[{"userId":7},{"userId":8}]}"#,
                    3 => r#"{"syncTime":20,"friends":[{"userId":9},{"userId":7}],"purgedFriends":[8]}"#,
                    _ => r#"{"syncTime":30,"channels":[]}"#,
                }
            }
            2 | 6 => { assert_eq!(req.path, "/ping"); "{}" }
            _ => unreachable!(),
        };
        (200, body)
    });
}

#[test]
fn disabled_tick_still_pings_without_http() {
    run(SessionConfig::new(WIN_QT, 42, "device".into(), "old".into()), 0, |_, _| panic!("unexpected HTTP"));
}

#[test]
fn unauthorized_or_limited_stops_http_only() {
    for failure in [(401, "{}"), (429, "{}"), (200, r#"{"status":-336,"friends":null}"#)] {
        run(config(), 1, move |_, _| failure);
    }
}

#[test]
fn transient_failure_waits_for_next_ping() {
    run(config(), 3, |n, req| {
        if n > 0 { assert_eq!(req.path, "/ping"); }
        (503, "private")
    });
}
