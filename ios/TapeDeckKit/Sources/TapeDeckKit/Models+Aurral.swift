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

    enum CodingKeys: String, CodingKey { case id, kind, targetId, created }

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

    enum CodingKeys: String, CodingKey { case id, kind, key, label, created }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(Int.self, forKey: .id)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? ""
        key = try c.decodeIfPresent(String.self, forKey: .key) ?? ""
        label = try c.decodeIfPresent(String.self, forKey: .label) ?? key
        created = try c.decodeIfPresent(Double.self, forKey: .created)
    }
}

/// Relative mix weights for an editable Flow (`lib/flows.ts` `FlowMix`).
public struct FlowMixWeights: Codable, Equatable, Sendable {
    public var discover: Double
    public var mix: Double
    public var trending: Double
    public var focus: Double
    public var newReleases: Double
    public var favorites: Double

    public init(
        discover: Double = 34,
        mix: Double = 33,
        trending: Double = 33,
        focus: Double = 0,
        newReleases: Double = 0,
        favorites: Double = 0
    ) {
        self.discover = discover
        self.mix = mix
        self.trending = trending
        self.focus = focus
        self.newReleases = newReleases
        self.favorites = favorites
    }

    enum CodingKeys: String, CodingKey { case discover, mix, trending, focus, newReleases, favorites }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        discover = try c.decodeIfPresent(Double.self, forKey: .discover) ?? 34
        mix = try c.decodeIfPresent(Double.self, forKey: .mix) ?? 33
        trending = try c.decodeIfPresent(Double.self, forKey: .trending) ?? 33
        focus = try c.decodeIfPresent(Double.self, forKey: .focus) ?? 0
        newReleases = try c.decodeIfPresent(Double.self, forKey: .newReleases) ?? 0
        favorites = try c.decodeIfPresent(Double.self, forKey: .favorites) ?? 0
    }
}

/// Editable Flow recipe (`POST /api/flows`, `PUT /api/flows/{id}`).
public struct FlowRecipe: Codable, Equatable, Sendable {
    public var id: String?
    public var name: String
    public var description: String?
    public var template: String?
    public var size: Int
    public var mix: FlowMixWeights
    public var genres: [String]
    public var artists: [String]
    public var excludeArtists: [String]
    public var yearFrom: Int?
    public var yearTo: Int?
    public var scheduleDays: [Int]
    public var scheduleTime: String?

    public init(
        id: String? = nil,
        name: String = "",
        description: String? = nil,
        template: String? = nil,
        size: Int = 30,
        mix: FlowMixWeights = FlowMixWeights(),
        genres: [String] = [],
        artists: [String] = [],
        excludeArtists: [String] = [],
        yearFrom: Int? = nil,
        yearTo: Int? = nil,
        scheduleDays: [Int] = [],
        scheduleTime: String? = nil
    ) {
        self.id = id
        self.name = name
        self.description = description
        self.template = template
        self.size = size
        self.mix = mix
        self.genres = genres
        self.artists = artists
        self.excludeArtists = excludeArtists
        self.yearFrom = yearFrom
        self.yearTo = yearTo
        self.scheduleDays = scheduleDays
        self.scheduleTime = scheduleTime
    }

    enum CodingKeys: String, CodingKey {
        case id, name, description, template, size, mix, genres, artists, excludeArtists
        case yearFrom, yearTo, scheduleDays, scheduleTime
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        description = try c.decodeIfPresent(String.self, forKey: .description)
        template = try c.decodeIfPresent(String.self, forKey: .template)
        size = try c.decodeIfPresent(Int.self, forKey: .size) ?? 30
        mix = try c.decodeIfPresent(FlowMixWeights.self, forKey: .mix) ?? FlowMixWeights()
        genres = try c.decodeIfPresent([String].self, forKey: .genres) ?? []
        artists = try c.decodeIfPresent([String].self, forKey: .artists) ?? []
        excludeArtists = try c.decodeIfPresent([String].self, forKey: .excludeArtists) ?? []
        yearFrom = try c.decodeIfPresent(Int.self, forKey: .yearFrom)
        yearTo = try c.decodeIfPresent(Int.self, forKey: .yearTo)
        scheduleDays = try c.decodeIfPresent([Int].self, forKey: .scheduleDays) ?? []
        scheduleTime = try c.decodeIfPresent(String.self, forKey: .scheduleTime)
    }
}

/// Summary row in `GET /api/flows`.
public struct FlowSummary: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var description: String?
    public var template: String?
    public var count: Int
    public var covers: [String]
    public var refreshedAt: Double?
    public var recipe: FlowRecipe?

    public init(
        id: String,
        name: String,
        description: String? = nil,
        template: String? = nil,
        count: Int = 0,
        covers: [String] = [],
        refreshedAt: Double? = nil,
        recipe: FlowRecipe? = nil
    ) {
        self.id = id
        self.name = name
        self.description = description
        self.template = template
        self.count = count
        self.covers = covers
        self.refreshedAt = refreshedAt
        self.recipe = recipe
    }

    enum CodingKeys: String, CodingKey {
        case id, name, description, template, count, covers, refreshedAt, recipe
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        description = try c.decodeIfPresent(String.self, forKey: .description)
        template = try c.decodeIfPresent(String.self, forKey: .template)
        count = try c.decodeIfPresent(Int.self, forKey: .count) ?? 0
        covers = try c.decodeIfPresent([String].self, forKey: .covers) ?? []
        refreshedAt = try c.decodeIfPresent(Double.self, forKey: .refreshedAt)
        recipe = try c.decodeIfPresent(FlowRecipe.self, forKey: .recipe)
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

/// Full Flow payload (`GET/POST/PUT /api/flows/{id}`, `POST /api/flows/{id}/refresh`).
public struct FlowDetail: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var description: String?
    public var recipe: FlowRecipe
    public var tracks: [FlowTrack]
    public var refreshedAt: Double?

    public init(
        id: String,
        name: String,
        description: String? = nil,
        recipe: FlowRecipe = FlowRecipe(),
        tracks: [FlowTrack] = [],
        refreshedAt: Double? = nil
    ) {
        self.id = id
        self.name = name
        self.description = description
        self.recipe = recipe
        self.tracks = tracks
        self.refreshedAt = refreshedAt
    }

    enum CodingKeys: String, CodingKey {
        case id, name, description, recipe, tracks, refreshedAt
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        description = try c.decodeIfPresent(String.self, forKey: .description)
        recipe = try c.decodeIfPresent(FlowRecipe.self, forKey: .recipe) ?? FlowRecipe(id: id, name: name)
        tracks = try c.decodeIfPresent([FlowTrack].self, forKey: .tracks) ?? []
        refreshedAt = try c.decodeIfPresent(Double.self, forKey: .refreshedAt)
    }
}

/// A starter template returned alongside flows for one-click Flow creation.
public struct FlowTemplate: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var description: String?
    public var recipe: FlowRecipe

    public init(id: String, name: String, description: String? = nil, recipe: FlowRecipe = FlowRecipe()) {
        self.id = id
        self.name = name
        self.description = description
        self.recipe = recipe
    }

    enum CodingKeys: String, CodingKey { case id, name, description, recipe }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        description = try c.decodeIfPresent(String.self, forKey: .description)
        recipe = try c.decodeIfPresent(FlowRecipe.self, forKey: .recipe) ?? FlowRecipe(name: name)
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
