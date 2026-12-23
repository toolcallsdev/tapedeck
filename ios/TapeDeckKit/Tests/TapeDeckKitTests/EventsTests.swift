import Foundation
import XCTest
@testable import TapeDeckKit

final class EventClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testEventPostsTrackInSnakeCaseWithoutTheJob() async throws {
        StubProtocol.answer = (200, #"{"ok":true}"#)
        let t = Track(title: "Song", artists: ["Band"], videoId: "abcdefghijk", albumId: "MPRE1", owned: true, job: 42)
        try await client.event(t, .skip)
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/events")
        XCTAssertEqual(r.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        let body = try XCTUnwrap(JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: Any])
        XCTAssertEqual(body["event"] as? String, "skip")
        let track = try XCTUnwrap(body["track"] as? [String: Any])
        XCTAssertEqual(track["video_id"] as? String, "abcdefghijk")
        XCTAssertEqual(track["album_id"] as? String, "MPRE1")
        XCTAssertEqual(track["title"] as? String, "Song")
        XCTAssertEqual(track["artists"] as? [String], ["Band"])
        XCTAssertNil(track["job"], "the job field must never be sent")
        XCTAssertNil(track["videoId"])
    }

    func testEveryEventNameMatchesTheServer() {
        XCTAssertEqual(PlayEvent.allCases.map(\.rawValue), ["play", "finish", "skip", "like", "unlike", "dislike"])
    }

    func testAutoplayAsksAfterTheLastSongExcludingTheQueue() async throws {
        // A recorded list of songs, sent back exactly as the server wrote it.
        let here = URL(fileURLWithPath: #filePath)
        let repo = (0..<5).reduce(here) { u, _ in u.deletingLastPathComponent() }
        let raw = try String(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/library_public.json"), encoding: .utf8)
        let expected = try fixture("library_public.json", as: [Track].self)
        XCTAssertFalse(expected.isEmpty)
        StubProtocol.answer = (200, raw)
        let got = try await client.autoplay(after: "abcdefghijk", exclude: ["x1", "x2"])
        XCTAssertEqual(got, expected)
        let u = try XCTUnwrap(StubProtocol.seen.first?.url)
        XCTAssertEqual(u.path, "/api/autoplay/abcdefghijk")
        XCTAssertEqual(u.query, "exclude=x1%2Cx2&limit=10")
    }

    func testAutoplaySignedOutIsUnauthorized() async {
        StubProtocol.answer = (401, "{}")
        do { _ = try await client.autoplay(after: "a", exclude: []); XCTFail() }
        catch { XCTAssertEqual(error, .unauthorized) }
    }
}

/// Answers each send from a script (nil = success), and records what it tried and what got through.
final class FakeSender: EventSender, @unchecked Sendable {
    private let lock = NSLock()
    private var script: [ClientError?]
    private var _sent: [String] = []
    private var _tried: [String] = []
    /// When set, each send waits this long first (to overlap two flushes).
    var delay: UInt64 = 0

    init(_ script: [ClientError?] = []) { self.script = script }
    var sent: [String] { lock.withLock { _sent } }
    var tried: [String] { lock.withLock { _tried } }
    func answer(_ more: [ClientError?]) { lock.withLock { script = more } }

    func event(_ track: Track, _ event: PlayEvent) async throws(ClientError) {
        if delay > 0 { try? await Task.sleep(nanoseconds: delay) }
        let key = "\(event.rawValue):\(track.videoId ?? "")"
        let r: ClientError? = lock.withLock {
            _tried.append(key)
            let r = script.isEmpty ? nil : script.removeFirst()
            if r == nil { _sent.append(key) }
            return r
        }
        if let r { throw r }
    }
}

/// A server that never answers; `meanwhile` happens before the send gives up.
struct GoneSender: EventSender {
    let meanwhile: @Sendable () -> Void
    func event(_ track: Track, _ event: PlayEvent) async throws(ClientError) {
        meanwhile()
        throw .network("timed out")
    }
}

final class OutboxTests: XCTestCase {
    func song(_ id: String) -> Track { Track(title: id.uppercased(), videoId: id) }
    func makeBox(_ sender: EventSender, store: OutboxStore = MemoryOutboxStore(), account: String = "me") -> Outbox {
        Outbox(store: store, account: account, sender: sender)
    }

    func testOfflineEventsAreKeptThenSentInOrderOnce() async {
        let store = MemoryOutboxStore()
        let offline = FakeSender([.network("offline"), .network("offline"), .network("offline")])
        let box = makeBox(offline, store: store)
        box.append(song("a"), .play)
        var stop = await box.flush()
        XCTAssertEqual(stop, .offline(.network("offline")))
        box.append(song("a"), .finish)
        await box.flush()
        box.append(song("b"), .play)
        await box.flush()
        XCTAssertEqual(offline.sent, [])
        let kept = box.pending
        XCTAssertEqual(kept.map(\.event), [.play, .finish, .play])
        XCTAssertEqual(store.load(), kept, "kept in the store, not only in memory")

        let online = FakeSender()
        box.setAccount("me", sender: online)
        stop = await box.flush()
        XCTAssertEqual(stop, .empty)
        XCTAssertEqual(online.sent, ["play:a", "finish:a", "play:b"])
        await box.flush()
        XCTAssertEqual(online.sent.count, 3, "each event is sent once")
        XCTAssertEqual(store.load(), [])
    }

    func testEventsSurviveARestartThroughTheFileStore() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("events.json")
        let first = makeBox(FakeSender([.network("x")]), store: FileOutboxStore(url: url))
        first.append(song("a"), .like)
        first.append(song("b"), .dislike)
        await first.flush()

        let online = FakeSender()
        let second = makeBox(online, store: FileOutboxStore(url: url))
        XCTAssertEqual(second.pending.map(\.track.videoId), ["a", "b"])
        await second.flush()
        XCTAssertEqual(online.sent, ["like:a", "dislike:b"])
        XCTAssertEqual(FileOutboxStore(url: url).load(), [])
    }

    func test401StopsSendingAndKeepsEverything() async {
        let s = FakeSender([.unauthorized])
        let box = makeBox(s)
        box.append(song("a"), .play)
        let first = await box.flush()
        XCTAssertEqual(first, .unauthorized)
        s.answer([.unauthorized])
        box.append(song("b"), .play)
        let second = await box.flush()
        XCTAssertEqual(second, .unauthorized)
        XCTAssertEqual(s.tried, ["play:a", "play:a"], "after a 401 nothing behind it is tried")
        XCTAssertEqual(box.pending.map(\.track.videoId), ["a", "b"])

        // Signed in again: everything goes, in order.
        let again = await box.flush()
        XCTAssertEqual(again, .empty)
        XCTAssertEqual(s.sent, ["play:a", "play:b"])
    }

    func testAServerRejectionDropsThatEventAndSendsTheRest() async {
        let s = FakeSender([.rejected("track must be an object")])
        let store = MemoryOutboxStore()
        let box = makeBox(s, store: store)
        box.append(song("bad"), .play)
        box.append(song("ok"), .play)
        let stop = await box.flush()
        XCTAssertEqual(stop, .empty)
        XCTAssertEqual(s.sent, ["play:ok"])
        XCTAssertEqual(store.load(), [])
    }

    func test403And404DropThatEventAndSendTheRest() async {
        let s = FakeSender([.status(403), .notFound, .status(409)])
        let box = makeBox(s)
        for id in ["forbidden", "gone", "conflict", "ok"] { box.append(song(id), .play) }
        let stop = await box.flush()
        XCTAssertEqual(stop, .empty, "a 4xx is final: it must not block the events behind it")
        XCTAssertEqual(s.tried, ["play:forbidden", "play:gone", "play:conflict", "play:ok"])
        XCTAssertEqual(s.sent, ["play:ok"])
        XCTAssertEqual(box.pending, [])
    }

    func test429And408And5xxAreRetriedLater() async {
        for failure in [ClientError.status(429), .status(408), .status(503)] {
            let s = FakeSender([failure])
            let box = makeBox(s)
            box.append(song("a"), .play)
            box.append(song("b"), .play)
            let stop = await box.flush()
            XCTAssertEqual(stop, .offline(failure))
            XCTAssertEqual(s.tried, ["play:a"], "\(failure): nothing behind it is tried yet")
            XCTAssertEqual(box.pending.map(\.track.videoId), ["a", "b"], "\(failure) keeps the event")
            let later = await box.flush()
            XCTAssertEqual(later, .empty)
            XCTAssertEqual(s.sent, ["play:a", "play:b"])
        }
    }

    func testEventsGoOutOnlyUnderTheAccountThatMadeThem() async {
        let alice = FakeSender([.network("x")])
        let store = MemoryOutboxStore()
        let box = Outbox(store: store, account: "alice", sender: alice)
        box.append(song("a1"), .play)
        box.append(song("a2"), .finish)
        await box.flush()   // offline: both kept

        let bob = FakeSender()
        box.setAccount("bob", sender: bob)
        box.append(song("b1"), .play)
        let stop = await box.flush()
        XCTAssertEqual(stop, .empty)
        XCTAssertEqual(bob.tried, ["play:b1"], "Alice's events must never go out as Bob")
        XCTAssertEqual(box.pending.map(\.track.videoId), ["a1", "a2"])
        XCTAssertEqual(box.pending.map(\.account), ["alice", "alice"])

        box.setAccount(nil, sender: nil)
        box.append(song("nobody"), .play)
        let signedOut = await box.flush()
        XCTAssertEqual(signedOut, .unauthorized)
        XCTAssertEqual(box.pending.count, 2, "nothing is kept when no one is signed in")

        let aliceAgain = FakeSender()
        box.setAccount("alice", sender: aliceAgain)
        await box.flush()
        XCTAssertEqual(aliceAgain.sent, ["play:a1", "finish:a2"], "in order, once Alice is back")
        XCTAssertEqual(store.load(), [])
    }

    func testSigningInDoesntWaitForTheLastAccountsServer() async {
        let bob = FakeSender()
        let box = Outbox(store: MemoryOutboxStore())
        let theirs = song("b1")
        box.setAccount("alice", sender: GoneSender {
            box.setAccount("bob", sender: bob)
            box.append(theirs, .play)
        })
        box.append(song("a1"), .play)
        let stop = await box.flush()
        XCTAssertEqual(stop, .empty)
        XCTAssertEqual(bob.sent, ["play:b1"], "Bob's events go out once Alice's server has given up")
        XCTAssertEqual(box.pending.map(\.track.videoId), ["a1"], "Alice's are kept")
    }

    func testAnOpinionNeverOvertakesAnOlderOneOfTheSameSong() async throws {
        let s = FakeSender([.network("offline")])
        let box = makeBox(s)
        box.append(song("a"), .like)
        await box.flush()   // offline: the like waits
        try await box.send(song("a"), .dislike, through: s)
        XCTAssertEqual(s.sent, ["like:a", "dislike:a"], "the server goes by the last one it hears")
        XCTAssertEqual(box.pending, [])

        // Nothing of this song waits: it goes at once, and the page hears that it wasn't saved.
        box.append(song("b"), .play)
        s.answer([.network("offline")])
        do { try await box.send(song("b"), .dislike, through: s); XCTFail("sent") }
        catch { XCTAssertEqual(error, .network("offline")) }
        XCTAssertEqual(box.pending.map(\.event), [.play])
    }

    func testAnOldFileWithoutAccountsStillLoads() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent("events.json")
        let old = #"[{"id":"9B1DEB4D-3B7D-4BAD-9BDD-2B0D7B3DCB6D","track":{"title":"A","artists":[],"videoId":"a","kind":"song","owned":false,"liked":false},"event":"play"}]"#
        try Data(old.utf8).write(to: url)
        let loaded = FileOutboxStore(url: url).load()
        XCTAssertEqual(loaded.count, 1)
        XCTAssertNil(loaded.first?.account)
        XCTAssertTrue(FileManager.default.fileExists(atPath: url.path), "a readable old file is not moved aside")
        // Nobody can say whose listen it was, so the outbox lets it go rather than send it as whoever signs in.
        let box = Outbox(store: FileOutboxStore(url: url), account: "me", sender: FakeSender())
        XCTAssertEqual(box.pending, [])
    }

    func testAppendsFromOneThreadKeepTheirOrder() async {
        let s = FakeSender()
        let box = makeBox(s)
        let events: [PlayEvent] = [.play, .finish, .skip]
        let expected = (0..<300).map { "\(events[$0 % 3].rawValue):s\($0)" }
        DispatchQueue.global().sync {
            for i in 0..<300 { box.append(song("s\(i)"), events[i % 3]) }
        }
        XCTAssertEqual(box.pending.map { "\($0.event.rawValue):\($0.track.videoId!)" }, expected)
        await box.flush()
        XCTAssertEqual(s.sent, expected)
    }

    func testAFileThatWontDecodeIsMovedAsideNotOverwritten() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("outbox-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent("events.json")
        try Data("not json".utf8).write(to: url)
        let store = FileOutboxStore(url: url)
        XCTAssertEqual(store.load(), [])
        let aside = try FileManager.default.contentsOfDirectory(atPath: dir.path).filter { $0.hasPrefix("events.json.bad-") }
        XCTAssertEqual(aside.count, 1)
        XCTAssertEqual(try String(contentsOf: dir.appendingPathComponent(aside[0]), encoding: .utf8), "not json")

        let e = PendingEvent(track: song("a"), event: .play, account: "me")
        store.save([e])
        XCTAssertEqual(store.load(), [e])
        XCTAssertEqual(try String(contentsOf: dir.appendingPathComponent(aside[0]), encoding: .utf8), "not json", "the bad file survives the next save")
    }

    func testTwoFlushesAtOnceStillSendEachOnce() async {
        let s = FakeSender()
        let box = makeBox(s)
        for id in ["a", "b", "c"] { box.append(song(id), .play) }
        s.delay = 20_000_000
        async let one = box.flush()
        async let two = box.flush()
        let stops = await [one, two]
        XCTAssertTrue(stops.contains(.busy))
        XCTAssertEqual(s.sent, ["play:a", "play:b", "play:c"])
    }

    func testOutboxSendsThroughTheRealClient() async throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        let client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"ok":true}"#)
        let box = makeBox(client)
        box.append(song("a"), .play)
        box.append(song("b"), .finish)
        await box.flush()
        let events = StubProtocol.seen.compactMap { r in
            (try? JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: Any])?["event"] as? String
        }
        XCTAssertEqual(events, ["play", "finish"])
        XCTAssertTrue(box.pending.isEmpty)
    }

    /// A song played on a flight says when that was. One that goes straight out leaves the time to the server's clock.
    func testAnEventThatWaitedSaysWhenItHappened() async throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        let client = try Client(address: "http://h:4540", token: "tok", session: URLSession(configuration: cfg))
        let flight = Date(timeIntervalSinceNow: -7200)
        let store = MemoryOutboxStore([PendingEvent(track: song("a"), event: .play, account: "me", at: flight),
                                       PendingEvent(track: song("b"), event: .play, account: "me")])
        let box = makeBox(client, store: store)
        box.append(song("c"), .play)
        let kept = try XCTUnwrap(box.pending.last?.at, "the time is kept with the event")
        XCTAssertLessThan(abs(kept.timeIntervalSinceNow), 5)
        StubProtocol.seen = []
        StubProtocol.answer = (200, #"{"ok":true}"#)
        await box.flush()
        let sent = StubProtocol.seen.compactMap { try? JSONSerialization.jsonObject(with: $0.httpBody ?? Data()) as? [String: Any] }
        XCTAssertEqual(sent.count, 3)
        XCTAssertEqual(try XCTUnwrap(sent[0]["at"] as? Double), flight.timeIntervalSince1970, accuracy: 0.01)
        XCTAssertNil(sent[1]["at"], "kept by an older version, which didn't write the time down")
        XCTAssertNil(sent[2]["at"])
    }

    /// A request that hangs reaches the server late, and the server takes the last of a like and an unlike by their times.
    func testAnEventBehindASlowOneIsNotSentAsEarlierThanIt() async {
        let server = SlowServer(), start = server.now
        let box = Outbox(store: MemoryOutboxStore(), account: "me", sender: server, now: { server.now })
        box.append(song("a"), .like)
        server.now += 3
        box.append(song("a"), .unlike)
        server.takes = [20, 0]
        await box.flush()
        XCTAssertEqual(server.heard.map(\.event), [.like, .unlike])
        XCTAssertEqual(server.heard.map { $0.at.timeIntervalSince(start) }, [23, 23])
    }

    /// The same when the one behind it gets through only later. Another account's events have nothing to do with it.
    func testAnEventLeftOverFromASlowFlushKeepsItsPlace() async {
        let server = SlowServer(), start = server.now
        let box = Outbox(store: MemoryOutboxStore(), account: "you", sender: server, now: { server.now })
        box.append(song("y"), .play)
        box.setAccount("me", sender: server)
        box.append(song("a"), .play)
        server.now += 3
        box.append(song("a"), .skip)
        server.takes = [20, nil]
        let stop = await box.flush()
        XCTAssertEqual(stop, .offline(.network("offline")))
        server.now += 3600
        await box.flush()
        box.setAccount("you", sender: server)
        await box.flush()
        XCTAssertEqual(server.heard.map(\.event), [.play, .skip, .play])
        XCTAssertEqual(server.heard.map { $0.at.timeIntervalSince(start) }, [23, 23, 0])
    }

    /// "Don't recommend this" goes straight out and hangs; the heart tapped meanwhile finds no connection and waits.
    func testAHeartTappedDuringASlowDislikeStillCountsAfterIt() async throws {
        let server = SlowServer(), start = server.now, a = song("a"), b = song("b")
        let box = Outbox(store: MemoryOutboxStore(), account: "me", sender: server, now: { server.now })
        server.takes = [20]
        server.meanwhile = {
            box.append(b, .like)
            box.append(a, .like)
        }
        try await box.send(a, .dislike, through: server)
        server.now += 3600
        await box.flush()
        XCTAssertEqual(server.heard.map(\.event), [.dislike, .like, .like])
        XCTAssertEqual(server.heard.map { $0.at.timeIntervalSince(start) }, [20, 0, 20], "another song keeps its own time")
    }
}

/// Keeps each event under the time it names, or else the time it arrives, on a clock the test moves.
private final class SlowServer: EventSender, @unchecked Sendable {
    var now = Date(timeIntervalSince1970: 1_800_000_000)
    /// How long each request takes, in seconds; nil: it fails. At once when there are no more.
    var takes: [TimeInterval?] = []
    /// Happens once, while the next request is on its way.
    var meanwhile: (() -> Void)?
    var heard: [(event: PlayEvent, at: Date)] = []

    func event(_ track: Track, _ event: PlayEvent) async throws(ClientError) { try hear(event, nil) }
    func event(_ track: Track, _ event: PlayEvent, at: Date) async throws(ClientError) { try hear(event, at) }

    private func hear(_ event: PlayEvent, _ at: Date?) throws(ClientError) {
        guard let seconds = takes.isEmpty ? 0 : takes.removeFirst() else { throw .network("offline") }
        meanwhile?()
        meanwhile = nil
        now += seconds
        heard.append((event, at ?? now))
    }
}

final class HeartsTests: XCTestCase {
    /// A page's copy of the song stays as it was loaded: the tap has to be known without it.
    func testATappedHeartHoldsOnEveryCopyOfTheSong() {
        let loaded = Track(title: "A", videoId: "a"), other = Track(title: "B", videoId: "b", liked: true)
        var hearts = Hearts()
        hearts.set(loaded, true)
        XCTAssertTrue(hearts.isLiked(loaded))
        hearts.set(loaded, false)
        XCTAssertFalse(hearts.isLiked(Track(title: "A", videoId: "a", liked: true)))
        XCTAssertTrue(hearts.isLiked(other), "never tapped: as it was loaded")
    }

    /// The song was liked here and unliked on the computer: the next list from the server says so.
    func testAFreshListSettlesAHeartUnlessTheTapIsNewer() {
        let song = Track(title: "A", videoId: "a"), fresh = Track(title: "A", videoId: "a", liked: false)
        var hearts = Hearts()
        hearts.set(song, true)
        let waiting = PendingEvent(track: song, event: .like, account: "me")
        hearts.hear([fresh], asked: hearts.sent(waiting: [waiting]))
        XCTAssertTrue(hearts.isLiked(song), "the server hadn't heard of the like when the list was asked for")

        let before = hearts.sent(waiting: [])
        hearts.set(song, false)
        hearts.hear([Track(title: "A", videoId: "a", liked: true)], asked: before)
        XCTAssertFalse(hearts.isLiked(song), "tapped after the list was asked for")

        hearts.set(song, true)
        hearts.hear([fresh], asked: hearts.sent(waiting: []))
        XCTAssertFalse(hearts.isLiked(song))
    }

    /// The app was closed while hearts still waited to be sent. The songs come back with the `liked` they were loaded with.
    func testHeartsThatStillWaitShowAsTappedAfterARestart() {
        let a = Track(title: "A", videoId: "a"), b = Track(title: "B", videoId: "b", liked: true)
        let c = Track(title: "C", videoId: "c"), d = Track(title: "D", videoId: "d", liked: true)
        let waiting = [PendingEvent(track: a, event: .unlike, account: "me"), PendingEvent(track: a, event: .like, account: "me"),
                       PendingEvent(track: b, event: .unlike, account: "me"), PendingEvent(track: d, event: .play, account: "me"),
                       PendingEvent(track: c, event: .like, account: "you")]
        var hearts = Hearts(waiting: waiting, account: "me")
        XCTAssertTrue(hearts.isLiked(a), "the last tap counts")
        XCTAssertFalse(hearts.isLiked(b))
        XCTAssertFalse(hearts.isLiked(c), "somebody else's like")
        XCTAssertTrue(hearts.isLiked(d), "only played: as it was loaded")

        // Home asks for its songs while they still wait, and once more after they were sent.
        hearts.hear([a, b], asked: hearts.sent(waiting: waiting))
        XCTAssertTrue(hearts.isLiked(a))
        XCTAssertFalse(hearts.isLiked(b))
        hearts.hear([a, b], asked: hearts.sent(waiting: []))
        XCTAssertFalse(hearts.isLiked(a), "taken back on another device since")
    }
}
