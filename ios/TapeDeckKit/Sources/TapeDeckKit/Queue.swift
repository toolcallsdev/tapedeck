// The play queue as a pure state machine, ported rule for rule from the Mac app's player/core/src/queue.rs
// (itself ported from the web player). It does no I/O: every method returns the `QueueEffect`s the app must run.
//
// Public API (what a player calls, in order of use):
//
//   var q = Queue()
//   State:   q.tracks, q.currentIndex, q.current, q.isAuto(videoId), q.generation, q.isFetching, q.autoplay
//   Actions: q.playList(tracks, start:, position:)      replace the queue and play `start`
//            q.jump(to:, position:)                     play a queued row
//            q.next(position:) / q.prev(position:)       prev returns nil: restart the song from 0 instead
//            q.enqueue(track, next:, position:)         add before Autoplay's picks, or play right after the current song
//            q.move(from:, to:) / q.playNext(from:)     reorder; the playing song keeps playing
//            q.remove(at:, playing:, position:)         remove a row
//            q.clearUpcoming()                          empty Next up
//            q.clear()                                  empty everything (sign-out); late Autoplay answers are dropped
//            q.setAutoplay(on)                          the "Autoplay, when the queue ends" switch
//            q.setRepeat(mode)                          Repeat: off, all (loop the queue), one (loop the song)
//            q.holdsAtEnd = true                        Listen Along: the end of a song waits for the friend's next one
//            q.newChoice()                              ask the server for something to play; it may play while q.choice is this number
//            q.playBook(book, position:)                a book in place of the queue; what is queued from here on plays after it
//            q.bookOver()                               its end, in place of onEnded: it leaves the queue
//            q.keepPlace(id, place)                     where the listener is in it, for when it is opened again
//   Player:  q.onPlaying(), q.onProgress(position:, duration:), q.onEnded(), q.onPause()
//   Server:  q.autoplayArrived(generation:, tracks:), q.autoplayFailed(generation:), q.setLength(_:of:)
//
// `position` is always the playing song's position in seconds when the action happens (it decides skips).
// Effects, and how the Mac app runs them (player/ui/src/app.rs `run`):
//   .load(index, videoId, play)  load client.streamURL(videoId); when play is false, cue it paused
//   .loadBook(index, play)       open the book there (`BookPlaces.open`)
//   .report(track, event)        hand it to the Outbox (POST api/events)
//   .prefetch(ids)               client.prefetch(ids), result ignored
//   .fetchAutoplay(after, exclude, generation)
//                                client.autoplay(after, exclude:, limit: 10), then answer with
//                                autoplayArrived(generation:, tracks:) or autoplayFailed(generation:)
//   .pause / .stop               pause the player / pause and clear it (the queue is empty)
//   .toast(text)                 show a short message
import Foundation

/// A listen past this many seconds is a real listen, never a skip (Spotify's rule).
public let skipBeforeSecs: Double = 30
/// Reaching this share of a song counts as finishing it.
public let finishAt: Double = 0.9
/// With this many songs or fewer left after the current one, ask Autoplay for more.
public let topUpWhenLeft = 2
/// `prev` restarts the song instead when it has played longer than this.
public let restartAfterSecs: Double = 4

public enum QueueEffect: Equatable, Sendable {
    /// Start (or cue, when `play` is false) the track at `index`.
    case load(index: Int, videoId: String, play: Bool)
    /// Open (and play, unless `play` is false) the book at `index`.
    case loadBook(index: Int, play: Bool)
    /// Tell the server about a listen (`POST api/events`).
    case report(Track, PlayEvent)
    /// Warm the server's stream cache for these songs (`POST api/prefetch`).
    case prefetch([String])
    /// Ask `GET api/autoplay/{after}`; answer with `autoplayArrived` using `generation`.
    case fetchAutoplay(after: String, exclude: [String], generation: UInt64)
    case pause
    /// The queue is empty: stop and clear the player.
    case stop
    case toast(String)
}

/// What happens when a song ends: `off` moves on (then Autoplay), `all` wraps to the first song after the last,
/// `one` plays the same song again. Next and Prev always move, whatever the mode (the Mac's `Repeat`).
public enum RepeatMode: String, Sendable, CaseIterable {
    case off, all, one

    /// The repeat button: Off, then All, then One, then Off again.
    public var cycled: RepeatMode {
        switch self {
        case .off: .all
        case .all: .one
        case .one: .off
        }
    }
}

public struct Queue: Sendable {
    public private(set) var tracks: [Track] = []
    public private(set) var currentIndex: Int?
    /// Video ids Autoplay added (the UI marks them).
    private var auto: Set<String> = []
    /// Bumped whenever a new list replaces the queue, so stale Autoplay answers are dropped.
    public private(set) var generation: UInt64 = 0
    public private(set) var isFetching = false
    private var playWhenFetched = false
    /// Goes up with everything chosen to play, and with every pause. What was asked for before the last of them (a radio the
    /// server took long to answer) comes too late to play.
    public private(set) var choice = 0
    private var sentPlay = false
    private var sentFinish = false
    /// Where Next was pressed at the end of the queue: the skip is reported once Autoplay's song really replaces this one.
    private var leftAt = Double.greatestFiniteMagnitude
    /// This listen got past `skipBeforeSecs`: leaving it is no skip, also after it was started over.
    private var heard = false
    /// The "Autoplay, when the queue ends" switch, off.
    private var autoplayOff = false
    public private(set) var repeatMode = RepeatMode.off
    /// Listen Along: the friend's next song follows this one, so its end pauses instead of moving on.
    public var holdsAtEnd = false

    public init() {}

    public mutating func setRepeat(_ mode: RepeatMode) { repeatMode = mode }

    /// Next moves to another song: one is queued after this one, or Repeat All wraps to the first. Not the same as
    /// the song a natural end plays (Repeat One replays this one), so the lock screen's Next follows this.
    public var canSkipForward: Bool {
        guard let i = currentIndex else { return false }
        return i + 1 < tracks.count || (repeatMode == .all && !tracks.isEmpty)
    }

    public var current: Track? {
        guard let i = currentIndex, tracks.indices.contains(i) else { return nil }
        return tracks[i]
    }

    /// The song that plays: nothing is reported about a book.
    private var song: Track? { current.flatMap { $0.book == nil ? $0 : nil } }

    public func isAuto(_ videoId: String) -> Bool { auto.contains(videoId) }

    /// The length of a song that was queued without one, on every copy of it.
    public mutating func setLength(_ seconds: Int, of videoId: String) {
        for i in tracks.indices where tracks[i].videoId == videoId && (tracks[i].duration ?? 0) <= 0 { tracks[i].duration = seconds }
    }

    public var autoplay: Bool { !autoplayOff }

    /// Turn Autoplay on or off. Turning it on with the queue nearly done asks for more now.
    public mutating func setAutoplay(_ on: Bool) -> [QueueEffect] {
        autoplayOff = !on
        var out: [QueueEffect] = []
        if on, let i = currentIndex, tracks.count - 1 - i <= topUpWhenLeft {
            topUp(thenPlay: false, &out)
        }
        return out
    }

    /// Something was chosen that the server has to be asked for first.
    public mutating func newChoice() -> Int {
        choice += 1
        return choice
    }

    /// Play the queued track at `k` (tap a row in Next up).
    public mutating func jump(to k: Int, position: Double) -> [QueueEffect] {
        var out: [QueueEffect] = []
        if k < 0 || k >= tracks.count || k == currentIndex { return out }
        choice += 1
        leaveCurrent(position, &out)
        load(k, play: true, &out)
        return out
    }

    /// Empty the whole queue. `generation` moves on (a fresh `Queue()` would start it again at 0), so an Autoplay answer
    /// still in flight can't land in whatever list is played next.
    public mutating func clear() {
        tracks.removeAll()
        currentIndex = nil
        auto.removeAll()
        generation += 1
        choice += 1
        isFetching = false
        playWhenFetched = false
        sentPlay = false
        sentFinish = false
    }

    /// Empty "Next up": everything after the playing track goes.
    public mutating func clearUpcoming() {
        if let i = currentIndex {
            tracks.removeSubrange((i + 1)...)
            let kept = Set(tracks.compactMap(\.videoId))
            auto = auto.filter { kept.contains($0) }
        } else {
            tracks.removeAll()
            auto.removeAll()
        }
    }

    /// Leaving the current song early (before 30 s, before it finished) reports a skip.
    private func leaveCurrent(_ position: Double, _ out: inout [QueueEffect]) {
        if let t = song, sentPlay, !sentFinish, !heard, position < skipBeforeSecs {
            out.append(.report(t, .skip))
        }
    }

    private mutating func load(_ index: Int, play: Bool, _ out: inout [QueueEffect]) {
        // A book: nothing about it is reported, warmed up on the server or followed by Autoplay.
        if tracks.indices.contains(index), tracks[index].book != nil {
            currentIndex = index
            playWhenFetched = false
            out.append(.loadBook(index: index, play: play))
            return
        }
        guard tracks.indices.contains(index), let id = tracks[index].videoId else { return }
        currentIndex = index
        playWhenFetched = false   // a Next that still waited for Autoplay is settled by this song
        leftAt = .greatestFiniteMagnitude
        sentPlay = false
        sentFinish = false
        out.append(.load(index: index, videoId: id, play: play))
        if play {
            let upNext = tracks.dropFirst(index + 1).prefix(2).compactMap(\.videoId)
            if !upNext.isEmpty { out.append(.prefetch(Array(upNext))) }
            if tracks.count - 1 - index <= topUpWhenLeft { topUp(thenPlay: false, &out) }
        }
    }

    private mutating func topUp(thenPlay: Bool, _ out: inout [QueueEffect]) {
        // Looping the queue: nothing is added, and the end wraps to the first song.
        if repeatMode == .all { return }
        if autoplayOff {
            if thenPlay { out.append(.pause) }
            return
        }
        // A request already in flight plays its first new track when it lands, so Next at the end never goes nowhere.
        if isFetching {
            if thenPlay { playWhenFetched = true }
            return
        }
        guard let after = tracks.last?.videoId else {
            if thenPlay { out.append(.pause) }
            return
        }
        isFetching = true
        playWhenFetched = thenPlay
        let exclude = tracks.suffix(150).compactMap(\.videoId)
        out.append(.fetchAutoplay(after: after, exclude: exclude, generation: generation))
    }

    /// Replace the queue with `tracks` (songs only) and start at `start`.
    public mutating func playList(_ list: [Track], start: Int, position: Double) -> [QueueEffect] {
        var out: [QueueEffect] = []
        let songs = list.filter { $0.videoId != nil }
        if songs.isEmpty { return out }
        // The place of the picked row, not the first row with its id: a playlist may hold a song twice.
        let playable = list.indices.contains(start) && list[start].videoId != nil
        let s = playable ? list[..<start].filter { $0.videoId != nil }.count : 0
        leaveCurrent(position, &out)
        tracks = songs
        auto.removeAll()
        generation += 1
        choice += 1
        isFetching = false
        playWhenFetched = false
        load(s, play: true, &out)
        return out
    }

    /// Play a book in place of the queue. What is queued from here on plays after it.
    public mutating func playBook(_ book: Book, position: Double) -> [QueueEffect] {
        var out: [QueueEffect] = []
        leaveCurrent(position, &out)
        tracks = [Track(book: book)]
        auto.removeAll()
        generation += 1
        choice += 1
        isFetching = false
        load(0, play: true, &out)
        return out
    }

    /// The book that played is over: it leaves the queue and what was queued after it plays, else it waits at its start.
    public mutating func bookOver() -> [QueueEffect] {
        var out: [QueueEffect] = []
        if let i = currentIndex, i + 1 < tracks.count {
            tracks.remove(at: i)   // done: Repeat All and Previous do not start it over
            load(i, play: true, &out)
        }
        return out
    }

    /// Where the listener is now in a queued book, for when it is opened again.
    public mutating func keepPlace(_ id: String, _ place: BookPlace) {
        for i in tracks.indices {
            guard var book = tracks[i].book, book.id == id else { continue }
            book.place = place
            tracks[i] = Track(book: book)
        }
    }

    public mutating func autoplayArrived(generation g: UInt64, tracks more: [Track]) -> [QueueEffect] {
        var out: [QueueEffect] = []
        guard g == generation, let i = currentIndex else {
            // A new list started (or the queue emptied) while this was in flight: these picks belong to the old one.
            isFetching = false
            playWhenFetched = false
            if let i = currentIndex, tracks.count - 1 - i <= topUpWhenLeft { topUp(thenPlay: false, &out) }
            return out
        }
        if repeatMode == .all {
            // Repeat All was switched on while this was in flight: the queue loops now, so the picks are dropped.
            isFetching = false
            let play = playWhenFetched
            playWhenFetched = false
            if play && i + 1 >= tracks.count {
                leaveCurrent(leftAt, &out)
                load(0, play: true, &out)
            }
            return out
        }
        if autoplayOff {
            // Autoplay was switched off while this was in flight: the picks are dropped, and the music stops after the queue.
            isFetching = false
            playWhenFetched = false
            return out
        }
        let have = Set(tracks.compactMap(\.videoId))
        var seen = Set<String>()
        let fresh = more.filter { t in
            guard let v = t.videoId, !have.contains(v) else { return false }
            return seen.insert(v).inserted
        }
        let atEnd = i + 1 >= tracks.count
        for t in fresh { auto.insert(t.videoId ?? "") }
        let got = !fresh.isEmpty
        tracks.append(contentsOf: fresh)
        let play = playWhenFetched
        playWhenFetched = false
        isFetching = false
        if play && atEnd && got {
            leaveCurrent(leftAt, &out)
            load(i + 1, play: true, &out)
        } else if play && !got {
            out.append(.pause)
        }
        return out
    }

    public mutating func autoplayFailed(generation g: UInt64) -> [QueueEffect] {
        guard g == generation else { return [] }
        isFetching = false
        let play = playWhenFetched
        playWhenFetched = false
        guard play else { return [] }
        // Under Repeat All the end of the queue goes back to the first song, answer or no answer.
        if repeatMode == .all {
            var out: [QueueEffect] = []
            leaveCurrent(leftAt, &out)
            load(0, play: true, &out)
            return out
        }
        // Switched off while Next waited: nothing follows, and this song plays on.
        return autoplayOff ? [] : [.pause]
    }

    /// Someone paused: an Autoplay answer still on its way adds its picks, but doesn't start playing.
    public mutating func onPause() {
        playWhenFetched = false
        choice += 1
    }

    /// Add to the queue (`next` = play it right after the current song). Never makes a second copy.
    public mutating func enqueue(_ t: Track, next: Bool, position: Double) -> [QueueEffect] {
        guard let id = t.videoId else { return [] }
        guard var i = currentIndex else { return playList([t], start: 0, position: position) }
        if current?.videoId == id { return [.toast("Already playing: \(t.title)")] }
        let copies = tracks.indices.filter { $0 != i && tracks[$0].videoId == id }
        let found = copies.first(where: { $0 > i }) ?? copies.first
        // With Repeat All a song before the playing one comes again. Without it, it never would.
        if let found, !next, found > i || repeatMode == .all { return [.toast("Already in the queue: \(t.title)")] }
        // Chosen by hand, so it is the listener's from now on, also when Autoplay had picked it.
        auto.remove(id)
        if let from = found {
            if next { return playNext(from: from) }
            // Taken out from before the playing song and added like a new one.
            tracks.remove(at: from)
            i -= 1
            currentIndex = i
        }
        // Behind the listener's own songs and before Autoplay's picks, which are for when the queue ends.
        let own = (tracks.lastIndex { !auto.contains($0.videoId ?? "") } ?? -1) + 1
        tracks.insert(t, at: next ? i + 1 : max(own, i + 1))
        return [.toast(next ? "Playing next: \(t.title)" : "Added to queue: \(t.title)")]
    }

    /// Puts a radio behind the listener's own songs and before Autoplay's picks, without a word. Songs already queued stay
    /// where they are.
    public mutating func follow(with list: [Track]) {
        guard currentIndex != nil else { return }
        var queued = Set(tracks.compactMap(\.videoId))
        let new = list.filter { t in t.kind == .song && t.videoId.map { !$0.isEmpty && queued.insert($0).inserted } == true }
        let own = (tracks.lastIndex { !auto.contains($0.videoId ?? "") } ?? -1) + 1
        tracks.insert(contentsOf: new, at: max(own, (currentIndex ?? -1) + 1))
    }

    /// Mix up the songs after the playing one (the queue's Shuffle). The playing song and the ones before it stay.
    public mutating func shuffleUpcoming<G: RandomNumberGenerator>(using rng: inout G) {
        let start = (currentIndex ?? -1) + 1
        guard tracks.count - start > 1 else { return }
        tracks[start...].shuffle(using: &rng)
    }

    public mutating func shuffleUpcoming() {
        var rng = SystemRandomNumberGenerator()
        shuffleUpcoming(using: &rng)
    }

    /// Move a queued track; `to` is its final index. The playing track keeps playing.
    public mutating func move(from: Int, to: Int) {
        let n = tracks.count
        if from == to || from < 0 || to < 0 || from >= n || to >= n { return }
        let t = tracks.remove(at: from)
        tracks.insert(t, at: to)
        if let i = currentIndex {
            currentIndex = if i == from { to }
                else if from < i && to >= i { i - 1 }
                else if from > i && to <= i { i + 1 }
                else { i }
        }
    }

    public mutating func playNext(from: Int) -> [QueueEffect] {
        guard let i = currentIndex else { return [] }
        if from == i || from < 0 || from >= tracks.count { return [] }
        let title = tracks[from].title
        move(from: from, to: from < i ? i : i + 1)
        return [.toast("Playing next: \(title)")]
    }

    public mutating func remove(at k: Int, playing: Bool, position: Double) -> [QueueEffect] {
        var out: [QueueEffect] = []
        guard let i = currentIndex else {
            if tracks.indices.contains(k) { tracks.remove(at: k) }
            return out
        }
        if k < 0 || k >= tracks.count { return out }
        if k != i {
            tracks.remove(at: k)
            if k < i { currentIndex = i - 1 }
            return out
        }
        leaveCurrent(position, &out)
        tracks.remove(at: k)
        if k < tracks.count {
            // The next track takes this slot; keep playing if it was playing.
            load(k, play: playing, &out)
        } else if tracks.isEmpty {
            currentIndex = nil
            out.append(.stop)
        } else if repeatMode == .all {
            // Looping: the first song follows the last.
            load(0, play: playing, &out)
        } else {
            // Nothing after it: cue the last track, and let Autoplay continue if we were playing.
            load(k - 1, play: false, &out)
            if playing { topUp(thenPlay: true, &out) }
        }
        return out
    }

    public mutating func next(position: Double) -> [QueueEffect] {
        // Autoplay is off and nothing follows: this song plays on.
        autoplayOff && !canSkipForward ? [] : moveOn(position)
    }

    /// To the next song, because the listener asked for it or because this one ended.
    private mutating func moveOn(_ position: Double) -> [QueueEffect] {
        var out: [QueueEffect] = []
        guard let i = currentIndex else { return out }
        if i + 1 < tracks.count {
            leaveCurrent(position, &out)
            load(i + 1, play: true, &out)
        } else if repeatMode == .all {
            leaveCurrent(position, &out)
            load(0, play: true, &out)
        } else {
            leftAt = position
            topUp(thenPlay: true, &out)
        }
        return out
    }

    /// Returns nil when the song should just restart from 0 (played > 4 s).
    public mutating func prev(position: Double) -> [QueueEffect]? {
        if position > restartAfterSecs { return nil }
        guard let i = currentIndex else { return nil }
        var out: [QueueEffect] = []
        leaveCurrent(position, &out)
        load(i == 0 && repeatMode == .all ? tracks.count - 1 : max(i - 1, 0), play: true, &out)
        return out
    }

    /// The player started producing audio for the current song.
    public mutating func onPlaying() -> [QueueEffect] {
        guard let t = song, !sentPlay else { return [] }
        sentPlay = true
        heard = false
        return [.report(t, .play)]
    }

    public mutating func onProgress(position: Double, duration: Double) -> [QueueEffect] {
        if position >= skipBeforeSecs { heard = true }
        guard let t = song, sentPlay, duration > 0, position / duration >= finishAt, !sentFinish else { return [] }
        sentFinish = true
        return [.report(t, .finish)]
    }

    public mutating func onEnded() -> [QueueEffect] {
        var out: [QueueEffect] = []
        // A song that never made a sound was not listened to: leaving it is no finish.
        if let t = song, sentPlay, !sentFinish { out.append(.report(t, .finish)) }
        // What plays next is a new listen, also when it is this song again.
        sentPlay = false
        sentFinish = false
        if holdsAtEnd { return out + [.pause] }
        if repeatMode == .one, let i = currentIndex, tracks.indices.contains(i), let id = tracks[i].videoId {
            // The same song again: no Autoplay, no prefetch.
            out.append(.load(index: i, videoId: id, play: true))
            return out
        }
        out += moveOn(.greatestFiniteMagnitude)
        return out
    }
}
