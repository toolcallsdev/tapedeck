import Foundation

// Search and the album, artist and playlist pages: the same shapes as the Mac app's `player/core/src/types.rs`.

/// `GET /api/search?kind=all`: every kind in one answer.
public struct SearchAll: Codable, Equatable, Sendable {
    public var songs: [Track]
    public var albums: [Track]
    public var artists: [Track]
    public var playlists: [Track]

    public init(songs: [Track] = [], albums: [Track] = [], artists: [Track] = [], playlists: [Track] = []) {
        self.songs = songs; self.albums = albums; self.artists = artists; self.playlists = playlists
    }

    enum CodingKeys: String, CodingKey { case songs, albums, artists, playlists }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        songs = try c.decodeIfPresent([Track].self, forKey: .songs) ?? []
        albums = try c.decodeIfPresent([Track].self, forKey: .albums) ?? []
        artists = try c.decodeIfPresent([Track].self, forKey: .artists) ?? []
        playlists = try c.decodeIfPresent([Track].self, forKey: .playlists) ?? []
    }

    public var isEmpty: Bool { songs.isEmpty && albums.isEmpty && artists.isEmpty && playlists.isEmpty }

    /// What the Search page shows as "Top result": the first artist, or the first album when there is no artist.
    public var topResult: Track? { artists.first ?? albums.first }
}

/// Which anonymous catalog Search queries (`source=` query parameter on `/api/search`).
public enum SearchSource: String, CaseIterable, Hashable, Sendable {
    case youtube, spotify

    public var label: String {
        switch self {
        case .youtube: "YouTube"
        case .spotify: "Spotify"
        }
    }
}

/// The Search page's kind filter (the Mac app's `palette::Filter`).
public enum SearchFilter: String, CaseIterable, Sendable {
    case all, songs, albums, artists

    public var label: String {
        switch self {
        case .all: "All"
        case .songs: "Songs"
        case .albums: "Albums"
        case .artists: "Artists"
        }
    }

    /// `kind=` for `/api/search`; nil = every kind in one call.
    public var kind: String? { self == .all ? nil : rawValue }
}

/// `GET /api/album/{id}`.
public struct Album: Codable, Equatable, Sendable {
    public var albumId: String
    public var title: String
    public var year: String?
    public var artists: [String]
    public var cover: String?
    public var tracks: [Track]

    public init(albumId: String, title: String, year: String? = nil, artists: [String] = [], cover: String? = nil, tracks: [Track]) {
        self.albumId = albumId; self.title = title; self.year = year; self.artists = artists; self.cover = cover; self.tracks = tracks
    }

    enum CodingKeys: String, CodingKey { case albumId, title, year, artists, cover, tracks }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        albumId = try c.decode(String.self, forKey: .albumId)
        title = try c.decode(String.self, forKey: .title)
        year = try c.decodeIfPresent(String.self, forKey: .year)
        artists = try c.decodeIfPresent([String].self, forKey: .artists) ?? []
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        tracks = try c.decode([Track].self, forKey: .tracks)
    }

    /// The hero's line under the title: "Tame Impala · 2015 · 13 songs · 52 min".
    public var meta: String {
        var parts = [artists.joined(separator: ", ")]
        if let year, !year.isEmpty { parts.append(year) }
        parts.append(BrowseText.songsAndTime(tracks))
        return parts.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// The artist page "Go to artist" opens: the first track that names one.
    public var artistId: String? { tracks.lazy.compactMap(\.artistId).first }

    /// An album row shows its artists only when they differ from the album's.
    public func showsArtists(of t: Track) -> Bool {
        !t.artists.isEmpty && t.artistLine != artists.joined(separator: ", ")
    }
}

/// `GET /api/artist/{id}`.
public struct Artist: Codable, Equatable, Sendable {
    public var artistId: String
    public var name: String
    public var cover: String?
    public var songs: [Track]
    public var albums: [Track]
    public var singles: [Track]
    public var related: [Track]

    public init(artistId: String, name: String, cover: String? = nil, songs: [Track] = [], albums: [Track] = [],
                singles: [Track] = [], related: [Track] = []) {
        self.artistId = artistId; self.name = name; self.cover = cover
        self.songs = songs; self.albums = albums; self.singles = singles; self.related = related
    }

    enum CodingKeys: String, CodingKey { case artistId, name, cover, songs, albums, singles, related }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        artistId = try c.decode(String.self, forKey: .artistId)
        name = try c.decode(String.self, forKey: .name)
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        songs = try c.decodeIfPresent([Track].self, forKey: .songs) ?? []
        albums = try c.decodeIfPresent([Track].self, forKey: .albums) ?? []
        singles = try c.decodeIfPresent([Track].self, forKey: .singles) ?? []
        related = try c.decodeIfPresent([Track].self, forKey: .related) ?? []
    }

    /// "Start radio" starts from the first top song that can stream.
    public var radioSeed: String? { songs.lazy.compactMap(\.videoId).first }
}

/// `GET /api/playlist/{id}`: a YouTube Music playlist (Tapedeck's own playlists have their own route).
public struct Playlist: Codable, Equatable, Sendable {
    public var playlistId: String
    public var title: String
    public var cover: String?
    public var tracks: [Track]

    public init(playlistId: String, title: String, cover: String? = nil, tracks: [Track]) {
        self.playlistId = playlistId; self.title = title; self.cover = cover; self.tracks = tracks
    }

    enum CodingKeys: String, CodingKey { case playlistId, title, cover, tracks }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        playlistId = try c.decode(String.self, forKey: .playlistId)
        title = try c.decode(String.self, forKey: .title)
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        tracks = try c.decode([Track].self, forKey: .tracks)
    }
}

/// `GET /api/spotify?link=`: Spotify's own data, not yet matched to YouTube Music (its tracks carry no video id).
public struct SpotifyImport: Codable, Equatable, Sendable {
    public var name: String
    /// Spotify embeds stop at 100 tracks.
    public var truncated: Bool
    public var tracks: [Track]

    public init(name: String, truncated: Bool = false, tracks: [Track]) {
        self.name = name; self.truncated = truncated; self.tracks = tracks
    }

    enum CodingKeys: String, CodingKey { case name, truncated, tracks }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        truncated = try c.decodeIfPresent(Bool.self, forKey: .truncated) ?? false
        tracks = try c.decode([Track].self, forKey: .tracks)
    }
}

extension Track {
    /// The page a tap opens (the Mac app's `open_route`); nil for a song, which plays.
    public enum Page: Hashable, Sendable {
        case album(String), artist(String), playlist(String), book(String), podcast(String)
    }

    public var page: Page? {
        switch kind {
        case .album: albumId.map(Page.album)
        case .artist: artistId.map(Page.artist)
        case .playlist: playlistId.map(Page.playlist)
        case .song: book?.page
        }
    }

    /// What to type into Search to find this song: its title and artists. A Spotify track is found this way.
    public var searchText: String {
        ([title] + artists).joined(separator: " ")
    }
}

/// Wording shared by the detail pages, as the Mac app's `widgets::fmt_time`, `fmt_total` and `detail::songs_and_time`.
public enum BrowseText {
    /// `4:13`.
    public static func time(_ seconds: Int) -> String {
        let s = max(0, seconds)
        return "\(s / 60):" + (s % 60 < 10 ? "0" : "") + "\(s % 60)"
    }

    /// `1 hr 4 min` / `19 min`.
    public static func total(_ seconds: Int) -> String {
        let mins = Int((Double(max(0, seconds)) / 60).rounded())
        let h = mins / 60, m = mins % 60
        return h > 0 ? "\(h) hr \(m) min" : "\(m) min"
    }

    /// "20 songs · 1 hr 4 min" from the rows' durations.
    public static func songsAndTime(_ tracks: [Track]) -> String {
        let n = tracks.count
        let secs = tracks.compactMap(\.duration).reduce(0, +)
        return "\(n) song\(n == 1 ? "" : "s") · \(total(secs))"
    }

    /// A pasted Spotify link (`open.spotify.com/...` or `spotify:...`), trimmed; nil for anything else.
    public static func spotifyLink(_ q: String) -> String? {
        let q = q.trimmingCharacters(in: .whitespacesAndNewlines)
        return q.contains("open.spotify.com/") || q.hasPrefix("spotify:") ? q : nil
    }
}
