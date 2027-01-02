import Foundation
import XCTest
@testable import TapeDeckKit

final class AurralCoreTests: XCTestCase {
    // MARK: JamSyncCorrection

    func testJamSyncHoldsWithinDeadband() {
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: 10_000), .hold)
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: 10_079.9), .hold)
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_079.9, expectedMs: 10_000), .hold)
    }

    func testJamSyncNudgesSmoothlyWithinRange() {
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: 10_080), .nudgeRate(1.01))
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_080, expectedMs: 10_000), .nudgeRate(0.99))

        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: 10_265), .nudgeRate(1.02))
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_265, expectedMs: 10_000), .nudgeRate(0.98))

        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: 10_450), .nudgeRate(1.03))
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_450, expectedMs: 10_000), .nudgeRate(0.97))
    }

    func testJamSyncIsMonotonicAndBounded() {
        var prevBehind: Float = 1.0
        var prevAhead: Float = 1.0
        for drift in stride(from: 80.0, through: 450.0, by: 10.0) {
            if case .nudgeRate(let r) = JamSyncCorrection.compute(actualMs: 5_000, expectedMs: 5_000 + drift) {
                XCTAssertGreaterThanOrEqual(r, prevBehind)
                XCTAssertLessThanOrEqual(r, 1.03)
                prevBehind = r
            } else {
                XCTFail("Expected nudgeRate for +\(drift)ms")
            }
            if case .nudgeRate(let r) = JamSyncCorrection.compute(actualMs: 5_000 + drift, expectedMs: 5_000) {
                XCTAssertLessThanOrEqual(r, prevAhead)
                XCTAssertGreaterThanOrEqual(r, 0.97)
                prevAhead = r
            } else {
                XCTFail("Expected nudgeRate for -\(drift)ms")
            }
        }
    }

    func testJamSyncSeeksBeyondThresholdAndClampsNegativeTarget() {
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: 10_451), .seek(10.451))
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_451, expectedMs: 10_000), .seek(10.0))
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 2_000, expectedMs: -500), .seek(0.0))
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: .nan, expectedMs: 10_000), .hold)
        XCTAssertEqual(JamSyncCorrection.compute(actualMs: 10_000, expectedMs: .infinity), .hold)
    }

    // MARK: SmartRepeatScheduler

    private func samplePlan() -> SmartRepeatPlan {
        SmartRepeatPlan(
            available: true,
            bpm: 120,
            beats: [0, 10, 20, 30, 40, 50, 60],
            lastBranch: 60,
            jumps: [
                SmartRepeatJump(enter: 10, exit: 30, distance: 0.12),
                SmartRepeatJump(enter: 20, exit: 30, distance: 0.25),
                SmartRepeatJump(enter: 10, exit: 60, distance: 0.15),
                SmartRepeatJump(enter: 20, exit: 60, distance: 0.22),
            ]
        )
    }

    func testSmartRepeatInactiveWhenUnavailableOrEmpty() {
        var unavailable = SmartRepeatScheduler(plan: SmartRepeatPlan(available: false, jumps: [SmartRepeatJump(enter: 10, exit: 60)]))
        XCTAssertFalse(unavailable.isReady)
        XCTAssertNil(unavailable.poll(position: 60))

        var empty = SmartRepeatScheduler(plan: SmartRepeatPlan(available: true, jumps: []))
        XCTAssertFalse(empty.isReady)
        XCTAssertNil(empty.poll(position: 10))
    }

    func testSmartRepeatForcesJumpAtLastBranchAndRotatesDestinations() {
        let plan = SmartRepeatPlan(
            available: true,
            bpm: 120,
            beats: [10, 20, 60],
            lastBranch: 60,
            jumps: [
                SmartRepeatJump(enter: 10, exit: 60, distance: 0.1),
                SmartRepeatJump(enter: 20, exit: 60, distance: 0.2),
            ]
        )
        var s = SmartRepeatScheduler(plan: plan, seed: 42)
        XCTAssertNil(s.poll(position: 55))
        XCTAssertEqual(s.poll(position: 60), 10)
        XCTAssertEqual(s.jumpCount, 1)

        XCTAssertNil(s.poll(position: 59))
        XCTAssertEqual(s.poll(position: 60), 20)
        XCTAssertEqual(s.jumpCount, 2)

        XCTAssertNil(s.poll(position: 59.5))
        XCTAssertEqual(s.poll(position: 60.05), 10)
        XCTAssertEqual(s.jumpCount, 3)
    }

    func testSmartRepeatDeterministicAndNeverRunsPastLastBranch() {
        func run(seed: UInt64) -> [(Double, Double)] {
            var s = SmartRepeatScheduler(plan: samplePlan(), seed: seed)
            var pos = 0.0
            var jumps: [(Double, Double)] = []
            for _ in 0..<800 {
                pos += 0.25
                if let enter = s.poll(position: pos) {
                    jumps.append((pos, enter))
                    pos = enter
                }
                XCTAssertLessThanOrEqual(pos, 60.25)
            }
            return jumps
        }
        let a = run(seed: 12345)
        let b = run(seed: 12345)
        XCTAssertEqual(a.map(\.0), b.map(\.0))
        XCTAssertEqual(a.map(\.1), b.map(\.1))
        XCTAssertGreaterThanOrEqual(a.count, 2)
        XCTAssertGreaterThanOrEqual(Set(a.map(\.1)).count, 2)
    }

    func testSmartRepeatNotifySeekPreventsSpuriousJump() {
        var s = SmartRepeatScheduler(plan: samplePlan(), seed: 1)
        XCTAssertNil(s.poll(position: 5))
        s.notifySeek(position: 45)
        XCTAssertNil(s.poll(position: 46))
        XCTAssertEqual(s.jumpCount, 0)
    }

    // MARK: API_FEATURES, Models & Feed.startWithSong

    func testFeaturesAndStartWithSongBackwardCompatibility() throws {
        let oldStatus = try Client.decoder.decode(Status.self, from: Data(#"{"version":"0.7.0"}"#.utf8))
        XCTAssertTrue(oldStatus.features.isEmpty)
        XCTAssertFalse(oldStatus.hasFeature("smartRepeat"))

        let newStatus = try Client.decoder.decode(
            Status.self,
            from: Data(#"{"version":"0.8.0","features":["smartRepeat","songBridge"]}"#.utf8)
        )
        XCTAssertTrue(newStatus.hasFeature("smartRepeat"))
        XCTAssertTrue(newStatus.hasFeature("songBridge"))
        XCTAssertFalse(newStatus.hasFeature("other"))

        let oldHealth = try Client.decoder.decode(Health.self, from: Data(#"{"ok":true,"name":"Tapedeck"}"#.utf8))
        XCTAssertFalse(oldHealth.hasFeature("flows"))

        let newHealth = try Client.decoder.decode(
            Health.self,
            from: Data(#"{"ok":true,"name":"Tapedeck","features":["flows"]}"#.utf8)
        )
        XCTAssertTrue(newHealth.hasFeature("flows"))

        let oldFeed = try Client.decoder.decode(Feed.self, from: Data(#"{"generated":1,"shelves":[]}"#.utf8))
        XCTAssertTrue(oldFeed.startWithSong.isEmpty)

        let newFeed = try Client.decoder.decode(
            Feed.self,
            from: Data(#"{"generated":1,"shelves":[],"start_with_song":[{"title":"Midnight City","artists":["M83"],"video_id":"dX3k_QDnzHE"}]}"#.utf8)
        )
        XCTAssertEqual(newFeed.startWithSong.count, 1)
        XCTAssertEqual(newFeed.startWithSong[0].title, "Midnight City")
        XCTAssertTrue(newFeed.without(["dX3k_QDnzHE"]).startWithSong.isEmpty)
    }

    func testAurralModelsDecodeFlattenedAndNestedShapes() throws {
        let flowJSON = Data("""
        {
          "id": "f1",
          "name": "Night Drive",
          "recipe": { "name": "Night Drive", "size": 25, "mix": { "discover": 50, "mix": 50 } },
          "tracks": [
            { "title": "Flat Song", "artists": ["A"], "video_id": "aaaaaaaaaaa", "reason": "Late night" },
            { "track": { "title": "Nested Song", "artists": ["B"], "video_id": "bbbbbbbbbbb" }, "reason": "Similar BPM" }
          ]
        }
        """.utf8)
        let detail = try Client.decoder.decode(FlowDetail.self, from: flowJSON)
        XCTAssertEqual(detail.id, "f1")
        XCTAssertEqual(detail.recipe.size, 25)
        XCTAssertEqual(detail.tracks.count, 2)
        XCTAssertEqual(detail.tracks[0].track.title, "Flat Song")
        XCTAssertEqual(detail.tracks[0].reason, "Late night")
        XCTAssertEqual(detail.tracks[1].track.title, "Nested Song")
        XCTAssertEqual(detail.tracks[1].reason, "Similar BPM")

        let bareFlows = try Client.decoder.decode(FlowsResponse.self, from: Data(#"[{"id":"f1","name":"Drive","count":10}]"#.utf8))
        XCTAssertEqual(bareFlows.flows.count, 1)
        XCTAssertTrue(bareFlows.templates.isEmpty)

        let bridge = try Client.decoder.decode(
            BridgeResult.self,
            from: Data(#"{"tracks":[{"title":"A","video_id":"aaaaaaaaaaa"}],"source":"taste"}"#.utf8)
        )
        XCTAssertEqual(bridge.tracks.count, 1)
        XCTAssertEqual(bridge.source, "taste")

        let ytRow = #"[{"header":"YouTube Music","title":"Song","titleUrl":"https://music.youtube.com/watch?v=abc12345678","time":"2026-05-01T12:00:00Z"}]"#
        XCTAssertTrue(Export.isYouTubeTakeoutPath("Takeout/YouTube/history/watch-history.json"))
        XCTAssertFalse(Export.isYouTubeTakeoutPath("Takeout/YouTube/history/watch-history.html"))
        XCTAssertTrue(Export.isYouTubeTakeoutHistoryJSON(ytRow))
        XCTAssertFalse(Export.isYouTubeTakeoutHistoryJSON(#"[{"title":"Other"}]"#))
    }

    // MARK: Client+Aurral endpoints

    private final class MockProtocol: URLProtocol, @unchecked Sendable {
        nonisolated(unsafe) static var handler: ((URLRequest) throws -> (Int, Data))?
        override class func canInit(with request: URLRequest) -> Bool { true }
        override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
        override func startLoading() {
            guard let handler = Self.handler else { return }
            do {
                let (code, data) = try handler(request)
                let resp = HTTPURLResponse(url: request.url!, statusCode: code, httpVersion: nil, headerFields: ["Content-Type": "application/json"])!
                client?.urlProtocol(self, didReceive: resp, cacheStoragePolicy: .notAllowed)
                client?.urlProtocol(self, didLoad: data)
                client?.urlProtocolDidFinishLoading(self)
            } catch {
                client?.urlProtocol(self, didFailWithError: error)
            }
        }
        override func stopLoading() {}
    }

    func testClientAurralEndpointsAnd404Fallback() async throws {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.protocolClasses = [MockProtocol.self]
        let session = URLSession(configuration: cfg)
        let client = try Client(address: "http://tapedeck.test", token: "tok", session: session)

        MockProtocol.handler = { req in
            let path = req.url?.path ?? ""
            switch (req.httpMethod, path) {
            case ("GET", "/api/taste/exclusions"):
                return (200, Data(#"{"exclusions":[{"id":1,"kind":"track","target_id":"abc12345678"}]}"#.utf8))
            case ("GET", "/api/taste/blocklist"):
                return (200, Data(#"[{"id":2,"kind":"artist","key":"ar1","label":"Daft Punk"}]"#.utf8))
            case ("GET", "/api/flows"):
                return (200, Data(#"{"flows":[{"id":"f1","name":"Drive","count":15}],"templates":[{"id":"tpl1","name":"Focus"}]}"#.utf8))
            case ("POST", "/api/bridge"):
                return (200, Data(#"{"tracks":[{"title":"A","video_id":"aaaaaaaaaaa"}],"source":"graph"}"#.utf8))
            case ("GET", "/api/track/missing1234/smart-repeat"):
                return (404, Data(#"{"error":"not found"}"#.utf8))
            case ("GET", "/api/track/abc12345678/smart-repeat"):
                return (200, Data(#"{"available":true,"bpm":124,"beats":[1.0,2.0],"last_branch":90.0,"jumps":[{"enter":10.0,"exit":90.0,"distance":0.1}]}"#.utf8))
            default:
                return (200, Data(#"{"ok":true}"#.utf8))
            }
        }

        let exclusions = try await client.tasteExclusions()
        XCTAssertEqual(exclusions.count, 1)
        XCTAssertEqual(exclusions[0].targetId, "abc12345678")

        let blocklist = try await client.tasteBlocklist()
        XCTAssertEqual(blocklist.count, 1)
        XCTAssertEqual(blocklist[0].label, "Daft Punk")

        let flows = try await client.flows()
        XCTAssertEqual(flows.flows.count, 1)
        XCTAssertEqual(flows.templates.count, 1)

        let bridge = try await client.bridge(fromId: "aaaaaaaaaaa", toId: "bbbbbbbbbbb", length: 10)
        XCTAssertEqual(bridge.tracks.count, 1)

        let missingPlan = try await client.smartRepeat(videoId: "missing1234")
        XCTAssertFalse(missingPlan.available)

        let plan = try await client.smartRepeat(videoId: "abc12345678")
        XCTAssertTrue(plan.available)
        XCTAssertEqual(plan.lastBranch, 90.0)
        XCTAssertEqual(plan.jumps.count, 1)
    }
}
