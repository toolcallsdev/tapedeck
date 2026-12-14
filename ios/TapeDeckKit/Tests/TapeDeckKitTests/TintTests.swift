import XCTest
@testable import TapeDeckKit

/// The tests of the Mac app's `player/ui/src/tint.rs`, case for case.
final class TintTests: XCTestCase {
    private func pixels(_ r: UInt8, _ g: UInt8, _ b: UInt8, _ count: Int) -> [Tint.Pixel] {
        Array(repeating: Tint.Pixel(r, g, b), count: count)
    }

    private func pixel(_ c: Tint.RGB) -> Tint.Pixel {
        Tint.Pixel(UInt8((c.r * 255).rounded()), UInt8((c.g * 255).rounded()), UInt8((c.b * 255).rounded()))
    }

    private func hue(_ c: Tint.RGB) -> Float { Tint.hsl(pixel(c)).h }

    func testGreyscaleCoverUsesTheFallback() {
        XCTAssertNil(Tint.extract(pixels(128, 128, 128, 200)))
        XCTAssertNil(Tint.extract([]))
    }

    func testTealCoverGivesADarkTealWithinTheContrastGuard() throws {
        // Mostly teal with a little orange sunset.
        let t = try XCTUnwrap(Tint.extract(pixels(40, 110, 125, 220) + pixels(220, 130, 40, 36)))
        XCTAssertEqual(hue(t.a), 190, accuracy: 8)
        XCTAssertLessThanOrEqual(Tint.luminance(t.a), Tint.maxLuminanceA + 1e-4)
        // B is the orange bin: at least 60 degrees from A.
        XCTAssertEqual(hue(t.b), 30, accuracy: 10)
        XCTAssertLessThan(Tint.luminance(t.b), Tint.luminance(t.a))
    }

    func testBrightYellowIsDarkenedUntilTheGuardHolds() throws {
        let t = try XCTUnwrap(Tint.extract(pixels(230, 220, 30, 256)))
        // hsl(57, 45 %, 20 %) is about 0.06 luminance before the guard.
        XCTAssertLessThanOrEqual(Tint.luminance(t.a), Tint.maxLuminanceA + 1e-4)
        XCTAssertGreaterThan(Tint.luminance(t.a), 0.03, "the guard lowers L one step at a time, not to black")
        XCTAssertEqual(hue(t.a).rounded(), hue(t.b).rounded())   // no bin 60 degrees away: B = A
    }

    func testNearBlackPixelsAreIgnoredUnlessTheyDominate() throws {
        let red = try XCTUnwrap(Tint.extract(pixels(2, 2, 2, 100) + pixels(200, 40, 40, 156)))
        XCTAssertFalse((15...345).contains(hue(red.a)), "red, got \(hue(red.a))")
        // 86 % black: everything is kept; 36 red pixels lift mean saturation to about 9 %, so red wins.
        let dark = try XCTUnwrap(Tint.extract(pixels(3, 3, 3, 220) + pixels(200, 40, 40, 36)))
        XCTAssertFalse((15...345).contains(hue(dark.a)))
        // 94 % black: mean saturation about 4 %, which counts as greyscale (fallback).
        XCTAssertNil(Tint.extract(pixels(3, 3, 3, 240) + pixels(200, 40, 40, 16)))
    }

    func testHslRoundTrip() {
        for p in [Tint.Pixel(34, 66, 74), Tint.Pixel(200, 40, 40), Tint.Pixel(10, 200, 90)] {
            XCTAssertEqual(pixel(Tint.rgb(Tint.hsl(p))), p)
        }
    }
}
