import Foundation
import XCTest
@testable import TapeDeckKit

final class LyricsTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testRecordedLyricsParse() throws {
        let l = try fixture("lyrics_public.json", as: Lyrics.self)
        XCTAssertEqual(l.source, "test")
        XCTAssertTrue(l.synced)
        XCTAssertEqual(l.lines, [LyricLine(t: 1.5, text: "first line"), LyricLine(t: 4.0, text: "second line")])
        XCTAssertNil(l.line(at: 1.0))
        XCTAssertEqual(l.line(at: 1.5), 0)
        XCTAssertEqual(l.line(at: 4.2), 1)
    }

    /// The cases of `synced_lyric_line_lookup` in the Mac app's `player/core/tests/parse.rs`.
    func testSyncedLyricLineLookup() {
        let l = Lyrics(source: "x", synced: true, lines: [(1.0, "a"), (5.0, "b"), (9.0, "c")].map { LyricLine(t: $0.0, text: $0.1) })
        XCTAssertNil(l.line(at: 0.5))
        XCTAssertEqual(l.line(at: 1.0), 0)
        XCTAssertEqual(l.line(at: 6.0), 1)
        XCTAssertEqual(l.line(at: 100.0), 2)
    }

    func testPlainLyricsHaveNoCurrentLine() throws {
        let plain = try Client.decoder.decode(Lyrics.self, from: Data(#"{"source":"lrclib","synced":false,"lines":[{"text":"la"},{"t":null,"text":"la la"}]}"#.utf8))
        XCTAssertEqual(plain.lines.map(\.t), [nil, nil])
        XCTAssertNil(plain.line(at: 30))
        XCTAssertNil(Lyrics(source: "x", synced: true, lines: []).line(at: 30))
    }

    func testLyricsAsksTheSongsRouteWithTheToken() async throws {
        StubProtocol.answer = (200, #"{"source":"lrclib","synced":true,"lines":[{"t":1.5,"text":"first line"}]}"#)
        let l = try await client.lyrics("abc")
        XCTAssertEqual(l, Lyrics(source: "lrclib", synced: true, lines: [LyricLine(t: 1.5, text: "first line")]))
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "GET")
        XCTAssertEqual(r.url?.path, "/api/lyrics/abc")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
    }

    func testNoLyricsIsNilNotAnError() async throws {
        StubProtocol.answer = (404, #"{"error":"no lyrics"}"#)
        let l = try await client.lyrics("abc")
        XCTAssertNil(l)
    }

    func testOtherFailuresAreErrors() async {
        StubProtocol.answer = (401, "{}")
        do { _ = try await client.lyrics("abc"); XCTFail("no error") }
        catch { XCTAssertEqual(error, .unauthorized) }
        StubProtocol.answer = (502, "")
        do { _ = try await client.lyrics("abc"); XCTFail("no error") }
        catch { XCTAssertEqual(error, .status(502)) }
    }

    /// The Mac app's rules for asking again (`lyrics_worth_retry`) and for which answer stays on screen
    /// (`LyricsLoaded`), as its tests `untimed_lyrics_are_asked_for_once_more` and
    /// `untimed_answer_never_replaces_timed_lyrics` pin them.
    func testWeakAnswersAreWorthAskingAgainAndNeverReplaceBetterOnes() {
        func lyrics(_ synced: Bool) -> LyricsLoad {
            .ready(Lyrics(source: "lrclib", synced: synced, lines: [LyricLine(t: synced ? 1.0 : nil, text: "la")]))
        }
        XCTAssertFalse(LyricsLoad.loading.isWeak)
        XCTAssertFalse(lyrics(true).isWeak)
        XCTAssertTrue(lyrics(false).isWeak)
        XCTAssertTrue(LyricsLoad.ready(nil).isWeak)
        XCTAssertTrue(LyricsLoad.failed("timeout").isWeak)

        // Untimed lyrics stay when the second ask fails or finds nothing, and never replace timed ones.
        XCTAssertTrue(lyrics(false).outranks(.failed("timeout")))
        XCTAssertTrue(lyrics(false).outranks(.ready(nil)))
        XCTAssertTrue(lyrics(true).outranks(lyrics(false)))
        // Timed lyrics replace untimed ones; anything replaces loading, a failure or "no lyrics".
        XCTAssertFalse(lyrics(false).outranks(lyrics(true)))
        XCTAssertFalse(lyrics(true).outranks(lyrics(true)))
        XCTAssertFalse(LyricsLoad.loading.outranks(lyrics(false)))
        XCTAssertFalse(LyricsLoad.failed("LRCLIB down").outranks(lyrics(true)))
        XCTAssertFalse(LyricsLoad.ready(nil).outranks(.failed("timeout")))
    }
}
