import Foundation
import TapeDeckKit

/// The app's play queue: TapeDeckKit's `Queue` state machine, with its effects run the way the Mac app runs them
/// (player/ui/src/app.rs `run`). Play reports go to the `Outbox`; Autoplay and prefetch go to the server.
@MainActor
final class QueueController: PlayQueue {
    private(set) var state = Queue()
    private let outbox: Outbox
    /// The server the songs came from; set by `replace`.
    private(set) var client: Client?

    weak var player: Player?
    var onMoved: ((_ play: Bool) -> Void)?
    var onUpcoming: (() -> Void)?

    /// Where the Repeat mode is kept between launches, as the Mac keeps it in its settings file.
    static let repeatKey = "tapedeck.repeat"
    /// The Autoplay switch, kept the same way. Nothing stored means on.
    static let autoplayKey = "tapedeck.autoplay"

    init(outbox: Outbox = .app, defaults: UserDefaults = .standard) {
        self.outbox = outbox
        self.defaults = defaults
        state.setRepeat(RepeatMode(rawValue: defaults.string(forKey: Self.repeatKey) ?? "") ?? .off)
        _ = state.setAutoplay(defaults.object(forKey: Self.autoplayKey) as? Bool ?? true)
    }

    private let defaults: UserDefaults

    /// Only songs with a video id can stream.
    static func playable(_ t: Track) -> Bool { t.kind == .song && !(t.videoId ?? "").isEmpty }

    var current: Track? { state.current }
    /// The whole queue and the playing song's place in it (the car screen's Queue tab lists them).
    var tracks: [Track] { state.tracks }
    var index: Int { state.currentIndex ?? 0 }
    /// The song the engine preloads for a natural end. Repeat One preloads nothing: the song ends and `finished`
    /// loads it again. Repeat All preloads the first song after the last, so the loop is gapless.
    var next: Track? {
        guard let i = state.currentIndex else { return nil }
        if state.repeatMode == .one || state.holdsAtEnd { return nil }
        if state.tracks.indices.contains(i + 1) { return state.tracks[i + 1] }
        return state.repeatMode == .all && state.tracks.count > 1 ? state.tracks.first : nil
    }
    var canSkipForward: Bool { state.canSkipForward }
    var holdsAtEnd: Bool {
        get { state.holdsAtEnd }
        set { state.holdsAtEnd = newValue; onUpcoming?() }
    }
    /// Under Repeat All the first song's Previous goes to the last song.
    var hasPrevious: Bool { (state.currentIndex ?? 0) > 0 || (state.repeatMode == .all && state.tracks.count > 1) }

    /// The playing song's position, which decides whether leaving it is a skip.
    private var position: Double { player?.time ?? 0 }

    func newChoice() -> Int { state.newChoice() }
    var choice: Int { state.choice }

    func replace(with tracks: [Track], startAt index: Int, client: Client) {
        self.client = client
        run(state.playList(tracks, start: index, position: position))
    }

    func play(_ book: Book, client: Client) {
        self.client = client
        run(state.playBook(book, position: position))
    }

    func bookOver() -> Bool { run(state.bookOver()) != nil }

    func keepPlace(_ id: String, _ place: BookPlace) { state.keepPlace(id, place) }

    func removeBook() {
        guard let i = state.tracks.firstIndex(where: { $0.book != nil }) else { return }
        if let play = run(state.remove(at: i, playing: false, position: position)) { onMoved?(play) } else { onUpcoming?() }
    }

    func skipForward() -> Bool { run(state.next(position: position)) != nil }

    func skipBack() -> Bool {
        guard let effects = state.prev(position: position) else { return false }
        return run(effects) != nil
    }

    func finished() -> Bool { run(state.onEnded()) != nil }

    func paused() { state.onPause() }

    func setLength(_ seconds: Int, of id: String) { state.setLength(seconds, of: id) }

    func clear() { state.clear() }

    // The Now Playing queue. `k` counts the songs after the playing one, as the page lists them.

    var autoplay: Bool { state.autoplay }

    var repeatMode: RepeatMode { state.repeatMode }

    /// The Repeat button: Off, All, One. Kept for the next launch; the engine's preloaded song follows the mode.
    func cycleRepeat() {
        let mode = state.repeatMode.cycled
        state.setRepeat(mode)
        defaults.set(mode.rawValue, forKey: Self.repeatKey)
        onUpcoming?()
    }

    func setAutoplay(_ on: Bool) {
        run(state.setAutoplay(on))
        defaults.set(on, forKey: Self.autoplayKey)
        onUpcoming?()
    }

    func jumpUpcoming(_ k: Int) {
        guard let i = state.currentIndex else { return }
        if let play = run(state.jump(to: i + 1 + k, position: position)) { onMoved?(play) }
    }

    func removeUpcoming(_ k: Int) {
        guard let i = state.currentIndex else { return }
        run(state.remove(at: i + 1 + k, playing: player?.isPlaying ?? false, position: position))
        onUpcoming?()
    }

    func moveUpcoming(from: Int, to: Int) {
        guard let i = state.currentIndex else { return }
        state.move(from: i + 1 + from, to: i + 1 + to)
        onUpcoming?()
    }

    /// "Play next" (`next`) or "Add to queue": the song goes right after the playing one, or before Autoplay's picks. A song already
    /// queued moves (Play next) or stays where it is; the toast says which. Never a second copy (the Mac's `Enqueue`).
    func enqueue(_ track: Track, next: Bool) {
        if let play = run(state.enqueue(track, next: next, position: position)) { onMoved?(play) } else { onUpcoming?() }
    }

    /// A song's radio, queued behind it in one go (`Queue.follow`).
    func follow(with tracks: [Track]) {
        state.follow(with: tracks)
        onUpcoming?()
    }

    func shuffleUpcoming() {
        state.shuffleUpcoming()
        onUpcoming?()
    }

    func playing() { run(state.onPlaying()) }

    func progress(position: Double, duration: Double) { run(state.onProgress(position: position, duration: duration)) }

    /// Runs every effect but `.load`, which the caller acts on. Returns the `play` flag of the load, nil when nothing loaded.
    @discardableResult
    private func run(_ effects: [QueueEffect]) -> Bool? {
        var loaded: Bool?
        var reported = false
        for effect in effects {
            switch effect {
            case .load(_, _, let play), .loadBook(_, let play):
                loaded = play
            case .report(let track, let event):
                outbox.append(track, event)
                reported = true
            case .prefetch(let ids):
                if let client { Task { await client.prefetch(ids) } }
            case .fetchAutoplay(let after, let exclude, let generation):
                fetchAutoplay(after: after, exclude: exclude, generation: generation)
            case .pause:
                player?.halt()
            case .stop:
                player?.stop()
            case .toast(let text):
                player?.showNotice(text)
            }
        }
        if reported { Task { [outbox] in await outbox.flush() } }
        return loaded
    }

    private func fetchAutoplay(after: String, exclude: [String], generation: UInt64) {
        let client = client
        Task { [weak self] in
            var tracks: [Track]?
            if let client { tracks = try? await client.autoplay(after: after, exclude: exclude) }
            guard let self else { return }
            let effects = if let tracks { self.state.autoplayArrived(generation: generation, tracks: tracks) }
                          else { self.state.autoplayFailed(generation: generation) }
            if let play = self.run(effects) { self.onMoved?(play) } else { self.onUpcoming?() }
        }
    }
}

extension Outbox {
    /// The app's one outbox, in Application Support so events made offline survive the app being closed. `Session` sets
    /// its account at sign-in.
    static let app = Outbox(store: FileOutboxStore(url: URL.applicationSupportDirectory.appending(path: "outbox/events.json")))
}
