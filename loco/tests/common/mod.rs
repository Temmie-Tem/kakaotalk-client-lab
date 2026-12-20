//! Test-only local TLS identities and socket-denied fallback.

use std::cell::Cell;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use loco::transport::TimedStream;
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::{RootCertStore, ServerConfig, ServerConnection};

pub const EPERM: i32 = 1;
pub const TIMEOUT: Duration = Duration::from_secs(10);

pub fn server(cert_name: &str, roots: &mut RootCertStore) -> ServerConnection {
    server_alpn(cert_name, roots, vec![])
}

pub fn server_alpn(cert_name: &str, roots: &mut RootCertStore, protocols: Vec<Vec<u8>>) -> ServerConnection {
    let identity = rcgen::generate_simple_self_signed(vec![cert_name.to_owned()]).unwrap();
    let cert = identity.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der());
    roots.add(cert.clone()).unwrap();
    // Match the client: only ring is vendored, without post-quantum groups.
    #[expect(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut config = ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .unwrap();
    config.alpn_protocols = protocols;
    ServerConnection::new(config.into()).unwrap()
}

// A reader thread lets the test impose the same read deadlines on anonymous
// pipes as on TCP. All TLS and session logic stays on the two endpoint threads.
pub struct Pipes {
    input: Receiver<io::Result<Vec<u8>>>,
    buffered: io::Cursor<Vec<u8>>,
    output: io::PipeWriter,
    timeout: Cell<Duration>,
}

impl Pipes {
    pub fn pair() -> (Self, Self) {
        let (rx, tx) = io::pipe().unwrap();
        let (other_rx, other_tx) = io::pipe().unwrap();
        (Self::new(rx, other_tx), Self::new(other_rx, tx))
    }

    fn new(mut reader: io::PipeReader, output: io::PipeWriter) -> Self {
        let (tx, input) = mpsc::channel();
        thread::spawn(move || {
            let mut buf = [0; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(Ok(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        Self {
            input,
            buffered: io::Cursor::new(Vec::new()),
            output,
            timeout: Cell::new(TIMEOUT),
        }
    }
}

impl Read for Pipes {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.buffered.read(buf)?;
        if n != 0 || buf.is_empty() {
            return Ok(n);
        }
        match self.input.recv_timeout(self.timeout.get()) {
            Ok(chunk) => self.buffered = io::Cursor::new(chunk?),
            Err(RecvTimeoutError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
            Err(RecvTimeoutError::Disconnected) => return Ok(0),
        }
        self.buffered.read(buf)
    }
}

impl Write for Pipes {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

impl TimedStream for Pipes {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.timeout.set(timeout.unwrap_or(TIMEOUT));
        Ok(())
    }
}
