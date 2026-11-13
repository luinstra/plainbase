//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/LoginRateLimiter.kt`.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hashlink::LinkedHashMap;

const DEFAULT_MAX_FAILURES: i32 = 5;
const DEFAULT_WINDOW: Duration = Duration::from_secs(60);
// Bounds memory under IP/username rotation. Normal traffic should not evict; a hot victim survives cold filler.
const DEFAULT_MAX_KEYS: usize = 10_000;
/// Maximum failures retained per window so sustained attacks cannot grow memory without bound.
const MAX_RETAINED: usize = 64;

/// In-process login throttle with bounded fail-closed windows for IP and (IP, username), never username
/// alone: a global account lockout would let one source deny service to every other IP. Restart resets it.
/// Check before password verification, record only failed attempts, and let the route apply the backoff.
/// One mutex is sufficient for low-QPS, argon2-gated login and serializes all map access.
pub struct LoginRateLimiter {
    max_failures: i32,
    window: Duration,
    max_keys: usize,
    windows: Mutex<LinkedHashMap<String, Window>>,
    time_source: Arc<dyn Fn() -> Duration + Send + Sync>,
    origin: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Decision {
    Allowed,
    Throttle { backoff: Duration },
}

impl fmt::Debug for LoginRateLimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginRateLimiter")
            .field("max_failures", &self.max_failures)
            .field("window", &self.window)
            .field("max_keys", &self.max_keys)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Default for LoginRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl LoginRateLimiter {
    pub fn new() -> Self {
        Self::with_settings(DEFAULT_MAX_FAILURES, DEFAULT_WINDOW, DEFAULT_MAX_KEYS)
    }

    pub fn with_settings(max_failures: i32, window: Duration, max_keys: usize) -> Self {
        let origin = Instant::now();
        Self::with_time_source(
            max_failures,
            window,
            max_keys,
            Arc::new(move || origin.elapsed()),
        )
    }

    /// Injects a clock with a fixed origin; backward readings saturate elapsed time and failure ages at zero.
    pub fn with_time_source(
        max_failures: i32,
        window: Duration,
        max_keys: usize,
        time_source: Arc<dyn Fn() -> Duration + Send + Sync>,
    ) -> Self {
        let origin = time_source();
        Self {
            max_failures,
            window,
            max_keys,
            windows: Mutex::new(LinkedHashMap::new()),
            time_source,
            origin,
        }
    }

    /// Distinct keys, exposed so the bounded eviction behavior is observable.
    pub fn tracked_keys(&self) -> usize {
        self.windows.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Both keys must be below the cap; whichever is more throttled supplies the longer backoff.
    #[must_use = "apply the login throttle decision before verifying the password"]
    pub fn check(&self, ip: &str, username: &str) -> Decision {
        let ip_key = ip_key(ip);
        let user_key = user_key(ip, username);
        // Keep both decisions and the single clock read under one lock to preserve time ordering.
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        let now = (self.time_source)().saturating_sub(self.origin);
        let ip_decision = self.decide(&mut windows, &ip_key, now);
        let user_decision = self.decide(&mut windows, &user_key, now);
        // The route waits out the backoff without blocking a worker thread, which would stall other calls.
        match (ip_decision, user_decision) {
            (Decision::Throttle { backoff: a }, Decision::Throttle { backoff: b }) => {
                Decision::Throttle { backoff: a.max(b) }
            }
            (decision @ Decision::Throttle { .. }, _)
            | (_, decision @ Decision::Throttle { .. }) => decision,
            _ => Decision::Allowed,
        }
    }

    /// Only failed logins advance both windows. Every new key is tracked, evicting cold filler as needed.
    pub fn record_failure(&self, ip: &str, username: &str) {
        let ip_key = ip_key(ip);
        let user_key = user_key(ip, username);
        // Both windows advance at the same instant under the shared lock.
        let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        let now = (self.time_source)().saturating_sub(self.origin);
        self.record(&mut windows, ip_key, now);
        self.record(&mut windows, user_key, now);
    }

    fn record(&self, windows: &mut LinkedHashMap<String, Window>, key: String, now: Duration) {
        // Refresh access order so fresh keys accrue failures at capacity while active keys stay hot.
        if let Some(tracked) = windows.to_back(&key) {
            tracked.record(now, self.window);
        } else {
            let mut tracked = Window::default();
            tracked.record(now, self.window);
            windows.insert(key, tracked);
            if windows.len() > self.max_keys {
                windows.pop_front();
            }
        }
    }

    fn decide(
        &self,
        windows: &mut LinkedHashMap<String, Window>,
        key: &str,
        now: Duration,
    ) -> Decision {
        // Refresh access order even when the window is below the throttle cap.
        let Some(tracked) = windows.to_back(key) else {
            return Decision::Allowed;
        };
        tracked.prune(now, self.window);
        // Clock reads and appends share the mutex, so a nondecreasing clock keeps the deque oldest-first.
        let Some(&oldest) = tracked.failures.front() else {
            // Drop fully aged keys so the map shrinks back toward idle.
            windows.remove(key);
            return Decision::Allowed;
        };
        // Keep signed comparison for nonpositive caps; length is at most 64.
        if (tracked.failures.len() as i64) < i64::from(self.max_failures) {
            return Decision::Allowed;
        }
        // The cap relaxes when the oldest retained in-window failure ages out.
        // A backward clock keeps future failures in the window with age zero.
        Decision::Throttle {
            backoff: self.window.saturating_sub(now.saturating_sub(oldest)),
        }
    }
}

fn ip_key(ip: &str) -> String {
    format!("ip:{ip}")
}

fn user_key(ip: &str, username: &str) -> String {
    // NUL cannot occur in an IP or username admitted by the routes, so pairs cannot collide on concatenation.
    format!("ipuser:{ip}\0{username}")
}

#[derive(Default)]
struct Window {
    failures: VecDeque<Duration>,
}

impl Window {
    fn record(&mut self, now: Duration, window: Duration) {
        self.prune(now, window);
        self.failures.push_back(now);
        if self.failures.len() > MAX_RETAINED {
            self.failures.pop_front();
        }
    }

    fn prune(&mut self, now: Duration, window: Duration) {
        self.failures
            .retain(|&failure| now.saturating_sub(failure) < window);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[derive(Default)]
    struct FakeTimeSource(Arc<AtomicU64>);

    impl FakeTimeSource {
        fn set(&self, seconds: u64) {
            self.0.store(seconds, Ordering::SeqCst);
        }

        fn limiter(&self, max_failures: i32, max_keys: usize) -> LoginRateLimiter {
            let time = Arc::clone(&self.0);
            LoginRateLimiter::with_time_source(
                max_failures,
                Duration::from_secs(60),
                max_keys,
                Arc::new(move || Duration::from_secs(time.load(Ordering::SeqCst))),
            )
        }
    }

    fn assert_throttle(decision: Decision) {
        assert!(matches!(decision, Decision::Throttle { .. }));
    }

    #[test]
    fn backward_clock_before_origin_keeps_failures_throttled() {
        let time = FakeTimeSource::default();
        time.set(100);
        let rl = time.limiter(1, 8);
        time.set(90);
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
        rl.record_failure("1.2.3.4", "alice");
        assert_eq!(
            rl.check("1.2.3.4", "alice"),
            Decision::Throttle {
                backoff: Duration::from_secs(60)
            }
        );
    }

    #[test]
    fn backward_clock_before_failure_keeps_failure_age_at_zero() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(1, 8);
        time.set(20);
        rl.record_failure("1.2.3.4", "alice");
        time.set(10);
        assert_eq!(
            rl.check("1.2.3.4", "alice"),
            Decision::Throttle {
                backoff: Duration::from_secs(60)
            }
        );
        rl.record_failure("1.2.3.4", "alice");
        time.set(80);
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
    }

    #[test]
    fn repeated_failures_past_the_threshold_for_one_ip_username_throttle() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, DEFAULT_MAX_KEYS);
        for _ in 0..3 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_throttle(rl.check("1.2.3.4", "alice"));
    }

    #[test]
    fn a_different_ip_for_the_same_username_is_allowed_never_a_global_per_username_lockout() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, DEFAULT_MAX_KEYS);
        for _ in 0..10 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_eq!(rl.check("9.9.9.9", "alice"), Decision::Allowed);
    }

    #[test]
    fn the_same_ip_across_different_usernames_is_throttled_by_the_per_ip_key() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, DEFAULT_MAX_KEYS);
        rl.record_failure("1.2.3.4", "a");
        rl.record_failure("1.2.3.4", "b");
        rl.record_failure("1.2.3.4", "c");
        assert_throttle(rl.check("1.2.3.4", "d"));
    }

    #[test]
    fn the_window_relaxes_after_it_elapses() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, DEFAULT_MAX_KEYS);
        for _ in 0..3 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_throttle(rl.check("1.2.3.4", "alice"));
        time.set(61);
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
    }

    #[test]
    fn a_fresh_limiter_instance_restart_is_allowed_the_in_process_reset_on_restart_tradeoff() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, DEFAULT_MAX_KEYS);
        for _ in 0..10 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_eq!(
            time.limiter(3, DEFAULT_MAX_KEYS).check("1.2.3.4", "alice"),
            Decision::Allowed
        );
    }

    #[test]
    fn a_fully_aged_key_is_dropped_on_the_next_check_the_map_shrinks_back_toward_idle() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, DEFAULT_MAX_KEYS);
        for i in 0..50 {
            rl.record_failure(&format!("10.0.0.{i}"), "alice");
        }
        assert!(rl.tracked_keys() > 0);
        time.set(61);
        for i in 0..50 {
            let _ = rl.check(&format!("10.0.0.{i}"), "alice");
        }
        assert_eq!(rl.tracked_keys(), 0);
    }

    #[test]
    fn the_map_stays_bounded_under_many_distinct_keys_never_exceeds_the_hard_cap() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, 64);
        for i in 0..1_000 {
            rl.record_failure(&format!("10.{}.{}.7", i / 256, i % 256), &format!("u{i}"));
        }
        assert!(rl.tracked_keys() <= 64);
    }

    #[test]
    fn fail_closed_a_brand_new_key_under_attack_still_throttles_even_with_the_map_saturated() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, 8);
        for i in 0..1_000 {
            rl.record_failure(
                &format!("7.{}.{}.3", i / 256, i % 256),
                &format!("dummy{i}"),
            );
        }
        assert!(rl.tracked_keys() <= 8);
        for _ in 0..3 {
            rl.record_failure("5.5.5.5", "victim");
        }
        assert_throttle(rl.check("5.5.5.5", "victim"));
    }

    #[test]
    fn an_actively_attacked_key_survives_a_flood_of_distinct_keys_it_stays_hot_never_evicted() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(3, 8);
        for _ in 0..3 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_throttle(rl.check("1.2.3.4", "alice"));
        for i in 0..1_000 {
            rl.record_failure(&format!("9.{}.{}.1", i / 256, i % 256), &format!("u{i}"));
            let _ = rl.check("1.2.3.4", "alice");
        }
        assert!(rl.tracked_keys() <= 8);
        assert_throttle(rl.check("1.2.3.4", "alice"));
    }

    #[test]
    fn backoff_uses_the_oldest_failure_and_expiry_is_exact() {
        let time = FakeTimeSource::default();
        time.set(100);
        let rl = time.limiter(2, 8);
        rl.record_failure("1.2.3.4", "alice");
        time.set(110);
        rl.record_failure("1.2.3.4", "alice");
        time.set(159);
        assert_eq!(
            rl.check("1.2.3.4", "alice"),
            Decision::Throttle {
                backoff: Duration::from_secs(1)
            }
        );
        time.set(160);
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
        time.set(170);
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
        assert_eq!(rl.tracked_keys(), 0);
    }

    #[test]
    fn retained_failures_are_capped_at_sixty_four() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(65, 8);
        for _ in 0..1_000 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
    }

    #[test]
    fn user_window_supplies_the_longer_backoff() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(1, 3);
        rl.record_failure("1.2.3.4", "bob");
        time.set(10);
        rl.record_failure("1.2.3.4", "alice");
        time.set(20);
        assert_eq!(
            rl.check("1.2.3.4", "alice"),
            Decision::Throttle {
                backoff: Duration::from_secs(50)
            }
        );
    }

    #[test]
    fn concurrent_records_share_both_windows() {
        let time = FakeTimeSource::default();
        let rl = time.limiter(64, 8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let rl = &rl;
                scope.spawn(move || {
                    for _ in 0..8 {
                        rl.record_failure("1.2.3.4", "alice");
                    }
                });
            }
        });
        assert_eq!(rl.tracked_keys(), 2);
        assert_throttle(rl.check("1.2.3.4", "alice"));
    }

    #[test]
    fn zero_capacity_never_retains_a_key_and_nonpositive_caps_only_throttle_tracked_keys() {
        let time = FakeTimeSource::default();
        let empty = time.limiter(0, 0);
        empty.record_failure("1.2.3.4", "alice");
        assert_eq!(empty.tracked_keys(), 0);
        assert_eq!(empty.check("1.2.3.4", "alice"), Decision::Allowed);
        let rl = time.limiter(-1, 8);
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
        rl.record_failure("1.2.3.4", "alice");
        assert_throttle(rl.check("1.2.3.4", "alice"));
    }

    #[test]
    fn default_settings_allow_four_failures_and_throttle_the_fifth() {
        let rl = LoginRateLimiter::new();
        for _ in 0..4 {
            rl.record_failure("1.2.3.4", "alice");
        }
        assert_eq!(rl.check("1.2.3.4", "alice"), Decision::Allowed);
        rl.record_failure("1.2.3.4", "alice");
        assert_throttle(rl.check("1.2.3.4", "alice"));
    }
}
