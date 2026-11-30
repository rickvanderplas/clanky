//! Rate limits for failed attempts, so a stranger who finds the server's address
//! can't keep guessing pairing codes or device tokens.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Most keys kept at once; beyond this, keys with no recent failures are dropped.
const MAX_KEYS: usize = 10_000;

/// Counts failures per key in a sliding window.
pub struct Limiter {
    window: Duration,
    max: usize,
    failures: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl Limiter {
    /// At most `max` failures per `window` for each key.
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            window,
            max,
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Whether `key` has used up its failures for now.
    pub fn blocked(&self, key: &str) -> bool {
        self.blocked_at(key, Instant::now())
    }

    /// Records a failure for `key`.
    pub fn fail(&self, key: &str) {
        self.fail_at(key, Instant::now())
    }

    fn blocked_at(&self, key: &str, now: Instant) -> bool {
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        match failures.get_mut(key) {
            Some(times) => {
                self.prune(times, now);
                times.len() >= self.max
            }
            None => false,
        }
    }

    fn fail_at(&self, key: &str, now: Instant) {
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if failures.len() >= MAX_KEYS && !failures.contains_key(key) {
            failures.retain(|_, times| {
                times.retain(|t| now.duration_since(*t) < self.window);
                !times.is_empty()
            });
        }
        let times = failures.entry(key.to_string()).or_default();
        self.prune(times, now);
        times.push_back(now);
    }

    fn prune(&self, times: &mut VecDeque<Instant>, now: Instant) {
        while times
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.window)
        {
            times.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_max_failures_until_the_window_passes() {
        let limiter = Limiter::new(3, Duration::from_secs(60));
        let start = Instant::now();
        for _ in 0..3 {
            assert!(!limiter.blocked_at("a", start));
            limiter.fail_at("a", start);
        }
        assert!(limiter.blocked_at("a", start));
        assert!(!limiter.blocked_at("b", start), "keys are separate");
        assert!(!limiter.blocked_at("a", start + Duration::from_secs(60)));
    }
}
