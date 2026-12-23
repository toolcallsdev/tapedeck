import Foundation
import XCTest
@testable import TapeDeckKit

/// The System page and the agent permissions, against the Mac app's recorded answers and its `parse.rs` cases.
final class SystemParseTests: XCTestCase {
    func testOwnerStatusParses() throws {
        let st = try fixture("status_public.json", as: Status.self)
        XCTAssertEqual(st.version, "0.2.0")
        XCTAssertEqual(st.ytDlp, "2026.10.26")
        XCTAssertEqual(st.youtube, YoutubeReach(youtube: true, at: 1_764_660_000, detail: "ok"))
        XCTAssertEqual(st.privateRules, 3)
        XCTAssertEqual(st.downloads, 2)
        XCTAssertEqual(st.library, "/music/tapedeck")
        XCTAssertEqual(st.events, 1200)
        XCTAssertEqual(st.feedAge, 240)
        XCTAssertEqual(st.queue, 0)
        XCTAssertTrue(st.navidrome)
        XCTAssertEqual(st.permissions?.undo, "own")
    }

    /// An agent without library access gets `downloads: null` and no owner extras.
    func testAgentStatusParses() throws {
        let st = try fixture("status_agent_public.json", as: Status.self)
        XCTAssertEqual(st.youtube?.youtube, false)
        XCTAssertEqual(st.youtube?.detail, "HTTP Error 403: Forbidden")
        XCTAssertNil(st.downloads)
        XCTAssertNil(st.privateRules)
        XCTAssertNil(st.feedAge)
        XCTAssertNil(st.events)
        XCTAssertFalse(st.navidrome)
        XCTAssertEqual(st.permissions?.undo, "off")
        XCTAssertEqual(st.permissions?.library, false)
    }

    /// The live server's answer to an agent token before any stream check (2026-12-03).
    func testStatusBeforeTheFirstYoutubeCheckParses() throws {
        let json = #"""
        {"version":"0.2.0","yt_dlp":"2026.11.23","scope":"agent","queue":0,"navidrome":true,
         "youtube":{"youtube":null,"at":null,"detail":"not checked yet"},"feed_age":77,"account":"owner",
         "permissions":{"library":true,"feed":true,"likes":true,"download":true,"jobs":true,"undo":"own"},"downloads":2}
        """#
        let st = try Client.decoder.decode(Status.self, from: Data(json.utf8))
        let y = try XCTUnwrap(st.youtube)
        XCTAssertNil(y.youtube)
        XCTAssertNil(y.at)
        XCTAssertEqual(y.detail, "not checked yet")
        XCTAssertEqual(SystemText.reach(y, now: 0).state, .notChecked)
        XCTAssertEqual(SystemText.reach(y, now: 0).line, "not checked yet")
    }

    func testPermissionKeysMatchTheServer() throws {
        let json = #"{"library":true,"feed":false,"likes":true,"download":false,"jobs":true,"undo":"all"}"#
        let p = try Client.decoder.decode(Permissions.self, from: Data(json.utf8))
        XCTAssertEqual(Permission.allCases.filter { p.get($0) }.map(\.key), ["library", "likes", "jobs"])
        XCTAssertEqual(UndoScope(rawValue: p.undo), .all)
    }

    func testPermissionChangesSendOneKey() {
        XCTAssertEqual(Permissions.body(.feed, true), ["feed": true])
        XCTAssertEqual(Permissions.body(.jobs, false), ["jobs": false])
        XCTAssertEqual(Permissions.body(undo: .own), ["undo": "own"])
    }

    func testSettingAPermissionChangesThatOneOnly() {
        var p = Permissions()
        for k in Permission.allCases {
            p.set(k, true)
            XCTAssertTrue(p.get(k))
            p.set(k, false)
        }
        p.set(.likes, true)
        XCTAssertEqual(Permission.allCases.filter { p.get($0) }, [.likes])
    }

    func testQueueLineReadsLikeTheDesign() throws {
        XCTAssertEqual(QueueCounts(running: 1, queued: 1).line, "1 running, 1 queued")
        XCTAssertEqual(QueueCounts(running: 0, queued: 0).line, "Nothing waiting")
        XCTAssertEqual(QueueCounts(running: 0, queued: 3).line, "3 queued")
        XCTAssertEqual(QueueCounts(running: 2, queued: 0).line, "2 running")
        XCTAssertEqual(SystemText.capitalize("owner"), "Owner")
        XCTAssertEqual(SystemText.capitalize(""), "")
        // The recorded Activity list: one job running, one queued, one failed.
        let jobs = try fixture("jobs_public.json", as: [Job].self)
        XCTAssertEqual(QueueCounts(jobs: jobs), QueueCounts(running: 1, queued: 1))
    }

    func testTimesReadLikeTheMacApp() {
        XCTAssertEqual(SystemText.feedAge(240), "4 min old")
        XCTAssertEqual(SystemText.feedAge(nil), "—")
        XCTAssertEqual(SystemText.count(nil), "—")
        XCTAssertEqual(SystemText.count(1200), "1200")
    }

    func testReachChipAndLine() {
        let ok = SystemText.reach(YoutubeReach(youtube: true, at: 1000, detail: "ok"), now: 1240)
        XCTAssertEqual(ok.state, .reachable)
        XCTAssertEqual(ok.line, "Checked 4 min ago")
        // "Check now" answers without a time: the chip shows, the line doesn't.
        XCTAssertNil(SystemText.reach(YoutubeReach(youtube: true, detail: "ok"), now: 1240).line)
        let blocked = SystemText.reach(YoutubeReach(youtube: false, at: 1000, detail: nil), now: 1240)
        XCTAssertEqual(blocked.state, .blocked)
        XCTAssertEqual(blocked.line, "YouTube refused the audio")
        XCTAssertEqual(SystemText.reach(nil, now: 0).state, .notChecked)
        XCTAssertNil(SystemText.reach(nil, now: 0).line)
    }
}

/// What the System, permission and taste calls send, and what they make of the answer.
final class SystemClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    private func sent() throws -> (request: URLRequest, body: [String: Any]) {
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(StubProtocol.seen.count, 1)
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        guard let data = r.httpBody, !data.isEmpty else { return (r, [:]) }
        let body = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        return (r, body)
    }

    func testStatusAndPermissionsAreRead() async throws {
        StubProtocol.answer = (200, #"{"version":"0.2.0","queue":2}"#)
        let st = try await client.status()
        XCTAssertEqual(st.queue, 2)
        XCTAssertFalse(st.navidrome)
        XCTAssertEqual(try sent().request.url?.path, "/api/status")
        XCTAssertEqual(try sent().request.httpMethod, "GET")

        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"library":true,"undo":"own"}"#)
        let p = try await client.permissions()
        XCTAssertTrue(p.library)
        XCTAssertFalse(p.feed)
        XCTAssertEqual(try sent().request.url?.path, "/api/permissions")
        XCTAssertEqual(try sent().request.httpMethod, "GET")
    }

    func testAPermissionChangePutsOneKey() async throws {
        StubProtocol.answer = (200, #"{"library":true,"feed":true,"likes":true,"download":true,"jobs":false,"undo":"own"}"#)
        let p = try await client.setPermission(.jobs, false)
        XCTAssertFalse(p.jobs)
        XCTAssertTrue(p.feed)
        let (r, body) = try sent()
        XCTAssertEqual(r.httpMethod, "PUT")
        XCTAssertEqual(r.url?.path, "/api/permissions")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "application/json")
        XCTAssertEqual(body.count, 1)
        XCTAssertEqual(body["jobs"] as? Bool, false)
    }

    func testUndoScopePutsOneKey() async throws {
        StubProtocol.answer = (200, #"{"library":true,"undo":"all"}"#)
        let p = try await client.setUndo(.all)
        XCTAssertEqual(p.undo, "all")
        let (r, body) = try sent()
        XCTAssertEqual(r.httpMethod, "PUT")
        XCTAssertEqual(r.url?.path, "/api/permissions")
        XCTAssertEqual(body.count, 1)
        XCTAssertEqual(body["undo"] as? String, "all")
    }

    func testAPersonWhoIsNotTheOwnerIsRefused() async {
        StubProtocol.answer = (403, #"{"error":"only the owner account changes agent permissions"}"#)
        do { _ = try await client.setPermission(.feed, false); XCTFail("changed") }
        catch { XCTAssertEqual(error, .status(403)) }
    }

    /// A server from before the app can do this doesn't know the request (404 or 405). Any other failure has its own words.
    func testAnOlderServerIsSaidToNeedAnUpdate() async {
        let older = "Update the server to reset your taste."
        let answers: [(Int, String?)] = [(404, older), (405, older), (500, nil)]
        for (code, words) in answers {
            StubProtocol.answer = (code, "Method Not Allowed")
            do { _ = try await client.resetTaste(); XCTFail("reset") }
            catch { XCTAssertEqual(error.needsUpdate(to: "reset your taste"), words) }
        }
    }

    func testCheckStreamPostsAndReadsTheAnswer() async throws {
        StubProtocol.answer = (200, #"{"youtube":false,"detail":"HTTP Error 403: Forbidden"}"#)
        let y = try await client.checkStream()
        XCTAssertEqual(y, YoutubeReach(youtube: false, at: nil, detail: "HTTP Error 403: Forbidden"))
        let (r, _) = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/check-stream")
    }

    func testQueueCountsReadTheJobs() async throws {
        StubProtocol.answer = (200, #"[{"id":3,"status":"running"},{"id":2,"status":"queued"},{"id":1,"status":"queued"}]"#)
        let q = try await client.queueCounts()
        XCTAssertEqual(q, QueueCounts(running: 1, queued: 2))
        let (r, _) = try sent()
        XCTAssertEqual(r.url?.path, "/api/jobs")
        XCTAssertEqual(r.url?.query, "limit=50")
    }

    /// The answer as `service.py` `taste_suggest` builds it.
    func testTasteSuggestReadsArtistsAndSavedPicks() async throws {
        StubProtocol.answer = (200, #"""
        {"artists":[{"title":"SZA","kind":"artist","artist_id":"UCsza","cover":null,"artists":[]},
                    {"title":"Tame Impala","kind":"artist","artist_id":"UCtame","cover":"https://x/y=w544","artists":[]}],
         "picked":[{"artist_id":"UCtame","name":"Tame Impala","cover":"https://x/y=w544"}]}
        """#)
        let s = try await client.tasteSuggest()
        XCTAssertEqual(s.artists.map(\.title), ["SZA", "Tame Impala"])
        XCTAssertTrue(s.artists.allSatisfy { $0.kind == .artist })
        XCTAssertEqual(s.picked, [Pick(artistId: "UCtame", name: "Tame Impala", cover: "https://x/y=w544")])
        let (r, _) = try sent()
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.url?.path, "/api/taste/suggest")

        StubProtocol.answer = (200, "{}")
        let none = try await client.tasteSuggest()
        XCTAssertTrue(none.artists.isEmpty && none.picked.isEmpty)
    }

    func testTasteSeedSendsThePicksInTheServersKeys() async throws {
        StubProtocol.answer = (200, #"{"picked":2}"#)
        try await client.tasteSeed([Pick(artistId: "UCsza", name: "SZA"), Pick(artistId: "UCtame", name: "Tame Impala", cover: "https://x/y")])
        let (r, body) = try sent()
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/taste/seed")
        let artists = try XCTUnwrap(body["artists"] as? [[String: Any]])
        XCTAssertEqual(artists.map { $0["artist_id"] as? String }, ["UCsza", "UCtame"])
        XCTAssertEqual(artists.map { $0["name"] as? String }, ["SZA", "Tame Impala"])
        XCTAssertEqual(artists[1]["cover"] as? String, "https://x/y")
        XCTAssertNil(artists[0]["artistId"])
    }

    func testTasteSeedPassesOnTheServersRefusal() async {
        StubProtocol.answer = (400, #"{"error":"each artist needs an artist_id"}"#)
        do { try await client.tasteSeed([Pick(artistId: "", name: "x")]); XCTFail("saved") }
        catch { XCTAssertEqual(error, .rejected("each artist needs an artist_id")) }
    }

    func testFindAnotherArtistSearchesArtistsOnly() async throws {
        StubProtocol.answer = (200, #"[{"title":"SZA","kind":"artist","artist_id":"UCsza"}]"#)
        let found = try await client.tasteArtists(matching: "s z&a")
        XCTAssertEqual(found.first?.artistId, "UCsza")
        let (r, _) = try sent()
        XCTAssertEqual(r.url?.path, "/api/search")
        XCTAssertEqual(r.url?.query, "q=s%20z%26a&kind=artists&limit=12")
    }
}

/// The taste step's rules, as the Mac app's `onboard.rs` tests them.
final class TastePicksTests: XCTestCase {
    private func artist(_ name: String, _ id: String?) -> Track {
        Track(title: name, artistId: id, kind: .artist)
    }

    func testStepsGoForward() {
        XCTAssertEqual(OnboardStep.allCases, [.taste, .done])
        XCTAssertEqual(OnboardStep.taste.next, .done)
        XCTAssertNil(OnboardStep.done.next)
        XCTAssertTrue(OnboardStep.taste.skippable)
        XCTAssertFalse(OnboardStep.done.skippable)
        XCTAssertEqual(OnboardStep.done.index, 1)
    }

    func testTogglingPicksAndUnpicks() {
        var o = TastePicks()
        o.toggle(artist("SZA", "UCsza"))
        o.toggle(artist("Nobody", nil))
        XCTAssertEqual(o.picks, [Pick(artistId: "UCsza", name: "SZA", cover: nil)])
        XCTAssertEqual(o.picksLine, "1 artist picked.")
        o.toggle(artist("Tame Impala", "UCtame"))
        XCTAssertEqual(o.picksLine, "2 artists picked.")
        o.unpick("UCtame")
        o.toggle(artist("SZA", "UCsza"))
        XCTAssertTrue(o.picks.isEmpty)
        XCTAssertEqual(o.picksLine, "Pick a few artists you like, or skip this for now.")
    }

    func testSavedPicksFillAnEmptyStartOnly() {
        let saved = [Pick(artistId: "UCsza", name: "SZA")]
        var fresh = TastePicks()
        fresh.suggested(TasteSuggest(artists: [artist("Tame Impala", "UCtame")], picked: saved))
        XCTAssertEqual(fresh.picks, saved)
        XCTAssertEqual(fresh.saved, saved)

        var busy = TastePicks()
        busy.toggle(artist("Tame Impala", "UCtame"))
        busy.suggested(TasteSuggest(artists: [], picked: saved))
        XCTAssertEqual(busy.picks.map(\.artistId), ["UCtame"])
        XCTAssertTrue(busy.saved.isEmpty)
    }

    func testCardsPutPicksFirstAndShowEachArtistOnce() {
        var o = TastePicks()
        XCTAssertEqual(o.grid, .loading)
        o.suggest = .loading
        XCTAssertEqual(o.grid, .loading)
        o.suggested(TasteSuggest(artists: [artist("SZA", "UCsza"), artist("No id", nil), artist("Tame Impala", "UCtame")]))
        XCTAssertEqual(o.cards.map(\.title), ["SZA", "Tame Impala"])
        // A pick found by searching isn't among the suggestions: it leads the grid.
        o.toggle(artist("Solange", "UCsol"))
        o.toggle(artist("Tame Impala", "UCtame"))
        XCTAssertEqual(o.cards.map(\.title), ["Solange", "Tame Impala", "SZA"])
        XCTAssertTrue(o.cards.allSatisfy { $0.kind == .artist })
        o.unpick("UCsol")
        XCTAssertEqual(o.cards.map(\.title), ["Tame Impala", "SZA"])
    }

    func testTheGridShowsTwelveCardsAtMost() {
        var o = TastePicks()
        o.suggested(TasteSuggest(artists: (0..<20).map { artist("A\($0)", "UC\($0)") }))
        guard case .cards(let shown) = o.grid else { return XCTFail("\(o.grid)") }
        XCTAssertEqual(shown.count, 12)
    }

    func testSearchReplacesTheSuggestionsWhileTheFieldHasText() {
        var o = TastePicks()
        o.suggested(TasteSuggest(artists: [artist("SZA", "UCsza")]))
        o.query = "  tame "
        o.results = .loading
        XCTAssertEqual(o.grid, .loading)
        o.results = .ready([artist("Tame Impala", "UCtame")])
        XCTAssertEqual(o.grid, .cards([artist("Tame Impala", "UCtame")]))
        o.results = .ready([])
        XCTAssertEqual(o.grid, .noneFound("tame"))
        o.results = .failed
        XCTAssertEqual(o.grid, .failed)
        // Clearing the field brings the suggestions back.
        o.query = " "
        o.results = nil
        XCTAssertEqual(o.grid, .cards([artist("SZA", "UCsza")]))
    }

    func testNothingToSuggestAndAFailedLoad() {
        var o = TastePicks()
        o.suggested(TasteSuggest())
        XCTAssertEqual(o.grid, .empty)
        o.suggest = .failed
        XCTAssertEqual(o.grid, .failed)
        XCTAssertTrue(o.cards.isEmpty)
    }

    func testPrivacySettingsAndProxyModelsDecode() throws {
        let ps = try Client.decoder.decode(PrivacySettings.self, from: Data(#"{"visitor_reporting":false,"has_visitor_id":true}"#.utf8))
        XCTAssertEqual(ps, PrivacySettings(visitorReporting: false, hasVisitorId: true))
        let rt = try Client.decoder.decode(ResetTasteResult.self, from: Data(#"{"removed":14,"visitor_reset":true}"#.utf8))
        XCTAssertEqual(rt, ResetTasteResult(removed: 14, visitorReset: true))
        let px = try Client.decoder.decode(ProxyInfo.self, from: Data(#"{"configured":true,"url":"socks5://u:••••@127.0.0.1:1080","has_password":true,"scheme":"socks5"}"#.utf8))
        XCTAssertEqual(px, ProxyInfo(configured: true, url: "socks5://u:••••@127.0.0.1:1080", hasPassword: true, scheme: "socks5"))
        let pt = try Client.decoder.decode(ProxyTestResult.self, from: Data(#"{"ok":true,"detail":"YouTube Music reachable via proxy","url":"socks5://127.0.0.1:1080"}"#.utf8))
        XCTAssertEqual(pt, ProxyTestResult(ok: true, detail: "YouTube Music reachable via proxy", url: "socks5://127.0.0.1:1080"))
    }
}

final class ProxyClientSerializationTests: XCTestCase {
    func testSetProxyNilExplicitlyEncodesNullUrl() async throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        let client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"configured":false,"url":null,"has_password":false,"scheme":null}"#)
        let res = try await client.setProxy(nil)
        XCTAssertFalse(res.configured)
        let req = try XCTUnwrap(StubProtocol.seen.last)
        let raw = try XCTUnwrap(req.httpBody)
        let obj = try XCTUnwrap(try JSONSerialization.jsonObject(with: raw) as? [String: Any])
        XCTAssertTrue(obj.keys.contains("url"), "PUT /api/proxy must include explicit null url key when clearing")
        XCTAssertTrue(obj["url"] is NSNull)
    }
}
