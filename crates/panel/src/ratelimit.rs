//! Tiny in-memory fixed-window rate limiter (no Redis needed).

use std::time::{Duration, Instant};

use dashmap::DashMap;

#[derive(Default)]
pub struct Limiter {
    windows: DashMap<String, (Instant, u32)>,
}

impl Limiter {
    /// Returns true if the hit is allowed.
    pub fn hit(&self, key: &str, max: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut e = self.windows.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(e.0) >= window {
            *e = (now, 0);
        }
        e.1 += 1;
        let ok = e.1 <= max;
        drop(e);
        if self.windows.len() > 100_000 {
            self.windows.retain(|_, v| now.duration_since(v.0) < window);
        }
        ok
    }
}
