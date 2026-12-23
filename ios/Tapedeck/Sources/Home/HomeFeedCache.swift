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
        let url = file(key)
        Task.detached(priority: .utility) {
            guard let data = try? JSONEncoder().encode(feed) else { return }
            try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? data.write(to: url, options: .atomic)
        }
    }

    /// Forgets every saved feed (sign-out), so the next account never opens on this one's Home.
    static func clear() {
        memory.removeAll()
        misses.removeAll()
        // At once: Home asks for the saved feed again in the same breath, and must not find the old one.
        try? FileManager.default.removeItem(at: file("").deletingLastPathComponent())
    }
}
