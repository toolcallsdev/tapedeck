import Foundation
import XCTest
@testable import TapeDeckKit

final class SongStartTests: XCTestCase {
    private let base = URL(string: "http://h:4540/api/hls/aaaaaaaaaaa/index.m3u8?t=tok")!
    private let text = """
    #EXTM3U
    #EXT-X-VERSION:7
    #EXT-X-TARGETDURATION:2
    #EXT-X-MAP:URI="y/init.mp4?t=tok"
    #EXTINF:1.99692,
    y/0.m4s?t=tok
    #EXTINF:1.99692,
    y/1.m4s?t=tok
    #EXTINF:1.50000,
    y/2.m4s?t=tok
    #EXTINF:1.25000,
    y/3.m4s?t=tok
    #EXT-X-ENDLIST
    """

    func testTheFirstPiecesAreLocalAndTheRestAreTheServers() throws {
        let plan = try XCTUnwrap(SongStart.plan(text, at: base))
        XCTAssertEqual(plan.files.map(\.name), ["init.mp4", "0.m4s", "1.m4s", "2.m4s"])
        XCTAssertEqual(plan.files.map(\.url.absoluteString), ["init.mp4", "0.m4s", "1.m4s", "2.m4s"].map { "http://h:4540/api/hls/aaaaaaaaaaa/y/\($0)?t=tok" })
        XCTAssertEqual(plan.playlist.split(separator: "\n").map(String.init), [
            "#EXTM3U", "#EXT-X-VERSION:7", "#EXT-X-TARGETDURATION:2", "#EXT-X-MAP:URI=\"init.mp4\"",
            "#EXTINF:1.99692,", "0.m4s", "#EXTINF:1.99692,", "1.m4s",
            "#EXTINF:1.50000,", "2.m4s", "#EXTINF:1.25000,", "http://h:4540/api/hls/aaaaaaaaaaa/y/3.m4s?t=tok", "#EXT-X-ENDLIST"])
    }

    func testWhatIsNoPlaylistGivesNoStart() {
        for bad in ["", "{\"error\":\"no\"}", "#EXTM3U\n#EXT-X-ENDLIST", "#EXTM3U\n#EXTINF:2,\na.m4s", "#EXTM3U\n#EXT-X-MAP:URI=\"file:///etc/x\"\n#EXTINF:2,\na.m4s"] {
            XCTAssertNil(SongStart.plan(bad, at: base), bad)
        }
    }

    func testThePhonesServerAnswersOnlyWithTheSecret() throws {
        let plan = try XCTUnwrap(SongStart.plan(text, at: base))
        let start = SongStart(plan: plan, contents: ["head", "one", "two", "three"].map { Data($0.utf8) })
        let files: (String) -> [String: Data]? = { $0 == "aaaaaaaaaaa" ? start.files : nil }
        func says(_ path: String) -> String { String(decoding: StartServer.answer(path, secret: "s3", files: files), as: UTF8.self) }
        XCTAssertTrue(says("/s3/aaaaaaaaaaa/0.m4s").hasPrefix("HTTP/1.1 200 OK\r\nContent-Type: audio/mp4\r\nContent-Length: 3\r\n"))
        XCTAssertTrue(says("/s3/aaaaaaaaaaa/0.m4s").hasSuffix("\r\n\r\none"))
        XCTAssertTrue(says("/s3/aaaaaaaaaaa/index.m3u8").contains("application/vnd.apple.mpegurl"))
        for path in ["/x/aaaaaaaaaaa/0.m4s", "/aaaaaaaaaaa/0.m4s", "/s3/bbbbbbbbbbb/0.m4s", "/s3/aaaaaaaaaaa/7.m4s", "/s3/aaaaaaaaaaa/../0.m4s", "", "/"] {
            XCTAssertTrue(says(path).hasPrefix("HTTP/1.1 404"), path)
        }
    }

    func testARequestIsReadOnceItIsComplete() {
        XCTAssertNil(StartServer.path(of: Data("GET /a HTTP/1.1\r\nHost: x\r\n".utf8)))
        XCTAssertEqual(StartServer.path(of: Data("GET /a HTTP/1.1\r\nHost: x\r\n\r\n".utf8)), "/a")
        XCTAssertEqual(StartServer.path(of: Data("POST /a HTTP/1.1\r\n\r\n".utf8)), "")
        XCTAssertEqual(StartServer.path(of: Data("\r\n\r\n".utf8)), "")
    }

    func testTheSongAfterThisOneComesBeforeTheScreen() {
        var q = StartQueue()
        for i in 0..<20 { q.appeared("s\(i)") }
        q.around = ["next"]
        var order: [String] = []
        while let id = q.next { order.append(id); _ = q.got(id) }
        XCTAssertEqual(order, ["next"] + (0..<StartQueue.onScreen).map { "s\($0)" })
    }

    func testAPageThatOpensComesBeforeThePagesBehindIt() {
        var q = StartQueue()
        for i in 0..<20 { q.appeared("home\(i)") }
        while let id = q.next { _ = q.got(id) }
        for i in 0..<20 { q.appeared("album\(i)", later: i == 0) }   // Home's rows stay, behind it
        var order: [String] = []
        while let id = q.next { order.append(id); _ = q.got(id) }
        XCTAssertEqual(order, (0..<StartQueue.onScreen).map { "album\($0)" })
        q.appeared("scrolled", later: true)
        XCTAssertEqual(q.next, "scrolled")
    }

    func testARowThatLeavesIsNotWantedAnyMore() {
        var q = StartQueue()
        q.appeared("a"); q.appeared("a"); q.appeared("b")
        q.left("a")
        XCTAssertEqual(q.next, "a", "its other row is still there")
        q.left("a")
        XCTAssertEqual(q.next, "b")
        q.failed("b")
        XCTAssertNil(q.next)
    }

    func testOldStartsAreForgottenButNotTheOnesInSight() {
        var q = StartQueue()
        q.appeared("seen"); _ = q.got("seen")
        q.around = ["next"]; _ = q.got("next")
        var gone: [String] = []
        for i in 0..<StartQueue.kept { gone += q.got("s\(i)") }
        XCTAssertEqual(gone, ["s0", "s1"])
        XCTAssertEqual(q.have.count, StartQueue.kept)
    }

    func testAnOlderServerDoesNotSayItHasPieces() throws {
        XCTAssertNil(try Client.decoder.decode(Health.self, from: Data(#"{"ok":true,"name":"tapedeck","version":"0.6.2"}"#.utf8)).pieces)
        XCTAssertEqual(try Client.decoder.decode(Health.self, from: Data(#"{"ok":true,"name":"tapedeck","pieces":true}"#.utf8)).pieces, true)
    }

    func testPiecesURLHoldsTheToken() throws {
        let c = try Client(address: "http://h:4540").with(token: "to k")
        XCTAssertEqual(c.piecesURL("aaaaaaaaaaa").absoluteString, "http://h:4540/api/hls/aaaaaaaaaaa/index.m3u8?t=to%20k")
    }
}
