import Foundation

/// Aurral server client methods: Taste Exclusions/Blocklist, Editable Flows, Bridge Two Songs, and Smart Repeat.
extension Client {
    private static func safeSegment(_ id: String) -> String {
        String(id.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
    }

    private func deleteJSON<B: Encodable>(_ path: String, query: [(String, String)], json: B) -> URLRequest {
        var r = request("DELETE", path, query: query)
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.httpBody = try? Self.encoder.encode(json)
        return r
    }

    // MARK: Taste Exclusions & Blocklist

    private struct ExclusionsEnvelope: Decodable {
        let list: [TasteExclusion]
        enum CodingKeys: String, CodingKey { case exclusions, items }
        init(from decoder: Decoder) throws {
            if let arr = try? [TasteExclusion](from: decoder) {
                list = arr
                return
            }
            let c = try decoder.container(keyedBy: CodingKeys.self)
            list = try c.decodeIfPresent([TasteExclusion].self, forKey: .exclusions)
                ?? c.decodeIfPresent([TasteExclusion].self, forKey: .items)
                ?? []
        }
    }

    private struct BlocklistEnvelope: Decodable {
        let list: [TasteBlockItem]
        enum CodingKeys: String, CodingKey { case blocklist, items }
        init(from decoder: Decoder) throws {
            if let arr = try? [TasteBlockItem](from: decoder) {
                list = arr
                return
            }
            let c = try decoder.container(keyedBy: CodingKeys.self)
            list = try c.decodeIfPresent([TasteBlockItem].self, forKey: .blocklist)
                ?? c.decodeIfPresent([TasteBlockItem].self, forKey: .items)
                ?? []
        }
    }

    public func tasteExclusions() async throws(ClientError) -> [TasteExclusion] {
        let env: ExclusionsEnvelope = try await send(request("GET", "api/taste/exclusions"))
        return env.list
    }

    public func addTasteExclusion(kind: String, targetId: String) async throws(ClientError) {
        struct Body: Encodable { let kind: String; let targetId: String }
        let _: Done = try await send(request("POST", "api/taste/exclusions", json: Body(kind: kind, targetId: targetId)), explained: true)
    }

    public func removeTasteExclusion(kind: String, targetId: String) async throws(ClientError) {
        struct Body: Encodable { let kind: String; let targetId: String }
        let _: Done = try await send(
            deleteJSON("api/taste/exclusions", query: [("kind", kind), ("target_id", targetId)], json: Body(kind: kind, targetId: targetId)),
            explained: true
        )
    }

    public func tasteBlocklist() async throws(ClientError) -> [TasteBlockItem] {
        let env: BlocklistEnvelope = try await send(request("GET", "api/taste/blocklist"))
        return env.list
    }

    public func addTasteBlock(kind: String, key: String, label: String) async throws(ClientError) {
        struct Body: Encodable { let kind: String; let key: String; let label: String }
        let _: Done = try await send(request("POST", "api/taste/blocklist", json: Body(kind: kind, key: key, label: label)), explained: true)
    }

    public func removeTasteBlock(kind: String, key: String) async throws(ClientError) {
        struct Body: Encodable { let kind: String; let key: String }
        let _: Done = try await send(
            deleteJSON("api/taste/blocklist", query: [("kind", kind), ("key", key)], json: Body(kind: kind, key: key)),
            explained: true
        )
    }

    // MARK: Editable Flows

    public func flows() async throws(ClientError) -> FlowsResponse {
        try await send(request("GET", "api/flows"))
    }

    public func createFlow(_ recipe: FlowRecipe) async throws(ClientError) -> FlowDetail {
        try await send(request("POST", "api/flows", json: recipe), explained: true)
    }

    public func createFlow(template templateId: String) async throws(ClientError) -> FlowDetail {
        try await send(request("POST", "api/flows", body: ["template": templateId]), explained: true)
    }

    public func flow(_ id: String) async throws(ClientError) -> FlowDetail {
        try await send(request("GET", "api/flows/\(Self.safeSegment(id))"), explained: true)
    }

    public func updateFlow(_ id: String, recipe: FlowRecipe) async throws(ClientError) -> FlowDetail {
        try await send(request("PUT", "api/flows/\(Self.safeSegment(id))", json: recipe), explained: true)
    }

    public func deleteFlow(_ id: String) async throws(ClientError) {
        let _: Done = try await send(request("DELETE", "api/flows/\(Self.safeSegment(id))"), explained: true)
    }

    public func refreshFlow(_ id: String) async throws(ClientError) -> FlowDetail {
        try await send(request("POST", "api/flows/\(Self.safeSegment(id))/refresh", body: [:]), explained: true)
    }

    public func saveFlow(_ id: String, name: String? = nil) async throws(ClientError) -> NewPlaylist {
        let body: [String: String] = name.map { $0.trimmingCharacters(in: .whitespaces) }.flatMap { $0.isEmpty ? nil : ["name": $0] } ?? [:]
        return try await send(request("POST", "api/flows/\(Self.safeSegment(id))/save", body: body), explained: true)
    }

    // MARK: Bridge Two Songs

    private struct SeedsEnvelope: Decodable {
        let list: [Track]
        enum CodingKeys: String, CodingKey { case seeds, tracks }
        init(from decoder: Decoder) throws {
            if let arr = try? [Track](from: decoder) {
                list = arr
                return
            }
            let c = try decoder.container(keyedBy: CodingKeys.self)
            list = try c.decodeIfPresent([Track].self, forKey: .seeds)
                ?? c.decodeIfPresent([Track].self, forKey: .tracks)
                ?? []
        }
    }

    public func bridgeSeeds(query: String) async throws(ClientError) -> [Track] {
        let env: SeedsEnvelope = try await send(request("GET", "api/bridge/seeds", query: [("q", query)]))
        return env.list
    }

    public func bridge(fromId: String, toId: String, length: Int = 10, avoid: [String] = []) async throws(ClientError) -> BridgeResult {
        try await send(
            request("POST", "api/bridge", json: BridgeRequest(fromId: fromId, toId: toId, length: length, avoid: avoid)),
            explained: true
        )
    }

    // MARK: Smart Repeat

    private struct SmartRepeatEnvelope: Decodable {
        let plan: SmartRepeatPlan
        enum CodingKeys: String, CodingKey { case plan }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            if c.contains(.plan) {
                plan = try c.decodeIfPresent(SmartRepeatPlan.self, forKey: .plan) ?? SmartRepeatPlan()
            } else {
                plan = try SmartRepeatPlan(from: decoder)
            }
        }
    }

    /// `GET /api/track/{id}/smart-repeat`. Returns an unavailable plan cleanly on 404 (older servers).
    public func smartRepeat(videoId: String) async throws(ClientError) -> SmartRepeatPlan {
        do {
            let env: SmartRepeatEnvelope = try await send(request("GET", "api/track/\(Self.safeSegment(videoId))/smart-repeat"))
            return env.plan
        } catch .notFound {
            return SmartRepeatPlan()
        }
    }
}
