import Foundation
import TapeDeckKit
extension Player {
    func updateNowPlaying() {
        guard let track = current else { clearNowPlaying(); return }
        lockScreenStart = Date().addingTimeInterval(-time)
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: track.title,
            MPMediaItemPropertyArtist: track.artistLine,
            MPMediaItemPropertyPlaybackDuration: duration,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: time,
            MPNowPlayingInfoPropertyPlaybackRate: isPlaying ? 1.0 : 0.0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
        ]
        if let album = track.album, !album.isEmpty { info[MPMediaItemPropertyAlbumTitle] = album }
        if let artwork, artwork.id == track.videoId { info[MPMediaItemPropertyArtwork] = artwork.art }
        let center = MPNowPlayingInfoCenter.default()
        center.nowPlayingInfo = info
        center.playbackState = isPlaying ? .playing : .paused
        let c = MPRemoteCommandCenter.shared()
        c.nextTrackCommand.isEnabled = hasNext
        c.previousTrackCommand.isEnabled = true
        for command in [c.playCommand, c.pauseCommand, c.togglePlayPauseCommand, c.changePlaybackPositionCommand] {
            command.isEnabled = true
        }
    }
    func clearNowPlaying() {
        let center = MPNowPlayingInfoCenter.default()
        center.nowPlayingInfo = nil
        center.playbackState = .stopped
        let c = MPRemoteCommandCenter.shared()
        for command in [c.playCommand, c.pauseCommand, c.togglePlayPauseCommand, c.nextTrackCommand, c.previousTrackCommand,
                        c.changePlaybackPositionCommand] {
            command.isEnabled = false
        }
    }
}
