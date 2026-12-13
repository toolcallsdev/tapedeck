import XCTest
@testable import TapeDeckKit

/// The car screen's lists (CarLists): CarPlay's row cap shared across shelves, and the queue from the playing song on.
final class CarListsTests: XCTestCase {
    private let songs: (Track) -> Bool = { $0.kind == .song && !($0.videoId ?? "").isEmpty }

    func testRecordedFeedListsItsSongsAndDropsTheAlbumShelf() throws {
        let feed = try fixture("feed_public.json", as: Feed.self)
        // Shelf 0 is four songs; shelf 1 is albums and artists, which can't play from a list.
        XCTAssertEqual(CarLists.shelves(feed.shelves, limit: 100, playable: songs), [CarLists.Section(shelf: 0, rows: [0, 1, 2, 3])])
        XCTAssertEqual(CarLists.shelves(feed.shelves, limit: 3, playable: songs), [CarLists.Section(shelf: 0, rows: [0, 1, 2])])
        XCTAssertEqual(CarLists.shelves(feed.shelves, limit: 0, playable: songs), [])
    }

    func testRowsPointAtTheSongsTheyShowAndSkipWhatCantPlay() {
        let album = Track(title: "An album", kind: .album)
        let noID = Track(title: "No id", videoId: "")
        let a = Track(title: "A", videoId: "a"), b = Track(title: "B", videoId: "b")
        let mixed = Shelf(id: "mix", title: "Mix", items: [album, a, noID, b])
        let nothing = Shelf(id: "albums", title: "Albums", items: [album])
        let sections = CarLists.shelves([nothing, mixed], limit: 10, playable: songs)
        XCTAssertEqual(sections, [CarLists.Section(shelf: 1, rows: [1, 3])])
        XCTAssertEqual(sections[0].rows.map { mixed.items[$0].title }, ["A", "B"])
    }

    func testTheCapIsSharedAcrossShelvesInOrder() {
        let shelf = { (id: String, n: Int) in
            Shelf(id: id, title: id, items: (0..<n).map { Track(title: "\(id)\($0)", videoId: "\(id)\($0)") })
        }
        let shelves = [shelf("a", 3), shelf("b", 3), shelf("c", 3)]
        XCTAssertEqual(CarLists.shelves(shelves, limit: 4, playable: songs),
                       [CarLists.Section(shelf: 0, rows: [0, 1, 2]), CarLists.Section(shelf: 1, rows: [0])])
        XCTAssertEqual(CarLists.shelves(shelves, limit: 9, playable: songs).map(\.rows.count), [3, 3, 3])
        XCTAssertEqual(CarLists.shelves(shelves, limit: -1, playable: songs), [])
    }

    func testQueueRunsFromThePlayingSong() {
        XCTAssertEqual(CarLists.queue(count: 5, index: 2, limit: 10), 2..<5)
        XCTAssertEqual(CarLists.queue(count: 5, index: 0, limit: 3), 0..<3)
        XCTAssertEqual(CarLists.queue(count: 5, index: 4, limit: 3), 4..<5)
        XCTAssertTrue(CarLists.queue(count: 0, index: 0, limit: 3).isEmpty)
        XCTAssertTrue(CarLists.queue(count: 5, index: 5, limit: 3).isEmpty)
        XCTAssertTrue(CarLists.queue(count: 5, index: 1, limit: 0).isEmpty)
    }
}
