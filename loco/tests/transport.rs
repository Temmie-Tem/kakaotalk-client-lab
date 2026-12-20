use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
mod common;
use common::{server, Pipes, EPERM, TIMEOUT};

use loco::bson::{Document, Value};
use loco::transport::{LocoConn, TlsTarget};
use loco::Packet;
use rustls::{CertificateError, RootCertStore, ServerConnection, StreamOwned};

const NAME: &str = "kakao.com";

enum Peer {
    Tcp(TlsTarget),
    Pipes(Pipes),
}

trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}

fn loopback(
    cert_name: &str,
    serve: impl FnOnce(StreamOwned<ServerConnection, Box<dyn Duplex>>) + Send + 'static,
) -> (Peer, RootCertStore, JoinHandle<()>) {
    loopback_alpn(cert_name, false, serve)
}

fn loopback_alpn(
    cert_name: &str,
    h2: bool,
    serve: impl FnOnce(StreamOwned<ServerConnection, Box<dyn Duplex>>) + Send + 'static,
) -> (Peer, RootCertStore, JoinHandle<()>) {
    let mut roots = RootCertStore::empty();
    let tls = if h2 { common::server_alpn(cert_name, &mut roots, vec![b"h2".to_vec()]) }
        else { server(cert_name, &mut roots) };
    let (peer, handle) = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => {
            let target = TlsTarget {
                connect_addr: listener.local_addr().unwrap(),
                server_name: NAME.into(),
            };
            let handle = thread::spawn(move || {
                let (socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(TIMEOUT)).unwrap();
                socket.set_write_timeout(Some(TIMEOUT)).unwrap();
                serve(StreamOwned::new(tls, Box::new(socket)));
            });
            (Peer::Tcp(target), handle)
        }
        Err(e) if e.raw_os_error() == Some(EPERM) => {
            eprintln!("loopback TCP denied ({e}), testing rustls over local pipes");
            let (client, peer) = Pipes::pair();
            let handle = thread::spawn(move || {
                serve(StreamOwned::new(tls, Box::new(peer)));
            });
            (Peer::Pipes(client), handle)
        }
        Err(e) => panic!("loopback bind failed: {e}"),
    };
    (peer, roots, handle)
}

#[test]
fn sends_request_and_receives_coalesced_reply_and_push() {
    let request = Packet::request(2, "LOGINLIST", Document::new().encode());
    let status = Document::new().push("status", Value::Int32(0)).encode();
    let reply = Packet::request(2, "LOGINLIST", status.clone())
        .encode(0)
        .unwrap();
    let push = Packet::request(99, "BLSYNC", status).encode(0).unwrap();
    let combined = [reply.as_slice(), push.as_slice()].concat();
    let expected = request.encode(0).unwrap();
    let (peer, roots, handle) = loopback(NAME, move |mut stream| {
        let mut bytes = vec![0; expected.len()];
        stream.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
        assert_eq!(stream.conn.server_name(), Some(NAME));
        assert_eq!(
            stream.conn.protocol_version(),
            Some(rustls::ProtocolVersion::TLSv1_3)
        );
        stream.write_all(&combined).unwrap();
        stream.flush().unwrap();
    });

    fn exchange<S: Read + Write>(mut client: LocoConn<S>, reply: &[u8], push: &[u8]) {
        client.set_next_request_id(2);
        let packet = client.next_request("LOGINLIST", Document::new().encode());
        client.send(&packet).unwrap();
        assert_eq!(client.recv().unwrap().encode(0).unwrap(), reply);
        assert_eq!(client.recv().unwrap().encode(0).unwrap(), push);
        assert_eq!(client.next_request("SETST", vec![]).header.packet_id, 3);
    }
    match peer {
        Peer::Tcp(target) => {
            let client = LocoConn::connect(target, roots).unwrap();
            client.set_read_timeout(Some(TIMEOUT)).unwrap();
            exchange(client, &reply, &push);
        }
        Peer::Pipes(stream) => {
            let client = LocoConn::from_stream(stream, NAME.into(), roots).unwrap();
            exchange(client, &reply, &push);
        }
    }
    handle.join().unwrap();
}

fn rejected_certificate(cert_name: &str, trust_cert: bool) -> CertificateError {
    let (peer, roots, handle) = loopback(cert_name, |mut stream| {
        assert!(stream.read(&mut [0]).is_err());
    });
    let roots = trust_cert.then_some(roots);
    let error = match peer {
        Peer::Tcp(target) => LocoConn::connect(target, roots).err(),
        Peer::Pipes(stream) => LocoConn::from_stream(stream, NAME.into(), roots).err(),
    }
    .expect("accepted an invalid certificate");
    handle.join().unwrap();
    match error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
        Some(rustls::Error::InvalidCertificate(reason)) => reason.clone(),
        _ => panic!("unexpected handshake error: {error:?}"),
    }
}

#[test]
fn rejects_trusted_certificate_for_another_name() {
    assert!(matches!(
        rejected_certificate("other.test", true),
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
    ));
}

#[test]
fn default_roots_reject_self_signed_certificate_for_correct_name() {
    assert_eq!(rejected_certificate(NAME, false), CertificateError::UnknownIssuer);
}

#[test]
fn https_one_exchange_with_host_sni() {
    use loco::http::Request;
    use std::net::TcpStream;

    let (peer, roots, handle) = loopback(NAME, |mut stream| {
        let expected = b"POST /local HTTP/1.1\r\nHost: kakao.com\r\nConnection: close\r\nContent-Length: 3\r\n\r\nabc";
        let mut bytes = vec![0; expected.len()];
        stream.read_exact(&mut bytes).unwrap();
        assert_eq!(stream.conn.server_name(), Some(NAME));
        assert_eq!(bytes, expected);
        stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
        stream.write_all(b"2\r\nok\r\n0\r\n\r\n").unwrap();
        stream.flush().unwrap();
    });
    let request = Request::new("POST", NAME, "/local", b"abc".to_vec());
    let response = match peer {
        Peer::Tcp(target) => {
            let socket = TcpStream::connect_timeout(&target.connect_addr, TIMEOUT).unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            socket.set_write_timeout(Some(TIMEOUT)).unwrap();
            request.send_over(socket, roots)
        }
        Peer::Pipes(stream) => request.send_over(stream, roots),
    }.unwrap();
    handle.join().unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"ok");
}

#[path = "common/http.rs"]
mod http;
#[path = "common/session.rs"]
mod harness;
#[path = "common/upload.rs"]
mod upload;
#[path = "common/proxy.rs"]
mod proxy;
#[path = "common/pilsner.rs"]
mod pilsner;
