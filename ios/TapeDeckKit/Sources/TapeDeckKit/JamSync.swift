import Foundation

/// Pure Jam drift-sync calculation via gentle `±3%` playback-rate nudging
/// (ported from Aurral's `lib/lounge.ts` `computeSyncCorrection` and matching Rust `player/core/src/jam.rs`).
public enum JamSyncCorrection: Equatable, Sendable {
    /// Within deadband (`|drift| < 80 ms`): restore playback speed to `1.0`.
    case hold
    /// Moderate drift (`80 ms <= |drift| <= 450 ms`): gently scale speed in `0.97...1.03`.
    case nudgeRate(Float)
    /// Large drift (`|drift| > 450 ms`): seek to target seconds and restore speed to `1.0`.
    case seek(TimeInterval)

    /// Drift smaller than this (in milliseconds) is imperceptible: hold at `1.0x`.
    public static let driftNudgeMinMs: Double = 80
    /// Drift larger than this (in milliseconds) requires a hard seek instead of rate nudging.
    public static let driftSeekThresholdMs: Double = 450
    /// Maximum playback-rate deviation (`±3%`, i.e. `0.97...1.03`).
    public static let driftMaxRateDelta: Double = 0.03
    /// Minimum playback-rate deviation applied once drift reaches `driftNudgeMinMs`.
    private static let driftMinRateDelta: Double = 0.01

    /// Decide how to correct playback drift between local position (`actualMs`) and the
    /// Jam's expected position (`expectedMs`).
    ///
    /// Positive drift (`expectedMs > actualMs`) means the listener is behind and speeds up
    /// slightly (`> 1.0`); negative drift means the listener is ahead and slows down (`< 1.0`).
    public static func compute(actualMs: Double, expectedMs: Double) -> JamSyncCorrection {
        guard actualMs.isFinite, expectedMs.isFinite else { return .hold }
        let driftMs = expectedMs - actualMs
        let absDrift = abs(driftMs)
        if absDrift < driftNudgeMinMs {
            return .hold
        }
        if absDrift > driftSeekThresholdMs {
            return .seek(max(0, expectedMs / 1000.0))
        }
        let span = driftSeekThresholdMs - driftNudgeMinMs
        let ratio = (absDrift - driftNudgeMinMs) / span
        let delta = min(driftMaxRateDelta, driftMinRateDelta + ratio * (driftMaxRateDelta - driftMinRateDelta))
        let rawRate = 1.0 + (driftMs > 0 ? delta : -delta)
        let rounded = (rawRate * 10_000.0).rounded() / 10_000.0
        return .nudgeRate(Float(rounded))
    }
}
