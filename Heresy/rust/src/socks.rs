//! Minimal SOCKS5 client (RFC 1928, no authentication, CONNECT only).
//!
//! Tor only needs the no-auth method, and Heresy only ever issues CONNECT
//! requests, so a full implementation would be dead weight.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub enum Target<'a> {
    Ip(SocketAddr),
    Domain(&'a str, u16),
}

impl<'a> Target<'a> {
    pub fn port(&self) -> u16 {
        match self {
            Target::Ip(addr) => addr.port(),
            Target::Domain(_, port) => *port,
        }
    }
}

fn reply_error(code: u8) -> io::Error {
    let reason = match code {
        1 => "general failure",
        2 => "not allowed by ruleset",
        3 => "network unreachable",
        4 => "host unreachable",
        5 => "connection refused",
        6 => "TTL expired",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "unknown",
    };
    io::Error::new(ErrorKind::Other, format!("socks: {} (0x{:02x})", reason, code))
}

/// Build the CONNECT request for a target. Kept separate so it can be tested
/// without a network.
pub fn connect_request(target: &Target) -> Vec<u8> {
    let mut req = Vec::with_capacity(10 + 16);
    req.push(0x05); // version
    req.push(0x01); // CONNECT
    req.push(0x00); // reserved
    match target {
        Target::Ip(addr) => match addr.ip() {
            std::net::IpAddr::V4(ip) => {
                req.push(0x01);
                req.extend_from_slice(&ip.octets());
            }
            std::net::IpAddr::V6(ip) => {
                req.push(0x04);
                req.extend_from_slice(&ip.octets());
            }
        },
        Target::Domain(host, _) => {
            req.push(0x03);
            let len = host.len().min(255);
            req.push(len as u8);
            req.extend_from_slice(&host.as_bytes()[..len]);
        }
    }
    req.extend_from_slice(&target.port().to_be_bytes());
    req
}

/// Open a TCP stream to `target` through the SOCKS5 proxy at `socks`.
pub fn connect(socks: SocketAddr, target: &Target, timeout: Duration) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect_timeout(&socks, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;

    // Greeting: version 5, one method, no authentication.
    stream.write_all(&[0x05, 0x01, 0x00])?;
    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice)?;
    if choice[0] != 0x05 {
        return Err(io::Error::new(ErrorKind::InvalidData, "socks: bad version"));
    }
    if choice[1] != 0x00 {
        return Err(io::Error::new(
            ErrorKind::Other,
            "socks: server requires authentication",
        ));
    }

    stream.write_all(&connect_request(target))?;

    let mut head = [0u8; 4];
    stream.read_exact(&mut head)?;
    if head[0] != 0x05 {
        return Err(io::Error::new(ErrorKind::InvalidData, "socks: bad version"));
    }
    if head[1] != 0x00 {
        return Err(reply_error(head[1]));
    }

    // Drain the bound address so the stream is positioned at payload bytes.
    let skip = match head[3] {
        0x01 => 4 + 2,
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len)?;
            len[0] as usize + 2
        }
        0x04 => 16 + 2,
        _ => return Err(io::Error::new(ErrorKind::InvalidData, "socks: bad atyp")),
    };
    let mut discard = vec![0u8; skip];
    stream.read_exact(&mut discard)?;

    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_request_layout() {
        let target: SocketAddr = "1.2.3.4:80".parse().unwrap();
        let req = connect_request(&Target::Ip(target));
        assert_eq!(req, vec![5, 1, 0, 1, 1, 2, 3, 4, 0, 80]);
    }

    #[test]
    fn domain_request_layout() {
        let req = connect_request(&Target::Domain("example.com", 443));
        assert_eq!(&req[..5], &[5, 1, 0, 3, 11]);
        assert_eq!(&req[5..16], b"example.com");
        assert_eq!(&req[16..], &[0x01, 0xbb]);
    }

    #[test]
    fn ipv6_request_layout() {
        let target: SocketAddr = "[::1]:9050".parse().unwrap();
        let req = connect_request(&Target::Ip(target));
        assert_eq!(req[3], 4);
        assert_eq!(req.len(), 4 + 16 + 2);
    }

    fn read_exact(stream: &mut TcpStream, n: usize) -> Vec<u8> {
        let mut buf = vec![0u8; n];
        stream.read_exact(&mut buf).unwrap();
        buf
    }

    /// Loopback SOCKS5 server that accepts one CONNECT and echoes one payload.
    fn fake_socks_server() -> (SocketAddr, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            assert_eq!(read_exact(&mut conn, 3), vec![0x05, 0x01, 0x00]);
            conn.write_all(&[0x05, 0x00]).unwrap();

            let head = read_exact(&mut conn, 4);
            assert_eq!(head[0], 0x05);
            assert_eq!(head[1], 0x01);
            match head[3] {
                0x01 => {
                    read_exact(&mut conn, 6);
                }
                0x03 => {
                    let len = read_exact(&mut conn, 1)[0] as usize;
                    read_exact(&mut conn, len + 2);
                }
                other => panic!("unexpected atyp {}", other),
            }
            conn.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .unwrap();

            let mut ping = [0u8; 4];
            if conn.read_exact(&mut ping).is_ok() {
                conn.write_all(b"pong").unwrap();
            }
        });
        (addr, handle)
    }

    #[test]
    fn connect_completes_handshake_and_relays() {
        use std::io::Write;
        let (addr, server) = fake_socks_server();
        let mut stream = connect(
            addr,
            &Target::Domain("example.com", 443),
            Duration::from_secs(3),
        )
        .expect("handshake should succeed");
        stream.write_all(b"ping").unwrap();
        let mut buf = [0u8; 4];
        stream.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"pong");
        drop(stream);
        server.join().unwrap();
    }

    #[test]
    fn refused_socks_is_an_error() {
        // Port 1 on loopback is not listening in the CI sandbox.
        let res = connect("127.0.0.1:1".parse().unwrap(), &Target::Domain("x", 1), Duration::from_millis(300));
        assert!(res.is_err());
    }
}
