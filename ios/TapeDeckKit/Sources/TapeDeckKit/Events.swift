import Foundation

/// What a listen did, as `POST api/events` names it (player/core/src/types.rs `Event`).
public enum PlayEvent: String, Codable, Sendable, CaseIterable {
    case play, finish, skip, like, unlike, dislike
}

/// Anything that can deliver one event to the server. `Client` is one; tests use fakes.
public protocol EventSender: Sendable {
    func event(_ track: Track, _ event: PlayEvent) async throws(ClientError)
    /// The same for one that had to wait: `at` is when it happened.
    func event(_ track: Track, _ event: PlayEvent, at: Date) async throws(ClientError)
}

extension EventSender {
    public func event(_ track: Track, _ event: PlayEvent, at: Date) async throws(ClientError) { try await self.event(track, event) }
}

extension Client: EventSender {
    /// The body is `{"track": <track>, "event": "play"}`, the track in the server's snake_case keys.
    /// The track's `job` is never sent (`Track.encode` leaves it out).
    public func event(_ track: Track, _ event: PlayEvent) async throws(ClientError) {
        struct Body: Encodable { let track: Track; let event: PlayEvent }
        let _: [String: Bool] = try await send(request("POST", "api/events", json: Body(track: track, event: event)))
    }

    /// With `at` in Unix seconds. An older server ignores it and takes the event as happening now.
    public func event(_ track: Track, _ event: PlayEvent, at: Date) async throws(ClientError) {
        struct Body: Encodable { let track: Track; let event: PlayEvent; let at: Double }
        let _: [String: Bool] = try await send(request("POST", "api/events", json: Body(track: track, event: event, at: at.timeIntervalSince1970)))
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

/// The hearts tapped on this phone since it opened, and the older ones that still wait to be sent, by video id. Every page asks
/// here: a page's own copy of a song keeps the `liked` it was loaded with.
public struct Hearts: Sendable {
    private var tapped: [String: Bool] = [:]

    public init() {}

    /// What an account tapped before the app was closed and the outbox still has to send. The last tap on a song counts.
    public init(waiting: [PendingEvent], account: String) {
        for e in waiting where e.account == account && [PlayEvent.like, .unlike, .dislike].contains(e.event) { set(e.track, e.event == .like) }
    }

    public func isLiked(_ track: Track) -> Bool {
        track.videoId.flatMap { tapped[$0] } ?? track.liked
    }

    public mutating func set(_ track: Track, _ liked: Bool) {
        if let id = track.videoId { tapped[id] = liked }
    }

    /// The hearts the server knows of: a list asked for now may be older than the ones still waiting to be sent.
    public func sent(waiting: [PendingEvent]) -> Hearts {
        var known = self
        for e in waiting { if let id = e.track.videoId { known.tapped[id] = nil } }
        return known
    }

    /// Songs the server just sent. What they say counts, since another device may have changed a like; not for a heart that
    /// changed after they were asked for (`asked`: what `sent` gave then).
    public mutating func hear(_ songs: [Track], asked: Hearts) {
        for t in songs {
            if let id = t.videoId, let was = asked.tapped[id], tapped[id] == was { tapped[id] = t.liked }
        }
    }
}

/// One event waiting to be sent, and the account it belongs to.
public struct PendingEvent: Codable, Equatable, Sendable {
    public var id: UUID
    public var track: Track
    public var event: PlayEvent
    /// Who listened. Files written before this field existed decode it as nil; those events can't be attributed and are dropped.
    public var account: String?
    /// When it happened. Files written before this field existed decode it as nil: nobody knows.
    public var at: Date?

    public init(id: UUID = UUID(), track: Track, event: PlayEvent, account: String?, at: Date? = nil) {
        self.id = id; self.track = track; self.event = event; self.account = account; self.at = at
    }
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

    /// A file that can't be read as events is moved aside (`events.json.bad-<date>` in the same folder), not overwritten by
    /// the next save, so nothing in it is lost without a trace.
    public func load() -> [PendingEvent] {
        guard let d = try? Data(contentsOf: url) else { return [] }
        if let events = try? JSONDecoder().decode([PendingEvent].self, from: d) { return events }
        let stamp = ISO8601DateFormatter().string(from: Date()).replacingOccurrences(of: ":", with: "-")
        let aside = url.deletingLastPathComponent().appendingPathComponent("\(url.lastPathComponent).bad-\(stamp)-\(UUID().uuidString.prefix(8))")
        try? FileManager.default.moveItem(at: url, to: aside)
        return []
    }

    public func save(_ events: [PendingEvent]) {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? JSONEncoder().encode(events).write(to: url, options: .atomic)
    }
}

/// Sends play events in the order they happened, each once, each under the account that made it.
///
/// `append` is synchronous, so events appended from one thread keep their order; `flush` sends. Only the current account's
/// events are sent; another account's wait, in order, until that account signs in again. An event that can't be sent now
/// (offline, a 5xx, 408 or 429) stays at the front and waits for the next `flush`; one the server refuses for good (any other
/// 4xx) is dropped so it can't block the rest; a 401 stops sending until the user signs in again.
public final class Outbox: @unchecked Sendable {
    public enum Stop: Equatable, Sendable {
        /// Everything for the current account was sent.
        case empty
        /// Can't reach the server, or it failed: try again later.
        case offline(ClientError)
        /// Signed out (a 401, or no sender): nothing more is sent until a new sign-in.
        case unauthorized
        /// Another flush was already sending.
        case busy
    }

    // Everything below is guarded by `lock`, which is never held across an `await`.
    private let lock = NSLock()
    private let store: OutboxStore
    private let now: @Sendable () -> Date
    private var queue: [PendingEvent]
    private var account: String?
    private var sender: EventSender?
    private var flushing = false
    /// When the server last answered an event that went without a time, by account. It keeps that one under the time it
    /// arrived, so nothing sent after it may name an earlier time.
    private var untimed: [String?: Date] = [:]

    public init(store: OutboxStore, account: String? = nil, sender: EventSender? = nil, now: @escaping @Sendable () -> Date = { Date() }) {
        self.store = store
        self.now = now
        self.account = account
        self.sender = sender
        let loaded = store.load()
        queue = loaded.filter { $0.account != nil }
        if queue.count != loaded.count { store.save(queue) }
    }

    public var pending: [PendingEvent] { lock.withLock { queue } }

    /// Who is signed in, and how to reach the server as them. nil sender: signed out (events are still kept).
    public func setAccount(_ account: String?, sender: EventSender?) {
        lock.withLock { self.account = account; self.sender = sender }
    }

    /// Keep the event under the current account. Nothing is kept when no one is signed in, and never anything about a book.
    public func append(_ track: Track, _ event: PlayEvent) {
        guard track.book == nil else { return }   // what someone hears in a book is nobody's to know
        lock.withLock {
            guard let account else { return }
            queue.append(PendingEvent(track: track, event: event, account: account, at: now()))
            store.save(queue)
        }
    }

    /// Sends a like, unlike or dislike straight away and throws when it can't, for a page that then takes it back. While an
    /// older one of the same song waits here, it waits behind that one instead: the server goes by the last one it hears.
    public func send(_ track: Track, _ event: PlayEvent, through sender: EventSender) async throws(ClientError) {
        let (who, older) = lock.withLock { (account, !opinions(on: track, by: account).isEmpty) }
        guard !older else {
            append(track, event)
            await flush()
            return
        }
        try await sender.event(track, event)
        // The server keeps it under the time it arrived, so one tapped meanwhile that still waits may not name an earlier time.
        lock.withLock {
            let newer = opinions(on: track, by: who)
            if newer.isEmpty { return }
            for i in newer { queue[i].at = now() }
            store.save(queue)
        }
    }

    /// Where an account's likes, unlikes and dislikes of a song wait in `queue`. Called with the lock held.
    private func opinions(on track: Track, by account: String?) -> [Int] {
        queue.indices.filter {
            let e = queue[$0]
            return e.account == account && e.track.videoId == track.videoId && [PlayEvent.like, .unlike, .dislike].contains(e.event)
        }
    }

    /// Whether an event that failed this way may be accepted on a later try. Any other 4xx never will.
    static func retries(_ e: ClientError) -> Bool {
        switch e {
        case .network, .badAddress: true
        case .status(let s): !(400...499).contains(s) || s == 408 || s == 429
        case .unauthorized, .notFound, .rejected, .decode: false
        }
    }

    @discardableResult
    public func flush() async -> Stop {
        let started: Bool = lock.withLock {
            if flushing { return false }
            flushing = true
            return true
        }
        guard started else { return .busy }
        enum Step { case send(PendingEvent, EventSender, at: Date?), done, signedOut }
        while true {
            // Pick the head and the sender together, so an account switch mid-flush can't send one account's event as another.
            let step: Step = lock.withLock {
                // `self.`: a local `sender` is declared below in this scope, and older compilers bind the name to it.
                guard let sender = self.sender, let account = self.account else { flushing = false; return .signedOut }
                guard let head = queue.first(where: { $0.account == account }) else { flushing = false; return .done }
                // Only one that waited says when it happened. For the others the server's own clock is better than this phone's.
                let at = head.at.map { max($0, untimed[account] ?? $0) }
                return .send(head, sender, at: at.flatMap { now().timeIntervalSince($0) > 10 ? $0 : nil })
            }
            let head: PendingEvent, sender: EventSender, at: Date?
            switch step {
            case .done: return .empty
            case .signedOut: return .unauthorized
            case .send(let h, let s, let t): head = h; sender = s; at = t
            }
            do {
                if let at {
                    try await sender.event(head.track, head.event, at: at)
                } else {
                    try await sender.event(head.track, head.event)
                }
            } catch .unauthorized {
                lock.withLock { flushing = false }
                return .unauthorized
            } catch {
                if Self.retries(error) {
                    // Another account may have signed in while this one's server gave no answer: its events go out now.
                    let done: Bool = lock.withLock {
                        if account == head.account { flushing = false }
                        return !flushing
                    }
                    if done { return .offline(error) }
                    continue
                }
                // Refused for good (or taken with an odd answer): done with it.
            }
            lock.withLock {
                // Not for one an older version kept: the listens behind it can be from long ago, and do know when.
                if at == nil, head.at != nil { untimed[head.account] = now() }
                queue.removeAll { $0.id == head.id }
                store.save(queue)
            }
        }
    }
}
