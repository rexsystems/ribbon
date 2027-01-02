//! Tiny in-memory fixed-window rate limiter (no Redis needed).

use std::time::{Duration, Instant};

use dashmap::DashMap;

#[derive(Default)]
pub struct Limiter {
    /// When each window ends, and the hits in it.
    windows: DashMap<String, (Instant, u32)>,
}

impl Limiter {
    /// Returns true if the hit is allowed.
    pub fn hit(&self, key: &str, max: u32, window: Duration) -> bool {
        let now = Instant::now();
        let mut e = self
            .windows
            .entry(key.to_string())
            .or_insert((now + window, 0));
        if now >= e.0 {
            *e = (now + window, 0);
        }
        e.1 += 1;
        let ok = e.1 <= max;
        drop(e);
        if self.windows.len() > 100_000 {
            self.windows.retain(|_, v| now < v.0);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning_up_keeps_windows_that_are_still_open() {
        let l = Limiter::default();
        let (day, moment) = (Duration::from_secs(86_400), Duration::from_millis(1));
        assert!(l.hit("daily", 1, day));
        assert!(!l.hit("daily", 1, day));
        for i in 0..100_001 {
            l.hit(&i.to_string(), 1, moment);
        }
        std::thread::sleep(moment * 2);
        l.hit("one more", 1, moment);
        assert!(l.windows.len() < 100_000);
        assert!(!l.hit("daily", 1, day));
    }

    #[test]
    fn a_window_ends() {
        let l = Limiter::default();
        let w = Duration::from_millis(20);
        assert!(l.hit("a", 1, w) && !l.hit("a", 1, w));
        std::thread::sleep(w);
        assert!(l.hit("a", 1, w));
    }
}
