//! Error type for the breaker.

use thiserror::Error;

/// What `CircuitBreaker::call` returns when not Ok.
#[derive(Debug, Error)]
pub enum BreakerError<E> {
    /// The breaker is open and the call was not attempted.
    #[error("circuit breaker is open; call short-circuited")]
    Open,

    /// The call ran and returned this error.
    #[error("inner error: {0}")]
    Inner(#[source] E),
}

impl<E> BreakerError<E> {
    /// True if the breaker rejected the call without running it.
    pub fn was_short_circuited(&self) -> bool {
        matches!(self, BreakerError::Open)
    }

    /// Unwrap the inner error if present.
    pub fn into_inner(self) -> Option<E> {
        match self {
            BreakerError::Open => None,
            BreakerError::Inner(e) => Some(e),
        }
    }
}
