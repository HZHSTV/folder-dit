//! Time since input anywhere in the current desktop login session.
//!
//! This reads only the operating system's elapsed-time counter. It does not
//! install an event tap, record input, or inspect another application's content.

use std::time::Duration;

/// Return the current session's input idle time, or `None` if unavailable.
///
/// Callers should suspend background work when the result is `None`.
/// Windows readings beyond half the 32-bit tick range (about 24.8 days) are
/// ambiguous and deliberately return `None` rather than guess an idle duration.
pub fn idle_for() -> Option<Duration> {
    platform::idle_for()
}

#[cfg(any(target_os = "macos", test))]
fn duration_from_seconds(seconds: f64) -> Option<Duration> {
    Duration::try_from_secs_f64(seconds).ok()
}

#[cfg(any(target_os = "windows", test))]
fn duration_from_windows_ticks(uptime_millis: u64, last_input_tick: u32) -> Option<Duration> {
    // LASTINPUTINFO uses GetTickCount's 32-bit clock even though uptime is 64-bit.
    // Modular subtraction handles an input immediately before the 49.7-day wrap.
    let elapsed = (uptime_millis as u32).wrapping_sub(last_input_tick);
    // GetLastInputInfo may report non-monotonic/injected timestamps. A small
    // future tick must not become almost 49.7 days of apparent inactivity.
    if elapsed > i32::MAX as u32 || u64::from(elapsed) > uptime_millis {
        return None;
    }
    Some(Duration::from_millis(u64::from(elapsed)))
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Duration, duration_from_seconds};

    // CGEventTypes.h: CGEventSourceStateID is int32_t, CGEventType is uint32_t.
    const COMBINED_SESSION_STATE: i32 = 0;
    const ANY_INPUT_EVENT_TYPE: u32 = u32::MAX;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state_id: i32, event_type: u32) -> f64;
    }

    pub(super) fn idle_for() -> Option<Duration> {
        // SAFETY: The two values are public CoreGraphics constants. This API
        // takes no pointers and only returns elapsed seconds for the session.
        let seconds = unsafe {
            CGEventSourceSecondsSinceLastEventType(COMBINED_SESSION_STATE, ANY_INPUT_EVENT_TYPE)
        };
        duration_from_seconds(seconds)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{Duration, duration_from_windows_ticks};

    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        tick: u32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount64() -> u64;
    }

    pub(super) fn idle_for() -> Option<Duration> {
        let mut info = LastInputInfo {
            size: std::mem::size_of::<LastInputInfo>() as u32,
            tick: 0,
        };
        // SAFETY: info has the documented LASTINPUTINFO C layout, initialized
        // cbSize, and lives until the synchronous function returns.
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return None;
        }
        // Read uptime after input info so ordinary intervening clock ticks do
        // not make the input timestamp appear to come from the future.
        // SAFETY: GetTickCount64 has no arguments or preconditions.
        let uptime_millis = unsafe { GetTickCount64() };
        duration_from_windows_ticks(uptime_millis, info.tick)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::Duration;

    pub(super) fn idle_for() -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_seconds_preserve_zero_and_fractional_durations() {
        assert_eq!(duration_from_seconds(0.0), Some(Duration::ZERO));
        assert_eq!(
            duration_from_seconds(1.125),
            Some(Duration::from_millis(1125))
        );
    }

    #[test]
    fn invalid_elapsed_seconds_fail_closed() {
        for seconds in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX] {
            assert_eq!(duration_from_seconds(seconds), None);
        }
    }

    #[test]
    fn windows_tick_delta_handles_long_uptime_and_counter_wrap() {
        let wrap = 1_u64 << 32;
        assert_eq!(
            duration_from_windows_ticks(1000, 1000),
            Some(Duration::ZERO)
        );
        assert_eq!(
            duration_from_windows_ticks(wrap * 3 + 10_000, 8_500),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(
            duration_from_windows_ticks(wrap + 25, u32::MAX - 74),
            Some(Duration::from_millis(100))
        );
    }

    #[test]
    fn impossible_or_ambiguous_windows_ticks_fail_closed() {
        let wrap = 1_u64 << 32;
        assert_eq!(duration_from_windows_ticks(1000, 1001), None);
        assert_eq!(duration_from_windows_ticks(wrap + 1000, 1001), None);
        assert_eq!(duration_from_windows_ticks(5, u32::MAX - 10), None);
        assert_eq!(duration_from_windows_ticks(wrap, 1 << 31), None);
    }
}
