import XCTest
@testable import TapeDeckKit

/// How a book plays: the cases of tests/books.test.cjs (`createBooks`) and `player/core/src/books.rs`, with a sound that does what
/// the app's does.
final class BookTimelineTests: XCTestCase {
    private static let book = Book(
        id: "b1", title: "Alice", duration: 250,
        chapters: [BookChapter(title: "One", start: 0, end: 60), BookChapter(title: "Two", start: 60, end: 100),
                   BookChapter(title: "Three", start: 100, end: 135), BookChapter(title: "Four", start: 135, end: 250)],
        files: [BookFile(start: 0, duration: 60), BookFile(start: 60, duration: 75), BookFile(start: 135, duration: 115)])

    private struct Rig {
        struct Saved: Equatable { let at: Double, listened: Double }

        var books = BookTimeline()
        var book: Book
        var saved: [Saved] = []
        var paused = true
        var position = 0.0
        var rate = 1.0
        var file = 9
        var stop = false
        var end: BookEnd?

        /// Opened at `at`, and playing.
        init(at: Double, book: Book = BookTimelineTests.book) {
            self.book = book
            run(books.open(book, at: at, play: true))
            tell()
        }

        mutating func run(_ steps: [BookStep]) {
            for step in steps {
                switch step {
                case .sound(.load(let file, let at, let play)): (self.file, position, paused) = (file, at, !play)
                case .sound(.seek(let to)): position = to
                case .sound(.speed(let r)): rate = r
                case .sound(.pause): paused = true
                case .save(let at, let listened): saved.append(Saved(at: (at * 10).rounded() / 10, listened: listened))
                }
            }
        }
        mutating func tell() {
            let (steps, stopped) = books.tick(position, stop: stop)
            run(steps)
            if stopped { stop = false }
        }
        mutating func pause() {
            paused = true
            run(books.paused())
        }
        mutating func seek(_ s: Double) {
            run(books.seek(s, playing: !paused, broken: false))
            tell()
        }
        /// Plays on for `s` seconds of the book, told four times a second, and the end of a file at its end.
        mutating func playOn(_ s: Double) {
            for _ in 0..<Int(s * 4) where !paused {
                position += 0.25
                if position >= book.files[file].duration {
                    position = book.files[file].duration
                    tell()
                    let (steps, end) = books.ended(stop: stop)
                    if end == .stopped { stop = false }
                    self.end = end
                    run(steps)
                }
                tell()
            }
        }
        var chapter: String? { books.chapter?.title }
    }
    private typealias Saved = Rig.Saved

    func testItStartsWhereTheyStoppedInTheRightFile() {
        let r = Rig(at: 110)
        XCTAssertEqual([Double(r.file), r.position, r.books.at], [1, 50, 110])
        XCTAssertEqual(r.chapter, "Three")
        XCTAssertEqual(r.saved, [])
    }

    func testUntilTheSoundIsThereThePlaceIsTheOneAskedForAndNothingIsTold() {
        var r = Rig(at: 0)
        r.run(r.books.open(r.book, at: 110, play: false))
        r.position = 0   // still loading
        r.tell()
        r.pause()
        XCTAssertEqual(r.books.at, 110)
        XCTAssertEqual(r.saved, [])
        // A jump in the same file: the old place still sounds for a moment.
        r = Rig(at: 10)
        r.run(r.books.seek(50, playing: true, broken: false))
        for old in [10.25, 10.5] {
            r.position = old
            r.tell()
        }
        XCTAssertEqual(r.books.at, 50)
        XCTAssertEqual(r.saved, [])
        r.pause()   // it is told when it is there
        XCTAssertEqual(r.saved, [])
        r.position = 49.98   // the nearest packet
        r.tell()
        XCTAssertEqual(r.books.at, 50)
        XCTAssertEqual(r.saved, [Saved(at: 50, listened: 0)])
    }

    func testASoundThatNeverArrivesIsBelievedInTheEnd() {
        var r = Rig(at: 10)
        r.run(r.books.seek(50, playing: true, broken: false))
        r.position = 10
        r.playOn(11)
        XCTAssertEqual(r.books.at, 21, accuracy: 1)
    }

    func testThePlaceIsToldEvery15SecondsOfListeningAndWhenItIsPaused() {
        var r = Rig(at: 0)
        r.playOn(32)
        XCTAssertEqual(r.saved, [Saved(at: 15, listened: 15), Saved(at: 30, listened: 15)])
        r.pause()
        XCTAssertEqual(r.saved.last, Saved(at: 32, listened: 2))
    }

    func testAtDoubleSpeedItCountsTheTimeThatWentBy() {
        var r = Rig(at: 0)
        r.run(r.books.setSpeed(2))
        r.playOn(30)
        XCTAssertEqual(r.saved, [Saved(at: 30, listened: 15)])
    }

    func testTheNextFileFollowsByItselfAtTheChosenSpeed() {
        var r = Rig(at: 55)
        r.run(r.books.setSpeed(1.5))
        r.playOn(10)
        XCTAssertEqual([Double(r.file), r.books.at.rounded(), r.rate], [1, 65, 1.5])
        XCTAssertEqual(r.chapter, "Two")
        XCTAssertFalse(r.paused)
        XCTAssertEqual(r.end, .more)
    }

    func testAJumpLandsInTheRightFileAndIsNotCountedAsListening() {
        var r = Rig(at: 10)
        r.seek(200)
        XCTAssertEqual([Double(r.file), r.position], [2, 65])
        XCTAssertEqual(r.chapter, "Four")
        XCTAssertFalse(r.paused)
        XCTAssertEqual(r.saved, [Saved(at: 200, listened: 0)])
        r.seek(-5)
        XCTAssertEqual(r.books.at, 0)
        r.seek(9999)
        XCTAssertEqual(r.books.at, 249)   // never past the end
    }

    func testAJumpWhilePausedStaysPaused() {
        var r = Rig(at: 10)
        r.pause()
        r.seek(200)
        XCTAssertEqual(r.file, 2)
        XCTAssertTrue(r.paused)
    }

    func testStoppingAtTheEndOfAChapterWorksInsideAFileAndAtTheEndOfOne() {
        var inside = Rig(at: 95)
        inside.stop = true
        inside.playOn(20)
        XCTAssertEqual(inside.books.at.rounded(), 100)
        XCTAssertTrue(inside.paused)
        XCTAssertFalse(inside.stop)
        XCTAssertEqual(inside.chapter, "Three")
        XCTAssertEqual(inside.saved.last?.at, 100)
        var edge = Rig(at: 130)
        edge.stop = true
        edge.playOn(20)
        XCTAssertEqual([edge.books.at, Double(edge.file)], [135, 2])
        XCTAssertTrue(edge.paused)
        XCTAssertEqual(edge.chapter, "Four")
        XCTAssertEqual(edge.end, .stopped)
        XCTAssertEqual(edge.saved.last?.at, 135)
    }

    func testAJumpOverTheEndOfAChapterDoesNotCountAsItsEnd() {
        var r = Rig(at: 95)
        r.stop = true
        r.seek(105)
        r.playOn(5)
        XCTAssertFalse(r.paused)
        XCTAssertTrue(r.stop)
        // Nor does the sound leaping over it by itself, and what it left out was not listened to.
        r = Rig(at: 95)
        r.stop = true
        (r.file, r.position) = (1, 70)
        r.tell()
        r.pause()
        XCTAssertTrue(r.stop)
        XCTAssertEqual(r.saved, [Saved(at: 130, listened: 0)])
    }

    func testTheEndOfTheBookIsToldAndItIsReadyToStartOverWithoutLosingThat() {
        var r = Rig(at: 245)
        r.playOn(20)
        XCTAssertEqual(r.end, .over)
        XCTAssertTrue(r.paused)
        XCTAssertEqual([Double(r.file), r.books.at], [0, 0])
        XCTAssertEqual(r.saved.last?.at, 250)
        let n = r.saved.count
        r.run(r.books.leave())
        XCTAssertEqual(r.saved.count, n)   // not told as second 0
    }

    func testLeavingForASongTellsThePlaceAndGivesTheSongItsOwnSpeed() {
        var r = Rig(at: 10)
        r.run(r.books.setSpeed(2))
        r.playOn(4)
        r.run(r.books.leave())
        XCTAssertEqual(r.saved, [Saved(at: 14, listened: 2)])
        XCTAssertNil(r.books.book)
        XCTAssertEqual(r.rate, 1)
        r.playOn(10)
        XCTAssertEqual(r.saved.count, 1)
        XCTAssertEqual(r.books.rate, 2)   // the next book has it again
    }

    func testABookWithoutChaptersPlays() {
        var r = Rig(at: 0, book: { var b = Self.book; b.chapters = []; return b }())
        r.playOn(70)
        XCTAssertNil(r.chapter)
        XCTAssertEqual([Double(r.file), r.books.at.rounded()], [1, 70])
    }

    func testASoundThatBrokeGoesOnFromTheSameSecond() {
        var r = Rig(at: 100)
        r.playOn(12.5)
        XCTAssertEqual(r.books.again(play: true), [.sound(.load(file: 1, at: 52.5, play: true))])
        XCTAssertEqual(r.books.at, 112.5)
    }

    func testAfterTheSoundBrokeOffAJumpInsideTheSameFileLoadsItAgain() {
        var r = Rig(at: 10)
        XCTAssertEqual(r.books.seek(20, playing: true, broken: true), [.sound(.load(file: 0, at: 20, play: true))])
        // And one to a part that never comes is told all the same.
        _ = r.books.seek(200, playing: true, broken: false)
        XCTAssertEqual(r.books.flush(), [.save(at: 200, listened: 0)])
    }

    func testWhileTheNewerPlaceIsAskedForTheOldOneIsNotTold() {
        var r = Rig(at: 10)
        r.books.hold(true)
        r.playOn(5)
        r.pause()
        XCTAssertEqual(r.saved, [])
        r.books.hold(false)
        r.run(r.books.flush())
        XCTAssertEqual(r.saved, [Saved(at: 15, listened: 5)])
    }
}
