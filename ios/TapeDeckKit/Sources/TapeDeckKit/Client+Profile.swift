import Foundation

// Profile, History, Privacy and the account's Backrooms link, as the Mac app's `player/core/src/client.rs` calls them.

private struct Removed: Decodable { let removed: Int }
private struct Shared: Decodable { let shared: Bool }

/// JSON `null` for a value that is missing.
private func orNull(_ v: Any?) -> Any { v ?? NSNull() }

extension Client {
    /// A request whose JSON body has values that aren't strings (`Client.request` takes only strings).
    private func jsonRequest(_ method: String, _ path: String, _ body: [String: Any]) -> URLRequest {
        var r = request(method, path)
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.httpBody = try? JSONSerialization.data(withJSONObject: body)
        return r
    }

    // MARK: Profile

    public func profile() async throws(ClientError) -> Profile {
        try await send(request("GET", "api/profile"))
    }

    /// Edit profile: the display name (not the sign-in username). Returns the name as the server saved it.
    public func setDisplayName(_ name: String) async throws(ClientError) -> String {
        let saved: [String: String] = try await send(request("PUT", "api/profile", body: ["display_name": name]))
        return saved["display_name"] ?? name
    }

    /// Your top artists, most played first.
    public func taste() async throws(ClientError) -> [TasteArtist] {
        try await send(request("GET", "api/taste"))
    }

    // MARK: History

    /// This account's events, newest first.
    public func history(limit: Int = 200) async throws(ClientError) -> [HistoryEntry] {
        try await send(request("GET", "api/history", query: [("limit", String(limit))]))
    }

    /// Removes one entry, or with no id all listening history (likes and dislikes stay). Returns how many went.
    @discardableResult
    public func removeHistory(id: Int? = nil) async throws(ClientError) -> Int {
        let r: Removed = try await send(request("DELETE", id.map { "api/history/\($0)" } ?? "api/history"))
        return r.removed
    }

    // MARK: Privacy

    /// What is hidden from agents (the owner account only; anyone else gets 403).
    public func privateRules() async throws(ClientError) -> [PrivateRule] {
        try await send(request("GET", "api/private"))
    }

    /// Hide from agents. The same body as the web player: a song is `key: video id`; an album is `key: album id,
    /// ref: title`; an artist is `key: name, ref: artist id`.
    @discardableResult
    public func addPrivateRule(kind: String, key: String, ref: String? = nil, label: String) async throws(ClientError) -> PrivateRule {
        try await send(jsonRequest("POST", "api/private", ["kind": kind, "key": key, "ref": orNull(ref), "label": label]))
    }

    public func removePrivateRule(id: Int) async throws(ClientError) {
        let _: [String: Bool] = try await send(request("DELETE", "api/private/\(id)"))
    }

    public func permissions() async throws(ClientError) -> Permissions {
        try await send(request("GET", "api/permissions"))
    }

    /// Turn one agent permission on or off (the owner account only).
    public func setPermission(_ p: Permission, _ on: Bool) async throws(ClientError) -> Permissions {
        try await send(jsonRequest("PUT", "api/permissions", [p.rawValue: on]))
    }

    /// Which download jobs an agent may undo: "off", "own" or "all".
    public func setUndo(_ who: String) async throws(ClientError) -> Permissions {
        try await send(request("PUT", "api/permissions", body: ["undo": who]))
    }

    // MARK: Backrooms (the server holds the account's link; no route returns its token)

    public func backrooms() async throws(ClientError) -> BackroomsStatus {
        try await send(request("GET", "api/backrooms"))
    }

    /// Hands the server a Backrooms link, so every device on the account shares through it.
    public func adoptBackrooms(base: String, token: String, username: String, paused: Bool) async throws(ClientError) -> BackroomsStatus {
        try await send(jsonRequest("PUT", "api/backrooms", ["base": base, "token": token, "username": username, "paused": paused]))
    }

    /// Removes the server's copy of the link.
    public func forgetBackrooms() async throws(ClientError) -> BackroomsStatus {
        try await send(request("DELETE", "api/backrooms"))
    }

    /// Tells the server what this device plays (`nil`: nothing). The server checks the privacy rules and passes on
    /// only changes. Returns whether friends see it.
    @discardableResult
    public func reportNow(_ now: NowPlaying?) async throws(ClientError) -> Bool {
        var song: Any = NSNull()
        if let now {
            song = ["video_id": now.videoId, "title": now.title, "artist": orNull(now.artist), "album": orNull(now.album),
                    "position_ms": now.positionMs, "duration_ms": orNull(now.durationMs), "paused": now.paused] as [String: Any]
        }
        let r: Shared = try await send(jsonRequest("POST", "api/backrooms/now", ["now": song]))
        return r.shared
    }

    /// One song by its id, for Listen Along and song links.
    public func listenAlongTrack(_ videoId: String) async throws(ClientError) -> Track {
        try await send(request("GET", "api/track/\(videoId)"))
    }
}
