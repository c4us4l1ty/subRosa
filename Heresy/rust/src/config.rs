//! Runtime configuration for the Heresy engine.
//!
//! The Java layer passes a newline separated `key=value` block to `Native.start`.
//! Keeping the format dead simple means the parsing rules are easy to unit test
//! and easy to mirror in `Heresy/tests/test_logic.py`.

use std::net::{IpAddr, SocketAddr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// SOCKS5 endpoint of the Tor daemon (Orbot / termux tor).
    pub socks: SocketAddr,
    /// Local port that transparent TCP connections are redirected to.
    pub tcp_port: u16,
    /// Local port that transparent DNS (UDP/53) queries are redirected to.
    pub dns_port: u16,
    /// Upstream DNS resolver, reached over TCP **through** Tor.
    pub resolver: SocketAddr,
    /// Packages whose UID is excluded from redirection (tor itself, terminal, ...).
    pub exclude_pkgs: Vec<String>,
    /// Keep LAN / private ranges out of the tunnel.
    pub exclude_private: bool,
    /// Drop non-DNS UDP instead of letting it leak outside Tor.
    pub block_udp: bool,
    /// Reject IPv6 egress while enabled (prevents IPv6 leaks).
    pub block_ipv6: bool,
    /// Tor app package used to auto-derive the excluded UID.
    pub tor_pkg: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            socks: "127.0.0.1:9050".parse().expect("valid default"),
            tcp_port: 9040,
            dns_port: 9041,
            resolver: "1.1.1.1:53".parse().expect("valid default"),
            exclude_pkgs: Vec::new(),
            exclude_private: true,
            block_udp: true,
            block_ipv6: true,
            tor_pkg: String::new(),
        }
    }
}

/// Public wrapper used by the probe entry point.
pub fn parse_addr_public(value: &str) -> Result<SocketAddr, String> {
    parse_addr(value, 9050)
}

impl Config {
    /// Convenience so call sites read `Config::parse(block)`.
    pub fn parse(input: &str) -> Result<Config, String> {
        parse(input)
    }
}

fn parse_addr(value: &str, default_port: u16) -> Result<SocketAddr, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("empty address".to_string());
    }
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, default_port));
    }
    Err(format!("invalid address: {}", trimmed))
}

fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Parse the `key=value` block sent from Java. Unknown keys are ignored so that
/// newer UI builds can talk to older native libraries.
pub fn parse(input: &str) -> Result<Config, String> {
    let mut cfg = Config::default();
    for raw in input.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once('=') {
            Some(pair) => pair,
            None => continue,
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "socks" => cfg.socks = parse_addr(value, 9050)?,
            "tcp_port" => {
                cfg.tcp_port = value
                    .parse()
                    .map_err(|_| format!("invalid tcp_port: {}", value))?
            }
            "dns_port" => {
                cfg.dns_port = value
                    .parse()
                    .map_err(|_| format!("invalid dns_port: {}", value))?
            }
            "resolver" => cfg.resolver = parse_addr(value, 53)?,
            "exclude_pkgs" => {
                cfg.exclude_pkgs = value
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            }
            "exclude_private" => cfg.exclude_private = parse_bool(value),
            "block_udp" => cfg.block_udp = parse_bool(value),
            "block_ipv6" => cfg.block_ipv6 = parse_bool(value),
            "tor_pkg" => cfg.tor_pkg = value.to_string(),
            _ => {}
        }
    }

    if cfg.tcp_port == 0 || cfg.dns_port == 0 {
        return Err("ports must be > 0".to_string());
    }
    if cfg.tcp_port == cfg.dns_port {
        return Err("tcp_port and dns_port must differ".to_string());
    }
    // tcp_port may legitimately be 53 (DNS over TCP stays transparent), but it
    // must never collide with the SOCKS endpoint we dial out to.
    if cfg.socks.port() == cfg.tcp_port {
        return Err("tcp_port collides with the tor socks port".to_string());
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let cfg = parse("").unwrap();
        assert_eq!(cfg.socks.port(), 9050);
        assert_eq!(cfg.tcp_port, 9040);
        assert_eq!(cfg.dns_port, 9041);
        assert_eq!(cfg.resolver.port(), 53);
        assert!(cfg.block_udp);
    }

    #[test]
    fn parses_full_block() {
        let cfg = parse(
            "socks=127.0.0.1:19050\n\
             tcp_port=19040\n\
             dns_port=19041\n\
             resolver=9.9.9.9\n\
             exclude_pkgs=org.torproject.android, com.termux\n\
             exclude_private=false\n\
             block_udp=0\n\
             block_ipv6=off\n\
             tor_pkg=org.torproject.android\n",
        )
        .unwrap();
        assert_eq!(cfg.socks.port(), 19050);
        assert_eq!(cfg.resolver, "9.9.9.9:53".parse().unwrap());
        assert_eq!(
            cfg.exclude_pkgs,
            vec!["org.torproject.android".to_string(), "com.termux".to_string()]
        );
        assert!(!cfg.exclude_private);
        assert!(!cfg.block_udp);
        assert!(!cfg.block_ipv6);
    }

    #[test]
    fn ignores_junk_and_unknown_keys() {
        let cfg = parse("# comment\n\nnonsense\nfuture_key=1\n").unwrap();
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn rejects_port_collisions() {
        assert!(parse("tcp_port=9041\ndns_port=9041").is_err());
        assert!(parse("tcp_port=9050").is_err());
        assert!(parse("tcp_port=53\nresolver=9.9.9.9:53").is_ok());
    }
}
