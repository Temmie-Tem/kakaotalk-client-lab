//! The optional GETs share the same HTTP client as media preparation.
use super::{Session, SessionConfig, TimedStream};
use crate::http::{Client, Request, Response, StreamHandler};
use crate::winqt::{pilsner::Decoder, pilsner_headers, PilsnerFrame, ZertStatus, PILSNER};
use crate::{Error, Result, Trace};
use std::sync::{mpsc, Arc, Mutex, Weak};

const ZERT: &str = "/zert/cert/v1/status/by-session";

// Keep the existing request-only callback API for uploads and offline fixtures.
// Replacing that callback drops its client, so the weak reference can never
// silently dial a separate network transport for a fixture's /listen.
pub(super) trait StreamingClient: Send + Sync {
    fn open(&self, req: &Request<'_>, listener: Box<dyn StreamHandler>) -> Result<Response>;
    fn poll(&self);
}

impl<S: TimedStream + Send> StreamingClient for Mutex<Client<S>> {
    fn open(&self, req: &Request<'_>, listener: Box<dyn StreamHandler>) -> Result<Response> {
        self.lock().unwrap().stream(req, listener)
    }

    fn poll(&self) {
        self.lock().unwrap().poll();
    }
}

impl SessionConfig {
    /// Install a persistent HTTP client for media, ordinary requests and /listen.
    pub fn set_media_client<S: TimedStream + Send + 'static>(&mut self, client: Client<S>) {
        let (send, streaming) = transport(client);
        self.media_transport = send;
        self.streaming = streaming;
    }
}

pub(super) fn transport<S: TimedStream + Send + 'static>(
    client: Client<S>,
) -> (super::HttpTransport, Weak<dyn StreamingClient>) {
    let client = Arc::new(Mutex::new(client));
    let streaming: Weak<dyn StreamingClient> = Arc::downgrade(&client) as Weak<_>;
    let send: super::HttpTransport = Box::new(move |req| {
        let mut client = client.lock().unwrap();
        let response = client.send(req)?;
        if req.host == PILSNER && req.path == ZERT { client.retain_connection(PILSNER); }
        Ok(response)
    });
    (send, streaming)
}

struct Listener {
    decoder: Decoder,
    events: mpsc::Sender<PilsnerFrame>,
    trace: Option<Trace>,
}

impl StreamHandler for Listener {
    fn data(&mut self, bytes: &[u8]) -> Result<()> {
        let Self { decoder, events, trace } = self;
        decoder.feed(bytes, |frame| {
            if let Some(t) = trace { t.pilsner(&frame); }
            // HTTP/2 limits unpolled bytes. Never block a POST on its own caller.
            events.send(frame).map_err(|_| Error::SessionEnded("Pilsner receiver closed"))
        })
    }

    fn end(&mut self, error: Option<Error>) {
        let reason = error.or_else(|| self.decoder.finish().err());
        log_end(self.trace.as_ref(), reason.as_ref());
    }
}

fn log_end(trace: Option<&Trace>, error: Option<&Error>) {
    let reason = error.map_or_else(|| "END_STREAM".into(), ToString::to_string);
    crate::local::log(format_args!("PILSNER /listen ended ({reason})"));
    if let Some(t) = trace { t.pilsner_end(&reason); }
}

pub(super) struct Subscription {
    client: Option<Arc<dyn StreamingClient>>,
    events: mpsc::Receiver<PilsnerFrame>,
}

impl<S: TimedStream> Session<S> {
    pub(super) fn start_pilsner(&mut self, zert: bool, listen: bool, streaming: Weak<dyn StreamingClient>) -> Result<()> {
        if !zert && !listen { return Ok(()); }
        let media = self.media.as_ref().unwrap();
        let auth = format!("{}-{}", media.access, media.duuid);
        let profile = media.profile;
        let get = |path| Request {
            method: "GET", host: PILSNER, path, body: vec![],
            headers: pilsner_headers(&profile, "*/*", &auth, None),
        };
        if zert {
            let response = self.send_http(&get(ZERT))?;
            if response.status != 200 { return Err(Error::HttpStatus(response.status)); }
            let status: ZertStatus = serde_json::from_slice(&response.body)
                .map_err(|_| Error::Malformed("Pilsner zert status"))?;
            crate::local::log(format_args!("PILSNER zert status={}", status.status));
            self.zert = Some(status);
        }
        if listen {
            let mut req = get("/listen");
            req.headers.insert(1, ("talk-last-subscribed", "0".into()));
            let (tx, events) = mpsc::channel();
            let mut listener = Listener { decoder: Decoder::default(), events: tx, trace: self.trace.clone() };
            let client = streaming.upgrade();
            if let Some(http) = &client {
                let open = |r: &Request<'_>| http.open(r, Box::new(listener));
                let result = match &self.trace {
                    Some(t) => t.dispatch(&req, open),
                    None => open(&req),
                };
                match result {
                    Ok(r) if r.status == 200 => (),
                    Ok(r) => return Err(Error::HttpStatus(r.status)),
                    Err(e @ Error::H2Reset(_)) => {
                        log_end(self.trace.as_ref(), Some(&e));
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                }
            } else {
                // Request-only fixtures can supply a finite response body.
                let r = self.send_http(&req)?;
                if r.status != 200 { return Err(Error::HttpStatus(r.status)); }
                listener.data(&r.body)?;
                listener.end(None);
            }
            self.subscription = Some(Subscription { client, events });
        }
        Ok(())
    }

    pub fn zert_status(&self) -> Option<&ZertStatus> { self.zert.as_ref() }

    /// Deliver all queued events plus one bounded idle probe. Used by
    /// one-shot actions that don't otherwise call next_event.
    pub fn drain_pilsner(&mut self, mut emit: impl FnMut(PilsnerFrame)) {
        if let Some(subscription) = &self.subscription {
            subscription.events.try_iter().for_each(&mut emit);
            if let Some(client) = &subscription.client { client.poll(); }
            subscription.events.try_iter().for_each(emit);
        }
    }

    /// Drain one pending event, probing the existing stream briefly if idle.
    /// No LOCO traffic, new connections or retries.
    pub fn poll_pilsner(&mut self) -> Option<PilsnerFrame> {
        let subscription = self.subscription.as_ref()?;
        let mut next = subscription.events.try_recv();
        if matches!(next, Err(mpsc::TryRecvError::Empty)) {
            if let Some(client) = &subscription.client { client.poll(); }
            next = subscription.events.try_recv();
        }
        if matches!(next, Err(mpsc::TryRecvError::Disconnected)) { self.subscription = None; }
        next.ok()
    }
}
