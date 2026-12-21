import Foundation

// Search and the album, artist and playlist pages, as the Mac app's `player/core/src/client.rs` calls them.
extension Client {
    /// Every kind in one answer.
    public func search(_ q: String, limit: Int, source: SearchSource = .youtube, includeVideos: Bool = false) async throws(ClientError) -> SearchAll {
        var query = [("q", q), ("kind", "all"), ("limit", String(limit))]
        if source != .youtube { query.append(("source", source.rawValue)) }
        if includeVideos { query.append(("videos", "1")) }
        return try await send(request("GET", "api/search", query: query))
    }

    /// One kind only (`songs`, `albums`, `artists` or `playlists`): the server answers a plain list.
    public func search(_ q: String, kind: String, limit: Int, source: SearchSource = .youtube, includeVideos: Bool = false) async throws(ClientError) -> [Track] {
        var query = [("q", q), ("kind", kind), ("limit", String(limit))]
        if source != .youtube { query.append(("source", source.rawValue)) }
        if includeVideos { query.append(("videos", "1")) }
        return try await send(request("GET", "api/search", query: query))
    }

    public func album(_ id: String) async throws(ClientError) -> Album {
        try await send(request("GET", "api/album/\(id)"))
    }

    public func artist(_ id: String) async throws(ClientError) -> Artist {
        try await send(request("GET", "api/artist/\(id)"))
    }

    public func playlist(_ id: String) async throws(ClientError) -> Playlist {
        try await send(request("GET", "api/playlist/\(id)"))
    }

    /// A list of songs that starts from this one ("Start radio").
    public func radio(_ videoId: String) async throws(ClientError) -> [Track] {
        try await send(request("GET", "api/radio/\(videoId)"))
    }

    /// What a pasted Spotify link lists.
    public func spotify(_ link: String) async throws(ClientError) -> SpotifyImport {
        try await send(request("GET", "api/spotify", query: [("link", link)]))
    }

    /// The Search page's call for a filter: all kinds (12 of each) or one kind (20), put into the same shape.
    public func search(_ q: String, filter: SearchFilter, source: SearchSource = .youtube, includeVideos: Bool = false) async throws(ClientError) -> SearchAll {
        guard let kind = filter.kind else { return try await search(q, limit: 12, source: source, includeVideos: includeVideos) }
        let list = try await search(q, kind: kind, limit: 20, source: source, includeVideos: includeVideos)
        switch filter {
        case .songs: return SearchAll(songs: list)
        case .albums: return SearchAll(albums: list)
        default: return SearchAll(artists: list)
        }
    }
}
