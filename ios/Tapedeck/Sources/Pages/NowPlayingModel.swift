import Observation
import SwiftUI
import TapeDeckKit
import UIKit

/// What the Now Playing page keeps while it is closed, as the Mac app keeps it in `App` (`player/ui/src/app.rs`):
/// the chosen panel, the playing song's lyrics, the background colours from its cover, and the sleep timer.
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

    /// The cover the palette belongs to, so a late answer for an old song is dropped.
    @ObservationIgnored private var tintCover: String?
    /// The song the page shows.
    @ObservationIgnored private var songID: String?
    /// Songs whose lyrics were asked for a second time (at most once per song).
    @ObservationIgnored private var retried: Set<String> = []
    @ObservationIgnored private var retryWait: Task<Void, Never>?
    @ObservationIgnored private var sleepTask: Task<Void, Never>?
    /// The player's `songsEnded` when the sleep timer started.
    @ObservationIgnored private var endsBefore = 0
    /// The timer is waiting to hear that the player's song ended.
    @ObservationIgnored private var watchingSong = false
    @ObservationIgnored private weak var session: Session?
    @ObservationIgnored private weak var player: Player?
    @ObservationIgnored private var token: String?

    /// Untimed or missing lyrics are asked for once more after this wait (or when the page opens again, if sooner).
    private static let lyricsRetryAfter = Duration.seconds(25)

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

    /// The sound's codec and bitrate, once the player knows them. Demo mode streams nothing, so it gets a typical one.
    func format(session: Session, player: Player) -> StreamFormatInfo? {
        #if DEBUG
        if player.streamFormat == nil, session.demoFeed != nil { return StreamFormatInfo(codec: "aac", bitrateKbps: 128) }
        #endif
        return player.streamFormat
    }

    /// Where the playing song came from: an album, a playlist, a shelf. A song Autoplay added came from none of them.
    func source(session: Session, player: Player) -> String? {
        #if DEBUG
        if player.current == nil, let shelf = session.demoFeed?.shelves.first { return shelf.title }
        #endif
        if let id = player.current?.videoId, player.editableQueue?.state.isAuto(id) == true { return nil }
        return player.queueContextTitle
    }

    /// The page appeared, or its song changed: tint the window from the cover and ask for the lyrics.
    func show(_ track: Track?, session: Session, player: Player) {
        self.session = session
        self.player = player
        if session.client?.token != token {
            // Another sign-in: nothing kept here belongs to it.
            token = session.client?.token
            retryWait?.cancel()
            lyrics = nil
            retried = []
        }
        songID = track?.videoId
        if track?.book != nil, tab == .lyrics { tab = .upNext }   // a book has chapters and no lyrics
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

    // MARK: Sleep timer

    /// Starts a sleep timer, or turns it off (nil). It needs a playing song: the timer watches the player.
    func setSleep(_ choice: Sleep?) {
        endSleep()
        guard let choice, let player, player.current != nil else { return }
        sleep = SleepTimer.start(choice, now: Date())
        endsBefore = player.songsEnded
        sleepTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                if Task.isCancelled { return }
                sleepTick()
            }
        }
        watchSong()
    }

    /// The end of "this song" is noticed at once, not a quarter second later, so the next song is paused before it is
    /// heard.
    private func watchSong() {
        guard sleep == .endOfSong, !watchingSong, let player else { return }
        watchingSong = true
        withObservationTracking {
            _ = player.songsEnded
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
        sleep = nil
    }

    /// One look at the running timer, four times a second (the Mac app does this on its playback tick).
    private func sleepTick() {
        guard let timer = sleep, let player, player.current != nil else {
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
            }
        case .endOfSong:
            // The song ran out: what started after it, or itself on repeat, waits, paused, until Play. A song the listener
            // skipped did not: "this song" is now the new one.
            if player.songsEnded != endsBefore {
                player.pause()
                endSleep()
            }
        }
    }
}
