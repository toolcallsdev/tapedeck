import Foundation

// Sleep timer, ported from the Mac app's `player/ui/src/sleep.rs`: stop playing after a while, or when the playing
// song ends. The last seconds fade out, like a radio turned down, then playback pauses and the volume is back.

/// What the listener picks.
public enum Sleep: Equatable, Sendable {
    case minutes(Int)
    case endOfSong
}

/// A running sleep timer.
public enum SleepTimer: Equatable, Sendable {
    case at(Date)
    case endOfSong

    /// The last part of a timed sleep fades the volume to nothing.
    public static let fade: TimeInterval = 10

    /// What the player does on this tick.
    public enum Step: Equatable, Sendable {
        /// Keep playing at this share of the volume (1.0 = as set).
        case gain(Float)
        /// Time is up: pause, and put the volume back.
        case stop
    }

    public static func start(_ sleep: Sleep, now: Date) -> SleepTimer {
        switch sleep {
        case .minutes(let m): return .at(now.addingTimeInterval(Double(m) * 60))
        case .endOfSong: return .endOfSong
        }
    }

    /// For a timed sleep: fade during the last `fade` seconds, then stop. "End of song" waits for the end.
    public func step(now: Date) -> Step {
        switch self {
        case .endOfSong:
            return .gain(1)
        case .at(let at):
            let left = at.timeIntervalSince(now)
            if left <= 0 { return .stop }
            return .gain(left < Self.fade ? Float(left / Self.fade) : 1)
        }
    }

    /// The menu's label for a running timer. `unit`: what ends, "chapter" in a book (`BookPlaces.unit`).
    public func label(now: Date, unit: String = "song") -> String {
        switch self {
        case .endOfSong:
            return "Stopping when this \(unit) ends"
        case .at(let at):
            let seconds = Int(max(0, at.timeIntervalSince(now)))
            return "Stopping in \(max(1, (seconds + 59) / 60)) min"
        }
    }
}
