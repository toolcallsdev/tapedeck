import Foundation
import XCTest
@testable import TapeDeckKit

/// The player, the sound, the clock and the server around `BookPlaces`. Everything it asks for is done at once, unless a test holds it.
private final class Deck {
    var places = BookPlaces()
    var now = Date(timeIntervalSince1970: 1_800_000_000)

    /// The server: the place it has, and what it answers.
    var at: Double? = 100 { didSet { updated = now } }
    private var updated = Date(timeIntervalSince1970: 1)
    var finished = false
    /// What it says to a question, and to a report, instead of an answer.
    var no: ClientError?
    var refuses: ClientError?
    var asked = 0
    var posts: [Double] = []
    /// Reports and answers on their way while these are held.
    var slow = false, late = false
    /// It takes a report, but the connection drops before it can say so.
    var mute = false
    var reports: [BookReport] = []
    var answers: [(ask: BookAsk, said: Result<Book, ClientError>)] = []

    var waits: [BookWait] = []
    var sounds: [BookSound] = []
    var kept: [BookPlace] = []
    var signedOut = 0
    var isOn = false
    private var position = 0.0
    private var landing = false

    static let off = ClientError.status(502), gone = ClientError.network("The network connection was lost.")

    func book(_ id: String = "b1") -> Book {
        Book(id: id, title: "Alice", author: "Lewis Carroll", duration: 9000, place: at.map { BookPlace(at: $0, finished: finished, updated: updated.timeIntervalSince1970) },
             files: [BookFile(start: 0, duration: 9000)])
    }

    func run(_ effects: [BookEffect]) {
        for effect in effects {
            switch effect {
            case .sound(let sound):
                sounds.append(sound)
                switch sound {
                case .load(_, let at, let play): (position, isOn, landing) = (at, play, true)
                case .seek(let to): (position, landing) = (to, true)
                case .pause: isOn = false
                case .speed: break
                }
            case .tell(let report):
                if slow { reports.append(report) } else { arrive(report) }
            case .ask(let ask):
                asked += 1
                let said: Result<Book, ClientError> = no.map { .failure($0) } ?? .success(book(ask.bookID))
                if late { answers.append((ask, said)) } else { run(places.answered(ask, said, now: now)) }
            case .wait(let wait): waits.append(wait)
            case .kept(_, let place): kept.append(place)
            case .signedOut: signedOut += 1
            }
        }
        if landing, places.book != nil {
            landing = false
            tick()
        }
    }
    private func tick() { run(places.tick(position, now: now).effects) }

    /// The server hears a report. `taken`: false refuses it, whatever it says to others.
    func arrive(_ report: BookReport, taken: Bool? = nil) {
        var error = taken == false ? Self.off : taken == true ? nil : refuses
        if error == nil {
            at = report.at
            posts.append(report.at)
            if mute { error = Self.gone }
        }
        run(places.said(report, error.map { .failure($0) } ?? .success(()), now: now))
    }
    /// What the server said to the question that was asked first comes in.
    func answer() {
        guard !answers.isEmpty else { return XCTFail("nothing was asked") }
        let first = answers.removeFirst()
        run(places.answered(first.ask, first.said, now: now))
    }

    func choose(from: Double? = nil, _ id: String = "b1") {
        let press = places.press(), b = book(id)
        XCTAssertTrue(places.fetched(b, from: from, press: press, now: now))
        open(b)
    }
    /// The queue comes to a book, and it plays.
    func open(_ b: Book) {
        run(places.open(b, play: false, now: now))
        play()
    }
    func play() {
        run(places.resumed(now: now))
        isOn = true
    }
    func pause() {
        isOn = false
        run(places.paused(now: now))
    }
    func song() { run(places.leave(now: now)) }
    func seek(_ s: Double) { run(places.seek(to: s, now: now)) }
    func fail() { run(places.failed(now: now)) }
    func listen(_ seconds: Double) {
        for _ in 0..<Int(seconds * 2) where isOn {
            position += 0.5
            now += 0.5
            tick()
        }
    }
    /// The 20 seconds are over.
    func wait() {
        now += BookPlaces.retryAfter
        let all = waits
        waits = []
        for w in all { run(places.waited(w, now: now)) }
    }

    /// A book that plays, 5 seconds after they came to it at 100.
    static func playing() -> Deck {
        let d = Deck()
        d.choose()
        d.listen(5)
        return d
    }
}

/// When a place is told and when the server is asked: the cases of tests/books.test.cjs (`playBook`, `catchUp`, `keepPlace`,
/// `sendAgain`, `leaveAccount`), and what only an iPhone does.
final class BookPlacesTests: XCTestCase {
    // MARK: Choosing

    func testItStartsWhereTheyStoppedWithoutAskingTwice() {
        let d = Deck()
        d.choose()
        XCTAssertEqual(d.places.at, 100)
        XCTAssertEqual(d.asked, 0)
        XCTAssertEqual(d.posts, [])
        XCTAssertEqual(d.sounds, [.speed(1), .load(file: 0, at: 100, play: false)])
        d.listen(16)
        XCTAssertEqual(d.posts, [115])
        XCTAssertEqual(d.kept.last, BookPlace(at: 115, updated: d.now.timeIntervalSince1970 - 1))
    }

    /// With the queue's own number for a choice, as every other song that has to be asked for.
    func testASongOrAnotherBookChosenWhileABookWasOnItsWayStays() {
        let song = Track(title: "X", videoId: "x"), next = Track(title: "Y", videoId: "y")
        var queue = Queue()
        _ = queue.playList([song, next], start: 0, position: 0)
        let mine = queue.newChoice()
        _ = queue.onEnded()   // a song that ends by itself is nobody's choice
        XCTAssertEqual(queue.current?.videoId, "y")
        XCTAssertEqual(queue.choice, mine)
        _ = queue.playList([song], start: 0, position: 0)
        XCTAssertNotEqual(queue.choice, mine)

        let d = Deck()
        let first = d.places.press(), second = d.places.press()
        XCTAssertFalse(d.places.fetched(d.book(), from: nil, press: first, now: d.now))
        XCTAssertTrue(d.places.fetched(d.book("b2"), from: nil, press: second, now: d.now))
    }

    func testABookStillOnItsWayWhenTheNameChangesDoesNotOpen() {
        let d = Deck()
        let press = d.places.press()
        d.run(d.places.leaveAccount())
        XCTAssertFalse(d.places.fetched(d.book(), from: nil, press: press, now: d.now))
    }

    func testABookWithoutAudioDoesNotOpen() {
        var places = BookPlaces()
        XCTAssertFalse(places.fetched(Book(id: "b1", title: "Alice"), from: nil, press: places.press(), now: .now))
    }

    func testABookOpenedAgainStartsAtThePlaceThatNeverGotThrough() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.seek(150)
        d.song()
        d.choose()
        XCTAssertEqual(d.places.at, 150)
        // One chosen from its page starts at the chapter pressed.
        d.song()
        d.choose(from: 60)
        XCTAssertEqual(d.places.at, 60)
    }

    /// The place that waited is older than the one the server gave: it is not sent when its time comes.
    func testABookOpenedAgainAfterAnotherAppWentOnForgetsThePlaceThatWaited() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.song()
        XCTAssertEqual(d.places.unsent?.at, 105)
        (d.refuses, d.at) = (nil, 5000)
        d.choose()
        XCTAssertEqual(d.places.at, 5000)
        d.wait()
        XCTAssertEqual(d.at, 5000)
        XCTAssertEqual(d.posts, [])
        // Nor does it come back when they started the book over there.
        let e = Deck.playing()
        e.refuses = Deck.off
        e.song()
        (e.refuses, e.at) = (nil, nil)
        e.choose()
        XCTAssertEqual(e.places.at, 0)
    }

    func testAChapterPressedOnAPausedBookWinsOverThePlaceAnotherAppWentOnTo() {
        let d = Deck.playing()
        d.pause()
        d.at = 5000
        d.late = true
        d.play()
        d.seek(60)
        d.late = false
        d.answer()
        XCTAssertEqual(d.places.at, 60)
        XCTAssertEqual(d.at, 60)
    }

    // MARK: Asking first

    func testABookLeftPausedMovesToThePlaceAnotherAppWentOnTo() {
        let d = Deck.playing()
        d.pause()
        d.play()
        XCTAssertEqual(d.places.at, 105)   // that place is ours
        d.pause()
        d.at = 5000
        d.play()
        XCTAssertEqual(d.places.at, 5000)
        d.listen(20)
        XCTAssertGreaterThanOrEqual(d.at!, 5000)
        // One it finished there is no place to go to.
        d.pause()
        (d.at, d.finished) = (9000, true)
        d.play()
        XCTAssertLessThan(d.places.at, 6000)
    }

    func testAJumpMadeWhileTheServerWasAskedWinsOverItsAnswer() {
        let d = Deck.playing()
        d.pause()
        d.at = 5000
        d.late = true
        d.play()
        d.seek(700)
        XCTAssertEqual(d.at, 5000)   // not told before the answer
        d.late = false
        d.answer()
        XCTAssertEqual(d.places.at, 700)
        XCTAssertEqual(d.at, 700)
    }

    func testBackInTheQueueAtABookItGoesOnFromThePlaceAnotherAppWentOnTo() {
        let d = Deck.playing()
        let queued = d.places.book!
        d.song()
        XCTAssertEqual(d.posts, [105])
        d.open(queued)
        XCTAssertEqual(d.places.at, 105)   // where it was left, not where it was first opened
        d.song()
        d.at = 5000
        d.open(queued)
        XCTAssertEqual(d.places.at, 5000)
        d.listen(20)
        XCTAssertGreaterThanOrEqual(d.at!, 5000)
    }

    func testPlayAfterTheSoundBrokeOffAsksForTheNewestPlaceToo() {
        for paused in [true, false] {
            let d = Deck.playing()
            if paused { d.pause() }
            d.fail()
            d.at = 5000
            d.sounds = []
            d.play()
            XCTAssertEqual(d.sounds.first, .load(file: 0, at: 105, play: true))
            XCTAssertFalse(d.places.isBroken)
            d.listen(20)
            XCTAssertGreaterThanOrEqual(d.at!, 5000)
        }
    }

    func testAJumpAfterTheSoundBrokeOffLoadsItAgain() {
        let d = Deck.playing()
        d.fail()
        d.seek(200)
        XCTAssertEqual(d.sounds.last, .load(file: 0, at: 200, play: true))
        XCTAssertFalse(d.places.isBroken)
    }

    func testWhileItIsNotKnownWhetherAnotherAppWentOnNothingIsTold() {
        let d = Deck.playing()
        d.pause()
        (d.at, d.no) = (5000, Deck.off)
        d.play()
        XCTAssertTrue(d.places.isChecking)
        d.listen(20)
        d.run(d.places.background(now: d.now))
        XCTAssertEqual(d.at, 5000)
        d.no = nil
        d.wait()
        XCTAssertEqual(d.places.at, 5000)
        XCTAssertFalse(d.places.isChecking)
    }

    func testASongChosenBeforeThatIsKnownDoesNotTellTheOldPlaceEither() {
        let d = Deck.playing()
        d.pause()
        (d.at, d.no) = (5000, Deck.off)
        d.play()
        d.listen(5)
        d.song()
        XCTAssertEqual(d.places.unsent?.unsure, true)
        d.wait()
        d.no = nil
        d.wait()
        XCTAssertEqual(d.at, 5000)
        XCTAssertNil(d.places.unsent)
    }

    func testAJumpMadeWhileNobodyCanSayIsToldOnceItIsThere() {
        let d = Deck.playing()
        d.pause()
        d.no = Deck.off
        d.play()
        d.seek(700)
        d.wait()
        XCTAssertEqual(d.at, 700)
        d.listen(16)
        XCTAssertGreaterThan(d.at!, 700)
    }

    /// Paused and played again before the answer: the jump made after the first Play counts still.
    func testAJumpIsNotForgottenByTheNextPlay() {
        let d = Deck.playing()
        d.pause()
        (d.at, d.no) = (5000, Deck.off)
        d.play()
        d.seek(700)
        d.pause()
        d.no = nil
        d.play()
        XCTAssertEqual(d.places.at, 700)
        XCTAssertEqual(d.at, 700)
    }

    /// The jump is what they want, also when a song is chosen right after it.
    func testAJumpMadeWhileNobodyCanSayIsToldOnTheWayOutToo() {
        let d = Deck.playing()
        d.pause()
        d.no = Deck.off
        d.play()
        d.seek(700)
        d.song()
        XCTAssertEqual(d.at, 700)
    }

    func test404And409AreAnswers() {
        for error in [ClientError.notFound, .status(409)] {
            let d = Deck.playing()
            d.pause()
            d.no = error
            d.play()
            XCTAssertFalse(d.places.isChecking)
            d.listen(16)
            XCTAssertGreaterThan(d.at!, 115)
        }
    }

    func testPausedAgainBeforeTheAnswerThePlaceIsToldThen() {
        let d = Deck.playing()
        d.pause()
        d.late = true
        d.play()
        d.listen(5)
        d.pause()
        XCTAssertEqual(d.posts, [105])
        d.answer()
        XCTAssertEqual(d.posts, [105, 110])
    }

    // MARK: Reports under way

    func testAReportStillUnderWayDoesNotMakeThePlaceBeforeItLookLikeAnotherApps() {
        let d = Deck.playing()
        d.slow = true
        d.seek(4000)
        d.pause()
        d.play()
        XCTAssertEqual(d.asked, 0)   // it waits for the report
        d.slow = false
        d.arrive(d.reports.removeFirst())
        XCTAssertEqual(d.asked, 1)
        XCTAssertEqual(d.places.at, 4000)
        XCTAssertEqual(d.at, 4000)
    }

    func testAReportThatWentOutWhileTheServerWasAskedMakesItAskAgain() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.pause()   // 105 waits
        d.refuses = nil
        d.late = true
        d.play()
        let before = d.asked
        d.late = false
        d.run(d.places.background(now: d.now))   // 105 arrives while the first question has no answer
        XCTAssertEqual(d.posts, [105])
        d.answer()   // from before that: 100
        XCTAssertEqual(d.asked, before + 2)   // the one before 105 was sent again, and once more
        XCTAssertEqual(d.places.at, 105)
        XCTAssertFalse(d.places.isChecking)
    }

    /// The 20 seconds end while a report is under way: the question waits for it, and is not lost.
    func testAQuestionWhoseTimeComesDuringAReportIsAskedAfterIt() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.pause()   // 105 waits
        d.refuses = nil
        d.no = Deck.off
        d.play()
        let question = d.waits.removeLast()
        d.no = nil
        d.slow = true
        d.run(d.places.background(now: d.now))   // 105 is on its way again
        d.now += BookPlaces.retryAfter
        d.run(d.places.waited(question, now: d.now))
        XCTAssertTrue(d.places.isChecking)
        d.slow = false
        d.arrive(d.reports.removeFirst())
        XCTAssertFalse(d.places.isChecking)
        d.listen(16)
        XCTAssertGreaterThan(d.at!, 115)
    }

    /// Two reports under way while Audiobookshelf wakes up: whichever way they end, the newer place is the one that counts.
    func testTwoPlacesAtOnce() {
        for (first, second, waits) in [(false, false, 550.0), (false, true, nil), (true, false, 550.0)] {
            for olderFirst in [true, false] {
                let d = Deck.playing()
                d.slow = true
                d.seek(320)
                d.seek(550)
                let ends = [(d.reports[0], first), (d.reports[1], second)]
                for (report, taken) in olderFirst ? ends : ends.reversed() { d.arrive(report, taken: taken) }
                XCTAssertEqual(d.places.unsent?.at, waits, "\(first) \(second) \(olderFirst)")
            }
        }
    }

    func testAPlaceSentAgainWaitsForANewerOneUnderWay() {
        for taken in [false, true] {
            let d = Deck.playing()
            d.slow = true
            d.seek(320)
            d.seek(550)
            d.arrive(d.reports[0], taken: false)
            d.wait()
            XCTAssertEqual(d.reports.map(\.at), [320, 550])   // not a third time
            d.arrive(d.reports[1], taken: taken)
            XCTAssertEqual(d.places.unsent?.at, taken ? nil : 550)
        }
    }

    /// They come back to a book at once, and its place is still on its way: the answer to the press is from before it.
    func testABookOpenedAgainWhileItsPlaceIsOnItsWayGoesOnFromHere() {
        for arrivesFirst in [false, true] {
            let d = Deck.playing()
            d.slow = true
            d.seek(4000)
            d.song()
            let press = d.places.press(), old = d.book()
            XCTAssertEqual(old.place?.at, 100)
            d.slow = false
            if arrivesFirst { d.arrive(d.reports.removeFirst()) }
            XCTAssertTrue(d.places.fetched(old, from: nil, press: press, now: d.now))
            d.open(old)
            XCTAssertEqual(d.places.at, 4000)
            if !arrivesFirst { d.arrive(d.reports.removeFirst()) }
            XCTAssertEqual(d.asked, 1)
            XCTAssertEqual(d.places.at, 4000)
            d.listen(16)
            XCTAssertGreaterThan(d.at!, 4000)
        }
    }

    func testAnotherAppsPlaceStillWinsWhenABookIsOpenedAgainDuringAReport() {
        let d = Deck.playing()
        d.slow = true
        d.seek(4000)
        d.song()
        d.choose()
        d.slow = false
        d.arrive(d.reports.removeFirst(), taken: false)
        XCTAssertEqual(d.places.at, 4000)
        d.pause()
        d.at = 5000
        d.play()
        XCTAssertEqual(d.places.at, 5000)
    }

    func testAChapterPressedWhileThePlaceIsOnItsWayPlays() {
        let d = Deck.playing()
        d.slow = true
        d.seek(4000)
        d.song()
        d.choose(from: 60)
        XCTAssertEqual(d.places.at, 60)
        d.slow = false
        d.at = 5000   // also when another app went on
        d.arrive(d.reports.removeFirst(), taken: false)
        XCTAssertEqual(d.places.at, 60)
        d.listen(16)
        XCTAssertEqual(d.at, 75)
    }

    /// The place that waited went out between the press and its answer.
    func testABookOpenedAgainWhileItsPlaceIsSentAgainGoesOnFromHere() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.seek(4000)
        d.song()
        d.refuses = nil
        let press = d.places.press(), old = d.book()
        d.wait()
        XCTAssertEqual(d.at, 4000)
        XCTAssertTrue(d.places.fetched(old, from: nil, press: press, now: d.now))
        d.open(old)
        XCTAssertEqual(d.places.at, 4000)
    }

    // MARK: Places the server did not take

    /// Into a tunnel: the server took 115, but its answer was lost, and the sound went on from what was loaded.
    private func inATunnel() -> Deck {
        let d = Deck.playing()
        d.mute = true
        d.listen(11)
        XCTAssertEqual(d.at, 115)
        (d.mute, d.refuses, d.no) = (false, Deck.gone, Deck.gone)
        d.listen(200)
        XCTAssertEqual(d.at, 115)
        return d
    }

    func testAPlaceTheServerTookWithoutAnAnswerIsNotAnotherApps() {
        // Paused, and played again with the connection back.
        var d = inATunnel()
        d.pause()
        (d.refuses, d.no) = (nil, nil)
        d.play()
        XCTAssertGreaterThan(d.places.at, 300)
        d.listen(16)
        XCTAssertGreaterThan(d.at!, 300)
        // The place that waits is sent again.
        d = inATunnel()
        d.song()
        (d.refuses, d.no) = (nil, nil)
        d.wait()
        XCTAssertGreaterThan(d.at!, 300)
        // Chosen from its page.
        d = inATunnel()
        d.song()
        (d.refuses, d.no) = (nil, nil)
        d.choose()
        XCTAssertGreaterThan(d.places.at, 300)
    }

    /// Some place told in vain is near every second heard in the tunnel, so the second alone does not say whose it is.
    func testAnotherAppsPlaceNearOneToldInVainIsStillItsOwn() {
        for later in [600.0, 86_400] {
            let d = inATunnel()
            d.pause()
            (d.refuses, d.no) = (nil, nil)
            d.now += later
            d.at = 190
            d.play()
            XCTAssertEqual(d.places.at, 190)
        }
        // Nor does one from before the last place the server took count.
        let d = Deck.playing()
        d.mute = true
        d.seek(200)
        d.mute = false
        d.seek(300)
        d.pause()
        d.at = 200
        d.play()
        XCTAssertEqual(d.places.at, 200)
    }

    func testAnotherAppsNewerPlaceShowsWhenTheOneThatWaitsGivesWay() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.song()
        XCTAssertEqual(d.kept.last?.at, 105)
        (d.refuses, d.at) = (nil, 5000)
        d.wait()
        XCTAssertEqual(d.kept.last?.at, 5000)
    }

    func testAPlaceTheServerDidNotTakeIsSentAgainUnlessAnotherAppWentOnSince() {
        for (there, sent) in [(100.0, [105.0]), (180, [])] {
            let d = Deck.playing()
            d.refuses = Deck.off
            d.pause()
            XCTAssertEqual(d.places.unsent?.at, 105)
            (d.refuses, d.at) = (nil, there)
            d.wait()
            XCTAssertEqual(d.posts, sent)
            XCTAssertNil(d.places.unsent)
        }
    }

    func testANewerPlaceTakesTheListeningOfTheOneThatFailedWithIt() {
        let d = Deck()
        d.choose()
        d.refuses = Deck.off
        d.listen(16)
        XCTAssertEqual(d.places.unsent?.listened, 15)
        (d.refuses, d.slow) = (nil, true)
        d.listen(15)
        XCTAssertEqual(d.reports.map(\.at), [130])
        XCTAssertEqual(d.reports.map(\.listened), [30])
        XCTAssertNil(d.places.unsent)
    }

    func testAPlaceIsNotSentAgainWhileItIsNotKnownWhetherAnotherAppWentOn() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.pause()
        (d.at, d.refuses, d.no) = (5000, nil, Deck.off)
        d.wait()
        XCTAssertEqual(d.at, 5000)
        XCTAssertEqual(d.places.unsent?.at, 105)
        d.no = nil
        d.wait()
        XCTAssertEqual(d.at, 5000)
        XCTAssertNil(d.places.unsent)
    }

    func testAPlaceInABookThatIsGoneIsForgotten() {
        let d = Deck.playing()
        d.refuses = .notFound
        d.pause()
        XCTAssertNil(d.places.unsent)
        XCTAssertEqual(d.waits, [])
    }

    func testThatAudiobookshelfSignedThemOutIsSaidOnce() {
        let d = Deck.playing()
        d.refuses = .status(409)
        d.listen(40)
        XCTAssertEqual(d.signedOut, 1)
        XCTAssertNotNil(d.places.unsent)
    }

    func testAfterTheServerWasAwayItGoesOnFromTheNewestPlace() {
        for newer in [nil, 5000.0] {
            let d = Deck.playing()
            d.refuses = Deck.off
            d.listen(8)
            d.fail()
            d.refuses = nil
            if let newer { d.at = newer }
            d.play()
            XCTAssertEqual(d.places.at, newer ?? 113)
            d.listen(20)
            XCTAssertGreaterThanOrEqual(d.at!, newer ?? 113)
        }
    }

    /// No connection, and the sound goes on by itself when it is back: nobody pressed Play.
    func testASoundThatStoodStillForLongAsksAsWell() {
        let d = Deck.playing()
        d.now += 600
        d.at = 5000
        d.listen(1)
        XCTAssertEqual(d.places.at, 5000, accuracy: 1)
        d.listen(20)
        XCTAssertGreaterThanOrEqual(d.at!, 5000)
        XCTAssertEqual(d.asked, 1)
        // Unless they jumped meanwhile: the sound was a long time coming, and that is where they want to be.
        d.at = 8000
        d.run(d.places.seek(to: 300, now: d.now).filter { $0 != .sound(.seek(300)) })
        d.now += 600
        d.run([.sound(.seek(300))])
        XCTAssertEqual(d.at, 300)
        XCTAssertEqual(d.asked, 1)
    }

    /// iOS had suspended the app between the question and its answer.
    func testAnAnswerThatComesMuchTooLateIsNone() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.pause()
        (d.refuses, d.late) = (nil, true)
        d.run(d.places.background(now: d.now))
        d.now += 3600
        d.at = 5000   // another app went on after the answer was given
        d.late = false
        d.answer()
        XCTAssertEqual(d.at, 5000)
        d.wait()
        XCTAssertEqual(d.at, 5000)
        XCTAssertNil(d.places.unsent)
    }

    // MARK: The end

    func testABookThatEndsBeforeThatIsKnownIsFinishedUnlessAnotherAppWentOn() {
        for newer in [nil, 5000.0] {
            let d = Deck.playing()
            d.seek(8990)
            d.pause()
            d.no = Deck.off
            if let newer { d.at = newer }
            d.play()
            d.listen(5)
            d.isOn = false
            let (effects, end) = d.places.ended(now: d.now)
            d.run(effects)
            XCTAssertEqual(end, .over)
            d.no = nil
            d.wait()
            d.wait()
            XCTAssertEqual(d.at, newer ?? 9000)
        }
    }

    func testTheEndIsToldAndItWaitsAtItsStart() {
        let d = Deck.playing()
        d.seek(8995)
        d.listen(4)
        d.run(d.places.ended(now: d.now).effects)
        XCTAssertEqual(d.at, 9000)
        XCTAssertEqual(d.kept.last?.finished, true)
        XCTAssertEqual(d.places.at, 0)
        XCTAssertFalse(d.places.isPlaying)
        d.song()
        XCTAssertEqual(d.posts.last, 9000)
    }

    // MARK: On the way out

    func testInTheBackgroundWhatWasNotToldIsTold() {
        let d = Deck.playing()
        d.run(d.places.background(now: d.now))
        XCTAssertEqual(d.posts, [105])
        d.run(d.places.background(now: d.now))
        XCTAssertEqual(d.posts, [105])   // once
        // A place that waits is asked about first.
        d.refuses = Deck.off
        d.listen(5)
        d.pause()
        d.refuses = nil
        for (there, sent) in [(5000.0, [105.0]), (105, [105, 110])] {
            let e = d.places
            d.at = there
            d.run(d.places.background(now: d.now))
            XCTAssertEqual(d.posts, sent)
            if there == 5000 { d.places = e }
        }
    }

    func testAPlaceNobodyCouldCheckIsNotSentOnTheWayOut() {
        let d = Deck.playing()
        d.refuses = Deck.off
        d.pause()
        (d.at, d.refuses, d.no) = (5000, nil, Deck.off)
        d.wait()
        d.run(d.places.background(now: d.now))
        XCTAssertEqual(d.at, 5000)
        XCTAssertEqual(d.places.signOut(now: d.now), [])
    }

    func testSigningOutSendsTheLastPlaces() {
        // The one in the open book, with the listening that waits for the same book.
        var d = Deck.playing()
        d.refuses = Deck.off
        d.listen(10)
        d.listen(5)
        let last = d.places.signOut(now: d.now)
        XCTAssertEqual(last.map(\.at), [120])
        XCTAssertEqual(last.map(\.listened), [20])
        XCTAssertNil(d.places.book)
        XCTAssertNil(d.places.unsent)
        // One that waits, of a book that gave way to a song.
        d = Deck.playing()
        d.refuses = Deck.off
        d.song()
        XCTAssertEqual(d.places.signOut(now: d.now).map(\.at), [105])
        XCTAssertEqual(d.places.signOut(now: d.now), [])
        // Not while it is not known whether another app went on, neither the open one's nor the one that waits for it.
        for listened in [0.0, 5] {
            d = Deck.playing()
            d.refuses = Deck.off
            d.pause()
            d.no = Deck.off
            d.play()
            d.listen(listened)
            XCTAssertEqual(d.places.signOut(now: d.now), [], "\(listened)")
        }
    }

    // MARK: Another name

    func testAnotherNameDoesNotGetThePlaceInABookLeftOpen() {
        let d = Deck.playing()
        d.at = 7000
        d.run(d.places.leaveAccount())
        XCTAssertEqual(d.sounds.suffix(2), [.pause, .speed(1)])
        d.isOn = true
        d.listen(20)
        d.wait()
        XCTAssertEqual(d.at, 7000)
        XCTAssertNil(d.places.book)
        // Nor does the first one's place in it say where the second one starts.
        d.sounds = []
        d.open(d.book())
        XCTAssertEqual(d.sounds, [.speed(1), .load(file: 0, at: 7000, play: false)])
    }

    func testAReportTheFirstNamesAudiobookshelfRefusesLateDoesNotWaitForTheSecond() {
        let d = Deck.playing()
        d.slow = true
        d.pause()
        d.run(d.places.leaveAccount())
        d.arrive(d.reports.removeFirst(), taken: false)
        XCTAssertNil(d.places.unsent)
        XCTAssertEqual(d.waits, [])
    }

    func testAnAnswerForTheFirstNameMovesNothing() {
        let d = Deck.playing()
        d.pause()
        d.late = true
        d.at = 5000
        d.play()
        d.run(d.places.leaveAccount())
        d.late = false
        d.at = 10
        d.choose()
        d.answer()
        XCTAssertEqual(d.places.at, 10)
    }

    // MARK: Words

    func testWhatStandsUnderTheTitleAndWhatTheSleepTimerWaitsFor() {
        var places = BookPlaces()
        XCTAssertEqual([places.unit, places.line], ["song", ""])
        var book = Book(id: "b1", title: "Alice", author: "Lewis Carroll", duration: 100, files: [BookFile(start: 0, duration: 100)])
        _ = places.open(book, play: true, now: .now)
        XCTAssertEqual([places.unit, places.line], ["book", "Lewis Carroll"])
        book.show = ShowName(id: "s", title: "S")
        _ = places.open(book, play: true, now: .now)
        XCTAssertEqual(places.unit, "episode")
        book.chapters = [BookChapter(title: "Down", start: 0, end: 100)]
        _ = places.open(book, play: true, now: .now)
        XCTAssertEqual([places.unit, places.line], ["chapter", "Down · Lewis Carroll"])
    }
}
