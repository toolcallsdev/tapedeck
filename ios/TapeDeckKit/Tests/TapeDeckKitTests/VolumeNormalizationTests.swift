import Foundation
import XCTest
@testable import TapeDeckKit

final class VolumeNormalizationTests: XCTestCase {
    func testParseReplayGainStrings() {
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("-7.42 dB") ?? 0, -7.42, accuracy: 0.001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("+2.5 dB") ?? 0, 2.5, accuracy: 0.001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("−3,25 dB") ?? 0, -3.25, accuracy: 0.001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("ReplayGain: 1.2e1") ?? 0, 12.0, accuracy: 0.001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain(".5 dB") ?? 0, 0.5, accuracy: 0.001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("-60"), -60)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("24"), 24)
    }

    func testParseReplayGainRejectsOutOfRangeMalformedAndHugeStrings() {
        XCTAssertNil(VolumeNormalizationPolicy.parseGain(nil))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain(""))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("dB"))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("-60.1 dB"))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("24.1 dB"))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("1e"))
        let huge = String(repeating: " ", count: 4097) + "-3.0"
        XCTAssertNil(VolumeNormalizationPolicy.parseGain(huge))
    }

    func testParseR128FixedPointGain() {
        // -512 / 256 = -2.0 dB
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain(" -512 ", r128: true) ?? 0, -2.0, accuracy: 0.0001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("+256", r128: true) ?? 0, 1.0, accuracy: 0.0001)
        XCTAssertEqual(VolumeNormalizationPolicy.parseGain("0", r128: true), 0)
        // Partial / non-integer values must be rejected for R128.
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("-512.5", r128: true))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("-512 dB", r128: true))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain("99999", r128: true))
        XCTAssertNil(VolumeNormalizationPolicy.parseGain(String(repeating: "1", count: 4097), r128: true))
    }

    func testParsePeakBounds() {
        XCTAssertEqual(VolumeNormalizationPolicy.parsePeak("0.988553") ?? 0, 0.988553, accuracy: 0.00001)
        XCTAssertEqual(VolumeNormalizationPolicy.parsePeak("8.0"), 8.0)
        XCTAssertNil(VolumeNormalizationPolicy.parsePeak("0"))
        XCTAssertNil(VolumeNormalizationPolicy.parsePeak("-0.5"))
        XCTAssertNil(VolumeNormalizationPolicy.parsePeak("8.01"))
        XCTAssertNil(VolumeNormalizationPolicy.parsePeak(nil))
    }

    func testMultiplierClampingAndPeakCap() {
        XCTAssertEqual(VolumeNormalizationPolicy.multiplier(for: nil), 1)
        XCTAssertEqual(VolumeNormalizationPolicy.multiplier(for: LoudnessMeta()), 1)

        // -6 dB -> ~0.5012
        let minus6 = VolumeNormalizationPolicy.multiplier(for: LoudnessMeta(trackGainDb: -6))
        XCTAssertEqual(minus6, powf(10, -6 / 20), accuracy: 0.0001)

        // Extreme negative gain clamps at 0.25
        XCTAssertEqual(VolumeNormalizationPolicy.multiplier(for: LoudnessMeta(trackGainDb: -30)), 0.25, accuracy: 0.0001)

        // Extreme positive gain clamps at 1.5
        XCTAssertEqual(VolumeNormalizationPolicy.multiplier(for: LoudnessMeta(trackGainDb: 12)), 1.5, accuracy: 0.0001)

        // Peak cap prevents clipping: +3 dB (~1.4125) with peak 0.95 -> capped at 1 / 0.95 (~1.0526)
        let peakCapped = VolumeNormalizationPolicy.multiplier(for: LoudnessMeta(trackGainDb: 3, trackPeak: 0.95))
        XCTAssertEqual(peakCapped, 1.0 / 0.95, accuracy: 0.0001)

        // Album fallback when trackGainDb is missing
        let albumFallback = VolumeNormalizationPolicy.multiplier(for: LoudnessMeta(albumGainDb: -6, albumPeak: 2.0))
        XCTAssertEqual(albumFallback, 0.5, accuracy: 0.001)
    }

    func testEffectiveGainRespectsEnabledFlagAndPlayerMax() {
        let quiet = LoudnessMeta(trackGainDb: -6)
        XCTAssertEqual(VolumeNormalizationPolicy.effectiveGain(base: 1, meta: quiet, enabled: false), 1)
        XCTAssertEqual(VolumeNormalizationPolicy.effectiveGain(base: 1, meta: quiet, enabled: true), powf(10, -6 / 20), accuracy: 0.0001)

        // Positive boost at base=0.5 scales up without clipping; at base=1 caps at 1.0.
        let boost = LoudnessMeta(trackGainDb: 6)
        XCTAssertEqual(VolumeNormalizationPolicy.effectiveGain(base: 0.5, meta: boost, enabled: true), 0.75, accuracy: 0.0001)
        XCTAssertEqual(VolumeNormalizationPolicy.effectiveGain(base: 1.0, meta: boost, enabled: true), 1.0, accuracy: 0.0001)

        // Non-finite base defaults safely to 1.0.
        XCTAssertEqual(VolumeNormalizationPolicy.effectiveGain(base: .nan, meta: quiet, enabled: true), powf(10, -6 / 20), accuracy: 0.0001)
    }

    func testFromHeadersAndCodableRoundTrip() throws {
        let meta = try XCTUnwrap(VolumeNormalizationPolicy.fromHeaders([
            "X-Tapedeck-Gain-Db": "-4.5 dB",
            "x-tapedeck-peak": "0.92",
        ]))
        XCTAssertTrue(meta.hasUsableGain)
        XCTAssertEqual(meta.trackGainDb ?? 0, -4.5, accuracy: 0.001)
        XCTAssertEqual(meta.trackPeak ?? 0, 0.92, accuracy: 0.001)

        let data = try JSONEncoder().encode(meta)
        let decoded = try JSONDecoder().decode(LoudnessMeta.self, from: data)
        XCTAssertEqual(decoded, meta)
    }
}
