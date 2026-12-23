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
        QueueCounts(jobs: try await jobs(limit: 50))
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

    // MARK: privacy data & proxy controls

    public func privacySettings() async throws(ClientError) -> PrivacySettings {
        try await send(request("GET", "api/privacy/settings"))
    }

    public func setVisitorReporting(_ enabled: Bool) async throws(ClientError) -> PrivacySettings {
        try await send(request("PUT", "api/privacy/settings", json: ["visitor_reporting": enabled]), explained: true)
    }

    public func resetVisitorId() async throws(ClientError) -> PrivacySettings {
        try await send(request("POST", "api/privacy/visitor/reset", body: [:]))
    }

    public func resetTaste() async throws(ClientError) -> ResetTasteResult {
        try await send(request("POST", "api/privacy/reset-taste", body: [:]))
    }

    /// Download the signed-in account's full JSON export (`GET /api/export`).
    public func exportData() async throws(ClientError) -> (filename: String, data: Data) {
        let req = request("GET", "api/export")
        let data: Data, resp: URLResponse
        do { (data, resp) = try await session.data(for: req) } catch { throw .network(error.localizedDescription) }
        let http = resp as? HTTPURLResponse
        let status = http?.statusCode ?? 0
        switch status {
        case 200...299:
            let disp = http?.value(forHTTPHeaderField: "Content-Disposition") ?? ""
            let filename = disp.components(separatedBy: "filename=\"").dropFirst().first?
                .components(separatedBy: "\"").first
                .flatMap { $0.isEmpty ? nil : $0 } ?? "tapedeck-export.json"
            return (filename, data)
        case 400:
            let msg = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
            throw .rejected(msg.flatMap { $0.isEmpty ? nil : $0 } ?? "The server said 400.")
        case 401: throw .unauthorized
        case 404: throw .notFound
        default: throw .status(status)
        }
    }

    public func proxyStatus() async throws(ClientError) -> ProxyInfo {
        try await send(request("GET", "api/proxy"))
    }

    public func setProxy(_ url: String?) async throws(ClientError) -> ProxyInfo {
        try await send(request("PUT", "api/proxy", json: ProxyBody(url: url)))
    }

    public func testProxy(_ url: String?) async throws(ClientError) -> ProxyTestResult {
        try await send(request("POST", "api/proxy/test", json: ProxyBody(url: url)))
    }
}

/// Explicitly encodes `"url": null` when `url == nil` (synthesized `encodeIfPresent` omits the key, which the server rejects).
private struct ProxyBody: Encodable {
    let url: String?

    enum CodingKeys: String, CodingKey { case url }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(url, forKey: .url)
    }
}
