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

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::JNIEnv;

mod hev;
mod logbuf;
mod socks;

/// True from the moment an engine thread is spawned until it returns. Cleared
/// *before* the `done` flag is signalled, so "done" always implies "not alive".
static ENGINE_ALIVE: AtomicBool = AtomicBool::new(false);

/// Incremented for every engine start. An engine only clears the liveness flag
/// when it is still the newest one, so a wedged predecessor finishing late
/// cannot make its successor look dead.
static GENERATION: AtomicU64 = AtomicU64::new(0);

struct Tunnel {
    generation: u64,
    started: Instant,
    handle: Option<JoinHandle<()>>,
    done: Arc<(Mutex<bool>, Condvar)>,
}

fn tunnel_slot() -> &'static Mutex<Option<Tunnel>> {
    static SLOT: OnceLock<Mutex<Option<Tunnel>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn running_inner() -> bool {
    // A slot alone proves nothing: the engine may have exited on its own.
    if !ENGINE_ALIVE.load(Ordering::SeqCst) {
        return false;
    }
    tunnel_slot()
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(false)
}

fn wait_finished(done: &Arc<(Mutex<bool>, Condvar)>, timeout: Duration) -> bool {
    let (lock, condvar) = &**done;
    let guard = match lock.lock() {
        Ok(guard) => guard,
        Err(_) => return false,
    };
    match condvar.wait_timeout_while(guard, timeout, |finished| !*finished) {
        Ok((guard, _)) => *guard,
        Err(_) => false,
    }
}

/// Ask the engine to unwind, wait for it, and reap its thread.
///
/// `hev_socks5_tunnel_quit` only sets a global "stop" flag, and a *following*
/// engine would consume that stale flag and exit immediately. So quit is only
/// issued while our own engine thread is known to be alive to consume it.
fn retire(mut tunnel: Tunnel, timeout: Duration) -> bool {
    if ENGINE_ALIVE.load(Ordering::SeqCst) {
        hev::request_quit();
    }
    let finished = wait_finished(&tunnel.done, timeout);
    if GENERATION.load(Ordering::SeqCst) == tunnel.generation {
        ENGINE_ALIVE.store(false, Ordering::SeqCst);
    }
    if let Some(handle) = tunnel.handle.take() {
        if finished {
            let _ = handle.join();
        } else {
            // Never block the caller forever on a wedged engine.
            thread::spawn(move || {
                let _ = handle.join();
                logbuf::log("tunnel thread joined late");
            });
        }
    }
    finished
}

pub fn start_tunnel(config_path: &str, tun_fd: i32) -> Result<(), String> {
    // Fail before the caller commits any VPN state when this ABI has no engine.
    hev::validate()?;

    // Only one engine may own hev's process-global lwIP/config state.
    let previous = {
        let mut slot = tunnel_slot()
            .lock()
            .map_err(|_| "state lock poisoned".to_string())?;
        slot.take()
    };
    if let Some(previous) = previous {
        logbuf::log("waiting for the previous engine to unwind");
        if !retire(previous, Duration::from_millis(2500)) {
            logbuf::log("previous engine was slow to stop");
        }
    }

    let path = config_path.to_string();
    logbuf::log(format!(
        "starting hev engine (fd {}, config {})",
        tun_fd, path
    ));

    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let finished = Arc::clone(&done);

    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    ENGINE_ALIVE.store(true, Ordering::SeqCst);
    let handle = thread::Builder::new()
        .name("hev-tunnel".to_string())
        .spawn(move || {
            match hev::run_blocking(&path, tun_fd) {
                Ok(()) => logbuf::log("tunnel stopped cleanly"),
                Err(err) => logbuf::log(format!("tunnel error: {}", err)),
            }
            if GENERATION.load(Ordering::SeqCst) == generation {
                ENGINE_ALIVE.store(false, Ordering::SeqCst);
            }
            if let Ok(mut guard) = finished.0.lock() {
                *guard = true;
                finished.1.notify_all();
            }
        })
        .map_err(|err| {
            if GENERATION.load(Ordering::SeqCst) == generation {
                ENGINE_ALIVE.store(false, Ordering::SeqCst);
            }
            format!("cannot spawn tunnel thread: {}", err)
        })?;

    let mut slot = tunnel_slot()
        .lock()
        .map_err(|_| "state lock poisoned".to_string())?;
    *slot = Some(Tunnel {
        generation,
        started: Instant::now(),
        handle: Some(handle),
        done,
    });
    drop(slot);
    logbuf::log("tunnel up - tcp is being handed to tor");
    Ok(())
}

pub fn stop_tunnel() -> Result<(), String> {
    // Take the tunnel out before waiting: holding the slot lock would stall the
    // UI's isRunning() poll for as long as teardown takes.
    let taken = {
        let mut slot = tunnel_slot()
            .lock()
            .map_err(|_| "state lock poisoned".to_string())?;
        slot.take()
    };
    if let Some(tunnel) = taken {
        logbuf::log("stopping tunnel");
        if !retire(tunnel, Duration::from_millis(2500)) {
            logbuf::log("engine did not stop in time; releasing the tun anyway");
        }
    }
    Ok(())
}

/// Uptime in seconds, 0 when idle.
fn uptime_secs() -> u64 {
    if !running_inner() {
        return 0;
    }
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
    let (tx_packets, tx_bytes, rx_packets, rx_bytes) =
        hev::stats().unwrap_or((0, 0, 0, 0));
    let json = format!(
        "{{\"running\":{},\"uptime\":{},\"tx_packets\":{},\"tx_bytes\":{},\"rx_packets\":{},\"rx_bytes\":{}}}",
        if running_inner() { "true" } else { "false" },
        uptime_secs(),
        tx_packets,
        tx_bytes,
        rx_packets,
        rx_bytes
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
    // Keep startup probes bounded so the Java bootstrap loop can retry until
    // Tor has built a circuit without making RESET appear unresponsive.
    let result = probe(&endpoint, Duration::from_secs(8));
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
    fn start_fails_loudly_when_engine_is_absent() {
        // libhev-socks5-tunnel.so is not present on the host test runner. That
        // must be reported to the caller (so the UI can say so) instead of
        // pretending the tunnel came up.
        match start_tunnel("/nonexistent/config.yml", -1) {
            Err(message) => assert!(message.contains("cannot load"), "got: {}", message),
            Ok(()) => panic!("starting without the engine must not succeed"),
        }
        assert!(!running_inner());
    }

    #[test]
    fn repeated_stop_is_harmless() {
        assert!(stop_tunnel().is_ok());
        assert!(stop_tunnel().is_ok());
        assert!(!running_inner());
    }

}
