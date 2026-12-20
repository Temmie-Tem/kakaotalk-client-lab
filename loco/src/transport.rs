//! Blocking LOCO over certificate-verified TLS 1.3.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::{Error, Packet, Producer};

#[derive(Clone)]
pub struct TlsTarget {
    pub connect_addr: SocketAddr,
    /// TLS identity for SNI and certificate verification.
    pub server_name: String,
}

/// Blocking streams that can bound each read by the remaining session deadline.
pub trait TimedStream: Read + Write {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;

    /// Actual peer, if the transport has a network endpoint.
    fn remote_addr(&self) -> Option<SocketAddr> { None }
}

impl TimedStream for TcpStream {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, timeout)
    }

    fn remote_addr(&self) -> Option<SocketAddr> { self.peer_addr().ok() }
}

pub fn default_root_store() -> RootCertStore {
    RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
}

fn tls_versions(server_name: &str) -> &'static [&'static rustls::SupportedProtocolVersion] {
    static VERSIONS: [&rustls::SupportedProtocolVersion; 2] =
        [&rustls::version::TLS13, &rustls::version::TLS12];
    // [관찰] kage.talk.kakao.com (media upload) only negotiates TLS 1.2.
    if server_name == "kage.talk.kakao.com" { &VERSIONS } else { &VERSIONS[..1] }
}

#[test]
fn only_kage_allows_tls12() {
    use rustls::ProtocolVersion::{TLSv1_2, TLSv1_3};
    let versions = |name| tls_versions(name).iter().map(|v| v.version).collect::<Vec<_>>();
    assert_eq!(versions("kage.talk.kakao.com"), [TLSv1_3, TLSv1_2]);
    for name in ["kakao.com", "talk-pilsner.kakao.com", "talkboard.kakao.com",
                 "katalk.kakao.com", "other.kage.talk.kakao.com"] {
        assert_eq!(versions(name), [TLSv1_3]);
    }
}

pub(crate) fn verified_tls<S: Read + Write>(
    mut stream: S,
    server_name: String,
    root_store: Option<RootCertStore>,
    alpn: Vec<Vec<u8>>,
) -> io::Result<StreamOwned<ClientConnection, S>> {
    let versions = tls_versions(&server_name);
    let name = ServerName::try_from(server_name)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    // ring is the only vendored provider. rustls flags its lack of post-quantum groups.
    #[expect(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(versions)
        .map_err(io::Error::other)?
        .with_root_certificates(root_store.unwrap_or_else(default_root_store))
        .with_no_client_auth();
    config.alpn_protocols = alpn;
    let mut tls = ClientConnection::new(config.into(), name).map_err(io::Error::other)?;
    while tls.is_handshaking() {
        tls.complete_io(&mut stream)?;
    }
    Ok(StreamOwned::new(tls, stream))
}

pub struct LocoConn<S: Read + Write = TcpStream> {
    stream: StreamOwned<ClientConnection, S>,
    producer: Producer,
    next_id: u32,
    pub(crate) trace: Option<crate::Trace>,
}

fn invalid_frame(error: Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

impl LocoConn {
    /// Pass None for WebPKI roots, or a replacement store.
    pub fn connect(
        target: TlsTarget,
        root_store: impl Into<Option<RootCertStore>>,
    ) -> io::Result<Self> {
        let timeout = Duration::from_secs(30);
        let socket = TcpStream::connect_timeout(&target.connect_addr, timeout)?;
        socket.set_read_timeout(Some(timeout))?;
        socket.set_write_timeout(Some(timeout))?;
        Self::from_stream(socket, target.server_name, root_store)
    }

    /// Per socket read, initially 30 seconds. None disables the timeout.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.sock.set_read_timeout(timeout)
    }
}

impl<S: Read + Write> LocoConn<S> {
    /// Complete a verified TLS handshake on an already connected stream.
    pub fn from_stream(
        stream: S,
        server_name: String,
        root_store: impl Into<Option<RootCertStore>>,
    ) -> io::Result<Self> {
        Ok(Self {
            stream: verified_tls(stream, server_name, root_store.into(), vec![])?,
            producer: Producer::default(),
            next_id: 1,
            trace: None,
        })
    }

    /// Continue numbering across connections, e.g. LOGINLIST after CHECKIN.
    pub fn set_next_request_id(&mut self, id: u32) {
        self.next_id = id;
    }

    pub fn next_request(&mut self, method: &str, body: Vec<u8>) -> Packet {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        Packet::request(id, method, body)
    }

    pub fn send(&mut self, packet: &Packet) -> io::Result<()> {
        let frame = packet.encode(0).map_err(invalid_frame)?;
        self.stream.write_all(&frame)?;
        self.stream.flush()?;
        if let Some(t) = &self.trace { t.packet("send", packet); }
        Ok(())
    }

    /// Submit adjacent LOCO frames to rustls together, without a flush between them.
    pub(crate) fn send_pair(&mut self, first: &Packet, second: &Packet) -> io::Result<()> {
        let mut bytes = first.encode(0).map_err(invalid_frame)?;
        bytes.extend(second.encode(0).map_err(invalid_frame)?);
        self.stream.write_all(&bytes)?;
        self.stream.flush()?;
        if let Some(t) = &self.trace {
            t.packet("send", first);
            t.packet("send", second);
        }
        Ok(())
    }

    /// Return one packet in wire order, including unsolicited pushes.
    pub fn recv(&mut self) -> io::Result<Packet> {
        self.recv_with(|_| Ok(()))
    }

    pub(crate) fn recv_until(&mut self, deadline: Instant) -> io::Result<Packet>
    where
        S: TimedStream,
    {
        self.recv_with(|socket| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            socket.set_read_timeout(Some(remaining))
        })
    }

    fn recv_with(&mut self, before_read: impl Fn(&S) -> io::Result<()>) -> io::Result<Packet> {
        let mut buf = [0; 16 * 1024];
        loop {
            if let Some(packet) = self.producer.next_packet().map_err(invalid_frame)? {
                if let Some(t) = &self.trace { t.packet("recv", &packet); }
                return Ok(packet);
            }
            before_read(&self.stream.sock)?;
            let n = self.stream.read(&mut buf)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.producer.append(&buf[..n]).map_err(invalid_frame)?;
        }
    }
}
