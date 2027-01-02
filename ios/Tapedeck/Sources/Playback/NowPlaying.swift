import MediaPlayer
import TapeDeckKit
import UIKit

// The lock screen, Control Center and headphone buttons. Ported from the "Lock screen" part of an earlier iPhone player,
// for songs and books. That player's other remote commands were only speed, shuffle and repeat; they are switched off here,
// and the queue lane can turn shuffle and repeat back on.

extension Player {
    /// Puts the current song's cover on the lock screen. It is the same 600 px URL the mini player and Now Playing
    /// show, through the same `CoverLoader`, so it is fetched once and is usually already in memory.
    func loadArtwork() {
        guard let track = current, let id = track.playID, artwork?.id != id else { return }
        artwork = nil
        guard let cover = track.cover, let client else { return }
        let url = client.coverURL(cover, px: NowPlayingModel.coverPx)
        Task {
            guard let image = await CoverLoader.shared.load(url), current?.playID == id else { return }
            let art = await Task.detached(priority: .utility) {
                Self.makeArtwork(Self.resizeArtworkForNowPlaying(image))
            }.value
            guard current?.playID == id else { return }
            artwork = (id, art)
            updateNowPlaying()
        }
    }

    /// Caps lock-screen artwork to at most `maxDimension × maxDimension` pixels (512 px) and compact JPEG backing
    /// before handing it to `MPNowPlayingInfoCenter`, avoiding oversized MediaPlayer IPC payloads.
    nonisolated static func resizeArtworkForNowPlaying(_ image: UIImage, maxDimension: CGFloat = 512) -> UIImage {
        let pixelW = image.size.width * image.scale
        let pixelH = image.size.height * image.scale
        let maxEdge = max(pixelW, pixelH)
        guard maxEdge > 0 else { return image }

        let targetSize: CGSize
        if maxEdge > maxDimension {
            let scale = maxDimension / maxEdge
            targetSize = CGSize(
                width: max(1, (pixelW * scale).rounded()),
                height: max(1, (pixelH * scale).rounded())
            )
        } else {
            targetSize = CGSize(width: max(1, pixelW.rounded()), height: max(1, pixelH.rounded()))
        }

        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        let rendered = UIGraphicsImageRenderer(size: targetSize, format: format).image { _ in
            image.draw(in: CGRect(origin: .zero, size: targetSize))
        }
        if let jpeg = rendered.jpegData(compressionQuality: 0.85),
           let compact = UIImage(data: jpeg, scale: 1) {
            return compact
        }
        return rendered
    }

    /// MediaPlayer calls the request handler on a background queue; it must not be MainActor-isolated.
    nonisolated private static func makeArtwork(_ image: UIImage) -> MPMediaItemArtwork {
        let capped = (max(image.size.width * image.scale, image.size.height * image.scale) > 512)
            ? resizeArtworkForNowPlaying(image)
            : image
        return MPMediaItemArtwork(boundsSize: capped.size) { @Sendable _ in capped }
    }

    /// Title, artist, album, length, position and cover for the lock screen. iOS moves the position on by itself from the rate,
    /// so this runs on changes (a new song, play, pause, seek) and when the sound turns out to be behind, not on every tick.
    func updateNowPlaying() {
        guard let track = current else { clearNowPlaying(); return }
        lockScreenStart = Date().addingTimeInterval(-time / playRate)
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: track.title,
            MPMediaItemPropertyArtist: line,
            MPMediaItemPropertyPlaybackDuration: duration,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: time,
            MPNowPlayingInfoPropertyPlaybackRate: isPlaying ? playRate : 0.0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: playRate,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
        ]
        if let album = track.album, !album.isEmpty { info[MPMediaItemPropertyAlbumTitle] = album }
        if let artwork, artwork.id == track.playID { info[MPMediaItemPropertyArtwork] = artwork.art }
        let center = MPNowPlayingInfoCenter.default()
        center.nowPlayingInfo = info
        center.playbackState = isPlaying ? .playing : .paused
        let c = MPRemoteCommandCenter.shared()
        // In a book the two buttons beside Play jump. iOS shows them only while the track buttons are off.
        let book = track.book != nil
        c.nextTrackCommand.isEnabled = hasNext && !book
        c.previousTrackCommand.isEnabled = !book
        c.skipBackwardCommand.isEnabled = book
        c.skipForwardCommand.isEnabled = book
        syncAudiobookSkipIntervals()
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
                        c.skipBackwardCommand, c.skipForwardCommand, c.changePlaybackPositionCommand] {
            command.isEnabled = false
        }
    }

    /// Runs `work` on the main thread: at once when MediaPlayer already called on it, else on the next turn of the main queue.
    /// `MainActor.assumeIsolated` alone would trap when a handler arrives on another thread.
    nonisolated static func onMain(_ player: Player?, _ work: @escaping @MainActor @Sendable (Player) -> Void) {
        guard let player else { return }
        if Thread.isMainThread {
            MainActor.assumeIsolated { work(player) }
        } else {
            DispatchQueue.main.async { MainActor.assumeIsolated { work(player) } }
        }
    }

    func syncAudiobookSkipIntervals() {
        let c = MPRemoteCommandCenter.shared()
        c.skipBackwardCommand.preferredIntervals = [NSNumber(value: soundSettings.audiobookRewindSeconds)]
        c.skipForwardCommand.preferredIntervals = [NSNumber(value: soundSettings.audiobookForwardSeconds)]
    }

    /// Registered once. Track buttons win over skip buttons on the lock screen, so `updateNowPlaying` switches on only the pair that
    /// fits what plays; speed, shuffle, repeat and the heart are off.
    func setupRemoteCommands() {
        let c = MPRemoteCommandCenter.shared()
        c.playCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.resume() }; return .success }
        c.pauseCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.pause() }; return .success }
        c.togglePlayPauseCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.toggle() }; return .success }
        c.nextTrackCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.next() }; return .success }
        c.previousTrackCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.previous() }; return .success }
        syncAudiobookSkipIntervals()
        c.skipBackwardCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.previous() }; return .success }
        c.skipForwardCommand.addTarget { [weak self] _ in Player.onMain(self) { $0.next() }; return .success }
        c.changePlaybackPositionCommand.addTarget { [weak self] e in
            guard let e = e as? MPChangePlaybackPositionCommandEvent else { return .commandFailed }
            let position = e.positionTime
            Player.onMain(self) { $0.seek(to: position) }
            return .success
        }
        for command in [c.seekForwardCommand, c.seekBackwardCommand,
                        c.changePlaybackRateCommand, c.changeShuffleModeCommand, c.changeRepeatModeCommand, c.likeCommand,
                        c.dislikeCommand, c.bookmarkCommand] {
            command.isEnabled = false
        }
        clearNowPlaying()
    }
}
