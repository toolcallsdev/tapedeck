import Foundation

// The same shapes as `Lyrics` and `LyricLine` in the Mac app's `player/core/src/types.rs`, and the rules its
// `player/ui/src/app.rs` uses to decide when a song's lyrics are asked for again.

/// A song's lyrics (`GET api/lyrics/{id}`).
public struct Lyrics: Codable, Equatable, Sendable {
    /// Where the words came from, as the server names it ("lrclib").
    public var source: String
    /// Every line carries the time it is sung at.
    public var synced: Bool
    public var lines: [LyricLine]

    public init(source: String, synced: Bool, lines: [LyricLine]) {
        self.source = source; self.synced = synced; self.lines = lines
    }

    /// Index of the line being sung at `position` seconds (synced lyrics only).
    public func line(at position: Double) -> Int? {
        guard synced else { return nil }
        let sung = lines.firstIndex { line in !(line.t.map { $0 <= position } ?? false) } ?? lines.count
        return sung > 0 ? sung - 1 : nil
    }
}

public struct LyricLine: Codable, Equatable, Sendable {
    /// Seconds from the start, or nil when the lyrics are not synced.
    public var t: Double?
    public var text: String

    public init(t: Double? = nil, text: String) {
        self.t = t; self.text = text
    }
}

/// What is known about one song's lyrics.
public enum LyricsLoad: Equatable, Sendable {
    case loading
    /// The server answered; nil when it has no lyrics for the song.
    case ready(Lyrics?)
    case failed(String)

    /// Untimed, missing or failed. The server keeps such an answer only when every source answered, so asking once
    /// more can find timed lyrics.
    public var isWeak: Bool {
        switch self {
        case .loading: return false
        case .ready(let lyrics): return lyrics?.synced != true
        case .failed: return true
        }
    }

    /// A later answer for the same song that found less does not replace this one: nothing or a failure never
    /// replaces lyrics, and untimed lyrics never replace timed ones (a late first answer can land after the second).
    public func outranks(_ answer: LyricsLoad) -> Bool {
        guard case .ready(let have?) = self else { return false }
        if case .ready(let new?) = answer { return have.synced && !new.synced }
        return true
    }
}
