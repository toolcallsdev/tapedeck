import Foundation

// The System page, the agent permissions and the onboarding's taste step: the same shapes as the Mac app's
// `player/core/src/types.rs`, and the step and pick rules of `player/ui/src/onboard.rs`.

/// Whether the server can reach YouTube's audio: the `youtube` part of `GET /api/status`, and the answer of
/// `POST /api/check-stream`.
public struct YoutubeReach: Codable, Equatable, Sendable {
    /// `nil` until the server has checked once (it sends `null` and "not checked yet").
    public var youtube: Bool?
    /// Unix time of the last check.
    public var at: Double?
    public var detail: String?

    public init(youtube: Bool? = nil, at: Double? = nil, detail: String? = nil) {
        self.youtube = youtube; self.at = at; self.detail = detail
    }
}

/// `GET /api/status`.
public struct Status: Decodable, Sendable {
    public var version: String
    public var ytDlp: String?
    /// Songs downloaded so far. `nil` for an agent without library access.
    public var downloads: Int?
    public var queue: Int
    public var navidrome: Bool
    /// Seconds since the home feed was built. `nil` when there is none yet.
    public var feedAge: Int?
    public var youtube: YoutubeReach?
    public var permissions: Permissions?
    // Owner-only extras.
    public var privateRules: Int?
    public var events: Int?
    /// The library folder on the server.
    public var library: String?

    enum CodingKeys: String, CodingKey {
        case version, ytDlp, downloads, queue, navidrome, feedAge, youtube, permissions, privateRules, events, library
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        version = try c.decode(String.self, forKey: .version)
        ytDlp = try c.decodeIfPresent(String.self, forKey: .ytDlp)
        downloads = try c.decodeIfPresent(Int.self, forKey: .downloads)
        queue = try c.decodeIfPresent(Int.self, forKey: .queue) ?? 0
        navidrome = try c.decodeIfPresent(Bool.self, forKey: .navidrome) ?? false
        feedAge = try c.decodeIfPresent(Int.self, forKey: .feedAge)
        youtube = try c.decodeIfPresent(YoutubeReach.self, forKey: .youtube)
        permissions = try c.decodeIfPresent(Permissions.self, forKey: .permissions)
        privateRules = try c.decodeIfPresent(Int.self, forKey: .privateRules)
        events = try c.decodeIfPresent(Int.self, forKey: .events)
        library = try c.decodeIfPresent(String.self, forKey: .library)
    }
}

/// Agent permission names `PUT /api/permissions` accepts, changed one at a time.
public enum Permission: String, CaseIterable, Sendable {
    case library, feed, likes, download, jobs

    /// The key the server knows it by.
    public var key: String { rawValue }
}

/// "Undo downloads": which download jobs an agent may undo.
public enum UndoScope: String, CaseIterable, Sendable {
    case off, own, all

    public var label: String {
        switch self {
        case .off: "Off"
        case .own: "Its own"
        case .all: "All"
        }
    }
}

extension Permissions {
    public func get(_ p: Permission) -> Bool {
        switch p {
        case .library: library
        case .feed: feed
        case .likes: likes
        case .download: download
        case .jobs: jobs
        }
    }

    public mutating func set(_ p: Permission, _ on: Bool) {
        switch p {
        case .library: library = on
        case .feed: feed = on
        case .likes: likes = on
        case .download: download = on
        case .jobs: jobs = on
        }
    }

    /// The `PUT /api/permissions` body that changes one permission only.
    public static func body(_ p: Permission, _ on: Bool) -> [String: Bool] { [p.key: on] }

    /// The `PUT /api/permissions` body that changes only which jobs an agent may undo.
    public static func body(undo: UndoScope) -> [String: String] { ["undo": undo.rawValue] }
}

/// One row of `GET /api/jobs`, as far as the System page reads it.
struct JobState: Decodable {
    var status: String
}

/// The download queue as the System page says it.
public struct QueueCounts: Equatable, Sendable {
    public var running: Int
    public var queued: Int

    public init(running: Int, queued: Int) {
        self.running = running; self.queued = queued
    }

    init(jobs: [JobState]) {
        running = jobs.filter { $0.status == "running" }.count
        queued = jobs.filter { $0.status == "queued" }.count
    }

    /// "1 running, 1 queued".
    public var line: String {
        switch (running, queued) {
        case (0, 0): "Nothing waiting"
        case (let r, 0): "\(r) running"
        case (0, let q): "\(q) queued"
        case (let r, let q): "\(r) running, \(q) queued"
        }
    }
}

/// The words of the System page (`player/ui/src/view/system.rs`, `player/ui/src/when.rs`).
public enum SystemText {
    /// "owner" → "Owner".
    public static func capitalize(_ s: String) -> String {
        guard let first = s.first else { return "" }
        return first.uppercased() + s.dropFirst()
    }

    /// How long ago: "just now", "4 min ago", "2 hr ago", "3 days ago".
    public static func ago(_ seconds: Double) -> String {
        let m = Int((max(0, seconds) / 60).rounded(.down))
        switch m {
        case 0: return "just now"
        case 1...59: return "\(m) min ago"
        case 60...2879: return "\(m / 60) hr ago"
        default: return "\(m / 1440) days ago"
        }
    }

    /// The home feed's age: "4 min old", or a dash when there is no feed yet.
    public static func feedAge(_ seconds: Int?) -> String {
        guard let seconds else { return "—" }
        return "\(Int((Double(max(0, seconds)) / 60).rounded())) min old"
    }

    /// A number, or a dash when the server didn't send one.
    public static func count(_ n: Int?) -> String {
        n.map(String.init) ?? "—"
    }

    /// The chip and the line under "Reachable from this server".
    public enum Reach: Equatable, Sendable {
        case reachable, blocked, notChecked
    }

    public static func reach(_ y: YoutubeReach?, now: Double) -> (state: Reach, line: String?) {
        guard let y else { return (.notChecked, nil) }
        switch y.youtube {
        case true?: return (.reachable, y.at.map { "Checked \(ago(now - $0))" })
        case false?: return (.blocked, y.detail ?? "YouTube refused the audio")
        case nil: return (.notChecked, y.detail)
        }
    }
}

// MARK: onboarding

/// An artist picked while onboarding (`POST /api/taste/seed`).
public struct Pick: Codable, Hashable, Sendable {
    public var artistId: String
    public var name: String
    public var cover: String?

    public init(artistId: String, name: String, cover: String? = nil) {
        self.artistId = artistId; self.name = name; self.cover = cover
    }
}

/// `GET /api/taste/suggest`: artists to pick from (artist cards), and the picks saved so far.
public struct TasteSuggest: Decodable, Sendable {
    public var artists: [Track]
    public var picked: [Pick]

    public init(artists: [Track] = [], picked: [Pick] = []) {
        self.artists = artists; self.picked = picked
    }

    enum CodingKeys: String, CodingKey { case artists, picked }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        artists = try c.decodeIfPresent([Track].self, forKey: .artists) ?? []
        picked = try c.decodeIfPresent([Pick].self, forKey: .picked) ?? []
    }
}

/// The onboarding steps the iPhone app shows. The Mac app has six (`Step` in `player/ui/src/onboard.rs`); the
/// welcome, the account, the playlist import and "Listen on your phone" are the desktop's.
public enum OnboardStep: Int, CaseIterable, Sendable {
    case taste, done

    /// 0-based, for the dots.
    public var index: Int { rawValue }

    /// Where Continue and Skip go.
    public var next: OnboardStep? {
        switch self {
        case .taste: return .done
        case .done: return nil
        }
    }

    public var skippable: Bool { self == .taste }
}

/// The taste step: the artists to pick from, the search field and its results, the picks and the picks as last saved.
public struct TastePicks: Equatable, Sendable {
    /// A list the step is waiting for.
    public enum Fetch: Equatable, Sendable {
        case idle, loading, ready([Track]), failed

        var ready: [Track]? {
            if case .ready(let t) = self { return t }
            return nil
        }
    }

    /// What the artist grid shows.
    public enum Grid: Equatable, Sendable {
        case loading
        /// The suggestions (or the search) didn't load.
        case failed
        /// A search found nobody; the text searched for.
        case noneFound(String)
        /// Nothing to suggest.
        case empty
        case cards([Track])
    }

    public var suggest = Fetch.idle
    public var query = ""
    /// `nil` when the search field is empty.
    public var results: Fetch?
    public var picks: [Pick] = []
    public var saved: [Pick] = []

    /// Cards on one screen (the Mac's four columns of three rows).
    public static let cardLimit = 12

    public init() {}

    var searching: Bool { !query.trimmingCharacters(in: .whitespaces).isEmpty }

    public func picked(_ artistId: String) -> Bool {
        picks.contains { $0.artistId == artistId }
    }

    /// Pick an artist card, or unpick it if it was picked. Cards without an artist id can't be picked.
    public mutating func toggle(_ a: Track) {
        guard let id = a.artistId else { return }
        if picked(id) {
            unpick(id)
        } else {
            picks.append(Pick(artistId: id, name: a.title, cover: a.cover))
        }
    }

    public mutating func unpick(_ artistId: String) {
        picks.removeAll { $0.artistId == artistId }
    }

    /// The server's suggestions landed. Its saved picks become the picks unless the person has picked already.
    public mutating func suggested(_ s: TasteSuggest) {
        if picks.isEmpty && saved.isEmpty {
            picks = s.picked
            saved = s.picked
        }
        suggest = .ready(s.artists)
    }

    /// The artist cards: search results while the field has text, else the picks so far followed by the suggestions.
    public var cards: [Track] {
        if let results, searching { return results.ready ?? [] }
        guard let suggested = suggest.ready else { return [] }
        let mine = (saved + picks).filter { picked($0.artistId) }
            .map { Track(title: $0.name, artistId: $0.artistId, kind: .artist, cover: $0.cover) }
        var seen = Set<String>()
        return (mine + suggested).filter { a in
            guard let id = a.artistId else { return false }
            return seen.insert(id).inserted
        }
    }

    public var grid: Grid {
        let state = searching ? (results ?? suggest) : suggest
        let shown = cards
        switch state {
        case .failed: return .failed
        case .ready where shown.isEmpty && searching: return .noneFound(query.trimmingCharacters(in: .whitespaces))
        case .ready where shown.isEmpty: return .empty
        case .ready: return .cards(Array(shown.prefix(Self.cardLimit)))
        case .idle, .loading: return .loading
        }
    }

    /// The line under the search field.
    public var picksLine: String {
        switch picks.count {
        case 0: "Pick a few artists you like, or skip this for now."
        case 1: "1 artist picked."
        case let n: "\(n) artists picked."
        }
    }
}
