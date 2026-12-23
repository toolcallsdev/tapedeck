import Observation
import SwiftUI
import TapeDeckKit
import UIKit

/// What the Now Playing page keeps while it is closed, as the Mac app keeps it in `App` (`player/ui/src/app.rs`):
/// the chosen panel, the playing song's lyrics, the background colours from its cover, hearts tapped here, and the sleep
/// timer.
@MainActor @Observable
final class NowPlayingModel {
    static let shared = NowPlayingModel()

    /// What fills the middle of the page: the big cover, or the lyrics or the queue under a small cover.
    enum Tab { case cover, lyrics, upNext }

    /// What the page draws. The position is left out on purpose: it moves twice a second, so only the small views that
    /// show it (the scrubber, the times, the lyrics) read it, through `clock`, and the page itself never redraws for it.
    struct Now {
        var track: Track?
        var duration = 0.0
        var isPlaying = false
        /// The songs after `track`, in play order.
        var upcoming: [Track] = []
    }

    var tab = Tab.cover
    /// The song the lyrics belong to, and what is known about them.
    private(set) var lyrics: (id: String, load: LyricsLoad)?
    /// The background mesh: 3 x 3 colours sampled from the cover where they sit on it, darkened and desaturated.
    private(set) var palette = NowPlayingModel.fallbackPalette
    private(set) var sleep: SleepTimer?
    /// Hearts changed here, by video id; they win over the song's own `liked` (the Mac app's `liked` map).
    private var likes: [String: Bool] = [:]

    /// The cover the palette belongs to, so a late answer for an old song is dropped.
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
        if ProcessInfo.processInfo.arguments.contains("-TapedeckLyrics") { tab = .lyrics }
        #endif
    }

    /// The player's song. Demo mode with nothing playing shows the first demo song two seconds in, with the songs
    /// after it queued, so the page can be designed and photographed without a server.
    func now(session: Session, player: Player) -> Now {
        #if DEBUG
        if player.current == nil, let songs = session.demoFeed?.shelves.first?.items.filter({ ShelfQueue.playable($0) }),
           let first = songs.first {
            return Now(track: first, duration: Double(first.duration ?? 0), isPlaying: true,
                       upcoming: Array(songs.dropFirst()))
        }
        #endif
        return Now(track: player.current, duration: player.duration, isPlaying: player.isPlaying,
                   upcoming: player.upcoming)
    }

    /// The song, its length and whether it plays, without the queue: what the transport and the cover read.
    func song(session: Session, player: Player) -> (track: Track?, duration: Double, isPlaying: Bool) {
        #if DEBUG
        if player.current == nil, session.demoFeed != nil {
            let now = now(session: session, player: player)
            return (now.track, now.duration, now.isPlaying)
        }
        #endif
        return (player.current, player.duration, player.isPlaying)
    }

    /// Seconds into the song. Only leaf views call this (the scrubber, the times, the lyrics): it moves twice a second.
    func clock(session: Session, player: Player) -> Double {
        #if DEBUG
        if player.current == nil, session.demoFeed != nil { return 2 }
        #endif
        return player.time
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
        prefetchNext(player)
    }

    /// The next song's cover, at the size the mini player and the big cover share, so a skip shows it at once.
    private func prefetchNext(_ player: Player) {
        guard let cover = player.upcoming.first?.cover, let url = coverURL(cover) else { return }
        CoverLoader.shared.prefetch([url])
    }

    // MARK: Background colours

    /// The size every view of the current song asks for (mini player, big cover, header, lock screen, these colours),
    /// so the cover is fetched once and is already in memory when the page opens.
    static let coverPx = 600

    /// A dark, cool grey mesh for a song without a cover.
    static let fallbackPalette: [Color] = [0.20, 0.17, 0.15, 0.17, 0.14, 0.12, 0.12, 0.10, 0.09].map {
        Color(.sRGB, red: $0, green: $0 * 1.04, blue: $0 * 1.08)
    }

    /// Loads the cover through `CoverLoader` (usually already in memory) and works out the mesh colours off the main
    /// thread. The old colours stay until the new ones are known.
    private func retint(_ cover: String?) {
        guard cover != tintCover else { return }
        tintCover = cover
        guard let cover, let url = coverURL(cover) else { setPalette(nil); return }
        Task {
            let image = await CoverLoader.shared.load(url)
            guard tintCover == cover else { return }
            guard let cg = image?.cgImage else { setPalette(nil); return }
            let found = await Task.detached(priority: .userInitiated) { Self.palette(of: cg) }.value
            guard tintCover == cover else { return }
            setPalette(found)
        }
    }

    private func setPalette(_ found: [Color]?) {
        withAnimation(.easeInOut(duration: 0.8)) { palette = found ?? Self.fallbackPalette }
    }

    /// Covers come through the server; demo mode has none and loads them from their source.
    func coverURL(_ cover: String) -> URL? {
        guard let session else { return nil }
        return session.demoFeed != nil ? URL(string: cover) : session.client?.coverURL(cover, px: Self.coverPx)
    }

    /// The cover scaled to 12 x 12, averaged in 4 x 4 blocks into a 3 x 3 grid that keeps each colour where it sits
    /// on the cover, then desaturated by a fifth and darkened to Apple Music's 20-45 % brightness, the bottom row
    /// darker still so the controls read.
    nonisolated private static func palette(of image: CGImage) -> [Color]? {
        let side = 12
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
        var colors: [Color] = []
        for gy in 0..<3 {
            for gx in 0..<3 {
                var r = 0.0, g = 0.0, b = 0.0
                for y in gy * 4..<gy * 4 + 4 {
                    for x in gx * 4..<gx * 4 + 4 {
                        let i = (y * side + x) * 4
                        r += Double(bytes[i]); g += Double(bytes[i + 1]); b += Double(bytes[i + 2])
                    }
                }
                let ui = UIColor(red: r / 4080, green: g / 4080, blue: b / 4080, alpha: 1)
                var h: CGFloat = 0, s: CGFloat = 0, v: CGFloat = 0, a: CGFloat = 0
                ui.getHue(&h, saturation: &s, brightness: &v, alpha: &a)
                let floor = gy == 2 ? 0.14 : 0.2
                let span = gy == 2 ? 0.2 : 0.26
                colors.append(Color(hue: h, saturation: s * 0.8, brightness: floor + span * v))
            }
        }
        return colors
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
        if session?.demoFeed != nil { return Lyrics.demo }
        #endif
        guard let client = session?.client else { return nil }
        return try await client.lyrics(id)
    }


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

    /// Flips the heart at once and tells the server (`POST api/events`, "like" or "unlike") through the outbox, which keeps
    /// it while there is no connection, as it keeps the plays.
    func toggleLike(_ track: Track) {
        let was = isLiked(track)
        if let id = track.videoId { likes[id] = !was }
        guard let session, session.demoFeed == nil else { return }
        Outbox.app.append(track, was ? .unlike : .like)
        Task { await Outbox.app.flush() }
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
