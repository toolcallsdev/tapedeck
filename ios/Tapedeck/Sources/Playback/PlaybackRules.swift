import Foundation
import TapeDeckKit

// Pure playback rules, ported from an earlier iPhone player's MusicPlaybackRules.swift and AudioPlayer.swift. Nothing here touches
// AVFoundation. Shuffle, repeat, loudness and the sleep timer are left out: the queue lane owns the order of songs.

/// Settings keys and their defaults.
enum PlaybackSettings {
    static let gapless = "playbackGapless"
    static let crossfadeSeconds = "playbackCrossfadeSeconds"
    static let cacheLimitMB = "playbackCacheLimitMB"
    static let crossfadeSilenceTrim = "playbackCrossfadeSilenceTrim"
    static let crossfadeSilenceDb = "playbackCrossfadeSilenceDb"
    static let volumeNormalization = "playbackVolumeNormalization"
    static let eqEnabled = "playbackEqEnabled"
    static let eqPreset = "playbackEqPreset"
    static let eqBands = "playbackEqBands"
    static let eqPreampDb = "playbackEqPreampDb"
    static let audiobookRewindSeconds = "audiobookRewindSeconds"
    static let audiobookForwardSeconds = "audiobookForwardSeconds"
    static let audiobookRewindOnResume = "audiobookRewindOnResume"

    static let audiobookRewindRange: ClosedRange<Int> = 5...60
    static let audiobookForwardRange: ClosedRange<Int> = 5...120

    static func isGapless(_ d: UserDefaults = .standard) -> Bool { d.object(forKey: gapless) as? Bool ?? true }
    static func crossfade(_ d: UserDefaults = .standard) -> Int {
        min(max(d.integer(forKey: crossfadeSeconds), CrossfadeRules.range.lowerBound), CrossfadeRules.range.upperBound)
    }
    static func cacheLimit(_ d: UserDefaults = .standard) -> Int { d.object(forKey: cacheLimitMB) as? Int ?? CacheRules.defaultLimitMB }

    static func crossfadeSilenceTrim(_ d: UserDefaults = .standard) -> Bool {
        d.object(forKey: crossfadeSilenceTrim) as? Bool ?? true
    }
    static func crossfadeSilenceDb(_ d: UserDefaults = .standard) -> Float {
        guard let raw = d.object(forKey: crossfadeSilenceDb) as? NSNumber else { return CrossfadeSilencePolicy.baseLevelDb }
        return CrossfadeSilencePolicy.sanitizeLevelDb(raw.floatValue)
    }
    static func volumeNormalization(_ d: UserDefaults = .standard) -> Bool {
        d.object(forKey: volumeNormalization) as? Bool ?? false
    }
    static func eqEnabled(_ d: UserDefaults = .standard) -> Bool {
        d.object(forKey: eqEnabled) as? Bool ?? false
    }
    static func eqPreset(_ d: UserDefaults = .standard) -> String {
        let name = d.string(forKey: eqPreset)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return name.isEmpty ? EqualizerPreset.flat.name : name
    }
    static func eqBands(_ d: UserDefaults = .standard) -> [Float] {
        if let numbers = d.array(forKey: eqBands) as? [NSNumber] {
            return EqualizerPreset.sanitizeBands(numbers.map(\.floatValue))
        }
        return Array(repeating: 0, count: EqualizerPreset.bandCount)
    }
    static func eqPreampDb(_ d: UserDefaults = .standard) -> Float {
        guard let raw = d.object(forKey: eqPreampDb) as? NSNumber else { return 0 }
        return EqualizerPreset.sanitizePreamp(raw.floatValue)
    }
    static func audiobookRewindSeconds(_ d: UserDefaults = .standard) -> Int {
        let raw = d.object(forKey: audiobookRewindSeconds) as? Int ?? 15
        return min(max(raw, audiobookRewindRange.lowerBound), audiobookRewindRange.upperBound)
    }
    static func audiobookForwardSeconds(_ d: UserDefaults = .standard) -> Int {
        let raw = d.object(forKey: audiobookForwardSeconds) as? Int ?? 30
        return min(max(raw, audiobookForwardRange.lowerBound), audiobookForwardRange.upperBound)
    }
    static func audiobookRewindOnResume(_ d: UserDefaults = .standard) -> Bool {
        d.object(forKey: audiobookRewindOnResume) as? Bool ?? false
    }
}

/// Search preferences kept on this device.
enum SearchSettings {
    static let includeVideoSongs = "searchIncludeVideoSongs"
    static func includesVideos(_ d: UserDefaults = .standard) -> Bool { d.bool(forKey: includeVideoSongs) }
}

/// Why the song is changing. Only a song reaching its own end may fade into the next one.
enum TransitionTrigger: Equatable, Sendable { case naturalEnd, next, previous, jump, newContext, seek }

enum CrossfadeRules {
    static let range: ClosedRange<Int> = 0...12
    static let minimumOverlap = 1.0
    /// Seconds before the fade that the incoming song is loaded, paused, on the idle deck.
    static let prepareLead = 20.0

    /// Seconds both songs sound together; 0 = no fade. Non-zero only for `.naturalEnd` with a setting above 0, the incoming
    /// song ready, and not on AirPlay. Clamped to the range and to half of each song; under 1 s -> 0.
    static func overlap(trigger: TransitionTrigger, setting: Int, outgoingDuration: Double, incomingDuration: Double,
                        incomingReady: Bool, airPlay: Bool) -> Double {
        guard trigger == .naturalEnd, setting > 0, incomingReady, !airPlay else { return 0 }
        let wanted = Double(min(setting, range.upperBound))
        let overlap = min(wanted, outgoingDuration / 2, incomingDuration / 2)
        return overlap >= minimumOverlap ? overlap : 0
    }

    /// Item time on the outgoing song where the fade starts; nil when overlap is 0 or `armedAt` is already inside the window.
    static func fadeStart(duration: Double, overlap: Double, armedAt time: Double) -> Double? {
        guard overlap > 0 else { return nil }
        let start = duration - overlap
        return time < start ? start : nil
    }

    /// Equal power: outgoing cos(p*pi/2), incoming sin(p*pi/2); p clamped to 0...1.
    static func gains(progress p: Double) -> (outgoing: Float, incoming: Float) {
        guard p > 0 else { return (1, 0) }
        guard p < 1 else { return (0, 1) }
        return (Float(cos(p * .pi / 2)), Float(sin(p * .pi / 2)))
    }
}

/// Where a song ends. The server streams YouTube audio, and AVFoundation reads those m4a headers at twice the real length
/// (measured on a phone), so the server's own length decides the end. A quarter second past it, as measured there.
enum StreamEndRules {
    static let slack = 0.25

    /// The item time the deck stops the song at, or nil when the server sent no length.
    static func end(serverDuration: Int?) -> Double? {
        guard let d = serverDuration, d > 0 else { return nil }
        return Double(d) + slack
    }

    /// Safety net: the deck's end time didn't fire and the song is still running past its real end.
    static func ranPastEnd(serverDuration: Int?, at seconds: Double) -> Bool {
        guard let end = end(serverDuration: serverDuration) else { return false }
        return seconds >= end + 1
    }
}

enum TransportRules {
    /// Apple's rule: Previous within the first 4 seconds goes to the previous song, after that it restarts this one.
    static let restartThreshold = 4.0
    static func restartsOnPrevious(time: Double, hasPrevious: Bool) -> Bool { time > restartThreshold || !hasPrevious }

    /// A song that won't play is skipped with a short notice. Only when nothing is left, or three songs in a row failed
    /// (the server is blocked, so skipping on would empty the queue), does the player stop and say why.
    enum FailureAction: Equatable { case skip, stop }
    static let maxSkipsInARow = 3
    static func failureAction(hasNext: Bool, skippedInARow: Int) -> FailureAction {
        hasNext && skippedInARow < maxSkipsInARow ? .skip : .stop
    }

    /// The server's own words (`{"error": "…"}`); a body without them becomes "The server couldn't play it (HTTP n)."
    static func errorMessage(status: Int, body: Data) -> String {
        struct Body: Decodable { let error: String }
        if let said = (try? JSONDecoder().decode(Body.self, from: body))?.error, !said.isEmpty { return said }
        return "The server couldn't play it (HTTP \(status))."
    }
}

struct CacheEntry: Codable, Equatable, Sendable {
    let key: String
    var file: String
    var bytes: Int64
    var lastPlayed: Date
}

enum CacheRules {
    /// Off until a settings screen lets the listener turn it on: kept songs outlive a sign-out otherwise.
    static let defaultLimitMB = 0
    static let minPlayedSeconds = 10.0

    /// From the response MIME type, parameters stripped. Only formats the player can play from a file; anything else is not cached.
    static func fileExtension(mimeType: String?) -> String? {
        guard let type = mimeType?.split(separator: ";").first?.trimmingCharacters(in: .whitespaces).lowercased() else { return nil }
        switch type {
        case "audio/mpeg": return "mp3"
        case "audio/mp4", "audio/x-m4a": return "m4a"
        case "audio/aac": return "aac"
        case "audio/flac", "audio/x-flac": return "flac"
        case "audio/wav", "audio/x-wav", "audio/wave": return "wav"
        default: return nil
        }
    }

    /// A stream is kept once it has played for `minPlayedSeconds`, unless it is a file already, already cached, or the cache is off.
    static func shouldCache(playedSeconds: Double, isStream: Bool, isCached: Bool, limitMB: Int) -> Bool {
        isStream && !isCached && limitMB > 0 && playedSeconds >= minPlayedSeconds
    }

    /// Keys to delete, least recently played first, until the total fits; never a protected key (playing, next).
    static func evictions(_ entries: [CacheEntry], limitBytes: Int64, protected: Set<String>) -> [String] {
        var total = entries.reduce(Int64(0)) { $0 + $1.bytes }
        var doomed: [String] = []
        for entry in entries.sorted(by: { $0.lastPlayed < $1.lastPlayed }) where total > limitBytes && !protected.contains(entry.key) {
            doomed.append(entry.key)
            total -= entry.bytes
        }
        return doomed
    }
}
