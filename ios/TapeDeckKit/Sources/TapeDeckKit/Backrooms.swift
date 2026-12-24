import Foundation

// Links from Backrooms, the Listen Along stream and what is worth reporting: the Mac app's
// `player/core/src/backrooms.rs`, with the same rules and the same tests.

/// A `tapedeck://` link, checked before anything acts on it.
public enum DeepLink: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    case play(id: String, seconds: Int)
    case pair(origin: String, code: String)
    case follow(origin: String, host: String, token: String)

    public static let backrooms = "https://thebackrooms.app"

    // Never print the link, the pairing code or the bearer.
    public var description: String { "DeepLink" }
    public var debugDescription: String { "DeepLink" }

    private static func alphanumeric(_ c: UInt8) -> Bool {
        (0x30...0x39).contains(c) || (0x41...0x5a).contains(c) || (0x61...0x7a).contains(c)
    }

    public static func videoId(_ id: String) -> Bool {
        id.utf8.count == 11 && id.utf8.allSatisfy { alphanumeric($0) || $0 == 0x2d || $0 == 0x5f }
    }

    /// The 12 letters and digits Backrooms shows under Connected Apps.
    public static func pairingCode(_ code: String) -> Bool {
        code.utf8.count == 12 && code.utf8.allSatisfy(alphanumeric)
    }

    /// A Backrooms username: 3 to 20 lowercase letters, digits or underscores.
    public static func username(_ name: String) -> Bool {
        (3...20).contains(name.utf8.count) && name.utf8.allSatisfy { (0x61...0x7a).contains($0) || (0x30...0x39).contains($0) || $0 == 0x5f }
    }

    /// Only Backrooms itself. `allowLocal` (debug builds and tests) also takes a server on this machine.
    public static func trustedOrigin(_ raw: String, allowLocal: Bool = false) -> String? {
        let origin = raw.hasSuffix("/") ? String(raw.dropLast()) : raw
        if origin == backrooms { return origin }
        guard allowLocal else { return nil }
        for scheme in ["http://", "https://"] where origin.hasPrefix(scheme) {
            let rest = origin.dropFirst(scheme.count)
            for host in ["localhost", "127.0.0.1", "[::1]"] where rest.hasPrefix(host) {
                let port = rest.dropFirst(host.count)
                if port.isEmpty { return origin }
                let digits = port.dropFirst()
                if port.hasPrefix(":"), (1...5).contains(digits.count), digits.utf8.allSatisfy({ (0x30...0x39).contains($0) }) { return origin }
            }
        }
        return nil
    }

    public static func parse(_ raw: String, allowLocal: Bool = false) -> DeepLink? {
        guard raw.utf8.count <= 4096, !raw.utf8.contains(where: { $0 < 0x20 || $0 == 0x7f }) else { return nil }
        guard let u = URLComponents(string: raw), u.scheme == "tapedeck", let action = u.host, u.fragment == nil,
              u.user == nil, u.password == nil, u.port == nil else { return nil }
        let path = u.percentEncodedPath
        // Nothing may hide between the action and the query: no port, no sign-in, no path tricks.
        let head = raw.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init)
        guard head == "tapedeck://\(action)\(path)" else { return nil }
        var q: [String: String] = [:]
        for item in u.percentEncodedQueryItems ?? [] {
            guard let name = formDecoded(item.name), let value = formDecoded(item.value ?? ""),
                  q.updateValue(value, forKey: name) == nil else { return nil }
        }
        let link: DeepLink
        switch action {
        case "play":
            guard path.hasPrefix("/") else { return nil }
            let id = String(path.dropFirst())
            guard videoId(id) else { return nil }
            var seconds = 0
            if let t = q.removeValue(forKey: "t") {
                guard let n = UInt32(t) else { return nil }
                seconds = Int(n)
            }
            link = .play(id: id, seconds: seconds)
        case "pair" where path.isEmpty || path == "/":
            guard let o = q.removeValue(forKey: "origin"), let origin = trustedOrigin(o, allowLocal: allowLocal),
                  let code = q.removeValue(forKey: "code"), pairingCode(code) else { return nil }
            link = .pair(origin: origin, code: code)
        case "listen-along" where path.isEmpty || path == "/":
            guard let o = q.removeValue(forKey: "origin"), let origin = trustedOrigin(o, allowLocal: allowLocal),
                  let host = q.removeValue(forKey: "host"), let token = q.removeValue(forKey: "token"),
                  username(host), !token.isEmpty, token.utf8.allSatisfy({ (0x21...0x7e).contains($0) }) else { return nil }
            link = .follow(origin: origin, host: host, token: token)
        default:
            return nil
        }
        return q.isEmpty ? link : nil
    }

    /// A query name or value as a web form writes it: `+` is a space, `%xx` is a byte.
    private static func formDecoded(_ s: String) -> String? {
        s.replacingOccurrences(of: "+", with: " ").removingPercentEncoding
    }
}

/// Where a friend's song is, from the Listen Along stream.
public struct FollowFrame: Decodable, Equatable, Sendable {
    public var itemId: String
    public var serverNowMs: UInt64
    public var positionMs: UInt64
    public var durationMs: UInt64?
    public var paused: Bool

    public init(itemId: String, serverNowMs: UInt64, positionMs: UInt64, durationMs: UInt64? = nil, paused: Bool) {
        self.itemId = itemId; self.serverNowMs = serverNowMs; self.positionMs = positionMs
        self.durationMs = durationMs; self.paused = paused
    }

    /// `positionMs` is already advanced to `serverNowMs`. `elapsed` is the time since the frame arrived, which
    /// includes any time spent loading the song.
    public func target(elapsed: TimeInterval) -> UInt64 {
        let delta = paused ? 0 : UInt64(min(max(0, elapsed), 1e9) * 1000)
        let (sum, overflow) = positionMs.addingReportingOverflow(delta)
        return min(overflow ? .max : sum, durationMs ?? .max)
    }

    /// Where to seek, in seconds, when this device is more than 2.5 s from the friend.
    public func seek(localMs: UInt64, elapsed: TimeInterval) -> Double? {
        let t = target(elapsed: elapsed)
        let apart = t > localMs ? t - localMs : localMs - t
        return apart > 2500 ? Double(t) / 1000 : nil
    }
}

public enum FollowEvent: Equatable, Sendable {
    case activity(FollowFrame)
    case ended
}

/// Reads the server-sent events of a Listen Along stream, however the bytes are split.
public struct FollowStream: Sendable {
    private var buffer: [UInt8] = []

    public init() {}

    public mutating func push<S: Sequence>(_ chunk: S) -> [FollowEvent] where S.Element == UInt8 {
        var events: [FollowEvent] = []
        for byte in chunk {
            if byte == 0x0d { continue }
            buffer.append(byte)
            if buffer.count > 64 * 1024 {
                events.append(.ended)
                break
            }
            guard buffer.count >= 2, buffer[buffer.count - 1] == 0x0a, buffer[buffer.count - 2] == 0x0a else { continue }
            var event = ""
            var data = ""
            for line in String(decoding: buffer, as: UTF8.self).split(separator: "\n", omittingEmptySubsequences: false) {
                if line.hasPrefix("event:") { event = line.dropFirst(6).trimmingCharacters(in: .whitespaces) }
                if line.hasPrefix("data:") {
                    data.append(contentsOf: line.dropFirst(5))
                    data.append("\n")
                }
            }
            buffer.removeAll(keepingCapacity: true)
            switch event {
            case "activity":
                if let frame = try? JSONDecoder().decode(FollowFrame.self, from: Data(data.utf8)), DeepLink.videoId(frame.itemId) {
                    events.append(.activity(frame))
                } else {
                    events.append(.ended)
                }
            case "ended":
                events.append(.ended)
            default:
                break
            }
            if events.last == .ended { break }
        }
        return events
    }
}

/// Decides when a change in playback is worth telling Backrooms: a new song, play or pause, a seek, and a
/// heartbeat every two minutes while a song plays. Anything not known to be public clears instead. A book is told the same
/// way, and at each chapter and speed (`NowPlaying.key`).
public struct ActivityPublisher: Sendable {
    public enum Change: Equatable, Sendable { case publish, clear, none }

    private var cleared: String?
    private var last: (id: String, position: UInt64, paused: Bool, rate: Double, at: TimeInterval)?

    public init() {}

    /// `now` is seconds on a clock that never goes back. `rate`: seconds of it that go by in a second.
    public mutating func observe(id: String, positionMs: UInt64, paused: Bool, rate: Double = 1, isPrivate: Bool?,
                                 now: TimeInterval) -> Change {
        let hidden = !(DeepLink.videoId(id) || id.hasPrefix("book ")) || isPrivate != false
        if let l = last {
            let elapsed = max(0, now - l.at)
            let expected = l.position &+ (l.paused ? 0 : UInt64(min(elapsed, 1e9) * 1000 * l.rate))
            let apart = expected > positionMs ? expected - positionMs : positionMs - expected
            if l.id == id, !hidden, paused == l.paused, rate == l.rate, apart <= 2000, paused || elapsed < 120 { return .none }
        }
        if hidden {
            if cleared == id { return .none }
            last = nil
            cleared = id
            return .clear
        }
        cleared = nil
        last = (id, positionMs, paused, rate, now)
        return .publish
    }
}

/// A fresh Backrooms link, on its way to the TapeDeck server. It is never stored on this device.
public struct BackroomsPairing: Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let origin: String
    public let token: String
    public let username: String

    public var description: String { "BackroomsPairing" }
    public var debugDescription: String { "BackroomsPairing" }
}

/// A Listen Along event and when it arrived.
public struct FollowUpdate: Sendable {
    public let event: FollowEvent
    public let at: ContinuousClock.Instant
}

/// The three calls this app makes to Backrooms itself. They never carry the TapeDeck token and never follow a
/// redirect.
public struct BackroomsAPI: Sendable {
    let session: URLSession

    public static let shared = BackroomsAPI()

    public init(session: URLSession? = nil) {
        if let session {
            self.session = session
        } else {
            let c = URLSessionConfiguration.ephemeral
            c.httpCookieStorage = nil
            c.httpShouldSetCookies = false
            c.urlCache = nil
            self.session = URLSession(configuration: c, delegate: NoRedirects(), delegateQueue: nil)
        }
    }

    /// Trades a pairing code for a link.
    public func pair(origin: String, code: String, deviceLabel: String) async -> BackroomsPairing? {
        guard let url = URL(string: "\(origin)/api/integrations/pair") else { return nil }
        var r = URLRequest(url: url, timeoutInterval: 10)
        r.httpMethod = "POST"
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.httpBody = try? JSONSerialization.data(withJSONObject: ["code": code, "deviceLabel": deviceLabel])
        guard let (data, response) = try? await session.data(for: r), Self.ok(response),
              let answer = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let token = answer["token"] as? String, let username = answer["username"] as? String,
              token.hasPrefix("br_app_"), !username.isEmpty else { return nil }
        return BackroomsPairing(origin: origin, token: token, username: username)
    }

    /// Ends a link at Backrooms. True when it is gone (a 401 means it already was).
    public func revoke(origin: String, token: String) async -> Bool {
        guard let url = URL(string: "\(origin)/api/integrations/pair") else { return false }
        var r = URLRequest(url: url, timeoutInterval: 5)
        r.httpMethod = "DELETE"
        r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        guard let (_, response) = try? await session.data(for: r) else { return false }
        return Self.ok(response) || (response as? HTTPURLResponse)?.statusCode == 401
    }

    /// A friend's playback, until the stream ends. The last event is always `.ended`.
    public func follow(origin: String, host: String, token: String) -> AsyncStream<FollowUpdate> {
        let session = self.session
        return AsyncStream { continuation in
            let task = Task {
                defer {
                    continuation.yield(FollowUpdate(event: .ended, at: .now))
                    continuation.finish()
                }
                guard let url = URL(string: "\(origin)/api/integrations/follow/\(host)") else { return }
                // The timeout is the longest silence allowed between bytes, not the length of the stream.
                var r = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 60)
                r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
                r.setValue("text/event-stream", forHTTPHeaderField: "Accept")
                guard let (bytes, response) = try? await session.bytes(for: r), Self.ok(response) else { return }
                var parser = FollowStream()
                do {
                    for try await byte in bytes {
                        for event in parser.push(CollectionOfOne(byte)) {
                            if event == .ended { return }
                            continuation.yield(FollowUpdate(event: event, at: .now))
                        }
                    }
                } catch {}
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private static func ok(_ response: URLResponse) -> Bool {
        ((response as? HTTPURLResponse)?.statusCode).map { (200...299).contains($0) } ?? false
    }
}

/// A redirect is an answer, not somewhere to send a bearer.
final class NoRedirects: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest) async -> URLRequest? {
        nil
    }
}
