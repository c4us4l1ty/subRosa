//! Atomic counters plus the JSON blob the UI reads once per second.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Default)]
pub struct Stats {
    pub tcp_accepted: AtomicU64,
    pub tcp_failed: AtomicU64,
    pub dns_queries: AtomicU64,
    pub dns_failed: AtomicU64,
    pub bytes_up: AtomicU64,
    pub bytes_down: AtomicU64,
}

static STATS: OnceLock<Arc<Stats>> = OnceLock::new();

pub fn shared() -> Arc<Stats> {
    STATS.get_or_init(|| Arc::new(Stats::default())).clone()
}

impl Stats {
    pub fn reset(&self) {
        self.tcp_accepted.store(0, Ordering::Relaxed);
        self.tcp_failed.store(0, Ordering::Relaxed);
        self.dns_queries.store(0, Ordering::Relaxed);
        self.dns_failed.store(0, Ordering::Relaxed);
        self.bytes_up.store(0, Ordering::Relaxed);
        self.bytes_down.store(0, Ordering::Relaxed);
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"tcp\":{},\"tcp_failed\":{},\"dns\":{},\"dns_failed\":{},\"up\":{},\"down\":{}}}",
            self.tcp_accepted.load(Ordering::Relaxed),
            self.tcp_failed.load(Ordering::Relaxed),
            self.dns_queries.load(Ordering::Relaxed),
            self.dns_failed.load(Ordering::Relaxed),
            self.bytes_up.load(Ordering::Relaxed),
            self.bytes_down.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape_is_stable() {
        let stats = Stats::default();
        stats.tcp_accepted.store(3, Ordering::Relaxed);
        assert_eq!(
            stats.to_json(),
            "{\"tcp\":3,\"tcp_failed\":0,\"dns\":0,\"dns_failed\":0,\"up\":0,\"down\":0}"
        );
        stats.reset();
        assert!(stats.to_json().contains("\"tcp\":0"));
    }
}
