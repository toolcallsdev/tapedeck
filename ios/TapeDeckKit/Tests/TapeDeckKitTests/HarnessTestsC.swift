import Foundation
import XCTest
@testable import TapeDeckKit

@MainActor final class HarnessCTests: XCTestCase {
    let a = "aaaaaaaaaaa", b = "bbbbbbbbbbb", c = "ccccccccccc"
    struct Rig { let player: Player; let deck: FakeDeck; let client: Client; let queue: QueueController; let session: Session; let link: BackroomsLink }

    func rig() throws -> Rig {
        let deck = FakeDeck(), defaults = UserDefaults(suiteName: UUID().uuidString)!
        let queue = QueueController(outbox: Outbox(store: MemoryOutboxStore(), account: "maya"), defaults: defaults)
        let player = Player(queue: queue, music: MusicEngine(decks: [deck, FakeDeck()], scheduleFadeTimer: false),
                            cache: StreamCache(root: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)), defaults: defaults)
        let client = try Client(address: "http://h:4540", token: "t", session: harnessSession)
        return Rig(player: player, deck: deck, client: client, queue: queue, session: Session(client: client), link: BackroomsLink())
    }
    func song(_ id: String) -> Track { Track(title: id.uppercased(), duration: 200, videoId: id) }
    func five(_ r: Rig) { r.player.play(["a", "b", "c", "d", "e"].map(song), at: 0, client: r.client) }
    func until(_ what: String, line: UInt = #line, _ done: () -> Bool) async {
        for _ in 0..<200 { if done() { return }; try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTFail("never: \(what)", line: line)
    }
    func rest(_ seconds: Double = 0.4) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9)) }
    func plays(_ r: Rig, _ id: String) -> Bool { r.player.current?.videoId == id && r.deck.currentID == id && r.player.isPlaying && r.deck.playing }

    nonisolated(unsafe) static var autoplayFails = false, lookedUp = 0
    /// Autoplay and the song behind a link take 0.8 s to answer.
    func server(autoplayFails: Bool = false) {
        Self.autoplayFails = autoplayFails
        HarnessProtocol.answer = { p in
            if p.contains("/stream/") { return (206, "ab") }
            if p.contains("/autoplay/") {
                if Self.autoplayFails { return (500, "{}") }
                Thread.sleep(forTimeInterval: 0.8)
                return (200, "[" + (1...10).map { #"{"title":"X\#($0)","video_id":"x\#($0)","duration":200}"# }.joined(separator: ",") + "]")
            }
            if p.contains("/track/") { Thread.sleep(forTimeInterval: 0.8); Self.lookedUp += 1; let id = p.split(separator: "/").last!; return (200, #"{"title":"\#(id.uppercased())","video_id":"\#(id)","duration":200}"#) }
            if p.hasSuffix("/backrooms") { return (404, "{}") }
            return (200, "{}")
        }
    }
    /// The last song of a queue whose first Autoplay request failed.
    func last() async throws -> Rig {
        server(autoplayFails: true)
        let r = try rig()
        r.player.play([song("a")], at: 0, client: r.client)
        await until("the first request failed") { !r.queue.state.isFetching }
        server()
        r.deck.tick(1); r.deck.tick(199.9)
        return r
    }

    // Quiet stays quiet

    func testTheSleepTimerHoldsAgainstALateAutoplay() async throws {
        let r = try await last()
        let model = NowPlayingModel(player: r.player)
        model.setSleep(.endOfSong)
        r.deck.finish()
        await until("over") { model.sleep == nil }
        XCTAssertFalse(r.player.isPlaying)
        await until("the picks") { r.queue.tracks.count == 11 }
        await rest()
        XCTAssertFalse(r.player.isPlaying); XCTAssertFalse(r.deck.playing); XCTAssertEqual(r.player.current?.videoId, "a")
        r.player.resume()
        XCTAssertTrue(plays(r, "a")); XCTAssertEqual(r.deck.queuedID, "x1")
        r.deck.tick(1); r.deck.finish()
        XCTAssertTrue(plays(r, "x1"))
    }

    func testPauseAfterNextHoldsAgainstALateAutoplay() async throws {
        server()
        let r = try rig()
        r.player.play([song("a")], at: 0, client: r.client)
        r.deck.tick(5)
        r.player.next()
        r.player.toggle()
        await until("the picks") { r.queue.tracks.count == 11 }
        await rest()
        XCTAssertFalse(r.player.isPlaying); XCTAssertEqual(r.player.current?.videoId, "a")
        r.player.next()
        r.player.resume()
        XCTAssertTrue(plays(r, "x1"))
    }

    func testTheEndOfTheQueueStillGoesOnWithAutoplay() async throws {
        let r = try await last()
        r.deck.finish()
        XCTAssertFalse(r.player.isPlaying)
        await until("the pick") { plays(r, "x1") }
        server()
        let s = try rig()
        s.player.play([song("a")], at: 0, client: s.client)
        s.deck.tick(5)
        s.player.next()
        XCTAssertTrue(plays(s, "a"))
        await until("the pick after Next") { plays(s, "x1") }
    }

    // The lock screen

    func testTheLockScreenFollowsTheSound() async throws {
        server()
        let r = try rig(), lock = MPNowPlayingInfoCenter.default()
        five(r)
        await rest(2)
        r.deck.tick(0.5)
        XCTAssertEqual(lock.shows, 0.5, accuracy: 0.3, "a slow start")
        let told = lock.told
        for i in 1...4 { await rest(0.5); r.deck.tick(0.5 + Double(i) * 0.5) }
        XCTAssertEqual(lock.told, told, "it counts by itself")
        await rest(1.6)   // the song waits for the network
        r.deck.tick(2.7)
        XCTAssertEqual(lock.shows, 2.7, accuracy: 0.3, "a wait in the middle")
        r.player.seek(to: 100)
        XCTAssertEqual(lock.shows, 100, accuracy: 0.3)
        await rest(1.5)
        r.deck.tick(2.8)   // a tick from before the seek landed
        XCTAssertEqual(r.player.time, 100)
        r.deck.tick(100.1)
        XCTAssertEqual(lock.shows, 100.1, accuracy: 0.3, "a slow seek")
        r.player.pause()
        await rest(1.5)
        let paused = lock.told
        r.deck.tick(100.1)
        XCTAssertEqual(lock.told, paused, "paused"); XCTAssertEqual(lock.shows, 100.1, accuracy: 0.3)
        r.player.resume(); r.deck.tick(100.2)
        XCTAssertEqual(lock.shows, 100.1, accuracy: 0.3)
    }

    // Start radio

    struct Radio { let name: String; let start: @MainActor (String) -> Void; let said: @MainActor () -> String? }
    func doors(_ r: Rig) -> [Radio] {
        let actions = BrowseActions(), page = NowPlayingPage(player: r.player, session: r.session)
        return [Radio(name: "a menu", start: { actions.radio(from: $0, session: r.session, player: r.player) }, said: { actions.notice }),
                Radio(name: "Now Playing", start: { page.startRadio(from: $0) }, said: { r.player.notice })]
    }
    func ask(_ door: Radio, _ id: String) async {
        Browse.asked[id] = nil
        door.start(id)
        await until("asked for \(id)") { Browse.asked[id] != nil }
    }
    func answer(_ id: String) async { Browse.asked[id]!.resume(returning: [song(id + "1"), song(id + "2")]); await rest(0.1) }
    func fail(_ id: String) async { Browse.asked[id]!.resume(throwing: ClientError.status(500)); await rest(0.1) }

    func testALateRadioLeavesTheNewestChoiceAlone() async throws {
        server(autoplayFails: true)
        for i in 0...1 {
            for failed in [false, true] {
                let meanwhile: [(String, String, Bool, @MainActor (Rig) -> Void)] = [
                    ("a song", "p", true, { $0.player.play([self.song("p")], at: 0, client: $0.client) }),
                    ("a row of Up Next", "c", true, { $0.queue.jumpUpcoming(1) }),
                    ("Pause", "a", false, { $0.player.toggle() }),
                ]
                for (what, plays, playing, act) in meanwhile {
                    let r = try rig(), door = doors(r)[i]
                    five(r)
                    await ask(door, "r")
                    act(r)
                    if failed { await fail("r") } else { await answer("r") }
                    XCTAssertEqual(r.player.current?.videoId, plays, "\(door.name): \(what)")
                    XCTAssertEqual(r.player.isPlaying, playing, "\(door.name): \(what)")
                    XCTAssertNil(door.said(), "\(door.name): \(what)")
                }
            }
            let r = try rig(), door = doors(r)[i]
            five(r)
            for order in [["r", "s"], ["s", "r"]] {
                await ask(door, "r"); await ask(door, "s")
                for id in order { await answer(id) }
                XCTAssertTrue(plays(r, "s1"), "\(door.name): the second of two, \(order)")
            }
            await ask(door, "r")
            r.player.stop()
            await answer("r")
            XCTAssertNil(r.player.current, "\(door.name): signed out")
        }
    }

    func testARadioStillPlays() async throws {
        server(autoplayFails: true)
        for i in 0...1 {
            for what in ["nothing", "Next", "the queue ended", "Autoplay off, the queue ended"] {
                let r = try rig(), door = doors(r)[i]
                if what.hasPrefix("Autoplay off") { r.queue.setAutoplay(false) }
                if what.hasSuffix("queue ended") { r.player.play([song("a")], at: 0, client: r.client) } else { five(r) }
                r.deck.tick(5)
                await ask(door, "r")
                if what == "Next" { r.player.next() }
                if what.hasSuffix("queue ended") { r.deck.finish(); await rest(); XCTAssertFalse(r.player.isPlaying) }
                await answer("r")
                XCTAssertTrue(plays(r, "r1"), "\(door.name): \(what)")
            }
            let r = try rig(), door = doors(r)[i]
            five(r)
            await ask(door, "r")
            await fail("r")
            XCTAssertNotNil(door.said(), door.name)
        }
    }

    // A song link

    func testALateSongLinkLeavesTheNewestChoiceAlone() async throws {
        server()
        for late in [false, true] {
            let r = try rig()
            five(r)
            r.link.start(session: r.session, player: r.player)
            r.link.open(URL(string: "tapedeck://play/\(b)?t=10")!)
            let before = Self.lookedUp
            r.link.answerLink(yes: true)
            await rest(0.2)
            if late { r.player.play(["p", "q", "r", "s"].map(song), at: 0, client: r.client) }
            await until("looked up") { Self.lookedUp > before }
            await rest()
            XCTAssertTrue(plays(r, late ? "p" : b), "late \(late): \(r.player.current?.videoId ?? "")")
            XCTAssertNil(r.link.notice)
        }
    }
}
