import XCTest
@testable import TapeDeckKit

/// One for one with the tests in player/core/src/queue.rs: same scenarios, same expected effects.
final class QueueTests: XCTestCase {
    func song(_ id: String) -> Track { Track(title: id.uppercased(), videoId: id) }
    func ids(_ q: Queue) -> [String] { q.tracks.map { $0.videoId! } }
    func fetchGen(_ fx: [QueueEffect]) -> UInt64? {
        for e in fx { if case .fetchAutoplay(_, _, let g) = e { return g } }
        return nil
    }
    func hasSkip(_ fx: [QueueEffect], title: String? = nil) -> Bool {
        fx.contains { if case .report(let t, .skip) = $0 { title == nil || t.title == title } else { false } }
    }
    func hasLoad(_ fx: [QueueEffect], index: Int, play: Bool? = nil) -> Bool {
        fx.contains { if case .load(index, _, let p) = $0 { play == nil || p == play } else { false } }
    }

    /// SplitMix64, so a shuffle is the same every run.
    struct Seeded: RandomNumberGenerator {
        var state: UInt64
        mutating func next() -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var z = state
            z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
            z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
            return z ^ (z >> 31)
        }
    }

    func testShuffleMixesOnlyTheSongsAfterThePlayingOne() {
        var q = Queue()
        let list = ["a", "b", "c", "d", "e", "f", "g", "h"]
        _ = q.playList(list.map(song), start: 2, position: 0)
        var rng = Seeded(state: 7)
        q.shuffleUpcoming(using: &rng)
        XCTAssertEqual(Array(ids(q).prefix(3)), ["a", "b", "c"])
        XCTAssertEqual(q.current?.videoId, "c")
        XCTAssertEqual(Set(ids(q)), Set(list))
        XCTAssertNotEqual(Array(ids(q).dropFirst(3)), ["d", "e", "f", "g", "h"])
    }

    /// "Start with a song": its radio goes behind what the listener queued and before Autoplay's picks, each song once.
    func testARadioFollowsTheSongBeforeAutoplaysPicks() throws {
        var q = Queue()
        let fx = q.playList([song("a")], start: 0, position: 0)
        let g = try XCTUnwrap(fetchGen(fx + q.onProgress(position: 1, duration: 200)))
        _ = q.autoplayArrived(generation: g, tracks: [song("x"), song("y")])
        _ = q.enqueue(song("mine"), next: false, position: 0)
        q.follow(with: [song("a"), song("r1"), song("x"), song("r1"), Track(title: "No id"), Track(title: "Album", videoId: "z", kind: .album), song("r2")])
        XCTAssertEqual(ids(q), ["a", "mine", "r1", "r2", "x", "y"])
        XCTAssertEqual(q.current?.videoId, "a")
        var empty = Queue()
        empty.follow(with: [song("r1")])
        XCTAssertTrue(empty.tracks.isEmpty, "a radio alone starts nothing")
    }

    func testPlayNextMovesInsteadOfDuplicating() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d", "e"].map(song), start: 0, position: 0)
        _ = q.enqueue(song("d"), next: true, position: 0)
        XCTAssertEqual(ids(q), ["a", "d", "b", "c", "e"])
        XCTAssertEqual(q.enqueue(song("a"), next: false, position: 0), [.toast("Already playing: A")])
        XCTAssertEqual(ids(q).count, 5)
    }

    func testAddToQueueBringsBackASongFromBeforeThePlayingOne() {
        var q = Queue()
        _ = q.playList(["a", "b", "c"].map(song), start: 2, position: 0)
        XCTAssertEqual(q.enqueue(song("a"), next: false, position: 0), [.toast("Added to queue: A")])
        XCTAssertEqual(ids(q), ["b", "c", "a"])
        XCTAssertEqual(q.current?.videoId, "c", "the playing song plays on")
        // Now it is still to come, so asking again changes nothing. The same for a song that is in the list twice.
        XCTAssertEqual(q.enqueue(song("a"), next: false, position: 0), [.toast("Already in the queue: A")])
        _ = q.playList(["a", "b", "a"].map(song), start: 1, position: 0)
        XCTAssertEqual(q.enqueue(song("a"), next: false, position: 0), [.toast("Already in the queue: A")])
        XCTAssertEqual(ids(q), ["a", "b", "a"])
        // Repeat All comes back to the earlier songs by itself.
        q.setRepeat(.all)
        _ = q.playList(["a", "b", "c"].map(song), start: 2, position: 0)
        XCTAssertEqual(q.enqueue(song("a"), next: false, position: 0), [.toast("Already in the queue: A")])
        XCTAssertEqual(ids(q), ["a", "b", "c"])
    }

    func testCurrentIndexFollowsThePlayingTrackThroughMoves() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d"].map(song), start: 2, position: 0)
        q.move(from: 0, to: 3) // a moves past c
        XCTAssertEqual(q.current?.videoId, "c")
        q.move(from: 1, to: 0) // c itself moves
        XCTAssertEqual(q.currentIndex, 0)
        XCTAssertEqual(q.current?.videoId, "c")
    }

    func testSkipOnlyBefore30SecondsAndOnlyAfterPlay() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d"].map(song), start: 0, position: 0)
        XCTAssertFalse(hasSkip(q.next(position: 5))) // never started
        _ = q.onPlaying()
        XCTAssertTrue(hasSkip(q.next(position: 12), title: "B"))
        _ = q.onPlaying()
        XCTAssertFalse(hasSkip(q.next(position: 45)))
    }

    /// Heard for two minutes and started over (Previous, or the seek bar): it was a real listen, wherever it is when it is left.
    func testASongStartedOverAfter30SecondsIsNoSkip() throws {
        var q = Queue()
        _ = q.playList(["a", "b", "c"].map(song), start: 1, position: 0)
        _ = q.onPlaying()
        _ = q.onProgress(position: 125, duration: 240)
        XCTAssertNil(q.prev(position: 125), "the first press starts it over")
        _ = q.onProgress(position: 0.4, duration: 240)
        let fx = try XCTUnwrap(q.prev(position: 0.4))
        XCTAssertTrue(hasLoad(fx, index: 0))
        XCTAssertFalse(hasSkip(fx))
        // The next song is a listen of its own.
        _ = q.onPlaying()
        _ = q.onProgress(position: 12, duration: 240)
        XCTAssertTrue(hasSkip(q.next(position: 12), title: "A"))
    }

    func testFinishReportedOnceAt90Percent() {
        var q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.onPlaying()
        XCTAssertTrue(q.onProgress(position: 80, duration: 100).isEmpty)
        XCTAssertEqual(q.onProgress(position: 91, duration: 100).count, 1)
        XCTAssertTrue(q.onProgress(position: 95, duration: 100).isEmpty)
        XCTAssertFalse(q.onEnded().contains { if case .report(_, .finish) = $0 { true } else { false } })
    }

    func testASongThatNeverPlayedIsNotReportedAsFinished() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d"].map(song), start: 0, position: 0)
        XCTAssertTrue(q.onProgress(position: 95, duration: 100).isEmpty, "the seek bar was dragged to its end while paused")
        let refused = q.onEnded() // no onPlaying(): the stream of "a" never made a sound
        XCTAssertTrue(hasLoad(refused, index: 1, play: true), "the queue still moves on: \(refused)")
        XCTAssertFalse(refused.contains { if case .report = $0 { true } else { false } }, "\(refused)")
        _ = q.onPlaying()
        XCTAssertTrue(q.onEnded().contains(.report(song("b"), .finish)))
    }

    func testTheLastSongPlayedAgainAfterItsEndIsANewListen() {
        var q = Queue()
        _ = q.setAutoplay(false)
        _ = q.playList([song("a")], start: 0, position: 0)
        for listen in 1...2 {
            XCTAssertEqual(q.onPlaying(), [.report(song("a"), .play)], "listen \(listen)")
            XCTAssertEqual(q.onEnded(), [.report(song("a"), .finish), .pause], "listen \(listen)")
        }
    }

    func testALengthThatCameLateGoesToEveryCopyWithoutOne() {
        var q = Queue()
        var known = song("a")
        known.duration = 200
        _ = q.playList([song("a"), song("b"), known, song("a")], start: 1, position: 0)
        q.setLength(215, of: "a")
        XCTAssertEqual(q.tracks.map(\.duration), [215, nil, 200, 215])
    }

    func testInListenAlongASongsEndWaitsForTheFriendsNextOne() throws {
        for mode in [RepeatMode.off, .one] {
            var q = Queue()
            q.setRepeat(mode)
            q.holdsAtEnd = true
            let g = try XCTUnwrap(fetchGen(q.playList([song("a")], start: 0, position: 0)))
            _ = q.autoplayArrived(generation: g, tracks: [song("x"), song("y")])
            _ = q.onPlaying()
            XCTAssertEqual(q.onEnded(), [.report(song("a"), .finish), .pause], "\(mode)")
            XCTAssertEqual(q.current?.videoId, "a", "\(mode)")
            // Next still moves, and so does the end of a song once Listen Along is over.
            XCTAssertTrue(hasLoad(q.next(position: 0), index: 1, play: true), "\(mode)")
            q.setRepeat(.off)
            q.holdsAtEnd = false
            XCTAssertTrue(hasLoad(q.onEnded(), index: 2, play: true), "\(mode)")
        }
    }

    func testStaleAutoplayAnswerIsDroppedAfterANewList() throws {
        var q = Queue()
        let fx = q.playList([song("a")], start: 0, position: 0)
        let old = try XCTUnwrap(fetchGen(fx), "one song left: tops up")
        _ = q.playList(["x", "y", "z", "w"].map(song), start: 0, position: 0)
        _ = q.autoplayArrived(generation: old, tracks: [song("old1"), song("old2")])
        XCTAssertEqual(ids(q), ["x", "y", "z", "w"])
    }

    func testNextAtTheEndPlaysAutoplaysFirstPickWhenItLands() throws {
        var q = Queue()
        let g = try XCTUnwrap(fetchGen(q.playList([song("a")], start: 0, position: 0)))
        XCTAssertTrue(q.next(position: 100).isEmpty) // request already in flight: wait for it
        let fx = q.autoplayArrived(generation: g, tracks: ["a", "b", "b", "c"].map(song))
        XCTAssertEqual(ids(q), ["a", "b", "c"]) // no duplicates, nothing already queued
        XCTAssertTrue(hasLoad(fx, index: 1, play: true))
        XCTAssertTrue(q.isAuto("b") && !q.isAuto("a"))
    }

    func testAPauseStopsAutoplayFromStartingASong() throws {
        // The song ended and Autoplay was asked to go on, then the sleep timer or the listener paused.
        var q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.autoplayFailed(generation: q.generation)
        var g = try XCTUnwrap(fetchGen(q.onEnded()))
        q.onPause()
        var fx = q.autoplayArrived(generation: g, tracks: [song("b")])
        XCTAssertEqual(ids(q), ["a", "b"], "the picks still join the queue")
        XCTAssertTrue(fx.isEmpty, "\(fx)")
        XCTAssertEqual(q.currentIndex, 0)
        // Next at the end while the first request was still running, then Pause.
        q = Queue()
        g = try XCTUnwrap(fetchGen(q.playList([song("a")], start: 0, position: 0)))
        XCTAssertTrue(q.next(position: 100).isEmpty)
        q.onPause()
        fx = q.autoplayArrived(generation: g, tracks: [song("b")])
        XCTAssertTrue(fx.isEmpty, "\(fx)")
        XCTAssertTrue(hasLoad(q.next(position: 100), index: 1, play: true), "Next goes there")
    }

    func testAnAnswerThatTookLongPlaysOnlyWhenNothingWasChosenSince() {
        let x = song("x")
        let meanwhile: [(what: String, plays: Bool, act: (inout Queue) -> Void)] = [
            ("nothing", true, { _ in }),
            ("Next", true, { _ = $0.next(position: 100) }),
            ("Play next", true, { _ = $0.enqueue(x, next: true, position: 0) }),
            ("the song ended", true, { _ = $0.onEnded() }),
            ("a song", false, { _ = $0.playList([x], start: 0, position: 0) }),
            ("a row of Up Next", false, { _ = $0.jump(to: 2, position: 0) }),
            ("another radio", false, { _ = $0.newChoice() }),
            ("Pause", false, { $0.onPause() }),
            ("signing out", false, { $0.clear() }),
        ]
        for (what, plays, act) in meanwhile {
            var q = Queue()
            _ = q.playList(["a", "b", "c", "d", "e"].map(song), start: 0, position: 0)
            let radio = q.newChoice()
            act(&q)
            XCTAssertEqual(q.choice == radio, plays, what)
        }
    }

    func testRemovingTheLastPlayingTrackCuesPreviousAndContinues() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d"].map(song), start: 3, position: 0)
        _ = q.autoplayFailed(generation: q.generation) // clear the in-flight top-up from load
        let fx = q.remove(at: 3, playing: true, position: 10)
        XCTAssertEqual(q.currentIndex, 2)
        XCTAssertTrue(hasLoad(fx, index: 2, play: false))
        XCTAssertNotNil(fetchGen(fx))
        var solo = Queue()
        _ = solo.playList([song("a")], start: 0, position: 0)
        XCTAssertEqual(solo.remove(at: 0, playing: true, position: 0).last, .stop)
    }

    func testPrevRestartsAfter4Seconds() throws {
        var q = Queue()
        _ = q.playList([song("a"), song("b")], start: 1, position: 0)
        XCTAssertNil(q.prev(position: 10))
        XCTAssertTrue(hasLoad(try XCTUnwrap(q.prev(position: 2)), index: 0))
    }

    func testJumpPlaysThatRowAndReportsASkip() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d"].map(song), start: 0, position: 0)
        _ = q.onPlaying()
        let fx = q.jump(to: 2, position: 5)
        XCTAssertTrue(hasSkip(fx, title: "A"))
        XCTAssertTrue(hasLoad(fx, index: 2, play: true))
        XCTAssertEqual(q.currentIndex, 2)
        XCTAssertTrue(q.jump(to: 2, position: 0).isEmpty) // already playing
        XCTAssertTrue(q.jump(to: 9, position: 0).isEmpty)
    }

    /// A playlist may hold a song twice (an imported one keeps doubles): the music goes on from the copy that was tapped.
    /// Rows that can't be played are left out of the queue and don't move the start.
    func testAListGoesOnFromTheCopyThatWasPicked() {
        let list = [Track(title: "gone"), song("a"), song("b"), Track(title: "gone"), song("a"), song("d")]
        var q = Queue()
        let fx = q.playList(list, start: 4, position: 0)
        XCTAssertTrue(hasLoad(fx, index: 2, play: true), "\(fx)")
        _ = q.next(position: 100)
        XCTAssertEqual(q.current?.videoId, "d")
        for (picked, index) in [(1, 0), (2, 1), (3, 0), (99, 0)] {
            _ = q.playList(list, start: picked, position: 0)
            XCTAssertEqual(q.currentIndex, index, "row \(picked)")
        }
    }

    /// Autoplay's picks are for when the queue ends: what the listener adds plays before them, in the order it was added.
    func testAddedSongsPlayBeforeAutoplaysPicks() {
        let picks = (1...10).map { song("p\($0)") }
        var q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.autoplayArrived(generation: q.generation, tracks: picks)
        XCTAssertEqual(q.enqueue(song("b"), next: false, position: 40), [.toast("Added to queue: B")])
        _ = q.enqueue(song("c"), next: false, position: 41)
        XCTAssertEqual(Array(ids(q).prefix(4)), ["a", "b", "c", "p1"])
        // A song heard before goes to the same place.
        _ = q.next(position: 100)
        _ = q.enqueue(song("a"), next: false, position: 40)
        XCTAssertEqual(Array(ids(q).prefix(4)), ["b", "c", "a", "p1"])
        XCTAssertEqual(q.current?.videoId, "b")
        // One of Autoplay's picks played next by hand is the listener's from then on: the next song added comes after it.
        q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.autoplayArrived(generation: q.generation, tracks: picks)
        _ = q.enqueue(song("p5"), next: true, position: 40)
        _ = q.enqueue(song("b"), next: false, position: 40)
        XCTAssertEqual(Array(ids(q).prefix(4)), ["a", "p5", "b", "p1"])
        // The same order as when it is added while Autoplay still looks.
        q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.enqueue(song("b"), next: false, position: 1)
        _ = q.autoplayArrived(generation: q.generation, tracks: picks)
        XCTAssertEqual(Array(ids(q).prefix(3)), ["a", "b", "p1"])
    }

    func testNextWithNothingBehindTheSong() throws {
        var q = Queue()
        _ = q.setAutoplay(false)
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.onPlaying()
        for press in 1...2 { XCTAssertEqual(q.next(position: 10), [], "press \(press): nothing follows, the song plays on") }
        XCTAssertEqual(q.onEnded(), [.report(song("a"), .finish), .pause])
        // Autoplay is still looking: one skip, once the song is really left.
        q = Queue()
        let g = try XCTUnwrap(fetchGen(q.playList([song("a")], start: 0, position: 0)))
        _ = q.onPlaying()
        var fx: [QueueEffect] = []
        for _ in 1...3 { fx += q.next(position: 10) }
        fx += q.autoplayArrived(generation: g, tracks: [song("b")])
        XCTAssertEqual(fx.filter { $0 == .report(song("a"), .skip) }.count, 1, "\(fx)")
        XCTAssertEqual(q.current?.videoId, "b")
    }

    func testALateAutoplayAnswerLeavesTheSongYouWentBackTo() throws {
        var q = Queue()
        let g = try XCTUnwrap(fetchGen(q.playList([song("a"), song("b")], start: 1, position: 0)))
        _ = q.next(position: 10)   // waits for Autoplay
        _ = q.prev(position: 1)
        _ = q.next(position: 1)
        XCTAssertEqual(q.current?.videoId, "b")
        let fx = q.autoplayArrived(generation: g, tracks: [song("c")])
        XCTAssertEqual(fx, [])
        XCTAssertEqual(q.current?.videoId, "b")
    }

    func testAutoplayOffStopsAtTheEndAndOnAsksAgain() {
        var q = Queue()
        _ = q.setAutoplay(false)
        let fx = q.playList([song("a")], start: 0, position: 0)
        XCTAssertNil(fetchGen(fx))
        XCTAssertEqual(q.onEnded().last, .pause)
        XCTAssertNotNil(fetchGen(q.setAutoplay(true)))
        XCTAssertTrue(q.autoplay)
    }

    func testClearUpcomingKeepsOnlyWhatPlayed() {
        var q = Queue()
        _ = q.playList(["a", "b", "c"].map(song), start: 1, position: 0)
        q.clearUpcoming()
        XCTAssertEqual(ids(q), ["a", "b"])
        XCTAssertEqual(q.currentIndex, 1)
    }

    func testClearDropsALateAutoplayAnswerFromTheOldList() {
        var q = Queue()
        let gen = fetchGen(q.playList([song("a")], start: 0, position: 0))
        XCTAssertNotNil(gen)
        q.clear()
        XCTAssertNil(q.current)
        XCTAssertEqual(ids(q), [])
        _ = q.playList([song("b")], start: 0, position: 0)
        // Answered for "a"'s list after sign-out and a new list: it must not join "b"'s queue.
        _ = q.autoplayArrived(generation: gen!, tracks: [song("x"), song("y")])
        XCTAssertEqual(ids(q), ["b"])
    }

    // MARK: Repeat (player/core/src/queue.rs `repeat_*`)

    func testRepeatCyclesOffAllOne() {
        XCTAssertEqual(Queue().repeatMode, .off)
        XCTAssertEqual(RepeatMode.off.cycled, .all)
        XCTAssertEqual(RepeatMode.all.cycled, .one)
        XCTAssertEqual(RepeatMode.one.cycled, .off)
        for m in RepeatMode.allCases { XCTAssertEqual(RepeatMode(rawValue: m.rawValue), m) }
    }

    func testRepeatOnePlaysTheSameSongAgainWhenItEnds() {
        var q = Queue()
        _ = q.playList(["a", "b", "c", "d"].map(song), start: 1, position: 0)
        q.setRepeat(.one)
        _ = q.onPlaying()
        let fx = q.onEnded()
        XCTAssertTrue(hasLoad(fx, index: 1, play: true), "\(fx)")
        XCTAssertEqual(q.currentIndex, 1)
        // A new listen; the finished one was reported once.
        XCTAssertTrue(fx.contains { if case .report(_, .finish) = $0 { true } else { false } })
        XCTAssertTrue(q.onPlaying().contains { if case .report(_, .play) = $0 { true } else { false } })
        // Next still moves on.
        XCTAssertTrue(hasLoad(q.next(position: 100), index: 2))
    }

    func testRepeatOneOnTheLastSongReplaysItAndAsksAutoplayForNothing() {
        var q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.autoplayFailed(generation: q.generation)
        q.setRepeat(.one)
        let fx = q.onEnded()
        XCTAssertTrue(hasLoad(fx, index: 0, play: true), "\(fx)")
        XCTAssertNil(fetchGen(fx))
    }

    func testRepeatAllWrapsToTheFirstSongInsteadOfAutoplay() {
        var q = Queue()
        q.setRepeat(.all)
        var fx = q.playList(["a", "b", "c"].map(song), start: 2, position: 0)
        XCTAssertNil(fetchGen(fx), "no Autoplay top-up while looping")
        fx = q.onEnded()
        XCTAssertTrue(hasLoad(fx, index: 0, play: true), "\(fx)")
        XCTAssertNil(fetchGen(fx))
        XCTAssertEqual(q.currentIndex, 0)
        XCTAssertEqual(ids(q), ["a", "b", "c"])
        XCTAssertTrue(hasLoad(q.onEnded(), index: 1))
        _ = q.jump(to: 2, position: 0)
        XCTAssertTrue(hasLoad(q.next(position: 100), index: 0, play: true))
    }

    func testRepeatAllPrevOnTheFirstSongGoesToTheLast() {
        var q = Queue()
        _ = q.playList(["a", "b", "c"].map(song), start: 0, position: 0)
        _ = q.autoplayFailed(generation: q.generation)
        XCTAssertTrue(hasLoad(q.prev(position: 1)!, index: 0), "Off stays on the first")
        q.setRepeat(.all)
        XCTAssertTrue(hasLoad(q.prev(position: 1)!, index: 2, play: true))
        XCTAssertEqual(q.currentIndex, 2)
    }

    func testAutoplayAskedBeforeRepeatAllWasSwitchedOnAddsNothing() {
        var q = Queue()
        let g = fetchGen(q.playList(["a", "b"].map(song), start: 1, position: 0))!
        q.setRepeat(.all)
        var fx = q.autoplayArrived(generation: g, tracks: [song("x"), song("y")])
        XCTAssertEqual(ids(q), ["a", "b"], "the late picks are dropped")
        XCTAssertTrue(fx.isEmpty && !q.isFetching, "\(fx)")
        // Next pressed at the end while the answer was in flight: under All it wraps instead of waiting.
        q = Queue()
        var g2 = fetchGen(q.playList(["a", "b"].map(song), start: 1, position: 0))!
        _ = q.next(position: 1)
        q.setRepeat(.all)
        fx = q.autoplayArrived(generation: g2, tracks: [song("x")])
        XCTAssertEqual(ids(q), ["a", "b"])
        XCTAssertTrue(hasLoad(fx, index: 0, play: true), "\(fx)")
        // A failed answer under All wraps too, rather than pausing.
        q = Queue()
        g2 = fetchGen(q.playList(["a", "b"].map(song), start: 1, position: 0))!
        _ = q.next(position: 1)
        q.setRepeat(.all)
        fx = q.autoplayFailed(generation: g2)
        XCTAssertTrue(hasLoad(fx, index: 0, play: true), "\(fx)")
    }

    func testAutoplayAskedBeforeItWasSwitchedOffAddsNothing() {
        var q = Queue()
        let g = fetchGen(q.playList(["a", "b"].map(song), start: 1, position: 0))!
        _ = q.setAutoplay(false)
        var fx = q.autoplayArrived(generation: g, tracks: [song("x"), song("y")])
        XCTAssertEqual(ids(q), ["a", "b"], "the late picks are dropped")
        XCTAssertTrue(fx.isEmpty && !q.isFetching, "\(fx)")
        XCTAssertEqual(q.onEnded().last, .pause, "the music stops after the queue")
        // Next was pressed at the end while the answer was in flight: nothing follows any more, and this song plays on.
        for failed in [false, true] {
            q = Queue()
            let g2 = fetchGen(q.playList(["a", "b"].map(song), start: 1, position: 0))!
            _ = q.next(position: 1)
            _ = q.setAutoplay(false)
            fx = failed ? q.autoplayFailed(generation: g2) : q.autoplayArrived(generation: g2, tracks: [song("x")])
            XCTAssertEqual(ids(q), ["a", "b"])
            XCTAssertTrue(fx.isEmpty, "\(fx)")
            XCTAssertNotNil(fetchGen(q.setAutoplay(true)), "on again asks again")
        }
    }

    func testRemovingTheLastSongUnderRepeatAllGoesToTheFirst() {
        var q = Queue()
        q.setRepeat(.all)
        _ = q.playList(["a", "b", "c"].map(song), start: 2, position: 0)
        let fx = q.remove(at: 2, playing: true, position: 0)
        XCTAssertEqual(ids(q), ["a", "b"])
        XCTAssertTrue(hasLoad(fx, index: 0, play: true), "\(fx)")
        XCTAssertNil(fetchGen(fx), "All never asks Autoplay")
        XCTAssertEqual(q.currentIndex, 0)
    }

    func testCanSkipForwardIgnoresRepeatOneAndWrapsUnderAll() {
        var q = Queue()
        XCTAssertFalse(q.canSkipForward, "nothing playing")
        _ = q.playList(["a", "b", "c"].map(song), start: 1, position: 0)
        XCTAssertTrue(q.canSkipForward)
        q.setRepeat(.one)
        XCTAssertTrue(q.canSkipForward, "Repeat One replays at the end, but Next still moves on")
        _ = q.jump(to: 2, position: 0)
        XCTAssertFalse(q.canSkipForward, "last song, Repeat One: Next has nowhere to go")
        q.setRepeat(.all)
        XCTAssertTrue(q.canSkipForward, "last song, Repeat All: Next wraps to the first")
        q.setRepeat(.off)
        XCTAssertFalse(q.canSkipForward)
    }

    func testRepeatOffIsTheOldBehaviour() {
        var q = Queue()
        XCTAssertNotNil(fetchGen(q.playList(["a", "b"].map(song), start: 1, position: 0)))
        _ = q.autoplayFailed(generation: q.generation)
        let fx = q.onEnded()
        XCTAssertNotNil(fetchGen(fx), "the end of the queue asks Autoplay: \(fx)")
        XCTAssertEqual(q.currentIndex, 1)
    }

    // MARK: books

    /// A book plays from the same queue, and nothing about it leaves this app but its place.
    func testABookIsNeverReportedWarmedUpOrFollowedByAutoplay() {
        let book = Book(id: "b1", title: "B", duration: 600)
        var q = Queue()
        _ = q.playList([song("a"), song("b")], start: 0, position: 0)
        _ = q.onPlaying()
        let before = q.choice
        // The song that was cut off was skipped, as when another song starts.
        var fx = q.playBook(book, position: 5)
        XCTAssertEqual(fx, [.report(song("a"), .skip), .loadBook(index: 0, play: true)])
        XCTAssertGreaterThan(q.choice, before, "what was asked for before comes too late")
        XCTAssertEqual(q.current?.playID, "b1")
        XCTAssertTrue(q.onPlaying().isEmpty && q.onProgress(position: 599, duration: 600).isEmpty)
        XCTAssertTrue(q.setAutoplay(true).isEmpty, "no Autoplay after a book")
        XCTAssertTrue(q.bookOver().isEmpty, "it waits at its start")
        // What is queued while it plays comes after it, and then Autoplay goes on from that song.
        _ = q.enqueue(song("c"), next: false, position: 0)
        q.keepPlace("b1", BookPlace(at: 90, updated: 1))
        fx = q.next(position: 5)
        XCTAssertTrue(fx.contains { if case .fetchAutoplay("c", ["c"], _) = $0 { true } else { false } }, "\(fx)")
        XCTAssertFalse(fx.contains { if case .report = $0 { true } else { false } }, "leaving a book is no skip: \(fx)")
        // Back to it: from where they were.
        XCTAssertEqual(q.prev(position: 0), [.loadBook(index: 0, play: true)])
        XCTAssertEqual(q.current?.book?.start, 90)
        // Over, it leaves the queue: Repeat All and Previous do not start it again.
        fx = q.bookOver()
        XCTAssertTrue(hasLoad(fx, index: 0, play: true), "\(fx)")
        XCTAssertEqual(ids(q), ["c"])
    }

    /// A song that was playing when a book took over: its end is not told in the book's name.
    func testTheEndOfABookIsNoFinishedSong() {
        var q = Queue()
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.onPlaying()
        _ = q.playBook(Book(id: "b1", title: "B", duration: 600), position: 100)
        XCTAssertFalse((q.onProgress(position: 599, duration: 600) + q.onEnded()).contains { if case .report = $0 { true } else { false } })
        // Nor is leaving it early a skip of it.
        _ = q.playList([song("a")], start: 0, position: 0)
        _ = q.onPlaying()
        _ = q.playBook(Book(id: "b1", title: "B", duration: 600), position: 5)
        XCTAssertFalse(q.playList([song("c")], start: 0, position: 5).contains { if case .report = $0 { true } else { false } })
    }

    /// The first thing they play is a book.
    func testABookThatPlaysFirstIsNotReportedAsPlayed() {
        var q = Queue()
        XCTAssertEqual(q.playBook(Book(id: "b1", title: "B", duration: 600), position: 0), [.loadBook(index: 0, play: true)])
        XCTAssertEqual(q.onPlaying(), [])
    }

    /// An Autoplay answer for the songs that played before does not land behind the book.
    func testSongsAskedForBeforeABookDoNotFollowIt() {
        var q = Queue()
        let g = fetchGen(q.playList([song("a")], start: 0, position: 0))!
        _ = q.playBook(Book(id: "b1", title: "B", duration: 600), position: 0)
        XCTAssertTrue(q.autoplayArrived(generation: g, tracks: [song("x")]).isEmpty)
        XCTAssertEqual(q.tracks.count, 1)
    }

    /// The last line of defence: nothing about a book goes into the listening history, and a book has no field in what is sent.
    func testABookIsNeverSentAsASong() throws {
        let row = Track(book: Book(id: "b1", title: "Secret title", author: "A", duration: 600, files: [BookFile(start: 0, duration: 600)]))
        XCTAssertNil(row.videoId)
        let box = Outbox(store: MemoryOutboxStore(), account: "me")
        for event in PlayEvent.allCases { box.append(row, event) }
        XCTAssertTrue(box.pending.isEmpty)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: Client.encoder.encode(row)) as? [String: Any])
        XCTAssertNil(sent["book"])
    }
}
