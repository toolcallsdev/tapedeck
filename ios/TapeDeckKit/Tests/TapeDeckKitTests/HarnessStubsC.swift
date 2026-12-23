import Foundation
@testable import TapeDeckKit

let MPMediaItemPropertyTitle = "title", MPMediaItemPropertyArtist = "artist", MPMediaItemPropertyAlbumTitle = "album", MPMediaItemPropertyArtwork = "artwork"
let MPMediaItemPropertyPlaybackDuration = "duration", MPNowPlayingInfoPropertyElapsedPlaybackTime = "elapsed", MPNowPlayingInfoPropertyPlaybackRate = "rate"
let MPNowPlayingInfoPropertyDefaultPlaybackRate = "defaultRate", MPNowPlayingInfoPropertyMediaType = "media"
enum MPNowPlayingInfoMediaType: UInt { case audio = 1 }

/// The lock screen: it counts on by itself from what it was told last.
@MainActor final class MPNowPlayingInfoCenter {
    enum State { case playing, paused, stopped }
    private static let one = MPNowPlayingInfoCenter()
    static func `default`() -> MPNowPlayingInfoCenter { one }
    var told = 0
    private var at = Date()
    var nowPlayingInfo: [String: Any]? { didSet { told += 1; at = Date() } }
    var playbackState = State.stopped
    var shows: Double { (nowPlayingInfo!["elapsed"] as! Double) + (nowPlayingInfo!["rate"] as! Double) * Date().timeIntervalSince(at) }
}
@MainActor final class MPRemoteCommandCenter {
    final class Command { var isEnabled = false }
    private static let one = MPRemoteCommandCenter()
    static func shared() -> MPRemoteCommandCenter { one }
    let playCommand = Command(), pauseCommand = Command(), togglePlayPauseCommand = Command(), nextTrackCommand = Command()
    let previousTrackCommand = Command(), changePlaybackPositionCommand = Command()
}

/// The server's radio: it answers when the test says so.
@MainActor struct Browse {
    static var asked: [String: CheckedContinuation<[Track], any Error>] = [:]
    init(session: Session) {}
    func radio(_ id: String) async throws -> [Track] { try await withCheckedThrowingContinuation { Self.asked[id] = $0 } }
    static func message(_ error: any Error) -> String { "\(error)" }
}
