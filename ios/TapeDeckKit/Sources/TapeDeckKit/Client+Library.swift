import Foundation

// Library, Likes and download jobs, as the Mac app's `player/core/src/client.rs` calls them.
//
// Who may do what is the server's decision (`src/tapedeck/service.py`). A person sees a `job` on each library
// row; a person who isn't the owner sees only the jobs they started and may undo only those (403 otherwise).
// Undo of a job that is still queued or running answers 409. These arrive here as `ClientError.status`; a refused download
// arrives in the server's own words.
extension Client {
    /// The songs downloaded into the server's Navidrome library, newest first.
    public func library(limit: Int = 5000) async throws(ClientError) -> [Track] {
        var rows: [Track] = try await send(request("GET", "api/library", query: [("limit", String(limit))]))
        // The server leaves `owned` out of these rows: every one of them is a file in the library.
        for i in rows.indices { rows[i].owned = true }
        return rows
    }

    /// The account's liked songs.
    public func likes() async throws(ClientError) -> [Track] {
        try await send(request("GET", "api/likes"))
    }

    /// Download jobs, newest first.
    public func jobs(limit: Int = 50) async throws(ClientError) -> [Job] {
        try await send(request("GET", "api/jobs", query: [("limit", String(limit))]))
    }

    /// Start one job that downloads `items` into the server's Navidrome library. The answer is the new job.
    @discardableResult
    public func download(_ items: [DownloadItem]) async throws(ClientError) -> Job {
        struct Body: Encodable { let items: [DownloadItem] }
        return try await send(request("POST", "api/downloads", json: Body(items: items)), explained: true)
    }

    /// Remove the files a finished job added. The answer is how many files were removed.
    @discardableResult
    public func undoJob(_ id: Int) async throws(ClientError) -> Int {
        struct Answer: Decodable { var removed: Int? }
        let answer: Answer = try await send(request("POST", "api/jobs/\(id)/undo", body: [:]))
        return answer.removed ?? 0
    }
}
