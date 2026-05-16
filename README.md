# llm-circuit-breaker

[![Crates.io](https://img.shields.io/crates/v/llm-circuit-breaker.svg)](https://crates.io/crates/llm-circuit-breaker)
[![Documentation](https://docs.rs/llm-circuit-breaker/badge.svg)](https://docs.rs/llm-circuit-breaker)
[![CI](https://github.com/MukundaKatta/llm-circuit-breaker/actions/workflows/ci.yml/badge.svg)](https://github.com/MukundaKatta/llm-circuit-breaker/actions/workflows/ci.yml)
[![License](https://img.shields.io/crates/l/llm-circuit-breaker.svg)](https://crates.io/crates/llm-circuit-breaker)

**Tiny circuit breaker for LLM API calls.**

[`llm-retry`](https://crates.io/crates/llm-retry) handles individual
transient failures. This handles the case where the provider is clearly
down for everyone: stop calling for a window, let one probe through, and
re-close on success.

## Install

```toml
[dependencies]
llm-circuit-breaker = "0.1"
```

## Use

```rust
use llm_circuit_breaker::{CircuitBreaker, BreakerConfig, BreakerError};
use std::time::Duration;

let cb = CircuitBreaker::new(
    BreakerConfig::default()
        .with_failure_threshold(5)
        .with_reset_timeout(Duration::from_secs(30)),
);

let result = cb.call(
    |err: &MyError| err.is_server_or_throttle(),
    || anthropic_client.messages_create(&req),
);

match result {
    Ok(resp) => { /* use it */ }
    Err(BreakerError::Open) => { /* breaker short-circuited - don't even retry */ }
    Err(BreakerError::Inner(e)) => { /* the call ran and failed; could retry via llm-retry */ }
}
```

## States

- **Closed**: calls pass through, failures are counted.
- **Open**: after `failure_threshold` consecutive failures, all calls
  reject with `BreakerError::Open` until `reset_timeout` elapses.
- **HalfOpen**: one probe call is allowed through. If it succeeds the
  breaker closes; if it fails the breaker re-opens for another window.

## `should_count` policy

The `should_count: Fn(&E) -> bool` argument decides whether a given error
counts as a "service failure" for the breaker. Typically you only count
throttle/server errors and skip validation / auth bugs (those are caller
problems and shouldn't poison the breaker for everyone else):

```rust
use llm_retry::predicates;

cb.call(
    |e: &str| predicates::is_bedrock_retryable(e),
    || bedrock_call(),
)
```

## What it does NOT do

- No retry. Pair with `llm-retry` for that.
- No half-open burst probe (only one probe at a time). For higher-throughput
  recovery, run multiple breakers.
- No async runtime lock-in. The internal lock is a plain `std::sync::Mutex`
  held only for the microseconds of a state update.
- No metrics emission. Read `cb.state()` from your own observability path.

## License

MIT OR Apache-2.0
