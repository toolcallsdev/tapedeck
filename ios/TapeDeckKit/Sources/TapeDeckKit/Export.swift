import Foundation

// What a chosen account export becomes before it goes to the server (`POST /api/my/import`), as the Mac app's
// `player/core/src/export.rs` does it.
//
// A zip goes as it is, streamed from disk: the server opens it (zips inside included). A folder, a few chosen files
// or a single `Library.xml` send only the library files among them (Spotify's listening history is one of them), never
// another service's play history or videos, so an unpacked Takeout folder with gigabytes of videos still uploads in a
// moment. Sizes and counts are checked from the file system before anything is read.

public enum Upload: Equatable, Sendable {
    /// A zip, streamed from disk as it is.
    case zip(url: URL, size: Int)
    /// Library files as path inside the export → text; zips inside an unpacked export (Apple's
    /// `Apple Music Library Tracks.json.zip`) as path → bytes; and the files left out, with why, to show the person.
    case files(files: [String: String], zips: [String: Data], skipped: [String])

    /// The files left out of a folder upload, each with why.
    public var skipped: [String] {
        if case .files(_, _, let skipped) = self { return skipped }
        return []
    }

    /// About how many bytes the upload sends (base64 makes a zip inside a folder a third larger).
    var sendSize: Int {
        switch self {
        case .zip(_, let size): size
        case .files(let files, let zips, _):
            files.values.reduce(0) { $0 + $1.utf8.count } + zips.values.reduce(0) { $0 + $1.count * 4 / 3 }
        }
    }
}

/// Why an export can't be sent: a sentence for the person.
public struct ExportError: Error, Equatable, LocalizedError, Sendable {
    public let message: String
    public init(_ message: String) { self.message = message }
    public var errorDescription: String? { message }
}

public enum Export {
    /// Larger than this is a Takeout export with videos left in; the person is told to export again without them.
    public static let zipMax = 4 * 1024 * 1024 * 1024
    /// One library file; the largest real one (Apple's library tracks for 20,000 songs) is tens of MB.
    static let fileMax = 50 * 1024 * 1024
    /// Everything a folder upload sends; base64 and JSON make the body about a third larger, under the server's 200 MB.
    static let sendMax = 140 * 1024 * 1024
    /// Files and folders looked at, and how deep, before a folder is called "not an export".
    static let entriesMax = 20_000
    static let depthMax = 12
    /// Searches, Apple play-activity CSVs and comments are never sent (the same list as the Mac app). Spotify's
    /// listening history and YouTube Takeout `watch-history.json` (plus localized JSON equivalents) travel so Recap
    /// and taste import can read them.
    static let skip = ["search-history", "play activity", "container activity", "comments"]

    static let tooMany = "That folder has too many files to be a music export. Choose the folder your music service sent you."

    /// One chosen zip, folder or file, or several chosen together (an unpacked folder's files: one upload).
    /// Throws an `ExportError` whose message is a sentence for the person.
    public static func read(_ urls: [URL]) throws -> Upload {
        if urls.count == 1, urls[0].pathExtension.lowercased() == "zip" {
            guard let (_, size) = kind(urls[0].resolvingSymlinksInPath()) else { throw ExportError("Tapedeck can't open that file.") }
            if size > zipMax { throw ExportError("That zip is larger than 4 GB. In Google Takeout, untick videos and export again.") }
            return .zip(url: urls[0], size: size)
        }
        if urls.isEmpty { throw ExportError("Choose the zip file or folder your music service sent you.") }
        var plan = Plan()
        for chosen in urls {
            let url = chosen.resolvingSymlinksInPath()
            guard let (isFolder, size) = kind(url) else { throw ExportError("Tapedeck can't open that file.") }
            let name = chosen.lastPathComponent
            if isFolder {
                try plan.walk(url, inside: "", depth: 0)
            } else if name.lowercased().hasSuffix(".zip") && size > fileMax {
                throw ExportError("Choose one export zip at a time, or the whole unpacked folder.")
            } else {
                let before = plan.found.count + plan.skipped.count
                plan.add(inside: name, url: url, size: size)
                if plan.found.count + plan.skipped.count == before && urls.count > 1 {
                    plan.skipped.append("\(name) (not part of a music export)")
                }
            }
        }
        return try plan.read()
    }

    /// Is it a folder, and how large is it? `nil` when it can't be looked at. A link is not followed.
    static func kind(_ url: URL) -> (isFolder: Bool, size: Int)? {
        guard let a = try? FileManager.default.attributesOfItem(atPath: url.path), let type = a[.type] as? FileAttributeType else { return nil }
        if type == .typeDirectory { return (true, 0) }
        guard type == .typeRegular else { return nil }
        return (false, (a[.size] as? NSNumber)?.intValue ?? 0)
    }

    static func libraryExt(_ low: String) -> Bool {
        [".json", ".csv", ".xml", ".txt"].contains { low.hasSuffix($0) }
    }

    static func isSkipped(_ inside: String) -> Bool {
        let low = inside.lowercased()
        if low.contains("watch-history") && !isYouTubeTakeoutPath(inside) { return true }
        return skip.contains { low.contains($0) }
    }

    /// True when `path` ends with Google Takeout's English `watch-history.json` filename.
    public static func isYouTubeTakeoutPath(_ path: String) -> Bool {
        let name = path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? path
        return name.lowercased() == "watch-history.json"
    }

    /// Google Takeout localizes the history filename to the account's language (e.g. Spanish
    /// `historial de reproducciones.json`). Detect YouTube Takeout history JSON by its row shape.
    public static func isYouTubeTakeoutHistoryJSON(_ raw: String) -> Bool {
        guard let data = raw.data(using: .utf8),
              let rows = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else { return false }
        return rows.contains { row in
            row["header"] is String && row["titleUrl"] is String && row["time"] is String
        }
    }

    /// UTF-8, or UTF-16 with a byte-order mark (the Music app's plain-text playlist export).
    static func text(_ data: Data) -> String {
        let b = [UInt8](data)
        func utf16(littleEndian: Bool) -> String {
            var units: [UInt16] = []
            units.reserveCapacity(b.count / 2)
            var i = 2
            while i + 1 < b.count {
                let first = UInt16(b[i]), second = UInt16(b[i + 1])
                units.append(littleEndian ? (second << 8) | first : (first << 8) | second)
                i += 2
            }
            return String(decoding: units, as: UTF16.self)
        }
        if b.starts(with: [0xFF, 0xFE]) { return utf16(littleEndian: true) }
        if b.starts(with: [0xFE, 0xFF]) { return utf16(littleEndian: false) }
        if b.starts(with: [0xEF, 0xBB, 0xBF]) { return String(decoding: b.dropFirst(3), as: UTF8.self) }
        return String(decoding: b, as: UTF8.self)
    }
}

/// A file found on disk, not read yet.
private struct Found {
    let inside: String
    let url: URL
    let size: Int
    let zip: Bool
}

/// What to send, decided from names and sizes only.
private struct Plan {
    var found: [Found] = []
    var skipped: [String] = []
    var seen = 0

    /// One file: a library file to send, a zip inside an export, a library file too large to send, or nothing.
    /// `inside` is its path inside the export.
    mutating func add(inside: String, url: URL, size: Int) {
        let low = inside.lowercased()
        let name = inside.split(separator: "/").last.map(String.init) ?? ""
        if name.hasPrefix("._") || Export.isSkipped(inside) { return }
        let zip = low.hasSuffix(".zip")
        guard zip || Export.libraryExt(low) else { return }
        if size > Export.fileMax && zip {
            skipped.append("\(name) (a whole export zip: choose it on its own)")
        } else if size > Export.fileMax {
            skipped.append("\(name) (too large)")
        } else if found.contains(where: { $0.inside == inside }) {
            // Two chosen files with one name would land on one key, and the server would see only the last.
            skipped.append("\(name) (another chosen file has the same name)")
        } else {
            found.append(Found(inside: inside, url: url, size: size, zip: zip))
        }
    }

    /// Every file under `dir`. Only the path inside the export counts: a parent folder named "comments" mustn't
    /// hide everything.
    mutating func walk(_ dir: URL, inside: String, depth: Int) throws {
        if depth > Export.depthMax {
            throw ExportError("That folder is nested too deep to be a music export. Choose the folder your music service sent you.")
        }
        let names: [String]
        do { names = try FileManager.default.contentsOfDirectory(atPath: dir.path) } catch {
            throw ExportError("Tapedeck can't open that folder: \(error.localizedDescription)")
        }
        seen += names.count
        if seen > Export.entriesMax { throw ExportError(Export.tooMany) }
        for name in names.sorted() {
            let url = dir.appendingPathComponent(name)
            guard let (isFolder, size) = Export.kind(url) else { continue }
            let path = inside.isEmpty ? name : "\(inside)/\(name)"
            if isFolder {
                try walk(url, inside: path, depth: depth + 1)
            } else {
                add(inside: path, url: url, size: size)
            }
        }
    }

    /// Read what was planned. A file that can't be read is listed as skipped, not dropped silently.
    func read() throws -> Upload {
        if found.reduce(0, { $0 + $1.size }) > Export.sendMax {
            throw ExportError("Those files are too large to be a music library. Choose the zip your music service sent you instead.")
        }
        var files: [String: String] = [:], zips: [String: Data] = [:], skipped = self.skipped
        for f in found {
            guard let bytes = try? Data(contentsOf: f.url) else {
                skipped.append("\(f.inside) (can't be read)")
                continue
            }
            if f.zip { zips[f.inside] = bytes } else { files[f.inside] = Export.text(bytes) }
        }
        if files.isEmpty && zips.isEmpty {
            if let first = skipped.first { throw ExportError("No library file Tapedeck could read: \(first).") }
            throw ExportError("No library files there. Choose the zip or folder your music service sent you.")
        }
        return .files(files: files, zips: zips, skipped: skipped)
    }
}
