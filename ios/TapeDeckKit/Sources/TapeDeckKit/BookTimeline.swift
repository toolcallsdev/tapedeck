// How a book plays, as a pure state machine ported rule for rule from the Mac app's `player/core/src/books.rs` (itself ported from
// `createBooks` in the web player's books.js). A book is one long recording kept in one file or many; everything here counts in
// seconds of the whole book. It does no I/O: every method returns the `BookStep`s to take. The app's player talks to `BookPlaces`,
// which holds one of these and decides what becomes of `.save`.

/// What the player does with the sound.
public enum BookSound: Equatable, Sendable {
    /// Load file `file` of the book and start it (or cue it, when `play` is false) `at` seconds into that file.
    case load(file: Int, at: Double, play: Bool)
    /// Go to this second of the file that is loaded.
    case seek(Double)
    case speed(Double)
    case pause
}

public enum BookStep: Equatable, Sendable {
    case sound(BookSound)
    /// The listener is at this second, after `listened` seconds of listening since the last time.
    case save(at: Double, listened: Double)
}

/// What came of the end of a file.
public enum BookEnd: Equatable, Sendable {
    /// The book goes on with its next file.
    case more
    /// The chapter ended with the file, and that is where to stop.
    case stopped
    /// The book is over, and cued at its start again.
    case over
}

/// The player's side of a book. `stop`, where a method takes it: the listener asked to stop at the end of this chapter.
public struct BookTimeline: Sendable {
    /// Seconds of listening between two reports of the place.
    static let every = 15.0
    /// A sound that is this near to where it was sent has arrived there.
    static let landed = 3.0
    /// A sound that has gone on this long somewhere else will not arrive any more: the place is where it is.
    static let lost = 10.0

    public private(set) var book: Book?
    /// The file of the book that is loaded.
    public private(set) var file = 0
    /// Kept for the next book, also while a song plays.
    public private(set) var rate = 1.0
    /// The index of the chapter that plays; nil before the first one.
    public private(set) var chapterIndex: Int?
    /// How often someone jumped.
    public private(set) var moves = 0
    private var second = 0.0
    /// Where in the file the sound was sent, until it is there.
    private var goTo: Double?
    /// The sound's own position while it is on its way, and how long it went on elsewhere.
    private var adrift = (at: 0.0, for: 0.0)
    /// Listening not reported yet, and the place reported last.
    private var heard = 0.0
    private var kept = 0.0
    private var held = false

    public init() {}

    /// Where the listener is, in seconds of the whole book.
    public var at: Double { min(second, length) }
    public var length: Double { book?.duration ?? 0 }
    public var chapter: BookChapter? {
        guard let book, let i = chapterIndex, book.chapters.indices.contains(i) else { return nil }
        return book.chapters[i]
    }

    public mutating func setSpeed(_ rate: Double) -> [BookStep] {
        self.rate = rate
        return book == nil ? [] : [.sound(.speed(rate))]
    }

    public mutating func open(_ book: Book, at: Double, play: Bool) -> [BookStep] {
        self.book = book
        held = false
        heard = 0
        kept = at
        return [.sound(.speed(rate))] + cue(at, play: play)
    }

    /// The sound broke off: load it again where the listener is.
    public mutating func again(play: Bool) -> [BookStep] { cue(second, play: play) }

    /// While the server is asked for a newer place nothing is told, or the old one could overwrite it.
    public mutating func hold(_ on: Bool) { held = on }

    /// Something else plays now: tell the place, and give a song its own speed.
    public mutating func leave() -> [BookStep] {
        held = false
        return flush() + drop()
    }

    /// Let go of the book and tell nobody.
    public mutating func drop() -> [BookStep] {
        held = false
        goTo = nil
        chapterIndex = nil
        guard book != nil else { return [] }
        book = nil
        return [.sound(.speed(1))]
    }

    private mutating func cue(_ s: Double, play: Bool) -> [BookStep] {
        guard let book else { return [] }
        file = book.files.map(\.start).last(from: s) ?? 0
        let at = max(0, s - start(of: file))
        second = s
        chapterIndex = book.chapterIndex(at: s)
        goTo = at
        adrift = (0, 0)
        return [.sound(.load(file: file, at: at, play: play))]
    }

    private func start(of file: Int) -> Double {
        guard let book, book.files.indices.contains(file) else { return 0 }
        return book.files[file].start
    }

    /// Tell what was not told yet: the place, also one the sound never came to, and the listening since the last time.
    public mutating func flush() -> [BookStep] {
        guard book != nil, !held, abs(second - kept) >= 0.5 || heard >= 1 else { return [] }
        let listened = (heard * 10).rounded() / 10
        kept = second
        heard = 0
        return [.save(at: second, listened: listened)]
    }

    /// The sound was paused.
    public mutating func paused() -> [BookStep] { goTo == nil ? flush() : [] }

    /// A position in this file as one of the whole book. Never past the file's own end: the next file, and a chapter that begins
    /// with it, start when it does (`ended`).
    private func whole(_ position: Double) -> Double {
        let at = start(of: file) + position
        guard let book, book.files.indices.contains(file + 1) else { return at }
        return min(at, book.files[file + 1].start - 0.05)
    }

    /// The sound is at `position` seconds of its file. `stopped`: it was stopped at the end of a chapter.
    public mutating func tick(_ position: Double, stop: Bool) -> (steps: [BookStep], stopped: Bool) {
        guard let book else { return ([], false) }
        var out: [BookStep] = []
        if let to = goTo {
            let arrived = abs(position - to) <= Self.landed
            if !arrived {
                let step = position - adrift.at
                adrift = (position, adrift.for + (step > 0 && step < Self.landed ? step : 0))
                if adrift.for < Self.lost { return ([], false) }
            }
            goTo = nil
            if !arrived {
                second = whole(position)
                chapterIndex = book.chapterIndex(at: second)
            }
            out = flush()
        }
        var at = whole(position)
        // A decoder lands on the nearest packet, a moment before the second asked for: that is no step back.
        if at < second, second - at < 1 { at = second }
        let step = at - second
        let listened = step > 0 && step < 10 * rate   // a jump is not listened to
        if listened { heard += step / rate }
        second = at
        let now = book.chapterIndex(at: at)
        var stopped = false
        if now != chapterIndex {
            let next = now == (chapterIndex ?? -1) + 1 && listened
            chapterIndex = now
            if next && stop {
                stopped = true
                out += [.sound(.pause)] + flush()
            }
        }
        if heard >= Self.every { out += flush() }
        return (out, stopped)
    }

    /// Go to second `s` of the book. `playing`: the sound is on; `broken`: it broke off, so nothing but a new load plays.
    public mutating func seek(_ s: Double, playing: Bool, broken: Bool) -> [BookStep] {
        guard let book else { return [] }
        let to = min(max(0, s), max(0, book.duration - 1))
        moves += 1
        let target = book.files.map(\.start).last(from: to) ?? 0
        if target != file || broken { return cue(to, play: playing) }
        let at = to - start(of: file)
        second = to
        chapterIndex = book.chapterIndex(at: to)
        goTo = at
        adrift = (at, 0)
        return [.sound(.seek(at))]
    }

    /// The file ended.
    public mutating func ended(stop: Bool) -> (steps: [BookStep], end: BookEnd) {
        guard let book else { return ([], .over) }
        if book.files.indices.contains(file + 1) {
            let next = book.files[file + 1].start
            let stops = stop && book.chapterIndex(at: next) != chapterIndex
            let steps = cue(next, play: !stops)
            return stops ? (steps + flush(), .stopped) : (steps, .more)
        }
        second = book.duration
        held = false   // the end is told, or waits: the start it is cued at is no place to tell later
        let steps = flush() + cue(0, play: false)
        kept = 0
        heard = 0
        return (steps, .over)
    }
}
