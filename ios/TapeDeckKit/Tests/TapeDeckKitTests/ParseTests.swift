import Foundation
import XCTest
@testable import TapeDeckKit

/// Real server answers, shared with the Mac app's `player/core/tests/parse.rs`: if the server's JSON changes,
/// both test suites fail. The files are read in place, never copied.
func fixture<T: Decodable>(_ name: String, as: T.Type = T.self) throws -> T {
    let here = URL(fileURLWithPath: #filePath)
    let repo = here.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
    let data = try Data(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/\(name)"))
    return try Client.decoder.decode(T.self, from: data)
}

final class ParseTests: XCTestCase {
    func testATurnedDownSongLeavesHomeAtOnce() throws {
        let f = try fixture("feed_public.json", as: Feed.self)
        let songs = f.shelves.flatMap(\.items).filter { $0.kind == .song }.compactMap(\.videoId)
        let gone = try XCTUnwrap(songs.first)
        let left = f.without([gone])
        XCTAssertFalse(left.shelves.flatMap(\.items).contains { $0.videoId == gone })
        XCTAssertEqual(left.shelves.flatMap(\.items).count, f.shelves.flatMap(\.items).count - songs.filter { $0 == gone }.count)
        XCTAssertFalse(f.without(Set(songs)).shelves.contains { $0.items.isEmpty }, "a shelf with nothing left goes too")
        XCTAssertEqual(f.without([]).shelves.count, f.shelves.count)
    }

    func testFeedHasTwoShelvesOfSongs() throws {
        let f = try fixture("feed_public.json", as: Feed.self)
        XCTAssertEqual(f.shelves.count, 2)
        XCTAssertEqual(f.shelves[0].id, "songs")
        XCTAssertEqual(f.shelves[0].title, "Picked for you")
        XCTAssertEqual(f.shelves[0].subtitle, "From your plays")
        XCTAssertFalse(f.coldStart)
        let first = try XCTUnwrap(f.shelves[0].items.first)
        XCTAssertEqual(first.videoId, "zSj9CwEfNIQ")
        XCTAssertEqual(first.kind, .song)
        XCTAssertEqual(first.duration, 169)
        XCTAssertNotNil(first.cover)
    }

    func testLibraryRowsWithoutKindAreSongs() throws {
        let lib = try fixture("library_public.json", as: [Track].self)
        XCTAssertEqual(lib[0].kind, .song)
        XCTAssertTrue(lib.allSatisfy { $0.job == nil })
    }

    func testOwnerLibraryRowsCarryTheirJobButNeverSendIt() throws {
        let rows = try fixture("library_owner_public.json", as: [Track].self)
        XCTAssertEqual(rows.map(\.job), [2, 1])
        let sent = try JSONSerialization.jsonObject(with: JSONEncoder().encode(rows[0])) as! [String: Any]
        XCTAssertNil(sent["job"])
    }

    func testSearchKindsCarryTheirIds() throws {
        struct SearchAll: Decodable { var songs: [Track]; var albums: [Track]; var artists: [Track] }
        let s = try fixture("search_all.json", as: SearchAll.self)
        XCTAssertFalse(s.songs.isEmpty || s.albums.isEmpty || s.artists.isEmpty)
        XCTAssertTrue(s.songs.allSatisfy { $0.kind == .song && $0.videoId != nil })
        XCTAssertTrue(s.albums.allSatisfy { $0.kind == .album && $0.albumId != nil })
    }

    func testWhoamiAndHealth() throws {
        let w = try fixture("whoami_public.json", as: WhoAmI.self)
        XCTAssertEqual(w.account, "owner")
        XCTAssertEqual(w.permissions.undo, "own")
        XCTAssertTrue(w.permissions.library)
        let h = try fixture("health_public.json", as: Health.self)
        XCTAssertTrue(h.ok)
        XCTAssertEqual(h.name, "tapedeck")
        XCTAssertEqual(h.version, "0.2.0")
    }

    /// Scope "owner" only says that a person signed in; the server's owner is the account called "owner".
    func testWhoamiTellsTheServersOwnerFromTheOthers() throws {
        func role(_ json: String) throws -> String { try Client.decoder.decode(WhoAmI.self, from: Data(json.utf8)).role }
        XCTAssertEqual(try role(#"{"scope": "owner", "account": "owner", "role": "owner"}"#), "owner")
        XCTAssertEqual(try role(#"{"scope": "owner", "account": "omar", "role": "admin"}"#), "admin")
        XCTAssertEqual(try role(#"{"scope": "owner", "account": "sara", "role": "person"}"#), "person")
        // A server from before roles doesn't send one.
        XCTAssertEqual(try role(#"{"scope": "owner", "account": "owner"}"#), "owner")
        XCTAssertEqual(try role(#"{"scope": "owner", "account": "sara"}"#), "person")
        XCTAssertEqual(try role(#"{"scope": "agent", "account": "owner"}"#), "agent")
    }

    func testQuickPicksShelfIsRows() {
        XCTAssertTrue(Shelf(id: "genius-mix", title: "", subtitle: nil, items: []).isRows)
        XCTAssertFalse(Shelf(id: "songs", title: "", subtitle: nil, items: []).isRows)
    }
}

final class URLTests: XCTestCase {
    func testStreamAndCoverCarryTokenAndEncodeCover() throws {
        let c = try Client(address: "http://h:4540", token: "tok")
        XCTAssertEqual(c.streamURL("abc").absoluteString, "http://h:4540/api/stream/abc?t=tok")
        let u = c.coverURL("https://lh3.googleusercontent.com/x=w544", px: 120).absoluteString
        XCTAssertTrue(u.hasPrefix("http://h:4540/api/cover?u=https%3A%2F%2Flh3"), u)
        XCTAssertTrue(u.hasSuffix("&s=120&t=tok"), u)
    }

    func testPasswordInClearOnlyForPlainHttpOutsideHome() throws {
        for home in ["http://192.168.1.20:4540", "http://10.0.0.2", "http://172.20.1.1", "http://100.101.2.3:4540",
                     "http://nas.local:4540", "http://nas:4540", "https://deck.example.com"] {
            XCTAssertFalse(try Client(address: home).sendsPasswordInClear, home)
        }
        for away in ["http://deck.example.com", "http://203.0.113.7:4540", "http://172.32.0.1"] {
            XCTAssertTrue(try Client(address: away).sendsPasswordInClear, away)
        }
    }

    /// iOS ignores NSAllowsArbitraryLoads when a narrower key stands beside it. With NSAllowsLocalNetworking there, only IP
    /// addresses, .local names and names without a dot can be reached, and http://nas.lan:4540 never leaves the phone.
    func testTheAppMayReachAPlainHttpServerByAnyName() throws {
        let ios = (0..<4).reduce(URL(fileURLWithPath: #filePath)) { u, _ in u.deletingLastPathComponent() }
        let data = try Data(contentsOf: ios.appendingPathComponent("Tapedeck/Info.plist"))
        let plist = try XCTUnwrap(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any])
        XCTAssertEqual(plist["NSAppTransportSecurity"] as? [String: Bool], ["NSAllowsArbitraryLoads": true])
        XCTAssertEqual(plist["AVInitialRouteSharingPolicy"] as? String, "LongFormAudio")
    }

    func testAddressesAreCleanedOrRefused() throws {
        XCTAssertEqual(try Client(address: " 192.168.1.20:4540 ").base.absoluteString, "http://192.168.1.20:4540/")
        XCTAssertEqual(try Client(address: "https://deck.tail1234.ts.net").base.absoluteString, "https://deck.tail1234.ts.net/")
        XCTAssertThrowsError(try Client(address: "ftp://x"))
        XCTAssertThrowsError(try Client(address: ""))
    }
}
