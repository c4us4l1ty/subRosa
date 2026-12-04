//! Transparent DNS over Tor.
//!
//! netfilter redirects UDP/53 here. Tor has no UDP ASSOCIATE support, so each
//! query is re-framed as DNS-over-TCP (RFC 1035 §4.2.2) and pushed through a
//! SOCKS5 CONNECT to the configured resolver. Nothing is resolved locally,
//! which is what keeps DNS from leaking.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::logbuf;
use crate::socks::{self, Target};
use crate::stats::Stats;

const MAX_DNS: usize = 4096;

/// Frame a DNS query for TCP transport (2 byte length prefix).
pub fn frame(query: &[u8]) -> io::Result<Vec<u8>> {
    if query.len() > MAX_DNS {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "dns: query too large"));
    }
    let mut out = Vec::with_capacity(query.len() + 2);
    out.extend_from_slice(&(query.len() as u16).to_be_bytes());
    out.extend_from_slice(query);
    Ok(out)
}

fn forward(
    socket: &UdpSocket,
    client: SocketAddr,
    query: &[u8],
    socks_addr: SocketAddr,
    resolver: SocketAddr,
    stats: Arc<Stats>,
) -> io::Result<()> {
    stats.dns_queries.fetch_add(1, Ordering::Relaxed);
    let result = (|| -> io::Result<()> {
        let mut upstream = socks::connect(
            socks_addr,
            &Target::Ip(resolver),
            Duration::from_secs(10),
        )?;
        upstream.set_read_timeout(Some(Duration::from_secs(10)))?;
        upstream.write_all(&frame(query)?)?;

        let mut len_buf = [0u8; 2];
        upstream.read_exact(&mut len_buf)?;
        let len = u16::from_be_bytes(len_buf) as usize;
        if len == 0 || len > MAX_DNS {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "dns: bad length"));
        }
        let mut answer = vec![0u8; len];
        upstream.read_exact(&mut answer)?;

        // A DNS response may only be sent back if it matches the query id.
        if answer.len() >= 2 && query.len() >= 2 && answer[..2] != query[..2] {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "dns: transaction id mismatch",
            ));
        }
        socket.send_to(&answer, client)?;
        Ok(())
    })();

    if result.is_err() {
        stats.dns_failed.fetch_add(1, Ordering::Relaxed);
    }
    result
}

/// UDP listener loop. Short read timeout keeps shutdown prompt.
pub fn run(
    socket: UdpSocket,
    stop: Arc<AtomicBool>,
    socks_addr: SocketAddr,
    resolver: SocketAddr,
    stats: Arc<Stats>,
) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));
    let mut buf = vec![0u8; MAX_DNS];
    while !stop.load(Ordering::Relaxed) {
        match socket.recv_from(&mut buf) {
            Ok((n, client)) => {
                if n < 12 {
                    continue;
                }
                let query = buf[..n].to_vec();
                let peer_socket = match socket.try_clone() {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let stats = stats.clone();
                thread::spawn(move || {
                    if let Err(err) = forward(
                        &peer_socket, client, &query, socks_addr, resolver, stats,
                    ) {
                        logbuf::log(format!("dns {} failed: {}", client.ip(), err));
                    }
                });
            }
            Err(ref e)
                if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::TimedOut =>
            {
                continue
            }
            Err(err) => {
                logbuf::log(format!("dns listener: {}", err));
                thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_prefixes_length() {
        let query = [0xAB, 0xCD, 0x01, 0x00];
        let framed = frame(&query).unwrap();
        assert_eq!(&framed[..2], &[0x00, 0x04]);
        assert_eq!(&framed[2..], &query);
    }

    #[test]
    fn frame_rejects_oversize() {
        assert!(frame(&vec![0u8; MAX_DNS + 1]).is_err());
    }

    /// Full path: UDP query -> forward() -> SOCKS5 -> TCP DNS -> UDP reply.
    #[test]
    fn forwards_query_through_socks_and_returns_answer() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socks_addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut greet = [0u8; 3];
            conn.read_exact(&mut greet).unwrap();
            conn.write_all(&[0x05, 0x00]).unwrap();

            let mut head = [0u8; 4];
            conn.read_exact(&mut head).unwrap();
            assert_eq!(head[3], 0x01, "expected an IPv4 target");
            let mut skip = [0u8; 6];
            conn.read_exact(&mut skip).unwrap();
            conn.write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .unwrap();

            let mut len = [0u8; 2];
            conn.read_exact(&mut len).unwrap();
            let n = u16::from_be_bytes(len) as usize;
            let mut query = vec![0u8; n];
            conn.read_exact(&mut query).unwrap();

            conn.write_all(&(n as u16).to_be_bytes()).unwrap();
            conn.write_all(&query).unwrap();
        });

        let bridge = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        bridge.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();

        let mut query = vec![0x12u8, 0x34, 0x01, 0x00];
        query.extend_from_slice(&[0u8; 12]);

        client.send_to(&query, bridge.local_addr().unwrap()).unwrap();
        let mut buf = [0u8; MAX_DNS];
        let (n, from) = bridge.recv_from(&mut buf).unwrap();

        let stats = Arc::new(Stats::default());
        forward(
            &bridge,
            from,
            &buf[..n],
            socks_addr,
            "9.9.9.9:53".parse().unwrap(),
            stats.clone(),
        )
        .expect("forward should succeed");

        let mut answer = [0u8; MAX_DNS];
        let (m, _) = client.recv_from(&mut answer).unwrap();
        assert_eq!(&answer[..m], &query[..], "answer must be relayed verbatim");
        assert_eq!(stats.dns_queries.load(Ordering::Relaxed), 1);
        assert_eq!(stats.dns_failed.load(Ordering::Relaxed), 0);
        server.join().unwrap();
    }
}
