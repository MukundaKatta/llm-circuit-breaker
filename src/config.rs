//! Breaker tunables.

use std::time::Duration;

/// Configuration for a [`CircuitBreaker`](crate::CircuitBreaker).
#[derive(Debug, Clone, Copy)]
pub struct BreakerConfig {
    /// Consecutive failures (that pass `should_count`) before the breaker
    /// opens. Once open, calls are rejected without running the closure
    /// until `reset_timeout` elapses.
    pub failure_threshold: u32,
    /// How long the breaker stays in `Open` before letting a probe call
    /// through (which transitions it to `HalfOpen`).
    pub reset_timeout: Duration,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: 5,
            reset_timeout: Duration::from_secs(30),
        }
    }
}

impl BreakerConfig {
    /// Chainable setter for `failure_threshold`.
    pub fn with_failure_threshold(mut self, n: u32) -> Self {
        self.failure_threshold = n;
        self
    }
    /// Chainable setter for `reset_timeout`.
    pub fn with_reset_timeout(mut self, d: Duration) -> Self {
        self.reset_timeout = d;
        self
    }
}
