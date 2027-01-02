import Foundation

/// Silence detection threshold policy and window-peak scanners for silence-trimmed crossfades, matching Elovaire.
public enum CrossfadeSilencePolicy {
    public static let baseLevelDb: Float = -80
    public static let minLevelDb: Float = -100
    public static let maxLevelDb: Float = -60
    public static let levelStepDb: Float = 5
    /// `-80 dBFS` expressed as a linear PCM sample amplitude (`0.0001`).
    public static let baseAmplitudeThreshold: Float = 0.0001
    /// Minimum trimmed silence duration (100 ms) used when forming a playback cue.
    public static let minimumSilenceSeconds: Double = 0.1

    /// Clamps `value` into `-100...-60 dBFS` and snaps to `5 dB` steps. Non-finite inputs return `-80 dBFS`.
    public static func sanitizeLevelDb(_ value: Float) -> Float {
        guard value.isFinite else { return baseLevelDb }
        let bounded = min(max(value, minLevelDb), maxLevelDb)
        let steps = ((bounded - minLevelDb) / levelStepDb).rounded()
        return steps * levelStepDb + minLevelDb
    }

    /// Linear sample amplitude threshold for a dBFS level (sanitized first).
    public static func amplitudeThreshold(forDb value: Float) -> Float {
        powf(10, sanitizeLevelDb(value) / 20)
    }

    /// Trailing silence duration in seconds from ordered window amplitude/RMS peaks.
    public static func detectTrailingSilence(windowPeaks: [Float], windowSec: Double, threshold: Float) -> Double {
        guard windowSec.isFinite, windowSec > 0, threshold.isFinite, threshold >= 0, !windowPeaks.isEmpty else { return 0 }
        var silentCount = 0
        var sawUsable = false
        for peak in windowPeaks.reversed() {
            guard peak.isFinite, peak >= 0 else { continue }
            sawUsable = true
            if peak >= threshold { break }
            silentCount += 1
        }
        return sawUsable ? Double(silentCount) * windowSec : 0
    }

    /// Leading silence duration in seconds from ordered window amplitude/RMS peaks.
    public static func detectLeadingSilence(windowPeaks: [Float], windowSec: Double, threshold: Float) -> Double {
        guard windowSec.isFinite, windowSec > 0, threshold.isFinite, threshold >= 0, !windowPeaks.isEmpty else { return 0 }
        var silentCount = 0
        var sawUsable = false
        for peak in windowPeaks {
            guard peak.isFinite, peak >= 0 else { continue }
            sawUsable = true
            if peak >= threshold { break }
            silentCount += 1
        }
        return sawUsable ? Double(silentCount) * windowSec : 0
    }
}

/// Detected mix-out and mix-in points (in seconds) for a silence-trimmed crossfade between two tracks.
public struct CrossfadeCue: Equatable, Sendable {
    public var outgoingMixOut: Double
    public var incomingMixIn: Double
    public var outgoingTrailingSilence: Double
    public var incomingLeadingSilence: Double

    public init(
        outgoingMixOut: Double,
        incomingMixIn: Double = 0,
        outgoingTrailingSilence: Double = 0,
        incomingLeadingSilence: Double = 0
    ) {
        self.outgoingMixOut = outgoingMixOut
        self.incomingMixIn = incomingMixIn
        self.outgoingTrailingSilence = outgoingTrailingSilence
        self.incomingLeadingSilence = incomingLeadingSilence
    }

    public static func fallback(outgoingDuration: Double) -> CrossfadeCue {
        CrossfadeCue(
            outgoingMixOut: outgoingDuration.isFinite ? max(0, outgoingDuration) : 0,
            incomingMixIn: 0,
            outgoingTrailingSilence: 0,
            incomingLeadingSilence: 0
        )
    }

    public static func detectTrailingSilence(windowPeaks: [Float], windowSec: Double, threshold: Float) -> Double {
        CrossfadeSilencePolicy.detectTrailingSilence(windowPeaks: windowPeaks, windowSec: windowSec, threshold: threshold)
    }

    public static func detectLeadingSilence(windowPeaks: [Float], windowSec: Double, threshold: Float) -> Double {
        CrossfadeSilencePolicy.detectLeadingSilence(windowPeaks: windowPeaks, windowSec: windowSec, threshold: threshold)
    }
}

/// Resolved crossfade timing plan bounded safely by both track durations.
public struct CrossfadeTransitionPlan: Equatable, Sendable {
    public var outgoingMixOut: Double
    public var fadeStart: Double
    public var fadeDuration: Double
    public var incomingMixIn: Double

    public init(outgoingMixOut: Double, fadeStart: Double, fadeDuration: Double, incomingMixIn: Double) {
        self.outgoingMixOut = outgoingMixOut
        self.fadeStart = fadeStart
        self.fadeDuration = fadeDuration
        self.incomingMixIn = incomingMixIn
    }

    /// Computes a safe crossfade schedule from `cue`, bounding `outgoingMixOut`, `incomingMixIn`, and `fadeDuration`.
    public static func make(
        cue: CrossfadeCue,
        outgoingDuration: Double,
        incomingDuration: Double = 0,
        fadeDuration: Double
    ) -> CrossfadeTransitionPlan {
        let outDur = outgoingDuration.isFinite ? max(0, outgoingDuration) : 0
        let rawMixOut = cue.outgoingMixOut.isFinite ? cue.outgoingMixOut : outDur
        let mixOut = min(max(0, rawMixOut), outDur)

        let inDur = incomingDuration.isFinite ? max(0, incomingDuration) : 0
        let requestedMixIn = cue.incomingMixIn.isFinite ? max(0, cue.incomingMixIn) : 0
        let incomingMixIn: Double = (inDur > 0 && requestedMixIn >= inDur) ? 0 : requestedMixIn
        let incomingAvailable: Double = inDur > 0 ? max(0, inDur - incomingMixIn) : .greatestFiniteMagnitude

        let requestedFade = fadeDuration.isFinite ? max(0, fadeDuration) : 0
        let clampedFade = max(0, min(min(requestedFade, mixOut), incomingAvailable))
        let fadeStart = max(0, mixOut - clampedFade)

        return CrossfadeTransitionPlan(
            outgoingMixOut: mixOut,
            fadeStart: fadeStart,
            fadeDuration: clampedFade,
            incomingMixIn: incomingMixIn
        )
    }
}
