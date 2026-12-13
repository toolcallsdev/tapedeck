import Foundation

/// What a listen did, as `POST api/events` names it (player/core/src/types.rs `Event`).
public enum PlayEvent: String, Codable, Sendable, CaseIterable {
    case play, finish, skip, like, unlike, dislike
}

/// Anything that can deliver one event to the server. `Client` is one; tests use fakes.
public protocol EventSender: Sendable {
    func event(_ track: Track, _ event: PlayEvent) async throws(ClientError)
}

extension Client: EventSender {
    /// The body is `{"track": <track>, "event": "play"}`, the track in the server's snake_case keys.
    /// The track's `job` is never sent (`Track.encode` leaves it out).
    public func event(_ track: Track, _ event: PlayEvent) async throws(ClientError) {
        struct Body: Encodable { let track: Track; let event: PlayEvent }
        let _: [String: Bool] = try await send(request("POST", "api/events", json: Body(track: track, event: event)))
    }

    /// What to play when the queue runs out. `exclude` = video ids already queued.
    public func autoplay(after videoId: String, exclude: [String], limit: Int = 10) async throws(ClientError) -> [Track] {
        try await send(request("GET", "api/autoplay/\(videoId)",
                               query: [("exclude", exclude.joined(separator: ",")), ("limit", String(limit))]))
    }

    /// Warm the server's stream cache for the next songs. Best effort: the answer and any failure are ignored.
    public func prefetch(_ videoIds: [String]) async {
        struct Body: Encodable { let videoIds: [String] }
        let _: Int? = try? await send(request("POST", "api/prefetch", json: Body(videoIds: videoIds)))
    }

    static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.keyEncodingStrategy = .convertToSnakeCase
        return e
    }()

    func request<B: Encodable>(_ method: String, _ path: String, json: B) -> URLRequest {
        var r = request(method, path)
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.httpBody = try? Self.encoder.encode(json)
        return r
    }
}

/// One event waiting to be sent.
public struct PendingEvent: Codable, Equatable, Sendable {
    public var id: UUID
    public var track: Track
    public var event: PlayEvent
}

/// Where the outbox keeps events that have not been sent yet.
public protocol OutboxStore: Sendable {
    func load() -> [PendingEvent]
    func save(_ events: [PendingEvent])
}

/// Kept in memory only (tests, previews).
public final class MemoryOutboxStore: OutboxStore, @unchecked Sendable {
    private let lock = NSLock()
    private var events: [PendingEvent]
    public init(_ events: [PendingEvent] = []) { self.events = events }
    public func load() -> [PendingEvent] { lock.withLock { events } }
    public func save(_ events: [PendingEvent]) { lock.withLock { self.events = events } }
}

/// A small JSON file, so events made offline survive the app being closed.
public struct FileOutboxStore: OutboxStore {
    public let url: URL
    public init(url: URL) { self.url = url }
    public func load() -> [PendingEvent] {
        guard let d = try? Data(contentsOf: url) else { return [] }
        return (try? JSONDecoder().decode([PendingEvent].self, from: d)) ?? []
    }
    public func save(_ events: [PendingEvent]) {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? JSONEncoder().encode(events).write(to: url, options: .atomic)
    }
}

/// Sends play events in the order they happened, each once. An event that can't be sent now (offline, server
/// down) stays at the front and waits for the next `flush`; one the server rejects (400) is dropped so it can't
/// block the rest; a 401 stops sending until the user signs in again.
public actor Outbox {
    public enum Stop: Equatable, Sendable {
        /// Everything was sent.
        case empty
        /// Can't reach the server, or it failed: try again later.
        case offline(ClientError)
        /// Signed out: nothing more is sent until `flush` after a new sign-in.
        case unauthorized
        /// Another flush was already sending.
        case busy
    }

    private let store: OutboxStore
    private var sender: EventSender
    private var queue: [PendingEvent]
    private var flushing = false

    public init(store: OutboxStore, sender: EventSender) {
        self.store = store
        self.sender = sender
        self.queue = store.load()
    }

    public var pending: [PendingEvent] { queue }

    /// After a new sign-in, send with the new token.
    public func setSender(_ s: EventSender) { sender = s }

    /// Keep the event, then try to send everything waiting.
    @discardableResult
    public func add(_ track: Track, _ event: PlayEvent) async -> Stop {
        queue.append(PendingEvent(id: UUID(), track: track, event: event))
        store.save(queue)
        return await flush()
    }

    @discardableResult
    public func flush() async -> Stop {
        if flushing { return .busy }
        flushing = true
        defer { flushing = false }
        while let head = queue.first {
            do {
                try await sender.event(head.track, head.event)
            } catch .unauthorized {
                return .unauthorized
            } catch .rejected, .decode {
                // Rejected: it will never be accepted. Decode: the server took it but answered oddly. Either way, done.
            } catch {
                return .offline(error)
            }
            queue.removeAll { $0.id == head.id }
            store.save(queue)
        }
        return .empty
    }
}
