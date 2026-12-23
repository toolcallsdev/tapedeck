import Foundation

// Library, Likes and download jobs: the shapes of the Mac app's `player/core/src/types.rs`, and the words its
// Library, Likes and Activity pages say (`player/ui/src/view/library.rs`, `activity.rs`, `when.rs`). The words
// live here, not in the views, so the package's tests check them.

/// A download job (`GET api/jobs`): one row of the Activity page.
public struct Job: Decodable, Identifiable, Hashable, Sendable {
    public var id: Int
    /// "queued", "running", "done", "failed" or "undone".
    public var status: String
    public var label: String?
    /// "owner", "agent", or a person's account name.
    public var actor: String?
    public var total: Int
    public var done: Int
    /// Files the job made, which are what Undo deletes. Nil: an older server, which doesn't say.
    public var added: Int?
    public var failed: Int
    /// Server times, e.g. "2026-11-30T21:10:00.000000+00:00".
    public var created: String?
    public var finished: String?

    public init(id: Int, status: String, label: String? = nil, actor: String? = nil, total: Int = 0, done: Int = 0,
                added: Int? = nil, failed: Int = 0, created: String? = nil, finished: String? = nil) {
        self.id = id; self.status = status; self.label = label; self.actor = actor; self.total = total
        self.done = done; self.added = added; self.failed = failed; self.created = created; self.finished = finished
    }

    enum CodingKeys: String, CodingKey { case id, status, label, actor, total, done, added, failed, created, finished }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int.self, forKey: .id)
        status = try c.decode(String.self, forKey: .status)
        label = try c.decodeIfPresent(String.self, forKey: .label)
        actor = try c.decodeIfPresent(String.self, forKey: .actor)
        total = try c.decodeIfPresent(Int.self, forKey: .total) ?? 0
        done = try c.decodeIfPresent(Int.self, forKey: .done) ?? 0
        added = try c.decodeIfPresent(Int.self, forKey: .added)
        failed = try c.decodeIfPresent(Int.self, forKey: .failed) ?? 0
        created = try c.decodeIfPresent(String.self, forKey: .created)
        finished = try c.decodeIfPresent(String.self, forKey: .finished)
    }

    /// Queued or running: the Activity page reloads while a job is.
    public var isActive: Bool { status == "queued" || status == "running" }

    /// Undo is offered for finished jobs that made files; the server refuses it (409) while a job runs.
    public var canUndo: Bool { (status == "done" || status == "failed") && added != 0 }

    /// How far a running job is, 0 to 1.
    public var progress: Double { total == 0 ? 0 : min(max(Double(done) / Double(total), 0), 1) }

    /// The row's title: the job's label, or "Download".
    public var title: String { label ?? "Download" }

    public var byAgent: Bool { actor == "agent" }

    /// "Started by owner · 20 songs" for the server's owner, "Started by an agent · 1 song", or "Started by sam · 1 song".
    public var startedLine: String {
        "Started by \(byAgent ? "an agent" : actor ?? "owner") · \(total) song\(total == 1 ? "" : "s")"
    }

    /// "7 / 20" beside the progress bar of a running job.
    public var countLine: String { "\(done) / \(total)" }

    /// The colour of a status chip.
    public enum Tone: Sendable { case plain, ok, bad }

    /// The status chip of a job that isn't running (a running job shows a progress bar instead).
    public var chip: (label: String, tone: Tone)? {
        switch status {
        case "running": return nil
        case "queued": return ("Queued", Tone.plain)
        case "done": return ("Done", Tone.ok)
        case "failed": return ("Failed", Tone.bad)
        case "undone": return ("Undone", Tone.plain)
        default: return ("Unknown", Tone.plain)
        }
    }

    /// "2 failed": a second chip when some songs of a job that isn't running failed.
    public var failedChip: String? { status != "running" && failed > 0 ? "\(failed) failed" : nil }

    /// The time column: relative while the job is active, its local date and time after.
    public func timeLine(now: Double = Date().timeIntervalSince1970, zone: TimeZone = .current) -> String {
        let at = created.flatMap(LibraryText.parseISO)
        switch (status, at) {
        case ("queued", _): return "Waiting"
        case ("running", let at?): return "Started \(LibraryText.ago(now - at))"
        case (_, let at?): return LibraryText.dateTime(at, zone: zone)
        default: return ""
        }
    }
}

/// One thing to download into the server's Navidrome library (`POST api/downloads`), written as the server reads
/// it: `{"video_id": "…"}`, `{"album_id": "…"}`, `{"playlist_id": "…"}` or `{"spotify": "…"}`.
public enum DownloadItem: Encodable, Equatable, Sendable {
    case videoId(String), albumId(String), playlistId(String), spotify(String)

    /// What downloading this row means: a song by its video id, an album or a playlist by its id. Artists don't
    /// download. Only the id is kept: nothing else about the row, and never its job, goes back to the server.
    public init?(_ t: Track) {
        switch t.kind {
        case .song:
            guard let v = t.videoId, !v.isEmpty else { return nil }
            self = .videoId(v)
        case .album:
            guard let a = t.albumId, !a.isEmpty else { return nil }
            self = .albumId(a)
        case .playlist:
            guard let p = t.playlistId, !p.isEmpty else { return nil }
            self = .playlistId(p)
        case .artist:
            return nil
        }
    }

    enum CodingKeys: String, CodingKey {
        case videoId = "video_id", albumId = "album_id", playlistId = "playlist_id", spotify
    }

    public func encode(to e: Encoder) throws {
        var c = e.container(keyedBy: CodingKeys.self)
        switch self {
        case .videoId(let v): try c.encode(v, forKey: .videoId)
        case .albumId(let v): try c.encode(v, forKey: .albumId)
        case .playlistId(let v): try c.encode(v, forKey: .playlistId)
        case .spotify(let v): try c.encode(v, forKey: .spotify)
        }
    }
}

/// The words and small sums of the Mac app's Library, Likes and Activity pages.
public enum LibraryText {
    /// The Library filter (`filter_rows`): rows whose title, artists or album contain `q`, ignoring case.
    public static func filter(_ rows: [Track], _ q: String) -> [Track] {
        let q = q.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty { return rows }
        return rows.filter {
            $0.title.lowercased().contains(q) || $0.artistLine.lowercased().contains(q)
                || ($0.album?.lowercased().contains(q) ?? false)
        }
    }

    /// Songs from A to Z by title, or by first artist and then title, ignoring case (Your Library's sort menu).
    public static func alphabetical(_ rows: [Track], byArtist: Bool = false) -> [Track] {
        rows.sorted {
            let c = byArtist ? ($0.artists.first ?? "").localizedCaseInsensitiveCompare($1.artists.first ?? "") : .orderedSame
            return (c == .orderedSame ? $0.title.localizedCaseInsensitiveCompare($1.title) : c) == .orderedAscending
        }
    }

    /// "20 songs · 1 hr 4 min" from the rows' lengths (`songs_and_time`).
    public static func songsAndTime(_ tracks: [Track]) -> String {
        let n = tracks.count
        let secs = tracks.reduce(0) { $0 + max(0, $1.duration ?? 0) }
        return "\(n) song\(n == 1 ? "" : "s") · \(total(seconds: secs))"
    }

    /// "1 hr 4 min" or "19 min" (`fmt_total`).
    public static func total(seconds: Int) -> String {
        let mins = Int((Double(seconds) / 60).rounded())   // before the split, or 59:30 reads "60 min"
        let h = mins / 60, m = mins % 60
        return h > 0 ? "\(h) hr \(m) min" : "\(m) min"
    }

    /// How long ago, as the pages say it: "just now", "4 min ago", "2 hr ago", "3 days ago".
    public static func ago(_ seconds: Double) -> String {
        let m = Int((max(seconds, 0) / 60).rounded(.down))
        switch m {
        case 0: return "just now"
        case 1...59: return "\(m) min ago"
        case 60...2879: return "\(m / 60) hr ago"
        default: return "\(m / 1440) days ago"
        }
    }

    /// Unix seconds of a server time: "2026-11-30T21:10:00.000000+00:00", "2026-11-30 10:00:00" or "…Z".
    /// No zone means UTC.
    public static func parseISO(_ text: String) -> Double? {
        let s = Array(text.trimmingCharacters(in: .whitespacesAndNewlines).utf8)
        func number(_ v: ArraySlice<UInt8>, _ from: Int, _ to: Int) -> Int? {
            let a = v.startIndex + from, b = v.startIndex + to
            guard from < to, b <= v.endIndex else { return nil }
            return Int(String(decoding: v[a..<b], as: UTF8.self))
        }
        guard s.count >= 10, let y = number(s[...], 0, 4), let mo = number(s[...], 5, 7), let d = number(s[...], 8, 10) else {
            return nil
        }
        let rest: ArraySlice<UInt8> = s.count > 11 ? s[11...] : []
        let hh = number(rest, 0, 2) ?? 0, mm = number(rest, 3, 5) ?? 0, ss = number(rest, 6, 8) ?? 0
        var offset = 0
        // The zone is the last "+" or "-" after the clock time ("21:10:00" is 8 characters).
        if let i = rest.lastIndex(where: { $0 == UInt8(ascii: "+") || $0 == UInt8(ascii: "-") }), i - rest.startIndex >= 8 {
            let zone = rest[i...]
            guard let zh = number(zone, 1, 3) else { return nil }
            let sign = zone.first == UInt8(ascii: "-") ? -1 : 1
            offset = sign * (zh * 3600 + (number(zone, 4, 6) ?? 0) * 60)
        }
        return Double(daysFromCivil(y, mo, d) * 86_400 + hh * 3600 + mm * 60 + ss - offset)
    }

    /// Days since 1970-01-01 of a calendar date (Howard Hinnant's `days_from_civil`, as the Mac app's `when.rs`).
    static func daysFromCivil(_ year: Int, _ m: Int, _ d: Int) -> Int {
        let y = m <= 2 ? year - 1 : year
        let era = (y >= 0 ? y : y - 399) / 400
        let yoe = y - era * 400
        let doy = (153 * (m > 2 ? m - 3 : m + 9) + 2) / 5 + d - 1
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        return era * 146_097 + doe - 719_468
    }

    /// Local date and time "2026-11-30 21:10" of unix time `ts`.
    public static func dateTime(_ ts: Double, zone: TimeZone = .current) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = Calendar(identifier: .gregorian)
        f.timeZone = zone
        f.dateFormat = "yyyy-MM-dd HH:mm"
        return f.string(from: Date(timeIntervalSince1970: ts))
    }

    /// The toast after an undo: "Removed 2 files".
    public static func removed(_ files: Int) -> String { "Removed \(files) file\(files == 1 ? "" : "s")" }
}
