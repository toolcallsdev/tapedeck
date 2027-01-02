import Foundation
import XCTest
@testable import TapeDeckKit

final class EqualizerDSPTests: XCTestCase {
    func testBuiltInPresetsMatchElovaireSpec() {
        XCTAssertEqual(EqualizerPreset.frequenciesHz, [
            30, 60, 120, 250, 350, 500, 750, 1_000, 1_500,
            2_000, 3_000, 4_000, 5_000, 6_000, 8_000, 10_000, 12_000, 16_000,
        ])
        XCTAssertEqual(EqualizerPreset.builtIn.map(\.name), [
            "Flat", "Warm", "Bass Boost", "Vocal", "Electronic", "Jazz", "Acoustic", "Late Night",
        ])
        for preset in EqualizerPreset.builtIn {
            XCTAssertEqual(preset.bandGainsDb.count, 18, preset.name)
            XCTAssertTrue(preset.bandGainsDb.allSatisfy { (-8...8).contains($0) }, preset.name)
        }
        XCTAssertEqual(EqualizerPreset.named("bass boost")?.id, "bass-boost")
        XCTAssertEqual(EqualizerPreset.named("late-night")?.name, "Late Night")
    }

    func testFlatProcessorLeavesSignalUntouched() {
        let eq = EqualizerProcessor(sampleRate: 48_000)
        XCTAssertTrue(eq.isFlat)
        XCTAssertTrue(eq.isBypassed)

        let original: [Float] = (0..<512).map { sinf(Float($0) * 0.1) * 0.5 }
        var left = original
        var right = original
        left.withUnsafeMutableBufferPointer { l in
            right.withUnsafeMutableBufferPointer { r in
                eq.process(left: l.baseAddress!, right: r.baseAddress!, count: l.count)
            }
        }
        XCTAssertEqual(left, original)
        XCTAssertEqual(right, original)
    }

    func testBandBoostAmplifiesTargetFrequencyMoreThanUnboostedFrequency() {
        let sr = 48_000.0
        let eq = EqualizerProcessor(sampleRate: sr)
        var bands = Array(repeating: Float(0), count: 18)
        // Band 7 = 1000 Hz -> +6 dB
        bands[7] = 6.0
        eq.setBands(bands, preampDb: 0)
        eq.snapParameters()
        XCTAssertLessThan(eq.computedHeadroomDb, 0, "positive boost must engage auto-headroom")

        func steadyStateRms(freqHz: Double) -> Float {
            eq.reset()
            let count = 4_096
            var l = (0..<count).map { Float(0.25 * sin(2.0 * Double.pi * freqHz * Double($0) / sr)) }
            var r = l
            l.withUnsafeMutableBufferPointer { lb in
                r.withUnsafeMutableBufferPointer { rb in
                    eq.process(left: lb.baseAddress!, right: rb.baseAddress!, count: count)
                }
            }
            let tail = l.suffix(1_024)
            let sumSq = tail.reduce(Float(0)) { $0 + $1 * $1 }
            return sqrtf(sumSq / Float(tail.count))
        }

        let rms1k = steadyStateRms(freqHz: 1_000)
        let rms120 = steadyStateRms(freqHz: 120)
        // 1 kHz boosted +6 dB relative to 120 Hz (~2x linear amplitude, ~6 dB ratio)
        let ratioDb = 20 * log10f(rms1k / max(rms120, 1e-6))
        XCTAssertGreaterThan(ratioDb, 4.5, "1 kHz should be clearly boosted over 120 Hz (got \(ratioDb) dB)")
        XCTAssertLessThan(ratioDb, 7.5)
    }

    func testSoftKneeLimiterPreventsClippingUnderHeavyBoost() {
        let sr = 48_000.0
        let eq = EqualizerProcessor(sampleRate: sr)
        eq.setBands(Array(repeating: 8.0, count: 18), preampDb: 6.0)
        eq.snapParameters()

        let count = 2_048
        var left = (0..<count).map { Float(0.95 * sin(2.0 * Double.pi * 440.0 * Double($0) / sr)) }
        var right = (0..<count).map { Float(0.95 * cos(2.0 * Double.pi * 440.0 * Double($0) / sr)) }

        left.withUnsafeMutableBufferPointer { l in
            right.withUnsafeMutableBufferPointer { r in
                eq.process(left: l.baseAddress!, right: r.baseAddress!, count: count)
            }
        }
        let maxPeak = max(left.map(abs).max() ?? 0, right.map(abs).max() ?? 0)
        XCTAssertTrue(left.allSatisfy(\.isFinite))
        XCTAssertTrue(right.allSatisfy(\.isFinite))
        XCTAssertLessThanOrEqual(maxPeak, EqualizerProcessor.defaultLimiterThreshold + 0.001)
        XCTAssertGreaterThan(maxPeak, 0.5, "limiter should preserve signal rather than muting it")
    }

    func testSmoothInterpolationAvoidsClickDiscontinuityOnSuddenPresetSwitch() {
        let sr = 48_000.0
        let eq = EqualizerProcessor(sampleRate: sr)
        let count = 4_800 // 100 ms > 42 ms smoothing time
        var left = (0..<count).map { Float(0.3 * sin(2.0 * Double.pi * 200.0 * Double($0) / sr)) }
        var right = left

        // Start flat, then suddenly jump to Bass Boost mid-stream.
        left.withUnsafeMutableBufferPointer { l in
            right.withUnsafeMutableBufferPointer { r in
                eq.process(left: l.baseAddress!, right: r.baseAddress!, count: 1_024)
                eq.apply(preset: EqualizerPreset.named("Bass Boost")!)
                eq.process(left: l.baseAddress!.advanced(by: 1_024), right: r.baseAddress!.advanced(by: 1_024), count: count - 1_024)
            }
        }
        // Check sample-to-sample jump at the switch boundary (1024) is smooth (no hard step click).
        let boundaryJump = abs(left[1_024] - left[1_023])
        XCTAssertLessThan(boundaryJump, 0.05, "sudden EQ preset change must interpolate smoothly")
    }

    func testMonoProcessingWorksWhenRightIsNil() {
        let eq = EqualizerProcessor(sampleRate: 44_100)
        eq.apply(preset: EqualizerPreset.named("Vocal")!)
        eq.snapParameters()
        var mono = (0..<512).map { Float(0.4 * sin(2.0 * Double.pi * 2_000.0 * Double($0) / 44_100.0)) }
        mono.withUnsafeMutableBufferPointer { buf in
            eq.process(left: buf.baseAddress!, right: nil, count: buf.count)
        }
        XCTAssertTrue(mono.allSatisfy(\.isFinite))
        XCTAssertGreaterThan(mono.map(abs).max() ?? 0, 0.1)
    }
}
