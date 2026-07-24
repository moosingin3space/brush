//! Wall-clock access.
//!
//! `std::time::SystemTime::now()` is unimplemented on
//! `wasm32-unknown-unknown` and panics if called. This module wraps it so the
//! rest of the shell can read the clock uniformly: everywhere the standard
//! implementation works it is used directly, and on that one target the host
//! clock is read through `web-time` instead (the JS `Date`/`Performance`
//! clock, in the browser-like environments that target runs in).

/// Returns the current wall-clock time.
///
/// Equivalent to [`std::time::SystemTime::now`] on every platform whose
/// standard library implements it. On `wasm32-unknown-unknown`, where it is
/// not implemented, the host clock is consulted instead; if the host cannot
/// provide a time, [`std::time::UNIX_EPOCH`] is returned rather than panicking.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub fn now() -> std::time::SystemTime {
    std::time::SystemTime::now()
}

/// Returns the current wall-clock time, read from the host via `web-time`.
///
/// See the always-available variant for details.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub fn now() -> std::time::SystemTime {
    // `web_time::SystemTime` is a distinct type, so bridge through the duration
    // since the epoch. The arithmetic on `std::time::UNIX_EPOCH` is pure and
    // does not touch the (unimplemented) platform clock.
    let since_epoch = web_time::SystemTime::now()
        .duration_since(web_time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    std::time::UNIX_EPOCH + since_epoch
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn)]
mod tests {
    use super::*;

    #[test]
    fn now_is_after_the_epoch_and_monotonic() -> Result<(), std::time::SystemTimeError> {
        // A sanity check for the platform paths that run under `cargo test`
        // (everything except wasm/unknown): `now()` must not panic, must sit
        // after the epoch, and must not go backwards across two calls.
        let first = now();
        assert!(first.duration_since(std::time::UNIX_EPOCH)?.as_secs() > 0);

        let second = now();
        assert!(second >= first);

        Ok(())
    }
}
