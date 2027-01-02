import Foundation

/// Deterministic daily album picker matching Elovaire's Album of the Day behavior.
public enum AlbumOfDay {
    /// Picks one album deterministically for the calendar day of `date` in `calendar`.
    /// Order-independent: sorting the input album set canonically guarantees the same pick on the same day.
    public static func pick(from albums: [Track], date: Date = .now, calendar: Calendar = .current) -> Track? {
        guard !albums.isEmpty else { return nil }
        let sorted = albums.sorted { lhs, rhs in
            let lk = canonicalKey(lhs)
            let rk = canonicalKey(rhs)
            if lk != rk { return lk < rk }
            return lhs.title < rhs.title
        }
        let comps = calendar.dateComponents([.year, .month, .day], from: date)
        let dayNumber = LibraryText.daysFromCivil(comps.year ?? 1970, comps.month ?? 1, comps.day ?? 1)
        let mixed = splitMix64(UInt64(bitPattern: Int64(dayNumber)))
        let index = Int(mixed % UInt64(sorted.count))
        return sorted[index]
    }

    private static func canonicalKey(_ track: Track) -> String {
        let id = track.albumId ?? track.videoId ?? track.playlistId ?? ""
        return "\(id)|\(track.title.lowercased())|\(track.artistLine.lowercased())"
    }

    private static func splitMix64(_ x: UInt64) -> UInt64 {
        var z = x &+ 0x9E37_79B9_7F4A_7C15
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

/// Auto-generated local smart playlists ("Recently added", "Most played", "Favorites") with up to 4 mosaic covers.
public struct SmartMix: Identifiable, Equatable, Sendable {
    public var id: String
    public var title: String
    public var subtitle: String
    public var tracks: [Track]
    public var covers: [String]

    public static let maxTracks = 30
    public static let maxCovers = 4

    public init(id: String, title: String, subtitle: String, tracks: [Track], covers: [String]) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.tracks = tracks
        self.covers = covers
    }

    /// Builds non-empty smart mixes from the listener's likes, play history, and library.
    public static func build(likes: [Track], history: [Track], library: [Track]) -> [SmartMix] {
        var result: [SmartMix] = []

        // 1. Recently added (library is newest-first; deduplicate preserving order).
        let recent = deduplicate(library.filter { $0.kind == .song }, limit: maxTracks)
        if !recent.isEmpty {
            result.append(makeMix(id: "recently-added", title: "Recently added", tracks: recent))
        }

        // 2. Most played (frequency-ranked from history; ties broken by most recent play).
        let mostPlayed = rankMostPlayed(history.filter { $0.kind == .song }, limit: maxTracks)
        if !mostPlayed.isEmpty {
            result.append(makeMix(id: "most-played", title: "Most played", tracks: mostPlayed))
        }

        // 3. Favorites (explicit likes plus any library songs marked liked).
        let favoriteCandidates = likes.filter { $0.kind == .song } + library.filter { $0.kind == .song && $0.liked }
        let favorites = deduplicate(favoriteCandidates, limit: maxTracks)
        if !favorites.isEmpty {
            result.append(makeMix(id: "favorites", title: "Favorites", tracks: favorites))
        }

        return result
    }

    private static func makeMix(id: String, title: String, tracks: [Track]) -> SmartMix {
        let count = tracks.count
        let subtitle = "\(count) song\(count == 1 ? "" : "s")"
        var seenCovers: Set<String> = []
        var covers: [String] = []
        for track in tracks {
            guard let cover = track.cover, !cover.isEmpty, seenCovers.insert(cover).inserted else { continue }
            covers.append(cover)
            if covers.count == maxCovers { break }
        }
        return SmartMix(id: id, title: title, subtitle: subtitle, tracks: tracks, covers: covers)
    }

    private static func trackKey(_ track: Track) -> String {
        if let id = track.videoId, !id.isEmpty { return "v:\(id)" }
        return "t:\(track.title.lowercased())|\(track.artistLine.lowercased())"
    }

    private static func deduplicate(_ tracks: [Track], limit: Int) -> [Track] {
        var seen: Set<String> = []
        var out: [Track] = []
        out.reserveCapacity(min(tracks.count, limit))
        for track in tracks {
            if seen.insert(trackKey(track)).inserted {
                out.append(track)
                if out.count == limit { break }
            }
        }
        return out
    }

    private static func rankMostPlayed(_ history: [Track], limit: Int) -> [Track] {
        struct Bucket {
            let track: Track
            var count: Int
            let firstSeenIndex: Int
        }
        var buckets: [String: Bucket] = [:]
        for (idx, track) in history.enumerated() {
            let key = trackKey(track)
            if var existing = buckets[key] {
                existing.count += 1
                buckets[key] = existing
            } else {
                buckets[key] = Bucket(track: track, count: 1, firstSeenIndex: idx)
            }
        }
        return buckets.values
            .sorted { lhs, rhs in
                if lhs.count != rhs.count { return lhs.count > rhs.count }
                return lhs.firstSeenIndex < rhs.firstSeenIndex
            }
            .prefix(limit)
            .map(\.track)
    }
}
