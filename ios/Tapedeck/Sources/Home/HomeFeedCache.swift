import Foundation
import TapeDeckKit

/// The last Home feed, kept on disk so Home opens with it at once and refreshes behind it (smoothness.md #6).
/// One file per server and account; the OS may clear it, and Home then simply waits for the network as before.
@MainActor
enum HomeFeedCache {
    private static var memory: [String: Feed] = [:]
    /// Keys with no saved file, so a page that asks on every render reads the disk once, not every time.
    private static var misses: Set<String> = []

    /// nil in demo mode (the recorded feed is already on hand) and when nobody is signed in.
    private static func key(_ session: Session) -> String? {
        guard session.demoFeed == nil, let client = session.client else { return nil }
        return client.base.absoluteString + "|" + (session.account ?? "")
    }

    private static func file(_ key: String) -> URL {
        // FNV-1a: stable between launches (Swift's own hashing is seeded per launch).
        var h: UInt64 = 0xcbf29ce484222325
        for b in key.utf8 { h = (h ^ UInt64(b)) &* 0x100000001b3 }
        return FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("home-feed", isDirectory: true)
            .appendingPathComponent(String(h, radix: 16) + ".json")
    }

    /// The saved feed for this account, if there is one.
    static func cached(_ session: Session) -> Feed? {
        guard let key = key(session) else { return nil }
        if let feed = memory[key] { return feed }
        if misses.contains(key) { return nil }
        guard let data = try? Data(contentsOf: file(key)), let feed = try? Client.decoder.decode(Feed.self, from: data) else {
            misses.insert(key)
            return nil
        }
        memory[key] = feed
        return feed
    }

    /// Remembers a freshly loaded feed (the file is written off the main thread).
    static func save(_ feed: Feed, for session: Session) {
        guard let key = key(session) else { return }
        memory[key] = feed
        misses.remove(key)
        write(feed, to: file(key))
    }

    // MARK: the album of the day

    private struct Daily: Codable {
        var day: String
        var album: Track
    }
    private static var daily: [String: Daily] = [:]

    /// Today's album, out of the albums on Home. It is chosen once a day and kept: the feed changes with every refresh,
    /// and a choice made again from other albums would be another album by the afternoon.
    static func albumOfDay(from feed: Feed, for session: Session, date: Date = .now) -> Track? {
        var seen = Set<String>()
        let albums = feed.shelves.flatMap(\.items).filter { t in
            guard t.kind == .album, t.cover != nil, let id = t.albumId, !id.isEmpty else { return false }
            return seen.insert(id).inserted
        }
        guard let key = key(session).map({ $0 + "|album-of-day" }) else { return AlbumOfDay.pick(from: albums, date: date) }
        let c = Calendar.current.dateComponents([.year, .month, .day], from: date)
        let day = "\(c.year ?? 0)-\(c.month ?? 0)-\(c.day ?? 0)"
        if daily[key] == nil, !misses.contains(key) {
            daily[key] = (try? Data(contentsOf: file(key))).flatMap { try? Client.decoder.decode(Daily.self, from: $0) }
            if daily[key] == nil { misses.insert(key) }
        }
        if let kept = daily[key], kept.day == day { return kept.album }
        guard let album = AlbumOfDay.pick(from: albums, date: date) else { return nil }
        let today = Daily(day: day, album: album)
        daily[key] = today
        write(today, to: file(key))
        return album
    }

    private static func write(_ value: some Encodable & Sendable, to url: URL) {
        Task.detached(priority: .utility) {
            guard let data = try? JSONEncoder().encode(value) else { return }
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? data.write(to: url, options: .atomic)
        }
    }

    /// Forgets every saved feed (sign-out), so the next account never opens on this one's Home.
    static func clear() {
        daily.removeAll()
        memory.removeAll()
        misses.removeAll()
        // At once: Home asks for the saved feed again in the same breath, and must not find the old one.
        try? FileManager.default.removeItem(at: file("").deletingLastPathComponent())
    }
}
