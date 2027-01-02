import Foundation

// Aurral client models: Taste Exclusions/Blocklist, Editable Flows, and Bridge Two Songs.
// All optional fields decode with safe defaults so older servers work with zero errors.

/// `GET/POST/DELETE /api/taste/exclusions`: exclude a `"track"` or `"playlist"` from taste calculations.
public struct TasteExclusion: Codable, Equatable, Hashable, Sendable {
    public var id: Int?
    /// `"track"` | `"playlist"`
    public var kind: String
    public var targetId: String
    public var created: Double?

    public init(id: Int? = nil, kind: String, targetId: String, created: Double? = nil) {
        self.id = id
        self.kind = kind
        self.targetId = targetId
        self.created = created
    }

    enum CodingKeys: String, CodingKey { case id, kind, targetId, created = "createdAt" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(Int.self, forKey: .id)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? ""
        targetId = try c.decodeIfPresent(String.self, forKey: .targetId) ?? ""
        created = try c.decodeIfPresent(Double.self, forKey: .created)
    }
}

/// `GET/POST/DELETE /api/taste/blocklist`: block an `"artist"` or `"genre"` from recommendations.
public struct TasteBlockItem: Codable, Equatable, Hashable, Sendable {
    public var id: Int?
    /// `"artist"` | `"genre"`
    public var kind: String
    public var key: String
    public var label: String
    public var created: Double?

    public init(id: Int? = nil, kind: String, key: String, label: String, created: Double? = nil) {
        self.id = id
        self.kind = kind
        self.key = key
        self.label = label
        self.created = created
    }

    enum CodingKeys: String, CodingKey { case id, kind, key, label, created = "createdAt" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(Int.self, forKey: .id)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? ""
        key = try c.decodeIfPresent(String.self, forKey: .key) ?? ""
        label = try c.decodeIfPresent(String.self, forKey: .label) ?? key
        created = try c.decodeIfPresent(Double.self, forKey: .created)
    }
}

/// How much of a Flow each source fills (`flows.py` `FLOW_SOURCES`): shares, which the server brings to 100.
public struct FlowMixWeights: Codable, Equatable, Sendable {
    public var discover: Double
    public var library: Double
    public var trending: Double
    public var artistsTags: Double
    public var newReleases: Double
    public var favorites: Double

    public init(discover: Double = 34, library: Double = 33, trending: Double = 33, artistsTags: Double = 0,
                newReleases: Double = 0, favorites: Double = 0) {
        self.discover = discover; self.library = library; self.trending = trending
        self.artistsTags = artistsTags; self.newReleases = newReleases; self.favorites = favorites
    }

    enum CodingKeys: String, CodingKey { case discover, library, trending, artistsTags, newReleases, favorites }

    /// A source the answer leaves out has no share; an empty mix is the server's default one.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        guard !c.allKeys.isEmpty else { self.init(); return }
        self.init(discover: try c.decodeIfPresent(Double.self, forKey: .discover) ?? 0,
                  library: try c.decodeIfPresent(Double.self, forKey: .library) ?? 0,
                  trending: try c.decodeIfPresent(Double.self, forKey: .trending) ?? 0,
                  artistsTags: try c.decodeIfPresent(Double.self, forKey: .artistsTags) ?? 0,
                  newReleases: try c.decodeIfPresent(Double.self, forKey: .newReleases) ?? 0,
                  favorites: try c.decodeIfPresent(Double.self, forKey: .favorites) ?? 0)
    }

    public var total: Double { [discover, library, trending, artistsTags, newReleases, favorites].reduce(0) { $0 + max(0, $1) } }

    /// A source's part of the whole, in percent (0 when nothing is turned up).
    public func percent(_ source: KeyPath<FlowMixWeights, Double>) -> Int {
        total > 0 ? Int((max(0, self[keyPath: source]) / total * 100).rounded()) : 0
    }
}

/// What a Flow is made of: the fields of `flows.py` `normalize_flow_config`, as `POST /api/flows` and
/// `PUT /api/flows/{id}` take them. The server sends them flat, beside the Flow's id, name and songs.
public struct FlowRecipe: Codable, Equatable, Sendable {
    public var name: String
    public var template: String?
    public var size: Int
    public var mix: FlowMixWeights
    public var seedArtists: [String]
    public var includeTags: [String]
    public var skipTags: [String]
    public var yearMin: Int?
    public var yearMax: Int?
    /// Songs past an artist's ten most played.
    public var deeperCuts: Bool
    /// Plays of this Flow's songs don't shape the taste profile.
    public var excludeFromTaste: Bool

    public init(name: String = "", template: String? = nil, size: Int = 30, mix: FlowMixWeights = FlowMixWeights(),
                seedArtists: [String] = [], includeTags: [String] = [], skipTags: [String] = [],
                yearMin: Int? = nil, yearMax: Int? = nil, deeperCuts: Bool = false, excludeFromTaste: Bool = false) {
        self.name = name; self.template = template; self.size = size; self.mix = mix
        self.seedArtists = seedArtists; self.includeTags = includeTags; self.skipTags = skipTags
        self.yearMin = yearMin; self.yearMax = yearMax; self.deeperCuts = deeperCuts; self.excludeFromTaste = excludeFromTaste
    }

    enum CodingKeys: String, CodingKey {
        case name, template, size, mix, seedArtists, includeTags, skipTags, yearMin, yearMax, deeperCuts, excludeFromTaste
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        template = try c.decodeIfPresent(String.self, forKey: .template)
        size = try c.decodeIfPresent(Int.self, forKey: .size) ?? 30
        mix = try c.decodeIfPresent(FlowMixWeights.self, forKey: .mix) ?? FlowMixWeights()
        seedArtists = try c.decodeIfPresent([String].self, forKey: .seedArtists) ?? []
        includeTags = try c.decodeIfPresent([String].self, forKey: .includeTags) ?? []
        skipTags = try c.decodeIfPresent([String].self, forKey: .skipTags) ?? []
        yearMin = try c.decodeIfPresent(Int.self, forKey: .yearMin)
        yearMax = try c.decodeIfPresent(Int.self, forKey: .yearMax)
        deeperCuts = try c.decodeIfPresent(Bool.self, forKey: .deeperCuts) ?? false
        excludeFromTaste = try c.decodeIfPresent(Bool.self, forKey: .excludeFromTaste) ?? false
    }

    /// The years are sent as null when there are none: a field left out keeps its old value on the server. The schedule
    /// isn't edited here, so it is left out and stays as it is.
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(name, forKey: .name)
        try c.encodeIfPresent(template, forKey: .template)
        try c.encode(size, forKey: .size)
        try c.encode(mix, forKey: .mix)
        try c.encode(seedArtists, forKey: .seedArtists)
        try c.encode(includeTags, forKey: .includeTags)
        try c.encode(skipTags, forKey: .skipTags)
        try c.encode(yearMin, forKey: .yearMin)
        try c.encode(yearMax, forKey: .yearMax)
        try c.encode(deeperCuts, forKey: .deeperCuts)
        try c.encode(excludeFromTaste, forKey: .excludeFromTaste)
    }

    /// The same songs would come out: only the name or the taste switch differs.
    public func picksTheSame(as other: FlowRecipe) -> Bool {
        var a = self, b = other
        a.name = ""; b.name = ""; a.excludeFromTaste = false; b.excludeFromTaste = false
        return a == b
    }
}

/// A row of `GET /api/flows`.
public struct FlowSummary: Decodable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var count: Int
    public var covers: [String]
    public var refreshedAt: Double?
    public var recipe: FlowRecipe

    public init(id: String, name: String, count: Int = 0, covers: [String] = [], refreshedAt: Double? = nil,
                recipe: FlowRecipe = FlowRecipe()) {
        self.id = id; self.name = name; self.count = count; self.covers = covers; self.refreshedAt = refreshedAt; self.recipe = recipe
    }

    enum CodingKeys: String, CodingKey { case id, name, trackCount, covers, lastRefreshed }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        count = try c.decodeIfPresent(Int.self, forKey: .trackCount) ?? 0
        covers = try c.decodeIfPresent([String].self, forKey: .covers) ?? []
        refreshedAt = try c.decodeIfPresent(Double.self, forKey: .lastRefreshed)
        recipe = try FlowRecipe(from: decoder)
    }
}

/// One track inside a Flow, carrying an optional explanation (`reason`).
/// Decodes both flattened `{ title, artists, ..., reason }` and nested `{ track: {...}, reason }`.
public struct FlowTrack: Codable, Equatable, Sendable {
    public var track: Track
    public var reason: String?
    public var source: String?

    public init(track: Track, reason: String? = nil, source: String? = nil) {
        self.track = track
        self.reason = reason
        self.source = source
    }

    enum CodingKeys: String, CodingKey { case track, reason, source }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        reason = try c.decodeIfPresent(String.self, forKey: .reason)
        source = try c.decodeIfPresent(String.self, forKey: .source)
        if let nested = try c.decodeIfPresent(Track.self, forKey: .track) {
            track = nested
        } else {
            track = try Track(from: decoder)
        }
    }

    public func encode(to encoder: Encoder) throws {
        try track.encode(to: encoder)
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encodeIfPresent(reason, forKey: .reason)
        try c.encodeIfPresent(source, forKey: .source)
    }
}

/// One Flow with its songs (`GET` and `PUT /api/flows/{id}`, `POST /api/flows`, `POST /api/flows/{id}/refresh`).
public struct FlowDetail: Decodable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var recipe: FlowRecipe
    public var tracks: [FlowTrack]
    public var refreshedAt: Double?

    public init(id: String, name: String, recipe: FlowRecipe = FlowRecipe(), tracks: [FlowTrack] = [], refreshedAt: Double? = nil) {
        self.id = id; self.name = name; self.recipe = recipe; self.tracks = tracks; self.refreshedAt = refreshedAt
    }

    enum CodingKeys: String, CodingKey { case id, name, tracks, lastRefreshed }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        recipe = try FlowRecipe(from: decoder)
        tracks = try c.decodeIfPresent([FlowTrack].self, forKey: .tracks) ?? []
        refreshedAt = try c.decodeIfPresent(Double.self, forKey: .lastRefreshed)
    }

    /// The first four different covers, for its art.
    public var covers: [String] {
        var seen = Set<String>()
        return Array(tracks.compactMap(\.track.cover).filter { !$0.isEmpty && seen.insert($0).inserted }.prefix(4))
    }
}

/// A starter Flow the server offers.
public struct FlowTemplate: Decodable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var description: String?
    public var recipe: FlowRecipe

    public init(id: String, name: String, description: String? = nil, recipe: FlowRecipe = FlowRecipe()) {
        self.id = id; self.name = name; self.description = description; self.recipe = recipe
    }

    enum CodingKeys: String, CodingKey { case id, name, description }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        description = try c.decodeIfPresent(String.self, forKey: .description)
        recipe = try FlowRecipe(from: decoder)
        recipe.template = id
    }
}

/// Response for `GET /api/flows` (accepts both `{ flows, templates }` and a bare `[FlowSummary]`).
public struct FlowsResponse: Decodable, Equatable, Sendable {
    public var flows: [FlowSummary]
    public var templates: [FlowTemplate]

    public init(flows: [FlowSummary] = [], templates: [FlowTemplate] = []) {
        self.flows = flows
        self.templates = templates
    }

    enum CodingKeys: String, CodingKey { case flows, templates }

    public init(from decoder: Decoder) throws {
        if let list = try? [FlowSummary](from: decoder) {
            flows = list
            templates = []
            return
        }
        let c = try decoder.container(keyedBy: CodingKeys.self)
        flows = try c.decodeIfPresent([FlowSummary].self, forKey: .flows) ?? []
        templates = try c.decodeIfPresent([FlowTemplate].self, forKey: .templates) ?? []
    }
}

/// Request payload for `POST /api/bridge`.
public struct BridgeRequest: Codable, Equatable, Sendable {
    public var fromId: String
    public var toId: String
    public var length: Int
    public var avoid: [String]

    public init(fromId: String, toId: String, length: Int = 10, avoid: [String] = []) {
        self.fromId = fromId
        self.toId = toId
        self.length = min(max(length, 5), 20)
        self.avoid = avoid
    }
}

/// Result of `POST /api/bridge`.
public struct BridgeResult: Codable, Equatable, Sendable {
    public var tracks: [Track]
    public var from: Track?
    public var to: Track?
    public var source: String?

    public init(tracks: [Track] = [], from: Track? = nil, to: Track? = nil, source: String? = nil) {
        self.tracks = tracks
        self.from = from
        self.to = to
        self.source = source
    }

    enum CodingKeys: String, CodingKey { case tracks, from, to, source }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        tracks = try c.decodeIfPresent([Track].self, forKey: .tracks) ?? []
        from = try c.decodeIfPresent(Track.self, forKey: .from)
        to = try c.decodeIfPresent(Track.self, forKey: .to)
        source = try c.decodeIfPresent(String.self, forKey: .source)
    }
}
