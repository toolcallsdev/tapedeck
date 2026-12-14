#if TAPEDECK_CARPLAY
import TapeDeckKit

// Read-only views of the player for the car screen. Kept out of Player.swift, which the queue lane edits.

extension Player {
    /// The queue as one list and the place of the playing song in it. The Discover shelf queue knows its whole list;
    /// any other queue (the queue lane's) tells only the playing song and the next one until it offers its list.
    var carQueue: (tracks: [Track], index: Int) {
        if let shelf = queue as? ShelfQueue { return (shelf.tracks, shelf.index) }
        return ([queue.current, queue.next].compactMap { $0 }, 0)
    }

    /// The song in this row is the one playing now.
    func isPlayingNow(_ track: Track) -> Bool {
        isPlaying && track.videoId != nil && track.videoId == current?.videoId
    }
}
#endif
