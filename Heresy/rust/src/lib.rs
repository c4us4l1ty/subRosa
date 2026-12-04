//! Heresy native core.
//!
//! Threading model:
//!   * one accept loop thread for transparent TCP,
//!   * one read loop thread for transparent DNS,
//!   * short lived worker threads per connection/query.
//!
//! JNI surface (class `dev.heresy.app.Native`):
//!   start(String config) -> int, stop(), isRunning() -> boolean,
//!   drainLog() -> String, stats() -> String, probe(String host, int port) -> String,
//!   isRooted() -> boolean, cleanup() -> void, version() -> String.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;

mod config;
mod dns;
mod iptables;
mod logbuf;
mod socks;
mod stats;
mod tcp;

use config::Config;

struct Runner {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
}

fn runner_slot() -> &'static Mutex<Option<Runner>> {
    static SLOT: OnceLock<Mutex<Option<Runner>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn running_inner() -> bool {
    runner_slot()
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(false)
}

fn shutdown_threads(stop: &Arc<AtomicBool>, handles: Vec<JoinHandle<()>>) {
    stop.store(true, Ordering::Relaxed);
    for handle in handles {
        let _ = handle.join();
    }
}

/// Start the engine. Returns `Ok(())` once listeners are bound and the
/// redirect ruleset is in place.
pub fn start(input: &str) -> Result<(), String> {
    let mut slot = runner_slot()
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;

    if slot.is_some() {
        return Err("already running".to_string());
    }

    let cfg = Config::parse(input)?;
    let stats = stats::shared();
    stats.reset();

    // Fail closed: if Tor is not listening, installing the redirect rules would
    // black-hole every connection on the device. Check before touching netfilter.
    match std::net::TcpStream::connect_timeout(&cfg.socks, Duration::from_secs(4)) {
        Ok(probe) => {
            drop(probe);
            logbuf::log(format!("tor socks is listening on {}", cfg.socks));
        }
        Err(err) => {
            return Err(format!(
                "no tor daemon on {} ({}). start Orbot / tor first - nothing was changed",
                cfg.socks, err
            ));
        }
    }

    logbuf::log("requesting root - accept the su prompt if it appears");
    if !iptables::have_root() {
        return Err("root required: grant su access to Heresy and retry".to_string());
    }

    let tcp_listener =
        std::net::TcpListener::bind(("127.0.0.1", cfg.tcp_port)).map_err(|err| {
            format!("cannot bind tcp port {}: {}", cfg.tcp_port, err)
        })?;
    let dns_socket = UdpSocket::bind(("127.0.0.1", cfg.dns_port))
        .map_err(|err| format!("cannot bind dns port {}: {}", cfg.dns_port, err))?;

    let stop = Arc::new(AtomicBool::new(false));

    let mut handles: Vec<JoinHandle<()>> = Vec::new();
    {
        let stop = stop.clone();
        let stats = stats.clone();
        let socks_addr = cfg.socks;
        handles.push(thread::spawn(move || {
            tcp::run(tcp_listener, stop, socks_addr, stats)
        }));
    }
    {
        let stop = stop.clone();
        let stats = stats.clone();
        let socks_addr = cfg.socks;
        let resolver = cfg.resolver;
        handles.push(thread::spawn(move || {
            dns::run(dns_socket, stop, socks_addr, resolver, stats)
        }));
    }
    logbuf::log(format!(
        "listening on 127.0.0.1:{} (tcp) and 127.0.0.1:{} (dns)",
        cfg.tcp_port, cfg.dns_port
    ));
    logbuf::log(format!(
        "tor socks endpoint {} (dns via {} over tcp)",
        cfg.socks, cfg.resolver
    ));

    // Resolve the UIDs that must bypass the tunnel: the Tor daemon itself
    // (otherwise its own circuits get redirected into the tunnel) plus any
    // user supplied packages.
    let mut uids: Vec<u32> = Vec::new();
    if !cfg.tor_pkg.is_empty() {
        match iptables::resolve_uid(&cfg.tor_pkg) {
            Some(uid) => {
                logbuf::log(format!("excluding tor package {} (uid {})", cfg.tor_pkg, uid));
                uids.push(uid);
            }
            None => logbuf::log(format!(
                "warning: could not resolve uid for {} - is the package installed?",
                cfg.tor_pkg
            )),
        }
    }
    for pkg in &cfg.exclude_pkgs {
        match iptables::resolve_uid(pkg) {
            Some(uid) if !uids.contains(&uid) => {
                logbuf::log(format!("excluding {} (uid {})", pkg, uid));
                uids.push(uid);
            }
            Some(_) => {}
            None => logbuf::log(format!("warning: package {} not installed", pkg)),
        }
    }

    if let Err(err) = iptables::apply(&cfg, &uids) {
        shutdown_threads(&stop, handles);
        return Err(err);
    }

    *slot = Some(Runner { stop, handles });
    logbuf::log("heresy is up - all TCP is now entering tor");
    Ok(())
}

pub fn stop() -> Result<(), String> {
    let mut slot = runner_slot()
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;
    if let Some(runner) = slot.take() {
        // Rules first: stop redirecting before the listeners disappear.
        iptables::cleanup();
        shutdown_threads(&runner.stop, runner.handles);
        logbuf::log("stopped - rules removed, traffic is direct again");
    } else {
        // Make sure a crashed run does not leave the device without networking.
        iptables::cleanup();
    }
    Ok(())
}

/// SOCKS5 liveness probe: connect to check.torproject.org through Tor and read
/// the HTTP status line. Any HTTP response proves the circuit works.
pub fn probe(socks: &str, timeout: Duration) -> String {
    let addr = match config::parse_addr_public(socks) {
        Ok(addr) => addr,
        Err(err) => return format!("ERROR {}", err),
    };
    logbuf::log(format!("probe: connecting to tor via {}", addr));
    match socks::connect(
        addr,
        &socks::Target::Domain("check.torproject.org", 80),
        timeout,
    ) {
        Ok(mut stream) => {
            use std::io::{Read, Write};
            let request = b"GET /api/ip HTTP/1.0\r\nHost: check.torproject.org\r\nUser-Agent: Heresy/0.1\r\n\r\n";
            if stream.write_all(request).is_err() {
                return "ERROR write through tor failed".to_string();
            }
            let _ = stream.set_read_timeout(Some(timeout));
            let mut buf = [0u8; 512];
            match stream.read(&mut buf) {
                Ok(0) => "ERROR empty response from tor circuit".to_string(),
                Ok(n) => {
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if text.starts_with("HTTP/") {
                        let status = text.lines().next().unwrap_or("HTTP/?").to_string();
                        logbuf::log(format!("probe ok: {}", status));
                        format!("OK {}", status)
                    } else {
                        "ERROR unexpected payload from tor".to_string()
                    }
                }
                Err(err) => format!("ERROR reading through tor: {}", err),
            }
        }
        Err(err) => format!("ERROR {}", err),
    }
}

fn to_java_string(env: &mut JNIEnv, value: impl AsRef<str>) -> jstring {
    match env.new_string(value.as_ref()) {
        Ok(string) => string.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_start<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config: JString<'local>,
) -> jint {
    let input: String = match env.get_string(&config) {
        Ok(value) => value.into(),
        Err(_) => return -1,
    };
    match start(&input) {
        Ok(()) => 0,
        Err(err) => {
            logbuf::log(format!("start failed: {}", err));
            -2
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_stop<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    if let Err(err) = stop() {
        logbuf::log(format!("stop failed: {}", err));
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_isRunning<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jboolean {
    if running_inner() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_isRooted<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jboolean {
    if iptables::have_root() {
        1
    } else {
        0
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_drainLog<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let text = logbuf::drain();
    to_java_string(&mut env, text)
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_stats<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let text = stats::shared().to_json();
    to_java_string(&mut env, text)
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_probe<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    socks: JString<'local>,
) -> jstring {
    let addr: String = match env.get_string(&socks) {
        Ok(value) => value.into(),
        Err(_) => return to_java_string(&mut env, "ERROR bad argument"),
    };
    let result = probe(&addr, Duration::from_secs(20));
    to_java_string(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_cleanup<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    iptables::cleanup();
    logbuf::log("cleanup requested");
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_version<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let text = concat!("Heresy ", env!("CARGO_PKG_VERSION"), " (native core)");
    to_java_string(&mut env, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_rejects_garbage_address() {
        assert!(probe("not-an-address", Duration::from_millis(50)).starts_with("ERROR"));
    }

    #[test]
    fn stop_without_start_is_safe() {
        // No root in the test sandbox, cleanup is a no-op there.
        assert!(stop().is_ok());
        assert!(!running_inner());
    }
}
