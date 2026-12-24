import Foundation
import XCTest
@testable import TapeDeckKit

/// The shapes of docs/api.md, "Audiobooks and podcasts", their words, and the calls (`player/core/src/books.rs` and `client.rs`).
final class BooksTests: XCTestCase {
    private var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://nas:4540", token: "se&cret", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    private func sent() throws -> (method: String?, path: String?, body: NSDictionary?) {
        let r = try XCTUnwrap(StubProtocol.seen.last)
        return (r.httpMethod, r.url?.path, try r.httpBody.map { try XCTUnwrap(JSONSerialization.jsonObject(with: $0) as? NSDictionary) })
    }

    private func decode<T: Decodable>(_ json: String, as: T.Type) throws -> T { try Client.decoder.decode(T.self, from: Data(json.utf8)) }

    // MARK: Shapes

    func testABookWithItsChaptersAndFiles() throws {
        let b = try decode(#"""
        {"id":"b1","title":"Alice","author":"Lewis Carroll","narrator":null,"series":null,"show":null,"published":null,"duration":250,
         "cover":"/api/books/b1/cover?v=17","place":{"at":110.5,"finished":false,"updated":1796601600.25},"description":"Down.","year":"1865",
         "chapters":[{"title":"One","start":0,"end":60.5}],"files":[{"start":0,"duration":60.5},{"start":60.5,"duration":189.5}]}
        """#, as: Book.self)
        XCTAssertEqual(b.place, BookPlace(at: 110.5, updated: 1_796_601_600.25))
        XCTAssertEqual(b.chapters, [BookChapter(title: "One", start: 0, end: 60.5)])
        XCTAssertEqual(b.files.map(\.start), [0, 60.5])
        XCTAssertEqual([b.year, b.author], ["1865", "Lewis Carroll"])
    }

    func testTheShelvesAndTheAccount() throws {
        let s = try decode(#"""
        {"state":"on","books":[{"id":"b1","title":"Alice","duration":250,"cover":null,"place":null}],"podcasts":[{"id":"s","title":"S","author":null,"cover":null}],
         "episodes":[{"id":"s.e","title":"E","author":"S","show":{"id":"s","title":"S"},"published":1796601600.0,"duration":75.02,"place":{"at":5,"finished":false,"updated":2.5}}]}
        """#, as: BookShelves.self)
        XCTAssertEqual([s.books[0].title, s.podcasts[0].title, s.episodes[0].show?.title], ["Alice", "S", "S"])
        XCTAssertTrue(s.books[0].files.isEmpty)
        XCTAssertEqual(try decode(#"{"state":"expired","books":[],"podcasts":[],"episodes":[]}"#, as: BookShelves.self).state, .expired)
        let a = try decode(#"{"state":"off","username":null,"ready":true,"can_choose":true,"url":"http://10.0.0.2:13378"}"#, as: BookAccount.self)
        XCTAssertEqual(a, BookAccount(state: .off, ready: true, canChoose: true, url: "http://10.0.0.2:13378"))
        // Signing in again under the same name goes on with the same book.
        XCTAssertFalse(BookAccount(state: .on, username: "sara").isAnother(than: BookAccount(state: .expired, username: "sara")))
        XCTAssertTrue(BookAccount(state: .on, username: "ali").isAnother(than: BookAccount(state: .on, username: "sara")))
        XCTAssertTrue(BookAccount(state: .on, username: "sara", url: "http://b").isAnother(than: BookAccount(state: .on, username: "sara", url: "http://a")))
    }

    func testTimesAndFactsReadAsInTheWebPlayer() {
        XCTAssertEqual([67.9, -1, 3729].map(BookText.clock), ["1:07", "0:00", "1:02:09"])
        XCTAssertEqual([10, 3600, 11_100].map(BookText.hours), ["1 min", "1 hr", "3 hr 5 min"])
        let at = { (s: Double, done: Bool) in Book(id: "b", title: "B", duration: 600, place: BookPlace(at: s, finished: done)) }
        XCTAssertEqual([at(300, false).facts, at(600, true).facts, Book(id: "b", title: "B", duration: 250).facts], ["5 min left", "Finished", "4 min"])
        XCTAssertEqual([at(300, false).start, at(600, true).start], [300, 0])
    }

    func testAShowGoesOnWithWhatTheyAreInTheMiddleOf() {
        let going = BookPlace(at: 5, updated: 2.5), done = BookPlace(at: 75, finished: true, updated: 9)
        let show = { (places: [BookPlace?]) in
            Podcast(id: "s", title: "S", episodes: zip(["c", "b", "a"], places).map { Book(id: $0, title: $0, duration: 75, place: $1) })
        }
        XCTAssertEqual(show([nil, going, nil]).next?.id, "b")
        XCTAssertEqual(show([done, nil, going]).next?.id, "a")
        XCTAssertEqual(show([done, nil, nil]).next?.id, "b")
        XCTAssertEqual(show([done, done, done]).next?.id, "c")
        XCTAssertNil(show([]).next)
        let all = BookShelves(books: [Book(id: "x", title: "X", place: BookPlace(at: 1, updated: 3))], episodes: show([going, nil, nil]).episodes)
        XCTAssertEqual(all.going.map(\.id), ["x", "c"])
    }

    func testAPlaceShowsAtOnceAndAnEpisodeBegunHereIsOnTheShelf() {
        var s = BookShelves(books: [Book(id: "b1", title: "Alice")])
        s.keep(BookPlace(at: 5), in: s.books[0])
        XCTAssertEqual(s.books[0].place?.at, 5)
        let episode = Book(id: "s.e", title: "E", show: ShowName(id: "s", title: "S"))
        s.keep(BookPlace(at: 5), in: episode)
        s.keep(BookPlace(at: 9), in: episode)
        XCTAssertEqual(s.episodes.map(\.place?.at), [9])
        s.keep(BookPlace(at: 5), in: Book(id: "gone", title: "Gone"))   // a book that is not on the shelf any more stays off it
        XCTAssertEqual(s.books.count, 1)
    }

    /// A page stays open while a book is heard on: it shows the newest place, its own or a later one.
    func testAPageThatStaysOpenShowsTheNewestPlaces() {
        let place = { (at: Double, updated: Double) in BookPlace(at: at, updated: updated) }
        let book = Book(id: "b1", title: "Alice", duration: 6000, place: place(100, 10))
        var newest = BookMarks()
        XCTAssertEqual(newest.on(book), book)
        newest.keep(place(3000, 20), in: book)
        XCTAssertEqual(newest.on(book).facts, "50 min left")
        XCTAssertEqual(newest.on(Book(id: "b2", title: "B")).place, nil)
        // A page loaded after another app went on.
        XCTAssertEqual(newest.on(Book(id: "b1", title: "Alice", duration: 6000, place: place(200, 30))).start, 200)
        // Your Library was loaded again: from before what was heard here, then from after another app went on.
        newest.learn(BookShelves(books: [Book(id: "b1", title: "Alice", place: place(100, 10))]))
        XCTAssertEqual(newest.on(book).start, 3000)
        newest.learn(BookShelves(books: [Book(id: "b1", title: "Alice", place: place(4000, 40))]))
        XCTAssertEqual(newest.on(book).start, 4000)
    }

    func testAnOpenShowGoesOnWithTheEpisodeHeardLast() {
        let names = ["c", "b", "a"].map { Book(id: "s.\($0)", title: $0, show: ShowName(id: "s", title: "S"), duration: 75) }
        let show = Podcast(id: "s", title: "S", episodes: names)
        var newest = BookMarks()
        XCTAssertEqual(newest.on(show).next?.title, "c")
        newest.keep(BookPlace(at: 30, updated: 5), in: names[2])
        XCTAssertEqual(newest.on(show).next?.title, "a")
        // Finished: not from its start again.
        newest.keep(BookPlace(at: 75, finished: true, updated: 6), in: names[2])
        newest.keep(BookPlace(at: 75, finished: true, updated: 7), in: names[0])
        XCTAssertEqual(newest.on(show).next?.title, "b")
    }

    /// The row in Now Playing's list, of a book without an author.
    func testABookIsNoSongInARow() {
        XCTAssertEqual(Track(book: Book(id: "b", title: "B")).rowSubtitle, "Audiobook")
        XCTAssertEqual(Track(book: Book(id: "s.e", title: "E", show: ShowName(id: "s", title: "S"))).rowSubtitle, "Episode")
        XCTAssertEqual(Track(book: Book(id: "b", title: "B", author: "Lewis Carroll")).rowSubtitle, "Lewis Carroll")
        XCTAssertEqual(Track(title: "X", videoId: "x").rowSubtitle, "Song")
    }

    // MARK: Calls

    func testConnectingSendsThePasswordOnceAndTheAddressOnlyWhenChosen() async throws {
        StubProtocol.answer = (200, #"{"state":"on","username":"sara","ready":true,"can_choose":false,"url":null}"#)
        let a = try await client.connectBooks(url: nil, username: "sara", password: "pw")
        XCTAssertEqual(a.state, .on)
        var r = try sent()
        XCTAssertEqual([r.method, r.path], ["PUT", "/api/audiobookshelf"])
        XCTAssertEqual(r.body, ["username": "sara", "password": "pw"])
        _ = try await client.connectBooks(url: "http://10.0.0.2:13378", username: "sara", password: "pw")
        r = try sent()
        XCTAssertEqual(r.body?["url"] as? String, "http://10.0.0.2:13378")
        _ = try await client.disconnectBooks()
        r = try sent()
        XCTAssertEqual([r.method, r.path], ["DELETE", "/api/audiobookshelf"])
    }

    func testARefusedConnectionShowsTheServersWords() async {
        for status in [400, 403, 409] {
            StubProtocol.answer = (status, #"{"error":"Audiobookshelf says that username or password is wrong"}"#)
            do { _ = try await client.connectBooks(url: nil, username: "sara", password: "no"); XCTFail("signed in") }
            catch { XCTAssertEqual(error, .rejected("Audiobookshelf says that username or password is wrong")) }
        }
    }

    /// The rules of the place go by the status, so these refusals keep it.
    func testABookThatDoesNotComeSaysWhy() async {
        for (status, error, words) in [(409, ClientError.status(409), "Sign in to Audiobookshelf again: Account, then System"),
                                       (502, .status(502), "Audiobookshelf did not answer. Check that it is running"),
                                       (404, .notFound, "That is not in Audiobookshelf any more")] {
            StubProtocol.answer = (status, #"{"error":"x"}"#)
            do { _ = try await client.book("b1"); XCTFail("came") }
            catch let said { XCTAssertEqual(said, error) }
            XCTAssertEqual(error.aboutBooks, words)
        }
    }

    func testThePlaceIsSentInTenths() async throws {
        var places = BookPlaces()
        let book = Book(id: "s-1.e_2", title: "E", duration: 250, files: [BookFile(start: 0, duration: 250)])
        XCTAssertTrue(places.fetched(book, from: 100, press: places.press(), now: .now))
        _ = places.open(book, play: true, now: .now)
        _ = places.tick(100, now: .now)
        _ = places.tick(103.456, now: .now)
        guard case .tell(let report)? = places.background(now: .now).last else { return XCTFail("nothing told") }
        StubProtocol.answer = (200, #"{"ok":true}"#)
        try await client.keepPlace(report)
        let r = try sent()
        XCTAssertEqual([r.method, r.path], ["POST", "/api/books/s-1.e_2/place"])
        XCTAssertEqual(r.body, ["at": 103.5, "listened": 3.5])
        // On the way out it may not hold up what comes after it.
        try await client.keepPlace(report, timeout: 5)
        XCTAssertEqual(StubProtocol.seen.map(\.timeoutInterval), [45, 5])
    }

    func testABooksSoundIsOnThisServer() {
        XCTAssertEqual(client.bookAudioURL("a-1.b_2", file: 3).absoluteString, "http://nas:4540/api/books/a-1.b_2/audio/3?t=se%26cret")
        XCTAssertEqual(client.bookAudioURL("../../x", file: 0).absoluteString, "http://nas:4540/api/books/x/audio/0?t=se%26cret")
        XCTAssertEqual(client.with(token: nil).bookAudioURL("a", file: 0).absoluteString, "http://nas:4540/api/books/a/audio/0")
    }

    /// A cover is a string another person can send (a shared playlist): none of these may take the token elsewhere.
    func testCoversNeverTakeTheTokenToAnotherAddress() {
        XCTAssertEqual(client.coverURL("/api/books/3e70-cf.4/cover?v=17", px: 96).absoluteString,
                       "http://nas:4540/api/books/3e70-cf.4/cover?v=17&s=96&t=se%26cret")
        for bad in ["/api/books/../../x/cover?v=1", "/api/books//evil.example/cover?v=1", "/api/books/../cover?v=1", "//evil.example",
                    "https://evil.example/x.jpg", "https://evil.example/api/books/a/cover?v=1"] {
            let u = client.coverURL(bad, px: 96)
            XCTAssertEqual([u.host, u.path], ["nas", "/api/cover"], bad)
        }
    }
}
