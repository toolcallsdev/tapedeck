// When the place in a book is told, and when the server is asked first, ported rule for rule from the web player (`catchUp`,
// `keepPlace`, `sendAgain` and `leaveAccount` in src/tapedeck/web/books.js) and the Mac app's `player/ui/src/books.rs`.
// THE RULE: an old place never overwrites a newer one made in another app. So the server is asked before anything is told
// whenever a book is played again, opened from the queue or goes on after an outage; an answer that doesn't come means "not
// known", and it is asked again after 20 seconds; and a place nobody could check is never sent on the way out.
//
// It does no I/O and has no clock: every method takes the time and returns the `BookEffect`s the app must run, in order.
//
//   var places = BookPlaces()
//   Choosing:  let press = places.press()                    before `client.book(id)`; also check `Queue.choice` when it is back
//              places.fetched(book, from:, press:, now:)      true: put it in the queue and open it. from: a second, or nil for
//                                                             where they stopped. A book that is open already: resumed(), then seek()
//   Player:    open(book, play:, now:)                        the queue came to a book (it leaves the one that was open)
//              leave(now:)                                    the queue came to a song, or was emptied
//              resumed(now:)                                  Play, however it came. The app starts the sound itself, unless a
//                                                             `.load(play: true)` came back: that starts it
//              paused(now:)                                   any pause: a button, a call, the sleep timer, unplugged headphones
//              tick(position, stop:, now:)                    the sound is at this second of its file; stop: sleep at the chapter's end
//              ended(stop:, now:)                             the file ended
//              failed(now:)                                   the sound broke off; `resumed` and `seek` load it again
//              seek(to:, now:), jump(by:, now:), setSpeed(rate)
//   Server:    said(report, result, now:)                     what `client.keepPlace(report)` came to
//              answered(ask, result, now:)                    what `client.book(ask.bookID)` came to
//              waited(wait, now:)                             the 20 seconds of a `.wait` are over
//   App:       background(now:)                               going to the background, or about to be suspended or closed
//              signOut(now:)                                  the reports to send before the Tapedeck token is gone
//              leaveAccount()                                 another Audiobookshelf name, or none
import Foundation

/// One report of a place to the server (`Client.keepPlace`).
public struct BookReport: Equatable, Sendable {
    public let bookID: String
    public let at: Double
    /// Seconds of listening since the last report.
    public fileprivate(set) var listened: Double
    /// Counts the reports. One that is sent again keeps its number: it is as old as it was.
    fileprivate let n: Int
    /// Whether another app has gone on was not known: it is only told after asking.
    public fileprivate(set) var unsure = false
    /// When it went out.
    fileprivate var sent = Date.distantPast
}

/// A question to the server: where is the listener in this book (`Client.book`)?
public struct BookAsk: Equatable, Sendable {
    public let bookID: String
    fileprivate let turn: Turn
    fileprivate let at: Date
}

/// Something to come back to after `BookPlaces.retryAfter`.
public struct BookWait: Equatable, Sendable {
    fileprivate let turn: Turn
}

/// What a question or a wait is for, and which one it is: an older one has nothing to say any more.
private enum Turn: Equatable, Sendable {
    case playing(Int), unsent(Int)
}

/// What the app must do.
public enum BookEffect: Equatable, Sendable {
    case sound(BookSound)
    /// Send it, then call `said`.
    case tell(BookReport)
    /// Ask `client.book(ask.bookID)`, then call `answered`.
    case ask(BookAsk)
    /// Call `waited` in `BookPlaces.retryAfter` seconds.
    case wait(BookWait)
    /// The place moved: show it in the lists (`BookShelves.keep`).
    case kept(Book, BookPlace)
    /// Audiobookshelf ended their sign-in: say it (`ClientError.aboutBooks`), and load `client.books()` again.
    case signedOut
}

public struct BookPlaces: Sendable {
    /// Seconds until the server is asked, or told, again.
    public static let retryAfter: TimeInterval = 20
    /// Two places nearer than this are the same one: servers and apps round.
    static let same = 2.0
    /// An answer that took longer is none: iOS had suspended the app, and another one may have gone on since.
    static let tooLate: TimeInterval = 60
    /// The two buttons beside Play jump in a book: back is shorter, to hear a sentence again.
    public static let back = -15.0
    public static let forward = 30.0
    public static let speeds = [0.8, 1, 1.2, 1.5, 1.75, 2]

    /// What is known of the place in a book.
    private struct Known {
        /// The last place the server took from here or gave us: only one that differs from it is another app's.
        var told: Double
        /// The last report it took.
        var taken = 0
        /// Reports since that one which got no answer: the server may have taken them all the same.
        var lost: [BookReport] = []
        /// Where it goes on when it is opened: where it was left here, or what was chosen.
        var here: Double?
        /// When the server gave us the place, for the Play that is about to happen.
        var fetched: Date?
    }

    /// The question whether another app has gone on with the book that is open. Nothing is told until it has an answer.
    private struct Check {
        let bookID: String
        /// How often someone had jumped by then: a jump made since is what they want.
        let moves: Int
        var n = 0
        /// `sends` when the server was asked; nil while it waits for a report under way.
        var asked: Int?
    }

    private var timeline = BookTimeline()
    /// The sound is on, or on its way.
    public private(set) var isPlaying = false
    /// The sound broke off (`failed`), and nothing but a new load plays.
    public private(set) var isBroken = false
    /// The last place the server did not take. It is sent again, also after the book gave way to a song. Only the last one.
    public private(set) var unsent: BookReport?
    /// The question or the wait `unsent` is at.
    private var unsentTurn = 0
    private var check: Check?
    private var known: [String: Known] = [:]
    /// When the book was opened, until it is played or paused.
    private var opened: Date?
    /// The last moment the place here was the newest: while it plays, the last tick. `moves`: the jumps by then.
    private var sure: (at: Date, moves: Int)?
    /// The reports under way.
    private var telling: [BookReport] = []
    private var reports = 0
    /// How many reports went out, with those sent again.
    private var sends = 0
    /// Reports up to this one were another name's: what the server says to them is no news here.
    private var others = 0
    private var turns = 0
    private var presses = 0
    /// The books that had a report under way at the last press or since: the answer to it may be from before that report.
    private var toldSince: Set<String> = []
    /// They were told that Audiobookshelf signed them out.
    private var saidSignedOut = false

    public init() {}

    // MARK: What plays

    public var book: Book? { timeline.book }
    /// Seconds of the whole book, for the seek bar and the lock screen.
    public var at: Double { timeline.at }
    public var length: Double { timeline.length }
    public var rate: Double { timeline.rate }
    /// The file of the book that is loaded (`Client.bookAudioURL`).
    public var file: Int { timeline.file }
    public var chapter: BookChapter? { timeline.chapter }
    public var chapterIndex: Int? { timeline.chapterIndex }
    /// Whether another app has gone on is not known yet, so nothing is told.
    public var isChecking: Bool { check != nil }
    public func plays(_ id: String) -> Bool { book?.id == id }

    /// What stands under the title: the chapter, then who wrote it.
    public var line: String { [chapter?.title, book?.author].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ") }

    /// What "the end of this …" is for the sleep timer.
    public var unit: String {
        guard let book else { return "song" }
        return chapter != nil ? "chapter" : book.show != nil ? "episode" : "book"
    }

    // MARK: Choosing a book

    /// Someone pressed Play on a book, and the server is asked for it. Another press, or another name, makes this one too late.
    public mutating func press() -> Int {
        presses += 1
        toldSince = Set(telling.map(\.bookID))
        return presses
    }

    /// The answer to a press. False: it came too late, or the book has no audio.
    public mutating func fetched(_ book: Book, from: Double?, press: Int, now: Date) -> Bool {
        guard press == presses, !book.files.isEmpty else { return false }
        let there = book.place?.at ?? 0
        var k = known[book.id] ?? Known(told: there)
        if toldSince.contains(book.id) {
            // It goes on from here, and `open` asks once the report is over. A chapter that was pressed plays whatever the answer.
            if let from { (k.here, k.fetched) = (from, now) }
            known[book.id] = k
            return true
        }
        k.here = from ?? book.start
        if let u = unsent, u.bookID == book.id {
            // The last place here never reached the server. Unless another app has gone on since, it is the newest one.
            if !isOurs(book.place ?? BookPlace(at: 0), in: k) { unsent = nil } else if from == nil { k.here = u.at }
        }
        k.told = there
        k.fetched = now
        known[book.id] = k
        return true
    }

    // MARK: The player

    /// The queue came to a book. Unless `fetched` has just asked, another app may have gone on with it since it was here.
    public mutating func open(_ book: Book, play: Bool, now: Date) -> [BookEffect] {
        var out = leave(now: now)
        var k = known[book.id] ?? Known(told: book.place?.at ?? 0)
        let fresh = k.fetched.map { now.timeIntervalSince($0) < Self.retryAfter } ?? false
        k.fetched = nil
        known[book.id] = k
        let at = k.here ?? book.start
        isPlaying = play
        opened = now
        sure = (now, timeline.moves)
        out += run(timeline.open(book, at: at < book.duration - 1 ? at : 0, play: play), of: book, now: now)
        if !fresh { out += catchUp(now: now) }
        return out
    }

    /// Something else plays now: the place is told, and the book lets go of the player.
    public mutating func leave(now: Date) -> [BookEffect] {
        guard let book else { return [] }
        let unsure = isUnsure
        known[book.id]?.here = timeline.at
        rest()
        return run(timeline.leave(), of: book, unsure: unsure, now: now)
    }

    /// Play. Another app may have gone on with the book since it was paused or broke off, so the server is asked, and the book moves
    /// to the newer place. It plays at once all the same.
    public mutating func resumed(now: Date) -> [BookEffect] {
        guard let book else { return [] }
        let justOpened = opened.map { now.timeIntervalSince($0) < Self.retryAfter } ?? false
        opened = nil
        isPlaying = true
        if justOpened && !isBroken { return [] }   // `open` has asked, or `fetched` had
        let out = isBroken ? run(timeline.again(play: true), of: book, now: now) : []
        return out + catchUp(now: now)
    }

    public mutating func paused(now: Date) -> [BookEffect] {
        guard let book else { return [] }
        isPlaying = false
        opened = nil
        sure = nil
        return run(timeline.paused(), of: book, now: now)
    }

    /// The sound broke off. A jump to a part that never came is still where they want to be.
    public mutating func failed(now: Date) -> [BookEffect] {
        guard let book else { return [] }
        isBroken = true
        return run(timeline.flush(), of: book, now: now)
    }

    public mutating func seek(to second: Double, now: Date) -> [BookEffect] {
        guard let book else { return [] }
        return run(timeline.seek(second, playing: isPlaying, broken: isBroken), of: book, now: now)
    }

    /// The buttons beside Play (`back` and `forward`), also on the lock screen.
    public mutating func jump(by seconds: Double, now: Date) -> [BookEffect] { seek(to: at + seconds, now: now) }

    /// Holds for every file loaded from here on, until `.speed(1)` comes for a song.
    public mutating func setSpeed(_ rate: Double) -> [BookEffect] {
        timeline.setSpeed(rate).compactMap { if case .sound(let s) = $0 { .sound(s) } else { nil } }
    }

    /// The sound is at `position` seconds of its file. `stopped`: it was stopped at the end of a chapter, and is paused.
    public mutating func tick(_ position: Double, stop: Bool = false, now: Date) -> (effects: [BookEffect], stopped: Bool) {
        guard let book else { return ([], false) }
        var out: [BookEffect] = []
        if isPlaying {
            // The sound stood still for long (no connection) and goes on by itself: nobody pressed Play, but it is the same thing.
            if check == nil, let sure, now.timeIntervalSince(sure.at) > Self.retryAfter, sure.moves == timeline.moves { out = catchUp(now: now) }
            sure = (now, timeline.moves)
        }
        let (steps, stopped) = timeline.tick(position, stop: stop)
        out += run(steps, of: book, now: now)
        if stopped {
            isPlaying = false
            sure = nil
        }
        return (out, stopped)
    }

    /// The file ended. `.over`: the place is told as the end; what was queued after the book plays now, or nothing does.
    public mutating func ended(stop: Bool = false, now: Date) -> (effects: [BookEffect], end: BookEnd) {
        guard let book else { return ([], .over) }
        let unsure = isUnsure
        let (steps, end) = timeline.ended(stop: stop)
        if end != .more {
            isPlaying = false
            sure = nil
        }
        return (run(steps, of: book, unsure: unsure, now: now), end)
    }

    // MARK: The app

    /// Going to the background, or about to be suspended: what was not told yet is told now, and a place that waits is asked about
    /// at once. Run the effects inside a background task, and `said` and `answered` too: they may lead to one more report.
    public mutating func background(now: Date) -> [BookEffect] {
        let told = book.map { run(timeline.flush(), of: $0, now: now) } ?? []
        return told + (unsent == nil ? [] : sendAgain(now: now))
    }

    /// Signing out of Tapedeck: the last places, to send while the token still works. Nothing is left for the next person.
    public mutating func signOut(now: Date) -> [BookReport] {
        // Not one that nobody could check.
        var last = [unsent].compactMap { $0 }.filter { !$0.unsure && !(isUnsure && plays($0.bookID)) }
        for case .tell(let report) in leave(now: now) {
            last.removeAll { $0.bookID == report.bookID }   // its listening is in this one
            last.append(report)
        }
        forget()
        return last
    }

    /// Another Audiobookshelf name, or none: the book that is open, and a place that waits, were the first one's. Nothing is told.
    /// The app takes the book out of its queue.
    public mutating func leaveAccount() -> [BookEffect] {
        let wasOpen = book != nil
        forget()
        return wasOpen ? [.sound(.pause), .sound(.speed(1))] : []
    }

    private mutating func forget() {
        unsent = nil
        others = reports
        presses += 1   // one still on its way is the first name's too
        known = [:]
        saidSignedOut = false
        rest()
        _ = timeline.drop()
    }

    /// Nothing plays, and nothing is asked about it.
    private mutating func rest() {
        check = nil
        isPlaying = false
        isBroken = false
        opened = nil
        sure = nil
    }

    // MARK: Asking

    /// The place here may be an old one: the server has not said otherwise, and nobody has jumped since it was asked.
    private var isUnsure: Bool { check.map { $0.moves == timeline.moves } ?? false }

    /// Until the server has said whether another app went on, nothing is told: the old place could overwrite the newer one.
    private mutating func catchUp(now: Date) -> [BookEffect] {
        guard let book else { return [] }
        timeline.hold(true)
        // Not answered since an earlier Play: a jump made after that one counts.
        let moves = check.flatMap { $0.bookID == book.id ? $0.moves : nil } ?? timeline.moves
        check = Check(bookID: book.id, moves: moves)
        return askNow(now: now)
    }

    /// Asks once no report is under way: asked before one arrived, our own older place would look like another app's.
    private mutating func askNow(now: Date) -> [BookEffect] {
        guard var c = check else { return [] }
        turns += 1
        c.n = turns
        c.asked = telling.contains { $0.bookID == c.bookID } ? nil : sends
        check = c
        return c.asked == nil ? [] : [.ask(BookAsk(bookID: c.bookID, turn: .playing(c.n), at: now))]
    }

    /// The server's answer to `.ask`.
    public mutating func answered(_ ask: BookAsk, _ result: Result<Book, ClientError>, now: Date) -> [BookEffect] {
        let result = now.timeIntervalSince(ask.at) > Self.tooLate ? .failure(ClientError.network("too late")) : result
        switch ask.turn {
        case .playing(let n): return caught(n, result, now: now)
        case .unsent(let n): return checked(n, result, now: now)
        }
    }

    /// The 20 seconds of `.wait` are over.
    public mutating func waited(_ wait: BookWait, now: Date) -> [BookEffect] {
        switch wait.turn {
        case .playing(let n): return check?.n == n ? askNow(now: now) : []
        case .unsent(let n): return unsentTurn == n && unsent != nil ? sendAgain(now: now) : []
        }
    }

    private mutating func caught(_ n: Int, _ result: Result<Book, ClientError>, now: Date) -> [BookEffect] {
        guard let c = check, c.n == n, let book else { return [] }
        let moved = timeline.moves != c.moves
        // A report went out meanwhile: the answer may be from before it.
        if !moved, c.asked != sends { return askNow(now: now) }
        var place: BookPlace?
        switch result {
        case .success(let there): place = there.place
        case .failure(.notFound), .failure(.status(409)): break   // no book, or signed out there: a report says so
        case .failure: if !moved { return [.wait(BookWait(turn: .playing(n)))] }   // not known
        }
        check = nil
        timeline.hold(false)
        if isPlaying { sure = (now, timeline.moves) }
        if !moved, let place, !place.finished, !isOurs(place, in: known[book.id]) {
            if unsent?.bookID == book.id { unsent = nil }
            known[book.id]?.told = place.at
            return seek(to: place.at, now: now)
        }
        // What was not told meanwhile. While it plays the next report says it.
        return moved || !isPlaying ? run(timeline.flush(), of: book, now: now) : []
    }

    /// The place the server has is the last one it took from here, or one it took without us hearing of it. That one has to be from the
    /// time it was sent, too: in a long outage a place was told every 15 seconds, and another app's could be near any of them.
    private func isOurs(_ place: BookPlace, in k: Known?) -> Bool {
        abs(place.at - (k?.told ?? 0)) < Self.same || (k?.lost ?? []).contains {
            abs(place.at - $0.at) < Self.same && abs(place.updated - $0.sent.timeIntervalSince1970) < Self.tooLate
        }
    }

    // MARK: Telling

    /// Does what the book's timeline says, and remembers what it saves.
    private mutating func run(_ steps: [BookStep], of book: Book, unsure: Bool = false, now: Date) -> [BookEffect] {
        var out: [BookEffect] = []
        for step in steps {
            switch step {
            case .sound(let sound):
                if case .load = sound { isBroken = false }
                out.append(.sound(sound))
            case .save(let at, let listened):
                out += keep(at, listened, in: book, unsure: unsure, now: now)
            }
        }
        return out
    }

    private mutating func keep(_ at: Double, _ listened: Double, in book: Book, unsure: Bool, now: Date) -> [BookEffect] {
        reports += 1
        var report = BookReport(bookID: book.id, at: at, listened: listened, n: reports, unsure: unsure)
        if let u = unsent, u.bookID == book.id {   // this one is newer
            report.listened += u.listened
            unsent = nil
        }
        let place = BookEffect.kept(book, BookPlace(at: at, finished: at >= book.duration - 1, updated: now.timeIntervalSince1970))
        guard unsure else { return [place, tell(report, now: now)] }
        unsent = report
        return [place] + sendAgain(now: now)   // which asks first
    }

    private mutating func tell(_ report: BookReport, now: Date) -> BookEffect {
        var report = report
        report.sent = now
        telling.append(report)
        toldSince.insert(report.bookID)
        sends += 1
        return .tell(report)
    }

    /// What the server said to `.tell`.
    public mutating func said(_ report: BookReport, _ result: Result<Void, ClientError>, now: Date) -> [BookEffect] {
        telling.removeAll { $0.n == report.n }
        var out: [BookEffect] = []
        if report.n > others {
            switch result {
            case .success: took(report)
            case .failure(let error): out = refused(report, error)
            }
        }
        if check != nil, check?.asked == nil { out += askNow(now: now) }
        return out
    }

    private mutating func took(_ report: BookReport) {
        saidSignedOut = false
        if var k = known[report.bookID] {
            k.told = report.at
            k.taken = max(k.taken, report.n)
            k.lost.removeAll { $0.n <= report.n }
            known[report.bookID] = k
        }
        // Two were under way, and the older one was refused.
        if let u = unsent, u.bookID == report.bookID, u.n < report.n { unsent = nil }
    }

    /// A place the server did not take is kept and sent again.
    private mutating func refused(_ report: BookReport, _ error: ClientError) -> [BookEffect] {
        // The book is gone, or a newer place was taken.
        if error == .notFound || (known[report.bookID]?.taken ?? 0) > report.n { return [] }
        // The connection dropped, or Audiobookshelf did not answer the server in time.
        switch error {
        case .network, .status(502): known[report.bookID]?.lost.append(report)
        default: break
        }
        var waits = report
        if let u = unsent, u.bookID == report.bookID {
            // Of two that were not taken the newer one waits, with the listening of both.
            if u.n > report.n {
                unsent?.listened += report.listened
                return []
            }
            waits.listened += u.listened
        }
        waits.unsure = false
        unsent = waits
        let first = error == .status(409) && !saidSignedOut
        if first { saidSignedOut = true }
        return (first ? [.signedOut] : []) + [sendLater()]
    }

    private mutating func sendLater() -> BookEffect {
        turns += 1
        unsentTurn = turns
        return .wait(BookWait(turn: .unsent(turns)))
    }

    /// Asks before the place that waits is sent again.
    private mutating func sendAgain(now: Date) -> [BookEffect] {
        guard let unsent else { return [] }
        // Sent now, it could get there after a newer one.
        if telling.contains(where: { $0.bookID == unsent.bookID }) { return [sendLater()] }
        turns += 1
        unsentTurn = turns
        return [.ask(BookAsk(bookID: unsent.bookID, turn: .unsent(turns), at: now))]
    }

    private mutating func checked(_ n: Int, _ result: Result<Book, ClientError>, now: Date) -> [BookEffect] {
        guard unsentTurn == n, var report = unsent else { return [] }
        switch result {
        case .success(let there):
            unsent = nil
            // Another app has gone on since: its place is the newer one, and shows instead of this one.
            if let place = there.place, !isOurs(place, in: known[report.bookID]) { return [.kept(there, place)] }
            report.unsure = false
            return [tell(report, now: now)]
        case .failure(.notFound):
            unsent = nil
            return []
        case .failure:
            unsent?.unsure = true   // whether another app has gone on is not known
            return [sendLater()]
        }
    }
}
