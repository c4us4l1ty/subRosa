//! Transparent TCP listener.
//!
//! netfilter redirects outbound connections here, which rewrites the
//! destination to loopback but keeps the original one recoverable through
//! `SO_ORIGINAL_DST`. Each accepted socket is replayed to Tor as a SOCKS5
//! CONNECT and then spliced byte for byte.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crate::logbuf;
use crate::socks::{self, Target};
use crate::stats::Stats;

/// `SO_ORIGINAL_DST` from `<linux/netfilter_ipv4.h>`.
const SO_ORIGINAL_DST: i32 = 80;

#[repr(C)]
struct SockaddrIn {
    sin_family: u16,
    sin_port: u16,
    sin_addr: u32,
    sin_zero: [u8; 8],
}

/// Recover the pre-redirect IPv4 destination of an accepted socket.
pub fn original_dst(fd: i32) -> Option<SocketAddr> {
    let mut addr = SockaddrIn {
        sin_family: 0,
        sin_port: 0,
        sin_addr: 0,
        sin_zero: [0; 8],
    };
    let mut len = std::mem::size_of::<SockaddrIn>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_IP,
            SO_ORIGINAL_DST,
            &mut addr as *mut SockaddrIn as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 || addr.sin_family as i32 != libc::AF_INET {
        return None;
    }
    let ip = Ipv4Addr::from(u32::from_be(addr.sin_addr));
    Some(SocketAddr::new(IpAddr::V4(ip), u16::from_be(addr.sin_port)))
}

fn shutdown(stream: &TcpStream) {
    unsafe {
        libc::shutdown(stream.as_raw_fd(), libc::SHUT_RDWR);
    }
}

fn pump(reader: &mut TcpStream, writer: &mut TcpStream) -> u64 {
    let mut buf = vec![0u8; 16 * 1024];
    let mut total = 0u64;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if writer.write_all(&buf[..n]).is_err() {
                    break;
                }
                total += n as u64;
            }
            Err(ref e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    total
}

fn relay(client: TcpStream, upstream: TcpStream, stats: Arc<Stats>) {
    let _ = client.set_nodelay(true);
    let _ = upstream.set_nodelay(true);
    let _ = client.set_read_timeout(Some(Duration::from_secs(600)));
    let _ = upstream.set_read_timeout(Some(Duration::from_secs(600)));

    let (client_read, upstream_read) = match (client.try_clone(), upstream.try_clone()) {
        (Ok(c), Ok(u)) => (c, u),
        _ => return,
    };

    let up_stats = stats.clone();
    let down = thread::spawn(move || {
        let mut c = client_read;
        let mut u = upstream;
        let n = pump(&mut c, &mut u);
        up_stats.bytes_down.fetch_add(n, Ordering::Relaxed);
        shutdown(&u);
    });

    let mut c = client;
    let mut u = upstream_read;
    let n = pump(&mut u, &mut c);
    stats.bytes_up.fetch_add(n, Ordering::Relaxed);
    shutdown(&c);
    let _ = down.join();
}

fn handle(client: TcpStream, peer: SocketAddr, socks_addr: SocketAddr, stats: Arc<Stats>) {
    stats.tcp_accepted.fetch_add(1, Ordering::Relaxed);
    let dst = match original_dst(client.as_raw_fd()) {
        Some(dst) => dst,
        None => {
            stats.tcp_failed.fetch_add(1, Ordering::Relaxed);
            logbuf::log(format!("tcp: no original destination for {}", peer));
            return;
        }
    };
    // Safety net: without a DNAT the kernel simply reports the socket's own
    // destination, so a direct connection to the bridge port would loop. The
    // ruleset already RETURNs loopback, this is defence in depth.
    if dst.port() == 0 || dst.ip().is_loopback() {
        stats.tcp_failed.fetch_add(1, Ordering::Relaxed);
        logbuf::log(format!(
            "tcp: refusing loopback destination {} (direct hit on the bridge?)",
            dst
        ));
        return;
    }

    match socks::connect(socks_addr, &Target::Ip(dst), Duration::from_secs(20)) {
        Ok(upstream) => {
            logbuf::log(format!("tcp {} -> {}", peer.ip(), dst));
            relay(client, upstream, stats);
        }
        Err(err) => {
            stats.tcp_failed.fetch_add(1, Ordering::Relaxed);
            logbuf::log(format!("tcp {} -> {} failed: {}", peer.ip(), dst, err));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_dst_without_netfilter_reports_own_destination() {
        // Documented kernel behaviour: when no DNAT happened, SO_ORIGINAL_DST
        // returns the socket's current destination instead of failing. That is
        // exactly why `handle` refuses loopback destinations.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let _ = listener.accept();
        });
        let stream = TcpStream::connect(addr).unwrap();
        let dst = original_dst(stream.as_raw_fd());
        assert_eq!(dst, Some(addr), "expected the bridge's own address back");
        assert!(dst.unwrap().ip().is_loopback());
        drop(stream);
        server.join().unwrap();
    }
}

/// Accept loop. Non-blocking accept keeps `stop` responsive.
pub fn run(listener: TcpListener, stop: Arc<AtomicBool>, socks_addr: SocketAddr, stats: Arc<Stats>) {
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let socks_addr = socks_addr;
                let stats = stats.clone();
                thread::spawn(move || handle(stream, peer, socks_addr, stats));
            }
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40))
            }
            Err(_) => thread::sleep(Duration::from_millis(120)),
        }
    }
}
