import Foundation
import Observation
import TapeDeckKit
@MainActor @Observable
final class NowPlayingModel {
    private(set) var sleep: SleepTimer?
    @ObservationIgnored private var sleepTask: Task<Void, Never>?
    @ObservationIgnored private var sleepSong: (id: String, time: Double, duration: Double)?
    @ObservationIgnored private var watchingSong = false
    @ObservationIgnored private weak var player: Player?
    private static let endWindow = Double(CrossfadeRules.range.upperBound) + 1
    init(player: Player) { self.player = player }
    // MARK: Sleep timer

    /// Starts a sleep timer, or turns it off (nil). It needs a playing song: the timer watches the player.
    func setSleep(_ choice: Sleep?) {
        endSleep()
        guard let choice, let player, let id = player.current?.videoId else { return }
        sleep = SleepTimer.start(choice, now: Date())
        sleepSong = (id, player.time, player.duration)
        sleepTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                if Task.isCancelled { return }
                sleepTick()
            }
        }
        watchSong()
    }

    /// "The end of this song" hears of a new song the moment the player has it, not a quarter second later, so
    /// the next song is paused before it is heard.
    private func watchSong() {
        guard sleep == .endOfSong, !watchingSong, let player else { return }
        watchingSong = true
        withObservationTracking {
            _ = player.current
        } onChange: { [weak self] in
            Task { @MainActor in
                self?.watchingSong = false
                self?.sleepTick()
                self?.watchSong()
            }
        }
    }

    private func endSleep() {
        sleepTask?.cancel()
        sleepTask = nil
        sleepSong = nil
        sleep = nil
    }

    /// One look at the running timer, four times a second (the Mac app does this on its playback tick).
    private func sleepTick() {
        guard let timer = sleep, let player, let seen = sleepSong, let current = player.current?.videoId else {
            endSleep()   // nothing is queued any more
            return
        }
        switch timer {
        case .at:
            // The Mac app also fades the last `SleepTimer.fade` seconds. That needs a volume setter on `Player`;
            // until it has one the song stops without the fade.
            if timer.step(now: Date()) == .stop {
                player.pause()
                endSleep()
                return
            }
        case .endOfSong:
            // A song whose length isn't known yet has not really started: leaving it is a skip, not its end.
            let nearEnd = seen.duration > 0 && seen.time >= seen.duration - Self.endWindow
            if current != seen.id, nearEnd {
                // The song ran out and the next one started by itself: hold it, paused, until Play.
                player.pause()
                endSleep()
                return
            }
            if current == seen.id, nearEnd, seen.time > 1, !player.isPlaying, player.time < 1 {
                // The last song of the queue ended; the player stopped by itself.
                endSleep()
                return
            }
            // A song changed earlier than that was skipped by the listener: "this song" is now the new one.
        }
        sleepSong = (current, player.time, player.duration)
    }
}
