import Foundation

// Tapedeck's own playlists (people only; agent tokens get 403) and the library import, as the Mac app's
// `player/core/src/client.rs` calls them.

extension Client {
    /// A slot past any real one: the server sorts by slot, so the song lands last.
    public static let playlistEnd: Double = 1e9

    /// Longest a playlist read may take. The app repeats these reads every 1.5 s while an import runs, so a hung
    /// request must end before it holds the next one back (it comes back as `.network`, like no answer at all).
    public static let pollTimeout: TimeInterval = 15

    /// How long a library upload of `bytes` may wait before it counts as stalled: two minutes plus a slow 256 KB/s
    /// for the size. The Mac app limits the whole upload to this; here it is the longest silence on the connection.
    public static func uploadTimeout(bytes: Int) -> TimeInterval {
        TimeInterval(120 + max(0, bytes) / (256 * 1024))
    }

    struct PlaylistItemBody: Encodable {
        let track: Track
        let slot: Double
    }

    /// `POST /api/playlists/{pid}/items` body: the song, at the end of the list.
    static func playlistItemBody(_ track: Track) -> PlaylistItemBody {
        PlaylistItemBody(track: track, slot: playlistEnd)
    }

    /// An answer the app doesn't read (`{"ok": true}`).
    struct Done: Decodable {}

    public func myPlaylists() async throws(ClientError) -> [MyPlaylistRow] {
        try await send(request("GET", "api/my/playlists", timeout: Self.pollTimeout))
    }

    public func myPlaylist(_ id: String) async throws(ClientError) -> MyPlaylist {
        try await send(request("GET", "api/my/playlists/\(id)", timeout: Self.pollTimeout))
    }

    public func createPlaylist(name: String) async throws(ClientError) -> NewPlaylist {
        try await send(request("POST", "api/my/playlists", body: ["name": name]))
    }

    public func renamePlaylist(_ id: String, name: String) async throws(ClientError) {
        let _: Done = try await send(request("PUT", "api/my/playlists/\(id)", body: ["name": name]))
    }

    public func deletePlaylist(_ id: String) async throws(ClientError) {
        let _: Done = try await send(request("DELETE", "api/my/playlists/\(id)"))
    }

    /// A YouTube Music, Spotify or Apple Music link becomes a playlist; when the server won't (a link it can't read, another
    /// import still running), `.rejected` says why.
    /// `into` (Retry): the stopped import to fill up instead; an older server doesn't know it and makes a new playlist.
    public func importPlaylist(link: String, into: String? = nil) async throws(ClientError) -> ImportStarted {
        var body = ["link": link]
        body["into"] = into
        return try await send(request("POST", "api/my/playlists/import", body: body), explained: true)
    }

    /// Append a song to the end of playlist `pid`.
    @discardableResult
    public func addToPlaylist(_ pid: String, _ track: Track) async throws(ClientError) -> NewItem {
        try await send(request("POST", "api/playlists/\(pid)/items", json: Self.playlistItemBody(track)))
    }

    public func removeFromPlaylist(_ pid: String, item: Int) async throws(ClientError) {
        let _: Done = try await send(request("DELETE", "api/playlists/\(pid)/items/\(item)"))
    }

    /// The latest library import (`nil` before the first one).
    public func libraryImport() async throws(ClientError) -> ImportJob? {
        try await send(request("GET", "api/my/import"))
    }

    /// Start a library import from an account export: the zip as it is, or files picked out of a folder.
    public func importLibrary(_ upload: Upload) async throws(ClientError) -> ImportJob {
        // A stalled upload (the phone slept, Wi-Fi went) must end, or the one-upload-at-a-time rule blocks every
        // later import.
        var r = request("POST", "api/my/import", timeout: Self.uploadTimeout(bytes: upload.sendSize))
        let data: Data, resp: URLResponse
        do {
            switch upload {
            case .zip(let url, _):
                // Streamed from disk: a Takeout zip can be gigabytes.
                r.setValue("application/zip", forHTTPHeaderField: "Content-Type")
                (data, resp) = try await session.upload(for: r, fromFile: url)
            case .files(let files, let zips, _):
                // Paths are JSON keys here, so they go through JSONSerialization: the snake_case encoder would
                // rewrite them.
                r.setValue("application/json", forHTTPHeaderField: "Content-Type")
                let body: [String: Any] = ["files": files, "zips": zips.mapValues { $0.base64EncodedString() }]
                r.httpBody = try JSONSerialization.data(withJSONObject: body)
                (data, resp) = try await session.data(for: r)
            }
        } catch {
            throw .network(error.localizedDescription)
        }
        let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
        switch status {
        case 200...299:
            do { return try Self.decoder.decode(ImportJob.self, from: data) } catch { throw .decode(String(describing: error)) }
        case 401: throw .unauthorized
        case 404: throw .notFound
        case 400...499:
            // A refusal the server explained (not the owner, an import already running, a file it can't read):
            // the person sees its words.
            let said = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
            if let said, !said.isEmpty { throw .rejected(said) }
            throw .status(status)
        default: throw .status(status)
        }
    }
}
