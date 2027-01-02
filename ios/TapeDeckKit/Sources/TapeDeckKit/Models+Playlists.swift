import Foundation

// Tapedeck's own playlists and the library import: the same shapes as the Mac app's `player/core/src/types.rs`,
// and the words its playlist and import pages show (`player/ui/src/view/playlists.rs`, `import.rs`).

/// `GET /api/my/playlists` row: one of the signed-in person's own playlists.
public struct MyPlaylistRow: Decodable, Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String
    /// `nil` (made here), "youtube", "spotify" or "apple".
    public var source: String?
    /// "ready", "importing" or "failed".
    public var state: String
    public var count: Int
    public var created: Double?
    public var updated: Double?

    public init(id: String, name: String, source: String? = nil, state: String = "ready", count: Int = 0,
                created: Double? = nil, updated: Double? = nil) {
        self.id = id; self.name = name; self.source = source; self.state = state; self.count = count
        self.created = created; self.updated = updated
    }

    enum CodingKeys: String, CodingKey { case id, name, source, state, count, created, updated }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        source = try c.decodeIfPresent(String.self, forKey: .source)
        state = try c.decode(String.self, forKey: .state)
        count = try c.decodeIfPresent(Int.self, forKey: .count) ?? 0
        created = try c.decodeIfPresent(Double.self, forKey: .created)
        updated = try c.decodeIfPresent(Double.self, forKey: .updated)
    }
}

/// One song in a playlist; `id` is what `DELETE /api/playlists/{pid}/items/{id}` takes.
public struct MyPlaylistItem: Decodable, Identifiable, Hashable, Sendable {
    public var id: Int
    public var slot: Double
    public var added: Double?
    public var track: Track

    public init(id: Int, slot: Double, added: Double? = nil, track: Track) {
        self.id = id; self.slot = slot; self.added = added; self.track = track
    }
}

/// `GET /api/my/playlists/{pid}`.
public struct MyPlaylist: Decodable, Identifiable, Hashable, Sendable {
    public var id: String
    public var name: String
    public var source: String?
    /// The link it was imported from (Retry imports it again).
    public var sourceUrl: String?
    public var state: String
    /// "Title — Artist" of songs the import found no YouTube Music match for.
    public var missed: [String]
    public var created: Double?
    public var updated: Double?
    public var items: [MyPlaylistItem]

    public init(id: String, name: String, source: String? = nil, sourceUrl: String? = nil, state: String = "ready",
                missed: [String] = [], created: Double? = nil, updated: Double? = nil, items: [MyPlaylistItem] = []) {
        self.id = id; self.name = name; self.source = source; self.sourceUrl = sourceUrl; self.state = state
        self.missed = missed; self.created = created; self.updated = updated; self.items = items
    }

    enum CodingKeys: String, CodingKey { case id, name, source, sourceUrl, state, missed, created, updated, items }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        source = try c.decodeIfPresent(String.self, forKey: .source)
        sourceUrl = try c.decodeIfPresent(String.self, forKey: .sourceUrl)
        state = try c.decode(String.self, forKey: .state)
        missed = try c.decodeIfPresent([String].self, forKey: .missed) ?? []
        created = try c.decodeIfPresent(Double.self, forKey: .created)
        updated = try c.decodeIfPresent(Double.self, forKey: .updated)
        items = try c.decodeIfPresent([MyPlaylistItem].self, forKey: .items) ?? []
    }

    /// The songs, in order.
    public var tracks: [Track] { items.map(\.track) }

    /// Puts a song that was taken out back in its place (the server's order: `slot`, then `id`).
    public mutating func putBack(_ item: MyPlaylistItem) {
        guard !items.contains(where: { $0.id == item.id }) else { return }
        items.insert(item, at: items.firstIndex { ($0.slot, $0.id) > (item.slot, item.id) } ?? items.count)
    }
}

/// `POST /api/my/playlists` answer.
public struct NewPlaylist: Decodable, Equatable, Sendable {
    public var id: String
    public var name: String

    enum CodingKeys: String, CodingKey { case id, name, playlistId }

    /// Saving a Flow names the id `playlist_id`; making a playlist names it `id`.
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .playlistId) ?? c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
    }
}

/// `POST /api/my/playlists/import` answer: the playlist exists; its songs fill in over a few seconds.
public struct ImportStarted: Decodable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var source: String?
    public var state: String
    /// Songs the link listed (the page shows "n of total" while matching).
    public var total: Int
    /// Songs were left out: Spotify shows apps without an account only the first 100, and Tapedeck takes at most 1,000.
    public var truncated: Bool

    public init(id: String, name: String, source: String? = nil, state: String = "importing", total: Int = 0, truncated: Bool = false) {
        self.id = id; self.name = name; self.source = source; self.state = state; self.total = total; self.truncated = truncated
    }

    enum CodingKeys: String, CodingKey { case id, name, source, state, total, truncated }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        source = try c.decodeIfPresent(String.self, forKey: .source)
        state = try c.decode(String.self, forKey: .state)
        total = try c.decodeIfPresent(Int.self, forKey: .total) ?? 0
        truncated = try c.decodeIfPresent(Bool.self, forKey: .truncated) ?? false
    }
}

/// `POST /api/playlists/{pid}/items` answer.
public struct NewItem: Decodable, Equatable, Sendable {
    public var id: Int
}

/// One kind of thing in a library import (songs in playlists, liked songs, artists).
public struct ImportCount: Decodable, Equatable, Sendable {
    public var total: Int
    public var done: Int
    public var matched: Int
    /// New to Tapedeck: not already in that playlist, liked or followed.
    public var added: Int

    public init(total: Int = 0, done: Int = 0, matched: Int = 0, added: Int = 0) {
        self.total = total; self.done = done; self.matched = matched; self.added = added
    }

    enum CodingKeys: String, CodingKey { case total, done, matched, added }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        total = try c.decodeIfPresent(Int.self, forKey: .total) ?? 0
        done = try c.decodeIfPresent(Int.self, forKey: .done) ?? 0
        matched = try c.decodeIfPresent(Int.self, forKey: .matched) ?? 0
        added = try c.decodeIfPresent(Int.self, forKey: .added) ?? 0
    }
}

/// The plays an import read from a listening history, and how many of them were new.
public struct ImportPlays: Decodable, Equatable, Sendable {
    public var plays: Int
    public var added: Int
}

/// `GET /api/my/import`: where a library import is, and what it missed.
public struct ImportJob: Decodable, Equatable, Sendable {
    public var id: Int
    public var service: String
    /// "matching", "done" or "failed".
    public var state: String
    public var error: String?
    public var total: Int
    public var done: Int
    public var playlists: Int
    public var songs: ImportCount
    public var likes: ImportCount
    public var artists: ImportCount
    /// nil from an older server.
    public var history: ImportPlays?
    public var missed: [String]
    public var missedCount: Int

    public init(id: Int, service: String, state: String, error: String? = nil, total: Int = 0, done: Int = 0, playlists: Int = 0,
                songs: ImportCount = ImportCount(), likes: ImportCount = ImportCount(), artists: ImportCount = ImportCount(),
                missed: [String] = [], missedCount: Int = 0) {
        self.id = id; self.service = service; self.state = state; self.error = error; self.total = total; self.done = done
        self.playlists = playlists; self.songs = songs; self.likes = likes; self.artists = artists
        self.missed = missed; self.missedCount = missedCount
    }

    enum CodingKeys: String, CodingKey {
        case id, service, state, error, total, done, playlists, songs, likes, artists, history, missed, missedCount
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int.self, forKey: .id)
        service = try c.decode(String.self, forKey: .service)
        state = try c.decode(String.self, forKey: .state)
        error = try c.decodeIfPresent(String.self, forKey: .error)
        total = try c.decodeIfPresent(Int.self, forKey: .total) ?? 0
        done = try c.decodeIfPresent(Int.self, forKey: .done) ?? 0
        playlists = try c.decodeIfPresent(Int.self, forKey: .playlists) ?? 0
        songs = try c.decodeIfPresent(ImportCount.self, forKey: .songs) ?? ImportCount()
        likes = try c.decodeIfPresent(ImportCount.self, forKey: .likes) ?? ImportCount()
        artists = try c.decodeIfPresent(ImportCount.self, forKey: .artists) ?? ImportCount()
        history = try c.decodeIfPresent(ImportPlays.self, forKey: .history)
        missed = try c.decodeIfPresent([String].self, forKey: .missed) ?? []
        missedCount = try c.decodeIfPresent(Int.self, forKey: .missedCount) ?? 0
    }

    public var running: Bool { state == "matching" }

    /// "Matching 412 of 2,031 songs", then the artists.
    public var progressLine: String {
        let done = songs.done + likes.done, total = songs.total + likes.total
        if done < total {
            return "Matching \(thousands(done)) of \(thousands(total)) songs"
        }
        return "Finding \(thousands(artists.done)) of \(thousands(artists.total)) artists"
    }

    public var fraction: Double { total == 0 ? 0 : Double(done) / Double(total) }
}

/// 2031 → "2,031".
public func thousands(_ n: Int) -> String {
    let s = String(max(0, n))
    var out = ""
    for (i, c) in s.enumerated() {
        if i > 0 && (s.count - i) % 3 == 0 { out.append(",") }
        out.append(c)
    }
    return out
}

/// One line under a playlist's hero, in the order the page draws them.
public enum PlaylistNote: Equatable, Sendable {
    /// "Matching songs… n of total" (`nil` when this session didn't start the import).
    case importing(Int, Int?)
    case failed
    case truncated
    /// "n songs weren't found on YouTube Music": opens to one line per song.
    case missed(Int)
    case missedLine(Int)
    case empty
}

extension MyPlaylist {
    /// The lines under this playlist's hero. `started` is the import answer this session got for it, if any;
    /// `missedOpen` is whether the list of songs not found is open.
    public func notes(started: ImportStarted?, missedOpen: Bool) -> [PlaylistNote] {
        var out: [PlaylistNote] = []
        switch state {
        case "importing": out.append(.importing(items.count, started?.total))
        case "failed": out.append(.failed)
        default: break
        }
        if started?.truncated == true { out.append(.truncated) }
        if !missed.isEmpty {
            out.append(.missed(missed.count))
            if missedOpen { out.append(contentsOf: missed.indices.map { PlaylistNote.missedLine($0) }) }
        }
        if items.isEmpty && state == "ready" { out.append(.empty) }
        return out
    }
}

/// The words the playlist and import pages show, the same as the Mac app's.
public enum PlaylistText {
    /// The name a playlist made here starts with.
    public static let newPlaylist = "New playlist"
    /// Missed songs listed on the import page; the rest is a count.
    public static let missedShown = 40

    /// Why an import has fewer songs than its link: Spotify's own limit, or Tapedeck's.
    public static func truncated(_ source: String?) -> String {
        source == "spotify" ? "Spotify shows only the first 100 songs to apps without an account."
            : "Tapedeck imports only the first 1,000 songs of a playlist."
    }

    /// "1 song wasn't found on YouTube Music" / "n songs weren't …".
    public static func missedLine(_ n: Int) -> String {
        n == 1 ? "1 song wasn't found on YouTube Music" : "\(n) songs weren't found on YouTube Music"
    }

    /// "Matching songs… n of total" (or "n so far" when the total is unknown). `n` counts songs the person added too.
    public static func matchingLine(_ n: Int, total: Int?) -> String {
        if let total { return "Matching songs\u{2026} \(min(n, total)) of \(total)" }
        return "Matching songs\u{2026} \(n) so far"
    }

    /// What the playlist hero's label says.
    public static func sourceLabel(_ source: String?) -> String {
        switch source {
        case "spotify": "Imported from Spotify"
        case "apple": "Imported from Apple Music"
        case "youtube": "Imported from YouTube Music"
        default: "Playlist"
        }
    }

    /// What the finished import brought over, one sentence per kind.
    public static func summaryLines(_ j: ImportJob) -> [String] {
        var out: [String] = []
        if j.playlists > 0 {
            out.append("\(thousands(j.playlists)) playlist\(j.playlists == 1 ? "" : "s"): \(thousands(j.songs.matched)) of \(thousands(j.songs.total)) songs found.")
        }
        if j.likes.total > 0 {
            out.append("Liked songs: \(thousands(j.likes.matched)) of \(thousands(j.likes.total)) found, \(thousands(j.likes.added)) new likes.")
        }
        if j.artists.total > 0 {
            out.append("Artists: \(thousands(j.artists.matched)) of \(thousands(j.artists.total)) found. They shape your Discover feed.")
        }
        if let h = j.history, h.added > 0 {
            out.append("\(thousands(h.added)) play\(h.added == 1 ? "" : "s") from your Spotify history, now counted in your stats.")
        } else if let h = j.history, h.plays > 0 {
            out.append("Your Spotify history (\(thousands(h.plays)) play\(h.plays == 1 ? "" : "s")) was already here.")
        }
        return out
    }
}
