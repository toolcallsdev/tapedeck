import TapeDeckKit

/// What the player asks of a queue. The player plays `current`, preloads `next` for a gapless hand-over, and calls one of the
/// moves below when the listener or the song itself moves on; after every move it reads `current` and `next` again.
///
/// `ShelfQueue` is the simple stand-in for this ticket. The queue state machine in TapeDeckKit (Next up, Autoplay, reorder,
/// repeat) replaces it by conforming to this protocol, or through a small adapter class that runs its effects.
@MainActor
protocol PlayQueue: AnyObject {
    /// The song playing now; nil when the queue is empty.
    var current: Track? { get }
    /// The song that follows when `current` ends by itself (it is preloaded), and the one Next moves to. nil: the queue ends here.
    var next: Track? { get }
    /// Previous can move back to an earlier song.
    var hasPrevious: Bool { get }

    /// A new queue: these songs, playing the one at `index`.
    func replace(with tracks: [Track], startAt index: Int)
    /// The listener pressed Next. False when there is nothing after `current`.
    @discardableResult func skipForward() -> Bool
    /// The listener pressed Previous early in a song. False when there is nothing before `current`.
    @discardableResult func skipBack() -> Bool
    /// `current` played to its end; the queue moves to the song that was `next`. False when the queue has ended.
    @discardableResult func finished() -> Bool
    /// Empties the queue.
    func clear()
}

/// The songs of one Discover shelf, from the tapped song onward, in order. No repeat, no Autoplay.
@MainActor
final class ShelfQueue: PlayQueue {
    private(set) var tracks: [Track] = []
    private(set) var index = 0

    var current: Track? { tracks.indices.contains(index) ? tracks[index] : nil }
    var next: Track? { tracks.indices.contains(index + 1) ? tracks[index + 1] : nil }
    var hasPrevious: Bool { index > 0 && !tracks.isEmpty }

    /// Only songs with a video id can stream.
    static func playable(_ t: Track) -> Bool { t.kind == .song && !(t.videoId ?? "").isEmpty }

    func replace(with tracks: [Track], startAt index: Int) {
        self.tracks = tracks
        self.index = tracks.isEmpty ? 0 : min(max(index, 0), tracks.count - 1)
    }

    func skipForward() -> Bool {
        guard next != nil else { return false }
        index += 1
        return true
    }

    func skipBack() -> Bool {
        guard hasPrevious else { return false }
        index -= 1
        return true
    }

    func finished() -> Bool { skipForward() }

    func clear() {
        tracks = []
        index = 0
    }
}
