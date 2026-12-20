//! Shared two-connection fake server, with the same scenario over TCP or pipes.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;

use crate::common::{server, Pipes, EPERM, TIMEOUT};
use loco::bson::{Document, Value};
use loco::frame::HEADER_SIZE;
use loco::profile::WIN_QT;
use loco::session::{Session, SessionConfig, SyncState};
use loco::transport::{LocoConn, TimedStream, TlsTarget};
use loco::{winqt, Header, Packet};
use rustls::{RootCertStore, ServerConnection, StreamOwned};

const TICKET: &str = "ticket-loco.kakao.com";

pub fn request(stream: &mut impl Read, id: u32, method: &str) -> Document {
    let mut bytes = [0; HEADER_SIZE];
    stream.read_exact(&mut bytes).unwrap();
    let header = Header::parse(&bytes, 0).unwrap();
    assert_eq!(header.packet_id, id);
    assert_eq!(header.method, method);
    let mut body = vec![0; header.body_len as usize];
    stream.read_exact(&mut body).unwrap();
    Document::decode(&body).unwrap()
}

pub fn frame(id: u32, method: &str, doc: Document) -> Vec<u8> {
    Packet::request(id, method, doc.encode()).encode(0).unwrap()
}

pub fn status(n: i32) -> Document {
    Document::new().push("status", Value::Int32(n))
}

pub fn ticket<S: Read + Write>(mut stream: StreamOwned<ServerConnection, S>, addr: SocketAddr, user_id: i64) {
    assert_eq!(request(&mut stream, 1, "CHECKIN"), winqt::checkin(&WIN_QT, user_id));
    assert_eq!(stream.conn.server_name(), Some(TICKET));
    let route = status(0)
        .push("host", Value::String(addr.ip().to_string()))
        .push("port", Value::Int32(addr.port().into()));
    stream.write_all(&frame(1, "CHECKIN", route)).unwrap();
    stream.flush().unwrap();
    // The client closes this connection before starting the second handshake.
    match stream.read(&mut [0]) {
        Ok(0) => (),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => (),
        other => panic!("expected CHECKIN close, got {other:?}"),
    }
}

pub fn exchange(stream: &mut (impl Read + Write), id: u32, method: &str, doc: Document) {
    assert_eq!(request(stream, id, method), doc);
    stream.write_all(&frame(id, method, status(0))).unwrap();
}

fn accept(listener: TcpListener) -> TcpStream {
    let socket = listener.accept().unwrap().0;
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(TIMEOUT)).unwrap();
    socket
}

pub trait Scenario: Clone + Send + 'static {
    fn serve<S: Read + Write>(self, stream: StreamOwned<ServerConnection, S>);
    fn check<S: TimedStream>(self, session: &mut Session<S>, login: Document);
}

pub fn run_session(mut cfg: SessionConfig, case: impl Scenario) -> SyncState {
    let user_id = cfg.user_id;
    let peer = case.clone();
    let mut roots = RootCertStore::empty();
    let first = server(TICKET, &mut roots);
    let second = server("kakao.com", &mut roots);
    cfg.root_store = Some(roots);
    let checkin = |connect_addr| Some(TlsTarget { connect_addr, server_name: TICKET.into() });
    match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => {
            let chat = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = chat.local_addr().unwrap();
            cfg.checkin_target = checkin(listener.local_addr().unwrap());
            let handle = thread::spawn(move || {
                ticket(StreamOwned::new(first, accept(listener)), addr, user_id);
                peer.serve(StreamOwned::new(second, accept(chat)));
            });
            let (mut session, login) = Session::login(cfg).unwrap();
            case.check(&mut session, login);
            handle.join().unwrap();
            session.sync_state().clone()
        }
        Err(e) if e.raw_os_error() == Some(EPERM) => {
            eprintln!("loopback TCP denied ({e}), testing session over local pipes");
            let route = SocketAddr::from(([127, 0, 0, 1], 9001));
            let addr = SocketAddr::from(([127, 0, 0, 1], 9002));
            cfg.checkin_target = checkin(route);
            let (c1, s1) = Pipes::pair();
            let (c2, s2) = Pipes::pair();
            let handle = thread::spawn(move || {
                ticket(StreamOwned::new(first, s1), addr, user_id);
                peer.serve(StreamOwned::new(second, s2));
            });
            let mut endpoints = [(route, c1), (addr, c2)].into_iter();
            let session = Session::login_with(cfg, |target, roots| {
                let (expected, client) = endpoints.next().unwrap();
                assert_eq!(target.connect_addr, expected);
                LocoConn::from_stream(client, target.server_name, roots)
            });
            let (mut session, login) = session.unwrap();
            case.check(&mut session, login);
            handle.join().unwrap();
            session.sync_state().clone()
        }
        Err(e) => panic!("loopback bind failed: {e}"),
    }
}
