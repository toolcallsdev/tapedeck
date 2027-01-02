import XCTest
@testable import TapeDeckKit

final class ArtworkTintTests: XCTestCase {
    private let covers: [(name: String, pixel: Tint.Pixel)] = [
        ("white", .init(255, 255, 255)), ("neon yellow", .init(250, 255, 0)), ("black", .init(0, 0, 0)),
        ("neon green", .init(57, 255, 20)), ("cyan", .init(0, 255, 255)), ("hot pink", .init(255, 20, 147)),
        ("pale mint", .init(95, 212, 168)), ("grey", .init(128, 128, 128)), ("blue", .init(0, 0, 255)),
    ]

    private func rounded(_ c: Tint.RGB) -> Tint.RGB {
        func r(_ v: Float) -> Float { (v * 255).rounded() / 255 }
        return Tint.RGB(r: r(c.r), g: r(c.g), b: r(c.b))
    }

    private func check(_ wash: Tint.RGB, _ inks: [ArtworkTint.Ink], _ name: String, line: UInt = #line) {
        for ink in inks {
            let got = ArtworkTint.contrast(of: ink, on: rounded(wash))
            XCTAssertGreaterThanOrEqual(got, ink.target, "\(name): \(ink) got \(got)", line: line)
        }
    }

    func testEveryInkKeepsItsContrastOnDetailWashes() throws {
        for cover in covers {
            let wash = try XCTUnwrap(ArtworkTint.detailWash(Array(repeating: cover.pixel, count: 64)))
            check(wash, ArtworkTint.detailInks, cover.name)
        }
    }

    func testEveryInkKeepsItsContrastOnNowPlayingMeshes() throws {
        for cover in covers {
            let mesh = try XCTUnwrap(ArtworkTint.nowPlayingMesh(Array(repeating: cover.pixel, count: 144), side: 12))
            XCTAssertEqual(mesh.count, 9)
            for color in mesh { check(color, ArtworkTint.nowPlayingInks, cover.name) }
        }
    }

    /// The guard is what makes the bright covers pass: the same colours only clamped, without it, do not.
    func testTheGuardIsNeededForBrightCovers() {
        let yellow = ArtworkTint.wash(.init(r: 0.98, g: 1, b: 0), tone: ArtworkTint.detailTone, inks: [])
        XCTAssertLessThan(ArtworkTint.contrast(ArtworkTint.grey, yellow), 4.5)
    }

    func testHueSurvivesAndBlackIsNotPureBlack() throws {
        let yellow = try XCTUnwrap(ArtworkTint.detailWash(Array(repeating: .init(250, 255, 0), count: 64)))
        let was = ArtworkTint.oklch(.init(r: 250 / 255, g: 1, b: 0)), now = ArtworkTint.oklch(yellow)
        XCTAssertEqual(now.h, was.h, accuracy: 4)
        XCTAssertGreaterThan(now.c, 0.04, "still a yellow, not a grey")
        let black = try XCTUnwrap(ArtworkTint.detailWash(Array(repeating: .init(0, 0, 0), count: 64)))
        XCTAssertEqual(ArtworkTint.oklch(black).l, ArtworkTint.detailTone.lowerBound, accuracy: 0.01)
        let white = try XCTUnwrap(ArtworkTint.detailWash(Array(repeating: .init(255, 255, 255), count: 64)))
        XCTAssertLessThan(ArtworkTint.oklch(white).c, 0.02)
    }

    func testVividFindsTheColourOnAMostlyWhiteCover() throws {
        let pixels = Array(repeating: Tint.Pixel(255, 255, 255), count: 200) + Array(repeating: Tint.Pixel(200, 30, 40), count: 56)
        let red = ArtworkTint.oklch(try XCTUnwrap(ArtworkTint.vivid(pixels)))
        XCTAssertEqual(red.h, ArtworkTint.oklch(.init(r: 200 / 255, g: 30 / 255, b: 40 / 255)).h, accuracy: 3)
        XCTAssertNil(ArtworkTint.vivid(Array(repeating: .init(90, 90, 90), count: 64)))
        XCTAssertNil(ArtworkTint.vivid([]))
    }

    func testMeshKeepsColoursWhereTheySitAndRefusesAWrongSize() throws {
        // The left third red, the rest blue.
        let pixels = (0..<144).map { $0 % 12 < 4 ? Tint.Pixel(220, 20, 20) : Tint.Pixel(20, 40, 220) }
        let mesh = try XCTUnwrap(ArtworkTint.nowPlayingMesh(pixels, side: 12))
        for row in 0..<3 {
            XCTAssertGreaterThan(mesh[row * 3].r, mesh[row * 3].b)
            XCTAssertGreaterThan(mesh[row * 3 + 2].b, mesh[row * 3 + 2].r)
        }
        XCTAssertNil(ArtworkTint.nowPlayingMesh(pixels, side: 9))
        XCTAssertNil(ArtworkTint.nowPlayingMesh([], side: 0))
    }

    func testOklchRoundTripAndKnownContrast() {
        for c in covers {
            let rgb = Tint.RGB(r: Float(c.pixel.r) / 255, g: Float(c.pixel.g) / 255, b: Float(c.pixel.b) / 255)
            let back = ArtworkTint.rgb(ArtworkTint.oklch(rgb))
            XCTAssertEqual(back.r, rgb.r, accuracy: 0.004, c.name)
            XCTAssertEqual(back.g, rgb.g, accuracy: 0.004, c.name)
            XCTAssertEqual(back.b, rgb.b, accuracy: 0.004, c.name)
        }
        XCTAssertEqual(ArtworkTint.contrast(.init(r: 1, g: 1, b: 1), .init(r: 0, g: 0, b: 0)), 21, accuracy: 0.01)
    }
}
