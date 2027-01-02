import Foundation
import XCTest
@testable import TapeDeckKit

final class SmartLibraryTests: XCTestCase {
    private func album(_ id: String, title: String, artist: String = "Artist") -> Track {
        Track(title: title, artists: [artist], albumId: id, kind: .album, cover: "https://img/\(id)")
    }

    private func song(_ id: String, title: String? = nil, cover: String? = nil, liked: Bool = false) -> Track {
        Track(title: title ?? id.uppercased(), artists: ["Artist"], videoId: id, kind: .song, cover: cover, liked: liked)
    }

    func testAlbumOfDayIsDeterministicPerDayAndOrderIndependent() {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(secondsFromGMT: 0)!
        let albums = (1...20).map { album("alb-\($0)", title: "Album \($0)") }

        let morning = cal.date(from: DateComponents(year: 2027, month: 3, day: 15, hour: 8))!
        let evening = cal.date(from: DateComponents(year: 2027, month: 3, day: 15, hour: 23))!
        let pick1 = AlbumOfDay.pick(from: albums, date: morning, calendar: cal)
        let pick2 = AlbumOfDay.pick(from: albums.reversed(), date: evening, calendar: cal)
        XCTAssertNotNil(pick1)
        XCTAssertEqual(pick1, pick2)

        // Over 14 days we should see multiple distinct picks, not stuck on index 0.
        let picksAcrossTwoWeeks = Set((1...14).compactMap { day -> String? in
            let d = cal.date(from: DateComponents(year: 2027, month: 3, day: day, hour: 12))!
            return AlbumOfDay.pick(from: albums, date: d, calendar: cal)?.albumId
        })
        XCTAssertGreaterThan(picksAcrossTwoWeeks.count, 5)
        XCTAssertNil(AlbumOfDay.pick(from: [], date: morning, calendar: cal))
    }

    func testSmartMixBuildsNonEmptyMixesWithUpToFourDistinctCovers() {
        let library = [
            song("s1", cover: "c1"),
            song("s2", cover: "c1"), // duplicate cover should not duplicate in mosaic
            song("s3", cover: "c2"),
            song("s4", cover: "c3"),
            song("s5", cover: "c4"),
            song("s6", cover: "c5"),
            song("s1", cover: "c1"), // duplicate track deduplicated
        ]
        let history = [
            song("h1", cover: "hc1"),
            song("h2", cover: "hc2"),
            song("h2", cover: "hc2"),
            song("h3", cover: "hc3"),
            song("h2", cover: "hc2"),
            song("h1", cover: "hc1"),
        ]
        let likes = [
            song("l1", cover: "lc1", liked: true),
            song("l2", cover: "lc2", liked: true),
        ]

        let mixes = SmartMix.build(likes: likes, history: history, library: library)
        XCTAssertEqual(mixes.map(\.title), ["Recently added", "Most played", "Favorites"])

        let recent = mixes[0]
        XCTAssertEqual(recent.tracks.map(\.videoId), ["s1", "s2", "s3", "s4", "s5", "s6"])
        XCTAssertEqual(recent.covers, ["c1", "c2", "c3", "c4"])
        XCTAssertEqual(recent.subtitle, "6 songs")

        let mostPlayed = mixes[1]
        XCTAssertEqual(mostPlayed.tracks.map(\.videoId), ["h2", "h1", "h3"])
        XCTAssertEqual(mostPlayed.covers, ["hc2", "hc1", "hc3"])

        let favorites = mixes[2]
        XCTAssertEqual(favorites.tracks.map(\.videoId), ["l1", "l2"])
        XCTAssertEqual(favorites.covers, ["lc1", "lc2"])
    }

    func testSmartMixOmitsEmptyMixesAndIncludesLikedLibraryTracks() {
        let library = [song("a1", cover: "c1", liked: true)]
        let mixes = SmartMix.build(likes: [], history: [], library: library)
        XCTAssertEqual(mixes.map(\.title), ["Recently added", "Favorites"])
        XCTAssertEqual(mixes.last?.tracks.map(\.videoId), ["a1"])
        XCTAssertEqual(mixes.last?.subtitle, "1 song")

        XCTAssertTrue(SmartMix.build(likes: [], history: [], library: []).isEmpty)
    }
}
