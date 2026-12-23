import Foundation
import TapeDeckKit

// Read-only views of the player for the Now Playing page. Position, length and the play state are already public on
// `Player` (`time`, `duration`, `isPlaying`); the page also lists what plays next.

extension Player {
    /// The songs after the current one, in the order they play (the Mac app's `upcoming`). `PlayQueue` only names the
    /// next song, so a queue of another kind lists that one song until it is read here too.
    var upcoming: [Track] {
        _ = queueRevision
        if let shelf = queue as? ShelfQueue { return Array(shelf.tracks.dropFirst(shelf.index + 1)) }
        return queue.next.map { [$0] } ?? []
    }

    /// The queue the Now Playing page edits; nil for a queue of another kind, which then shows no queue tools.
    var editableQueue: QueueController? { queue as? QueueController }
}
