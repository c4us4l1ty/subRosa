//! Bounded in-memory log ring buffer that the Java UI drains periodically.
//!
//! Using a pull model (instead of JNI callbacks from worker threads) keeps the
//! FFI surface tiny and avoids attaching threads to the JVM.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const CAPACITY: usize = 400;

static LOG: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn buffer() -> &'static Mutex<VecDeque<String>> {
    LOG.get_or_init(|| Mutex::new(VecDeque::with_capacity(CAPACITY)))
}

fn stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let h = (secs / 3600) % 24;
    let m = (secs / 60) % 60;
    let s = secs % 60;
    format!("{:02}:{:02}:{:02}", h, m, s)
}

pub fn log(message: impl AsRef<str>) {
    let line = format!("[{}] {}", stamp(), message.as_ref());
    if let Ok(mut buf) = buffer().lock() {
        if buf.len() == CAPACITY {
            buf.pop_front();
        }
        buf.push_back(line);
    }
}

/// Remove and return the pending log lines, oldest first.
pub fn drain() -> String {
    match buffer().lock() {
        Ok(mut buf) => {
            let mut out = String::new();
            for (i, line) in buf.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str(line);
            }
            buf.clear();
            out
        }
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_is_destructive_and_ordered() {
        let _ = drain();
        log("first");
        log("second");
        let out = drain();
        assert!(out.contains("first"));
        assert!(out.contains("second"));
        assert!(out.find("first").unwrap() < out.find("second").unwrap());
        assert_eq!(drain(), "");
    }

    #[test]
    fn capacity_is_bounded() {
        let _ = drain();
        for i in 0..(CAPACITY + 50) {
            log(format!("line {}", i));
        }
        let out = drain();
        assert!(out.lines().count() <= CAPACITY);
    }
}
