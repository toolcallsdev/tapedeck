import Foundation
import Observation
import TapeDeckKit

/// Songs downloaded to this phone for offline play. The list is an `OfflineIndex` kept in Application Support/Downloads
/// (not Caches, so iOS doesn't clear it when space runs low); the files arrive through `BackgroundDownloader`.
/// The player asks `file(for:)` before it streams a song.
@MainActor @Observable
final class DownloadStore {
    static let shared = DownloadStore(folder: OfflineFolder(root: URL.applicationSupportDirectory.appending(path: "Downloads")))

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

    // MARK: The player's question

    /// The downloaded file for a song, if it is on the phone. A local file always plays before the stream.
    func file(for id: String) -> URL? {
        index.localFile(for: id, in: folder.root) { FileManager.default.fileExists(atPath: $0.path(percentEncoded: false)) }
    }

    func state(of id: String) -> OfflineEntry.State? { index.entry(id)?.state }

    // MARK: Downloading and deleting

    /// Downloads these songs; songs already here or on their way are left alone.
    func download(_ tracks: [Track], client: Client) {
        let start = index.want(tracks, at: .now)
        guard !start.isEmpty else { return }
        save()
        for t in start { if let id = t.videoId { downloader.start(id: id, url: client.streamURL(id)) } }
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
    func download(_ item: Track, client: Client) async {
        do {
            let songs = try await client.songsToDownload(item)
            problem = nil
            download(songs, client: client)
        } catch {
            problem = "Couldn't download “\(item.title)”. \((error as? ClientError)?.errorDescription ?? error.localizedDescription)"
        }
    }

    /// Starts again every song still waiting that has no download running (the app was closed from the app switcher,
    /// which stops background downloads).
    func resumeWaiting(client: Client) async {
        guard !demo, !index.waiting.isEmpty else { return }
        let active = await downloader.activeIDs()
        for e in index.waiting where !active.contains(e.id) { downloader.start(id: e.id, url: client.streamURL(e.id)) }
    }

    /// Deletes the song's file (its space is free at once) and forgets it; a download on its way is stopped.
    func remove(_ id: String) {
        guard let removed = index.remove(id) else { return }
        if removed.state == .waiting { downloader.cancel([id]) }
        if let file = removed.file, !demo { folder.delete(file: file) }
        received[id] = nil
        expected[id] = nil
        save()
    }

    /// Forgets every song in one go: `remove` writes the whole list each time, which froze the app when it was long.
    func removeAll() {
        downloader.cancel(Set(index.waiting.map(\.id)))
        index = OfflineIndex()
        received = [:]
        expected = [:]
        save()
        problem = nil   // it names an album or playlist this account asked for
        if !demo { folder.sweep(keeping: index) }
    }

    private func handle(_ event: DownloadEvent) {
        switch event {
        case .progress(let id, let got, let total):
            guard index.entry(id)?.state == .waiting else { return }
            received[id] = got
            expected[id] = total > 0 ? total : nil
        case .landed(let id, let file, let bytes):
            received[id] = nil
            expected[id] = nil
            if index.finished(id, file: file, bytes: bytes) { save() } else { folder.delete(file: file) }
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
