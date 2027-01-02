import SwiftUI
import TapeDeckKit

/// The filters of Your Library's chip row (Spotify: Playlists, Podcasts, Albums, Artists; ours follow our data).
/// Audiobooks and Podcasts show only when there are any.
enum LibraryFilter: String, CaseIterable, Hashable {
    case playlists = "Playlists", books = "Audiobooks", podcasts = "Podcasts", albums = "Albums", artists = "Artists", songs = "Songs", downloaded = "Downloaded"
}

/// The sort menu of the sort row.
enum LibrarySort: String, CaseIterable {
    case recents = "Recents", added = "Recently added", alpha = "Alphabetical", artist = "Artist"
}

/// How Your Library is laid out. The button in the sort row goes through them in this order.
enum LibraryDensity: String, CaseIterable {
    /// Rows; two columns of covers with their names; three columns of covers alone, edge to edge.
    case list, grid, wall

    static let key = "library.density"

    /// What the list-or-grid switch before this was set to, for someone who has not used the new button yet.
    static func old(_ d: UserDefaults = .standard) -> LibraryDensity { d.bool(forKey: "library.grid") ? .grid : .list }

    var next: LibraryDensity {
        switch self { case .list: .grid; case .grid: .wall; case .wall: .list }
    }
    var symbol: String {
        switch self { case .list: "list.bullet"; case .grid: "square.grid.2x2"; case .wall: "square.grid.3x3.fill" }
    }
    var name: String {
        switch self { case .list: "list"; case .grid: "grid"; case .wall: "cover wall" }
    }
}

/// Where a tap in Your Library goes inside its own navigation stack.
enum LibraryRoute: Hashable {
    case likes, history, activity, downloads
    /// A smart mix, by its id.
    case mix(String)
    case page(Track.Page)
}

/// One playlist, album, artist, audiobook or podcast in the list.
struct LibraryEntry: Identifiable {
    enum Kind { case playlist, album, artist, book, podcast }
    let id: String
    let kind: Kind
    let title: String
    let subtitle: String
    /// What the sort menu orders by: when it changed, when it arrived, and the creator's name.
    let recent: Double
    let added: Double
    let creator: String
    var covers: [String] = []
    var playlist: MyPlaylistRow?
    var page: Track.Page?
    var book: Book?
}

extension LibraryEntry {
    /// `place`: where the server lists it, which keeps the ones in the middle of being heard first.
    init(_ b: Book, at place: Int) {
        self.init(id: "book-\(b.id)", kind: .book, title: b.title,
                  subtitle: "\(b.show == nil ? "Audiobook" : "Episode") \u{2022} \(b.started ? b.facts : b.author ?? b.facts)",
                  recent: -Double(place), added: -Double(place), creator: b.author ?? "", covers: b.cover.map { [$0] } ?? [], page: b.page, book: b)
    }

    init(_ p: Podcast, at place: Int) {
        self.init(id: "podcast-\(p.id)", kind: .podcast, title: p.title,
                  subtitle: ["Podcast", p.author ?? ""].filter { !$0.isEmpty }.joined(separator: " \u{2022} "),
                  recent: -Double(place), added: -Double(place), creator: p.author ?? "", covers: p.cover.map { [$0] } ?? [], page: .podcast(p.id))
    }
}

/// What Your Library shows beyond the playlists model: the downloaded songs, the liked songs, and the albums and
/// artists those two lists make up. Loaded once per visit; the last answer stays on screen while it reloads.
@MainActor @Observable
final class LibraryStore {
    private(set) var songs: [Track]?
    private(set) var likes: [Track]?
    /// Why there are no songs to show.
    private(set) var failure: ClientError?
    private(set) var albums: [LibraryEntry] = []
    private(set) var artists: [LibraryEntry] = []
    private(set) var mixes: [SmartMix] = []
    /// The first covers of each playlist, for its collage.
    private(set) var playlistCovers: [String: [String]] = [:]
    private var coverCount: [String: Int] = [:]

    func load(client: Client?, demoFeed: Feed?, signedOut: @MainActor () -> Void) async {
        #if DEBUG
        if demoFeed != nil {
            songs = LibraryDemo.library
            likes = LibraryDemo.likes(demoFeed)
            derive()
            mix(demoFeed.map(ProfileDemo.history) ?? [])
            return
        }
        #endif
        guard let client else { return }
        // Asked for beside the songs: without an answer there is no "Most played", and the rest is as it was.
        async let played = try? client.history()
        var firstError: ClientError?
        do { songs = try await client.library() } catch ClientError.unauthorized { signedOut(); return } catch { firstError = libraryError(error) }
        do { likes = try await client.likes() } catch ClientError.unauthorized { signedOut(); return } catch { firstError = firstError ?? libraryError(error) }
        failure = songs == nil ? firstError : nil   // the songs were asked for first
        derive()
        mix(await played ?? [])
    }

    /// The smart mixes. The history also holds a line for a song's end, a skip and a like: only its plays count.
    private func mix(_ history: [HistoryEntry]) {
        mixes = SmartMix.build(likes: likes ?? [], history: history.filter { $0.event == "play" }.map(\.track), library: songs ?? [])
    }

    /// Reads each playlist's first songs once (again when its song count changes), for the collage on its tile.
    func loadCovers(_ rows: [MyPlaylistRow], client: Client?, demo: Bool) async {
        for (k, row) in rows.enumerated() where row.count > 0 && coverCount[row.id] != row.count {
            guard !Task.isCancelled else { return }
            if demo {
                let pool = Array(Set((songs ?? []).compactMap(\.cover) + (likes ?? []).compactMap(\.cover))).sorted()
                guard !pool.isEmpty else { continue }
                playlistCovers[row.id] = (0..<4).map { pool[(k * 2 + $0) % pool.count] }
                coverCount[row.id] = row.count
                continue
            }
            guard let client, let p = try? await client.myPlaylist(row.id) else { continue }
            var seen = Set<String>()
            let covers = p.items.compactMap(\.track.cover).filter { seen.insert($0).inserted }.prefix(4)
            playlistCovers[row.id] = Array(covers)
            coverCount[row.id] = row.count
        }
    }

    /// Albums and artists out of the downloaded and the liked songs, newest first.
    private func derive() {
        let all = (songs ?? []) + (likes ?? [])
        var albumOrder: [String] = []
        var albumRows: [String: LibraryEntry] = [:]
        var artistOrder: [String] = []
        var artistRows: [String: LibraryEntry] = [:]
        for (i, t) in all.enumerated() where t.kind == .song {
            let who = t.artists.first ?? ""
            if let album = t.album, !album.isEmpty {
                let key = t.albumId ?? "\(album)|\(who)"
                if albumRows[key] == nil {
                    albumOrder.append(key)
                    albumRows[key] = LibraryEntry(id: "album-\(key)", kind: .album, title: album,
                                                  subtitle: who.isEmpty ? "Album" : "Album \u{2022} \(who)",
                                                  recent: -Double(i), added: -Double(i), creator: who,
                                                  covers: t.cover.map { [$0] } ?? [],
                                                  page: t.albumId.map(Track.Page.album))
                }
            }
            if !who.isEmpty {
                let key = who.lowercased()
                if artistRows[key] == nil {
                    artistOrder.append(key)
                    artistRows[key] = LibraryEntry(id: "artist-\(key)", kind: .artist, title: who, subtitle: "Artist",
                                                   recent: -Double(i), added: -Double(i), creator: who,
                                                   covers: t.cover.map { [$0] } ?? [],
                                                   page: t.artistId.map(Track.Page.artist))
                }
            }
        }
        albums = albumOrder.compactMap { albumRows[$0] }
        artists = artistOrder.compactMap { artistRows[$0] }
    }

    func playlistEntries(_ rows: [MyPlaylistRow]) -> [LibraryEntry] {
        rows.map { p in
            let sub: String
            switch p.state {
            case "importing": sub = "Playlist \u{2022} Importing"
            case "failed": sub = "Playlist \u{2022} Couldn't import"
            default: sub = "Playlist \u{2022} \(p.count) \(p.count == 1 ? "song" : "songs")"
            }
            return LibraryEntry(id: "playlist-\(p.id)", kind: .playlist, title: p.name, subtitle: sub,
                                recent: p.updated ?? p.created ?? 0, added: p.created ?? 0, creator: "",
                                covers: playlistCovers[p.id] ?? [], playlist: p)
        }
    }
}

extension Sequence where Element == LibraryEntry {
    func sorted(by sort: LibrarySort) -> [LibraryEntry] {
        switch sort {
        case .recents: return sorted { $0.recent > $1.recent }
        case .added: return sorted { $0.added > $1.added }
        case .alpha: return sorted { $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending }
        case .artist:
            return sorted {
                let c = $0.creator.localizedCaseInsensitiveCompare($1.creator)
                return c == .orderedSame ? $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending : c == .orderedAscending
            }
        }
    }
}
