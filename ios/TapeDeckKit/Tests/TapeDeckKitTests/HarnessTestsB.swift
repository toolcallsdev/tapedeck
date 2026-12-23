import Foundation
import XCTest
@testable import TapeDeckKit

@MainActor final class HarnessBTests: XCTestCase {
    let a = "aaaaaaaaaaa", b = "bbbbbbbbbbb", c = "ccccccccccc"
    struct Rig { let player: Player; let deck: FakeDeck; let outbox: Outbox; let client: Client; let queue: QueueController; let defaults: UserDefaults
        let session: Session; let link: BackroomsLink }

    func rig() throws -> Rig {
        let deck = FakeDeck(), outbox = Outbox(store: MemoryOutboxStore(), account: "maya")
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        let queue = QueueController(outbox: outbox, defaults: defaults)
        let player = Player(queue: queue, music: MusicEngine(decks: [deck, FakeDeck()], scheduleFadeTimer: false),
                            cache: StreamCache(root: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)), defaults: defaults)
        let client = try Client(address: "http://h:4540", token: "t", session: harnessSession)
        return Rig(player: player, deck: deck, outbox: outbox, client: client, queue: queue, defaults: defaults, session: Session(client: client), link: BackroomsLink())
    }
    func song(_ id: String, _ length: Int? = 200) -> Track { Track(title: id.uppercased(), duration: length, videoId: id) }
    func said(_ r: Rig) -> [String] { r.outbox.pending.map { "\($0.event.rawValue) \($0.track.videoId!)" } }
    func until(_ what: String, line: UInt = #line, _ done: () -> Bool) async {
        for _ in 0..<150 { if done() { return }; try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTFail("never: \(what)", line: line)
    }
    func rest() async { try? await Task.sleep(nanoseconds: 400_000_000) }
    func server(refusing refused: String? = nil) {
        HarnessProtocol.answer = { p in
            if let refused, p.hasSuffix("/stream/\(refused)") { return (502, #"{"error":"YouTube refused the audio."}"#) }
            if p.contains("/stream/") { return (206, "ab") }
            if p.contains("/autoplay/") { return (200, "[" + (1...10).map { #"{"title":"X\#($0)","video_id":"x\#($0)","duration":200}"# }.joined(separator: ",") + "]") }
            if p.contains("/track/") { let id = p.split(separator: "/").last!; return (200, #"{"title":"\#(id.uppercased())","video_id":"\#(id)","duration":200}"#) }
            if p.hasSuffix("/backrooms") { return (404, "{}") }
            return (200, "{}")
        }
    }
    func plays(_ r: Rig, _ id: String) -> Bool { r.player.current?.videoId == id && r.deck.currentID == id && r.player.isPlaying && r.deck.playing }

    func switchRepeat(_ r: Rig, _ mode: RepeatMode) { while r.queue.repeatMode != mode { r.queue.cycleRepeat() } }

    // Listen Along

    func follow(_ r: Rig) async {
        r.link.start(session: r.session, player: r.player)
        r.link.open(URL(string: "tapedeck://listen-along?origin=https://thebackrooms.app&host=alice&token=secret")!)
        r.link.answerLink(yes: true)
        XCTAssertEqual(r.link.following, "alice")
        Friend.plays(a, at: 5)
        await until("A and Autoplay's songs") { plays(r, a) && r.player.upcoming.count == 10 }
        r.deck.tick(6)
        await rest()
        XCTAssertEqual(r.link.following, "alice")
    }

    func testTheEndOfASongWaitsForTheFriendsNext() async throws {
        server()
        for mode in [RepeatMode.off, .one] {
            let r = try rig()
            switchRepeat(r, mode)
            await follow(r)
            r.deck.tick(199); r.deck.finish()
            await rest()
            XCTAssertEqual(r.link.following, "alice", "\(mode)"); XCTAssertEqual(r.player.current?.videoId, a, "\(mode)")
            XCTAssertFalse(r.player.isPlaying, "\(mode)"); XCTAssertFalse(r.deck.playing, "\(mode)")
            Friend.plays(b, at: 1)
            await until("B \(mode)") { plays(r, b) }
            await rest()
            XCTAssertEqual(r.link.following, "alice", "\(mode)")
            r.deck.tick(2)
            XCTAssertEqual(said(r), ["play \(a)", "finish \(a)", "play \(b)"], "\(mode)")
        }
    }

    func testALateFrameForTheEndedSongPlaysItsRestOnce() async throws {
        server()
        let r = try rig()
        await follow(r)
        r.deck.tick(199); r.deck.finish()
        await rest()
        Friend.plays(a, at: 195)
        await until("the rest") { plays(r, a) }
        XCTAssertEqual(r.deck.time, 195, accuracy: 1)
        r.deck.tick(199); r.deck.finish()
        await rest()
        XCTAssertFalse(r.player.isPlaying); XCTAssertEqual(r.link.following, "alice"); XCTAssertEqual(r.player.current?.videoId, a)
        Friend.plays(b, at: 1)
        await until("B") { plays(r, b) }
    }

    func testLeavingGoesOnWithAutoplay() async throws {
        server()
        let r = try rig()
        await follow(r)
        r.link.leave()
        XCTAssertNil(r.link.following); XCTAssertTrue(plays(r, a)); XCTAssertEqual(r.deck.queuedID, "x1", "gapless again")
        r.deck.tick(199); r.deck.finish()
        XCTAssertTrue(plays(r, "x1"))
        // Left while waiting at the end: Play is not stuck there.
        let s = try rig()
        await follow(s)
        s.deck.tick(199); s.deck.finish()
        await rest()
        s.link.leave()
        s.player.resume()
        XCTAssertTrue(plays(s, a)); XCTAssertEqual(s.deck.queuedID, "x1")
        s.deck.tick(1); s.deck.tick(199); s.deck.finish()
        XCTAssertTrue(plays(s, "x1"))
    }

    func testWhatYouPickYourselfEndsListenAlong() async throws {
        server()
        let r = try rig()
        await follow(r)
        r.player.play(["p", "q", "r", "s", "t"].map { song($0) }, at: 0, client: r.client)
        await until("left") { r.link.following == nil }
        XCTAssertTrue(plays(r, "p")); XCTAssertEqual(r.deck.queuedID, "q")
        let s = try rig()
        await follow(s)
        s.player.next()
        await until("left") { s.link.following == nil }
        XCTAssertTrue(plays(s, "x1")); XCTAssertEqual(s.deck.queuedID, "x2")
        // Listening along again holds again, and the friend's stream ending lets go.
        await follow(s)
        XCTAssertNil(s.deck.queuedID)
        Friend.stops()
        await until("ended") { s.link.following == nil }
        XCTAssertEqual(s.link.notice, "Listen Along ended."); XCTAssertEqual(s.deck.queuedID, "x1")
    }

    func testASongThatWontPlayHereWaitsForTheFriendsNext() async throws {
        server(refusing: b)
        let r = try rig()
        await follow(r)
        Friend.plays(b, at: 1)
        await until("B") { plays(r, b) }
        r.deck.breakCurrent()
        await until("notice") { r.player.notice != nil }
        await rest()
        XCTAssertEqual(r.player.notice, "Couldn't play “\(b.uppercased())”. YouTube refused the audio.")
        XCTAssertEqual(r.link.following, "alice"); XCTAssertFalse(r.player.isPlaying)
        Friend.plays(c, at: 1)
        await until("C") { plays(r, c) }
        XCTAssertEqual(r.link.following, "alice")
    }

    func testASharedSongKeepsAutoplay() async throws {
        server()
        let r = try rig()
        r.link.start(session: r.session, player: r.player)
        r.link.open(URL(string: "tapedeck://play/\(a)?t=10")!)
        r.link.answerLink(yes: true)
        await until("A") { plays(r, a) && r.deck.queuedID == "x1" }
        r.deck.tick(11); r.deck.finish()
        XCTAssertTrue(plays(r, "x1"))
    }

    // The sleep timer

    func atEnd(_ r: Rig) async { r.deck.tick(1); r.deck.tick(199.9); await rest(); r.deck.finish() }

    func testSleepAtTheEndOfASongOnRepeat() async throws {
        server()
        let cases: [(RepeatMode, [String])] = [(.one, ["a", "b", "c", "d", "e"]), (.all, ["a"]), (.one, ["a"])]
        for (mode, ids) in cases {
            let r = try rig()
            r.player.play(ids.map { song($0) }, at: 0, client: r.client)
            switchRepeat(r, mode)
            let model = NowPlayingModel(player: r.player)
            model.setSleep(.endOfSong)
            await atEnd(r)
            await until("stopped \(mode) \(ids.count)") { !r.player.isPlaying }
            await rest()
            XCTAssertNil(model.sleep, "\(mode)"); XCTAssertFalse(r.deck.playing); XCTAssertEqual(r.player.current?.videoId, "a")
            r.player.resume()
            await atEnd(r)
            await rest()
            XCTAssertTrue(plays(r, "a"), "the timer is over: \(mode)")
        }
    }

    func testSleepHoldsTheNextSongAndEndsWithTheQueue() async throws {
        server()
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
        let model = NowPlayingModel(player: r.player)
        model.setSleep(.endOfSong)
        await atEnd(r)
        await until("held") { !r.player.isPlaying }
        XCTAssertNil(model.sleep); XCTAssertEqual(r.player.current?.videoId, "b"); XCTAssertFalse(r.deck.playing)
        r.player.resume()
        XCTAssertTrue(plays(r, "b"))
        let s = try rig()
        s.queue.setAutoplay(false)
        s.player.play([song("a")], at: 0, client: s.client)
        let last = NowPlayingModel(player: s.player)
        last.setSleep(.endOfSong)
        await atEnd(s)
        await until("over") { last.sleep == nil }
        XCTAssertFalse(s.player.isPlaying); XCTAssertEqual(s.player.time, 0)
    }

    func testNextIsNotTheEndOfTheSong() async throws {
        server()
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
        let model = NowPlayingModel(player: r.player)
        model.setSleep(.endOfSong)
        r.deck.tick(1); r.deck.tick(195)
        await rest()
        r.player.next()
        await rest()
        XCTAssertTrue(plays(r, "b"), "Next near the end plays on"); XCTAssertEqual(model.sleep, .endOfSong)
        await atEnd(r)
        await until("held") { !r.player.isPlaying }
        XCTAssertEqual(r.player.current?.videoId, "c")
        // The playing song goes back to its start: not its end either.
        r.player.resume(); r.deck.tick(1)
        model.setSleep(.endOfSong)
        r.deck.tick(195); r.player.seek(to: 0)
        await rest()
        XCTAssertTrue(plays(r, "c")); XCTAssertEqual(model.sleep, .endOfSong)
        r.player.stop()
        await until("nothing plays") { model.sleep == nil }
    }

    // Interruptions

    func interrupt(_ type: UInt, resume: Bool = false) {
        NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil,
                                        userInfo: ["type": type, "options": UInt(resume ? 1 : 0)])
    }

    func testOnlyWhatTheInterruptionStoppedGoesOnAfterIt() async throws {
        server()
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
        interrupt(1); XCTAssertFalse(r.player.isPlaying)
        interrupt(0, resume: true); XCTAssertTrue(r.player.isPlaying, "a plain call")
        interrupt(1); interrupt(1)
        interrupt(0, resume: true); XCTAssertTrue(r.player.isPlaying, "said twice")
        interrupt(1); interrupt(0); XCTAssertFalse(r.player.isPlaying, "iOS said not to")
        r.player.resume()
        interrupt(1)              // another app takes the audio, and no end is ever told
        r.player.resume()
        interrupt(1); interrupt(0, resume: true); XCTAssertTrue(r.player.isPlaying, "it was playing again")
        interrupt(1)
        r.player.resume(); r.player.pause()
        interrupt(1); interrupt(0, resume: true)
        XCTAssertFalse(r.player.isPlaying, "paused by the listener")
        // Listen Along or an Autoplay answer starts a song during the call: its end still brings the sound back.
        r.player.resume()
        interrupt(1); r.player.resume(); r.deck.playing = false
        interrupt(0, resume: true); XCTAssertTrue(r.deck.playing)
        // The sleep timer runs out during the call.
        interrupt(1); r.player.pause()
        interrupt(0, resume: true); XCTAssertFalse(r.player.isPlaying)
    }

    // The Autoplay switch

    func testTheAutoplaySwitchIsKept() throws {
        let r = try rig()
        XCTAssertTrue(r.queue.autoplay)
        r.queue.cycleRepeat(); r.queue.setAutoplay(false)
        let next = QueueController(outbox: r.outbox, defaults: r.defaults)
        XCTAssertEqual(next.repeatMode, .all); XCTAssertFalse(next.autoplay)
        next.setAutoplay(true)
        XCTAssertTrue(QueueController(outbox: r.outbox, defaults: r.defaults).autoplay)
    }
}
