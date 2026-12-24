import Foundation
import XCTest
@testable import TapeDeckKit

/// Profile, History and Privacy: the Mac app's recorded answers, and what each call sends.
final class ProfileTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    private func sentBody() throws -> NSDictionary {
        let r = try XCTUnwrap(StubProtocol.seen.last)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? NSDictionary)
    }

    // MARK: recorded answers

    func testHistoryFixture() throws {
        let h = try fixture("history_public.json", as: [HistoryEntry].self)
        XCTAssertEqual(h.count, 1)
        XCTAssertEqual(h[0].id, 7)
        XCTAssertEqual(h[0].ts, 1764660000.5)
        XCTAssertEqual(h[0].videoId, "abcdefghijk")
        XCTAssertEqual(h[0].artist, "Artist")
        XCTAssertNil(h[0].album)
        XCTAssertNil(h[0].cover)
        XCTAssertEqual(h[0].chip.label, "Finished")
        XCTAssertEqual(h[0].chip.tone, .plain)
        XCTAssertEqual(h[0].track.videoId, "abcdefghijk")
        XCTAssertEqual(h[0].track.artists, ["Artist"])
    }

    func testAHistoryEntryPlaysAsTheSongByEachOfItsArtists() throws {
        let json = #"[{"id": 1, "ts": 0.5, "title": "Duet", "artist": "Ann, Bo", "artists": ["Ann", "Bo"], "event": "play"}]"#
        let h = try Client.decoder.decode([HistoryEntry].self, from: Data(json.utf8))
        XCTAssertEqual(h[0].track.artists, ["Ann", "Bo"])
        XCTAssertEqual(h[0].artist, "Ann, Bo")
    }

    func testPrivateRulesFixture() throws {
        let rules = try fixture("private_public.json", as: [PrivateRule].self)
        XCTAssertEqual(rules, [PrivateRule(id: 1, kind: "artist", key: "artist name", ref: "UCxxxx", label: "Artist")])
        XCTAssertEqual(rules[0].title, "Artist")
        XCTAssertEqual(PrivateRule(id: 2, kind: "song", key: "abcdefghijk", label: "").title, "abcdefghijk")
    }

    func testStatusFixtureCarriesThePermissions() throws {
        struct Status: Decodable { let permissions: Permissions; let privateRules: Int }
        let s = try fixture("status_public.json", as: Status.self)
        XCTAssertEqual(Permission.allCases.map(s.permissions.get), [true, true, true, true, true])
        XCTAssertEqual(s.permissions.undo, "own")
        XCTAssertEqual(s.privateRules, 3)
        var p = s.permissions
        p.set(.feed, false)
        XCTAssertEqual(Permission.allCases.map(p.get), [true, false, true, true, true])
        XCTAssertEqual(Permission.allCases.map(\.rawValue), ["library", "feed", "likes", "download", "jobs"])
    }

    func testEventsMapToTheDesignChips() {
        func chip(_ event: String) -> String { HistoryEntry(id: 1, ts: 0, title: "t", event: event).chip.label }
        XCTAssertEqual(["play", "finish", "skip", "like", "unlike", "dislike", "other"].map(chip),
                       ["Played", "Finished", "Skipped", "Liked", "Unliked", "Disliked", "Played"])
        XCTAssertEqual(HistoryEntry(id: 1, ts: 0, title: "t", event: "skip").chip.tone, .warn)
        XCTAssertEqual(HistoryEntry(id: 1, ts: 0, title: "t", event: "like").chip.tone, .ok)
        XCTAssertEqual(HistoryEntry(id: 1, ts: 0, title: "t", event: "dislike").chip.tone, .bad)
    }

    /// The shape `Deck.profile` returns (`src/tapedeck/service.py`).
    func testProfileDecodes() throws {
        let json = #"""
        {"account": "owner", "username": "rowan", "display_name": "Rowan M", "owner": true, "devices": 2,
         "stats": {"minutes_week": 606, "plays_week": 158, "streak_days": 10, "downloads": 4},
         "top_artists": [{"name": "SZA", "artist_id": "UC1", "cover": "https://c/1", "plays": 52}],
         "top_songs": [{"plays": 38, "video_id": "abcdefghijk", "title": "Nights", "artists": ["Frank Ocean"],
                        "album": "Blonde", "album_id": "MPRE1", "artist_id": "UC2", "cover": "https://c/2", "duration": 307}],
         "playlist_count": 1,
         "playlists": [{"id": "p1", "name": "Sunday", "count": 4, "source": "tapedeck", "state": "ready", "covers": ["a", "b"]}],
         "recent": [{"video_id": "lmnopqrstuv", "title": "Sure Thing", "artists": ["Miguel"], "album": null,
                     "album_id": null, "artist_id": null, "cover": null, "duration": null, "ts": 1764660000.5}]}
        """#
        let p = try Client.decoder.decode(Profile.self, from: Data(json.utf8))
        XCTAssertEqual(p.displayName, "Rowan M")
        XCTAssertEqual(p.username, "rowan")
        XCTAssertTrue(p.owner)
        XCTAssertEqual(p.devices, 2)
        XCTAssertEqual(p.stats, ProfileStats(minutesWeek: 606, streakDays: 10, playsWeek: 158, downloads: 4))
        XCTAssertEqual(p.topArtists, [TopArtist(name: "SZA", artistId: "UC1", cover: "https://c/1", plays: 52)])
        XCTAssertEqual(p.topSongs[0].plays, 38)
        XCTAssertEqual(p.topSongs[0].track.title, "Nights")
        XCTAssertEqual(p.topSongs[0].track.artistLine, "Frank Ocean")
        XCTAssertEqual(p.topSongs[0].track.duration, 307)
        XCTAssertEqual(p.topSongs[0].track.kind, .song)
        XCTAssertEqual(p.playlists, [PlaylistCard(id: "p1", name: "Sunday", count: 4, covers: ["a", "b"])])
        XCTAssertEqual(p.recent[0].ts, 1764660000.5)
        XCTAssertEqual(p.recent[0].plays, 0)
        XCTAssertEqual(p.recent[0].track.videoId, "lmnopqrstuv")
    }

    /// The server may send only the first twelve playlists, with the number of all of them beside.
    func testProfileCountsThePlaylistsItWasNotSent() throws {
        let cards = (1...12).map { #"{"id": "td-\#($0)", "name": "List \#($0)"}"# }.joined(separator: ",")
        func count(_ extra: String) throws -> Int {
            let json = #"{"account": "sam", "display_name": "Sam", "stats": {}, \#(extra)"playlists": [\#(cards)]}"#
            return try Client.decoder.decode(Profile.self, from: Data(json.utf8)).playlistCount
        }
        XCTAssertEqual(try count(#""playlist_count": 15, "#), 15)
        XCTAssertEqual(try count(""), 12)
    }

    func testAProfileWithNothingPlayedDecodes() throws {
        let p = try Client.decoder.decode(Profile.self, from: Data(#"{"account":"sam","display_name":"sam","stats":{}}"#.utf8))
        XCTAssertEqual(p.stats, ProfileStats())
        XCTAssertFalse(p.owner)
        XCTAssertTrue(p.topArtists.isEmpty && p.topSongs.isEmpty && p.playlists.isEmpty && p.recent.isEmpty)
    }

    // MARK: dates, as `player/ui/src/when.rs` tests them

    func testCalendarDaysAndLabels() {
        XCTAssertTrue(PlayedWhen.civil(0) == (1970, 1, 1))
        XCTAssertTrue(PlayedWhen.civil(20_790) == (2026, 12, 3))
        XCTAssertTrue(PlayedWhen.civil(20_789 - 365) == (2025, 12, 2))
        XCTAssertEqual(PlayedWhen.dayLabel(day: 20_790, today: 20_790), "Today")
        XCTAssertEqual(PlayedWhen.dayLabel(day: 20_789, today: 20_790), "Yesterday")
        XCTAssertEqual(PlayedWhen.dayLabel(day: 20_787, today: 20_790), "Monday, 30 November")
        XCTAssertEqual(PlayedWhen.dayLabel(day: 20_789 - 365, today: 20_790), "Tuesday, 2 December 2025")
        let ts = 20_790.0 * 86_400.0 + 41.0 * 60.0
        XCTAssertEqual(PlayedWhen.clock(ts, offset: 0), "00:41")
        XCTAssertEqual(PlayedWhen.clock(ts, offset: 3600), "01:41")
        XCTAssertEqual(PlayedWhen.localDay(ts, offset: -3600), 20_789)
    }

    func testABadServerTimeDoesNotCrash() {
        for bad in [Double.nan, .infinity, -.infinity, 1e30, -1e30] {
            _ = PlayedWhen.localDay(bad, offset: 3600)
            XCTAssertEqual(PlayedWhen.clock(bad, offset: 0).count, 5)
            XCTAssertFalse(PlayedWhen.ago(bad).isEmpty)
        }
        XCTAssertEqual(PlayedWhen.clock(.nan, offset: 0), "00:00")
        XCTAssertEqual(PlayedWhen.ago(.nan), "just now")
    }

    func testAgoAndPlurals() {
        XCTAssertEqual(PlayedWhen.ago(0), "just now")
        XCTAssertEqual(PlayedWhen.ago(12 * 60), "12 min ago")
        XCTAssertEqual(PlayedWhen.ago(2 * 3600), "2 hr ago")
        XCTAssertEqual(PlayedWhen.ago(3 * 86_400), "3 days ago")
        XCTAssertEqual(PlayedWhen.agoLabel(30 * 3600), "Yesterday")
        XCTAssertEqual(PlayedWhen.agoLabel(12 * 60), "12 min ago")
        XCTAssertEqual(PlayedWhen.plural(1, "play"), "1 play")
        XCTAssertEqual(PlayedWhen.plural(38, "play"), "38 plays")
        XCTAssertEqual(PlayedWhen.plural(0, "song"), "0 songs")
    }

    func testHistoryGetsADayLabelBeforeEachLocalDay() throws {
        let utc = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        let day = 20_790.0 * 86_400.0   // 2026-12-03 00:00 UTC
        let entry = { (id: Int, ts: Double) in HistoryEntry(id: id, ts: ts, title: "t", event: "play") }
        let list = [entry(4, day + 3600), entry(3, day + 60), entry(2, day - 60), entry(1, day - 3 * 86_400 + 60)]
        XCTAssertEqual(HistoryEntry.lines(list, now: day + 7200, zone: utc),
                       [.day("Today"), .entry(0), .entry(1), .day("Yesterday"), .entry(2), .day("Monday, 30 November"), .entry(3)])
        // One hour east, the entry a minute before midnight UTC is already today.
        let east = try XCTUnwrap(TimeZone(secondsFromGMT: 3600))
        XCTAssertEqual(HistoryEntry.lines(Array(list.prefix(3)), now: day + 7200, zone: east), [.day("Today"), .entry(0), .entry(1), .entry(2)])
        XCTAssertEqual(HistoryEntry.lines([], now: day, zone: utc), [])
    }

    func testHistoryPutBackIsWhereItWas() {
        let list = [(4, 50.0), (3, 40.0), (2, 40.0), (1, 10.0)].map { HistoryEntry(id: $0.0, ts: $0.1, title: "t", event: "play") }
        XCTAssertEqual(HistoryEntry.putBack(list, in: []), list, "all of it, after a clear that failed")
        let one = HistoryEntry.putBack([list[2]], in: [list[0], list[3]])
        XCTAssertEqual(HistoryEntry.putBack([list[1]], in: one), list, "two single ones, in any order")
        XCTAssertEqual(HistoryEntry.putBack([list[1]], in: list), list, "the page was read again meanwhile and has it already")
    }

    // MARK: what each call sends

    func testHistoryAsksForALimitWithTheToken() async throws {
        StubProtocol.answer = (200, #"[{"id": 7, "ts": 1.5, "title": "Song", "event": "play"}]"#)
        let h = try await client.history(limit: 200)
        XCTAssertEqual(h.map(\.id), [7])
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.url?.path, "/api/history")
        XCTAssertEqual(r.url?.query, "limit=200")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testRemovingOneEntryAndAllHistory() async throws {
        StubProtocol.answer = (200, #"{"removed": 1}"#)
        let one = try await client.removeHistory(id: 7)
        XCTAssertEqual(one, 1)
        StubProtocol.answer = (200, #"{"removed": 41}"#)
        let all = try await client.removeHistory()
        XCTAssertEqual(all, 41)
        XCTAssertEqual(StubProtocol.seen.map(\.httpMethod), ["DELETE", "DELETE"])
        XCTAssertEqual(StubProtocol.seen.map { $0.url?.path }, ["/api/history/7", "/api/history"])
    }

    func testRemovingAnEntryThatIsGoneIsNotFound() async {
        StubProtocol.answer = (404, #"{"error": "no such history entry"}"#)
        do { _ = try await client.removeHistory(id: 9); XCTFail("removed") }
        catch { XCTAssertEqual(error, .notFound) }
    }

    func testProfileAndDisplayName() async throws {
        StubProtocol.answer = (200, #"{"account":"owner","display_name":"rowan","stats":{"minutes_week":3}}"#)
        let p = try await client.profile()
        XCTAssertEqual(p.stats.minutesWeek, 3)
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/profile")
        StubProtocol.answer = (200, #"{"display_name": "Rowan M"}"#)
        let saved = try await client.setDisplayName("Rowan  M")
        XCTAssertEqual(saved, "Rowan M")
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "PUT")
        XCTAssertEqual(try sentBody(), ["display_name": "Rowan  M"])
    }

    func testPrivateRulesAddListAndRemove() async throws {
        StubProtocol.answer = (201, #"{"id": 4, "kind": "artist", "key": "artist", "ref": "UC1", "label": "Artist", "created": 1764660000.5}"#)
        let rule = try await client.addPrivateRule(kind: "artist", key: "Artist", ref: "UC1", label: "Artist")
        XCTAssertEqual(rule, PrivateRule(id: 4, kind: "artist", key: "artist", ref: "UC1", label: "Artist"))
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "POST")
        XCTAssertEqual(try sentBody(), ["kind": "artist", "key": "Artist", "ref": "UC1", "label": "Artist"])
        _ = try await client.addPrivateRule(kind: "song", key: "abcdefghijk", label: "Song")
        XCTAssertEqual(try sentBody(), ["kind": "song", "key": "abcdefghijk", "ref": NSNull(), "label": "Song"])
        StubProtocol.answer = (200, #"{"ok": true}"#)
        try await client.removePrivateRule(id: 4)
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "DELETE")
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/private/4")
    }

    func testSomeoneWhoIsNotTheOwnerCannotReadTheRules() async {
        StubProtocol.answer = (403, #"{"error": "only the owner account manages privacy rules"}"#)
        do { _ = try await client.privateRules(); XCTFail("read the rules") }
        catch { XCTAssertEqual(error, .status(403)) }
    }

    func testTasteListsTopArtists() async throws {
        StubProtocol.answer = (200, #"[{"name": "SZA", "artist_id": "UC1", "score": 9.5}, {"name": "Miguel", "artist_id": null, "score": 2}]"#)
        let t = try await client.taste()
        XCTAssertEqual(t, [TasteArtist(name: "SZA", artistId: "UC1"), TasteArtist(name: "Miguel", artistId: nil)])
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/taste")
    }

    // MARK: the account's Backrooms link, held by the server

    func testBackroomsStatusNeverCarriesAToken() async throws {
        StubProtocol.answer = (200, #"{"connected": true, "username": "alice", "paused": false}"#)
        let s = try await client.backrooms()
        XCTAssertEqual(s, BackroomsStatus(connected: true, username: "alice", paused: false))
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "GET")
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/backrooms")
        StubProtocol.answer = (200, #"{"connected": false, "username": null, "paused": false}"#)
        let gone = try await client.forgetBackrooms()
        XCTAssertEqual(gone, BackroomsStatus())
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "DELETE")
    }

    func testPausingPausesTheLinkForEveryDevice() async throws {
        StubProtocol.answer = (200, #"{"connected": true, "username": "alice", "paused": true, "can_pause": true}"#)
        let s = try await client.pauseBackrooms(true)
        XCTAssertTrue(s.paused)
        XCTAssertTrue(s.canPause)
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "PATCH")
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/backrooms")
        XCTAssertEqual(try sentBody(), ["paused": true])
        // A server from before 0.6.0 has no PATCH and doesn't say it can.
        StubProtocol.answer = (200, #"{"connected": true, "username": "alice", "paused": false}"#)
        let older = try await client.backrooms()
        XCTAssertFalse(older.canPause)
    }

    /// A plain DELETE drops only the server's copy. The Mac app keeps its own and hands it over again at its next start.
    func testDisconnectEndsTheLinkItself() async throws {
        StubProtocol.answer = (200, #"{"connected": false, "username": null, "paused": false, "can_pause": true, "ended": true}"#)
        let gone = try await client.forgetBackrooms()
        XCTAssertFalse(gone.connected)
        XCTAssertEqual(gone.ended, true)
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "DELETE")
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/backrooms")
        XCTAssertEqual(StubProtocol.seen.last?.url?.query, "end=1")
    }

    func testANewLinkGoesToTheServerWithTheTapedeckToken() async throws {
        StubProtocol.answer = (200, #"{"connected": true, "username": "alice", "paused": false}"#)
        _ = try await client.adoptBackrooms(base: "https://thebackrooms.app", token: "br_app_fixture", username: "alice", paused: false)
        let r = try XCTUnwrap(StubProtocol.seen.last)
        XCTAssertEqual(r.httpMethod, "PUT")
        XCTAssertEqual(r.url?.path, "/api/backrooms")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        XCTAssertEqual(try sentBody(), ["base": "https://thebackrooms.app", "token": "br_app_fixture", "username": "alice", "paused": false])
    }

    func testAPhoneWithoutABackroomsLinkStillSaysWhatItPlays() {
        XCTAssertTrue(BackroomsStatus().shares(pausedHere: false))   // for the people on this server
        XCTAssertTrue(BackroomsStatus().shares(pausedHere: true))    // that was a pause of a link that is gone
        let linked = BackroomsStatus(connected: true, username: "alice")
        XCTAssertTrue(linked.shares(pausedHere: false))
        XCTAssertFalse(linked.shares(pausedHere: true))
        XCTAssertFalse(BackroomsStatus(connected: true, username: "alice", paused: true).shares(pausedHere: false))
    }

    func testReportingASongAndThenNothing() async throws {
        StubProtocol.answer = (200, #"{"shared": true}"#)
        let now = NowPlaying(videoId: "dQw4w9WgXcQ", title: "Song", artist: "Artist", positionMs: 42000, durationMs: 180000, paused: false)
        let shared = try await client.reportNow(now)
        XCTAssertTrue(shared)
        XCTAssertEqual(StubProtocol.seen.last?.httpMethod, "POST")
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/backrooms/now")
        XCTAssertEqual(try sentBody(), ["now": ["video_id": "dQw4w9WgXcQ", "title": "Song", "artist": "Artist", "album": NSNull(),
                                                "position_ms": 42000, "duration_ms": 180000, "paused": false] as NSDictionary])
        StubProtocol.answer = (200, #"{"shared": false}"#)
        let cleared = try await client.reportNow(nil)
        XCTAssertFalse(cleared)
        XCTAssertEqual(try sentBody(), ["now": NSNull()])
    }

    /// `now` is null next to a book, so a server from before books takes it for nothing.
    func testReportingABookAndAnEpisode() async throws {
        StubProtocol.answer = (200, #"{"shared": true}"#)
        let chapter = BookChapter(title: "Chapter 2", start: 60, end: 120)
        let book = Book(id: "li_1", title: "The Time Machine", author: "H. G. Wells", duration: 36000.4, chapters: [chapter])
        let shared = try await client.reportNow(NowPlaying(book: book, chapter: chapter, at: 61.5, rate: 1.5, paused: false))
        XCTAssertTrue(shared)
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/backrooms/now")
        XCTAssertEqual(try sentBody(), ["now": NSNull(), "book": ["media": "book", "title": "The Time Machine", "author": "H. G. Wells",
            "chapter": "Chapter 2", "position_ms": 61500, "duration_ms": 36000400, "rate": 1.5, "paused": false] as NSDictionary])
        // An episode's chapters stay here, and so does a length nobody knows.
        let episode = Book(id: "ep_1", title: "Lighthouses", show: ShowName(id: "li_2", title: "Night Signals"), chapters: [chapter])
        try await client.reportNow(NowPlaying(book: episode, chapter: chapter, at: 5, rate: 1, paused: true))
        XCTAssertEqual(try sentBody(), ["now": NSNull(), "book": ["media": "podcast", "title": "Lighthouses", "author": NSNull(),
            "chapter": NSNull(), "position_ms": 5000, "duration_ms": NSNull(), "rate": 1, "paused": true] as NSDictionary])
        for said in StubProtocol.seen { XCTAssertFalse("\(said.url!)".contains("li_1")) }
    }

    func testABookIsToldAgainAtAnotherChapterOrSpeedAndNotWhileItPlaysOn() {
        let one = BookChapter(title: "One", start: 0, end: 122), two = BookChapter(title: "Two", start: 122, end: 900)
        let book = Book(id: "li_1", title: "The Time Machine", duration: 900, chapters: [one, two])
        var state = ActivityPublisher()
        func step(_ sec: Double, _ chapter: BookChapter?, _ at: Double, _ rate: Double, paused: Bool = false) -> ActivityPublisher.Change {
            let now = NowPlaying(book: book, chapter: chapter, at: at, rate: rate, paused: paused)
            return state.observe(id: now.key, positionMs: UInt64(now.positionMs), paused: paused, rate: rate, isPrivate: false, now: sec)
        }
        XCTAssertEqual(step(0, one, 0, 2), .publish)
        XCTAssertEqual(step(60, one, 120, 2), .none)
        XCTAssertEqual(step(61, two, 122, 2), .publish)
        XCTAssertEqual(step(80, two, 160, 2), .none)
        XCTAssertEqual(step(80.1, two, 160.1, 1), .publish)          // the server counts on at the speed it was told
        XCTAssertEqual(step(100, two, 180, 1), .none)
        XCTAssertEqual(step(101, two, 300, 1), .publish)             // a jump
        XCTAssertEqual(step(102, two, 301, 1, paused: true), .publish)
        XCTAssertEqual(step(900, two, 301, 1, paused: true), .none)
        XCTAssertEqual(state.observe(id: "../li_1", positionMs: 0, paused: false, isPrivate: false, now: 901), .clear)
    }

    func testSigningOutTakesBackOnlyASongThatStillPlaysHere() async throws {
        StubProtocol.answer = (200, #"{"shared": false}"#)
        func asked(_ playing: NowPlaying?) async throws -> [String?] {
            StubProtocol.seen = []
            try await client.logout(playing: playing)
            return StubProtocol.seen.map { $0.url?.path }
        }
        var song = NowPlaying(videoId: "dQw4w9WgXcQ", title: "Song", positionMs: 42000, paused: false)
        let playing = try await asked(song)
        XCTAssertEqual(playing, ["/api/backrooms/now", "/api/logout"])
        // Another device may be playing by now: "nothing plays" would take its song down.
        let idle = try await asked(nil)
        XCTAssertEqual(idle, ["/api/logout"])
        song.paused = true
        let paused = try await asked(song)
        XCTAssertEqual(paused, ["/api/logout"])
        let book = try await asked(NowPlaying(book: Book(id: "li_1", title: "The Time Machine"), chapter: nil, at: 1, rate: 1, paused: false))
        XCTAssertEqual(book, ["/api/backrooms/now", "/api/logout"])
    }

    func testListenAlongLooksASongUpById() async throws {
        StubProtocol.answer = (200, #"{"title": "Song", "artists": ["Artist"], "video_id": "dQw4w9WgXcQ", "kind": "song", "duration": 212}"#)
        let t = try await client.listenAlongTrack("dQw4w9WgXcQ")
        XCTAssertEqual(t.videoId, "dQw4w9WgXcQ")
        XCTAssertEqual(StubProtocol.seen.last?.url?.path, "/api/track/dQw4w9WgXcQ")
    }
}

/// Links, the Listen Along stream and the publisher: the test cases of `player/core/src/backrooms.rs`.
final class BackroomsTests: XCTestCase {
    var api: BackroomsAPI!

    override func setUp() {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        api = BackroomsAPI(session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testLinksAcceptOnlyAuthorizedOriginsAndOneValidAction() {
        XCTAssertEqual(DeepLink.parse("tapedeck://play/dQw4w9WgXcQ?t=42"), .play(id: "dQw4w9WgXcQ", seconds: 42))
        XCTAssertEqual(DeepLink.parse("tapedeck://play/dQw4w9WgXcQ"), .play(id: "dQw4w9WgXcQ", seconds: 0))
        let pair = "tapedeck://pair?code=aBc123xyz456&origin=https%3A%2F%2Fthebackrooms.app"
        XCTAssertEqual(DeepLink.parse(pair), .pair(origin: "https://thebackrooms.app", code: "aBc123xyz456"))
        let follow = "tapedeck://listen-along?host=bob&origin=http://127.0.0.1:3000&token=synthetic"
        let link = DeepLink.parse(follow, allowLocal: true)
        XCTAssertEqual(link, .follow(origin: "http://127.0.0.1:3000", host: "bob", token: "synthetic"))
        XCTAssertFalse("\(String(describing: link))".contains("synthetic"))
        XCTAssertFalse(String(reflecting: DeepLink.pair(origin: "o", code: "aBc123xyz456")).contains("aBc"))
        // A server on this machine is a debug convenience, never a release one.
        XCTAssertNil(DeepLink.parse(follow))
        XCTAssertEqual(DeepLink.parse(follow.replacingOccurrences(of: "http://127.0.0.1:3000", with: "https://thebackrooms.app")),
                       .follow(origin: "https://thebackrooms.app", host: "bob", token: "synthetic"))
        let bad = [
            pair.replacingOccurrences(of: "pair?", with: "pair:9000?"),
            pair.replacingOccurrences(of: "pair?", with: "pair/../?"),
            pair.replacingOccurrences(of: "app", with: "app.example"),
            pair.replacingOccurrences(of: "https", with: "http"),
            pair.replacingOccurrences(of: "aBc123xyz456", with: "short"),
            pair + "&code=bBc123xyz456",
            pair + "&extra=1",
            pair + "#fragment",
            pair.replacingOccurrences(of: "tapedeck://", with: "tapedeck://user@"),
            follow.replacingOccurrences(of: "bob", with: "%2F.."),
            follow.replacingOccurrences(of: "127.0.0.1", with: "localhost.example"),
            follow.replacingOccurrences(of: "127.0.0.1", with: "user@localhost"),
            follow.replacingOccurrences(of: "synthetic", with: ""),
            "tapedeck://play/..%2Fanything",
            "tapedeck://play/dQw4w9WgXcQ?t=-1",
            "tapedeck://play/dQw4w9WgXcQ?t=NaN",
            "tapedeck://play/dQw4w9WgXcQ?t=1&t=2",
            "https://thebackrooms.app/pair?code=aBc123xyz456",
            "tapedeck://unknown",
            // Signing in by pairing is read only from the app's own camera, never from a link another app opens.
            "tapedeck://pair-login?server=http%3A%2F%2F192.168.1.20%3A4540&code=ABCD2345EFGH",
        ]
        for raw in bad { XCTAssertNil(DeepLink.parse(raw, allowLocal: true), raw) }
    }

    func testFragmentedFollowStreamUsesElapsedTimeSinceReceiptAndEnds() throws {
        var sse = FollowStream()
        XCTAssertEqual(sse.push(Array(": ping\r\n\r\nevent: activity\r\ndata: {\"itemId\":\"dQw4w9WgXcQ\",".utf8)), [])
        let events = sse.push(Array("\"serverNowMs\":12000,\"positionMs\":42000,\"durationMs\":120000,\"paused\":false}\r\n\r\nevent: ended\ndata: {}\n\n".utf8))
        XCTAssertEqual(events.count, 2)
        guard case .activity(let frame) = events[0] else { return XCTFail("no frame") }
        XCTAssertEqual(events[1], .ended)
        XCTAssertEqual(frame.target(elapsed: 3), 45000)
        XCTAssertEqual(frame.target(elapsed: 100), 120000)
        XCTAssertNil(frame.seek(localMs: 42500, elapsed: 3))
        XCTAssertEqual(frame.seek(localMs: 42499, elapsed: 3), 45.0)
        var paused = frame
        paused.paused = true
        XCTAssertEqual(paused.target(elapsed: 3), 42000)
        XCTAssertEqual(sse.push(Array("event: activity\ndata: {\"itemId\":\"../\"}\n\n".utf8)), [.ended])
    }

    func testPublishOnlyTransitionsAndPlayingHeartbeatsAndClearOnUnknownPrivacy() {
        var state = ActivityPublisher()
        func step(_ sec: Double, _ pos: UInt64, _ paused: Bool, _ isPrivate: Bool?) -> ActivityPublisher.Change {
            state.observe(id: "dQw4w9WgXcQ", positionMs: pos, paused: paused, isPrivate: isPrivate, now: sec)
        }
        XCTAssertEqual(step(0, 0, false, false), .publish)
        XCTAssertEqual(step(1, 3000, false, false), .none)
        XCTAssertEqual(step(2, 4001, false, false), .publish)
        XCTAssertEqual(step(121, 123001, false, false), .none)
        XCTAssertEqual(step(122, 124001, false, false), .publish)
        XCTAssertEqual(step(123, 125001, true, false), .publish)
        XCTAssertEqual(step(250, 125001, true, false), .none)
        XCTAssertEqual(step(251, 125001, true, true), .clear)
        XCTAssertEqual(step(251, 125001, true, true), .none)
        XCTAssertEqual(step(252, 125001, false, false), .publish)
        XCTAssertEqual(step(253, 126001, false, nil), .clear)
        XCTAssertEqual(state.observe(id: "M7lc1UVf-VE", positionMs: 0, paused: false, isPrivate: true, now: 254), .clear)
    }

    func testPairingSendsTheCodeAloneAndRedactsTheResult() async throws {
        StubProtocol.answer = (200, #"{"username":"alice","token":"br_app_fixture","audience":"close_friends"}"#)
        let pairing = await api.pair(origin: "http://127.0.0.1:3000", code: "ABC123XYZ456", deviceLabel: "iPhone")
        let p = try XCTUnwrap(pairing)
        XCTAssertEqual(p.username, "alice")
        XCTAssertEqual(p.token, "br_app_fixture")
        XCTAssertFalse("\(p)".contains("fixture"))
        XCTAssertFalse(String(reflecting: p).contains("fixture"))
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.absoluteString, "http://127.0.0.1:3000/api/integrations/pair")
        XCTAssertNil(r.value(forHTTPHeaderField: "Authorization"))
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: String])
        XCTAssertEqual(body, ["code": "ABC123XYZ456", "deviceLabel": "iPhone"])
    }

    func testAnAnswerThatIsNotALinkIsNoPairing() async {
        StubProtocol.answer = (200, #"{"username":"alice","token":"something-else"}"#)
        let wrongToken = await api.pair(origin: "http://127.0.0.1:3000", code: "ABC123XYZ456", deviceLabel: "iPhone")
        XCTAssertNil(wrongToken)
        StubProtocol.answer = (410, #"{"username":"alice","token":"br_app_fixture"}"#)
        let expired = await api.pair(origin: "http://127.0.0.1:3000", code: "ABC123XYZ456", deviceLabel: "iPhone")
        XCTAssertNil(expired)
    }

    func testRevokeUsesTheLinksOwnBearer() async throws {
        StubProtocol.answer = (204, "")
        let gone = await api.revoke(origin: "http://127.0.0.1:3000", token: "br_app_fixture")
        XCTAssertTrue(gone)
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "DELETE")
        XCTAssertEqual(r.url?.path, "/api/integrations/pair")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer br_app_fixture")
        StubProtocol.answer = (401, "")
        let already = await api.revoke(origin: "http://127.0.0.1:3000", token: "br_app_fixture")
        XCTAssertTrue(already)
        StubProtocol.answer = (500, "")
        let failed = await api.revoke(origin: "http://127.0.0.1:3000", token: "br_app_fixture")
        XCTAssertFalse(failed)
    }

    func testFollowAuthenticatesWithoutUrlSecretsAndStopsOnEnded() async throws {
        StubProtocol.answer = (200, "event: activity\ndata: {\"itemId\":\"dQw4w9WgXcQ\",\"serverNowMs\":123,\"positionMs\":7200,\"paused\":true}\n\nevent: ended\ndata: {}\n\nevent: activity\ndata: {\"itemId\":\"M7lc1UVf-VE\",\"serverNowMs\":124,\"positionMs\":1,\"paused\":false}\n\n")
        var events: [FollowEvent] = []
        for await update in api.follow(origin: "http://127.0.0.1:3000", host: "alice", token: "fixture") { events.append(update.event) }
        XCTAssertEqual(events, [.activity(FollowFrame(itemId: "dQw4w9WgXcQ", serverNowMs: 123, positionMs: 7200, paused: true)), .ended])
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.url?.absoluteString, "http://127.0.0.1:3000/api/integrations/follow/alice")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer fixture")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Accept"), "text/event-stream")
    }

    func testAFollowStreamThatIsRefusedEndsAtOnce() async {
        StubProtocol.answer = (403, "event: activity\ndata: {\"itemId\":\"dQw4w9WgXcQ\",\"serverNowMs\":123,\"positionMs\":7200,\"paused\":true}\n\n")
        var events: [FollowEvent] = []
        for await update in api.follow(origin: "http://127.0.0.1:3000", host: "alice", token: "fixture") { events.append(update.event) }
        XCTAssertEqual(events, [.ended])
    }
}
