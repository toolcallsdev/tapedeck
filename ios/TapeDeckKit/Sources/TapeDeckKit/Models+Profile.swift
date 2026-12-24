import Foundation

// Profile, History, Privacy and the account's Backrooms link: the same shapes as the Mac app's
// `player/core/src/types.rs`. Every field the server may leave out is optional or has a default.

/// `GET /api/profile`.
public struct Profile: Decodable, Sendable {
    public var account: String
    public var username: String?
    public var displayName: String
    public var owner: Bool
    /// Devices signed in with the username and password.
    public var devices: Int
    public var stats: ProfileStats
    public var topArtists: [TopArtist]
    public var topSongs: [PlayedTrack]
    public var playlists: [PlaylistCard]
    /// How many there are. The server may send fewer cards (0.6.0 stops at 12).
    public var playlistCount: Int
    public var recent: [PlayedTrack]

    public init(account: String, username: String? = nil, displayName: String, owner: Bool = false, devices: Int = 0,
                stats: ProfileStats = ProfileStats(), topArtists: [TopArtist] = [], topSongs: [PlayedTrack] = [],
                playlists: [PlaylistCard] = [], recent: [PlayedTrack] = []) {
        self.account = account; self.username = username; self.displayName = displayName; self.owner = owner
        self.devices = devices; self.stats = stats; self.topArtists = topArtists; self.topSongs = topSongs
        self.playlists = playlists; self.playlistCount = playlists.count; self.recent = recent
    }

    enum CodingKeys: String, CodingKey {
        case account, username, displayName, owner, devices, stats, topArtists, topSongs, playlists, playlistCount, recent
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        account = try c.decode(String.self, forKey: .account)
        username = try c.decodeIfPresent(String.self, forKey: .username)
        displayName = try c.decode(String.self, forKey: .displayName)
        owner = try c.decodeIfPresent(Bool.self, forKey: .owner) ?? false
        devices = try c.decodeIfPresent(Int.self, forKey: .devices) ?? 0
        stats = try c.decode(ProfileStats.self, forKey: .stats)
        topArtists = try c.decodeIfPresent([TopArtist].self, forKey: .topArtists) ?? []
        topSongs = try c.decodeIfPresent([PlayedTrack].self, forKey: .topSongs) ?? []
        let cards = try c.decodeIfPresent([PlaylistCard].self, forKey: .playlists) ?? []
        playlists = cards
        playlistCount = try c.decodeIfPresent(Int.self, forKey: .playlistCount) ?? cards.count
        recent = try c.decodeIfPresent([PlayedTrack].self, forKey: .recent) ?? []
    }
}

public struct ProfileStats: Decodable, Equatable, Sendable {
    public var minutesWeek = 0, streakDays = 0, playsWeek = 0, downloads = 0

    public init(minutesWeek: Int = 0, streakDays: Int = 0, playsWeek: Int = 0, downloads: Int = 0) {
        self.minutesWeek = minutesWeek; self.streakDays = streakDays; self.playsWeek = playsWeek; self.downloads = downloads
    }

    enum CodingKeys: String, CodingKey { case minutesWeek, streakDays, playsWeek, downloads }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        minutesWeek = try c.decodeIfPresent(Int.self, forKey: .minutesWeek) ?? 0
        streakDays = try c.decodeIfPresent(Int.self, forKey: .streakDays) ?? 0
        playsWeek = try c.decodeIfPresent(Int.self, forKey: .playsWeek) ?? 0
        downloads = try c.decodeIfPresent(Int.self, forKey: .downloads) ?? 0
    }
}

public struct TopArtist: Decodable, Hashable, Sendable {
    public var name: String
    public var artistId: String?
    public var cover: String?
    public var plays: Int

    public init(name: String, artistId: String? = nil, cover: String? = nil, plays: Int = 0) {
        self.name = name; self.artistId = artistId; self.cover = cover; self.plays = plays
    }

    enum CodingKeys: String, CodingKey { case name, artistId, cover, plays }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        artistId = try c.decodeIfPresent(String.self, forKey: .artistId)
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        plays = try c.decodeIfPresent(Int.self, forKey: .plays) ?? 0
    }
}

/// A song with how often (top songs) or when (recently played) it was played. The song's own fields sit beside
/// `plays` and `ts` in the same object.
public struct PlayedTrack: Decodable, Hashable, Sendable {
    public var track: Track
    public var plays: Int
    public var ts: Double

    public init(track: Track, plays: Int = 0, ts: Double = 0) {
        self.track = track; self.plays = plays; self.ts = ts
    }

    enum CodingKeys: String, CodingKey { case plays, ts }

    public init(from d: Decoder) throws {
        track = try Track(from: d)
        let c = try d.container(keyedBy: CodingKeys.self)
        plays = try c.decodeIfPresent(Int.self, forKey: .plays) ?? 0
        ts = try c.decodeIfPresent(Double.self, forKey: .ts) ?? 0
    }
}

public struct PlaylistCard: Decodable, Hashable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var count: Int
    /// Up to four covers, for the mosaic.
    public var covers: [String]

    public init(id: String, name: String, count: Int = 0, covers: [String] = []) {
        self.id = id; self.name = name; self.count = count; self.covers = covers
    }

    enum CodingKeys: String, CodingKey { case id, name, count, covers }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        count = try c.decodeIfPresent(Int.self, forKey: .count) ?? 0
        covers = try c.decodeIfPresent([String].self, forKey: .covers) ?? []
    }
}

/// One line of `GET /api/history`: something this account did with a song.
public struct HistoryEntry: Decodable, Hashable, Identifiable, Sendable {
    public var id: Int
    public var ts: Double
    public var videoId: String?
    public var title: String
    /// Every name in one line.
    public var artist: String?
    /// Each name; nil from a server that sends only the line.
    public var artists: [String]?
    public var album: String?
    public var cover: String?
    /// `play`, `finish`, `skip`, `like`, `unlike` or `dislike`.
    public var event: String

    public init(id: Int, ts: Double, videoId: String? = nil, title: String, artist: String? = nil, album: String? = nil,
                cover: String? = nil, event: String) {
        self.id = id; self.ts = ts; self.videoId = videoId; self.title = title; self.artist = artist; self.album = album
        self.cover = cover; self.event = event
    }

    public enum Tone: Sendable { case plain, ok, bad, warn }

    /// The chip's label and colour, as the Mac app's `event_chip`.
    public var chip: (label: String, tone: Tone) {
        switch event {
        case "finish": ("Finished", .plain)
        case "skip": ("Skipped", .warn)
        case "like": ("Liked", .ok)
        case "unlike": ("Unliked", .plain)
        case "dislike": ("Disliked", .bad)
        default: ("Played", .plain)
        }
    }

    /// The entry as a song the player can play (the Mac app's `history_track`).
    public var track: Track {
        Track(title: title, artists: artists ?? artist.map { [$0] } ?? [], album: album, videoId: videoId, cover: cover)
    }

    /// The History page, top to bottom: a day label before the first entry of each local day.
    public enum Line: Equatable, Sendable {
        case day(String)
        /// An index into the list.
        case entry(Int)
    }

    public static func lines(_ list: [HistoryEntry], now: Double, zone: TimeZone = .current) -> [Line] {
        let today = PlayedWhen.localDay(now, offset: PlayedWhen.utcOffset(now, zone: zone))
        var out: [Line] = []
        var last: Int?
        for (k, e) in list.enumerated() {
            let day = PlayedWhen.localDay(e.ts, offset: PlayedWhen.utcOffset(e.ts, zone: zone))
            if last != day {
                out.append(.day(PlayedWhen.dayLabel(day: day, today: today)))
                last = day
            }
            out.append(.entry(k))
        }
        return out
    }

    /// The list with entries that were taken out of it back in their places (the server's order: the newest first).
    public static func putBack(_ gone: [HistoryEntry], in list: [HistoryEntry]) -> [HistoryEntry] {
        let there = Set(list.map(\.id))
        return (list + gone.filter { !there.contains($0.id) }).sorted { ($0.ts, $0.id) > ($1.ts, $1.id) }
    }
}

/// Something hidden from agents (`GET /api/private`).
public struct PrivateRule: Decodable, Hashable, Identifiable, Sendable {
    public var id: Int
    /// `song`, `artist` or `album`.
    public var kind: String
    public var key: String
    public var ref: String?
    public var label: String?

    public init(id: Int, kind: String, key: String, ref: String? = nil, label: String? = nil) {
        self.id = id; self.kind = kind; self.key = key; self.ref = ref; self.label = label
    }

    /// What the row shows: the label, or the key when there is none.
    public var title: String { label.flatMap { $0.isEmpty ? nil : $0 } ?? key }
}

public struct TasteArtist: Decodable, Hashable, Sendable {
    public var name: String
    public var artistId: String?
}

/// `GET /api/backrooms`: the account's Backrooms link as the server holds it. The server never returns the token.
public struct BackroomsStatus: Decodable, Equatable, Sendable {
    public var connected: Bool
    public var username: String?
    public var paused: Bool
    /// The server takes a pause from any app. One from before 0.6.0 takes it only from the Mac app, which has the token.
    public var canPause: Bool
    /// After `forgetBackrooms`: whether Backrooms ended the link. nil: a server that only removes its own copy.
    public var ended: Bool?

    public init(connected: Bool = false, username: String? = nil, paused: Bool = false, canPause: Bool = false, ended: Bool? = nil) {
        self.connected = connected; self.username = username; self.paused = paused; self.canPause = canPause; self.ended = ended
    }

    enum CodingKeys: String, CodingKey { case connected, username, paused, canPause, ended }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        connected = try c.decodeIfPresent(Bool.self, forKey: .connected) ?? false
        username = try c.decodeIfPresent(String.self, forKey: .username)
        paused = try c.decodeIfPresent(Bool.self, forKey: .paused) ?? false
        canPause = try c.decodeIfPresent(Bool.self, forKey: .canPause) ?? false
        ended = try c.decodeIfPresent(Bool.self, forKey: .ended)
    }

    /// Whether a phone says what it plays, to the server that answered this. Without a link it does too: the people on the
    /// server see it, if this person shares with them. `pausedHere`: this phone's own pause, which is one of the link.
    public func shares(pausedHere: Bool) -> Bool { !paused && !(connected && pausedHere) }
}

/// What this device plays, for `POST /api/backrooms/now`: a song, a book or an episode of a podcast.
public struct NowPlaying: Equatable, Sendable {
    /// Tells it from other things that play. A book has its chapter in it, as another one is something new to tell. A book's id is of
    /// a private library: it stays on this phone, while a song's goes to the server.
    public let key: String
    /// "book" or "podcast"; nil: a song, and `key` is its video id.
    public let media: String?
    public var title: String
    /// Who a song or a book is by.
    public var artist: String?
    /// A song's album, or a book's chapter.
    public var album: String?
    public var positionMs: Int
    public var durationMs: Int?
    /// Seconds of it that go by in a second.
    public var rate = 1.0
    public var paused: Bool

    public init(videoId: String, title: String, artist: String? = nil, album: String? = nil, positionMs: Int,
                durationMs: Int? = nil, paused: Bool) {
        key = videoId; media = nil
        self.title = title; self.artist = artist; self.album = album
        self.positionMs = positionMs; self.durationMs = durationMs; self.paused = paused
    }

    /// `at`: the second of the whole book, however many files it has. An episode's chapters are not told.
    public init(book: Book, chapter: BookChapter?, at: Double, rate: Double, paused: Bool) {
        media = book.media
        album = book.show == nil ? chapter?.title : nil
        key = "book \(book.id) \(album ?? "")"
        title = book.title; artist = book.author
        positionMs = Self.ms(at); durationMs = book.duration > 0 ? Self.ms(book.duration) : nil
        self.rate = rate; self.paused = paused
    }

    /// Milliseconds as the Backrooms take them: 32 bits at most.
    public static func ms(_ seconds: Double) -> Int {
        guard seconds.isFinite, seconds > 0 else { return 0 }
        return Int((min(seconds, Double(Int32.max) / 1000) * 1000).rounded())
    }
}

/// Local dates and times for History and Profile, as the Mac app's `player/ui/src/when.rs` writes them.
public enum PlayedWhen {
    static let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September",
                         "October", "November", "December"]
    static let weekdays = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]

    /// Seconds east of UTC in `zone` at unix time `ts`.
    public static func utcOffset(_ ts: Double, zone: TimeZone = .current) -> Int {
        zone.secondsFromGMT(for: Date(timeIntervalSince1970: ts))
    }

    /// Days since 1970-01-01 of unix time `ts` in a zone `offset` seconds east of UTC.
    public static func localDay(_ ts: Double, offset: Int) -> Int {
        floorDiv(whole(ts) + offset, 86_400)
    }

    /// A server number as whole seconds. `Int(_:)` traps on NaN, infinity and anything past ±9.2e18, so a bad
    /// value becomes 0 or is held to ±1e15 (some 31 million years).
    static func whole(_ x: Double) -> Int {
        x.isFinite ? Int(min(max(x, -1e15), 1e15)) : 0
    }

    /// (year, month 1-12, day 1-31) of a day number.
    public static func civil(_ days: Int) -> (year: Int, month: Int, day: Int) {
        let z = days + 719_468
        let era = floorDiv(z, 146_097)
        let doe = z - era * 146_097
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
        let mp = (5 * doy + 2) / 153
        let d = doy - (153 * mp + 2) / 5 + 1
        let m = mp < 10 ? mp + 3 : mp - 9
        return (yoe + era * 400 + (m <= 2 ? 1 : 0), m, d)
    }

    /// "Today", "Yesterday", else "Monday, 1 December" (the year added when it differs).
    public static func dayLabel(day: Int, today: Int) -> String {
        switch today - day {
        case 0: return "Today"
        case 1: return "Yesterday"
        default:
            let (y, m, d) = civil(day)
            let weekday = weekdays[((day + 4) % 7 + 7) % 7]
            let month = months[m - 1]
            return y == civil(today).year ? "\(weekday), \(d) \(month)" : "\(weekday), \(d) \(month) \(y)"
        }
    }

    /// Local clock time "21:05".
    public static func clock(_ ts: Double, offset: Int) -> String {
        let s = ((whole(ts) + offset) % 86_400 + 86_400) % 86_400
        return String(format: "%02d:%02d", s / 3600, s % 3600 / 60)
    }

    /// "just now", "4 min ago", "2 hr ago", "3 days ago".
    public static func ago(_ secs: Double) -> String {
        let m = max(0, whole(secs)) / 60
        switch m {
        case 0: return "just now"
        case 1...59: return "\(m) min ago"
        case 60...2879: return "\(m / 60) hr ago"
        default: return "\(m / 1440) days ago"
        }
    }

    /// "Recently played" times: minutes and hours, then "Yesterday", then days.
    public static func agoLabel(_ secs: Double) -> String {
        (24..<48).contains(secs / 3600) ? "Yesterday" : ago(secs)
    }

    /// "1 play", "3 plays".
    public static func plural(_ n: Int, _ one: String) -> String {
        n == 1 ? "1 \(one)" : "\(n) \(one)s"
    }

    static func floorDiv(_ a: Int, _ b: Int) -> Int {
        let q = a / b
        return (a % b != 0 && (a < 0) != (b < 0)) ? q - 1 : q
    }
}
