import Foundation
import Observation
import TapeDeckKit

/// Songs downloaded to this phone for offline play. The list is an `OfflineIndex` kept in Application Support/Downloads
/// (not Caches, so iOS doesn't clear it when space runs low); the files arrive through `BackgroundDownloader`.
/// Supports shared collection pins (`download(_:pin:client:)`, `removePin(_:)`) and playback reader leases
/// (`acquireLease(for:)`, `releaseLease(for:)`) so files currently open in `Player` are not deleted mid-read.
@MainActor @Observable
final class DownloadStore {
    static let shared = DownloadStore(folder: OfflineFolder(root: URL.applicationSupportDirectory.appending(path: "Downloads")))

    static func albumPin(_ albumId: String) -> String { "album:\(albumId)" }
    static func playlistPin(_ playlistId: String) -> String { "playlist:\(playlistId)" }

    private(set) var index: OfflineIndex
    /// Bytes received so far, and the size when the server says it, for songs on their way. By video id.
    private(set) var received: [String: Int64] = [:]
    private(set) var expected: [String: Int64] = [:]
    /// Why the last album or playlist couldn't be listed for download; the Downloads page shows it.
    private(set) var problem: String?

    @ObservationIgnored let folder: OfflineFolder
    @ObservationIgnored private(set) var downloader: BackgroundDownloader!
    /// Debug demo mode: nothing is written to disk.
    @ObservationIgnored private var demo = false
    /// Active playback reader reference counts per video id.
    @ObservationIgnored private var leases: [String: Int] = [:]
    /// Filenames whose deletion was deferred while a playback reader held a lease on that song id.
    @ObservationIgnored private var pendingDeletes: [String: Set<String>] = [:]

    init(folder: OfflineFolder) {
        self.folder = folder
        folder.prepare()
        let index = folder.loadIndex()
        self.index = index
        // Files nothing points at (the app closed between a file landing and the list being saved) are deleted;
        // their songs are still waiting and download again.
        folder.sweep(keeping: index)
        downloader = BackgroundDownloader(folder: folder) { [weak self] event in self?.handle(event) }
    }

    // MARK: The player's question & reader leases

    /// The downloaded file for a song, if it is on the phone. A local file always plays before the stream.
    func file(for id: String) -> URL? {
        index.localFile(for: id, in: folder.root) { FileManager.default.fileExists(atPath: $0.path(percentEncoded: false)) }
    }

    func state(of id: String) -> OfflineEntry.State? { index.entry(id)?.state }

    /// Whether any downloaded/downloading song carries `pin`.
    func isPinned(_ pin: String) -> Bool {
        index.entries.contains { $0.pins.contains(pin) }
    }

    /// All ownership pins currently holding `id` on disk.
    func pins(for id: String) -> Set<String> {
        index.entry(id)?.pins ?? []
    }

    /// Marks `id` as currently open in `Player`; `remove()`, `removePin()`, and `sweep()` defer file deletion until released.
    func acquireLease(for id: String) {
        guard !id.isEmpty else { return }
        leases[id, default: 0] += 1
    }

    /// Releases a playback reader lease for `id`. Deletes any deferred unreferenced files once no reader remains.
    func releaseLease(for id: String) {
        guard let count = leases[id] else { return }
        if count > 1 {
            leases[id] = count - 1
            return
        }
        leases[id] = nil
        guard !demo, let deferred = pendingDeletes.removeValue(forKey: id) else { return }
        let liveFile = index.entry(id)?.file
        for file in deferred where file != liveFile {
            folder.delete(file: file)
        }
    }

    func hasActiveLease(for id: String) -> Bool {
        (leases[id] ?? 0) > 0
    }

    // MARK: Downloading and deleting

    /// Downloads these songs under their default per-track pins; songs already here or on their way are left alone.
    func download(_ tracks: [Track], client: Client) {
        enqueueTracks(tracks, pin: nil, client: client)
    }

    /// Downloads these songs under a shared collection `pin` (e.g. `"album:<id>"`, `"playlist:<id>"`).
    /// Attaches `pin` even to tracks already on disk without re-downloading them.
    func download(_ tracks: [Track], pin: String, client: Client) {
        enqueueTracks(tracks, pin: pin, client: client)
    }

    private func enqueueTracks(_ tracks: [Track], pin: String?, client: Client) {
        let before = index
        let start = index.want(tracks, pin: pin, at: .now)
        if index != before { save() }
        guard !start.isEmpty else { return }
        for t in start {
            if let id = t.videoId {
                downloader.start(id: id, url: client.streamURL(id), revision: index.entry(id)?.revision)
            }
        }
        // A song listed without a length gets the server's now: offline nobody can be asked where it ends (`Player.askLength`).
        Task {
            for t in start where (t.duration ?? 0) <= 0 {
                if let id = t.videoId, let length = (try? await client.listenAlongTrack(id))?.duration { setLength(length, of: id) }
            }
        }
    }

    /// The server's length for a song that was downloaded without one.
    func setLength(_ seconds: Int, of id: String) {
        if index.setLength(seconds, of: id) { save() }
    }

    /// A song, or every song of an album or playlist (listed by the server first).
    /// Albums and playlists automatically attach a shared collection pin.
    func download(_ item: Track, client: Client) async {
        do {
            let songs = try await client.songsToDownload(item)
            problem = nil
            switch item.kind {
            case .album:
                if let albumId = item.albumId, !albumId.isEmpty {
                    download(songs, pin: Self.albumPin(albumId), client: client)
                } else {
                    download(songs, client: client)
                }
            case .playlist:
                if let playlistId = item.playlistId, !playlistId.isEmpty {
                    download(songs, pin: Self.playlistPin(playlistId), client: client)
                } else {
                    download(songs, client: client)
                }
            default:
                download(songs, client: client)
            }
        } catch {
            problem = "Couldn't download “\(item.title)”. \(error.errorDescription ?? error.localizedDescription)"
        }
    }

    /// Starts again every song still waiting that has no download running (the app was closed from the app switcher,
    /// which stops background downloads). Resumes with `If-Match` when a revision and partial bytes exist.
    func resumeWaiting(client: Client) async {
        guard !demo, !index.waiting.isEmpty else { return }
        let active = await downloader.activeIDs()
        for e in index.waiting where !active.contains(e.id) {
            downloader.start(id: e.id, url: client.streamURL(e.id), revision: e.revision)
        }
    }

    /// Removes `pin` from matching entries (all entries if `ids` is nil). Songs still pinned by another collection or
    /// explicit track pin are preserved; songs whose last pin was removed are cancelled and deleted (or deferred if leased).
    func removePin(_ pin: String, for ids: Set<String>? = nil) {
        let before = index
        let removed = index.removePin(pin, for: ids)
        if index != before { save() }
        guard !removed.isEmpty else { return }
        let cancelIDs = Set(removed.filter { $0.state == .waiting }.map(\.id))
        if !cancelIDs.isEmpty { downloader.cancel(cancelIDs) }
        for entry in removed {
            received[entry.id] = nil
            expected[entry.id] = nil
            if let file = entry.file, !demo {
                deleteOrDefer(id: entry.id, file: file)
            }
        }
    }

    /// Deletes the song's file (deferring if leased by `Player`) and forgets it; a download on its way is stopped.
    func remove(_ id: String) {
        guard let removed = index.remove(id) else { return }
        if removed.state == .waiting { downloader.cancel([id]) }
        if let file = removed.file, !demo { deleteOrDefer(id: id, file: file) }
        received[id] = nil
        expected[id] = nil
        save()
    }

    /// Forgets every song in one go: `remove` writes the whole list each time, which froze the app when it was long.
    /// Any file currently leased by `Player` is kept on disk until its lease releases.
    func removeAll() {
        downloader.cancel(Set(index.waiting.map(\.id)))
        downloader.clearPartials()
        if !demo {
            for entry in index.done where hasActiveLease(for: entry.id) {
                if let file = entry.file { pendingDeletes[entry.id, default: []].insert(file) }
            }
        }
        index = OfflineIndex()
        received = [:]
        expected = [:]
        save()
        problem = nil   // it names an album or playlist this account asked for
        sweep()
    }

    /// Removes unreferenced files in the downloads folder while respecting active playback reader leases.
    @discardableResult
    func sweep() -> Int64 {
        guard !demo else { return 0 }
        let leased = Set(leases.keys)
        if !leased.isEmpty, let names = try? FileManager.default.contentsOfDirectory(atPath: folder.root.path) {
            let keep = Set(index.done.compactMap(\.file)).union([OfflineFolder.indexName])
            for name in names where !keep.contains(name) {
                if let id = OfflineFolder.idOf(file: name), leased.contains(id) {
                    pendingDeletes[id, default: []].insert(name)
                }
            }
        }
        return folder.sweep(keeping: index, excludingIDs: leased)
    }

    private func deleteOrDefer(id: String, file: String) {
        if hasActiveLease(for: id) {
            pendingDeletes[id, default: []].insert(file)
        } else {
            folder.delete(file: file)
        }
    }

    private func handle(_ event: DownloadEvent) {
        switch event {
        case .progress(let id, let got, let total):
            guard index.entry(id)?.state == .waiting else { return }
            received[id] = got
            expected[id] = total > 0 ? total : nil
        case .revision(let id, let revision):
            if index.setRevision(revision, of: id) { save() }
        case .landed(let id, let file, let bytes, let revision):
            received[id] = nil
            expected[id] = nil
            if index.finished(id, file: file, bytes: bytes, revision: revision) {
                save()
            } else {
                deleteOrDefer(id: id, file: file)
            }
        case .failed(let id):
            received[id] = nil
            expected[id] = nil
            index.failed(id)
            save()
        }
    }

    private func save() {
        guard !demo else { return }
        folder.save(index)
    }

    #if DEBUG
    /// `-TapedeckDemo`: the recorded feed's songs and album as downloads, with no files. The newest is on its way.
    func showDemo() {
        guard !demo else { return }
        demo = true
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let fixtures = repo.appendingPathComponent("player/core/tests/fixtures")
        struct Songs: Decodable { let tracks: [Track] }
        let feed = (try? Data(contentsOf: fixtures.appendingPathComponent("feed_public.json")))
            .flatMap { try? Client.decoder.decode(Feed.self, from: $0) }
        let album = (try? Data(contentsOf: fixtures.appendingPathComponent("album.json")))
            .flatMap { try? Client.decoder.decode(Songs.self, from: $0) }
        let songs = (feed?.shelves.flatMap(\.items) ?? []).filter { $0.kind == .song } + (album?.tracks.prefix(6) ?? [])
        var demoIndex = OfflineIndex()
        _ = demoIndex.want(songs, at: .now)
        for e in demoIndex.entries.dropFirst() {
            // About what a 128 kbit/s m4a of the song's length weighs.
            demoIndex.finished(e.id, file: "\(e.id).m4a", bytes: Int64(e.track.duration ?? 200) * 16_000)
        }
        index = demoIndex
        if let first = demoIndex.entries.first {
            expected[first.id] = Int64(first.track.duration ?? 200) * 16_000
            received[first.id] = (expected[first.id] ?? 0) * 62 / 100
        }
    }
    #endif
}
