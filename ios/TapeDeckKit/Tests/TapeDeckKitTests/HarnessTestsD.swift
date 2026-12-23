import Foundation
import XCTest
@testable import TapeDeckKit

@MainActor final class HarnessDTests: XCTestCase {
    struct Rig { let player: Player; let deck: FakeDeck; let outbox: Outbox; let client: Client; let queue: QueueController; let session: Session; let link: BackroomsLink }
    func rig() throws -> Rig {
        let deck = FakeDeck(), outbox = Outbox(store: MemoryOutboxStore(), account: "maya"), defaults = UserDefaults(suiteName: UUID().uuidString)!
        let queue = QueueController(outbox: outbox, defaults: defaults)
        let player = Player(queue: queue, music: MusicEngine(decks: [deck, FakeDeck()], scheduleFadeTimer: false),
                            cache: StreamCache(root: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)), defaults: defaults)
        let client = try Client(address: "http://h:4540", token: "t", session: harnessSession)
        return Rig(player: player, deck: deck, outbox: outbox, client: client, queue: queue, session: Session(client: client), link: BackroomsLink())
    }
    func song(_ id: String, _ length: Int? = nil) -> Track { Track(title: id.uppercased(), duration: length, videoId: id) }
    func until(_ what: String, line: UInt = #line, _ done: () -> Bool) async {
        for _ in 0..<150 { if done() { return }; try? await Task.sleep(nanoseconds: 20_000_000) }
        XCTFail("never: \(what)", line: line)
    }
    func rest(_ seconds: Double = 0.4) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9)) }
    nonisolated(unsafe) static var tracks = 0
    /// Every song is 215 s long, says /api/track. Autoplay takes 0.8 s.
    func server(autoplayFails: Bool = false, lengths: Bool = true) {
        HarnessProtocol.answer = { p in
            if p.contains("/stream/") { return (206, "ab") }
            if p.contains("/autoplay/") {
                if autoplayFails { return (500, "{}") }
                Thread.sleep(forTimeInterval: 0.8)
                return (200, #"[{"title":"X1","video_id":"x1","duration":200}]"#)
            }
            if p.contains("/track/") {
                Self.tracks += 1
                if !lengths { return (500, "{}") }
                let id = p.split(separator: "/").last!; return (200, #"{"title":"T","video_id":"\#(id)","duration":215}"#)
            }
            if p.contains("/playlist/") { return (200, #"{"tracks":[{"title":"P","video_id":"ppp"},{"title":"Q","video_id":"qqq","duration":100}]}"#) }
            if p.hasSuffix("/backrooms") { return (404, "{}") }
            return (200, "{}")
        }
    }
    func offline() { HarnessProtocol.answer = { _ in nil } }
    var store: DownloadStore { DownloadStore.shared }
    func length(_ id: String) -> Int? { store.index.entry(id)?.track.duration }

    override func setUp() async throws { DownloadStore.shared.removeAll() }

    func testADownloadedSongEndsOnTimeOffline() async throws {
        server()
        let r = try rig()
        await store.download(song("aaa"), client: r.client)
        await store.download(Track(title: "Mix", playlistId: "PL1", kind: .playlist), client: r.client)
        XCTAssertEqual(store.state(of: "aaa"), .waiting)
        for id in ["aaa", "ppp", "qqq"] { XCTAssertTrue(store.downloader.started.contains(id)); store.downloader.land(id) }
        await until("the lengths") { length("aaa") == 215 && length("ppp") == 215 }
        XCTAssertEqual(length("qqq"), 100); XCTAssertEqual(store.state(of: "aaa"), .done)
        XCTAssertEqual(store.folder.loadIndex().entry("aaa")?.track.duration, 215, "kept for the next launch")
        offline()
        r.player.play(store.index.done.map(\.track), at: 0, client: r.client)
        XCTAssertEqual(r.deck.items.map(\.end), store.index.done.prefix(2).map { $0.track.duration.map { Double($0) + 0.25 } })
        // The same songs from a page that lists them without a length.
        r.player.play([song("aaa"), song("ppp")], at: 0, client: r.client)
        await until("ends at its length") { r.deck.items.map(\.end) == [215.25, 215.25] }
        XCTAssertEqual(r.player.duration, 215)
    }

    func testAnOlderDownloadLearnsItsLengthWhenItPlaysOnline() async throws {
        server(lengths: false)
        let r = try rig()
        await store.download(song("aaa"), client: r.client); store.downloader.land("aaa")
        await rest()
        XCTAssertNil(length("aaa")); XCTAssertEqual(store.state(of: "aaa"), .done, "a failed lookup does not stop the download")
        server()
        r.player.play([song("aaa")], at: 0, client: r.client)
        await until("kept") { length("aaa") == 215 }
        XCTAssertEqual(store.folder.loadIndex().entry("aaa")?.track.duration, 215)
    }

    func testABrokenDownloadWithASongBehindItStreamsInstead() async throws {
        server()
        let r = try rig()
        store.download([song("aaa", 200)], client: r.client); store.downloader.land("aaa")
        r.player.play([song("aaa", 200), song("b", 200), song("c", 200), song("d", 200)], at: 0, client: r.client)
        XCTAssertNotNil(store.file(for: "aaa"))
        r.deck.breakCurrent()
        XCTAssertNil(store.file(for: "aaa"))
        XCTAssertEqual(r.deck.currentID, "aaa"); XCTAssertEqual(r.player.current?.videoId, "aaa"); XCTAssertTrue(r.deck.playing)
    }

    func testDraggingAHeldSongToItsEndIsNoFinish() async throws {
        server()
        let r = try rig()
        r.player.play([song("a", 200), song("b", 200)], at: 0, client: r.client)
        r.player.pause()
        r.player.seek(to: 195); r.deck.tick(195)
        XCTAssertFalse(r.outbox.pending.contains { $0.event == .finish })
        r.player.resume(); r.deck.tick(196)
        XCTAssertEqual(r.outbox.pending.filter { $0.event == .finish }.count, 1)
    }

    /// The queue has ended and waits for Autoplay's answer.
    func waiting() async throws -> Rig {
        server(autoplayFails: true)
        let r = try rig()
        r.player.play([song("a", 200)], at: 0, client: r.client)
        await until("the first request failed") { !r.queue.state.isFetching }
        server()
        r.deck.tick(1); r.deck.tick(199.9); r.deck.finish()
        XCTAssertFalse(r.player.isPlaying)
        return r
    }
    func post(_ name: Notification.Name, _ info: [String: UInt]) { NotificationCenter.default.post(name: name, object: nil, userInfo: info) }

    func testNothingStartsAfterACallOrPulledHeadphonesWhileTheQueueWaits() async throws {
        for (what, silent, act) in [
            ("unplugged", true, { self.post(AVAudioSession.routeChangeNotification, ["reason": 2]) }),
            ("a call", true, { self.post(AVAudioSession.interruptionNotification, ["type": 1, "options": 0]) }),
            ("another route change", false, { self.post(AVAudioSession.routeChangeNotification, ["reason": 0]) }),
        ] as [(String, Bool, @MainActor () -> Void)] {
            let r = try await waiting()
            act()
            await until("\(what): the pick") { r.queue.tracks.count == 2 }
            await rest()
            XCTAssertEqual(r.player.isPlaying, !silent, what)
            XCTAssertEqual(r.player.current?.videoId, silent ? "a" : "x1", what)
        }
    }

    func testListenAlongIsANewerChoiceThanARadio() async throws {
        server()
        let r = try rig(), a = "aaaaaaaaaaa"
        r.player.play([song("p", 200), song("q", 200)], at: 0, client: r.client)
        r.link.start(session: r.session, player: r.player)
        Browse.asked["r"] = nil
        NowPlayingPage(player: r.player, session: r.session).startRadio(from: "r")
        await until("asked") { Browse.asked["r"] != nil }
        r.link.open(URL(string: "tapedeck://listen-along?origin=https://thebackrooms.app&host=alice&token=secret")!)
        r.link.answerLink(yes: true)
        Browse.asked["r"]!.resume(returning: [song("r1", 200)])
        await rest()
        XCTAssertEqual(r.link.following, "alice"); XCTAssertEqual(r.player.current?.videoId, "p", "it plays on until the friend's song is there")
        Friend.plays(a, at: 5)
        await until("the friend's song") { r.player.current?.videoId == a }
        XCTAssertEqual(r.link.following, "alice")
    }
}
