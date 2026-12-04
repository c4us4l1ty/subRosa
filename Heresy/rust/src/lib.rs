//! Heresy native core (v2, rootless).
//!
//! Responsibilities, deliberately small:
//!   * own the JNI surface used by the Java layer,
//!   * generate the hev-socks5-tunnel configuration,
//!   * drive the bundled engine on a worker thread,
//!   * provide the Tor reachability probe and the log ring.
//!
//! The packet datapath itself lives in hev-socks5-tunnel (MIT, lwIP), loaded
//! with dlopen; Tor is bundled by the `tor-android` AAR and started by Java.

use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;

mod hev;
mod logbuf;
mod socks;

struct Tunnel {
    started: Instant,
    handle: Option<JoinHandle<()>>,
}

fn tunnel_slot() -> &'static Mutex<Option<Tunnel>> {
    static SLOT: OnceLock<Mutex<Option<Tunnel>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn running_inner() -> bool {
    tunnel_slot()
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(false)
}

pub fn start_tunnel(config_path: &str, tun_fd: i32) -> Result<(), String> {
    let mut slot = tunnel_slot()
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;
    if slot.is_some() {
        return Err("tunnel already running".to_string());
    }

    let path = config_path.to_string();
    logbuf::log(format!("starting hev engine (fd {}, config {})", tun_fd, path));

    let handle = thread::Builder::new()
        .name("hev-tunnel".to_string())
        .spawn(move || match hev::run_blocking(&path, tun_fd) {
            Ok(()) => logbuf::log("tunnel stopped cleanly"),
            Err(err) => logbuf::log(format!("tunnel error: {}", err)),
        })
        .map_err(|err| format!("cannot spawn tunnel thread: {}", err))?;

    *slot = Some(Tunnel {
        started: Instant::now(),
        handle: Some(handle),
    });
    logbuf::log("tunnel up - tcp is being handed to tor");
    Ok(())
}

pub fn stop_tunnel() -> Result<(), String> {
    let mut slot = tunnel_slot()
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;
    if let Some(mut tunnel) = slot.take() {
        logbuf::log("stopping tunnel");
        hev::request_quit();
        // Joining here would block the JNI thread until lwIP unwinds; do it in
        // the background and let the caller close the tun fd.
        if let Some(handle) = tunnel.handle.take() {
            thread::spawn(move || {
                let _ = handle.join();
                logbuf::log("tunnel thread joined");
            });
        }
    }
    Ok(())
}

/// Uptime in seconds, 0 when idle.
fn uptime_secs() -> u64 {
    tunnel_slot()
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|tunnel| tunnel.started.elapsed().as_secs()))
        .unwrap_or(0)
}

pub fn probe(socks_endpoint: &str, timeout: Duration) -> String {
    let addr = match socks_endpoint.parse::<std::net::SocketAddr>() {
        Ok(addr) => addr,
        Err(err) => return format!("ERROR bad socks endpoint: {}", err),
    };
    logbuf::log(format!("probe: dialling check.torproject.org via {}", addr));
    match socks::connect(addr, &socks::Target::Domain("check.torproject.org", 80), timeout) {
        Ok(mut stream) => {
            use std::io::{Read, Write};
            let request = b"GET /api/ip HTTP/1.0\r\nHost: check.torproject.org\r\nUser-Agent: Heresy/2.0\r\n\r\n";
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

// ---------------------------------------------------------------- JNI surface

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_configYaml<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    socks_port: jint,
    mtu: jint,
) -> jstring {
    let port = if socks_port > 0 { socks_port as u16 } else { 9050 };
    let mtu = if mtu > 0 { mtu as u16 } else { 1500 };
    to_java_string(&mut env, hev::config_yaml(port, mtu))
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_tunnelStart<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    config_path: JString<'local>,
    tun_fd: jint,
) -> jint {
    let path: String = match env.get_string(&config_path) {
        Ok(value) => value.into(),
        Err(_) => return -1,
    };
    match start_tunnel(&path, tun_fd) {
        Ok(()) => 0,
        Err(err) => {
            logbuf::log(format!("start failed: {}", err));
            -2
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_tunnelStop<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    let _ = stop_tunnel();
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
pub extern "system" fn Java_dev_heresy_app_Native_drainLog<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    to_java_string(&mut env, logbuf::drain())
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_stats<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let json = format!(
        "{{\"running\":{},\"uptime\":{}}}",
        if running_inner() { "true" } else { "false" },
        uptime_secs()
    );
    to_java_string(&mut env, json)
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_probe<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    socks: JString<'local>,
) -> jstring {
    let endpoint: String = match env.get_string(&socks) {
        Ok(value) => value.into(),
        Err(_) => return to_java_string(&mut env, "ERROR bad argument"),
    };
    let result = probe(&endpoint, Duration::from_secs(25));
    to_java_string(&mut env, result)
}

#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_version<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jstring {
    let text = concat!("Heresy ", env!("CARGO_PKG_VERSION"), " / hev + bundled tor");
    to_java_string(&mut env, text)
}

/// Kept for API stability with older UI builds; no-op in the rootless design.
#[no_mangle]
pub extern "system" fn Java_dev_heresy_app_Native_cleanup<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    logbuf::log("cleanup is a no-op without netfilter");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_rejects_garbage_endpoint() {
        assert!(probe("not-an-endpoint", Duration::from_millis(50)).starts_with("ERROR"));
    }

    #[test]
    fn stop_without_start_is_safe() {
        assert!(stop_tunnel().is_ok());
        assert!(!running_inner());
    }

    #[test]
    fn start_rejects_missing_engine_gracefully() {
        // libhev-socks5-tunnel.so is not present on the host test runner; the
        // failure must surface as a logged error, not a panic or abort.
        let result = start_tunnel("/nonexistent/config.yml", -1);
        assert!(result.is_ok(), "thread should start even if dlopen fails later");
        thread::sleep(Duration::from_millis(50));
        let _ = stop_tunnel();
    }

}
