//! Driver for the bundled hev-socks5-tunnel engine (MIT, lwIP-based).
//!
//! hev takes the TUN file descriptor Android's VpnService hands us and turns
//! IP packets into SOCKS5 streams. It is loaded at runtime with dlopen so the
//! Rust core has no link-time dependency on the NDK-built shared object.
//!
//! DNS: hev's `mapdns` mode intercepts queries for its synthetic resolver
//! address, maps names to fake IPs and defers resolution to the SOCKS server
//! (Tor). Tor has no UDP, so this is the only DNS path that works.

use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};

#[link(name = "dl")]
extern "C" {
    fn dlopen(filename: *const c_char, flag: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *mut c_char;
}

const RTLD_NOW: i32 = 2;

type TunnelMain = unsafe extern "C" fn(*const c_char, i32) -> i32;
type TunnelQuit = unsafe extern "C" fn();
type TunnelStats = unsafe extern "C" fn(*mut usize, *mut usize, *mut usize, *mut usize);

pub const LIB_NAME: &str = "libhev-socks5-tunnel.so";

static RUNNING: AtomicBool = AtomicBool::new(false);

fn last_error() -> String {
    unsafe {
        let raw = dlerror();
        if raw.is_null() {
            "unknown dl error".to_string()
        } else {
            std::ffi::CStr::from_ptr(raw).to_string_lossy().to_string()
        }
    }
}

fn symbol(handle: *mut c_void, name: &str) -> Result<*mut c_void, String> {
    let c_name = CString::new(name).map_err(|_| "bad symbol name".to_string())?;
    let pointer = unsafe { dlsym(handle, c_name.as_ptr()) };
    if pointer.is_null() {
        Err(format!("symbol {} missing from {}", name, LIB_NAME))
    } else {
        Ok(pointer)
    }
}

/// Load the engine and resolve its entry points without running it.
///
/// Lets the caller fail fast (and say why) when this ABI has no engine, instead
/// of reporting a tunnel that never existed.
pub fn validate() -> Result<(), String> {
    let name = CString::new(LIB_NAME).map_err(|_| "bad library name".to_string())?;
    let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        return Err(format!("cannot load {}: {}", LIB_NAME, last_error()));
    }
    symbol(handle, "hev_socks5_tunnel_main_from_file")
        .or_else(|_| symbol(handle, "hev_socks5_tunnel_main"))?;
    symbol(handle, "hev_socks5_tunnel_quit")?;
    Ok(())
}

/// Load the engine and run it until it exits. Blocking; call on a worker thread.
pub fn run_blocking(config_path: &str, tun_fd: i32) -> Result<(), String> {
    let name = CString::new(LIB_NAME).map_err(|_| "bad library name".to_string())?;
    let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        return Err(format!("cannot load {}: {}", LIB_NAME, last_error()));
    }

    // Prefer the file-based entry point; fall back to the string variant name.
    let entry = symbol(handle, "hev_socks5_tunnel_main_from_file")
        .or_else(|_| symbol(handle, "hev_socks5_tunnel_main"))?;
    let main: TunnelMain = unsafe { std::mem::transmute(entry) };

    let path = CString::new(config_path).map_err(|_| "config path contains NUL".to_string())?;

    RUNNING.store(true, Ordering::SeqCst);
    let rc = unsafe { main(path.as_ptr(), tun_fd) };
    RUNNING.store(false, Ordering::SeqCst);

    // hev returns a negative value on error, 0 on clean shutdown.
    if rc < 0 {
        Err(format!("hev engine exited with {}", rc))
    } else {
        Ok(())
    }
}

/// Ask the engine to unwind. Safe when nothing is running.
pub fn request_quit() {
    let name = match CString::new(LIB_NAME) {
        Ok(value) => value,
        Err(_) => return,
    };
    let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        return;
    }
    if let Ok(entry) = symbol(handle, "hev_socks5_tunnel_quit") {
        let quit: TunnelQuit = unsafe { std::mem::transmute(entry) };
        unsafe { quit() };
    }
}

/// Packet counters from the engine: (tx_packets, tx_bytes, rx_packets, rx_bytes).
///
/// tx counts packets the OS handed to the tun, rx counts what came back from
/// Tor. They are the only honest proof that other apps' traffic is actually
/// entering the tunnel - our own probes are excluded from the VPN by design.
pub fn stats() -> Option<(u64, u64, u64, u64)> {
    let name = CString::new(LIB_NAME).ok()?;
    let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
    if handle.is_null() {
        return None;
    }
    let entry = symbol(handle, "hev_socks5_tunnel_stats").ok()?;
    let read: TunnelStats = unsafe { std::mem::transmute(entry) };
    let mut tx_packets: usize = 0;
    let mut tx_bytes: usize = 0;
    let mut rx_packets: usize = 0;
    let mut rx_bytes: usize = 0;
    unsafe { read(&mut tx_packets, &mut tx_bytes, &mut rx_packets, &mut rx_bytes) };
    Some((
        tx_packets as u64,
        tx_bytes as u64,
        rx_packets as u64,
        rx_bytes as u64,
    ))
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Config handed to hev. mapdns is what makes DNS work over a TCP-only proxy.
pub fn config_yaml(socks_port: u16, mtu: u16) -> String {
    // Built line by line on purpose: a single format! literal with line
    // continuations silently flattened the indentation once already, which
    // nested socks5/mapdns inside tunnel: and made hev fall back to :1080.
    let mut yaml = String::new();
    yaml.push_str("tunnel:\n");
    yaml.push_str("  name: tun0\n");
    yaml.push_str(&format!("  mtu: {}\n", mtu));
    yaml.push_str("  ipv4: 198.18.0.1\n");
    yaml.push_str("  ipv6: 'fc00::1'\n");
    yaml.push_str("socks5:\n");
    yaml.push_str("  address: 127.0.0.1\n");
    yaml.push_str(&format!("  port: {}\n", socks_port));
    yaml.push_str("  udp: 'udp'\n");
    yaml.push_str("mapdns:\n");
    yaml.push_str("  address: 198.18.0.2\n");
    yaml.push_str("  port: 53\n");
    yaml.push_str("  network: 198.19.0.0\n");
    yaml.push_str("  netmask: 255.255.0.0\n");
    yaml.push_str("  cache-size: 4096\n");
    yaml.push_str("misc:\n");
    yaml.push_str("  log-level: info\n");
    yaml.push_str("  connect-timeout: 15000\n");
    yaml.push_str("  read-write-timeout: 120000\n");
    yaml
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_targets_loopback_tor_and_mapdns() {
        let yaml = config_yaml(9050, 1500);
        assert!(yaml.contains("  port: 9050"));
        assert!(yaml.contains("  address: 127.0.0.1"));
        assert!(yaml.contains("mapdns:"));
        assert!(yaml.contains("  address: 198.18.0.2"));
        assert!(yaml.contains("  network: 198.19.0.0"));
        assert!(yaml.contains("  mtu: 1500"));
        // Must not point DNS at a real resolver: Tor cannot carry UDP.
        assert!(!yaml.contains("1.1.1.1"));
        assert!(!yaml.contains("8.8.8.8"));
    }

    #[test]
    fn top_level_sections_are_not_nested() {
        let yaml = config_yaml(9050, 1500);
        for section in ["tunnel:", "socks5:", "mapdns:", "misc:"] {
            assert!(
                yaml.lines().any(|line| line == section),
                "{} must start at column 0, got:\n{}",
                section,
                yaml
            );
        }
        // Two-space children, and every child belongs to some section.
        for line in yaml.lines() {
            if line.is_empty() {
                continue;
            }
            if line.starts_with("  ") {
                assert!(!line.starts_with("    "), "over-indented: {}", line);
            } else {
                assert!(line.ends_with(':'), "unexpected top-level line: {}", line);
            }
        }
    }

    #[test]
    fn running_flag_is_false_while_idle() {
        assert!(!is_running(), "no engine has been started in this process");
    }

    #[test]
    fn validate_reports_missing_engine() {
        // On the host runner the .so is absent: the message must name it.
        match validate() {
            Err(message) => assert!(message.contains(LIB_NAME), "got: {}", message),
            Ok(()) => {} // present on an Android build host: also fine
        }
    }

    #[test]
    fn quit_without_load_is_harmless() {
        request_quit();
    }
}
