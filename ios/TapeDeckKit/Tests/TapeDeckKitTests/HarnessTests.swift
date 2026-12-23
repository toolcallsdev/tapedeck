import Foundation
import XCTest
import TapeDeckKit

@MainActor final class HarnessTests: XCTestCase {
    struct Rig { let player: Player; let deck: FakeDeck; let outbox: Outbox; let client: Client; let queue: QueueController }

    func rig() throws -> Rig {
        let deck = FakeDeck(), outbox = Outbox(store: MemoryOutboxStore(), account: "maya")
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        let queue = QueueController(outbox: outbox, defaults: defaults)
        let player = Player(queue: queue, music: MusicEngine(decks: [deck, FakeDeck()], scheduleFadeTimer: false),
                            cache: StreamCache(root: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)), defaults: defaults)
        return Rig(player: player, deck: deck, outbox: outbox, client: try Client(address: "http://h:4540", session: harnessSession), queue: queue)
    }
    func song(_ id: String, _ length: Int? = 200) -> Track { Track(title: id.uppercased(), duration: length, videoId: id) }
    func said(_ r: Rig) -> [String] { r.outbox.pending.map { "\($0.event.rawValue) \($0.track.videoId!)" } }
    func until(_ what: String, line: UInt = #line, _ done: () -> Bool) async {
        for _ in 0..<150 { if done() { return }; try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTFail("never: \(what)", line: line)
    }
    func rest() async { try? await Task.sleep(nanoseconds: 300_000_000) }
    let fine: (String) -> (Int, String)? = { p in p.contains("/stream/") ? (206, "ab") : p.contains("/autoplay/") ? (200, "[]") : (200, "{}") }

    func testARefusedSongIsSkippedWithTheServersWords() async throws {
        for order in [FakeDeck.Order.failureFirst, .moveFirst, .tickFirst] {
            HarnessProtocol.answer = { [fine] p in p.hasSuffix("/stream/a") ? (502, #"{"error":"YouTube refused the audio."}"#) : fine(p) }
            let r = try rig()
            r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
            r.deck.breakCurrent(order)
            XCTAssertFalse(r.deck.playing && r.deck.currentID == "b" && r.player.current?.videoId == "a", "\(order): B is heard while A is shown")
            await until("notice \(order)") { r.player.notice != nil }
            XCTAssertEqual(r.player.notice, "Skipped “A”. YouTube refused the audio.")
            XCTAssertEqual(r.player.current?.videoId, "b")
            XCTAssertEqual(r.deck.currentID, "b"); XCTAssertEqual(r.deck.queuedID, "c")
            XCTAssertTrue(r.deck.playing && r.player.isPlaying)
            r.deck.tick(1)
            XCTAssertEqual(said(r), ["play b"], "\(order)")
        }
    }

    func testAnUnreachableServerStopsAfterThreeAndPlayLoadsAgain() async throws {
        HarnessProtocol.answer = { _ in nil }
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e", "f", "g", "h"].map { song($0) }, at: 0, client: r.client)
        for id in ["a", "b", "c", "d"] {
            await until("load \(id)") { r.deck.currentID == id && r.player.current?.videoId == id }
            r.deck.breakCurrent()
        }
        await until("stop") { !r.player.isPlaying }
        XCTAssertEqual(r.player.notice, "Couldn't play “D”. Can't reach the server.")
        await rest()
        XCTAssertEqual(r.player.current?.videoId, "d", "stays where it stopped"); XCTAssertEqual(said(r), [])
        HarnessProtocol.answer = fine
        r.player.toggle()
        XCTAssertEqual(r.deck.currentID, "d"); XCTAssertEqual(r.deck.queuedID, "e")
        XCTAssertTrue(r.deck.playing && r.player.isPlaying)
        XCTAssertEqual(r.deck.made.filter { $0 == "d" }.count, 3, "queued behind C, loaded for its turn, loaded again on Play")
        r.deck.tick(1)
        XCTAssertEqual(said(r), ["play d"])
    }

    func testASongThatBrokeMidwayGoesOnThereWhenPlayIsPressed() async throws {
        HarnessProtocol.answer = { _ in nil }
        let r = try rig()
        r.player.play([song("a")], at: 0, client: r.client)
        r.deck.tick(60)
        r.deck.onFailed?("a")
        await until("stop") { !r.player.isPlaying }
        HarnessProtocol.answer = fine
        r.player.resume()
        XCTAssertEqual(r.deck.made, ["a", "a"]); XCTAssertEqual(r.deck.time, 60); XCTAssertEqual(r.player.time, 60)
        XCTAssertTrue(r.deck.playing)
    }

    func testAQueuedSongThatFailedOnceIsLoadedAgainForItsTurn() async throws {
        HarnessProtocol.answer = fine
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
        r.deck.onFailed?("b")
        r.deck.tick(1); r.deck.tick(199)
        r.deck.finish()
        await rest()
        XCTAssertNil(r.player.notice); XCTAssertEqual(r.player.current?.videoId, "b")
        XCTAssertEqual(r.deck.made, ["a", "b", "b", "c"]); XCTAssertTrue(r.deck.playing)
        // It fails again, though the stream answers: once more, and then it is skipped, without blaming the connection.
        r.deck.breakCurrent()
        await until("retry") { r.deck.currentID == "b" }
        XCTAssertNil(r.player.notice); XCTAssertTrue(r.deck.playing)
        r.deck.breakCurrent()
        await until("skip") { r.player.current?.videoId == "c" }
        XCTAssertEqual(r.player.notice, "Skipped “B”. It didn't load.")
        XCTAssertEqual(said(r), ["play a", "finish a"])
    }

    func testAGoodHandOverStaysGapless() async throws {
        HarnessProtocol.answer = fine
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
        r.deck.tick(1); r.deck.finish(); r.deck.tick(1); r.deck.finish(); r.deck.tick(1)
        XCTAssertEqual(r.deck.made, ["a", "b", "c", "d"]); XCTAssertEqual(r.player.current?.videoId, "c")
        XCTAssertEqual(said(r), ["play a", "finish a", "play b", "finish b", "play c"])
        // A stream that breaks after it played, with the queue player on the next song already, has ended.
        r.deck.items.removeFirst(); r.deck.onFailed?("c")
        await rest()
        XCTAssertNil(r.player.notice); XCTAssertEqual(r.player.current?.videoId, "d"); XCTAssertEqual(r.deck.currentID, "d")
    }

    func testASongWithoutALengthGetsTheServers() async throws {
        HarnessProtocol.answer = { [fine] p in p.contains("/track/") ? (200, #"{"title":"x","video_id":"a","duration":215}"#) : fine(p) }
        let r = try rig()
        r.player.play([song("a", nil), song("b", nil), song("c"), song("d"), song("e")], at: 0, client: r.client)
        r.deck.tick(1)
        XCTAssertEqual(r.player.duration, 430)
        await until("lengths") { r.player.duration == 215 && r.queue.next?.duration == 215 }
        XCTAssertEqual(r.deck.items.map(\.end), [215.25, 215.25]); XCTAssertEqual(r.deck.made, ["a", "b"], "nothing is loaded twice")
        r.deck.finish()
        XCTAssertEqual(r.player.current?.videoId, "b"); XCTAssertEqual(r.player.duration, 215)
    }

    func testPauseAndPlayWhileTheAppStillAsksWhatWentWrong() async throws {
        HarnessProtocol.answer = { [fine] p in p.hasSuffix("/stream/a") ? (502, #"{"error":"No."}"#) : fine(p) }
        let r = try rig()
        r.player.play(["a", "b", "c", "d"].map { song($0) }, at: 0, client: r.client)
        r.deck.breakCurrent(); r.player.pause(); r.player.resume()
        await rest()
        XCTAssertNil(r.player.notice); XCTAssertEqual(r.deck.made, ["a", "b", "a", "b"])
        XCTAssertEqual(r.deck.currentID, "a"); XCTAssertTrue(r.deck.playing)
        r.deck.breakCurrent()
        await until("skip") { r.player.current?.videoId == "b" }
        XCTAssertEqual(r.player.notice, "Skipped “A”. No.")
    }

    func testALengthThatComesAfterTheSongShouldHaveEndedEndsItThen() async throws {
        HarnessProtocol.answer = { [fine] p in p.contains("/track/") ? (200, #"{"title":"x","duration":215}"#) : fine(p) }
        let r = try rig()
        r.player.play([song("a", nil), song("b"), song("c"), song("d"), song("e")], at: 0, client: r.client)
        r.deck.tick(1); r.deck.tick(230)
        await until("length") { r.player.duration == 215 }
        r.deck.tick(230.5)
        XCTAssertEqual(r.player.current?.videoId, "b"); XCTAssertEqual(r.deck.currentID, "b"); XCTAssertTrue(r.deck.playing)
    }

    func testTheLastSongPlayedAgainEndsAgain() async throws {
        HarnessProtocol.answer = fine
        let r = try rig()
        r.queue.setAutoplay(false)
        r.player.play([song("a")], at: 0, client: r.client)
        for listen in 1...2 {
            r.deck.tick(1); r.deck.finish()
            XCTAssertFalse(r.player.isPlaying); XCTAssertEqual(r.player.time, 0)
            XCTAssertEqual(said(r).count, 2 * listen)
            r.player.resume()
        }
        XCTAssertEqual(r.deck.made, ["a"])
    }

    func testABrokenDownloadWithASongBehindItStreamsInstead() async throws {
        HarnessProtocol.answer = fine
        let r = try rig()
        DownloadStore.shared.files["a"] = URL(fileURLWithPath: "/nowhere/a.m4a")
        r.player.play(["a", "b", "c", "d"].map { song($0) }, at: 0, client: r.client)
        r.deck.breakCurrent()
        XCTAssertNil(DownloadStore.shared.files["a"])
        XCTAssertEqual(r.deck.currentID, "a"); XCTAssertEqual(r.player.current?.videoId, "a"); XCTAssertTrue(r.deck.playing)
    }
}
