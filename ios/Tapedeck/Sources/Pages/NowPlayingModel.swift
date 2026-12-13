import Observation
import SwiftUI
import TapeDeckKit
import UIKit

/// What the Now Playing page keeps while it is closed, as the Mac app keeps it in `App` (`player/ui/src/app.rs`):
/// the chosen panel, the playing song's lyrics, the window tint from its cover, hearts tapped here, and the sleep timer.
@MainActor @Observable
final class NowPlayingModel {
    static let shared = NowPlayingModel()

    /// What fills the middle of the page: the big cover, or the lyrics or the queue under a small cover.
    enum Tab { case cover, lyrics, upNext }

    /// What the page draws.
    struct Now {
        var track: Track?
        var time = 0.0
        var duration = 0.0
        var isPlaying = false
        /// The songs after `track`, in play order.
        var upcoming: [Track] = []
    }

    var tab = Tab.cover
    /// The song the lyrics belong to, and what is known about them.
    private(set) var lyrics: (id: String, load: LyricsLoad)?
    /// The two colours of the window gradient (`Th.window`).
    private(set) var tint = (a: Th.fallbackA, b: Th.fallbackB)
    private(set) var sleep: SleepTimer?
    /// Hearts changed here, by video id; they win over the song's own `liked` (the Mac app's `liked` map).
    private var likes: [String: Bool] = [:]

    /// The cover the tint belongs to, so a late answer for an old song is dropped.
    @ObservationIgnored private var tintCover: String?
    /// The song the page shows.
    @ObservationIgnored private var songID: String?
    /// Songs whose lyrics were asked for a second time (at most once per song).
    @ObservationIgnored private var retried: Set<String> = []
    @ObservationIgnored private var retryWait: Task<Void, Never>?
    @ObservationIgnored private var sleepTask: Task<Void, Never>?
    /// The song the sleep timer last saw, and where it was.
    @ObservationIgnored private var sleepSong: (id: String, time: Double, duration: Double)?
    /// The timer is waiting to hear that the player's song changed.
    @ObservationIgnored private var watchingSong = false
    @ObservationIgnored private weak var session: Session?
    @ObservationIgnored private weak var player: Player?
    @ObservationIgnored private var token: String?

    /// Untimed or missing lyrics are asked for once more after this wait (or when the page opens again, if sooner).
    private static let lyricsRetryAfter = Duration.seconds(25)
    /// A song that changes this close to its end ran out by itself; the longest crossfade starts 12 s before the end.
    private static let endWindow = Double(CrossfadeRules.range.upperBound) + 1

    init() {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-TapedeckUpNext") { tab = .upNext }
        #endif
    }

    /// The player's song. Demo mode with nothing playing shows the first demo song two seconds in, with the songs
    /// after it queued, so the page can be designed and photographed without a server.
    func now(session: Session, player: Player) -> Now {
        #if DEBUG
        if player.current == nil, let songs = session.demoFeed?.shelves.first?.items.filter({ ShelfQueue.playable($0) }),
           let first = songs.first {
            return Now(track: first, time: 2, duration: Double(first.duration ?? 0), isPlaying: true,
                       upcoming: Array(songs.dropFirst()))
        }
        #endif
        return Now(track: player.current, time: player.time, duration: player.duration, isPlaying: player.isPlaying,
                   upcoming: player.upcoming)
    }

    /// The page appeared, or its song changed: tint the window from the cover and ask for the lyrics.
    func show(_ track: Track?, session: Session, player: Player) {
        self.session = session
        self.player = player
        if session.client?.token != token {
            // Another sign-in: nothing kept here belongs to it.
            token = session.client?.token
            retryWait?.cancel()
            likes = [:]
            lyrics = nil
            retried = []
        }
        songID = track?.videoId
        retint(track?.cover)
        loadLyrics()
    }

    // MARK: Tint

    /// Fetches the 64 px cover and works out its tint off the main thread (the Mac app's `retint`). The old tint
    /// stays until the new one is known.
    private func retint(_ cover: String?) {
        guard cover != tintCover else { return }
        tintCover = cover
        guard let cover, let url = coverURL(cover, px: 64) else { setTint(nil); return }
        Task {
            let found = await Self.tint(of: url)
            guard tintCover == cover else { return }
            setTint(found)
        }
    }

    /// nil: the fallback tint (no cover, a greyscale one, or one that would not load).
    private func setTint(_ found: (a: Tint.RGB, b: Tint.RGB)?) {
        let to = found.map { (a: Self.color($0.a), b: Self.color($0.b)) } ?? (a: Th.fallbackA, b: Th.fallbackB)
        withAnimation(.easeOut(duration: Th.motionTint)) { tint = to }
    }

    private static func color(_ c: Tint.RGB) -> Color {
        Color(.sRGB, red: Double(c.r), green: Double(c.g), blue: Double(c.b))
    }

    /// Covers come through the server; demo mode has none and loads them from their source.
    private func coverURL(_ cover: String, px: Int) -> URL? {
        guard let session else { return nil }
        return session.demoFeed != nil ? URL(string: cover) : session.client?.coverURL(cover, px: px)
    }

    /// Downloads a cover, scales it to 16 x 16 and extracts its tint (`tint.rs` `from_rgba`).
    nonisolated private static func tint(of url: URL) async -> (a: Tint.RGB, b: Tint.RGB)? {
        guard let (data, response) = try? await URLSession.shared.data(from: url),
              ((response as? HTTPURLResponse)?.statusCode ?? 200) < 400,
              let image = UIImage(data: data)?.cgImage else { return nil }
        let side = 16
        var bytes = [UInt8](repeating: 0, count: side * side * 4)
        let drawn = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(data: buffer.baseAddress, width: side, height: side, bitsPerComponent: 8,
                                          bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
                                          bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return false }
            context.interpolationQuality = .medium
            context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        guard drawn else { return nil }
        let pixels = stride(from: 0, to: bytes.count, by: 4).map { Tint.Pixel(bytes[$0], bytes[$0 + 1], bytes[$0 + 2]) }
        return Tint.extract(pixels)
    }

    // MARK: Lyrics

    /// Asks for the shown song's lyrics (the Mac app's `load_lyrics`). Opening the page again on the same song asks
    /// once more for untimed or missing lyrics.
    private func loadLyrics() {
        guard let id = songID else { return }
        if lyrics?.id == id { retryLyrics(); return }
        retryWait?.cancel()
        lyrics = (id, .loading)
        askLyrics(id)
    }

    private func askLyrics(_ id: String) {
        Task {
            let answer: LyricsLoad
            do {
                answer = .ready(try await fetchLyrics(id))
            } catch ClientError.unauthorized {
                session?.signedOut()
                return
            } catch {
                answer = .failed((error as? ClientError)?.errorDescription ?? error.localizedDescription)
            }
            lyricsArrived(id, answer)
        }
    }

    private func fetchLyrics(_ id: String) async throws -> Lyrics? {
        #if DEBUG
        if session?.demoFeed != nil { return try Self.demoLyrics() }
        #endif
        guard let client = session?.client else { return nil }
        return try await client.lyrics(id)
    }

    #if DEBUG
    /// Demo mode has no server: the Mac app's recorded lyrics, read in place like `Session.demoFeed`.
    private static func demoLyrics() throws -> Lyrics {
        var repo = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { repo.deleteLastPathComponent() }
        let data = try Data(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/lyrics_public.json"))
        return try Client.decoder.decode(Lyrics.self, from: data)
    }
    #endif

    /// An answer for a song whose lyrics are no longer shown is dropped; one that found less than what is shown
    /// changes nothing. A weak answer is asked for once more after a wait.
    private func lyricsArrived(_ id: String, _ answer: LyricsLoad) {
        guard let shown = lyrics, shown.id == id else { return }
        if !shown.load.outranks(answer) { lyrics = (id, answer) }
        guard lyricsWorthRetry == id else { return }
        retryWait?.cancel()
        retryWait = Task {
            try? await Task.sleep(for: Self.lyricsRetryAfter)
            guard !Task.isCancelled, lyrics?.id == id else { return }
            retryLyrics()
        }
    }

    /// The shown song's lyrics came back untimed, empty or not at all, and were not asked for twice yet.
    private var lyricsWorthRetry: String? {
        guard let shown = lyrics, shown.load.isWeak, shown.id == songID, !retried.contains(shown.id) else { return nil }
        return shown.id
    }

    /// Asks once more; what is shown stays until the answer comes.
    private func retryLyrics() {
        guard let id = lyricsWorthRetry else { return }
        retried.insert(id)
        askLyrics(id)
    }

    // MARK: Likes

    func isLiked(_ track: Track) -> Bool {
        track.videoId.flatMap { likes[$0] } ?? track.liked
    }

    /// Flips the heart at once and tells the server (`POST api/events`, "like" or "unlike"), as the Mac app does.
    func toggleLike(_ track: Track) {
        let was = isLiked(track)
        if let id = track.videoId { likes[id] = !was }
        guard let session, session.demoFeed == nil, let client = session.client else { return }
        Task { try? await client.event(track, was ? .unlike : .like) }
    }

    // MARK: Sleep timer

    /// Starts a sleep timer, or turns it off (nil). It needs a playing song: the timer watches the player.
    func setSleep(_ choice: Sleep?) {
        endSleep()
        guard let choice, let player, let id = player.current?.videoId else { return }
        sleep = SleepTimer.start(choice, now: Date())
        sleepSong = (id, player.time, player.duration)
        sleepTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                if Task.isCancelled { return }
                sleepTick()
            }
        }
        watchSong()
    }

    /// "The end of this song" hears of a new song the moment the player has it, not a quarter second later, so
    /// the next song is paused before it is heard.
    private func watchSong() {
        guard sleep == .endOfSong, !watchingSong, let player else { return }
        watchingSong = true
        withObservationTracking {
            _ = player.current
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.watchingSong = false
                self?.sleepTick()
                self?.watchSong()
            }
        }
    }

    private func endSleep() {
        sleepTask?.cancel()
        sleepTask = nil
        sleepSong = nil
        sleep = nil
    }

    /// One look at the running timer, four times a second (the Mac app does this on its playback tick).
    private func sleepTick() {
        guard let timer = sleep, let player, let seen = sleepSong, let current = player.current?.videoId else {
            endSleep()   // nothing is queued any more
            return
        }
        switch timer {
        case .at:
            // The Mac app also fades the last `SleepTimer.fade` seconds. That needs a volume setter on `Player`;
            // until it has one the song stops without the fade.
            if timer.step(now: Date()) == .stop {
                player.pause()
                endSleep()
                return
            }
        case .endOfSong:
            // A song whose length isn't known yet has not really started: leaving it is a skip, not its end.
            let nearEnd = seen.duration > 0 && seen.time >= seen.duration - Self.endWindow
            if current != seen.id, nearEnd {
                // The song ran out and the next one started by itself: hold it, paused, until Play.
                player.pause()
                endSleep()
                return
            }
            if current == seen.id, nearEnd, seen.time > 1, !player.isPlaying, player.time < 1 {
                // The last song of the queue ended; the player stopped by itself.
                endSleep()
                return
            }
            // A song changed earlier than that was skipped by the listener: "this song" is now the new one.
        }
        sleepSong = (current, player.time, player.duration)
    }
}
