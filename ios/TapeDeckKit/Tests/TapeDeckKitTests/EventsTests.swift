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

final class OutboxTests: XCTestCase {
    func song(_ id: String) -> Track { Track(title: id.uppercased(), videoId: id) }

    func testOfflineEventsAreKeptThenSentInOrderOnce() async {
        let store = MemoryOutboxStore()
        let offline = FakeSender([.network("offline"), .network("offline"), .network("offline")])
        let box = Outbox(store: store, sender: offline)
        var stop = await box.add(song("a"), .play)
        XCTAssertEqual(stop, .offline(.network("offline")))
        await box.add(song("a"), .finish)
        await box.add(song("b"), .play)
        XCTAssertEqual(offline.sent, [])
        let kept = await box.pending
        XCTAssertEqual(kept.map(\.event), [.play, .finish, .play])
        XCTAssertEqual(store.load(), kept, "kept in the store, not only in memory")

        let online = FakeSender()
        await box.setSender(online)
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
        let first = Outbox(store: FileOutboxStore(url: url), sender: FakeSender([.network("x"), .network("x")]))
        await first.add(song("a"), .like)
        await first.add(song("b"), .dislike)

        let online = FakeSender()
        let second = Outbox(store: FileOutboxStore(url: url), sender: online)
        let reloaded = await second.pending
        XCTAssertEqual(reloaded.map(\.track.videoId), ["a", "b"])
        await second.flush()
        XCTAssertEqual(online.sent, ["like:a", "dislike:b"])
        XCTAssertEqual(FileOutboxStore(url: url).load(), [])
    }

    func test401StopsSendingAndKeepsEverything() async {
        let s = FakeSender([.unauthorized])
        let box = Outbox(store: MemoryOutboxStore(), sender: s)
        let first = await box.add(song("a"), .play)
        XCTAssertEqual(first, .unauthorized)
        s.answer([.unauthorized])
        let second = await box.add(song("b"), .play)
        XCTAssertEqual(second, .unauthorized)
        XCTAssertEqual(s.tried, ["play:a", "play:a"], "after a 401 nothing behind it is tried")
        let left = await box.pending
        XCTAssertEqual(left.map(\.track.videoId), ["a", "b"])

        // Signed in again: everything goes, in order.
        let again = await box.flush()
        XCTAssertEqual(again, .empty)
        XCTAssertEqual(s.sent, ["play:a", "play:b"])
    }

    func testAServerRejectionDropsThatEventAndSendsTheRest() async {
        let s = FakeSender([.network("x"), .network("x")])
        let store = MemoryOutboxStore()
        let box = Outbox(store: store, sender: s)
        await box.add(song("bad"), .play)
        await box.add(song("ok"), .play)
        s.answer([.rejected("track must be an object")])
        let stop = await box.flush()
        XCTAssertEqual(stop, .empty)
        XCTAssertEqual(s.sent, ["play:ok"])
        XCTAssertEqual(store.load(), [])
    }

    func testTwoFlushesAtOnceStillSendEachOnce() async {
        let s = FakeSender([.network("x"), .network("x"), .network("x")])
        let box = Outbox(store: MemoryOutboxStore(), sender: s)
        for id in ["a", "b", "c"] { await box.add(song(id), .play) }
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
        let box = Outbox(store: MemoryOutboxStore(), sender: client)
        await box.add(song("a"), .play)
        await box.add(song("b"), .finish)
        let events = StubProtocol.seen.compactMap { r in
            (try? JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: Any])?["event"] as? String
        }
        XCTAssertEqual(events, ["play", "finish"])
        let left = await box.pending
        XCTAssertTrue(left.isEmpty)
    }
}
