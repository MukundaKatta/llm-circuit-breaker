//! Breaker state machine.

use std::sync::Mutex;
use std::time::Instant;

use crate::config::BreakerConfig;
use crate::error::BreakerError;

/// Observable state of the breaker. Returned by [`CircuitBreaker::state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    /// Calls pass through; failures are counted.
    Closed,
    /// All calls are short-circuited until the reset window elapses.
    Open,
    /// A probe call is allowed through to test if the service recovered.
    HalfOpen,
}

#[derive(Debug)]
struct Inner {
    failures: u32,
    state: BreakerState,
    opened_at: Option<Instant>,
    /// True while a HalfOpen probe call is running outside the lock.
    /// Concurrent callers are short-circuited so only one probe is in
    /// flight at a time.
    probe_in_flight: bool,
}

/// Thread-safe circuit breaker.
///
/// Wraps a configurable failure threshold and reset timeout. Use
/// [`CircuitBreaker::call`] to wrap any `Result`-returning operation.
#[derive(Debug)]
pub struct CircuitBreaker {
    config: BreakerConfig,
    inner: Mutex<Inner>,
}

impl CircuitBreaker {
    /// Create a new breaker in the Closed state.
    pub fn new(config: BreakerConfig) -> Self {
        Self {
            config,
            inner: Mutex::new(Inner {
                failures: 0,
                state: BreakerState::Closed,
                opened_at: None,
                probe_in_flight: false,
            }),
        }
    }

    /// Current state. Note this is a snapshot; another thread may change
    /// it immediately after this returns.
    pub fn state(&self) -> BreakerState {
        let mut inner = self.inner.lock().expect("breaker lock poisoned");
        self.maybe_half_open(&mut inner);
        inner.state
    }

    /// Manually reset the breaker to Closed.
    pub fn reset(&self) {
        let mut inner = self.inner.lock().expect("breaker lock poisoned");
        inner.state = BreakerState::Closed;
        inner.failures = 0;
        inner.opened_at = None;
        inner.probe_in_flight = false;
    }

    /// Run `op` under the breaker.
    ///
    /// `should_count` decides whether a given error counts as a failure
    /// (typically only server/throttle errors). Return `false` for caller
    /// errors so they don't poison the breaker.
    ///
    /// Returns `BreakerError::Open` if the breaker rejected the call
    /// without running it.
    pub fn call<T, E, F>(
        &self,
        should_count: impl Fn(&E) -> bool,
        op: F,
    ) -> Result<T, BreakerError<E>>
    where
        F: FnOnce() -> Result<T, E>,
    {
        // step 1: take a snapshot decision under the lock. Track whether
        // this call is the single HalfOpen probe so we can release the
        // slot afterwards.
        let is_probe = {
            let mut inner = self.inner.lock().expect("breaker lock poisoned");
            self.maybe_half_open(&mut inner);
            match inner.state {
                BreakerState::Open => return Err(BreakerError::Open),
                BreakerState::HalfOpen => {
                    // Only one probe may run at a time. If another probe
                    // is already in flight, short-circuit this caller.
                    if inner.probe_in_flight {
                        return Err(BreakerError::Open);
                    }
                    inner.probe_in_flight = true;
                    true
                }
                BreakerState::Closed => false,
            }
        };

        // step 2: run the call OUTSIDE the lock
        let result = op();

        // step 3: update state based on the outcome
        let mut inner = self.inner.lock().expect("breaker lock poisoned");
        if is_probe {
            // This probe has resolved; release the slot regardless of
            // outcome so future probes (or a manual reset) can proceed.
            inner.probe_in_flight = false;
        }
        match &result {
            Ok(_) => {
                // success in any state -> close
                inner.state = BreakerState::Closed;
                inner.failures = 0;
                inner.opened_at = None;
            }
            Err(e) => {
                if should_count(e) {
                    inner.failures += 1;
                    if is_probe || inner.failures >= self.config.failure_threshold {
                        inner.state = BreakerState::Open;
                        inner.opened_at = Some(Instant::now());
                    }
                }
                // else: leave counters alone; uncounted errors are caller bugs
            }
        }
        result.map_err(BreakerError::Inner)
    }

    /// If we're Open and the reset window has elapsed, transition to
    /// HalfOpen. Caller must hold the lock.
    fn maybe_half_open(&self, inner: &mut Inner) {
        if inner.state != BreakerState::Open {
            return;
        }
        let opened_at = match inner.opened_at {
            Some(t) => t,
            None => return,
        };
        if opened_at.elapsed() >= self.config.reset_timeout {
            inner.state = BreakerState::HalfOpen;
            // keep failures count; we'll reset on Closed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn cfg(threshold: u32, reset_ms: u64) -> BreakerConfig {
        BreakerConfig::default()
            .with_failure_threshold(threshold)
            .with_reset_timeout(Duration::from_millis(reset_ms))
    }

    #[test]
    fn passes_through_when_closed() {
        let cb = CircuitBreaker::new(cfg(3, 1000));
        let r: Result<u32, BreakerError<&str>> = cb.call(|_| true, || Ok(42));
        assert_eq!(r.unwrap(), 42);
        assert_eq!(cb.state(), BreakerState::Closed);
    }

    #[test]
    fn opens_after_threshold_failures() {
        let cb = CircuitBreaker::new(cfg(3, 10_000));
        for i in 0..3 {
            let r: Result<u32, BreakerError<&'static str>> = cb.call(|_| true, || Err("fail"));
            assert!(matches!(r, Err(BreakerError::Inner("fail"))), "iter {i}");
        }
        assert_eq!(cb.state(), BreakerState::Open);
        // next call short-circuits
        let r: Result<u32, BreakerError<&'static str>> = cb.call(|_| true, || Ok(7));
        assert!(matches!(r, Err(BreakerError::Open)));
    }

    #[test]
    fn uncounted_error_does_not_open() {
        // should_count = false -> failures never increment
        let cb = CircuitBreaker::new(cfg(2, 1000));
        for _ in 0..10 {
            let _: Result<u32, _> = cb.call(|_| false, || Err::<u32, &str>("ignored"));
        }
        assert_eq!(cb.state(), BreakerState::Closed);
    }

    #[test]
    fn success_resets_failure_count() {
        let cb = CircuitBreaker::new(cfg(3, 1000));
        // two failures
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        // then success
        let _: Result<u32, BreakerError<&str>> = cb.call(|_| true, || Ok(1));
        // failure count was reset; one more failure shouldn't open
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        assert_eq!(cb.state(), BreakerState::Closed);
    }

    #[test]
    fn half_open_after_reset_window() {
        let cb = CircuitBreaker::new(cfg(2, 50)); // 50ms reset
                                                  // open it
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        assert_eq!(cb.state(), BreakerState::Open);
        // wait past reset window
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(cb.state(), BreakerState::HalfOpen);
    }

    #[test]
    fn half_open_success_closes_breaker() {
        let cb = CircuitBreaker::new(cfg(1, 30));
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        assert_eq!(cb.state(), BreakerState::Open);
        std::thread::sleep(Duration::from_millis(50));
        // probe with success -> closes
        let r: Result<u32, BreakerError<&str>> = cb.call(|_| true, || Ok(99));
        assert_eq!(r.unwrap(), 99);
        assert_eq!(cb.state(), BreakerState::Closed);
    }

    #[test]
    fn half_open_failure_reopens_breaker() {
        let cb = CircuitBreaker::new(cfg(1, 30));
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        std::thread::sleep(Duration::from_millis(50));
        // probe with failure -> reopens
        let r: Result<u32, BreakerError<&'static str>> = cb.call(|_| true, || Err("e"));
        assert!(matches!(r, Err(BreakerError::Inner("e"))));
        assert_eq!(cb.state(), BreakerState::Open);
    }

    #[test]
    fn manual_reset_returns_to_closed() {
        let cb = CircuitBreaker::new(cfg(1, 60_000));
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("e"));
        assert_eq!(cb.state(), BreakerState::Open);
        cb.reset();
        assert_eq!(cb.state(), BreakerState::Closed);
    }
}
