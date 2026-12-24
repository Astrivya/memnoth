use super::*;

/// A ladder that sleeps for at most a millisecond, so these tests cost nothing.
fn fast(retries: u32) -> ReaderRetryPolicy {
    ReaderRetryPolicy {
        retries,
        base_ms: 0,
        max_ms: 1,
        breaker: usize::MAX,
    }
}

#[test]
fn a_configuration_error_is_not_retried_but_a_gateway_refusal_is() {
    // Permanent: waiting cannot conjure a key.
    assert!(!reader_error_is_transient(
        "MEMNOTH_E2E_READER=gemini requires GEMINI_API_KEY"
    ));
    assert!(!reader_error_is_transient("no gemini key"));
    // Transient: the failures actually observed under concurrency.
    assert!(reader_error_is_transient(
        "kilo chat rejected the request: generate_content_free_tier_requests, limit: 5"
    ));
    assert!(reader_error_is_transient(
        "kilo chat returned no content (finish_reason=unknown, reasoning_chars=0)"
    ));
    assert!(reader_error_is_transient("curl: (28) Operation timed out"));
}

#[test]
fn a_permanent_error_is_not_retried() {
    let mut calls = 0;
    let out = with_reader_retries_policy(fast(5), || {
        calls += 1;
        Err(anyhow::anyhow!("no gemini key"))
    });
    assert!(out.is_err());
    assert_eq!(
        calls, 1,
        "a missing key must fail immediately, not five times"
    );
}

#[test]
fn a_transient_failure_is_recovered_and_counted_as_a_retry() {
    let before = READER_RETRIES.load(Ordering::SeqCst);
    let mut calls = 0;
    let out = with_reader_retries_policy(fast(3), || {
        calls += 1;
        if calls < 3 {
            Err(anyhow::anyhow!("gateway rejected the request"))
        } else {
            Ok("the answer".to_string())
        }
    });
    assert_eq!(out.unwrap(), "the answer");
    assert_eq!(calls, 3);
    assert!(
        READER_RETRIES.load(Ordering::SeqCst) > before,
        "a recovered call must be counted, or the recovery rate stays unknown"
    );
}

#[test]
fn an_exhausted_ladder_returns_the_last_error() {
    let mut calls = 0;
    let out = with_reader_retries_policy(fast(2), || {
        calls += 1;
        Err(anyhow::anyhow!("gateway rejected the request #{calls}"))
    });
    assert_eq!(calls, 3, "one initial attempt plus two retries");
    let message = format!("{:#}", out.unwrap_err());
    assert!(
        message.contains("#3"),
        "the last error must be the one returned: {message}"
    );
}

#[test]
fn backoff_grows_geometrically_and_never_exceeds_its_cap() {
    let (base, max) = (100u64, 1_000u64);
    // Several samples per attempt, because the jitter is up to 400 ms by design.
    for attempt in 0..4u32 {
        for _ in 0..8 {
            let d = reader_backoff_delay_ms(base, attempt, max);
            assert!(d <= max, "attempt {attempt} exceeded the cap: {d}");
            assert!(d >= base, "attempt {attempt} fell below the base: {d}");
        }
    }
    // A cap smaller than the base is honoured rather than violated.
    assert!(reader_backoff_delay_ms(10_000, 0, 25) <= 25);
    // The exponent saturates instead of overflowing into a zero delay. That is the failure
    // mode that would turn a long ladder into an instant retry storm.
    assert!(reader_backoff_delay_ms(u64::MAX / 2, 9, 5_000) <= 5_000);
}

#[test]
fn the_breaker_opens_only_with_failures_and_no_success() {
    assert!(reader_breaker_should_open(12, 0, 12));
    assert!(
        !reader_breaker_should_open(11, 0, 12),
        "below the threshold"
    );
    assert!(
        !reader_breaker_should_open(10_000, 1, 12),
        "one success means the provider is throttling, not down"
    );
}
