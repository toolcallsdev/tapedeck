import Foundation

// Songs downloaded to the phone for offline play: the rules, with no UI and no network. The app's DownloadStore and
// background downloader sit on top of these.

/// Which video ids may become file names. YouTube ids are 11 of these characters; nothing else (no dots, no slashes,
/// no letters outside ASCII) ever reaches the disk.
public enum OfflineID {
    public static func isValid(_ id: String) -> Bool {
        let bytes = id.utf8
        guard (1...64).contains(bytes.count) else { return false }
        return bytes.allSatisfy { b in
            (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A) || b == 0x2D || b == 0x5F
        }
    }
}

/// One downloaded (or downloading) song.
public struct OfflineEntry: Codable, Equatable, Sendable {
    public enum State: String, Codable, Sendable { case waiting, done, failed }

    /// The video id; always valid (`OfflineID.isValid`).
    public var id: String
    public var track: Track
    public var state: State
    /// `<id>.<ext>` inside the downloads folder, once done.
    public var file: String?
    public var bytes: Int64
    public var added: Date
    /// Shared ownership pins keeping this download on disk (e.g. `"track:<id>"`, `"album:<albumId>"`, `"playlist:<playlistId>"`).
    public var pins: Set<String>
    /// Server revision validator (`ETag` / `X-Tapedeck-Revision`) for revision-guarded resumes.
    public var revision: String?

    public static func trackPin(_ id: String) -> String { "track:\(id)" }

    public init(id: String, track: Track, state: State, file: String? = nil, bytes: Int64 = 0, added: Date,
                pins: Set<String>? = nil, revision: String? = nil) {
        self.id = id; self.track = track; self.state = state; self.file = file; self.bytes = bytes; self.added = added
        self.pins = pins ?? [Self.trackPin(id)]
        self.revision = revision
    }

    enum CodingKeys: String, CodingKey { case id, track, state, file, bytes, added, pins, revision }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        track = try c.decode(Track.self, forKey: .track)
        state = try c.decode(State.self, forKey: .state)
        file = try c.decodeIfPresent(String.self, forKey: .file)
        bytes = try c.decode(Int64.self, forKey: .bytes)
        added = try c.decode(Date.self, forKey: .added)
        let decodedPins = try c.decodeIfPresent(Set<String>.self, forKey: .pins)
        pins = (decodedPins?.isEmpty == false) ? decodedPins! : [Self.trackPin(id)]
        revision = try c.decodeIfPresent(String.self, forKey: .revision)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(track, forKey: .track)
        try c.encode(state, forKey: .state)
        try c.encodeIfPresent(file, forKey: .file)
        try c.encode(bytes, forKey: .bytes)
        try c.encode(added, forKey: .added)
        try c.encode(pins.sorted(), forKey: .pins)
        try c.encodeIfPresent(revision, forKey: .revision)
    }
}

/// The list of downloads, kept as `index.json` in the downloads folder. Newest first.
public struct OfflineIndex: Codable, Equatable, Sendable {
    public private(set) var entries: [OfflineEntry]

    public init(entries: [OfflineEntry] = []) { self.entries = entries }

    public func entry(_ id: String) -> OfflineEntry? { entries.first { $0.id == id } }

    /// Songs on the phone and ready to play.
    public var done: [OfflineEntry] { entries.filter { $0.state == .done } }
    public var waiting: [OfflineEntry] { entries.filter { $0.state == .waiting } }
    /// Space the finished downloads take.
    public var doneBytes: Int64 { done.reduce(0) { $0 + $1.bytes } }

    /// Asks for these songs under `pin` (defaults to per-track `"track:<id>"`). Always attaches `pin` to existing
    /// entries (even when already downloaded). Returns only the songs that need a download now: a song with a valid id
    /// that isn't already on the phone or on its way. A song that failed before is asked for again. Songs come first
    /// in the list in the order given.
    public mutating func want(_ tracks: [Track], pin: String? = nil, at date: Date) -> [Track] {
        var fresh: [OfflineEntry] = []
        var start: [Track] = []
        var seen = Set<String>()
        for t in tracks {
            guard t.kind == .song, let id = t.videoId, OfflineID.isValid(id), seen.insert(id).inserted else { continue }
            let ownerPin = (pin?.isEmpty == false) ? pin! : OfflineEntry.trackPin(id)
            if let i = entries.firstIndex(where: { $0.id == id }) {
                entries[i].pins.insert(ownerPin)
                guard entries[i].state == .failed else { continue }
                entries[i].state = .waiting
                start.append(t)
            } else {
                fresh.append(OfflineEntry(id: id, track: t, state: .waiting, added: date, pins: [ownerPin]))
                start.append(t)
            }
        }
        entries.insert(contentsOf: fresh, at: 0)
        return start
    }

    /// Removes `pin` from matching entries (all entries if `ids` is nil). Only removes an entry—and returns it for
    /// file deletion—when its last remaining pin is removed.
    @discardableResult
    public mutating func removePin(_ pin: String, for ids: Set<String>? = nil) -> [OfflineEntry] {
        guard !pin.isEmpty else { return [] }
        var removed: [OfflineEntry] = []
        var i = 0
        while i < entries.count {
            if let ids, !ids.contains(entries[i].id) {
                i += 1
                continue
            }
            entries[i].pins.remove(pin)
            if entries[i].pins.isEmpty {
                removed.append(entries.remove(at: i))
            } else {
                i += 1
            }
        }
        return removed
    }

    /// Entries currently kept alive by `pin`.
    public func entries(pinnedBy pin: String) -> [OfflineEntry] {
        entries.filter { $0.pins.contains(pin) }
    }

    /// A download landed as `file` (`<id>.<ext>`). False, and nothing changes, when the song isn't wanted any more
    /// (it was removed while downloading) or the name isn't this song's: the caller deletes that file.
    @discardableResult
    public mutating func finished(_ id: String, file: String, bytes: Int64, revision: String? = nil) -> Bool {
        guard let i = entries.firstIndex(where: { $0.id == id }), OfflineFolder.idOf(file: file) == id else { return false }
        entries[i].state = .done
        entries[i].file = file
        entries[i].bytes = bytes
        if let revision { entries[i].revision = revision }
        return true
    }

    /// Records or clears the server revision validator (`ETag` / `X-Tapedeck-Revision`) for a tracked song.
    @discardableResult
    public mutating func setRevision(_ revision: String?, of id: String) -> Bool {
        guard let i = entries.firstIndex(where: { $0.id == id }), entries[i].revision != revision else { return false }
        entries[i].revision = revision
        return true
    }

    public mutating func failed(_ id: String) {
        guard let i = entries.firstIndex(where: { $0.id == id }), entries[i].state == .waiting else { return }
        entries[i].state = .failed
    }

    /// The length of a song that was listed without one. False when nothing changed.
    public mutating func setLength(_ seconds: Int, of id: String) -> Bool {
        guard seconds > 0, let i = entries.firstIndex(where: { $0.id == id }), (entries[i].track.duration ?? 0) <= 0 else { return false }
        entries[i].track.duration = seconds
        return true
    }

    /// Forgets the song; the removed entry says which file to delete.
    @discardableResult
    public mutating func remove(_ id: String) -> OfflineEntry? {
        guard let i = entries.firstIndex(where: { $0.id == id }) else { return nil }
        return entries.remove(at: i)
    }

    /// The file to play for `id`, if the song is downloaded and its file is still there. The player asks this before
    /// it streams: a local file always wins.
    public func localFile(for id: String, in root: URL, exists: (URL) -> Bool) -> URL? {
        guard let e = entry(id), e.state == .done, let file = e.file, let url = OfflineFolder.url(of: file, in: root),
              exists(url) else { return nil }
        return url
    }

    /// "12 songs · 84 MB", the finished downloads, as the Mac's list pages count their songs.
    public var summary: String {
        let n = done.count
        return "\(n) song\(n == 1 ? "" : "s") · \(OfflineSize.text(doneBytes))"
    }
}

/// Sizes as the iPhone's Storage settings show them: decimal units, one decimal under 10.
public enum OfflineSize {
    public static func text(_ bytes: Int64) -> String {
        let b = Double(max(0, bytes))
        if b < 1_000_000 { return "\(Int((b / 1_000).rounded(.up))) KB" }
        if b < 1_000_000_000 { return scaled(b / 1_000_000, "MB") }
        return scaled(b / 1_000_000_000, "GB")
    }

    private static func scaled(_ v: Double, _ unit: String) -> String {
        if v < 9.95 { return String(format: "%.1f", v) + " " + unit }
        return "\(Int(v.rounded())) \(unit)"
    }

    /// From the response MIME type, parameters stripped: only formats the phone can play from a file.
    public static func fileExtension(mimeType: String?) -> String? {
        guard let type = mimeType?.split(separator: ";").first?.trimmingCharacters(in: .whitespaces).lowercased() else { return nil }
        switch type {
        case "audio/mpeg": return "mp3"
        case "audio/mp4", "audio/x-m4a": return "m4a"
        case "audio/aac": return "aac"
        case "audio/flac", "audio/x-flac": return "flac"
        case "audio/wav", "audio/x-wav", "audio/wave": return "wav"
        default: return nil
        }
    }

    static let extensions: Set<String> = ["mp3", "m4a", "aac", "flac", "wav"]
}

/// The downloads folder on disk. It owns one folder and touches nothing outside it: every file name is built from a
/// valid id and a known extension, and every path is checked to sit directly inside the folder.
public struct OfflineFolder: Sendable {
    public let root: URL
    public static let indexName = "index.json"

    public init(root: URL) { self.root = root.standardizedFileURL }

    /// `<id>.<ext>`, or nil when the id or the extension isn't allowed.
    public static func fileName(id: String, ext: String) -> String? {
        guard OfflineID.isValid(id), OfflineSize.extensions.contains(ext) else { return nil }
        return "\(id).\(ext)"
    }

    /// The id a file name belongs to, if the name is one this folder could have written.
    public static func idOf(file: String) -> String? {
        let parts = file.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 2, fileName(id: String(parts[0]), ext: String(parts[1])) == file else { return nil }
        return String(parts[0])
    }

    /// Where a stored file name lives; nil for a name this folder would never write (an edited index can't point
    /// anywhere else).
    public static func url(of file: String, in root: URL) -> URL? {
        guard idOf(file: file) != nil else { return nil }
        let base = root.standardizedFileURL
        let url = base.appendingPathComponent(file, isDirectory: false).standardizedFileURL
        guard url.deletingLastPathComponent().path == base.path else { return nil }
        return url
    }

    public func url(of file: String) -> URL? { Self.url(of: file, in: root) }

    /// Creates the folder, kept out of iCloud backups (the songs come back from the server).
    public func prepare() {
        try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        var r = root
        try? r.setResourceValues(values)
    }

    public func loadIndex() -> OfflineIndex {
        guard let data = try? Data(contentsOf: root.appendingPathComponent(Self.indexName)),
              let index = try? JSONDecoder().decode(OfflineIndex.self, from: data) else { return OfflineIndex() }
        // Entries that break the rules (a hand-edited index) are dropped.
        return OfflineIndex(entries: index.entries.filter { e in
            OfflineID.isValid(e.id) && (e.file.map { OfflineFolder.idOf(file: $0) == e.id } ?? true)
        })
    }

    public func save(_ index: OfflineIndex) {
        prepare()
        try? JSONEncoder().encode(index).write(to: root.appendingPathComponent(Self.indexName), options: .atomic)
    }

    /// Moves a finished download in as `<id>.<ext>`, replacing an older copy. Returns its name and size, or nil
    /// (and the temporary file is deleted) when the id or the format isn't allowed or the move fails.
    public func adopt(_ temporary: URL, id: String, ext: String) -> (file: String, bytes: Int64)? {
        let fm = FileManager.default
        guard let name = Self.fileName(id: id, ext: ext), let destination = url(of: name) else {
            try? fm.removeItem(at: temporary)
            return nil
        }
        prepare()
        try? fm.removeItem(at: destination)
        do { try fm.moveItem(at: temporary, to: destination) } catch {
            try? fm.removeItem(at: temporary)
            return nil
        }
        return (name, Self.size(destination))
    }

    /// Deletes one song's file.
    public func delete(file: String) {
        guard let url = url(of: file) else { return }
        try? FileManager.default.removeItem(at: url)
    }

    /// Deletes every file in the folder that no finished entry points at (a download removed while it was landing,
    /// a song whose entry was lost), skipping any file whose song id is in `excludingIDs` (e.g. active playback reader leases).
    /// Returns the bytes freed.
    @discardableResult
    public func sweep(keeping index: OfflineIndex, excludingIDs: Set<String> = []) -> Int64 {
        let keep = Set(index.done.compactMap(\.file)).union([Self.indexName])
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: root.path) else { return 0 }
        var freed: Int64 = 0
        for name in names where !keep.contains(name) {
            if let id = Self.idOf(file: name), excludingIDs.contains(id) { continue }
            let url = root.appendingPathComponent(name)
            let size = Self.size(url)
            if (try? FileManager.default.removeItem(at: url)) != nil { freed += size }
        }
        return freed
    }

    /// Bytes the folder's song files take on disk now.
    public func usedBytes() -> Int64 {
        guard let names = try? FileManager.default.contentsOfDirectory(atPath: root.path) else { return 0 }
        return names.filter { $0 != Self.indexName }.reduce(0) { $0 + Self.size(root.appendingPathComponent($1)) }
    }

    static func size(_ url: URL) -> Int64 {
        Int64((try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
    }
}
