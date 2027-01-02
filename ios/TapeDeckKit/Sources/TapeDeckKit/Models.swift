import Foundation

// The same shapes as the Mac app's `player/core/src/types.rs`. Field names stay snake_case on the wire;
// the decoder maps them. Every field the server may leave out is optional or has a default.

public enum Kind: String, Codable, Sendable {
    case song, album, artist, playlist
}

/// Search results, feed items, album tracks and library rows all use this shape.
public struct Track: Codable, Hashable, Sendable {
    public var title: String
    public var artists: [String]
    public var duration: Int?
    public var album: String?
    public var videoId: String?
    public var albumId: String?
    public var artistId: String?
    /// Channel ids aligned with `artists`, when the server sends them.
    public var artistIds: [String?]
    public var playlistId: String?
    public var spotifyId: String?
    /// Library rows carry no kind; they are songs.
    public var kind: Kind
    public var cover: String?
    public var owned: Bool
    public var liked: Bool
    /// Owner library rows: the download job that wrote the file.
    public var job: Int?
    /// A book in the queue (`init(book:)`). It has no `videoId`, and nothing encodes it: no report of a song can hold one.
    public private(set) var book: Book?

    public init(title: String, artists: [String] = [], duration: Int? = nil, album: String? = nil, videoId: String? = nil,
                albumId: String? = nil, artistId: String? = nil, artistIds: [String?] = [], playlistId: String? = nil,
                spotifyId: String? = nil, kind: Kind = .song, cover: String? = nil, owned: Bool = false,
                liked: Bool = false, job: Int? = nil) {
        self.title = title; self.artists = artists; self.duration = duration; self.album = album; self.videoId = videoId
        self.albumId = albumId; self.artistId = artistId; self.artistIds = artistIds; self.playlistId = playlistId
        self.spotifyId = spotifyId; self.kind = kind; self.cover = cover; self.owned = owned; self.liked = liked
        self.job = job
    }

    /// A book as a row of the queue, so it plays in the one player.
    public init(book: Book) {
        self.init(title: book.title, artists: book.author.map { [$0] } ?? [], duration: Int(book.duration), cover: book.cover)
        self.book = book
    }

    /// Tells the row that plays apart from another one: a song's video id, or a book's id.
    public var playID: String? { videoId ?? book?.id }

    enum CodingKeys: String, CodingKey {
        case title, artists, duration, album, videoId, albumId, artistId, artistIds, playlistId, spotifyId, kind, cover, owned, liked, job
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        title = try c.decode(String.self, forKey: .title)
        artists = try c.decodeIfPresent([String].self, forKey: .artists) ?? []
        duration = try c.decodeIfPresent(Int.self, forKey: .duration)
        album = try c.decodeIfPresent(String.self, forKey: .album)
        videoId = try c.decodeIfPresent(String.self, forKey: .videoId)
        albumId = try c.decodeIfPresent(String.self, forKey: .albumId)
        artistId = try c.decodeIfPresent(String.self, forKey: .artistId)
        artistIds = try c.decodeIfPresent([String?].self, forKey: .artistIds) ?? []
        playlistId = try c.decodeIfPresent(String.self, forKey: .playlistId)
        spotifyId = try c.decodeIfPresent(String.self, forKey: .spotifyId)
        kind = try c.decodeIfPresent(Kind.self, forKey: .kind) ?? .song
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        owned = try c.decodeIfPresent(Bool.self, forKey: .owned) ?? false
        liked = try c.decodeIfPresent(Bool.self, forKey: .liked) ?? false
        job = try c.decodeIfPresent(Int.self, forKey: .job)
    }

    /// The job id never goes back to the server inside an event's track.
    public func encode(to e: Encoder) throws {
        var c = e.container(keyedBy: CodingKeys.self)
        try c.encode(title, forKey: .title)
        try c.encode(artists, forKey: .artists)
        try c.encodeIfPresent(duration, forKey: .duration)
        try c.encodeIfPresent(album, forKey: .album)
        try c.encodeIfPresent(videoId, forKey: .videoId)
        try c.encodeIfPresent(albumId, forKey: .albumId)
        try c.encodeIfPresent(artistId, forKey: .artistId)
        if !artistIds.isEmpty { try c.encode(artistIds, forKey: .artistIds) }
        try c.encodeIfPresent(playlistId, forKey: .playlistId)
        try c.encodeIfPresent(spotifyId, forKey: .spotifyId)
        try c.encode(kind, forKey: .kind)
        try c.encodeIfPresent(cover, forKey: .cover)
        try c.encode(owned, forKey: .owned)
        try c.encode(liked, forKey: .liked)
    }

    /// Channel id for `artists[index]`, falling back to `artistId` for the first artist.
    public func artistId(at index: Int) -> String? {
        if artistIds.indices.contains(index), let id = artistIds[index], !id.isEmpty { return id }
        return index == 0 ? artistId : nil
    }

    public var artistLine: String { artists.joined(separator: ", ") }

    /// A row's second line: never empty (design rule: every row has two lines).
    public var rowSubtitle: String {
        if !artistLine.isEmpty { return artistLine }
        switch kind {
        case .artist: return "Artist"
        case .album: return "Album"
        case .playlist: return "Playlist"
        default: return book.map { $0.show == nil ? "Audiobook" : "Episode" } ?? "Song"
        }
    }
}

public struct Feed: Codable, Sendable {
    public var generated: Double
    public var coldStart: Bool
    public var shelves: [Shelf]
    /// Optional "Start with a song" picks for instant radio launches (empty on older servers).
    public var startWithSong: [Track]

    enum CodingKeys: String, CodingKey { case generated, coldStart, shelves, startWithSong }

    public init(generated: Double, coldStart: Bool = false, shelves: [Shelf], startWithSong: [Track] = []) {
        self.generated = generated
        self.coldStart = coldStart
        self.shelves = shelves
        self.startWithSong = startWithSong
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        generated = try c.decode(Double.self, forKey: .generated)
        coldStart = try c.decodeIfPresent(Bool.self, forKey: .coldStart) ?? false
        shelves = try c.decode([Shelf].self, forKey: .shelves)
        startWithSong = try c.decodeIfPresent([Track].self, forKey: .startWithSong) ?? []
    }

    /// Home without these songs, at once: the server leaves them out of the next feed ("Don't recommend this").
    public func without(_ songs: Set<String>) -> Feed {
        songs.isEmpty ? self : without(where: { $0.kind == .song && $0.videoId.map(songs.contains) == true })
    }

    /// Home without what `unwanted` says; a shelf left empty goes.
    public func without(where unwanted: (Track) -> Bool) -> Feed {
        var feed = self
        for i in feed.shelves.indices { feed.shelves[i].items.removeAll(where: unwanted) }
        feed.shelves.removeAll { $0.items.isEmpty }
        feed.startWithSong.removeAll(where: unwanted)
        return feed
    }
}

public struct Shelf: Codable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var subtitle: String?
    public var items: [Track]

    /// The Mac app draws this shelf as rows of songs ("quick picks"), every other shelf as covers.
    public var isRows: Bool { id == "genius-mix" }
}

public struct Login: Codable, Sendable {
    public var token: String
    public var account: String?
    public var username: String?
}

public struct Permissions: Codable, Equatable, Sendable {
    public var library = false, feed = false, likes = false, download = false, jobs = false
    /// "off", "own" or "all".
    public var undo = ""

    public init() {}

    enum CodingKeys: String, CodingKey { case library, feed, likes, download, jobs, undo }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        library = try c.decodeIfPresent(Bool.self, forKey: .library) ?? false
        feed = try c.decodeIfPresent(Bool.self, forKey: .feed) ?? false
        likes = try c.decodeIfPresent(Bool.self, forKey: .likes) ?? false
        download = try c.decodeIfPresent(Bool.self, forKey: .download) ?? false
        jobs = try c.decodeIfPresent(Bool.self, forKey: .jobs) ?? false
        undo = try c.decodeIfPresent(String.self, forKey: .undo) ?? ""
    }
}

public struct WhoAmI: Codable, Sendable {
    public var scope: String
    public var account: String
    public var username: String?
    public var permissions: Permissions
    /// "owner", "admin", "person" or "agent". The scope can't tell the server's owner: it is "owner" for every person.
    public var role: String

    enum CodingKeys: String, CodingKey { case scope, account, username, permissions, role }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        scope = try c.decode(String.self, forKey: .scope)
        account = try c.decode(String.self, forKey: .account)
        username = try c.decodeIfPresent(String.self, forKey: .username)
        permissions = try c.decodeIfPresent(Permissions.self, forKey: .permissions) ?? Permissions()
        // A server from before roles sends none. There the owner, and every agent, has the account "owner".
        let older = account == "owner" ? scope : "person"
        role = try c.decodeIfPresent(String.self, forKey: .role) ?? older
    }
}

/// `GET /api/health`: answers without a token, so sign-in can check an address.
public struct Health: Codable, Sendable {
    public var ok: Bool
    public var name: String
    public var version: String?
    /// It serves songs in pieces (`Client.piecesURL`). Servers before 0.6.3 don't say.
    public var pieces: Bool?
    /// Optional server capability flags (`API_FEATURES`); empty on older servers.
    public var features: [String]

    public init(ok: Bool, name: String, version: String? = nil, pieces: Bool? = nil, features: [String] = []) {
        self.ok = ok
        self.name = name
        self.version = version
        self.pieces = pieces
        self.features = features
    }

    enum CodingKeys: String, CodingKey { case ok, name, version, pieces, features }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        ok = try c.decode(Bool.self, forKey: .ok)
        name = try c.decode(String.self, forKey: .name)
        version = try c.decodeIfPresent(String.self, forKey: .version)
        pieces = try c.decodeIfPresent(Bool.self, forKey: .pieces)
        features = try c.decodeIfPresent([String].self, forKey: .features) ?? []
    }

    public func hasFeature(_ name: String) -> Bool {
        features.contains(name)
    }
}
