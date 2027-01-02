//! Pure Jam drift-sync calculation via gentle `±3%` playback-rate nudging
//! (ported from Aurral's `lib/lounge.ts` `computeSyncCorrection`).

/// Drift smaller than this (in milliseconds) is imperceptible: hold at 1.0x.
pub const JAM_DRIFT_NUDGE_MIN_MS: f64 = 80.0;
/// Drift larger than this (in milliseconds) requires a hard seek instead of rate nudging.
pub const JAM_DRIFT_SEEK_THRESHOLD_MS: f64 = 450.0;
/// Maximum playback-rate deviation (`±3%`, i.e. `0.97..=1.03`).
pub const JAM_DRIFT_MAX_RATE_DELTA: f64 = 0.03;
/// Minimum playback-rate deviation applied once drift reaches `JAM_DRIFT_NUDGE_MIN_MS`.
const JAM_DRIFT_MIN_RATE_DELTA: f64 = 0.01;

/// Action a Jam listener should apply to converge onto the host's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JamSyncAction {
    /// Within deadband (`|drift| < 80 ms`): restore playback speed to `1.0`.
    Hold,
    /// Moderate drift (`80 ms <= |drift| <= 450 ms`): gently scale speed in `0.97..=1.03`.
    NudgeRate(f32),
    /// Large drift (`|drift| > 450 ms`): seek to target seconds and restore speed to `1.0`.
    Seek(f64),
}

/// Decide how to correct playback drift between local position (`actual_ms`) and the
/// Jam's expected position (`expected_ms`).
///
/// Positive drift (`expected_ms > actual_ms`) means the listener is behind and speeds up
/// slightly (`> 1.0`); negative drift means the listener is ahead and slows down (`< 1.0`).
pub fn compute_jam_sync_correction(actual_ms: f64, expected_ms: f64) -> JamSyncAction {
    if !actual_ms.is_finite() || !expected_ms.is_finite() {
        return JamSyncAction::Hold;
    }
    let drift_ms = expected_ms - actual_ms;
    let abs_drift = drift_ms.abs();
    if abs_drift < JAM_DRIFT_NUDGE_MIN_MS {
        return JamSyncAction::Hold;
    }
    if abs_drift > JAM_DRIFT_SEEK_THRESHOLD_MS {
        return JamSyncAction::Seek((expected_ms / 1000.0).max(0.0));
    }
    let span = JAM_DRIFT_SEEK_THRESHOLD_MS - JAM_DRIFT_NUDGE_MIN_MS;
    let ratio = (abs_drift - JAM_DRIFT_NUDGE_MIN_MS) / span;
    let delta = (JAM_DRIFT_MIN_RATE_DELTA + ratio * (JAM_DRIFT_MAX_RATE_DELTA - JAM_DRIFT_MIN_RATE_DELTA))
        .min(JAM_DRIFT_MAX_RATE_DELTA);
    let raw_rate = 1.0 + if drift_ms > 0.0 { delta } else { -delta };
    let rounded = (raw_rate * 10_000.0).round() / 10_000.0;
    JamSyncAction::NudgeRate(rounded as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_within_deadband() {
        assert_eq!(compute_jam_sync_correction(10_000.0, 10_000.0), JamSyncAction::Hold);
        assert_eq!(compute_jam_sync_correction(10_000.0, 10_079.9), JamSyncAction::Hold);
        assert_eq!(compute_jam_sync_correction(10_079.9, 10_000.0), JamSyncAction::Hold);
    }

    #[test]
    fn nudges_smoothly_when_behind_and_ahead() {
        // Exactly at nudge minimum: ±1%
        assert_eq!(compute_jam_sync_correction(10_000.0, 10_080.0), JamSyncAction::NudgeRate(1.01));
        assert_eq!(compute_jam_sync_correction(10_080.0, 10_000.0), JamSyncAction::NudgeRate(0.99));

        // Midpoint between 80 ms and 450 ms (265 ms): ±2%
        assert_eq!(compute_jam_sync_correction(10_000.0, 10_265.0), JamSyncAction::NudgeRate(1.02));
        assert_eq!(compute_jam_sync_correction(10_265.0, 10_000.0), JamSyncAction::NudgeRate(0.98));

        // At 450 ms boundary: ±3%
        assert_eq!(compute_jam_sync_correction(10_000.0, 10_450.0), JamSyncAction::NudgeRate(1.03));
        assert_eq!(compute_jam_sync_correction(10_450.0, 10_000.0), JamSyncAction::NudgeRate(0.97));
    }

    #[test]
    fn nudges_are_monotonic_and_bounded() {
        let mut prev_behind = 1.0f32;
        let mut prev_ahead = 1.0f32;
        for drift in (80..=450).step_by(10) {
            let d = drift as f64;
            match compute_jam_sync_correction(5_000.0, 5_000.0 + d) {
                JamSyncAction::NudgeRate(r) => {
                    assert!(r >= prev_behind && r <= 1.03, "behind drift {d}: {r} vs {prev_behind}");
                    prev_behind = r;
                }
                other => panic!("expected NudgeRate for +{d}ms, got {other:?}"),
            }
            match compute_jam_sync_correction(5_000.0 + d, 5_000.0) {
                JamSyncAction::NudgeRate(r) => {
                    assert!(r <= prev_ahead && r >= 0.97, "ahead drift {d}: {r} vs {prev_ahead}");
                    prev_ahead = r;
                }
                other => panic!("expected NudgeRate for -{d}ms, got {other:?}"),
            }
        }
    }

    #[test]
    fn seeks_beyond_threshold_and_clamps_negative_target() {
        assert_eq!(compute_jam_sync_correction(10_000.0, 10_451.0), JamSyncAction::Seek(10.451));
        assert_eq!(compute_jam_sync_correction(10_451.0, 10_000.0), JamSyncAction::Seek(10.0));
        assert_eq!(compute_jam_sync_correction(2_000.0, -500.0), JamSyncAction::Seek(0.0));
    }

    #[test]
    fn non_finite_inputs_hold_safely() {
        assert_eq!(compute_jam_sync_correction(f64::NAN, 10_000.0), JamSyncAction::Hold);
        assert_eq!(compute_jam_sync_correction(10_000.0, f64::INFINITY), JamSyncAction::Hold);
        assert_eq!(compute_jam_sync_correction(f64::NEG_INFINITY, 0.0), JamSyncAction::Hold);
    }
}
