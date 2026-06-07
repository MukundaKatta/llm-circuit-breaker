//! End-to-end usage shapes.

use std::sync::atomic::{AtomicUsize, Ordering};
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

#[test]
fn only_one_probe_runs_concurrently_in_half_open() {
    // The breaker promises "only one probe at a time" in HalfOpen. With
    // many threads racing once the reset window has elapsed, exactly one
    // should be admitted to run the underlying call; the rest must be
    // short-circuited with BreakerError::Open.
    let cb = Arc::new(CircuitBreaker::new(
        BreakerConfig::default()
            .with_failure_threshold(1)
            .with_reset_timeout(Duration::from_millis(20)),
    ));

    // Open the breaker.
    let _: Result<u32, _> = cb.call(|_: &&str| true, || Err::<u32, &str>("e"));
    assert_eq!(cb.state(), BreakerState::Open);

    // Wait past the reset window so the breaker is eligible for HalfOpen.
    thread::sleep(Duration::from_millis(40));

    let admitted = Arc::new(AtomicUsize::new(0));
    let rejected = Arc::new(AtomicUsize::new(0));
    let mut handles = vec![];
    for _ in 0..16 {
        let cb = Arc::clone(&cb);
        let admitted = Arc::clone(&admitted);
        let rejected = Arc::clone(&rejected);
        handles.push(thread::spawn(move || {
            let r: Result<u32, _> = cb.call(
                |_: &&str| true,
                || {
                    admitted.fetch_add(1, Ordering::SeqCst);
                    // Hold the probe open long enough for the others to race.
                    thread::sleep(Duration::from_millis(30));
                    Err::<u32, &str>("e")
                },
            );
            if matches!(r, Err(BreakerError::Open)) {
                rejected.fetch_add(1, Ordering::SeqCst);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(
        admitted.load(Ordering::SeqCst),
        1,
        "exactly one probe should be admitted in HalfOpen"
    );
    assert_eq!(
        rejected.load(Ordering::SeqCst),
        15,
        "all other concurrent callers should be short-circuited"
    );
}

#[test]
fn probe_failure_reopens_then_new_probe_admitted() {
    // After a failed probe the breaker reopens for another window; once
    // that window elapses a fresh probe must be admitted again (the
    // single-probe slot is released even when the probe fails).
    let cb = CircuitBreaker::new(
        BreakerConfig::default()
            .with_failure_threshold(1)
            .with_reset_timeout(Duration::from_millis(20)),
    );

    let _: Result<u32, _> = cb.call(|_: &&str| true, || Err::<u32, &str>("e"));
    assert_eq!(cb.state(), BreakerState::Open);

    // First probe fails -> reopens.
    thread::sleep(Duration::from_millis(30));
    let r: Result<u32, BreakerError<&str>> = cb.call(|_: &&str| true, || Err::<u32, &str>("e"));
    assert!(matches!(r, Err(BreakerError::Inner("e"))));
    assert_eq!(cb.state(), BreakerState::Open);

    // Second probe succeeds -> closes. This only works if the probe slot
    // was released after the first probe failed.
    thread::sleep(Duration::from_millis(30));
    let r: Result<u32, BreakerError<&str>> = cb.call(|_: &&str| true, || Ok(7));
    assert_eq!(r.unwrap(), 7);
    assert_eq!(cb.state(), BreakerState::Closed);
}
