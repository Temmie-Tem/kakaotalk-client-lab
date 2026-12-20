//! Optional local debugging transport. Only the application reads the environment.
use super::{default_root_store, LocoConn, TimedStream};
use crate::{Error, Result};
use rustls::pki_types::{pem::PemObject, CertificateDer, ServerName};
use rustls::RootCertStore;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Default)]
pub struct TransportConfig {
    proxy: Option<SocketAddr>,
    proxy_loco: bool,
    roots: Option<Arc<RootCertStore>>,
}

impl TransportConfig {
    /// Restrict CONNECT to a literal loopback endpoint. Pin localhost to IPv4
    /// so resolver configuration cannot redirect debugging traffic.
    pub fn new(proxy: Option<&str>, proxy_loco: bool, ca: Option<&Path>) -> Result<Self> {
        let proxy = proxy.map(local_addr).transpose()?;
        if proxy_loco && proxy.is_none() {
            return Err(Error::InvalidProxy);
        }
        Ok(Self {
            proxy,
            proxy_loco,
            roots: ca.map(load_roots).transpose()?.map(Arc::new),
        })
    }

    pub(crate) fn roots(&self) -> Option<RootCertStore> {
        self.roots.as_deref().cloned()
    }

    pub(crate) fn http_proxy(&self) -> Option<SocketAddr> {
        self.proxy
    }

    pub(crate) fn loco_proxy(&self) -> Option<SocketAddr> {
        self.proxy.filter(|_| self.proxy_loco)
    }

    /// Also usable for a standalone booking connection. The endpoint and
    /// the verified TLS name can differ, as they do for the main LOCO leg.
    pub fn connect_loco(&self, host: &str, port: u16, server_name: String) -> Result<LocoConn> {
        let route = Route::new(host, port, self.loco_proxy())?;
        Ok(LocoConn::from_stream(route.open(tcp)?, server_name, self.roots())?)
    }
}

fn load_roots(path: &Path) -> Result<RootCertStore> {
    let mut roots = default_root_store();
    let before = roots.len();
    let file = std::fs::File::open(path)?;
    for cert in CertificateDer::pem_reader_iter(file) {
        roots.add(cert.map_err(|_| Error::InvalidCa)?).map_err(|_| Error::InvalidCa)?;
    }
    if roots.len() == before { return Err(Error::InvalidCa); }
    Ok(roots)
}

fn local_addr(input: &str) -> Result<SocketAddr> {
    let (host, port) = input.rsplit_once(':').ok_or(Error::InvalidProxy)?;
    let port = port.parse::<u16>().ok().filter(|&n| n != 0 && port.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(Error::InvalidProxy)?;
    match host {
        "127.0.0.1" | "localhost" => Ok((Ipv4Addr::LOCALHOST, port).into()),
        "[::1]" | "::1" => Ok((Ipv6Addr::LOCALHOST, port).into()),
        _ => Err(Error::InvalidProxy),
    }
}

pub(crate) fn tcp(addr: SocketAddr) -> io::Result<TcpStream> {
    let timeout = Duration::from_secs(30);
    let socket = TcpStream::connect_timeout(&addr, timeout)?;
    socket.set_read_timeout(Some(timeout))?;
    socket.set_write_timeout(Some(timeout))?;
    Ok(socket)
}

pub(crate) struct Route {
    pub addr: SocketAddr,
    pub proxied_to: Option<String>,
}

impl Route {
    pub fn from_addr(addr: SocketAddr, proxy: Option<SocketAddr>) -> Self {
        match proxy {
            Some(peer) => Self { addr: peer, proxied_to: Some(addr.to_string()) },
            None => Self { addr, proxied_to: None },
        }
    }

    pub fn new(host: &str, port: u16, proxy: Option<SocketAddr>) -> Result<Self> {
        if let Some(addr) = proxy {
            // CHECKIN can return an independent host string. Validate it before
            // interpolating into either line of the CONNECT request.
            ServerName::try_from(host).map_err(|_| Error::Malformed("CONNECT host"))?;
            let authority = if host.contains(':') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            };
            return Ok(Self { addr, proxied_to: Some(authority) });
        }
        let addr = (host, port).to_socket_addrs()?.next().ok_or(Error::Malformed("empty address list"))?;
        Ok(Self { addr, proxied_to: None })
    }

    pub fn open<S: TimedStream>(&self, dial: impl FnOnce(SocketAddr) -> io::Result<S>) -> Result<S> {
        let mut stream = dial(self.addr)?;
        if let Some(authority) = &self.proxied_to {
            connect(&mut stream, authority)?;
        }
        Ok(stream)
    }
}

fn connect(stream: &mut (impl Read + Write), authority: &str) -> Result<()> {
    write!(stream, "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n")?;
    stream.flush()?;
    // Consume exactly through CRLF CRLF, never buffering bytes from the tunnel.
    let mut reader = io::BufReader::with_capacity(1, stream);
    let mut budget = 16 * 1024;
    let status = crate::http::status_line(&mut reader, &mut budget)?;
    if status != 200 { return Err(Error::ProxyStatus(status)); }
    crate::http::fields(&mut reader, &mut budget)?;
    Ok(())
}
