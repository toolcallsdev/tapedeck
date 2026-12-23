import Foundation
import Observation
import TapeDeckKit
@MainActor @Observable
final class BrowseActions {
    /// Set: the page pushes this album, artist or playlist.
    var page: Track.Page?
    /// Set: the page shows this message.
    var notice: String?

    func open(_ page: Track.Page) { self.page = page }

    /// Plays `tracks[index]` at once, with the rest of the list after it.
    func play(_ tracks: [Track], at index: Int, session: Session, player: Player) {
        guard let client = session.client else { return }
        player.play(tracks, at: index, client: client)
    }

    /// "Play next" / "Add to queue" for a whole album or playlist. With nothing playing, it just plays them.
    func enqueue(_ tracks: [Track], next: Bool, session: Session, player: Player) {
        guard let client = session.client else { return }
        let list = tracks.filter(QueueController.playable)
        guard !list.isEmpty else { return }
        if player.current == nil { player.play(list, at: 0, client: client); return }
        for t in (next ? list.reversed() : list) { player.enqueue(t, next: next, client: client) }
    }

    /// "Start radio": asks the server for songs that follow from this one and plays them, unless something else was chosen, or
    /// paused, before the answer came.
    func radio(from videoId: String, session: Session, player: Player) {
        let choice = player.queue.newChoice()
        Task {
            do {
                let list = try await Browse(session: session).radio(videoId)
                guard player.queue.choice == choice else { return }
                guard let first = list.firstIndex(where: ShelfQueue.playable) else {
                    notice = "No radio for this song"
                    return
                }
                play(list, at: first, session: session, player: player)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                if player.queue.choice == choice { notice = "Radio failed: \(Browse.message(error))" }
            }
        }
    }
}

@MainActor struct NowPlayingPage {
    let player: Player
    let session: Session
    func startRadio(from videoId: String) {
        let choice = player.queue.newChoice()
        Task {
            do {
                let list = try await Browse(session: session).radio(videoId)
                guard player.queue.choice == choice else { return }
                guard let first = list.firstIndex(where: ShelfQueue.playable), let client = session.client else {
                    player.showNotice("No radio for this song")
                    return
                }
                player.play(list, at: first, client: client)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                if player.queue.choice == choice { player.showNotice("Radio failed: \(Browse.message(error))") }
            }
        }
    }
}
