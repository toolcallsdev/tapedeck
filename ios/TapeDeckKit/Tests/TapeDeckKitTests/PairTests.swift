import Foundation
import XCTest
@testable import TapeDeckKit

/// Signing in by scanning the Mac's "Pair a phone" code: the link the QR holds (mirroring the Mac's own test of
/// `pair_login_link` in `player/core/src/backrooms.rs`), the claim request and its answers.
final class PairLinkTests: XCTestCase {
    /// The Mac's `pair_login_link("http://192.168.1.20:4540/", "ABCD2345EFGH")`, byte for byte.
    let good = "tapedeck://pair-login?server=http%3A%2F%2F192.168.1.20%3A4540&code=ABCD2345EFGH"

    func testTheMacsLinkGivesItsServerAndCode() throws {
        let link = try XCTUnwrap(PairLink(good))
        XCTAssertEqual(link.server, "http://192.168.1.20:4540")
        XCTAssertEqual(link.code, "ABCD2345EFGH")
        XCTAssertEqual(PairLink("tapedeck://pair-login?code=ABCD2345EFGH&server=https%3A%2F%2Fmac.tail1234.ts.net%2F")?.server,
                       "https://mac.tail1234.ts.net")
        XCTAssertEqual(PairLink("tapedeck://pair-login/?server=https%3A%2F%2Fhome.example%2Fmusic&code=ABCD2345EFGH")?.server,
                       "https://home.example/music")
    }

    func testTheCodeLosesDashesAndSpacesAndIsUppercased() {
        let base = "tapedeck://pair-login?server=http%3A%2F%2F192.168.1.20%3A4540&code="
        for code in ["abcd-2345-efgh", "ABCD+2345+EFGH", "abcd%202345%20efgh", "AbCd-2345 eFgH"] {
            XCTAssertEqual(PairLink(base + code)?.code, "ABCD2345EFGH", code)
        }
    }

    /// The Mac's odd-character case: `pair_login_link("https://mac.tail1234.ts.net", "A&B=C D")` ends with
    /// `&code=A%26B%3DC+D`. The query decodes back to exactly what went in; the code itself then isn't a code.
    func testOddCharactersDecodeLikeTheMacEncodesThemAndAreRefused() {
        let odd = "tapedeck://pair-login?server=https%3A%2F%2Fmac.tail1234.ts.net&code=A%26B%3DC+D"
        XCTAssertEqual(PairLink.form("server=https%3A%2F%2Fmac.tail1234.ts.net&code=A%26B%3DC+D"),
                       ["server": "https://mac.tail1234.ts.net", "code": "A&B=C D"])
        XCTAssertNil(PairLink(odd))
        XCTAssertEqual(PairLink.form("code=a%2Bb"), ["code": "a+b"], "an escaped plus stays a plus")
    }

    func testOtherSchemesAreRefused() {
        for bad in [
            good.replacingOccurrences(of: "tapedeck://", with: "https://"),
            good.replacingOccurrences(of: "tapedeck://", with: "tapedeckx://"),
            good.replacingOccurrences(of: "tapedeck://", with: "tapedeck:"),
            "http://192.168.1.20:4540/?code=ABCD2345EFGH",
            "ABCD2345EFGH",
            "",
        ] {
            XCTAssertNil(PairLink(bad), bad)
        }
    }

    func testOtherActionsAreRefused() {
        for bad in [
            good.replacingOccurrences(of: "pair-login", with: "pair"),
            good.replacingOccurrences(of: "pair-login", with: "listen-along"),
            good.replacingOccurrences(of: "pair-login", with: "pair-login/x"),
            good.replacingOccurrences(of: "pair-login", with: "pair-login:9000"),
            "tapedeck://play/dQw4w9WgXcQ?t=42",
            "tapedeck://pair?code=aBc123xyz456&origin=https%3A%2F%2Fthebackrooms.app",
        ] {
            XCTAssertNil(PairLink(bad), bad)
        }
    }

    func testMissingOrExtraFieldsAreRefused() {
        let server = "server=http%3A%2F%2F192.168.1.20%3A4540", code = "code=ABCD2345EFGH"
        for q in [
            server, code, "", "\(server)&code=", "server=&\(code)", "\(server)&\(code)&token=x", "\(server)&\(code)&\(code)",
            "\(server)&\(code)&", "\(server)&code", "\(server)&code=ABCD%2", "\(server)&\(code)#x",
        ] {
            XCTAssertNil(PairLink("tapedeck://pair-login?" + q), q)
        }
        XCTAssertNil(PairLink("tapedeck://pair-login"))
    }

    func testOnlyAPlainHttpServerAndARealCodeAreTaken() {
        let code = "&code=ABCD2345EFGH"
        for server in ["192.168.1.20%3A4540", "ftp%3A%2F%2F192.168.1.20", "http%3A%2F%2F", "http%3A%2F%2Fu%3Ap%40192.168.1.20",
                       "http%3A%2F%2F192.168.1.20%3Fx%3D1", "http%3A%2F%2F192.168.1.20%20x"] {
            XCTAssertNil(PairLink("tapedeck://pair-login?server=\(server)\(code)"), server)
        }
        let server = "tapedeck://pair-login?server=http%3A%2F%2F192.168.1.20%3A4540&code="
        for bad in ["ABCD2345EFG", "ABCD2345EFGHJ", "ABCD2345EFG1", "ABCD2345EFGO", "ABCD2345EFG%C3%89"] {
            XCTAssertNil(PairLink(server + bad), bad)
        }
        XCTAssertNil(PairLink(good + "\n"))
        XCTAssertNil(PairLink(good + "&pad=" + String(repeating: "x", count: 4100)))
    }
}

final class PairClaimTests: XCTestCase {
    var client: Client!

    override func setUpWithError() throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [StubProtocol.self]
        client = try Client(address: "http://h:4540", session: URLSession(configuration: cfg))
        StubProtocol.seen = []
    }

    func testTheMacsRecordedClaimAnswerDecodes() throws {
        let l = try fixture("pair_claim_public.json", as: Login.self)
        XCTAssertEqual(l.token, "synthetic-session-token")
        XCTAssertEqual(l.account, "owner")
        XCTAssertEqual(l.username, "boss")
        let env = try Client.decoder.decode(Login.self, from: Data(#"{"token":"t","account":"owner","username":null}"#.utf8))
        XCTAssertNil(env.username, "an owner signed in with the env token has no username")
    }

    /// POST /api/pair/claim {code}, and never the Authorization header, even from a client that holds a token.
    func testClaimPostsTheCodeAloneWithNoToken() async throws {
        StubProtocol.answer = (200, #"{"token":"synthetic-session-token","account":"owner","username":"boss"}"#)
        let l = try await client.with(token: "old").claimPairCode("ABCD2345EFGH")
        XCTAssertEqual(l.token, "synthetic-session-token")
        XCTAssertEqual(l.account, "owner")
        let r = try XCTUnwrap(StubProtocol.seen.first)
        XCTAssertEqual(StubProtocol.seen.count, 1)
        XCTAssertEqual(r.httpMethod, "POST")
        XCTAssertEqual(r.url?.absoluteString, "http://h:4540/api/pair/claim")
        XCTAssertNil(r.value(forHTTPHeaderField: "Authorization"))
        XCTAssertEqual(r.value(forHTTPHeaderField: "Content-Type"), "application/json")
        let body = try JSONSerialization.jsonObject(with: r.httpBody ?? Data()) as? [String: String]
        XCTAssertEqual(body, ["code": "ABCD2345EFGH"])
    }

    func testAWrongUsedOrExpiredCodeIs401AndSaysSo() async {
        StubProtocol.answer = (401, #"{"error":"wrong code"}"#)
        do { _ = try await client.claimPairCode("ABCD2345EFGH"); XCTFail("signed in") } catch {
            XCTAssertEqual(error, .unauthorized)
            XCTAssertEqual(PairText.claimFailed(error, server: "http://h:4540"), "That code is wrong, used or expired. Make a new one on the Mac.")
        }
    }

    func testTooManyTriesIs429AndSaysWait() async {
        StubProtocol.answer = (429, #"{"error":"too many tries"}"#)
        do { _ = try await client.claimPairCode("ABCD2345EFGH"); XCTFail("signed in") } catch {
            XCTAssertEqual(error, .status(429))
            XCTAssertEqual(PairText.claimFailed(error, server: "http://h:4540"), "Too many tries. Wait 10 minutes.")
        }
    }

    func testOtherFailuresNameTheServer() {
        XCTAssertEqual(PairText.claimFailed(.network("timed out"), server: "https://deck.example.com"), "No tapedeck server at https://deck.example.com")
        XCTAssertEqual(PairText.claimFailed(.decode("html"), server: "http://h"), "No tapedeck server at http://h")
        XCTAssertEqual(PairText.claimFailed(.rejected("No code"), server: "http://h"), "No code")
        XCTAssertEqual(PairText.claimFailed(.status(500), server: "http://h"), "The server said 500.")
    }

    /// After "Don't Allow" to iOS's question about the local network, a server at home looks as if it was switched off.
    func testAServerAtHomeThatGivesNoAnswerNamesTheLocalNetworkSetting() {
        for home in ["http://192.168.1.20:4540", "https://10.0.0.2", "http://172.20.1.1", "http://169.254.3.4", "http://nas.local:4540", "http://nas:4540"] {
            XCTAssertEqual(PairText.claimFailed(.network("timed out"), server: home), "No tapedeck server at \(home). If your phone is on the same Wi-Fi, "
                + "check that Tapedeck is turned on in Settings > Privacy & Security > Local Network.")
        }
        // iOS doesn't ask about Tailscale or the internet, and where something else answered, access isn't what is missing.
        for away in ["http://100.101.2.3:4540", "http://203.0.113.7:4540", "http://127.0.0.1:4540"] {
            XCTAssertEqual(PairText.claimFailed(.network("timed out"), server: away), "No tapedeck server at \(away)")
        }
        XCTAssertEqual(PairText.claimFailed(.decode("html"), server: "http://192.168.1.1"), "No tapedeck server at http://192.168.1.1")
    }

    /// The downloads rule compares servers, not spellings: a scanned address keeps what the typed one downloaded.
    func testOneServerHowEverItIsWritten() throws {
        let scanned = try Client(address: "http://192.168.1.20:4540").base
        XCTAssertTrue(Client.names("192.168.1.20:4540", scanned))
        XCTAssertTrue(Client.names(" http://192.168.1.20:4540/ ", scanned))
        XCTAssertFalse(Client.names("http://192.168.1.20:4541", scanned))
        XCTAssertFalse(Client.names("https://192.168.1.20:4540", scanned))
        XCTAssertFalse(Client.names(nil, scanned))
        XCTAssertFalse(Client.names("", scanned))
    }
}
