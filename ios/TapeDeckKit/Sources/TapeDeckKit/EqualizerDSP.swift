import Foundation

/// An 18-band graphic equalizer preset matching Elovaire's center frequencies and `-8...+8 dB` band range.
public struct EqualizerPreset: Equatable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var bandGainsDb: [Float]
    public var preampDb: Float

    public static let frequenciesHz: [Float] = [
        30, 60, 120, 250, 350, 500, 750, 1_000, 1_500,
        2_000, 3_000, 4_000, 5_000, 6_000, 8_000, 10_000, 12_000, 16_000,
    ]
    public static let bandCount = 18
    public static let minGainDb: Float = -8
    public static let maxGainDb: Float = 8
    public static let minPreampDb: Float = -12
    public static let maxPreampDb: Float = 6

    public init(id: String, name: String, bandGainsDb: [Float], preampDb: Float = 0) {
        self.id = id
        self.name = name
        self.bandGainsDb = Self.sanitizeBands(bandGainsDb)
        self.preampDb = Self.sanitizePreamp(preampDb)
    }

    public static func sanitizeBands(_ bands: [Float]) -> [Float] {
        (0..<bandCount).map { i in
            let v = i < bands.count ? bands[i] : 0
            return v.isFinite ? min(max(v, minGainDb), maxGainDb) : 0
        }
    }

    public static func sanitizePreamp(_ preampDb: Float) -> Float {
        preampDb.isFinite ? min(max(preampDb, minPreampDb), maxPreampDb) : 0
    }

    /// Human-readable short label for a band frequency (`"30"`, `"1k"`, `"1.5k"`, `"16k"`).
    public static func frequencyLabel(_ hz: Float) -> String {
        if hz >= 1_000 {
            let k = hz / 1_000
            if k == k.rounded() { return "\(Int(k))k" }
            return String(format: "%.1fk", k)
        }
        return "\(Int(hz.rounded()))"
    }

    public static let flat = EqualizerPreset(
        id: "flat",
        name: "Flat",
        bandGainsDb: Array(repeating: 0, count: bandCount),
        preampDb: 0
    )

    public static let builtIn: [EqualizerPreset] = [
        .flat,
        EqualizerPreset(
            id: "warm",
            name: "Warm",
            bandGainsDb: [2.0, 2.5, 2.5, 2.0, 1.5, 1.0, 0.5, 0.0, -0.5, -0.5, -1.0, -1.0, -1.5, -1.5, -2.0, -2.0, -2.5, -2.5],
            preampDb: 0
        ),
        EqualizerPreset(
            id: "bass-boost",
            name: "Bass Boost",
            bandGainsDb: [5.5, 6.0, 4.5, 2.5, 1.0, 0.0, -0.5, -0.5, 0.0, 0.0, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.0],
            preampDb: 0
        ),
        EqualizerPreset(
            id: "vocal",
            name: "Vocal",
            bandGainsDb: [-1.5, -2.0, -1.0, -0.5, -0.5, -1.0, -0.5, 1.5, 2.0, 2.5, 3.0, 2.5, 2.0, 1.5, 1.0, 0.5, 0.5, 0.0],
            preampDb: 0
        ),
        EqualizerPreset(
            id: "electronic",
            name: "Electronic",
            bandGainsDb: [3.5, 5.0, 4.0, 3.0, 2.0, 1.5, 1.0, 1.0, 0.5, 0.5, 1.0, 1.5, 1.5, 1.5, 2.0, 2.0, 2.5, 2.5],
            preampDb: 0
        ),
        EqualizerPreset(
            id: "jazz",
            name: "Jazz",
            bandGainsDb: [1.5, 2.5, 1.5, 1.0, 0.5, -1.0, -0.5, 1.0, 1.5, 2.0, 2.0, 2.0, 1.5, 1.5, 1.5, 1.0, 1.0, 1.0],
            preampDb: 0
        ),
        EqualizerPreset(
            id: "acoustic",
            name: "Acoustic",
            bandGainsDb: [1.0, 1.5, 1.0, 0.5, 0.0, -1.5, -1.0, 1.5, 1.5, 2.0, 2.0, 2.0, 1.5, 1.5, 1.5, 1.0, 1.0, 0.5],
            preampDb: 0
        ),
        EqualizerPreset(
            id: "late-night",
            name: "Late Night",
            bandGainsDb: [2.5, 3.0, 2.0, 1.0, 0.0, -0.5, -0.5, 0.5, 1.0, 1.0, 0.5, 0.0, -0.5, -1.0, -1.5, -1.5, -2.0, -2.0],
            preampDb: 0
        ),
    ]

    public static func named(_ nameOrID: String) -> EqualizerPreset? {
        let needle = nameOrID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return builtIn.first { $0.name.lowercased() == needle || $0.id == needle }
    }
}

/// Real-time pure Swift 18-band biquad peaking equalizer with 42 ms parameter smoothing, automatic headroom estimation,
/// and a stereo-linked soft-knee safety limiter (`threshold = 0.891`, `knee = 0.035`).
///
/// Pre-allocates all filter buffers at initialization so `process(left:right:count:)` performs zero heap allocations.
public final class EqualizerProcessor {
    public static let bandCount = EqualizerPreset.bandCount
    public static let defaultSmoothingTimeMs: Double = 42
    public static let defaultLimiterThreshold: Float = 0.891
    public static let defaultLimiterKnee: Float = 0.035
    private static let headroomBlend: Float = 0.76
    private static let headroomSafetyMarginDb: Float = 0.5
    private static let maxAutoHeadroomCutDb: Float = 6.0
    private static let updateStrideFrames = 16
    private static let coefficientUpdateStrideFrames = 128
    private static let responseSampleCount = 72
    private static let flatEpsilon: Float = 0.0005

    private struct Biquad {
        var b0: Float = 1
        var b1: Float = 0
        var b2: Float = 0
        var a1: Float = 0
        var a2: Float = 0
        var z1: Float = 0
        var z2: Float = 0

        mutating func setIdentity() {
            b0 = 1; b1 = 0; b2 = 0; a1 = 0; a2 = 0
        }

        mutating func reset() {
            z1 = 0; z2 = 0
        }

        @inline(__always)
        mutating func process(_ x: Float) -> Float {
            let y = b0 * x + z1
            var nz1 = b1 * x - a1 * y + z2
            var nz2 = b2 * x - a2 * y
            if abs(nz1) < 1e-20 { nz1 = 0 }
            if abs(nz2) < 1e-20 { nz2 = 0 }
            z1 = nz1
            z2 = nz2
            return y
        }

        func magnitudeResponseDb(frequencyHz: Float, sampleRateHz: Float) -> Float {
            if abs(b0 - 1) <= 1e-5 && abs(b1) <= 1e-5 && abs(b2) <= 1e-5 && abs(a1) <= 1e-5 && abs(a2) <= 1e-5 {
                return 0
            }
            let omega = 2.0 * Double.pi * Double(max(frequencyHz, 0.1)) / Double(max(sampleRateHz, 1))
            let cos1 = cos(omega), sin1 = sin(omega)
            let cos2 = cos(omega * 2.0), sin2 = sin(omega * 2.0)
            let numR = Double(b0) + Double(b1) * cos1 + Double(b2) * cos2
            let numI = -(Double(b1) * sin1) - (Double(b2) * sin2)
            let denR = 1.0 + Double(a1) * cos1 + Double(a2) * cos2
            let denI = -(Double(a1) * sin1) - (Double(a2) * sin2)
            let numMag = sqrt(numR * numR + numI * numI)
            let denMag = max(sqrt(denR * denR + denI * denI), 1e-12)
            let mag = max(numMag / denMag, 1e-12)
            return Float(20.0 * log10(mag))
        }
    }

    public private(set) var sampleRate: Double
    public let limiterThreshold: Float
    public let limiterKnee: Float
    public let smoothingTimeMs: Double

    /// Pre-allocated raw pointers so audio-thread processing performs zero heap allocations or CoW checks.
    private let bandFreqs: UnsafeMutablePointer<Float>
    private let bandQs: UnsafeMutablePointer<Float>
    private let targetGainsDb: UnsafeMutablePointer<Float>
    private let currentGainsDb: UnsafeMutablePointer<Float>
    private let appliedGainsDb: UnsafeMutablePointer<Float>
    private let activeBandIndices: UnsafeMutablePointer<Int>
    private let leftFilters: UnsafeMutablePointer<Biquad>
    private let rightFilters: UnsafeMutablePointer<Biquad>
    private let probeCoeffs: UnsafeMutablePointer<Biquad>

    private var activeBandCount = 0
    private var targetPreampDb: Float = 0
    private var currentPreampDb: Float = 0
    private var targetAutoHeadroomDb: Float = 0
    private var currentAutoHeadroomDb: Float = 0
    private var targetWetMix: Float = 0
    private var currentWetMix: Float = 0
    private var currentInputGainLinear: Float = 1
    private var currentInputGainDb: Float = .nan

    private var smoothingAlpha: Float = 1
    private var limiterReleaseAlpha: Float = 0.0002
    private var limiterGain: Float = 1
    private var controlFramesRemaining = 0
    private var framesSinceCoeffUpdate = coefficientUpdateStrideFrames
    private var coeffUpdatePending = true
    private var controlsSettled = true

    public var isFlat: Bool { targetWetMix == 0 }
    public var computedHeadroomDb: Float { targetAutoHeadroomDb }
    public var isBypassed: Bool {
        controlsSettled && targetWetMix == 0 && currentWetMix == 0 && limiterGain >= 0.9999
    }

    public init(
        sampleRate: Double = 44_100,
        limiterThreshold: Float = defaultLimiterThreshold,
        limiterKnee: Float = defaultLimiterKnee,
        smoothingTimeMs: Double = defaultSmoothingTimeMs
    ) {
        self.sampleRate = max(8_000, sampleRate.isFinite ? sampleRate : 44_100)
        self.limiterThreshold = min(max(limiterThreshold, 0.5), 0.99)
        self.limiterKnee = min(max(limiterKnee, 0.001), 0.2)
        self.smoothingTimeMs = min(max(smoothingTimeMs, 1), 500)

        let n = Self.bandCount
        bandFreqs = .allocate(capacity: n)
        bandQs = .allocate(capacity: n)
        targetGainsDb = .allocate(capacity: n)
        currentGainsDb = .allocate(capacity: n)
        appliedGainsDb = .allocate(capacity: n)
        activeBandIndices = .allocate(capacity: n)
        leftFilters = .allocate(capacity: n)
        rightFilters = .allocate(capacity: n)
        probeCoeffs = .allocate(capacity: n)

        let freqs = EqualizerPreset.frequenciesHz
        for i in 0..<n {
            bandFreqs[i] = freqs[i]
            bandQs[i] = Self.deriveBandQ(index: i, frequencies: freqs)
            targetGainsDb[i] = 0
            currentGainsDb[i] = 0
            appliedGainsDb[i] = .nan
            activeBandIndices[i] = 0
            leftFilters.advanced(by: i).initialize(to: Biquad())
            rightFilters.advanced(by: i).initialize(to: Biquad())
            probeCoeffs.advanced(by: i).initialize(to: Biquad())
        }
        recomputeAlphas()
    }

    deinit {
        let n = Self.bandCount
        leftFilters.deinitialize(count: n)
        rightFilters.deinitialize(count: n)
        probeCoeffs.deinitialize(count: n)
        bandFreqs.deallocate()
        bandQs.deallocate()
        targetGainsDb.deallocate()
        currentGainsDb.deallocate()
        appliedGainsDb.deallocate()
        activeBandIndices.deallocate()
        leftFilters.deallocate()
        rightFilters.deallocate()
        probeCoeffs.deallocate()
    }

    public func configure(sampleRate newRate: Double) {
        let safeRate = max(8_000, newRate.isFinite ? newRate : 44_100)
        sampleRate = safeRate
        recomputeAlphas()
        reset()
        recomputeAutoHeadroom()
        for i in 0..<Self.bandCount { appliedGainsDb[i] = .nan }
        coeffUpdatePending = true
        controlsSettled = false
    }

    public func reset() {
        for i in 0..<Self.bandCount {
            leftFilters[i].reset()
            rightFilters[i].reset()
        }
        limiterGain = 1
        controlFramesRemaining = 0
        framesSinceCoeffUpdate = Self.coefficientUpdateStrideFrames
        coeffUpdatePending = true
    }

    public func apply(preset: EqualizerPreset) {
        setBands(preset.bandGainsDb, preampDb: preset.preampDb)
    }

    public func setBands(_ gainsDb: [Float], preampDb: Float = 0) {
        gainsDb.withUnsafeBufferPointer { buf in
            setBands(buf, preampDb: preampDb)
        }
    }

    /// Zero-allocation parameter update safe to call from the real-time audio render callback.
    public func setBands(_ gainsDb: UnsafeBufferPointer<Float>, preampDb: Float = 0) {
        let safePreamp = EqualizerPreset.sanitizePreamp(preampDb)
        let nyquistLimit = Float(sampleRate) * 0.5 * 0.9
        var anyNonZero = abs(safePreamp) > Self.flatEpsilon
        var changed = (safePreamp != targetPreampDb)
        targetPreampDb = safePreamp

        for i in 0..<Self.bandCount {
            let raw = i < gainsDb.count ? gainsDb[i] : 0
            let clamped = raw.isFinite ? min(max(raw, EqualizerPreset.minGainDb), EqualizerPreset.maxGainDb) : 0
            let active = bandFreqs[i] < nyquistLimit ? clamped : 0
            if active != targetGainsDb[i] {
                targetGainsDb[i] = active
                changed = true
            }
            if abs(active) > Self.flatEpsilon { anyNonZero = true }
        }
        let newWet: Float = anyNonZero ? 1 : 0
        if newWet != targetWetMix {
            targetWetMix = newWet
            changed = true
        }
        if changed {
            recomputeAutoHeadroom()
            coeffUpdatePending = true
            controlsSettled = false
        }
    }

    /// Immediately jumps smoothed parameters to their current targets (useful after reset or in unit tests).
    public func snapParameters() {
        currentPreampDb = targetPreampDb
        currentAutoHeadroomDb = targetAutoHeadroomDb
        currentWetMix = targetWetMix
        for i in 0..<Self.bandCount {
            currentGainsDb[i] = targetGainsDb[i]
        }
        let inputDb = currentPreampDb + currentAutoHeadroomDb
        currentInputGainDb = inputDb
        currentInputGainLinear = powf(10, inputDb / 20)
        rebuildCoefficients()
        framesSinceCoeffUpdate = 0
        coeffUpdatePending = false
    }

    /// Processes `count` frames in place. `right` may be `nil` for mono audio.
    /// Guaranteed zero heap allocations and zero locks.
    public func process(left: UnsafeMutablePointer<Float>, right: UnsafeMutablePointer<Float>?, count: Int) {
        guard count > 0 else { return }
        if isBypassed { return }

        var processed = 0
        while processed < count {
            if controlFramesRemaining == 0 {
                if coeffUpdatePending || !controlsSettled {
                    stepTowardsTargets()
                }
                if coeffUpdatePending || framesSinceCoeffUpdate >= Self.coefficientUpdateStrideFrames {
                    if coeffUpdatePending || !controlsSettled {
                        rebuildCoefficients()
                    }
                    framesSinceCoeffUpdate = 0
                    coeffUpdatePending = false
                }
                controlFramesRemaining = Self.updateStrideFrames
            }

            let block = min(controlFramesRemaining, count - processed)
            if let right {
                processStereoBlock(left: left.advanced(by: processed), right: right.advanced(by: processed), count: block)
            } else {
                processMonoBlock(left: left.advanced(by: processed), count: block)
            }
            processed += block
            framesSinceCoeffUpdate += block
            controlFramesRemaining -= block
        }
    }

    @inline(__always)
    private func processStereoBlock(left: UnsafeMutablePointer<Float>, right: UnsafeMutablePointer<Float>, count: Int) {
        let wetMix = currentWetMix
        let inputGain = currentInputGainLinear
        let bandCount = activeBandCount
        let bypassLimiter = (currentWetMix == 0 && targetWetMix == 0)

        for i in 0..<count {
            let dryL = left[i].isFinite ? left[i] : 0
            let dryR = right[i].isFinite ? right[i] : 0
            var wetL = dryL * inputGain
            var wetR = dryR * inputGain
            var b = 0
            while b < bandCount {
                let idx = activeBandIndices[b]
                wetL = leftFilters[idx].process(wetL)
                wetR = rightFilters[idx].process(wetR)
                b += 1
            }
            let outL = dryL + (wetL - dryL) * wetMix
            let outR = dryR + (wetR - dryR) * wetMix
            let peak = bypassLimiter ? 0 : max(abs(outL), abs(outR))
            let limGain = softKneeLimiterGain(peak: peak)
            left[i] = min(max(outL * limGain, -1), 1)
            right[i] = min(max(outR * limGain, -1), 1)
        }
    }

    @inline(__always)
    private func processMonoBlock(left: UnsafeMutablePointer<Float>, count: Int) {
        let wetMix = currentWetMix
        let inputGain = currentInputGainLinear
        let bandCount = activeBandCount
        let bypassLimiter = (currentWetMix == 0 && targetWetMix == 0)

        for i in 0..<count {
            let dryL = left[i].isFinite ? left[i] : 0
            var wetL = dryL * inputGain
            var b = 0
            while b < bandCount {
                let idx = activeBandIndices[b]
                wetL = leftFilters[idx].process(wetL)
                b += 1
            }
            let outL = dryL + (wetL - dryL) * wetMix
            let peak = bypassLimiter ? 0 : abs(outL)
            let limGain = softKneeLimiterGain(peak: peak)
            left[i] = min(max(outL * limGain, -1), 1)
        }
    }

    /// C¹-continuous soft-knee safety limiter with threshold `0.891` and knee `0.035`.
    /// Linear below `threshold - knee`, smoothly transitions via `tanh` up to asymptotic ceiling `threshold`.
    @inline(__always)
    private func softKneeLimiterGain(peak: Float) -> Float {
        let kneeStart = limiterThreshold - limiterKnee
        if limiterGain >= 0.999999 && peak <= kneeStart {
            limiterGain = 1
            return 1
        }
        let targetGain: Float
        if peak <= kneeStart {
            targetGain = 1
        } else {
            let excess = peak - kneeStart
            let limitedLevel = kneeStart + limiterKnee * tanhf(excess / limiterKnee)
            targetGain = limitedLevel / max(peak, 1e-9)
        }
        let attack: Float = 0.42
        if targetGain < limiterGain {
            limiterGain += (targetGain - limiterGain) * attack
        } else {
            let released = limiterGain + (targetGain - limiterGain) * limiterReleaseAlpha
            limiterGain = (released == limiterGain) ? targetGain : released
        }
        limiterGain = min(max(limiterGain, 0), 1)
        return min(limiterGain, targetGain)
    }

    private func recomputeAlphas() {
        let sr = max(sampleRate, 8_000)
        let smoothSec = max(smoothingTimeMs / 1_000.0, 0.001)
        smoothingAlpha = Float(min(max(1.0 - exp(-Double(Self.updateStrideFrames) / (sr * smoothSec)), 0.005), 1.0))
        limiterReleaseAlpha = Float(min(max(1.0 - exp(-1.0 / (sr * 0.11)), 0.00005), 1.0))
    }

    private func stepTowardsTargets() {
        let alpha = smoothingAlpha
        currentPreampDb = smooth(currentPreampDb, targetPreampDb, alpha)
        currentAutoHeadroomDb = smooth(currentAutoHeadroomDb, targetAutoHeadroomDb, alpha)
        currentWetMix = smooth(currentWetMix, targetWetMix, alpha)

        let inputDb = currentPreampDb + currentAutoHeadroomDb
        if inputDb != currentInputGainDb {
            currentInputGainDb = inputDb
            currentInputGainLinear = powf(10, inputDb / 20)
        }

        for i in 0..<Self.bandCount {
            currentGainsDb[i] = smooth(currentGainsDb[i], targetGainsDb[i], alpha)
        }
    }

    private func rebuildCoefficients() {
        let sr = Float(sampleRate)
        let nyquistLimit = sr * 0.5 * 0.9
        var active = 0
        var allSettled = (currentPreampDb == targetPreampDb)
            && (currentAutoHeadroomDb == targetAutoHeadroomDb)
            && (currentWetMix == targetWetMix)

        for i in 0..<Self.bandCount {
            let g = currentGainsDb[i]
            if g != targetGainsDb[i] { allSettled = false }
            let freq = bandFreqs[i]
            let isActive = freq < nyquistLimit && abs(g) > 0.01
            if isActive {
                activeBandIndices[active] = i
                active += 1
            }
            let effectiveGain: Float = isActive ? g : 0
            if appliedGainsDb[i] == effectiveGain { continue }
            if isActive {
                let c = Self.peakingCoefficients(sampleRateHz: sr, centerFrequencyHz: freq, q: bandQs[i], gainDb: effectiveGain)
                leftFilters[i].b0 = c.b0; leftFilters[i].b1 = c.b1; leftFilters[i].b2 = c.b2
                leftFilters[i].a1 = c.a1; leftFilters[i].a2 = c.a2
                rightFilters[i].b0 = c.b0; rightFilters[i].b1 = c.b1; rightFilters[i].b2 = c.b2
                rightFilters[i].a1 = c.a1; rightFilters[i].a2 = c.a2
            } else {
                leftFilters[i].reset()
                leftFilters[i].setIdentity()
                rightFilters[i].reset()
                rightFilters[i].setIdentity()
            }
            appliedGainsDb[i] = effectiveGain
        }
        activeBandCount = active
        controlsSettled = allSettled
    }

    private func recomputeAutoHeadroom() {
        let sr = Float(sampleRate)
        let nyquistLimit = sr * 0.5 * 0.9
        var anyBoost = false
        for i in 0..<Self.bandCount {
            let g = targetGainsDb[i]
            if g > 0.01 && bandFreqs[i] < nyquistLimit { anyBoost = true }
            if abs(g) > 0.01 && bandFreqs[i] < nyquistLimit {
                probeCoeffs[i] = Self.peakingCoefficients(sampleRateHz: sr, centerFrequencyHz: bandFreqs[i], q: bandQs[i], gainDb: g)
            } else {
                probeCoeffs[i] = Biquad()
            }
        }
        guard anyBoost else {
            targetAutoHeadroomDb = 0
            return
        }
        let maxFreq = max(sr * 0.5 * 0.88, 4_000)
        var peakDb: Float = 0
        let count = Self.responseSampleCount
        let ratio = Double(maxFreq / 20)
        for s in 0..<count {
            let t = Double(s) / Double(count - 1)
            let freq = Float(20.0 * pow(ratio, t))
            var totalDb: Float = 0
            for i in 0..<Self.bandCount {
                totalDb += probeCoeffs[i].magnitudeResponseDb(frequencyHz: freq, sampleRateHz: sr)
            }
            if totalDb > peakDb { peakDb = totalDb }
        }
        guard peakDb > 0 else {
            targetAutoHeadroomDb = 0
            return
        }
        let cut = min(max(peakDb * Self.headroomBlend + Self.headroomSafetyMarginDb, 0), Self.maxAutoHeadroomCutDb)
        targetAutoHeadroomDb = -cut
    }

    @inline(__always)
    private func smooth(_ current: Float, _ target: Float, _ alpha: Float) -> Float {
        if abs(current - target) <= 0.0001 { return target }
        return current + (target - current) * alpha
    }

    private static func deriveBandQ(index: Int, frequencies: [Float]) -> Float {
        let center = Double(frequencies[index])
        let lower: Double
        if index == 0 {
            let nextRatio = Double(frequencies[1] / frequencies[0])
            lower = center / sqrt(nextRatio)
        } else {
            lower = sqrt(Double(frequencies[index - 1] * frequencies[index]))
        }
        let upper: Double
        if index == frequencies.count - 1 {
            let prevRatio = Double(frequencies[index] / frequencies[index - 1])
            upper = center * sqrt(prevRatio)
        } else {
            upper = sqrt(Double(frequencies[index] * frequencies[index + 1]))
        }
        let bandwidth = max(upper - lower, center * 0.16)
        return Float(min(max(center / bandwidth, 0.9), 4.2))
    }

    private static func peakingCoefficients(
        sampleRateHz: Float,
        centerFrequencyHz: Float,
        q: Float,
        gainDb: Float
    ) -> Biquad {
        guard abs(gainDb) > 0.0001 else { return Biquad() }
        let sr = max(sampleRateHz, 8_000)
        let nyquist = sr * 0.5
        let freq = min(max(centerFrequencyHz, 10), nyquist * 0.92)
        let safeQ = min(max(q, 0.2), 12)
        let a = pow(10.0, Double(gainDb) / 40.0)
        let w0 = 2.0 * Double.pi * Double(freq) / Double(sr)
        let alpha = max(sin(w0) / (2.0 * Double(safeQ)), 1e-6)
        let cosW0 = cos(w0)
        let b0 = 1.0 + alpha * a
        let b1 = -2.0 * cosW0
        let b2 = 1.0 - alpha * a
        let a0 = 1.0 + alpha / a
        let a1 = -2.0 * cosW0
        let a2 = 1.0 - alpha / a
        return Biquad(
            b0: Float(b0 / a0),
            b1: Float(b1 / a0),
            b2: Float(b2 / a0),
            a1: Float(a1 / a0),
            a2: Float(a2 / a0)
        )
    }
}
