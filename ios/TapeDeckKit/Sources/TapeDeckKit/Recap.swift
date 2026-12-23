import Foundation

// The listening recap (`GET /api/recap`), as the Mac app's Profile shows it (`player/core/src/types.rs` `Recap`,
// `player/ui/src/view/profile.rs` `recap_line`): a week, month or year of listening, Spotify history included.

/// The recap periods Profile offers: the last 7 days, this calendar month, this calendar year.
public enum RecapPeriod: String, CaseIterable, Sendable {
    case week, month, year

    public var label: String {
        switch self {
        case .week: "This week"
        case .month: "This month"
        case .year: "This year"
        }
    }

    /// The server's `period`: "week", "2026-12" or "2026", by the listener's own clock. Always the Gregorian year and month:
    /// the phone's calendar can be another one (Buddhist in Thailand, where 2026 is 2569).
    public func query(now: Date = Date(), calendar: Calendar = .current) -> String {
        var gregorian = Calendar(identifier: .gregorian)
        gregorian.timeZone = calendar.timeZone
        let c = gregorian.dateComponents([.year, .month], from: now)
        let year = c.year ?? 2000, month = c.month ?? 1
        switch self {
        case .week: return "week"
        case .month: return String(format: "%04d-%02d", year, month)
        case .year: return String(year)
        }
    }
}

public struct Recap: Decodable, Sendable {
    public var period: String
    public var label: String
    public var plays: Int
    public var songs: Int
    public var artists: Int
    public var minutes: Int
    public var topSongs: [RecapSong]
    public var topArtists: [TopArtist]

    public init(period: String = "", label: String = "", plays: Int = 0, songs: Int = 0, artists: Int = 0,
                minutes: Int = 0, topSongs: [RecapSong] = [], topArtists: [TopArtist] = []) {
        self.period = period; self.label = label; self.plays = plays; self.songs = songs; self.artists = artists
        self.minutes = minutes; self.topSongs = topSongs; self.topArtists = topArtists
    }

    enum CodingKeys: String, CodingKey { case period, label, plays, songs, artists, minutes, topSongs, topArtists }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        period = try c.decodeIfPresent(String.self, forKey: .period) ?? ""
        label = try c.decodeIfPresent(String.self, forKey: .label) ?? ""
        plays = try c.decodeIfPresent(Int.self, forKey: .plays) ?? 0
        songs = try c.decodeIfPresent(Int.self, forKey: .songs) ?? 0
        artists = try c.decodeIfPresent(Int.self, forKey: .artists) ?? 0
        minutes = try c.decodeIfPresent(Int.self, forKey: .minutes) ?? 0
        topSongs = try c.decodeIfPresent([RecapSong].self, forKey: .topSongs) ?? []
        topArtists = try c.decodeIfPresent([TopArtist].self, forKey: .topArtists) ?? []
    }

    /// "That's 3 hr 12 min of music · 41 songs · 12 artists · 5 days in a row": what the big number means. The streak
    /// shows only past one day (the Mac's `recap_line`).
    public func line(streak: Int = 0) -> String {
        let h = minutes / 60, m = minutes % 60
        let time = h == 0 ? "\(m) min" : m == 0 ? "\(h) hr" : "\(h) hr \(m) min"
        var parts = ["That's \(time) of music"]
        if songs > 0 { parts.append(PlayedWhen.plural(songs, "song")) }
        if artists > 0 { parts.append(PlayedWhen.plural(artists, "artist")) }
        if streak > 1 { parts.append("\(streak) days in a row") }
        return parts.joined(separator: " \u{b7} ")
    }

    /// The top songs as rows: a song only Spotify's history knows has no `videoId`, so nothing to play.
    public var topPlayed: [PlayedTrack] { topSongs.map { PlayedTrack(track: $0.track, plays: $0.plays) } }
}

/// A recap's top song.
public struct RecapSong: Decodable, Sendable {
    public var videoId: String?
    public var title: String?
    public var artist: String?
    public var cover: String?
    public var plays: Int

    public init(videoId: String? = nil, title: String? = nil, artist: String? = nil, cover: String? = nil, plays: Int = 0) {
        self.videoId = videoId; self.title = title; self.artist = artist; self.cover = cover; self.plays = plays
    }

    enum CodingKeys: String, CodingKey { case videoId, title, artist, cover, plays }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        videoId = try c.decodeIfPresent(String.self, forKey: .videoId)
        title = try c.decodeIfPresent(String.self, forKey: .title)
        artist = try c.decodeIfPresent(String.self, forKey: .artist)
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        plays = try c.decodeIfPresent(Int.self, forKey: .plays) ?? 0
    }

    /// As a track the rows can draw and play ("Lithe, Don Toliver" back into two artists).
    public var track: Track {
        Track(title: title ?? "", artists: artist.map { $0.components(separatedBy: ", ") } ?? [], videoId: videoId,
              cover: cover)
    }
}

extension Client {
    /// `GET /api/recap?period=&tz=`: `tz` is minutes behind UTC, as JavaScript's `getTimezoneOffset()`.
    public func recap(_ period: RecapPeriod, now: Date = Date(), timeZone: TimeZone = .current) async throws(ClientError) -> Recap {
        let tz = -timeZone.secondsFromGMT(for: now) / 60
        return try await send(request("GET", "api/recap", query: [("period", period.query(now: now)), ("tz", String(tz))]))
    }
}
