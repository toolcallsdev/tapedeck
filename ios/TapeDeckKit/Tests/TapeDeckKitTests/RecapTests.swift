import XCTest
@testable import TapeDeckKit

/// The Mac's `recap_line` tests (player/ui/src/view/profile.rs), the period the server is asked for, and the answer's shape.
final class RecapTests: XCTestCase {
    func testLineSaysWhatTheMinutesMean() {
        let r = Recap(plays: 60, songs: 41, artists: 12, minutes: 192)
        XCTAssertEqual(r.line(streak: 5), "That's 3 hr 12 min of music \u{b7} 41 songs \u{b7} 12 artists \u{b7} 5 days in a row")
        let one = Recap(plays: 1, songs: 1, artists: 1, minutes: 45)
        XCTAssertEqual(one.line(streak: 1), "That's 45 min of music \u{b7} 1 song \u{b7} 1 artist")
        XCTAssertEqual(Recap(minutes: 120).line(), "That's 2 hr of music")
    }

    func testPeriodQueriesFollowTheListenersCalendar() {
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(identifier: "America/Chicago")!
        // 2027-01-01 03:00 UTC is still Dec 31 2026 in Chicago.
        let now = Date(timeIntervalSince1970: 1_798_772_400)
        XCTAssertEqual(RecapPeriod.week.query(now: now, calendar: cal), "week")
        XCTAssertEqual(RecapPeriod.month.query(now: now, calendar: cal), "2026-12")
        XCTAssertEqual(RecapPeriod.year.query(now: now, calendar: cal), "2026")
    }

    /// The server's months are Gregorian. An iPhone in Thailand counts in the Buddhist calendar from the start, one in
    /// Saudi Arabia in the Umm al-Qura calendar.
    func testPeriodQueriesAreGregorianWhateverCalendarThePhoneUses() {
        let now = Date(timeIntervalSince1970: 1_798_772_400)
        for id in [Calendar.Identifier.buddhist, .islamicUmmAlQura, .japanese, .persian] {
            var cal = Calendar(identifier: id)
            cal.timeZone = TimeZone(identifier: "America/Chicago")!
            XCTAssertEqual(RecapPeriod.month.query(now: now, calendar: cal), "2026-12", "\(id)")
            XCTAssertEqual(RecapPeriod.year.query(now: now, calendar: cal), "2026", "\(id)")
        }
    }

    func testDecodesTheServersAnswer() throws {
        let json = """
        {"period": "2026-12", "label": "December 2026", "plays": 3, "songs": 2, "artists": 2, "minutes": 9, "untimed": 0,
         "top_songs": [{"video_id": "abc", "title": "Lithe", "artist": "Dave, Don Toliver", "cover": null, "plays": 2},
                       {"video_id": null, "title": "Only on Spotify", "artist": "Someone", "cover": null, "plays": 1}],
         "top_artists": [{"name": "Dave", "plays": 2, "artist_id": "UC1", "cover": null}], "years": [2026]}
        """
        let r = try Client.decoder.decode(Recap.self, from: Data(json.utf8))
        XCTAssertEqual(r.label, "December 2026")
        XCTAssertEqual(r.minutes, 9)
        XCTAssertEqual(r.topArtists.first?.artistId, "UC1")
        let rows = r.topPlayed
        XCTAssertEqual(rows.map(\.track.artists), [["Dave", "Don Toliver"], ["Someone"]])
        XCTAssertEqual(rows.map(\.plays), [2, 1])
        XCTAssertEqual(rows.map(\.track.videoId), ["abc", nil], "a Spotify-only song has nothing to play")
    }
}
