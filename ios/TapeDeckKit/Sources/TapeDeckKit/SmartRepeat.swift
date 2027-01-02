import Foundation

/// A single beat-aligned jump from `exit` seconds to `enter` seconds.
public struct SmartRepeatJump: Codable, Equatable, Sendable {
    public var enter: Double
    public var exit: Double
    /// Similarity distance (lower = smoother transition). Also decodes Aurral's `score`.
    public var distance: Double

    public init(enter: Double, exit: Double, distance: Double = 0) {
        self.enter = enter
        self.exit = exit
        self.distance = distance
    }

    enum CodingKeys: String, CodingKey {
        case enter, exit, distance, score
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        enter = try c.decodeIfPresent(Double.self, forKey: .enter) ?? 0
        exit = try c.decodeIfPresent(Double.self, forKey: .exit) ?? 0
        distance = try c.decodeIfPresent(Double.self, forKey: .distance)
            ?? c.decodeIfPresent(Double.self, forKey: .score)
            ?? 0
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(enter, forKey: .enter)
        try c.encode(exit, forKey: .exit)
        try c.encode(distance, forKey: .distance)
    }
}

/// Server-computed beat grid and jump candidates for Smart Repeat (`GET /api/track/{id}/smart-repeat`).
public struct SmartRepeatPlan: Codable, Equatable, Sendable {
    public var available: Bool
    public var bpm: Double?
    public var beats: [Double]
    public var lastBranch: Double?
    public var jumps: [SmartRepeatJump]

    public init(
        available: Bool = false,
        bpm: Double? = nil,
        beats: [Double] = [],
        lastBranch: Double? = nil,
        jumps: [SmartRepeatJump] = []
    ) {
        self.available = available
        self.bpm = bpm
        self.beats = beats
        self.lastBranch = lastBranch
        self.jumps = jumps
    }

    enum CodingKeys: String, CodingKey {
        case available, bpm, beats, lastBranch, jumps
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        bpm = try c.decodeIfPresent(Double.self, forKey: .bpm)
        beats = try c.decodeIfPresent([Double].self, forKey: .beats) ?? []
        lastBranch = try c.decodeIfPresent(Double.self, forKey: .lastBranch)
        jumps = try c.decodeIfPresent([SmartRepeatJump].self, forKey: .jumps) ?? []
        available = try c.decodeIfPresent(Bool.self, forKey: .available) ?? !jumps.isEmpty
    }
}

/// Deterministic beat-jump scheduler for Smart Repeat ("Infinite Jukebox"), matching Rust `SmartRepeatScheduler`.
///
/// Ramps branch probability from `0.18` up to `0.50` (`+0.018` per visited exit beat), rotates destinations
/// round-robin for variety so playback doesn't loop the same 2 bars forever, and forces a jump at `lastBranch`
/// so the track never ends while Smart Repeat is active.
public struct SmartRepeatScheduler: Sendable {
    public static let minChance: Double = 0.18
    public static let maxChance: Double = 0.50
    public static let chanceDelta: Double = 0.018
    private static let exitToleranceSeconds: Double = 0.08
    private static let defaultSeed: UInt64 = 0x9e37_79b9_7f4a_7c15

    private struct ExitGroup: Sendable {
        let exit: Double
        var destinations: [SmartRepeatJump]
    }

    public let plan: SmartRepeatPlan
    private var groups: [ExitGroup]
    public let lastBranch: Double?
    private var chance: Double = minChance
    private var rng: UInt64
    private var lastPosition: Double?
    private var lastExitConsidered: Int?
    public private(set) var jumpCount: UInt64 = 0
    public private(set) var lastJump: SmartRepeatJump?

    public init(plan: SmartRepeatPlan, seed: UInt64 = 0x9e37_79b9_7f4a_7c15) {
        self.plan = plan
        let valid = plan.jumps.filter {
            $0.enter.isFinite && $0.exit.isFinite && $0.enter >= 0 && $0.exit > 0
        }.sorted { a, b in
            if a.exit != b.exit { return a.exit < b.exit }
            if a.distance != b.distance { return a.distance < b.distance }
            return a.enter < b.enter
        }

        var grouped: [ExitGroup] = []
        for jump in valid {
            if let last = grouped.last, abs(last.exit - jump.exit) < 1e-4 {
                grouped[grouped.count - 1].destinations.append(jump)
            } else {
                grouped.append(ExitGroup(exit: jump.exit, destinations: [jump]))
            }
        }
        self.groups = grouped
        if let lb = plan.lastBranch, lb.isFinite, lb > 0 {
            self.lastBranch = lb
        } else {
            self.lastBranch = grouped.last?.exit
        }
        self.rng = seed == 0 ? Self.defaultSeed : seed
    }

    public var isReady: Bool {
        plan.available && !groups.isEmpty
    }

    /// Reset position tracking after a manual user seek so jumps are not spuriously fired across the seek span.
    public mutating func notifySeek(position: Double) {
        guard position.isFinite, position >= 0 else { return }
        lastPosition = position
        lastExitConsidered = nil
    }

    /// Poll at the current playback `position` (seconds).
    /// Returns the `enter` timestamp (seconds) when playback should jump.
    public mutating func poll(position: Double) -> Double? {
        guard isReady, position.isFinite, position >= 0 else { return nil }
        guard let prev = lastPosition else {
            if let lb = lastBranch, position >= lb - Self.exitToleranceSeconds,
               let idx = lastBranchGroupIndex(lb) {
                return executeJump(at: idx)
            }
            lastPosition = position
            return nil
        }

        if position + 0.5 < prev {
            lastPosition = position
            lastExitConsidered = nil
            return nil
        }

        if let lb = lastBranch, position >= lb - Self.exitToleranceSeconds,
           let idx = lastBranchGroupIndex(lb) {
            chance = Self.minChance
            return executeJump(at: idx)
        }

        let candidate = groups.indices.first { i in
            if lastExitConsidered == i { return false }
            let exit = groups[i].exit
            return prev <= exit + Self.exitToleranceSeconds && position >= exit - Self.exitToleranceSeconds
        }

        lastPosition = position
        guard let idx = candidate else { return nil }
        lastExitConsidered = idx

        if shouldBranch(exit: groups[idx].exit) {
            return executeJump(at: idx)
        }
        return nil
    }

    private func lastBranchGroupIndex(_ lb: Double) -> Int? {
        if let exact = groups.firstIndex(where: { abs($0.exit - lb) <= Self.exitToleranceSeconds }) {
            return exact
        }
        if let before = groups.lastIndex(where: { $0.exit <= lb + Self.exitToleranceSeconds }) {
            return before
        }
        return groups.isEmpty ? nil : groups.count - 1
    }

    private mutating func shouldBranch(exit: Double) -> Bool {
        if let lb = lastBranch, abs(exit - lb) <= Self.exitToleranceSeconds {
            chance = Self.minChance
            return true
        }
        chance = min(Self.maxChance, chance + Self.chanceDelta)
        let roll = nextUnitDouble()
        if roll < chance {
            chance = Self.minChance
            return true
        }
        return false
    }

    private mutating func executeJump(at idx: Int) -> Double? {
        guard groups.indices.contains(idx), !groups[idx].destinations.isEmpty else { return nil }
        let jump = groups[idx].destinations.removeFirst()
        groups[idx].destinations.append(jump)
        lastPosition = jump.enter
        lastExitConsidered = nil
        jumpCount += 1
        lastJump = jump
        return jump.enter
    }

    /// Deterministic xorshift64* returning `[0.0, 1.0)`.
    private mutating func nextUnitDouble() -> Double {
        var x = rng
        x ^= x >> 12
        x ^= x << 25
        x ^= x >> 27
        rng = x
        let bits = x &* 0x2545_f491_4f6c_dd1d
        return Double(bits >> 11) / Double(UInt64(1) << 53)
    }
}
