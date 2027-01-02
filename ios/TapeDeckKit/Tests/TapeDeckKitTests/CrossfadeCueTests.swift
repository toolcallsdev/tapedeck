import Foundation
import XCTest
@testable import TapeDeckKit

final class CrossfadeCueTests: XCTestCase {
    func testSanitizeLevelDbClampsAndSnapsTo5DbSteps() {
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(-80), -80)
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(-78), -80)
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(-77), -75)
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(-120), -100)
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(-20), -60)
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(.nan), -80)
        XCTAssertEqual(CrossfadeSilencePolicy.sanitizeLevelDb(.infinity), -80)
    }

    func testAmplitudeThresholdMatchesDbMath() {
        XCTAssertEqual(CrossfadeSilencePolicy.amplitudeThreshold(forDb: -80), 0.0001, accuracy: 1e-7)
        XCTAssertEqual(CrossfadeSilencePolicy.amplitudeThreshold(forDb: -60), 0.001, accuracy: 1e-6)
        XCTAssertEqual(CrossfadeSilencePolicy.amplitudeThreshold(forDb: -100), 0.00001, accuracy: 1e-8)
    }

    func testDetectTrailingAndLeadingSilence() {
        let peaks: [Float] = [0.0, 0.00005, 0.3, 0.5, 0.00002, 0.0, 0.0]
        let threshold: Float = 0.0001
        XCTAssertEqual(
            CrossfadeSilencePolicy.detectLeadingSilence(windowPeaks: peaks, windowSec: 0.02, threshold: threshold),
            0.04,
            accuracy: 1e-6
        )
        XCTAssertEqual(
            CrossfadeSilencePolicy.detectTrailingSilence(windowPeaks: peaks, windowSec: 0.02, threshold: threshold),
            0.06,
            accuracy: 1e-6
        )
        // Convenience mirrors on CrossfadeCue match identically.
        XCTAssertEqual(
            CrossfadeCue.detectLeadingSilence(windowPeaks: peaks, windowSec: 0.02, threshold: threshold),
            0.04,
            accuracy: 1e-6
        )
        XCTAssertEqual(
            CrossfadeCue.detectTrailingSilence(windowPeaks: peaks, windowSec: 0.02, threshold: threshold),
            0.06,
            accuracy: 1e-6
        )
    }

    func testSilenceDetectionEdgeCases() {
        XCTAssertEqual(CrossfadeSilencePolicy.detectTrailingSilence(windowPeaks: [], windowSec: 0.02, threshold: 0.0001), 0)
        XCTAssertEqual(CrossfadeSilencePolicy.detectLeadingSilence(windowPeaks: [0.5, 0.0], windowSec: 0.02, threshold: 0.0001), 0)
        XCTAssertEqual(CrossfadeSilencePolicy.detectTrailingSilence(windowPeaks: [.nan, -1], windowSec: 0.02, threshold: 0.0001), 0)
        XCTAssertEqual(CrossfadeSilencePolicy.detectLeadingSilence(windowPeaks: [0, 0, 0], windowSec: 0.5, threshold: 0.0001), 1.5, accuracy: 1e-6)
        XCTAssertEqual(CrossfadeSilencePolicy.detectTrailingSilence(windowPeaks: [0, 0], windowSec: -0.1, threshold: 0.0001), 0)
    }

    func testTransitionPlanBoundsMixPointsAndFadeDuration() {
        let cue = CrossfadeCue(
            outgoingMixOut: 196.0,
            incomingMixIn: 1.5,
            outgoingTrailingSilence: 4.0,
            incomingLeadingSilence: 1.5
        )
        let plan = CrossfadeTransitionPlan.make(
            cue: cue,
            outgoingDuration: 200.0,
            incomingDuration: 180.0,
            fadeDuration: 6.0
        )
        XCTAssertEqual(plan.outgoingMixOut, 196.0)
        XCTAssertEqual(plan.fadeStart, 190.0)
        XCTAssertEqual(plan.fadeDuration, 6.0)
        XCTAssertEqual(plan.incomingMixIn, 1.5)

        // Short incoming track shrinks fade duration; mixIn >= incomingDuration resets to 0.
        let shortCue = CrossfadeCue(outgoingMixOut: 100, incomingMixIn: 12)
        let shortPlan = CrossfadeTransitionPlan.make(
            cue: shortCue,
            outgoingDuration: 100,
            incomingDuration: 10,
            fadeDuration: 12
        )
        XCTAssertEqual(shortPlan.incomingMixIn, 0)
        XCTAssertEqual(shortPlan.fadeDuration, 10)
        XCTAssertEqual(shortPlan.fadeStart, 90)
    }
}
