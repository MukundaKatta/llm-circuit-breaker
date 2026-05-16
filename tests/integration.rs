//! End-to-end usage shapes.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use llm_circuit_breaker::{BreakerConfig, BreakerError, BreakerState, CircuitBreaker};

#[test]
fn typical_open_close_cycle() {
    let cb = CircuitBreaker::new(
        BreakerConfig::default()
            .with_failure_threshold(3)
            .with_reset_timeout(Duration::from_millis(40)),
    );

    // 3 failures -> open
    for _ in 0..3 {
        let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("ThrottlingException"));
    }
    assert_eq!(cb.state(), BreakerState::Open);

    // short-circuited
    let r: Result<u32, BreakerError<&str>> = cb.call(|_: &&str| true, || Ok(1));
    assert!(matches!(r, Err(BreakerError::Open)));

    // wait, probe, recover
    thread::sleep(Duration::from_millis(60));
    let r: Result<u32, BreakerError<&str>> = cb.call(|_: &&str| true, || Ok(1));
    assert_eq!(r.unwrap(), 1);
    assert_eq!(cb.state(), BreakerState::Closed);
}

#[test]
fn should_count_filter_excludes_caller_bugs() {
    let cb = CircuitBreaker::new(
        BreakerConfig::default()
            .with_failure_threshold(2)
            .with_reset_timeout(Duration::from_secs(60)),
    );

    // 10 caller bugs - none count
    for _ in 0..10 {
        let _: Result<u32, _> = cb.call(
            |e: &&str| *e != "ValidationException",
            || Err::<u32, &str>("ValidationException"),
        );
    }
    assert_eq!(cb.state(), BreakerState::Closed);
}

#[test]
fn shared_breaker_across_threads() {
    let cb = Arc::new(CircuitBreaker::new(
        BreakerConfig::default()
            .with_failure_threshold(10)
            .with_reset_timeout(Duration::from_secs(60)),
    ));

    let mut handles = vec![];
    for _ in 0..20 {
        let cb = Arc::clone(&cb);
        handles.push(thread::spawn(move || {
            let _: Result<u32, _> = cb.call(|_| true, || Err::<u32, &str>("server_error"));
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    // 20 failures, threshold 10 -> open
    assert_eq!(cb.state(), BreakerState::Open);
}

#[test]
fn breaker_error_helpers() {
    let cb = CircuitBreaker::new(BreakerConfig::default().with_failure_threshold(1));
    let _: Result<u32, _> = cb.call(|_: &&str| true, || Err::<u32, &str>("e"));
    let r: Result<u32, BreakerError<&str>> = cb.call(|_: &&str| true, || Ok(1));
    let err = r.unwrap_err();
    assert!(err.was_short_circuited());
    assert!(err.into_inner().is_none());
}
