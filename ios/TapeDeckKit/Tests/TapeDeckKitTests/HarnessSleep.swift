import Foundation
import Observation
import TapeDeckKit
@MainActor @Observable
final class NowPlayingModel {
    private(set) var sleep: SleepTimer?
    @ObservationIgnored private var sleepTask: Task<Void, Never>?
    @ObservationIgnored private var endsBefore = 0
    @ObservationIgnored private var watchingSong = false
    @ObservationIgnored private weak var player: Player?
    init(player: Player) { self.player = player }
    // MARK: Sleep timer

    /// Starts a sleep timer, or turns it off (nil). It needs a playing song: the timer watches the player.
    func setSleep(_ choice: Sleep?) {
        endSleep()
        guard let choice, let player, player.current != nil else { return }
        sleep = SleepTimer.start(choice, now: Date())
        endsBefore = player.songsEnded
        sleepTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                if Task.isCancelled { return }
                sleepTick()
            }
        }
        watchSong()
    }

    /// The end of "this song" is noticed at once, not a quarter second later, so the next song is paused before it is
    /// heard.
    private func watchSong() {
        guard sleep == .endOfSong, !watchingSong, let player else { return }
        watchingSong = true
        withObservationTracking {
            _ = player.songsEnded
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
        sleep = nil
    }

    /// One look at the running timer, four times a second (the Mac app does this on its playback tick).
    private func sleepTick() {
        guard let timer = sleep, let player, player.current != nil else {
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
            }
        case .endOfSong:
            // The song ran out: what started after it, or itself on repeat, waits, paused, until Play. A song the listener
            // skipped did not: "this song" is now the new one.
            if player.songsEnded != endsBefore {
                player.pause()
                endSleep()
            }
        }
    }
}
