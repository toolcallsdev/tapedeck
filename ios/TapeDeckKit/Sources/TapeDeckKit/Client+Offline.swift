import Foundation

extension Client {
    /// The songs to download for a feed or search item: the song itself, or the songs of an album or playlist
    /// (`GET api/album/{id}`, `GET api/playlist/{id}`, as the Mac app's client asks). Artists download nothing.
    public func songsToDownload(_ item: Track) async throws(ClientError) -> [Track] {
        struct Songs: Decodable { let tracks: [Track] }
        switch item.kind {
        case .song:
            return [item]
        case .album:
            guard let id = item.albumId, !id.isEmpty else { return [] }
            let album: Songs = try await send(request("GET", "api/album/\(id)"), explained: true)
            return album.tracks
        case .playlist:
            guard let id = item.playlistId, !id.isEmpty else { return [] }
            let playlist: Songs = try await send(request("GET", "api/playlist/\(id)"), explained: true)
            return playlist.tracks
        case .artist:
            return []
        }
    }
}
