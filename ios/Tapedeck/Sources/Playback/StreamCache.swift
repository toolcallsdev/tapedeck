import Foundation
import TapeDeckKit
import Observation

// Ported from an earlier iPhone player's StreamCache.swift, unchanged apart from isolation. Keys are YouTube video ids.

/// Songs streamed for ten seconds or more, kept on the device up to a size limit (least recently played go first).
/// It owns one folder and touches nothing outside it.
@MainActor @Observable
final class StreamCache {
    static let shared = StreamCache(root: URL.cachesDirectory.appending(path: "StreamCache"))

    let root: URL
    private(set) var entries: [CacheEntry]
    var totalBytes: Int64 { entries.reduce(0) { $0 + $1.bytes } }
    @ObservationIgnored private let download: @Sendable (URL) async throws -> (URL, URLResponse)
    @ObservationIgnored private var filling: Set<String> = []

    /// Fills go over Wi-Fi only: on a cellular or Low Data Mode connection the request fails and nothing is stored.
    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.allowsExpensiveNetworkAccess = false
        configuration.allowsConstrainedNetworkAccess = false
        configuration.waitsForConnectivity = false
        configuration.timeoutIntervalForRequest = 30
        return URLSession(configuration: configuration)
    }()

    /// `download` fetches a file and answers with where it landed and the response; tests pass their own.
    init(root: URL, download: (@Sendable (URL) async throws -> (URL, URLResponse))? = nil) {
        self.root = root
        self.download = download ?? { url in try await StreamCache.session.download(from: url) }
        entries = (try? Data(contentsOf: root.appending(path: "index.json"))).flatMap { try? JSONDecoder().decode([CacheEntry].self, from: $0) } ?? []
    }

    /// The cached file if it is on disk, without counting as a play. A file that has gone is forgotten.
    func peek(_ key: String) -> URL? {
        guard let entry = entries.first(where: { $0.key == key }) else { return nil }
        let url = root.appending(path: entry.file)
        guard FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) else {
            entries.removeAll { $0.key == key }
            saveIndex()
            return nil
        }
        return url
    }

    /// The cached file if it is on disk; the song counts as played now.
    func file(for key: String) -> URL? {
        guard let url = peek(key), let i = entries.firstIndex(where: { $0.key == key }) else { return nil }
        entries[i].lastPlayed = .now
        saveIndex()
        return url
    }

    /// Fetches the song once, stores it if the server sent a format the player can use, then trims the cache to the limit.
    /// `protected` keys (the playing song and the one queued next) are never trimmed.
    func fill(key: String, from url: URL, limitMB: Int, protected: Set<String>) {
        // Keys become file names: only real video ids, so a server can't name a path outside the cache folder.
        guard OfflineID.isValid(key), limitMB > 0, !filling.contains(key), !entries.contains(where: { $0.key == key }) else { return }
        filling.insert(key)
        Task { [download] in
            defer { filling.remove(key) }
            guard let (temporary, response) = try? await download(url) else { return }
            let ok = (response as? HTTPURLResponse).map { (200..<300).contains($0.statusCode) } ?? true
            guard ok, let ext = CacheRules.fileExtension(mimeType: response.mimeType) else {
                try? FileManager.default.removeItem(at: temporary)
                return
            }
            store(key: key, from: temporary, ext: ext)
            enforceLimit(limitMB, protected: protected.union([key]))
        }
    }

    /// Forgets one song and deletes its file.
    func remove(_ key: String) {
        guard let entry = entries.first(where: { $0.key == key }) else { return }
        try? FileManager.default.removeItem(at: root.appending(path: entry.file))
        entries.removeAll { $0.key == key }
        saveIndex()
    }

    func enforceLimit(_ limitMB: Int, protected: Set<String>) {
        let doomed = CacheRules.evictions(entries, limitBytes: Int64(limitMB) * 1_048_576, protected: protected)
        guard !doomed.isEmpty else { return }
        for key in doomed {
            if let entry = entries.first(where: { $0.key == key }) { try? FileManager.default.removeItem(at: root.appending(path: entry.file)) }
        }
        entries.removeAll { doomed.contains($0.key) }
        saveIndex()
    }

    /// Deletes cached songs and strays under `root`, never a protected key.
    func clear(protected: Set<String>) {
        let keep = Set(entries.filter { protected.contains($0.key) }.map(\.file))
        if let contents = try? FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil) {
            for url in contents where url.lastPathComponent != Self.indexName && !keep.contains(url.lastPathComponent) {
                try? FileManager.default.removeItem(at: url)
            }
        }
        entries.removeAll { !protected.contains($0.key) }
        saveIndex()
    }

    /// Moves a downloaded file into the cache as `<key>.<ext>`.
    func store(key: String, from temporary: URL, ext: String) {
        let fileManager = FileManager.default
        guard OfflineID.isValid(key), ext.allSatisfy({ $0.isLetter || $0.isNumber }) else {
            try? fileManager.removeItem(at: temporary)
            return
        }
        try? fileManager.createDirectory(at: root, withIntermediateDirectories: true)
        let name = "\(key).\(ext)"
        let destination = root.appending(path: name)
        try? fileManager.removeItem(at: destination)
        guard (try? fileManager.moveItem(at: temporary, to: destination)) != nil else { return }
        let size = (try? destination.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        entries.removeAll { $0.key == key }
        entries.append(CacheEntry(key: key, file: name, bytes: Int64(size), lastPlayed: .now))
        saveIndex()
    }

    private static let indexName = "index.json"

    private func saveIndex() {
        try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try? JSONEncoder().encode(entries).write(to: root.appending(path: Self.indexName), options: .atomic)
    }
}
