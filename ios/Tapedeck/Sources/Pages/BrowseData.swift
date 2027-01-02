import Foundation
import Observation
import TapeDeckKit

/// What a page shows: nothing asked yet, the skeleton, its data, or the server's words after a failure.
enum BrowseLoad<T> {
    case idle, loading, ready(T), failed(String)

    var value: T? {
        if case .ready(let v) = self { return v }
        return nil
    }
}

/// Where the search and detail pages get their data: the signed-in server, or in a debug build launched with
/// `-TapedeckDemo` the Mac app's recorded answers (see `Session.demoFeed`).
@MainActor
struct Browse {
    let session: Session

    func search(_ q: String, filter: SearchFilter, source: SearchSource = .youtube, includeVideos: Bool = false) async throws -> SearchAll {
        #if DEBUG
        if demo {
            let all: SearchAll = try BrowseDemo.fixture("search_all.json")
            switch filter {
            case .all: return all
            case .songs: return SearchAll(songs: all.songs)
            case .albums: return SearchAll(albums: all.albums)
            case .artists: return SearchAll(artists: all.artists)
            }
        }
        #endif
        return try await client().search(q, filter: filter, source: source, includeVideos: includeVideos)
    }

    func album(_ id: String) async throws -> Album {
        #if DEBUG
        if demo { return try BrowseDemo.fixture("album.json") }
        #endif
        return try await client().album(id)
    }

    func artist(_ id: String) async throws -> Artist {
        #if DEBUG
        if demo { return try BrowseDemo.fixture("artist.json") }
        #endif
        return try await client().artist(id)
    }

    func playlist(_ id: String) async throws -> Playlist {
        #if DEBUG
        if demo {
            // No playlist answer is recorded: the demo playlist is the recorded album's songs.
            let a: Album = try BrowseDemo.fixture("album.json")
            return Playlist(playlistId: id, title: a.title, cover: a.cover, tracks: a.tracks)
        }
        #endif
        return try await client().playlist(id)
    }

    func book(_ id: String) async throws -> Book { try await books { try await $0.book(id) } }
    func podcast(_ id: String) async throws -> Podcast { try await books { try await $0.podcast(id) } }

    private func books<T>(_ ask: (Client) async throws -> T) async throws -> T {
        do { return try await ask(client()) } catch ClientError.unauthorized { throw ClientError.unauthorized } catch {
            throw ClientError.rejected(libraryError(error).aboutBooks)
        }
    }

    func radio(_ videoId: String) async throws -> [Track] {
        #if DEBUG
        if demo {
            let a: Album = try BrowseDemo.fixture("album.json")
            return a.tracks
        }
        #endif
        return try await client().radio(videoId)
    }

    func spotify(_ link: String) async throws -> SpotifyImport {
        #if DEBUG
        if demo { return try BrowseDemo.fixture("spotify_public.json") }
        #endif
        return try await client().spotify(link)
    }

    private var demo: Bool { session.demoFeed != nil }

    private func client() throws -> Client {
        guard let c = session.client else { throw ClientError.unauthorized }
        return c
    }

    /// An error in words a person can read.
    static func message(_ error: Error) -> String {
        (error as? ClientError)?.errorDescription ?? error.localizedDescription
    }
}

/// What rows, cards and buttons on a search or detail page can do. Each page owns one and hands it to its rows
/// through the environment (`browseHost`): opening a page pushes it, and a failed radio shows its reason.
@MainActor @Observable
final class BrowseActions {
    /// Set: the page pushes this album, artist or playlist.
    var page: Track.Page?
    /// Set: the page shows this message.
    var notice: String?

    func open(_ page: Track.Page) { self.page = page }

    /// Plays `tracks[index]` at once, with the rest of the list after it. `context` names the list on Now Playing.
    func play(_ tracks: [Track], at index: Int, session: Session, player: Player, context: String? = nil) {
        guard let client = session.client else { return }
        player.play(tracks, at: index, client: client, context: context)
    }

    /// "Play next" / "Add to queue" for a whole album or playlist. With nothing playing, it just plays them.
    func enqueue(_ tracks: [Track], next: Bool, session: Session, player: Player, context: String? = nil) {
        guard let client = session.client else { return }
        let list = tracks.filter(QueueController.playable)
        guard !list.isEmpty else { return }
        if player.current == nil { player.play(list, at: 0, client: client, context: context); return }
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

#if DEBUG
/// Debug builds only: the Mac app's recorded server answers, read in place, and the launch arguments that put a
/// page on screen for a screenshot.
enum BrowseDemo {
    static func fixture<T: Decodable>(_ name: String) throws -> T {
        // This file is ios/Tapedeck/Sources/Pages/BrowseData.swift: the repository is five folders up.
        var repo = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { repo.deleteLastPathComponent() }
        let data = try Data(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/\(name)"))
        return try Client.decoder.decode(T.self, from: data)
    }

    /// The word after a launch argument: `-TapedeckOpen Search` gives "Search".
    static func argument(_ flag: String) -> String? {
        let a = ProcessInfo.processInfo.arguments
        guard let i = a.firstIndex(of: flag), a.indices.contains(i + 1) else { return nil }
        return a[i + 1]
    }

    /// `-TapedeckPush album|artist|playlist`: the page Search opens at launch, with the recorded album's and
    /// artist's ids.
    static var push: Track.Page? {
        switch argument("-TapedeckPush") {
        case "album": .album("MPREb_AjwAqo5hI0U")
        case "artist": .artist("UCGz-eguN8tcic5kUG4s1ZgA")
        case "playlist": .playlist("PLdemo")
        default: nil
        }
    }
}
#endif
