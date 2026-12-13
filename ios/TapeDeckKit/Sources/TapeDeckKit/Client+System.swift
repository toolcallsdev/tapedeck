import Foundation

/// The System page, the agent permissions and the onboarding's taste step, as the Mac app's
/// `player/core/src/client.rs` calls them.
extension Client {
    public func status() async throws(ClientError) -> Status {
        try await send(request("GET", "api/status"))
    }

    /// What agents may see and do. Anyone signed in can read it.
    public func permissions() async throws(ClientError) -> Permissions {
        try await send(request("GET", "api/permissions"))
    }

    /// Turn one agent permission on or off (owner account only). The answer is every permission as it now stands.
    public func setPermission(_ p: Permission, _ on: Bool) async throws(ClientError) -> Permissions {
        try await send(request("PUT", "api/permissions", json: Permissions.body(p, on)))
    }

    /// Which download jobs an agent may undo (owner account only).
    public func setUndo(_ scope: UndoScope) async throws(ClientError) -> Permissions {
        try await send(request("PUT", "api/permissions", json: Permissions.body(undo: scope)))
    }

    /// Ask the server to try YouTube's audio now. The answer carries no time: it is the check just made.
    public func checkStream() async throws(ClientError) -> YoutubeReach {
        try await send(request("POST", "api/check-stream", body: [:]))
    }

    /// How many download jobs are running and waiting, from the newest 50 jobs.
    public func queueCounts() async throws(ClientError) -> QueueCounts {
        let jobs: [JobState] = try await send(request("GET", "api/jobs", query: [("limit", "50")]))
        return QueueCounts(jobs: jobs)
    }

    /// Onboarding: artists to pick from, and the picks saved so far.
    public func tasteSuggest() async throws(ClientError) -> TasteSuggest {
        try await send(request("GET", "api/taste/suggest"))
    }

    /// Onboarding: save the picked artists (replaces earlier picks). Genius seeds a new listener's feed from them.
    public func tasteSeed(_ picks: [Pick]) async throws(ClientError) {
        struct Body: Encodable { let artists: [Pick] }
        let _: [String: Int] = try await send(request("POST", "api/taste/seed", json: Body(artists: picks)))
    }

    /// Onboarding: "Find another artist".
    public func tasteArtists(matching q: String) async throws(ClientError) -> [Track] {
        try await send(request("GET", "api/search", query: [("q", q), ("kind", "artists"), ("limit", String(TastePicks.cardLimit))]))
    }
}
