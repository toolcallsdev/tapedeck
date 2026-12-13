import MediaPlayer
import TapeDeckKit
import UIKit

// The lock screen, Control Center and headphone buttons. Ported from the "Lock screen" part of an earlier iPhone player,
// music only. That player's other remote commands were only speed (books), shuffle and repeat; none of them applies yet,
// so those commands are switched off here and the queue lane can turn shuffle and repeat back on.

extension Player {
    /// Fetches the current song's cover through the server and puts it on the lock screen.
    func loadArtwork() {
        guard let track = current, let id = track.videoId, artwork?.id != id else { return }
        artwork = nil
        guard let cover = track.cover, let client else { return }
        let url = client.coverURL(cover, px: 600)
        Task {
            guard let (data, _) = try? await URLSession.shared.data(from: url), let image = UIImage(data: data),
                  current?.videoId == id else { return }
            artwork = (id, Self.makeArtwork(image))
            updateNowPlaying()
        }
    }

    /// MediaPlayer calls the request handler on a background queue; it must not be MainActor-isolated.
    nonisolated private static func makeArtwork(_ image: UIImage) -> MPMediaItemArtwork {
        MPMediaItemArtwork(boundsSize: image.size) { @Sendable _ in image }
    }

    /// Title, artist, album, length, position and cover for the lock screen. iOS moves the position on by itself from the rate,
    /// so this runs on changes (a new song, play, pause, seek), not on every tick.
    func updateNowPlaying() {
        guard let track = current else { clearNowPlaying(); return }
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

    /// Registered once. The lock screen shows any command that has a handler, and track buttons win over skip buttons, so
    /// only track buttons get handlers; seconds-skips, speed, shuffle, repeat and the heart are off.
    func setupRemoteCommands() {
        let c = MPRemoteCommandCenter.shared()
        c.playCommand.addTarget { [weak self] _ in MainActor.assumeIsolated { self?.resume() }; return .success }
        c.pauseCommand.addTarget { [weak self] _ in MainActor.assumeIsolated { self?.pause() }; return .success }
        c.togglePlayPauseCommand.addTarget { [weak self] _ in MainActor.assumeIsolated { self?.toggle() }; return .success }
        c.nextTrackCommand.addTarget { [weak self] _ in MainActor.assumeIsolated { self?.next() }; return .success }
        c.previousTrackCommand.addTarget { [weak self] _ in MainActor.assumeIsolated { self?.previous() }; return .success }
        c.changePlaybackPositionCommand.addTarget { [weak self] e in
            guard let e = e as? MPChangePlaybackPositionCommandEvent else { return .commandFailed }
            MainActor.assumeIsolated { self?.seek(to: e.positionTime) }
            return .success
        }
        for command in [c.skipForwardCommand, c.skipBackwardCommand, c.seekForwardCommand, c.seekBackwardCommand,
                        c.changePlaybackRateCommand, c.changeShuffleModeCommand, c.changeRepeatModeCommand, c.likeCommand,
                        c.dislikeCommand, c.bookmarkCommand] {
            command.isEnabled = false
        }
        clearNowPlaying()
    }
}
