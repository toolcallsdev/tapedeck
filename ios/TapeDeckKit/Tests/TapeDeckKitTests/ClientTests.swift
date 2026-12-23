import Foundation
import XCTest
@testable import TapeDeckKit

/// Answers requests from a table instead of the network, and records what was asked.
final class StubProtocol: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var answer: (Int, String) = (200, "{}")
    nonisolated(unsafe) static var seen: [URLRequest] = []
    /// Where the answer came from, when a redirect led to another address.
    nonisolated(unsafe) static var answeredAt: URL?

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        var r = request
        if let s = request.httpBodyStream {
            s.open(); var d = Data(); var buf = [UInt8](repeating: 0, count: 4096)
            while s.hasBytesAvailable { let n = s.read(&buf, maxLength: buf.count); if n <= 0 { break }; d.append(buf, count: n) }
            s.close(); r.httpBody = d
        }
        Self.seen.append(r)
        let (code, body) = Self.answer
        client?.urlProtocol(self, didReceive: HTTPURLResponse(url: Self.answeredAt ?? request.url!, statusCode: code, httpVersion: nil, headerFields: nil)!, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

final class ClientTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testLoginPostsCredentialsAndReturnsToken() async throws {
        StubProtocol.answer = (200, #"{"token":"abc","account":"owner","username":"ak"}"#)
        let l = try await client.login(username: "ak", password: "pw")
        XCTAssertEqual(l.token, "abc")
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.path, "/api/login")
        XCTAssertNil(r.value(forHTTPHeaderField: "Authorization"))
        let body = try JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: String]
        XCTAssertEqual(body, ["username": "ak", "password": "pw"])
    }

    func testWrongPasswordIsUnauthorized() async {
        StubProtocol.answer = (401, "{}")
        do { _ = try await client.login(username: "ak", password: "no"); XCTFail("signed in") }
        catch { XCTAssertEqual(error, .unauthorized) }
    }

    /// The password was right, but an admin turned the account off, or it no longer opens the encrypted history.
    func testARefusedSignInShowsTheServersWords() async {
        for (status, words) in [(403, "This account is turned off. Ask the person who runs this server."),
                                (409, "Your listening history is encrypted with your earlier password")] {
            StubProtocol.answer = (status, #"{"error":"\#(words)"}"#)
            do { _ = try await client.login(username: "sara", password: "right"); XCTFail("signed in") }
            catch { XCTAssertEqual(error, .rejected(words)) }
        }
        // The sign-in page has its own line for this one.
        StubProtocol.answer = (429, #"{"error":"too many wrong passwords; try again in a few minutes"}"#)
        do { _ = try await client.login(username: "sara", password: "no"); XCTFail("signed in") }
        catch { XCTAssertEqual(error, .status(429)) }
        // Plain http to the https port of something else: that is no Tapedeck server, and the page says so.
        StubProtocol.answer = (400, "<html>The plain HTTP request was sent to HTTPS port</html>")
        do { _ = try await client.health(); XCTFail("answered") }
        catch { XCTAssertEqual(error, .status(400)) }
    }

    /// "music.example.com" typed for a server whose proxy sends http on to https.
    func testSignInGoesToTheHttpsAddressTheCheckWasSentOnTo() async throws {
        defer { StubProtocol.answeredAt = nil }
        for (typed, moved, base) in [("music.example.com", "https://music.example.com/api/health", "https://music.example.com/"),
                                     ("example.com/deck", "https://www.example.com:8443/deck/api/health", "https://www.example.com:8443/deck/")] {
            StubProtocol.answer = (200, #"{"ok":true,"name":"tapedeck"}"#)
            StubProtocol.answeredAt = URL(string: moved)
            let found = try await Client(address: typed, session: client.session).health().at
            StubProtocol.answeredAt = nil
            StubProtocol.answer = (200, #"{"token":"abc"}"#)
            _ = try await found.login(username: "sara", password: "pw")
            XCTAssertEqual(StubProtocol.seen.last?.url?.absoluteString, base + "api/login")
            XCTAssertTrue(Client.names(base, found.base), "saved, it is the same server the next time")
            XCTAssertFalse(found.sendsPasswordInClear)
        }
        // No redirect, a login page at another path, or a step down to http: the address stays as typed.
        StubProtocol.answer = (200, #"{"ok":true,"name":"tapedeck"}"#)
        for other in [nil, "https://h/login?next=/api/health", "http://other/api/health"] {
            StubProtocol.answeredAt = other.flatMap { URL(string: $0) }
            let same = try await client.health().at
            XCTAssertEqual(same.base, client.base)
        }
    }

    func testFeedSendsBearerToken() async throws {
        StubProtocol.answer = (200, #"{"generated":1.0,"shelves":[]}"#)
        let f = try await client.with(token: "tok").feed()
        XCTAssertTrue(f.shelves.isEmpty)
        XCTAssertEqual(StubProtocol.seen.first?.value(forHTTPHeaderField: "Authorization"), "Bearer tok")
        XCTAssertEqual(StubProtocol.seen.first?.url?.path, "/api/feed")
    }

    func testFeedSaysWhatTimeItIsHere() async throws {
        StubProtocol.answer = (200, #"{"generated":1.0,"shelves":[]}"#)
        _ = try await client.with(token: "tok").feed(refresh: true, timeZone: TimeZone(secondsFromGMT: -6 * 3600)!)
        XCTAssertEqual(StubProtocol.seen.first?.url?.query, "refresh=1&tz=360")
    }

    func testRejectionShowsTheServersWords() async {
        StubProtocol.answer = (400, #"{"error":"Paste a playlist link"}"#)
        do { _ = try await client.with(token: "t").feed(); XCTFail() }
        catch { XCTAssertEqual(error, .rejected("Paste a playlist link")) }
    }

    /// The pages print these after their own first words ("Download failed: ...").
    func testARefusedImportDownloadOrSettingShowsTheServersWords() async {
        let me = client.with(token: "t"), link = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"
        let importing = "A playlist is still importing. Wait for it to finish, then paste the next link."
        StubProtocol.answer = (409, #"{"error":"\#(importing)"}"#)
        do { _ = try await me.importPlaylist(link: link); XCTFail("imported") }
        catch { XCTAssertEqual(error, .rejected(importing)) }
        StubProtocol.answer = (403, #"{"error":"Ask the owner of this server to let you download music"}"#)
        do { try await me.download([.videoId("aaaaaaaaaaa")]); XCTFail("downloaded") }
        catch { XCTAssertEqual(error, .rejected("Ask the owner of this server to let you download music")) }
        StubProtocol.answer = (409, #"{"error":"Your listening history is encrypted, so YouTube is not told what you play"}"#)
        do { _ = try await me.setVisitorReporting(true); XCTFail("turned on") }
        catch { XCTAssertEqual(error, .rejected("Your listening history is encrypted, so YouTube is not told what you play")) }
        // A proxy in front of the server has no words for a person.
        StubProtocol.answer = (502, "<html>Bad Gateway</html>")
        do { _ = try await me.importPlaylist(link: link); XCTFail("imported") }
        catch { XCTAssertEqual(error, .status(502)) }
    }

    /// Lyrics and lengths can wait a minute for YouTube Music: they must not take up the connections of everything else.
    func testLookupsHaveConnectionsOfTheirOwn() throws {
        let app = try Client(address: "http://pi:4540", token: "t")
        XCTAssertTrue(app.session === URLSession.shared)
        XCTAssertFalse(app.forLookups.session === app.session)
        XCTAssertTrue(app.forLookups.session === app.forLookups.session, "one more set of connections, not one for each request")
        XCTAssertEqual(app.forLookups.base, app.base)
        XCTAssertEqual(app.forLookups.token, "t")
        XCTAssertTrue(client.forLookups.session === client.session, "a session given on purpose is used for everything")
    }

    func testNonTapedeckAnswerIsADecodeError() async {
        StubProtocol.answer = (200, "<html>router login</html>")
        do { _ = try await client.health(); XCTFail() }
        catch { if case .decode = error {} else { XCTFail("\(error)") } }
    }
}
