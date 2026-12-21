//! Blocking Windows Qt session. The caller drives periodic PINGs and room ticks via next_event.

mod edit;
mod http_tick;
mod media;
mod pilsner;
mod reaction;
mod rooms;
mod sync;
pub use rooms::{CachedMember, ChatKind, RoomInfo};
pub use sync::{BotList, MsgIdCounter, ReactionState, RecentLogs, SyncState, RECENT_LOGS_PER_CHAT};

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::RootCertStore;

use crate::bson::{Document, Value};
use crate::profile::ClientProfile;
use crate::transport::{tcp, LocoConn, Route, TimedStream, TlsTarget, TransportConfig};
use crate::winqt::token::{Renewal, SessionFile};
use crate::winqt::{
    self, ChatLog, EmoticonSpec, ForwardReply, LoginList, Push, ReplySource, WriteReply,
};
use crate::{reply_status, Error, Packet, Result};

const REPLY_TIMEOUT: Duration = Duration::from_secs(30);
const CHECKIN_NAME: &str = "ticket-loco.kakao.com";

#[derive(Clone, Copy, Debug)]
pub struct Delays {
    /// Offsets from LOGINLIST for SETST, GETMETAS, MEMBER, BLSYNC and MCHATLOGS.
    pub post_login: [Duration; 5],
    /// Idle time after cold login or a user request. Zero disables automatic transitions.
    pub away: Duration,
    /// None uses 120 ms per Unicode scalar, clamped to 1..=6 seconds.
    pub typing: Option<Duration>,
    /// Selection delay for emoticons and forwarding.
    pub emoticon: Duration,
}

impl Default for Delays {
    fn default() -> Self {
        Self {
            post_login: [509, 532, 543, 749, 841].map(Duration::from_millis),
            away: Duration::from_secs(180),
            typing: None,
            emoticon: Duration::from_secs(2),
        }
    }
}

impl Delays {
    pub const ZERO: Self = Self {
        post_login: [Duration::ZERO; 5],
        away: Duration::ZERO,
        typing: Some(Duration::ZERO),
        emoticon: Duration::ZERO,
    };

    fn typing_time(&self, text: &str) -> Duration {
        self.typing.unwrap_or_else(|| {
            let chars = text.chars().take(50).count() as u64;
            Duration::from_millis((120 * chars).clamp(1000, 6000))
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WriteLimits {
    pub min_interval: Duration,
    pub per_minute: usize,
}

impl Default for WriteLimits {
    fn default() -> Self {
        Self {
            min_interval: Duration::from_millis(1500),
            per_minute: 10,
        }
    }
}

#[derive(Default)]
struct WriteWindow {
    limits: WriteLimits,
    attempts: VecDeque<Instant>,
}

impl WriteWindow {
    fn record(&mut self) -> Result<()> {
        let now = Instant::now();
        self.check(now)?;
        // A failed transport write may still have delivered the frame.
        self.attempts.push_back(now);
        Ok(())
    }

    fn check(&mut self, now: Instant) -> Result<()> {
        let minute = Duration::from_secs(60);
        let too_soon = self.attempts.back()
            .is_some_and(|&last| now.duration_since(last) < self.limits.min_interval);
        if too_soon {
            return Err(Error::RateLimited);
        }
        while self.attempts.front().is_some_and(|&t| now.duration_since(t) >= minute) {
            self.attempts.pop_front();
        }
        if self.attempts.len() >= self.limits.per_minute {
            return Err(Error::RateLimited);
        }
        Ok(())
    }
}

pub type HttpTransport = Box<dyn FnMut(&crate::http::Request<'_>) -> Result<crate::http::Response> + Send>;

#[derive(Debug, Default)]
pub struct Kickout {
    pub reason: Option<i32>,
    pub message: Option<String>,
}

pub struct SessionConfig {
    /// Shared with the owner so a KICKOUT during login also reaches the stop event.
    pub kickout: Arc<OnceLock<Kickout>>,
    pub profile: ClientProfile,
    pub user_id: i64,
    pub duuid: String,
    pub oauth_token: String,
    /// Only file-backed sessions with a refresh token can rotate credentials.
    pub renewal: Option<Renewal>,
    /// Receives credentials and file data. Override only for trusted offline fixtures.
    pub media_transport: HttpTransport,
    streaming: std::sync::Weak<dyn pilsner::StreamingClient>,
    /// Experimental one-shot certificate status GET after LOGINLIST.
    pub pilsner_zert: bool,
    /// Experimental streaming GET on the media connection after LOGINLIST.
    pub pilsner_listen: bool,
    /// Fetch settings and friend deltas before CHECKIN and at each periodic PING.
    pub http_tick: bool,
    trace: Option<crate::Trace>,
    loco_proxy: Option<SocketAddr>,
    /// None resolves the ticket service at login time.
    pub checkin_target: Option<TlsTarget>,
    /// Previous LOCO host and port. Reuse the configured SNI and proxy.
    pub resume_target: Option<(String, u16)>,
    pub loco_sni: String,
    pub root_store: Option<RootCertStore>,
    /// Run presence and synchronization after LOGINLIST (default true).
    pub post_login: bool,
    pub known_user_ids: HashSet<i64>,
    pub sync_state: SyncState,
    pub delays: Delays,
    /// Acknowledge incoming MSGs in open rooms. Explicit open/send receipts remain.
    pub auto_read: bool,
    /// Monotonic clock for PING, room ticks and away status. Transport deadlines always use real time.
    pub room_clock: Arc<dyn Fn() -> Instant + Send + Sync>,
    pub write_limits: WriteLimits,
}

impl SessionConfig {
    pub fn from_file(profile: ClientProfile, path: &std::path::Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let data = SessionFile::load(&path)?;
        let renewal = data.refresh_token.as_deref().is_some_and(|s| !s.trim().is_empty())
            .then(|| Renewal::new(path, profile, &data));
        let mut cfg = Self::new(profile, data.user_id, data.duuid, data.oauth_token);
        cfg.renewal = renewal;
        Ok(cfg)
    }

    /// Install the built-in transports for HTTP (including file-backed renewal)
    /// and LOCO. This replaces the media and renewal callbacks.
    pub fn set_transport(&mut self, config: TransportConfig) {
        self.set_transport_with_http_dialer(config, tcp);
    }

    /// As in set_transport, with a raw HTTP dialer for local fixtures. Keep
    /// renewal separate so a media callback never receives refresh credentials.
    pub fn set_transport_with_http_dialer<S: TimedStream + Send + 'static>(
        &mut self,
        config: TransportConfig,
        dial: impl FnMut(SocketAddr) -> io::Result<S> + Clone + Send + 'static,
    ) {
        self.loco_proxy = config.loco_proxy();
        self.root_store = config.roots();
        if let Some(renewal) = &mut self.renewal {
            let mut client = crate::http::Client::with_dialer(config.clone(), dial.clone());
            renewal.network = Some(Box::new(move |request| client.send(request)));
        }
        self.set_media_client(crate::http::Client::with_dialer(config, dial));
    }

    /// Append local diagnostics containing private messages, URLs and identifiers.
    /// Never commit or share the trace file.
    pub fn enable_trace(&mut self, path: &std::path::Path) -> io::Result<()> {
        self.trace = Some(crate::Trace::open(path, &self.duuid)?);
        Ok(())
    }

    /// HTTP only. Returns whether the refresh token changed.
    pub fn renew_token(&mut self) -> Result<bool> {
        let renewal = self.renewal.as_mut().ok_or(Error::Malformed("missing refresh_token"))?;
        let (access, rotated) = renewal.renew(self.trace.as_ref())?;
        self.oauth_token = access;
        Ok(rotated)
    }

    pub fn new(profile: ClientProfile, user_id: i64, duuid: String, oauth_token: String) -> Self {
        let (media_transport, streaming) = pilsner::transport(crate::http::Client::default());
        Self {
            kickout: Arc::default(),
            profile,
            user_id,
            duuid,
            oauth_token,
            renewal: None,
            trace: None,
            loco_proxy: None,
            media_transport,
            streaming,
            pilsner_zert: false,
            pilsner_listen: false,
            http_tick: false,
            checkin_target: None,
            resume_target: None,
            loco_sni: "kakao.com".into(),
            root_store: None,
            post_login: true,
            known_user_ids: HashSet::new(),
            sync_state: SyncState::default(),
            delays: Delays::default(),
            auto_read: true,
            room_clock: Arc::new(Instant::now),
            write_limits: WriteLimits::default(),
        }
    }
}

fn check_reply(packet: &Packet, method: &str) -> Result<()> {
    if packet.header.method != method {
        return Err(Error::Malformed("reply method"));
    }
    let header = packet.header.status;
    let status = if header == 0 { reply_status(packet)? } else { i32::from(header) };
    if status == 0 { return Ok(()); }
    // A header rejection may have no BSON body.
    let doc = Document::decode(&packet.body).unwrap_or_default();
    let error = if header == 0 { winqt::status_error(status, &doc) } else { Error::Status(status) };
    if let ("WRITE", Some(Value::String(msg))) = (method, doc.get("errMsg")) {
        if !msg.is_empty() {
            return Err(Error::WriteRejected { status: Box::new(error), err_msg: msg.clone() });
        }
    }
    Err(error)
}

struct OpenRoom {
    started: Instant,
    // Send-only opens do not start periodic history checks.
    last_tick: Option<u64>,
    // Initial own watermark, then the last SYNCMSG max, independent of NOTIREAD.
    cur: i64,
}

#[derive(Clone, Copy)]
enum Control {
    BlockSync,
    InfoLink(i32),
    Ping,
    Presence(i32),
    Read { chat: i64, watermark: i64 },
    Sync { chat: i64, cur: i64, max: i64 },
    Get { chat: i64, log: i64 },
    Member { chat: i64, user: i64, join: Option<i64> },
}

impl Control {
    fn method(self) -> &'static str {
        match self {
            Self::InfoLink(_) => "INFOLINK",
            Self::BlockSync => "BLSYNC",
            Self::Ping => "PING",
            Self::Presence(_) => "SETST",
            Self::Read { .. } => "NOTIREAD",
            Self::Sync { .. } => "SYNCMSG",
            Self::Get { .. } => "GETMSGS",
            Self::Member { .. } => "MEMBER",
        }
    }
}

// A missing PING reply must expire even if unrelated packets keep arriving.
fn control_deadline(deadline: Instant, expires: Option<Instant>, now: Instant) -> Result<Instant> {
    if expires.is_some_and(|t| t <= now) {
        return Err(Error::Io(ErrorKind::TimedOut));
    }
    Ok(expires.map_or(deadline, |t| t.min(deadline)))
}

pub struct Session<S: TimedStream = TcpStream> {
    conn: LocoConn<S>,
    loco_target: (String, u16),
    trace: Option<crate::Trace>,
    renewal: Option<Renewal>,
    media: Option<media::Client>,
    http_tick: Option<http_tick::State>,
    zert: Option<winqt::ZertStatus>,
    subscription: Option<pilsner::Subscription>,
    queued: VecDeque<Push>,
    state: SyncState,
    user_id: i64,
    delays: Delays,
    opened: HashMap<i64, OpenRoom>,
    room_clock: Arc<dyn Fn() -> Instant + Send + Sync>,
    auto_read: bool,
    writes: WriteWindow,
    /// Explicit read/open requests: counted per minute but outside the message gap, so a bot can
    /// mark a command read and reply right after without the reply being refused as too soon.
    receipts: WriteWindow,
    ended: Option<&'static str>,
    pub kickout: Arc<OnceLock<Kickout>>,
    ping_start: Instant,
    last_ping: u64,
    last_setst: Option<i32>,
    away_at: Option<Instant>,
    ping_interval: u64,
    control_dirty: bool,
    // Control traffic is independent of the application's current request.
    pending: HashMap<u32, (Control, Option<Instant>)>,
}

impl Session {
    /// Return the authenticated session and the LOGINLIST reply body.
    pub fn login(cfg: SessionConfig) -> Result<(Self, Document)> {
        Self::login_with_dialer(cfg, tcp)
    }
}

impl<S: TimedStream> Session<S> {
    /// Inject a verified connection factory for both legs, including offline tests.
    pub fn login_with(
        cfg: SessionConfig,
        mut connect: impl FnMut(TlsTarget, Option<RootCertStore>) -> io::Result<LocoConn<S>>,
    ) -> Result<(Self, Document)> {
        // A pre-established TLS connection cannot perform a plaintext CONNECT.
        if cfg.loco_proxy.is_some() {
            return Err(Error::Malformed("LOCO proxy requires a raw dialer"));
        }
        Self::login_routed(cfg, |route, server_name, roots| {
            Ok(connect(TlsTarget { connect_addr: route.addr, server_name }, roots)?)
        })
    }

    /// Inject only the underlying socket. Both legs still perform any configured
    /// CONNECT handshake before the normal verified TLS handshake.
    pub fn login_with_dialer(
        cfg: SessionConfig,
        mut dial: impl FnMut(SocketAddr) -> io::Result<S>,
    ) -> Result<(Self, Document)> {
        Self::login_routed(cfg, |route, server_name, roots| {
            Ok(LocoConn::from_stream(route.open(&mut dial)?, server_name, roots)?)
        })
    }

    fn login_routed(
        mut cfg: SessionConfig,
        mut connect: impl FnMut(&Route, String, Option<RootCertStore>) -> Result<LocoConn<S>>,
    ) -> Result<(Self, Document)> {
        let mut leg = |route: &Route, name: String| -> Result<LocoConn<S>> {
            let mut conn = connect(route, name, cfg.root_store.clone())?;
            conn.trace = cfg.trace.clone().map(|t| match &route.proxied_to {
                Some(authority) => t.via(route.addr, authority.clone()),
                None => t,
            });
            Ok(conn)
        };
        let mut open = |resume: Option<(String, u16)>| -> Result<_> {
            let (host, port) = if let Some(target) = resume {
                target
            } else {
                let (checkin, name) = match &cfg.checkin_target {
                    Some(target) => (
                        Route::from_addr(target.connect_addr, cfg.loco_proxy),
                        target.server_name.clone(),
                    ),
                    None => (Route::new(CHECKIN_NAME, 995, cfg.loco_proxy)?, CHECKIN_NAME.into()),
                };
                let mut ticket = leg(&checkin, name)?;
                let body = winqt::checkin(&cfg.profile, cfg.user_id);
                let request = ticket.next_request("CHECKIN", body.encode());
                ticket.send(&request)?;
                let reply = ticket.recv_until(Instant::now() + REPLY_TIMEOUT)?;
                if reply.header.packet_id != request.header.packet_id {
                    return Err(Error::Malformed("CHECKIN packet id"));
                }
                check_reply(&reply, "CHECKIN")?;
                winqt::checkin_endpoint(&reply.body)?
            };
            let route = Route::new(&host, port, cfg.loco_proxy)?;
            let mut conn = leg(&route, cfg.loco_sni.clone())?;
            conn.set_next_request_id(2);
            Ok((conn, (host, port)))
        };
        // Snapshot only cursors for the login plan. Do not clone cached attachments.
        let previous = SyncState {
            last_log_id: cfg.sync_state.last_log_id.clone(),
            meta_revision: cfg.sync_state.meta_revision.clone(),
            ..Default::default()
        };
        let mut resumed = cfg.resume_target.is_some();
        let mut media = media::Client {
            profile: cfg.profile,
            duuid: cfg.duuid.clone(),
            access: cfg.oauth_token,
            send: match cfg.trace.clone() {
                None => cfg.media_transport,
                Some(trace) => {
                    let mut send = cfg.media_transport;
                    Box::new(move |req| trace.dispatch(req, &mut send))
                }
            },
        };
        let mut http_tick = cfg.http_tick.then(http_tick::State::default);
        if !resumed {
            http_tick = http_tick.and_then(|state| state.login(&mut media, &mut cfg.renewal, cfg.trace.as_ref()));
        }
        let oauth_token = std::mem::take(&mut media.access);
        let (conn, loco_target) = open(cfg.resume_target)?;
        let mut session = Self {
            conn,
            loco_target,
            trace: cfg.trace.clone(),
            renewal: cfg.renewal,
            zert: None,
            subscription: None,
            http_tick,
            media: Some(media),
            queued: VecDeque::new(),
            ping_start: (cfg.room_clock)(),
            last_ping: 0,
            last_setst: None,
            away_at: None,
            control_dirty: false,
            ping_interval: cfg.profile.ping_interval_secs,
            pending: HashMap::new(),
            state: cfg.sync_state,
            user_id: cfg.user_id,
            delays: cfg.delays,
            opened: HashMap::new(),
            room_clock: cfg.room_clock,
            auto_read: cfg.auto_read,
            writes: WriteWindow {
                limits: cfg.write_limits,
                ..Default::default()
            },
            receipts: WriteWindow {
                limits: WriteLimits { min_interval: Duration::ZERO, per_minute: 20 },
                ..Default::default()
            },
            ended: None,
            kickout: cfg.kickout,
        };
        // A host flag saved before a mobile transfer cannot authorize deletion.
        for room in session.state.rooms.values_mut() {
            if let Some(me) = room.members.get_mut(&session.user_id) {
                if me.profile.mt == Some(1) { me.profile.mt = None; }
            }
        }
        let mut login = LoginList {
            duuid: cfg.duuid,
            oauth_token,
            chat_ids: vec![],
            max_ids: vec![],
            last_token_id: 0,
            lbk: 0,
            rp: [0, 0, 0xff, 0xff, 0, 0],
            pcst: 1,
        };
        // Match the LOGINLIST packet before interpreting its status. A control
        // reply interleaved with login may fail with the same status code.
        let mut body = login.to_document(&cfg.profile);
        if resumed { body = body.push("bg", Value::Bool(true)).sorted(); }
        let id = session.send("LOGINLIST", &body)?;
        let (_, reply) = session.wait_matching(&[(id, "LOGINLIST")], Instant::now() + REPLY_TIMEOUT)?;
        let reply = match (check_reply(&reply, "LOGINLIST"), &mut session.renewal) {
            (Ok(()), _) => reply,
            // [추정] Older clients treat -950 as expiration. Not observed on win_qt.
            (Err(Error::Status(-950)), Some(renewal)) => {
                (login.oauth_token, _) = renewal.renew(cfg.trace.as_ref())?;
                drop(session.conn);
                // The opt-in renewal retry always starts a fresh CHECKIN.
                resumed = false;
                (session.conn, session.loco_target) = open(None)?;
                session.pending.clear();
                session.queued.clear();
                session.send_request("LOGINLIST", login.to_document(&cfg.profile))?
            }
            (Err(error), _) => return Err(error),
        };
        session.media.as_mut().unwrap().access = login.oauth_token;
        let start = Instant::now();
        if cfg.post_login && !resumed {
            session.arm_away()?;
        }
        let login = Document::decode(&reply.body)?;
        let mut known = cfg.known_user_ids;
        known.insert(cfg.user_id);
        let plan = session.state.login_plan(&login, &previous, known)?;
        // The PC app skips the zert check on reconnect. An opted-in /listen must be reopened.
        session.start_pilsner(cfg.pilsner_zert && !resumed, cfg.pilsner_listen, cfg.streaming)?;
        if cfg.post_login {
            if resumed {
                session.send_request("GETTOKEN", winqt::gettoken())?;
            } else {
                session.cold_start(start, &plan)?;
            }
            if !plan.chat_ids.is_empty() {
                session.send_request("MCHATLOGS", winqt::mchatlogs(&plan.chat_ids, &plan.sinces))?;
            }
        }
        Ok((session, login))
    }

    /// Renew after an HTTP 401 without disturbing LOCO. Returns whether the
    /// refresh token rotated. No automatic timer or HTTP request replay.
    pub fn renew_token(&mut self) -> Result<bool> {
        self.active()?;
        self.media.as_mut().unwrap().renew(&mut self.renewal, self.trace.as_ref())
    }

    /// Logical LOCO endpoint, independent of the underlying proxy socket.
    pub fn loco_target(&self) -> &(String, u16) {
        &self.loco_target
    }

    pub fn sync_state(&self) -> &SyncState {
        &self.state
    }

    pub fn chat_kind(&self, chat: i64) -> Option<ChatKind> {
        self.state.chat_kind(chat)
    }

    pub fn link_id(&self, chat: i64) -> Option<i64> {
        self.state.link_id(chat)
    }

    /// Quote an exact chat/log pair, including logs restored at login.
    pub fn reply_source(&self, chat_id: i64, log_id: i64) -> Option<&ReplySource> {
        self.state.recent_logs.quote(chat_id, log_id)
    }

    /// Retrieve the original log. Forwarding still checks its type before I/O.
    pub fn forward_source(&self, chat_id: i64, log_id: i64) -> Option<&ChatLog> {
        self.state.recent_logs.get(chat_id, log_id)
            .filter(|log| log.kind != 0 && !log.is_deleted())
    }

    fn cold_start(&mut self, start: Instant, plan: &sync::LoginPlan) -> Result<()> {
        let [presence, metas, members, block, history] = self.delays.post_login;
        self.pace(start, presence)?;
        self.send_request("SETST", winqt::setst(1))?;
        if !plan.metas.is_empty() {
            self.pace(start, metas)?;
            self.send_request("GETMETAS", winqt::getmetas(&plan.metas))?;
        }
        self.pace(start, members)?;
        if let Some(((last, ids), earlier)) = plan.members.split_last() {
            for (chat, users) in earlier {
                self.send_request("MEMBER", winqt::member(*chat, users))?;
            }
            let member = self.conn.next_request("MEMBER", winqt::member(*last, ids).encode());
            let token = self.conn.next_request("GETTOKEN", winqt::gettoken().encode());
            self.conn.send_pair(&member, &token)?;
            self.wait_replies(vec![
                (member.header.packet_id, "MEMBER"),
                (token.header.packet_id, "GETTOKEN"),
            ], Some(*last))?;
        } else {
            self.send_request("GETTOKEN", winqt::gettoken())?;
        }
        self.pace(start, block)?;
        // Neither timeline contains a BLSYNC response. Accept a late one.
        self.control(Control::BlockSync)?;
        if !plan.chat_ids.is_empty() { self.pace(start, history)?; }
        Ok(())
    }

    fn active(&self) -> Result<()> {
        match self.ended {
            Some(method) => Err(Error::SessionEnded(method)),
            None => Ok(()),
        }
    }

    fn arm_away(&mut self) -> Result<()> {
        if !self.delays.away.is_zero() {
            self.away_at = Some((self.room_clock)().checked_add(self.delays.away)
                .ok_or(Error::Malformed("away delay"))?);
        }
        Ok(())
    }

    fn record_write(&mut self) -> Result<()> {
        self.writes.record()?;
        self.user_activity()
    }

    fn user_activity(&mut self) -> Result<()> {
        if !self.delays.away.is_zero() && self.last_setst != Some(1) {
            self.control(Control::Presence(1))?;
        }
        self.arm_away()
    }

    fn send(&mut self, method: &str, body: &Document) -> Result<u32> {
        self.active()?;
        // Check here as well as before opening: KICKED can arrive mid-typing.
        let target_key = match method {
            "WRITE" | "WRITEMEDIA" | "FORWARD" | "ACTION" | "MODIFYMSG" | "DELETEMSG"
            | "REWRITES" => Some("chatId"),
            "SHIP" | "MSHIP" | "SETMEMTYPE" | "KICKMEM" | "KLDELITEM" => Some("c"),
            _ => None,
        };
        if let Some(key) = target_key {
            if winqt::optional_int(body, key)?.is_some_and(|chat| self.state.is_read_only(chat)) {
                return Err(Error::Kicked);
            }
        }
        if method == "UPDATELINK" {
            let li = winqt::optional_int(body, "li")?.ok_or(Error::Malformed("li"))?;
            if self.state.rooms.values().any(|r| r.read_only && r.link_id == Some(li)) {
                return Err(Error::Kicked);
            }
        }
        if matches!(method, "NOTIREAD" | "SYNCMSG") {
            let chat = winqt::optional_int(body, "chatId")?.ok_or(Error::Malformed("chatId"))?;
            if !self.opened.contains_key(&chat) {
                return Err(Error::Malformed("closed room"));
            }
        }
        let bytes = body.encode();
        if matches!(method, "WRITE" | "FORWARD" | "MODIFYMSG" | "DELETEMSG"
            | "SETMEMTYPE" | "KICKMEM" | "KLDELITEM") {
            self.record_write()?;
        }
        // Consume before transport, including on uncertain delivery. Raw callers
        // supply their own ID, so resume immediately after the actual wire value.
        if let ("WRITE" | "WRITEMEDIA", Some(&Value::Int32(id))) = (method, body.get("msgId")) {
            if let Ok(mut counter) = MsgIdCounter::new(id) {
                counter.take();
                self.state.msg_id_counter = Some(counter);
            }
        }
        let packet = self.conn.next_request(method, bytes);
        self.conn.send(&packet)?;
        if let ("SETST", Some(&Value::Int32(st))) = (method, body.get("st")) {
            self.last_setst = Some(st);
        }
        if method == "LOGINLIST" { self.ping_start = (self.room_clock)(); }
        Ok(packet.header.packet_id)
    }

    fn sync_body(&self, chat: i64, cur: i64, max: i64) -> Document {
        let cnt = self.state.recent_logs.count_between(chat, cur, max);
        winqt::syncmsg(chat, cnt, cur, max)
    }

    fn merge_sync(&mut self, chat: i64, packet: &Packet) -> Result<()> {
        let reply = winqt::SyncMsgReply::parse(&Document::decode(&packet.body)?)?;
        if reply.chat_logs.iter().any(|log| log.chat_id != chat) {
            return Err(Error::Malformed("SYNCMSG chatId"));
        }
        if let Some(link) = reply.link_id.filter(|&id| id > 0) {
            self.state.observe_link(chat, link)?;
        }
        let mut edits = Vec::new();
        for log in reply.chat_logs {
            self.state.advance(chat, log.log_id);
            if let Some(feed) = log.feed().filter(|f| f.feed_type == 25) {
                edits.push(feed);
            }
            self.state.history_feed(&log);
            self.state.recent_logs.remember(log);
        }
        for feed in edits {
            self.refresh_edit(chat, &feed)?;
        }
        Ok(())
    }

    fn control(&mut self, control: Control) -> Result<()> {
        let body = match control {
            Control::InfoLink(link) => winqt::infolink(link),
            Control::BlockSync => winqt::blsync(1, 1),
            Control::Ping => winqt::ping(),
            Control::Presence(st) => winqt::setst(st),
            Control::Read { chat, watermark } => self.state.receipt(chat, watermark)?,
            Control::Sync { chat, cur, max } => self.sync_body(chat, cur, max),
            Control::Get { chat, log } => winqt::getmsgs(chat, &[log]),
            Control::Member { chat, user, .. } => winqt::member_request(chat, &[user]),
        };
        let id = self.send(control.method(), &body)?;
        let deadline = (!matches!(control, Control::BlockSync)).then(|| Instant::now() + REPLY_TIMEOUT);
        self.pending.insert(id, (control, deadline));
        Ok(())
    }

    // Coalesce missed ticks without shifting the next boundary or blocking on
    // a second request while the application is already waiting for a reply.
    fn room_ticks(&mut self, mut until: Instant) -> Result<Instant> {
        const PERIOD: u64 = 60;
        let real_now = Instant::now();
        let now = (self.room_clock)();
        let mut due = Vec::new();
        for (&chat, room) in &mut self.opened {
            let Some(last) = &mut room.last_tick else { continue };
            let elapsed = now.saturating_duration_since(room.started);
            let tick = elapsed.as_secs() / PERIOD;
            let offset = elapsed - Duration::from_secs(tick * PERIOD);
            until = until.min(real_now + (Duration::from_secs(PERIOD) - offset));
            if tick > *last {
                *last = tick;
                let max = self.state.last_log(chat);
                if max > room.cur {
                    due.push(Control::Sync { chat, cur: room.cur, max });
                    room.cur = max;
                }
            }
        }
        for control in due {
            self.control(control)?;
        }
        Ok(until)
    }

    /// Control replies can advance cursors even without a visible Push.
    pub fn take_control_update(&mut self) -> bool {
        std::mem::take(&mut self.control_dirty)
    }

    fn receive(&mut self, deadline: Instant) -> Result<Option<Packet>> {
        self.active()?;
        let deadline = self.room_ticks(deadline)?;
        let expires = self.pending.values().filter_map(|(_, time)| *time).min();
        let until = control_deadline(deadline, expires, Instant::now())?;
        let packet = match self.conn.recv_until(until) {
            Ok(packet) => packet,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                if expires.is_some_and(|t| t <= Instant::now()) {
                    return Err(Error::Io(ErrorKind::TimedOut));
                }
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };
        match packet.header.method.as_str() {
            "KICKOUT" => {
                self.ended = Some("KICKOUT");
                let body = Document::decode(&packet.body).unwrap_or_default();
                let _ = self.kickout.set(Kickout {
                    reason: match body.get("reason") { Some(Value::Int32(n)) => Some(*n), _ => None },
                    message: match body.get("errMsg") { Some(Value::String(s)) => Some(s.clone()), _ => None },
                });
            }
            "CHANGESVR" => self.ended = Some("CHANGESVR"),
            _ => (),
        }
        self.active()?;
        if let Some((control, _)) = self.pending.remove(&packet.header.packet_id) {
            check_reply(&packet, control.method())?;
            self.control_dirty |= !matches!(control, Control::Ping | Control::Presence(_) | Control::BlockSync);
            match control {
                Control::InfoLink(link) => self.merge_infolink(i64::from(link), &packet)?,
                Control::Read { chat, watermark } => self.state.read_through(chat, watermark),
                Control::Sync { chat, .. } => self.merge_sync(chat, &packet)?,
                Control::Get { chat, log } => self.merge_getmsgs(chat, log, &packet)?,
                Control::Member { chat, user, join: Some(log) } => {
                    self.state.member_reply(chat, &Document::decode(&packet.body)?, Some((user, log)))?;
                }
                _ => (),
            }
            return Ok(None);
        }
        Ok(Some(packet))
    }

    fn push(&mut self, packet: &Packet) -> Result<()> {
        // Keep the original type-0 log for history counts and edit/delete handling.
        let incoming = if packet.header.method == "FEED" {
            let msg = ChatLog::from_row(&Document::decode(&packet.body)?)?;
            let event = Push::feed(&msg)?;
            if let Push::BotChanged { added: true, bot, .. } = &event {
                // One lookup per new add FEED, none for CHGMETA or history.
                if self.state.recent_logs.get(msg.chat_id, msg.log_id).is_none() {
                    self.control(Control::Member { chat: msg.chat_id, user: bot.user_id, join: None })?;
                }
            }
            if event.member_feed().is_none() {
                self.state.advance(msg.chat_id, msg.log_id);
                if let Some(feed) = msg.feed() {
                    self.refresh_edit(msg.chat_id, &feed)?;
                }
                self.state.recent_logs.remember(msg);
            }
            event
        } else {
            Push::from_packet(packet)?
        };
        if let Some(feed) = incoming.member_feed() {
            let chat = feed.chat_log.chat_id;
            let log = feed.chat_log.log_id;
            let mut refresh = None;
            match &incoming {
                Push::Kicked(_) => {
                    if feed.members[0].user_id != self.user_id {
                        return Err(Error::Malformed("KICKED userId"));
                    }
                    self.mark_read_only(chat);
                }
                Push::SyncMemType(change) if self.state.sync_roles(change)? => {
                    refresh = self.state.wire_link(chat)?;
                }
                _ => (),
            }
            let joined = self.state.membership(&incoming, false);
            self.state.advance(chat, log);
            self.state.recent_logs.remember(feed.chat_log.clone());
            if let Some(link) = refresh {
                self.control(Control::InfoLink(link))?;
            }
            if packet.header.method == "NEWMEM" {
                for user in joined {
                    self.control(Control::Member { chat, user, join: Some(log) })?;
                }
            }
        }
        match &incoming {
            Push::Other { method, body } if method == "CHGMETA" => {
                if let (Ok(Some(chat)), Some(Value::Document(meta))) =
                    (winqt::optional_int(body, "chatId"), body.get("meta"))
                {
                    if let Some(room) = self.state.rooms.get_mut(&chat) {
                        self.control_dirty |= room.apply_meta(meta);
                    }
                }
            }
            Push::Other { method, body } if method == "SYNCCREATE" => {
                self.state.sync_create(body)?;
                self.control_dirty = true;
            }
            Push::SyncLinkUp(link) | Push::LinkUpdated(link) => self.state.link_update(link),
            Push::Bots { chat_id, bots, revision, .. } => {
                if self.state.bots.get(chat_id).is_none_or(|old| old.revision < *revision) {
                    self.state.bots.insert(*chat_id, BotList { revision: *revision, bots: bots.clone() });
                }
            }
            Push::SyncLinkPf(profile) => self.state.profile_change(profile)?,
            Push::Hidden(feed) => {
                self.state.hide(feed);
                if packet.header.method == "REWRITES" {
                    self.state.advance(feed.chat_log.chat_id, feed.chat_log.log_id);
                    self.state.recent_logs.remember(feed.chat_log.clone());
                }
            }
            Push::Reactions { chat_id, log_id, revision, reactions, mine, .. } => {
                if self.state.recent_logs.get(*chat_id, *log_id).is_some() {
                    self.state.recent_logs.update_reactions(*chat_id, *log_id, ReactionState {
                        revision: *revision,
                        reactions: reactions.clone(),
                        mine: mine.clone(),
                    });
                }
            }
            Push::Msg(msg) => {
                if let Some(link) = msg.link_id.filter(|&id| id > 0) {
                    self.state.observe_link(msg.chat_id, link)?;
                }
                if msg.chat_log.kind == 0 {
                    if let Ok(event) = Push::feed(&msg.chat_log) {
                        if let Push::Hidden(feed) = &event {
                            self.state.hide(feed);
                            self.queued.push_back(event);
                        } else if event.member_feed().is_some() {
                            self.state.membership(&event, false);
                            self.queued.push_back(event);
                        }
                    }
                } else {
                    self.state.author(msg.chat_id, msg.chat_log.author_id, msg.log_id, msg.author_nickname.as_deref());
                }
                self.state.advance(msg.chat_id, msg.log_id);
                self.state.recent_logs.remember(msg.chat_log.clone());
                if msg.chat_log.kind == 0 {
                    if let Some(feed) = msg.chat_log.feed() {
                        self.refresh_edit(msg.chat_id, &feed)?;
                    }
                    return Ok(());
                }
                if self.auto_read && msg.chat_log.scope != 2 && self.opened.contains_key(&msg.chat_id) {
                    // Do not recursively wait here: another reply can arrive first.
                    self.control(Control::Read { chat: msg.chat_id, watermark: msg.log_id })?;
                }
            }
            Push::SyncModMsg(edit) => {
                // An unseen target must not qualify itself for a refresh.
                let refresh = self.edit_refresh(edit.chat_id, &edit.feed);
                self.record_edit(edit);
                if let Some(control) = refresh {
                    self.control(control)?;
                }
            }
            Push::SyncDlMsg(delete) => {
                self.state.advance(delete.chat_id, delete.log_id);
                self.state.recent_logs.remember(delete.chat_log.clone());
            }
            Push::DecUnread(read) if read.user_id == self.user_id => {
                self.state.read_through(read.chat_id, read.watermark);
                self.queued.push_back(Push::SelfDecUnread(read.clone()));
                return Ok(());
            }
            _ => (),
        }
        self.queued.push_back(incoming);
        Ok(())
    }

    // Keep handling messages and terminal pushes during typing and startup.
    fn pace(&mut self, start: Instant, delay: Duration) -> Result<()> {
        let until = start.checked_add(delay).ok_or(Error::Malformed("delay"))?;
        while Instant::now() < until {
            if let Some(packet) = self.receive(until)? {
                self.push(&packet)?;
            }
        }
        Ok(())
    }

    fn wait_matching(&mut self, expected: &[(u32, &str)], deadline: Instant) -> Result<(usize, Packet)> {
        while Instant::now() < deadline {
            let Some(packet) = self.receive(deadline)? else {
                continue;
            };
            if let Some(i) = expected.iter().position(|&(id, _)| id == packet.header.packet_id) {
                return Ok((i, packet));
            }
            self.push(&packet)?;
        }
        Err(Error::Io(ErrorKind::TimedOut))
    }

    fn wait_for(&mut self, expected: Vec<(u32, &str)>) -> Result<Packet> {
        self.wait_replies(expected, None)
    }

    fn wait_replies(&mut self, mut expected: Vec<(u32, &str)>, member_chat: Option<i64>) -> Result<Packet> {
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            let (i, packet) = self.wait_matching(&expected, deadline)?;
            let (_, method) = expected.swap_remove(i);
            check_reply(&packet, method)?;
            if let ("MEMBER", Some(chat)) = (method, member_chat) {
                self.state.member_reply(chat, &Document::decode(&packet.body)?, None)?;
            }
            if expected.is_empty() {
                return Ok(packet);
            }
        }
    }

    fn write_request(&mut self, body: Document) -> Result<(Packet, WriteReply)> {
        let kind = winqt::kind(&body)?;
        if matches!(kind, 1 | 26) {
            let Some(Value::String(text)) = body.get("msg") else {
                return Err(Error::Malformed("msg"));
            };
            winqt::validate_text(text)?;
        }
        self.write_validated(body)
    }

    fn write_validated(&mut self, body: Document) -> Result<(Packet, WriteReply)> {
        let chat = winqt::optional_int(&body, "chatId")?.ok_or(Error::Malformed("chatId"))?;
        let message = winqt::optional_int(&body, "msgId")?.ok_or(Error::Malformed("msgId"))?;
        // A delete may have arrived during ACTION or the typing delay.
        if winqt::kind(&body)? == 26 {
            if let Some(Value::String(extra)) = body.get("extra") {
                if let Ok(reply) = winqt::Reply::parse(extra) {
                    self.state.recent_logs.check_source(chat, reply.src_log_id)?;
                }
            }
        }
        self.finish_write("WRITE", body, chat, message)
    }

    fn finish_write(&mut self, method: &str, body: Document, chat: i64, message: i64) -> Result<(Packet, WriteReply)> {
        let id = self.send(method, &body)?;
        let packet = self.wait_for(vec![(id, method)])?;
        let doc = Document::decode(&packet.body)?;
        let reply = WriteReply::parse(&doc)?;
        if chat != reply.chat_id || message != reply.msg_id {
            return Err(Error::Malformed("WRITE identity"));
        }
        let log = reply.confirmed_log(&body, &doc, self.user_id)?;
        if method == "WRITEMEDIA" && log.kind != winqt::kind(&body)? {
            return Err(Error::Malformed("WRITEMEDIA type"));
        }
        if let Some(Value::String(name)) = doc.get("authorNickname") {
            self.state.author(chat, log.author_id, log.log_id, Some(name));
        }
        self.state.advance(reply.chat_id, reply.log_id);
        self.state.recent_logs.remember(log);
        Ok((packet, reply))
    }

    fn forward_request(&mut self, body: Document) -> Result<(Packet, i64)> {
        winqt::validate_forward_type(winqt::kind(&body)?)?;
        let chat = winqt::optional_int(&body, "chatId")?.ok_or(Error::Malformed("chatId"))?;
        let source = winqt::optional_int(&body, "fromLogId")?.ok_or(Error::Malformed("fromLogId"))?;
        if let Some(from) = winqt::optional_int(&body, "fromChatId")? {
            self.state.recent_logs.check_source(from, source)?;
        }
        let id = self.send("FORWARD", &body)?;
        let packet = self.wait_for(vec![(id, "FORWARD")])?;
        let mut reply = ForwardReply::parse(&Document::decode(&packet.body)?)?;
        if reply.chat_id != chat || reply.chat_log.msg_id != source {
            return Err(Error::Malformed("FORWARD identity"));
        }
        if reply.chat_log.author_id == 0 {
            reply.chat_log.author_id = self.user_id;
        }
        self.state.advance(chat, reply.log_id);
        self.state.recent_logs.remember(reply.chat_log);
        Ok((packet, reply.log_id))
    }

    /// Send once. A missing reply leaves delivery uncertain and is never retried.
    /// NOTIREAD and SYNCMSG require an open room, including for raw requests.
    pub fn send_request(&mut self, method: &str, body: Document) -> Result<Packet> {
        if matches!(method, "MODIFYMSG" | "DELETEMSG") {
            return self.change_request(method, body);
        }
        if method == "WRITE" {
            return self.write_request(body).map(|(packet, _)| packet);
        }
        if method == "FORWARD" {
            return self.forward_request(body).map(|(packet, _)| packet);
        }
        if method == "CHATONROOM" {
            return self.room_request(body).map(|(packet, _)| packet);
        }
        if method == "DELETELINK" {
            let chat = self.delete_target(&body)?;
            let id = self.send(method, &body)?;
            let result = self.wait_for(vec![(id, method)]);
            match &result {
                Ok(_) => self.mark_read_only(chat),
                Err(Error::OnlyHostCanDelete) => {
                    if let Some(me) = self.state.rooms.get_mut(&chat)
                        .and_then(|room| room.members.get_mut(&self.user_id))
                    {
                        me.profile.mt = None;
                    }
                }
                _ => (),
            }
            return result;
        }
        let member_chat = if method == "MEMBER" { winqt::optional_int(&body, "chatId")? } else { None };
        let id = self.send(method, &body)?;
        let packet = self.wait_replies(vec![(id, method)], member_chat)?;
        match method {
            "GETMETAS" => self.state.getmetas(&Document::decode(&packet.body)?),
            "CREATELINK" | "CREATE" | "LCHATLIST" | "CHATINFO" | "LOGINLIST" => {
                self.state.room_list(&Document::decode(&packet.body)?)?;
            }
            "INFOLINK" => {
                let Some(Value::Array(ids)) = body.get("lis") else { return Err(Error::Malformed("lis")) };
                let [Value::Int32(li)] = ids.as_slice() else { return Err(Error::Malformed("lis")) };
                self.merge_infolink(i64::from(*li), &packet)?;
            }
            "UPDATELINK" => {
                let link = winqt::OpenLink::from_reply(&Document::decode(&packet.body)?)?;
                if Some(link.link_id) != winqt::optional_int(&body, "li")? {
                    return Err(Error::Malformed("UPDATELINK li"));
                }
                self.state.link_update(&link);
            }
            "JOININFO" => {
                winqt::JoinInfoReply::parse(&Document::decode(&packet.body)?)?;
            }
            "JOINLINK" => {
                let reply = winqt::JoinLinkReply::parse(&Document::decode(&packet.body)?)?;
                if Some(reply.ol.link_id) != winqt::optional_int(&body, "li")?
                    || reply.olu.member.user_id != self.user_id
                {
                    return Err(Error::Malformed("JOINLINK identity"));
                }
                self.state.joined(reply)?;
            }
            "KICKMEM" | "SETMEMTYPE" => {
                let reply = Document::decode(&packet.body)?;
                let chat = winqt::optional_int(&body, "c")?.ok_or(Error::Malformed("c"))?;
                if method == "KICKMEM" {
                    if winqt::optional_int(&reply, "chatId")? != Some(chat)
                        || winqt::optional_int(&reply, "kid")? != winqt::optional_int(&body, "mid")?
                    {
                        return Err(Error::Malformed("KICKMEM identity"));
                    }
                } else if winqt::optional_int(&reply, "c")? != Some(chat)
                    || winqt::optional_int(&reply, "li")? != winqt::optional_int(&body, "li")?
                    || reply.get("mids") != body.get("mids") || reply.get("mts") != body.get("mts")
                {
                    return Err(Error::Malformed("SETMEMTYPE identity"));
                }
                self.push(&packet)?;
            }
            "MCHATLOGS" => {
                for (chat, feed) in self.state.history(&Document::decode(&packet.body)?)? {
                    self.refresh_edit(chat, &feed)?;
                }
            }
            "SYNCMSG" => {
                let chat = winqt::optional_int(&body, "chatId")?.ok_or(Error::Malformed("chatId"))?;
                self.merge_sync(chat, &packet)?;
            }
            _ => (),
        }
        Ok(packet)
    }

    /// Drain queued events first. None indicates the caller's timeout elapsed.
    pub fn next_event(&mut self, timeout: Duration) -> Result<Option<Push>> {
        self.active()?;
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(Error::Malformed("timeout"))?;
        loop {
            let mut until = deadline;
            if self.ping_interval != 0 && !self.pending.values().any(|p| matches!(p.0, Control::Ping)) {
                // Coalesce missed periods without moving the LOGINLIST anchor.
                let elapsed = (self.room_clock)().saturating_duration_since(self.ping_start);
                let tick = elapsed.as_secs() / self.ping_interval;
                if tick > self.last_ping {
                    self.control(Control::Ping)?;
                    self.last_ping = tick;
                    self.run_http_tick()?;
                    continue;
                }
                let offset = elapsed - Duration::from_secs(tick * self.ping_interval);
                let remaining = Duration::from_secs(self.ping_interval) - offset;
                if let Some(wake) = Instant::now().checked_add(remaining) {
                    until = until.min(wake);
                }
            }
            if let Some(due) = self.away_at {
                let remaining = due.saturating_duration_since((self.room_clock)());
                if remaining.is_zero() {
                    self.away_at = None;
                    if self.last_setst == Some(1) {
                        self.control(Control::Presence(2))?;
                    }
                } else if let Some(wake) = Instant::now().checked_add(remaining) {
                    until = until.min(wake);
                }
            }
            if !self.queued.is_empty() {
                self.room_ticks(deadline)?;
                // A queued message can have been superseded while waiting for a reply.
                let original = match self.queued.front() {
                    Some(Push::Msg(msg)) => Some(&msg.chat_log),
                    Some(Push::SyncModMsg(edit)) => Some(&edit.modified_chat_log),
                    _ => None,
                };
                if let Some(log) = original {
                    let recent = &self.state.recent_logs;
                    if log.is_deleted() || recent.check_source(log.chat_id, log.log_id).is_err()
                        || recent.get(log.chat_id, log.log_id).is_some_and(|r| r.revision > log.revision)
                    {
                        self.queued.pop_front();
                        continue;
                    }
                }
                return Ok(self.queued.pop_front());
            }
            if let Some(frame) = self.poll_pilsner() {
                self.room_ticks(deadline)?;
                return Ok(Some(Push::Pilsner(frame)));
            }
            if self.subscription.is_some() {
                until = until.min(Instant::now() + Duration::from_millis(100));
            }
            if let Some(packet) = self.receive(until)? {
                self.push(&packet)?;
            } else if Instant::now() >= deadline {
                // A short caller timeout can expire inside the LOCO read
                // while the HTTP connection has already received an event.
                return Ok(self.poll_pilsner().map(Push::Pilsner));
            }
        }
    }

    fn room_request(&mut self, body: Document) -> Result<(Packet, i64)> {
        let chat = winqt::optional_int(&body, "chatId")?.ok_or(Error::Malformed("chatId"))?;
        let id = self.send("CHATONROOM", &body)?;
        let result = self.wait_for(vec![(id, "CHATONROOM")]);
        if matches!(result, Err(Error::NotMember)) { self.mark_read_only(chat); }
        let packet = result?;
        let doc = Document::decode(&packet.body)?;
        let reply = winqt::ChatOnRoomReply::parse(&doc)?;
        if reply.c.is_some_and(|id| id != chat) {
            return Err(Error::Malformed("CHATONROOM chatId"));
        }
        self.state.room_info(chat, &doc)?;
        if let Some(o) = reply.o {
            // The response is i64, but the next request must always be i32.
            self.state.room_tokens.insert(chat, i32::try_from(o).unwrap_or_default());
        }
        if let Some(last) = reply.l {
            self.state.advance(chat, last);
        }
        let cur = reply.own_watermark(self.user_id).unwrap_or_else(|| self.state.read_position(chat));
        self.state.read_through(chat, cur);
        Ok((packet, cur))
    }

    fn enter_room(&mut self, chat: i64) -> Result<()> {
        self.enter_with_watermark(chat, None)
    }

    // Explicit IPC receipts must not implicitly mark newer logs as read.
    fn enter_with_watermark(&mut self, chat: i64, mark: Option<i64>) -> Result<()> {
        self.active()?;
        if self.state.is_read_only(chat) { return Err(Error::Kicked); }
        if !self.opened.contains_key(&chat) {
            let started = (self.room_clock)();
            let token = self.state.room_tokens.get(&chat).copied().unwrap_or_default();
            let request = if self.state.is_open_chat(chat) {
                let opt = self.state.rooms[&chat].opt.unwrap_or(token);
                winqt::chatonroom_open(chat, opt, token)
            } else {
                winqt::chatonroom(chat, token)
            };
            let previous = self.state.read_position(chat);
            let (_, cur) = self.room_request(request)?;
            // A KICKED push can precede the reply to this very request.
            if self.state.is_read_only(chat) { return Err(Error::Kicked); }
            // OD starts its first history request at zero despite a nonzero own w.
            let cur = if self.chat_kind(chat) == Some(ChatKind::OpenDirect) { previous } else { cur };
            self.opened.insert(chat, OpenRoom { started, last_tick: None, cur });
            if let Err(e) = self.mark_read(chat, mark.unwrap_or_else(|| self.state.last_log(chat))) {
                self.close_room(chat);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Charge an explicit client operation once, independently of automatic receipts.
    pub fn request_read(&mut self, chat: i64, watermark: i64) -> Result<()> {
        self.receipts.record()?;
        if self.opened.contains_key(&chat) {
            self.mark_read(chat, watermark)
        } else {
            self.enter_with_watermark(chat, Some(watermark))?;
            self.close_room(chat);
            Ok(())
        }
    }

    /// Host-only: make an open chat member a sub-host (4) or a regular member (2).
    /// Host transfer (1) is not offered: the server blocks re-transfer for 24 hours.
    pub fn set_member_type(&mut self, chat_id: i64, user_id: i64, member_type: i32) -> Result<()> {
        self.active()?;
        if user_id <= 0 || !matches!(member_type, 2 | 4) { return Err(Error::Malformed("member type")); }
        let link = self.state.wire_link(chat_id)?.ok_or(Error::Malformed("open chat li"))?;
        self.send_request("SETMEMTYPE", winqt::setmemtype(chat_id, link, &[(user_id, member_type)]))?;
        Ok(())
    }

    /// Host-only: remove a member. The server keeps them on the kicked list (no rejoin)
    /// until `unkick_member` with the returned `kid`.
    pub fn kick_member(&mut self, chat_id: i64, user_id: i64) -> Result<i64> {
        self.active()?;
        if user_id <= 0 || user_id == self.user_id { return Err(Error::Malformed("kick target")); }
        let link = self.state.wire_link(chat_id)?.ok_or(Error::Malformed("open chat li"))?;
        let packet = self.send_request("KICKMEM", winqt::kickmem(chat_id, link, user_id, false))?;
        winqt::optional_int(&Document::decode(&packet.body)?, "kid")?.ok_or(Error::Malformed("kid"))
    }

    /// Host-only: take an entry off the kicked list so that member may join again.
    pub fn unkick_member(&mut self, chat_id: i64, kid: i64) -> Result<()> {
        self.active()?;
        if kid <= 0 { return Err(Error::Malformed("kid")); }
        let link = self.state.wire_link(chat_id)?.ok_or(Error::Malformed("open chat li"))?;
        self.send_request("KLDELITEM", winqt::kldelitem(chat_id, kid, link))?;
        Ok(())
    }

    pub fn request_open(&mut self, chat: i64) -> Result<()> {
        self.receipts.record()?;
        self.open_room(chat)
    }

    /// Open for listening. Receipts do not advance the SYNCMSG cursor.
    pub fn open_room(&mut self, chat_id: i64) -> Result<()> {
        self.enter_room(chat_id)?;
        // Neither OM open in winqt_openchat was followed by SYNCMSG.
        if self.chat_kind(chat_id) == Some(ChatKind::OpenMulti) { return Ok(()); }
        let Some(room) = self.opened.get(&chat_id) else { return Ok(()) };
        if room.last_tick.is_some() {
            return Ok(());
        }
        let max = self.state.last_log(chat_id);
        let body = self.sync_body(chat_id, room.cur, max);
        if let Err(e) = self.send_request("SYNCMSG", body) {
            self.close_room(chat_id);
            return Err(e);
        }
        if let Some(room) = self.opened.get_mut(&chat_id) {
            room.cur = max;
            room.last_tick = Some(0);
        }
        Ok(())
    }

    /// Stop automatic receipts and synchronization without sending a packet.
    pub fn close_room(&mut self, chat_id: i64) {
        self.opened.remove(&chat_id);
    }

    /// Announce one typing interval. Call again while composing a longer message.
    pub fn typing(&mut self, chat_id: i64) -> Result<()> {
        self.active()?;
        let body = match self.state.wire_link(chat_id)? {
            Some(link) => winqt::action_open(chat_id, link),
            None => winqt::action(chat_id, 1),
        };
        if self.state.is_read_only(chat_id) { return Err(Error::Kicked); }
        self.user_activity()?;
        self.send_request("ACTION", body)?;
        Ok(())
    }

    pub fn send_mention(&mut self, chat_id: i64, user_id: i64, nickname: &str, rest: &str) -> Result<WriteReply> {
        if user_id <= 0 || nickname.trim().is_empty() {
            return Err(Error::Malformed("mention"));
        }
        let delay = self.delays.typing_time(&format!("@{nickname} {rest}"));
        self.send_message(chat_id, delay, |id| winqt::write_mention(chat_id, user_id, nickname, rest, id))
    }

    /// A comment uses a thread parent, independently of type-26 quoted replies.
    pub fn send_comment(
        &mut self, chat_id: i64, parent: i64, text: &str, scope: winqt::CommentScope,
    ) -> Result<WriteReply> {
        self.active()?;
        winqt::validate_text(text)?;
        if parent <= 0 { return Err(Error::Malformed("threadId")); }
        self.state.recent_logs.check_source(chat_id, parent)?;
        self.writes.check(Instant::now())?;
        self.enter_room(chat_id)?;
        self.pace(Instant::now(), self.delays.typing_time(text))?;
        self.state.recent_logs.check_source(chat_id, parent)?;
        let id = self.state.msg_id_counter.get_or_insert_default().peek();
        let (_, reply) = self.write_request(winqt::write_comment(chat_id, parent, text, scope, id))?;
        if scope == winqt::CommentScope::AlsoInRoom {
            self.mark_read(chat_id, reply.log_id)?;
        }
        Ok(reply)
    }

    pub fn send_text(&mut self, chat_id: i64, text: &str) -> Result<WriteReply> {
        winqt::validate_text(text)?;
        self.send_message(chat_id, self.delays.typing_time(text), |id| {
            winqt::write(chat_id, text, id)
        })
    }

    pub fn send_raw(
        &mut self, chat_id: i64, kind: i32, msg: &str, extra: Option<&serde_json::Value>,
    ) -> Result<WriteReply> {
        let extra = winqt::validate_raw(kind, msg, extra)?;
        self.send_message(chat_id, self.delays.typing_time(msg), |id| {
            winqt::write_raw(chat_id, kind, msg, extra, id)
        })
    }

    /// Send an observed desktop type-20 sticker. Large stickers are receive-only.
    pub fn send_emoticon(
        &mut self,
        chat_id: i64,
        spec: &EmoticonSpec,
        text: Option<&str>,
    ) -> Result<WriteReply> {
        spec.validate_send()?;
        self.send_message(chat_id, self.delays.emoticon, |id| {
            winqt::write_emoticon(chat_id, spec, text, id)
        })
    }

    pub fn send_reply(
        &mut self,
        chat_id: i64,
        source: &ReplySource,
        text: &str,
        emoticon: Option<&EmoticonSpec>,
    ) -> Result<WriteReply> {
        winqt::validate_text(text)?;
        self.state.recent_logs.check_source(chat_id, source.log_id)?;
        if let Some(spec) = emoticon {
            spec.validate_send()?;
        }
        self.send_message(chat_id, self.delays.typing_time(text), |id| {
            winqt::write_reply(chat_id, source, text, emoticon, id)
        })
    }

    /// Share a log without opening the target room or changing its read watermark.
    pub fn forward(&mut self, chat_id: i64, source: &ChatLog) -> Result<i64> {
        self.active()?;
        if source.chat_id <= 0 || source.log_id <= 0 || chat_id <= 0 {
            return Err(Error::Malformed("forward source or target"));
        }
        source.validate_forward()?;
        self.state.recent_logs.check_source(source.chat_id, source.log_id)?;
        self.writes.check(Instant::now())?;
        self.pace(Instant::now(), self.delays.emoticon)?;
        // An edit or deletion can arrive during selection.
        let recent = &self.state.recent_logs;
        recent.check_source(source.chat_id, source.log_id)?;
        let source = recent.get(source.chat_id, source.log_id).unwrap_or(source);
        if source.kind == 1 {
            let id = self.state.msg_id_counter.get_or_insert_default().peek();
            let body = winqt::write_share(chat_id, &source.message, id);
            return self.write_request(body).map(|(_, reply)| reply.log_id);
        }
        let body = winqt::try_forward(chat_id, source)?;
        self.forward_request(body).map(|(_, log_id)| log_id)
    }

    fn begin_message(&mut self, chat_id: i64, delay: Duration) -> Result<()> {
        self.active()?;
        self.writes.check(Instant::now())?;
        self.enter_room(chat_id)?;
        // Simulate a short typing session. WRITE itself does not require ACTION.
        self.typing(chat_id)?;
        self.pace(Instant::now(), delay)?;
        Ok(())
    }

    /// [관찰] The official client sends no ACTION (typing) before SHIP/MSHIP.
    pub(crate) fn begin_media(&mut self, chat_id: i64, delay: Duration) -> Result<()> {
        self.active()?;
        self.writes.check(Instant::now())?;
        self.enter_room(chat_id)?;
        self.pace(Instant::now(), delay)?;
        Ok(())
    }

    fn send_message(
        &mut self,
        chat_id: i64,
        delay: Duration,
        build: impl FnOnce(i32) -> Document,
    ) -> Result<WriteReply> {
        self.begin_message(chat_id, delay)?;
        let id = self.state.msg_id_counter.get_or_insert_default().peek();
        // Each builder's caller validates before opening. Raw WRITE permits attachment-only content.
        let (_, reply) = self.write_validated(build(id))?;
        self.mark_read(chat_id, reply.log_id)?;
        Ok(reply)
    }

    /// Explicitly acknowledge a log in an open room, even with auto_read disabled.
    pub fn mark_read(&mut self, chat_id: i64, watermark: i64) -> Result<()> {
        self.send_request("NOTIREAD", self.state.receipt(chat_id, watermark)?)?;
        self.state.read_through(chat_id, watermark);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipts_have_no_gap_so_a_reply_can_follow_a_read() {
        let mut receipts = WriteWindow { limits: WriteLimits { min_interval: Duration::ZERO, per_minute: 20 }, ..Default::default() };
        let writes = WriteWindow::default();
        let now = Instant::now();
        for _ in 0..20 { receipts.record().unwrap(); }
        assert_eq!(receipts.record(), Err(Error::RateLimited));
        // A read never touches the message window: the first message right after it is allowed.
        assert!(writes.attempts.is_empty());
        let mut writes = writes;
        writes.check(now).unwrap();
    }

    #[test]
    fn ping_reply_deadline_survives_short_polls() {
        let now = Instant::now();
        let expires = now + REPLY_TIMEOUT;
        let poll = now + Duration::from_millis(100);
        assert_eq!(control_deadline(poll, Some(expires), now), Ok(poll));
        assert_eq!(control_deadline(expires + REPLY_TIMEOUT, Some(expires), now), Ok(expires));
        assert_eq!(control_deadline(expires + REPLY_TIMEOUT, Some(expires), expires), Err(Error::Io(ErrorKind::TimedOut)));
    }

    #[test]
    fn defaults_apply_across_a_rolling_minute() {
        let mut window = WriteWindow::default();
        let start = Instant::now();
        for i in 0..10 {
            let now = start + Duration::from_millis(i * 1500);
            window.check(now).unwrap();
            window.attempts.push_back(now);
            assert_eq!(window.check(now + Duration::from_millis(1499)), Err(Error::RateLimited));
        }
        assert_eq!(window.check(start + Duration::from_millis(59999)), Err(Error::RateLimited));
        window.check(start + Duration::from_secs(60)).unwrap();
        assert_eq!(window.attempts.len(), 9);
    }

    #[test]
    fn typing_uses_characters_with_floor_and_ceiling() {
        let delays = Delays::default();
        assert_eq!(delays.typing_time("a"), Duration::from_secs(1));
        assert_eq!(delays.typing_time(&"한".repeat(10)), Duration::from_millis(1200));
        assert_eq!(delays.typing_time(&"a".repeat(51)), Duration::from_secs(6));
        assert_eq!(Delays::ZERO.typing_time("a"), Duration::ZERO);
    }
}
