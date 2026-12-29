import Foundation

// The first seconds of a song, kept on the phone before anyone presses play. On a 0.49 Mbps line a song that has them starts in
// 0.2 s, and one that has not in 1 s (AVPlayer behind a throttled proxy, 2026-12-28). The server cuts songs up (`api/hls`), and
// AVPlayer takes the pieces of a playlist only from http addresses, so the app serves the kept ones to it on the phone itself.

extension Client {
    /// The song as a playlist of short pieces. Servers whose health says `pieces` have it.
    public func piecesURL(_ videoId: String) -> URL {
        url("api/hls/\(videoId)/index.m3u8", token.map { [("t", $0)] } ?? [])
    }
}

/// The kept start of one song: a playlist that names the kept pieces by their local names and the rest by the server's addresses.
public struct SongStart: Sendable, Equatable {
    /// Four seconds: the server cuts a song into pieces of 1, 1, 2, 2… s. The rest has to come before they are over.
    public static let pieces = 3

    /// What to fetch for a start, read from the server's playlist.
    public struct Plan: Sendable, Equatable {
        public let playlist: String
        /// Local name and address: the header, then the first pieces.
        public let files: [(name: String, url: URL)]

        public static func == (a: Plan, b: Plan) -> Bool {
            a.playlist == b.playlist && a.files.map(\.name) == b.files.map(\.name) && a.files.map(\.url) == b.files.map(\.url)
        }
    }

    public static let playlistName = "index.m3u8"
    public let files: [String: Data]

    public init(plan: Plan, contents: [Data]) {
        var files = [Self.playlistName: Data(plan.playlist.utf8)]
        for (file, data) in zip(plan.files, contents) { files[file.name] = data }
        self.files = files
    }

    public var bytes: Int { files.values.reduce(0) { $0 + $1.count } }

    /// nil when `text` is no playlist with a header and pieces.
    public static func plan(_ text: String, at base: URL) -> Plan? {
        guard text.hasPrefix("#EXTM3U") else { return nil }
        var files: [(String, URL)] = [], lines: [String] = [], header = false, count = 0
        let mapStart = "#EXT-X-MAP:URI=\""
        for line in text.split(whereSeparator: \.isNewline).map(String.init) {
            if line.hasPrefix(mapStart) {
                let rest = line.dropFirst(mapStart.count)
                guard let quote = rest.firstIndex(of: "\""), let url = absolute(String(rest[..<quote]), base) else { return nil }
                files.append(("init.mp4", url))
                header = true
                lines.append("\(mapStart)init.mp4\"" + rest[rest.index(after: quote)...])
            } else if line.hasPrefix("#") {
                lines.append(line)
            } else {
                guard let url = absolute(line, base) else { return nil }
                if count < pieces {
                    files.append(("\(count).m4s", url))
                    lines.append("\(count).m4s")
                } else {
                    lines.append(url.absoluteString)
                }
                count += 1
            }
        }
        guard header, count > 0 else { return nil }
        return Plan(playlist: lines.joined(separator: "\n") + "\n", files: files.map { (name: $0.0, url: $0.1) })
    }

    private static func absolute(_ address: String, _ base: URL) -> URL? {
        guard let url = URL(string: address, relativeTo: base)?.absoluteURL, url.scheme == "http" || url.scheme == "https" else { return nil }
        return url
    }
}

/// The answers of the phone's own little server. `path`: what comes after the address, "/secret/video id/name".
public enum StartServer {
    /// The path a request asks for; nil while the request is not complete, "" when it is none of ours.
    public static func path(of request: Data) -> String? {
        guard let end = request.range(of: Data("\r\n\r\n".utf8)) else { return nil }
        let first = String(decoding: request[request.startIndex..<end.lowerBound], as: UTF8.self).split(separator: "\r\n").first ?? ""
        let words = first.split(separator: " ")
        return words.count == 3 && words[0] == "GET" ? String(words[1]) : ""
    }

    public static func answer(_ path: String, secret: String, files: (String) -> [String: Data]?) -> Data {
        let parts = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard parts.count == 4, parts[0].isEmpty, parts[1] == secret, let data = files(parts[2])?[parts[3]] else {
            return Data("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".utf8)
        }
        let type = parts[3] == SongStart.playlistName ? "application/vnd.apple.mpegurl" : "audio/mp4"
        return Data("HTTP/1.1 200 OK\r\nContent-Type: \(type)\r\nContent-Length: \(data.count)\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n".utf8) + data
    }
}

/// Which starts to fetch, and which to forget.
public struct StartQueue: Sendable {
    /// Songs on the screen that get a start: about a screenful. Each one costs the phone about 70 KB and the server a look-up at YouTube.
    public static let onScreen = 8
    public static let kept = 40

    /// Songs whose rows are on the screen, or on a page behind it: pages in the back keep their rows. `turn` counts the moments at
    /// which rows appeared, so a page that has just opened comes before the ones behind it, and its own rows from the top down.
    private var rows: [(id: String, turn: Int)] = []
    public var shown: [String] { rows.map(\.id) }
    /// The songs after and before the playing one. They come first.
    public var around: [String] = []
    /// Kept starts, the one used longest ago first.
    public private(set) var have: [String] = []
    /// Songs whose start the server refused.
    public private(set) var refused: Set<String> = []
    /// Songs the server can't cut up.
    public private(set) var whole: Set<String> = []

    public init() {}

    /// `later`: some time after the row before it, so not part of the same page or scroll.
    public mutating func appeared(_ id: String, later: Bool = false) { rows.append((id, (rows.last?.turn ?? 0) + (later ? 1 : 0))) }
    /// A song can be on the screen twice; one row that leaves takes one of them away, the newest.
    public mutating func left(_ id: String) { if let i = rows.lastIndex(where: { $0.id == id }) { rows.remove(at: i) } }

    public var next: String? {
        var seen: Set<String> = []
        let newest = rows.enumerated().sorted { ($1.element.turn, $0.offset) < ($0.element.turn, $1.offset) }.map(\.element.id)
        let wanted = around + newest.filter { seen.insert($0).inserted }.prefix(Self.onScreen)
        return wanted.first { !have.contains($0) && !refused.contains($0) && !whole.contains($0) }
    }

    /// `next` follows the playing song: it can't scroll away.
    public var nextFollows: Bool { next.map(around.contains) ?? false }

    /// Returns the songs whose starts are to be forgotten.
    public mutating func got(_ id: String) -> [String] {
        used(id)
        let inSight = Set(shown)
        var gone: [String] = []
        while have.count > Self.kept, let i = have.firstIndex(where: { $0 != id && !around.contains($0) && !inSight.contains($0) }) {
            gone.append(have.remove(at: i))
        }
        return gone
    }

    public mutating func used(_ id: String) {
        have.removeAll { $0 == id }
        have.append(id)
    }

    public mutating func failed(_ id: String) { refused.insert(id) }
    public mutating func playsWhole(_ id: String) { whole.insert(id) }
}
