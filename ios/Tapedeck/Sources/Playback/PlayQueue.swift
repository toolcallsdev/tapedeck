import TapeDeckKit

/// What the player asks of a queue. The player plays `current`, preloads `next` for a gapless hand-over, and calls one of the
/// moves below when the listener or the song itself moves on; after every move it reads `current` and `next` again.
///
/// `QueueController` is the app's queue: TapeDeckKit's `Queue` state machine (Next up, Autoplay, play reports) with its
/// effects run.
@MainActor
protocol PlayQueue: AnyObject {
    /// The song playing now; nil when the queue is empty.
    var current: Track? { get }
    /// The song that follows when `current` ends by itself (it is preloaded), and the one Next moves to. nil: the queue ends here.
    var next: Track? { get }
    /// Previous can move back to an earlier song.
    var hasPrevious: Bool { get }
    /// Next can move to another song (the lock screen's Next, and skipping a song that won't play). Under Repeat One
    /// and in Listen Along `next` is nil while this stays true.
    var canSkipForward: Bool { get }
    /// Listen Along: the friend's next song follows `current`, so its end moves on to nothing in this queue.
    var holdsAtEnd: Bool { get set }

    /// The player this queue drives: its position decides skips, and the queue can pause, stop or show a notice on it.
    /// Held weakly.
    var player: Player? { get set }
    /// The queue changed `current` by itself (an Autoplay answer, a removed song): the player loads it, playing when `play`.
    var onMoved: ((_ play: Bool) -> Void)? { get set }
    /// Songs after `current` changed by themselves (Autoplay added some): the player prepares the new `next`.
    var onUpcoming: (() -> Void)? { get set }

    /// The listener chose something the server has to be asked for first (a radio). It may play only while `choice` is still the
    /// number returned here: everything chosen later moves it on, and so does every pause.
    func newChoice() -> Int
    var choice: Int { get }
    /// A new queue from `client`'s server: these songs, playing the one at `index`.
    func replace(with tracks: [Track], startAt index: Int, client: Client)
    /// A book in place of the queue. What is queued from here on plays after it.
    func play(_ book: Book, client: Client)
    /// The book ended, in place of `finished`. False when nothing was queued after it: it waits at its start.
    func bookOver() -> Bool
    /// Where the listener is in a queued book, for when it is opened again.
    func keepPlace(_ id: String, _ place: BookPlace)
    /// Takes the book out of the queue: it was another Audiobookshelf name's.
    func removeBook()
    /// The listener pressed Next. False when nothing new is current yet (the queue ended, or Autoplay is still fetching).
    @discardableResult func skipForward() -> Bool
    /// The listener pressed Previous early in a song. False when nothing new is current.
    @discardableResult func skipBack() -> Bool
    /// `current` played to its end; the queue moves to the song that was `next`. False when nothing new is current yet.
    @discardableResult func finished() -> Bool
    /// Someone paused: nothing starts by itself until Play.
    func paused()
    /// The server's length for a song that was queued without one.
    func setLength(_ seconds: Int, of id: String)
    /// Empties the queue.
    func clear()

    /// The current song is producing audio (called on every tick past 0; the queue reports the play once).
    func playing()
    /// Where the current song is (called on every tick; the queue reports a finish once).
    func progress(position: Double, duration: Double)
}

/// Discover still names the queue by its old name when it checks which tiles can play.
typealias ShelfQueue = QueueController
