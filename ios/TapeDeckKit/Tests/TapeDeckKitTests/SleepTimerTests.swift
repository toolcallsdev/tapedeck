import Foundation
import XCTest
@testable import TapeDeckKit

/// The tests of the Mac app's `player/ui/src/sleep.rs`, case for case.
final class SleepTimerTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_000_000)

    func testTimedSleepFadesTheLastTenSecondsThenStops() {
        let t = SleepTimer.start(.minutes(1), now: t0)
        XCTAssertEqual(t.step(now: t0), .gain(1))
        XCTAssertEqual(t.step(now: t0 + 49), .gain(1))
        guard case .gain(let g) = t.step(now: t0 + 55) else { return XCTFail("stopped early") }
        XCTAssertEqual(g, 0.5, accuracy: 0.01)
        XCTAssertEqual(t.step(now: t0 + 60), .stop)
        XCTAssertEqual(t.label(now: t0 + 1), "Stopping in 1 min")
        XCTAssertEqual(SleepTimer.start(.minutes(30), now: t0).label(now: t0), "Stopping in 30 min")
        XCTAssertEqual(SleepTimer.start(.minutes(30), now: t0).label(now: t0 + 61), "Stopping in 29 min")
    }

    func testEndOfSongNeverFadesOnItsOwn() {
        let t = SleepTimer.start(.endOfSong, now: t0)
        XCTAssertEqual(t.step(now: t0 + 36_000), .gain(1))
        XCTAssertEqual(t.label(now: t0), "Stopping when this song ends")
        XCTAssertEqual(t.label(now: t0, unit: "chapter"), "Stopping when this chapter ends")
    }
}
