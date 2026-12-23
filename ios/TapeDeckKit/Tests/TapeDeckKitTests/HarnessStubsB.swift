import Foundation
import Observation
@testable import TapeDeckKit

@MainActor @Observable final class Session {
    private(set) var client: Client?
    var demoFeed: Feed?
    init(client: Client?) { self.client = client }
    var signedIn: Bool { client?.token != nil }
    func signedOut() { client = nil }
}
enum DebugLaunch { static func value(_ name: String) -> String? { nil } }
func errorWords(_ error: any Error) -> String { "\(error)" }

/// The friend's end of the Listen Along stream.
@MainActor enum Friend {
    static var line: AsyncStream<FollowUpdate>.Continuation?
    static var now: UInt64 = 0
    static func updates() -> AsyncStream<FollowUpdate> {
        let (stream, continuation) = AsyncStream<FollowUpdate>.makeStream()
        line = continuation
        return stream
    }
    static func plays(_ id: String, at seconds: Double, paused: Bool = false) {
        now += 1
        let frame = FollowFrame(itemId: id, serverNowMs: now, positionMs: UInt64(seconds * 1000), durationMs: 200_000, paused: paused)
        line?.yield(FollowUpdate(event: .activity(frame), at: .now))
    }
    static func stops() { line?.yield(FollowUpdate(event: .ended, at: .now)) }
}
