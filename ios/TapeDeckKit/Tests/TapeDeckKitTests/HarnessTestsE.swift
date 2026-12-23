import Foundation
import XCTest
@testable import TapeDeckKit

@MainActor final class HarnessETests: XCTestCase {
    let a = "aaaaaaaaaaa", b = "bbbbbbbbbbb", c = "ccccccccccc"
    struct Rig { let player: Player; let deck: FakeDeck; let outbox: Outbox; let client: Client; let queue: QueueController; let session: Session; let link: BackroomsLink }
    func rig() throws -> Rig {
        let deck = FakeDeck(), outbox = Outbox(store: MemoryOutboxStore(), account: "maya"), defaults = UserDefaults(suiteName: UUID().uuidString)!
        let queue = QueueController(outbox: outbox, defaults: defaults)
        let player = Player(queue: queue, music: MusicEngine(decks: [deck, FakeDeck()], scheduleFadeTimer: false),
                            cache: StreamCache(root: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)), defaults: defaults)
        let client = try Client(address: "http://h:4540", token: "t", session: harnessSession)
        return Rig(player: player, deck: deck, outbox: outbox, client: client, queue: queue, session: Session(client: client), link: BackroomsLink())
    }
    func song(_ id: String) -> Track { Track(title: id.uppercased(), duration: 200, videoId: id) }
    func until(_ what: String, line: UInt = #line, _ done: () -> Bool) async {
        for _ in 0..<150 { if done() { return }; try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTFail("never: \(what)", line: line)
    }
    func rest(_ seconds: Double = 0.4) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9)) }
    nonisolated(unsafe) static var asked: [String] = []
    /// `refuses`: songs the server won't play. `gone`: nothing is listening. `hangs`: streams time out, and with `dead` everything does.
    func server(refuses: Set<String> = [], gone: Bool = false, hangs: Bool = false, dead: Bool = false) {
        HarnessProtocol.answer = { p in
            let last = String(p.split(separator: "/").last ?? "")
            if p.contains("/stream/") { Self.asked.append(last) }
            if gone || last.hasPrefix("nil") { return nil }
            if dead { return (-1, "") }
            if p.contains("/stream/") { return hangs ? (-1, "") : refuses.contains(last) ? (502, #"{"error":"YouTube refused the audio."}"#) : (206, "ab") }
            if p.hasSuffix("/health") { return (200, #"{"ok":true,"name":"tapedeck"}"#) }
            if p.contains("/autoplay/") { return (200, "[" + (1...10).map { #"{"title":"X\#($0)","video_id":"x\#($0)","duration":200}"# }.joined(separator: ",") + "]") }
            if p.contains("/track/") { return (200, #"{"title":"\#(last.uppercased())","video_id":"\#(last)","duration":200}"#) }
            if p.hasSuffix("/backrooms") { return (404, "{}") }
            return (200, "{}")
        }
    }
    func plays(_ r: Rig, _ id: String) -> Bool { r.player.current?.videoId == id && r.deck.currentID == id && r.player.isPlaying && r.deck.playing }
    func silent(_ r: Rig, _ what: String, line: UInt = #line) { XCTAssertFalse(r.player.isPlaying, what, line: line); XCTAssertFalse(r.deck.playing, what, line: line) }
    func headphonesGo(to port: AVAudioSession.Port = .builtInSpeaker) {
        AVAudioSession.port = port
        NotificationCenter.default.post(name: AVAudioSession.routeChangeNotification, object: nil, userInfo: ["reason": UInt(2)])
    }
    func interrupt(_ type: UInt, resume: Bool = false) {
        NotificationCenter.default.post(name: AVAudioSession.interruptionNotification, object: nil, userInfo: ["type": type, "options": UInt(resume ? 1 : 0)])
    }
    override func setUp() async throws { AVAudioSession.port = .bluetoothA2DP; DownloadStore.shared.removeAll(); Self.asked = [] }
    override func tearDown() async throws { AVAudioSession.port = .speaker }

    // Listen Along

    func follow(_ r: Rig) async {
        r.link.start(session: r.session, player: r.player)
        r.link.open(URL(string: "tapedeck://listen-along?origin=https://thebackrooms.app&host=alice&token=secret")!)
        r.link.answerLink(yes: true)
        Friend.plays(a, at: 5)
        await until("A and Autoplay's songs") { plays(r, a) && r.queue.tracks.count == 11 }
        r.deck.tick(6)
        await rest()
        XCTAssertEqual(r.link.following, "alice")
    }

    func testTheMusicStaysOffWhenItWasStoppedHere() async throws {
        server()
        let stops: [(String, (Rig) -> Void)] = [
            ("Pause", { $0.player.pause() }), ("headphones", { _ in self.headphonesGo() }), ("both", { $0.player.pause(); self.headphonesGo() }),
        ]
        for (what, stop) in stops {
            for next in [a, b] {
                for atOnce in [true, false] {   // the friend's update can come before the pause was looked at
                    let r = try rig()
                    await follow(r)
                    stop(r)
                    if !atOnce { await rest() }
                    Friend.plays(next, at: 30)
                    await rest()
                    silent(r, "\(what), then the friend's update for \(next)")
                    XCTAssertNil(r.link.following, what); XCTAssertEqual(r.player.current?.videoId, a, what)
                    r.player.resume()
                    XCTAssertTrue(plays(r, a), what); XCTAssertEqual(r.deck.queuedID, "x1", "\(what): Autoplay is back")
                }
            }
        }
    }

    func testTheSleepTimerAndHeadphonesBetweenTwoSongsEndIt() async throws {
        server()
        let r = try rig()
        await follow(r)
        let model = NowPlayingModel(player: r.player)
        model.setSleep(.endOfSong)
        r.deck.tick(199); r.deck.finish()
        await until("the timer") { model.sleep == nil }
        Friend.plays(b, at: 1)
        await rest()
        silent(r, "sleep timer"); XCTAssertNil(r.link.following)
        let s = try rig()
        await follow(s)
        s.deck.tick(199); s.deck.finish()
        await rest()
        XCTAssertEqual(s.link.following, "alice", "it waits for the friend's next song")
        headphonesGo()
        Friend.plays(b, at: 1)
        await rest()
        silent(s, "headphones between two songs"); XCTAssertNil(s.link.following)
    }

    func testTheFriendsOwnPauseAndPlayStillGoThrough() async throws {
        server()
        let r = try rig()
        await follow(r)
        for _ in 1...2 {
            Friend.plays(a, at: 10, paused: true)
            await until("paused with the friend") { !r.player.isPlaying }
            await rest()
            Friend.plays(a, at: 10)
            await until("on again") { plays(r, a) }
        }
        r.deck.tick(11)
        Friend.plays(b, at: 1, paused: true)
        await until("B, paused") { r.player.current?.videoId == b && !r.player.isPlaying }
        await rest()
        Friend.plays(b, at: 1)
        await until("B") { plays(r, b) }
        await rest()
        XCTAssertEqual(r.link.following, "alice")
    }

    func testACallOnlyInterruptsIt() async throws {
        server()
        let r = try rig()
        await follow(r)
        interrupt(1); await rest(); silent(r, "during the call")
        interrupt(0, resume: true); await rest()
        XCTAssertTrue(plays(r, a)); XCTAssertEqual(r.link.following, "alice")
        Friend.plays(b, at: 1)
        await until("B") { plays(r, b) }
        XCTAssertEqual(r.link.following, "alice")
        // iOS says not to go on, or the headphones left during the call.
        for leave in [{ }, { self.headphonesGo() }] as [@MainActor () -> Void] {
            AVAudioSession.port = .bluetoothA2DP
            let s = try rig()
            await follow(s)
            interrupt(1); await rest()
            leave()
            interrupt(0, resume: AVAudioSession.port == .builtInSpeaker); await rest()
            Friend.plays(b, at: 1)
            await rest()
            silent(s, "after the call"); XCTAssertNil(s.link.following)
        }
    }

    func testStartRadioLeavesAndPlaysWhenItComes() async throws {
        server()
        let r = try rig()
        await follow(r)
        Browse.asked["r"] = nil
        NowPlayingPage(player: r.player, session: r.session).startRadio(from: "r")
        await until("asked") { Browse.asked["r"] != nil }
        Friend.plays(b, at: 1)
        await rest()
        XCTAssertNil(r.link.following); XCTAssertTrue(plays(r, a))
        Browse.asked["r"]!.resume(returning: [song("r1")])
        await until("the radio") { plays(r, "r1") }
    }

    func testALinksSongStillWaitsForItsAnswerAndGivesWayToAPause() async throws {
        server()
        for (what, act, starts) in [("nothing", { _ in }, true), ("a pause", { $0.player.pause() }, false),
                                    ("a call", { _ in self.interrupt(1) }, false)] as [(String, @MainActor (Rig) -> Void, Bool)] {
            let r = try rig()
            r.player.play([song("p"), song("q")], at: 0, client: r.client)
            r.link.start(session: r.session, player: r.player)
            r.link.open(URL(string: "tapedeck://play/\(a)?t=10")!)
            r.link.answerLink(yes: true)
            act(r)
            await rest()
            XCTAssertEqual(r.player.current?.videoId, starts ? a : "p", what); XCTAssertEqual(r.player.isPlaying, starts, what)
        }
    }

    // A call

    func testHeadphonesThatLeaveDuringACallKeepTheMusicOff() async throws {
        server()
        for (what, ports, goesOn) in [("put away", [.builtInReceiver], false), ("the car, then the speaker", [.bluetoothHFP, .builtInSpeaker], false),
                                      ("kept in", [.bluetoothHFP], true), ("nothing changes", [], true)] as [(String, [AVAudioSession.Port], Bool)] {
            AVAudioSession.port = .bluetoothA2DP
            let r = try rig()
            r.player.play(["a", "b", "c", "d"].map { song($0) }, at: 0, client: r.client)
            interrupt(1)
            for p in ports { headphonesGo(to: p) }
            silent(r, "\(what): during the call")
            interrupt(0, resume: true)
            XCTAssertEqual(r.player.isPlaying, goesOn, what); XCTAssertEqual(r.deck.playing, goesOn, what)
            r.player.resume()
            XCTAssertTrue(plays(r, "a"), what)
        }
    }

    // A song the server refuses

    func testARefusedSongIsPassedWithoutASilence() async throws {
        server(refuses: ["b"])
        for order in [FakeDeck.Order.failureFirst, .moveFirst] {
            Self.asked = []
            let r = try rig()
            r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
            r.deck.onFailed?("b")
            r.deck.tick(1)
            await rest()
            XCTAssertNil(r.player.notice); XCTAssertTrue(plays(r, "a"))
            r.deck.tick(199); r.deck.finish()
            XCTAssertTrue(plays(r, "b"), "it is tried again at its turn")
            r.deck.breakCurrent(order)
            XCTAssertTrue(plays(r, "c"), "the next song starts at once, \(order)")
            XCTAssertEqual(r.player.notice, "Skipped “B”. YouTube refused the audio."); XCTAssertEqual(r.deck.queuedID, "d")
            await rest()
            XCTAssertEqual(Self.asked, ["b"], "asked once"); XCTAssertTrue(plays(r, "c"))
            r.deck.tick(1)
            XCTAssertEqual(r.outbox.pending.map { "\($0.event.rawValue) \($0.track.videoId!)" }, ["play a", "finish a", "play c"])
        }
    }

    func testWhatWasSaidAboutAQueuedSongIsUsedOnce() async throws {
        // It plays at its turn after all, and breaks later: asked anew, and loaded again where it stood.
        server(refuses: ["b"])
        let r = try rig()
        r.player.play(["a", "b"].map { song($0) }, at: 0, client: r.client)
        r.queue.setAutoplay(false)
        r.deck.onFailed?("b"); r.deck.tick(1)
        await rest()
        r.deck.tick(199); r.deck.finish()
        server()
        r.deck.tick(60)
        r.deck.onFailed?("b")
        await until("loaded again") { r.deck.made.filter { $0 == "b" }.count == 3 }
        XCTAssertNil(r.player.notice); XCTAssertEqual(r.deck.time, 60); XCTAssertTrue(plays(r, "b"))
        // The last song: it stops with the reason, and Play asks again.
        server(refuses: ["b"])
        let s = try rig()
        s.queue.setAutoplay(false)
        s.player.play(["a", "b"].map { song($0) }, at: 0, client: s.client)
        s.deck.onFailed?("b"); s.deck.tick(1)
        await rest()
        s.deck.tick(199); s.deck.finish(); s.deck.breakCurrent()
        silent(s, "the last song"); XCTAssertEqual(s.player.notice, "Couldn't play “B”. YouTube refused the audio.")
        server(gone: true)
        s.player.resume(); s.deck.breakCurrent()
        await until("stopped again") { !s.player.isPlaying }
        XCTAssertEqual(s.player.notice, "Couldn't play “B”. Can't reach the server.")
    }

    func testRefusedSongsStopAfterThree() async throws {
        server(refuses: ["a", "b", "c", "d", "e"])
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e", "f"].map { song($0) }, at: 0, client: r.client)
        for id in ["a", "b", "c", "d"] {
            await until("load \(id)") { r.deck.currentID == id && r.player.current?.videoId == id }
            r.deck.breakCurrent()
        }
        await until("stop") { !r.player.isPlaying }
        XCTAssertEqual(r.player.current?.videoId, "d"); XCTAssertEqual(r.player.notice, "Couldn't play “D”. YouTube refused the audio.")
    }

    // No connection

    func testWithoutTheServerTheSongAndItsPlaceStay() async throws {
        for dead in [false, true] {
            server(gone: !dead, dead: dead)
            let r = try rig()
            r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
            r.deck.breakCurrent()
            await until("stop") { !r.player.isPlaying }
            await rest()
            XCTAssertEqual(r.player.current?.videoId, "a"); XCTAssertEqual(r.player.notice, "Couldn't play “A”. Can't reach the server.")
            silent(r, "stopped")
            server()
            r.player.toggle()
            XCTAssertTrue(plays(r, "a")); XCTAssertEqual(r.deck.queuedID, "b")
            r.deck.tick(60)
            server(gone: !dead, dead: dead)
            r.deck.onFailed?("a")
            await until("stop") { !r.player.isPlaying }
            server()
            r.player.toggle()
            XCTAssertTrue(plays(r, "a")); XCTAssertEqual(r.deck.time, 60)
        }
    }

    func testASlowSongIsStillSkipped() async throws {
        server(hangs: true)
        let r = try rig()
        r.player.play(["a", "b", "c", "d", "e"].map { song($0) }, at: 0, client: r.client)
        r.deck.breakCurrent()
        await until("skip") { r.player.current?.videoId == "b" }
        XCTAssertEqual(r.player.notice, "Skipped “A”. The server didn't start the stream in time."); XCTAssertTrue(plays(r, "b"))
    }

    func testAPausedSongStaysWhenItCantLoad() async throws {
        server(gone: true)
        let r = try rig()
        r.player.play(["a", "b", "c", "d"].map { song($0) }, at: 0, client: r.client)
        r.deck.tick(80)
        r.player.pause()
        r.deck.onFailed?("a")
        await rest()
        XCTAssertEqual(r.player.current?.videoId, "a"); XCTAssertNil(r.player.notice); XCTAssertEqual(r.deck.made.last, "b", "nothing else is loaded")
        server()
        r.player.resume()
        XCTAssertTrue(plays(r, "a")); XCTAssertEqual(r.deck.time, 80)
        // Paused while the app still asks.
        server(refuses: ["a"])
        r.deck.onFailed?("a"); r.player.pause()
        await rest()
        XCTAssertEqual(r.player.current?.videoId, "a"); silent(r, "paused"); XCTAssertNil(r.player.notice)
    }

    func testTheNextSongOnThePhoneFollows() async throws {
        server()
        let r = try rig()
        for id in ["d", "f"] { DownloadStore.shared.download([song(id)], client: r.client); DownloadStore.shared.downloader.land(id) }
        server(gone: true)
        r.player.play(["a", "b", "c", "d", "e", "f"].map { song($0) }, at: 0, client: r.client)
        r.deck.breakCurrent()
        await until("D") { plays(r, "d") }
        XCTAssertEqual(r.player.notice, "Can't reach the server. Playing “D”, which is on this iPhone.")
        r.deck.tick(3)
        r.deck.onFailed?("e")
        r.deck.tick(199); r.deck.finish()
        XCTAssertTrue(plays(r, "e")); r.deck.breakCurrent()
        await until("F") { plays(r, "f") }
        XCTAssertEqual(r.queue.tracks.count, 6)
        XCTAssertEqual(r.outbox.pending.map { "\($0.event.rawValue) \($0.track.videoId!)" }, ["play d", "finish d"])
    }

    func testAStreamThatNeverStartsIsLookedAtAfterTwentySeconds() async throws {
        server(dead: true)
        let r = try rig(), s = try rig(), t = try rig()
        for x in [r, s, t] { x.player.play(["a", "b", "c", "d"].map { song($0) }, at: 0, client: x.client) }
        s.player.pause()
        t.deck.tick(1)
        let u = try rig()   // no connection: its song may still start when the signal is back
        u.player.play(["nil", "b", "c", "d"].map { song($0) }, at: 0, client: u.client)
        await rest(21)
        silent(r, "dead address"); XCTAssertEqual(r.player.current?.videoId, "a"); XCTAssertEqual(r.player.notice, "Couldn't play “A”. Can't reach the server.")
        XCTAssertEqual(s.player.current?.videoId, "a"); XCTAssertNil(s.player.notice)
        XCTAssertTrue(plays(t, "a")); XCTAssertNil(t.player.notice)
        XCTAssertTrue(plays(u, "nil")); XCTAssertNil(u.player.notice)
    }
}
