#if DEBUG
import Foundation
import TapeDeckKit

/// Debug launch arguments of the form `-Name value`.
enum DebugLaunch {
    static func value(_ name: String) -> String? {
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: name), i + 1 < args.count else { return nil }
        return args[i + 1]
    }

    static func has(_ name: String) -> Bool {
        ProcessInfo.processInfo.arguments.contains(name)
    }
}

/// Demo mode (`-TapedeckDemo`) for the System page and the onboarding: the Mac app's recorded server answers, read
/// in place from `player/core/tests/fixtures`. No server is asked and nothing is saved.
enum SystemDemo {
    /// The Mac app's example address.
    static let address = "http://192.168.1.20:4540"

    private static func fixture<T: Decodable>(_ name: String, as: T.Type = T.self) -> T? {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        guard let data = try? Data(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/\(name)")) else { return nil }
        return try? Client.decoder.decode(T.self, from: data)
    }

    /// The owner's recorded status. Its stream check is moved to four minutes ago, so the line reads as it would
    /// on a running server.
    static func status() -> Status? {
        var s = fixture("status_public.json", as: Status.self)
        s?.youtube?.at = Date().timeIntervalSince1970 - 240
        return s
    }

    /// The recorded `whoami` is an agent token's; the demo is signed in as a person.
    static func who() -> WhoAmI? {
        try? Client.decoder.decode(WhoAmI.self, from: Data(#"{"scope":"owner","account":"owner","username":"demo"}"#.utf8))
    }

    /// The recorded Activity list: one job running, one queued.
    static func counts() -> QueueCounts? {
        struct Job: Decodable { var status: String }
        guard let jobs = fixture("jobs_public.json", as: [Job].self) else { return nil }
        return QueueCounts(running: jobs.filter { $0.status == "running" }.count, queued: jobs.filter { $0.status == "queued" }.count)
    }

    /// Artists to pick from: the recorded artist page's own artist and the artists related to it, two of them
    /// picked already.
    static func taste() -> TasteSuggest {
        struct ArtistPage: Decodable {
            var artistId: String
            var name: String
            var cover: String?
            var related: [Track]
        }
        guard let page = fixture("artist.json", as: ArtistPage.self) else { return TasteSuggest() }
        let lead = Track(title: page.name, artistId: page.artistId, kind: .artist, cover: page.cover)
        let artists = [lead] + page.related
        let picked = [0, 3].filter { artists.indices.contains($0) }.map { artists[$0] }
            .compactMap { a in a.artistId.map { Pick(artistId: $0, name: a.title, cover: a.cover) } }
        return TasteSuggest(artists: artists, picked: picked)
    }
}
#endif
