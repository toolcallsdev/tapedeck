import AVFoundation
import MediaPlayer
import Observation
import TapeDeckKit

// The music half of an earlier iPhone player's AudioPlayer.swift, playing TapeDeck songs from `Client.streamURL`. Kept: loading a song,
// telling the engine what comes next, the engine's events, transport, the audio session, interruptions, unplugged headphones,
// a failed stream skipped with a notice, the stream-start check and the stream cache. Cut: audiobooks and podcasts,
// a second music server (scrobbles, favourites, saved queue), multi-server routing, downloads, shuffle, repeat, the sleep timer, loudness,
// playback speed and play reporting.

/// The app's one music player. Views read it from the environment: `@Environment(Player.self)`.
@MainActor @Observable
final class Player {
    /// The song playing (or paused) now.
    private(set) var current: Track?
    private(set) var isPlaying = false
    /// Seconds into the current song.
    private(set) var time: Double = 0
    private(set) var hasNext = false
    /// Moves on whenever the songs after the current one change, so a page listing them draws again.
    private(set) var queueRevision = 0
    private(set) var hasPrevious = false
    /// Goes up when a song runs out by itself. The sleep timer watches it: a song on repeat ends without `current` changing.
    private(set) var songsEnded = 0
    /// A short line about a song that was skipped or couldn't play; it clears itself.
    private(set) var notice: String?

    /// Seconds in the current song: the server's length (the stream's header can say twice that), else the item's.
    var duration: Double {
        if let d = current?.duration, d > 0 { return Double(d) }
        // Demo mode loads no stream, so a recorded song without a length would have none: it gets a typical one.
        if Self.demo, current != nil { return Self.demoLength }
        return music.itemDuration ?? 0
    }

    @ObservationIgnored let queue: PlayQueue
    @ObservationIgnored private let music: MusicEngine
    @ObservationIgnored private let cache: StreamCache
    @ObservationIgnored private let defaults: UserDefaults
    /// The signed-in server the songs stream from; set by `play`.
    @ObservationIgnored private(set) var client: Client?

    @ObservationIgnored private var lastTick: Double?
    @ObservationIgnored private var songListened = 0.0
    @ObservationIgnored private var cacheRequested = false
    /// Where the item is seeking to, and when the seek began, until the seek lands. The time observer can fire once more at
    /// the old position first; a seek that lands further than 1.5 s away is believed after `seekPatience`.
    @ObservationIgnored private var seekTarget: (to: Double, at: ContinuousClock.Instant)?
    private static let seekPatience: Duration = .seconds(2)
    @ObservationIgnored private var skipsInARow = 0
    /// The current song's item failed. A failed item never plays again: the song has to be loaded afresh.
    @ObservationIgnored private var loadFailed = false
    /// The song that was loaded a second time because its stream answered fine after it had failed.
    @ObservationIgnored private var retriedID: String?
    /// The song the server refused while it was queued, and why.
    @ObservationIgnored private var refused: (id: String, problem: String)?
    /// Songs whose length the server is being asked for.
    @ObservationIgnored private var askingLength: Set<String> = []
    @ObservationIgnored private var noticeTask: Task<Void, Never>?
    @ObservationIgnored private var startCheck: Task<Void, Never>?
    /// A call or Siri stopped the song, and it goes on by itself after that.
    @ObservationIgnored private(set) var resumeAfterInterruption = false
    /// The audio session must be (re)activated before the next play: at launch, after `stop()` and after an
    /// interruption or a media-services reset (Selfstream's `needsSessionActivation`). Activating talks to the audio
    /// server synchronously, so a play or resume pays for it only when it is needed, not on every tap.
    @ObservationIgnored private var needsSessionActivation = true
    @ObservationIgnored private var observers: [NSObjectProtocol] = []
    /// When the song began, going by the lock screen, which counts on by itself from the last `updateNowPlaying`.
    @ObservationIgnored var lockScreenStart = Date()
    /// The lock screen's cover, and the song it belongs to.
    @ObservationIgnored var artwork: (id: String, art: MPMediaItemArtwork)?

    init(queue: PlayQueue? = nil, music: MusicEngine? = nil, cache: StreamCache? = nil, defaults: UserDefaults = .standard) {
        self.queue = queue ?? QueueController()
        self.music = music ?? MusicEngine()
        self.cache = cache ?? .shared
        self.defaults = defaults
        self.music.onEvent = { [weak self] event in self?.handle(event) }
        let center = NotificationCenter.default
        observers.append(center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
            let type = (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt).flatMap(AVAudioSession.InterruptionType.init)
            let options = (note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt).map(AVAudioSession.InterruptionOptions.init) ?? []
            MainActor.assumeIsolated { self?.interrupted(type, options) }
        })
        observers.append(center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.needsSessionActivation = true }
        })
        observers.append(center.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] note in
            let reason = (note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt).flatMap(AVAudioSession.RouteChangeReason.init)
            MainActor.assumeIsolated {
                // Headphones unplugged: iOS already paused the player; keep our state honest. With the queue at its end, Autoplay's
                // next song must not start out loud either.
                if reason == .oldDeviceUnavailable, let self {
                    self.isPlaying ? self.pause() : self.queue.paused()
                    // Nor may the song that a call stopped, once the phone itself is all that is left. Headphones that stay change
                    // their kind of connection for a call, which may be reported the same way.
                    if Self.onBuiltInSpeaker { self.resumeAfterInterruption = false }
                }
                self?.prepareNext()   // AirPlay turns the crossfade off, so the route decides what is queued
            }
        })
        setupRemoteCommands()
        self.queue.player = self
        self.queue.onMoved = { [weak self] play in self?.queueMoved(play: play) }
        self.queue.onUpcoming = { [weak self] in self?.upcomingChanged() }
    }

    // MARK: Starting playback

    /// Plays `tracks[index]` at once, with the songs after it queued. Songs that can't stream are left out.
    func play(_ tracks: [Track], at index: Int, client: Client) {
        guard tracks.indices.contains(index), QueueController.playable(tracks[index]) else { return }
        self.client = client
        let start = tracks[..<index].filter(QueueController.playable).count
        queue.replace(with: tracks.filter(QueueController.playable), startAt: start, client: client)
        skipsInARow = 0   // a song you picked gets its own three tries
        loadCurrent()
        resume()   // activates the audio session if it needs it
    }

    /// "Play next" or "Add to queue" from a song's menu. With nothing playing, the song just plays.
    func enqueue(_ track: Track, next: Bool, client: Client) {
        guard QueueController.playable(track) else { return }
        guard current != nil, let queue = editableQueue else {
            play([track], at: 0, client: client)
            return
        }
        queue.enqueue(track, next: next)
    }

    /// The queue moved on by itself (an Autoplay answer at the end of the queue).
    private func queueMoved(play: Bool) {
        queueRevision += 1
        loadCurrent()
        if play { resume() } else if isPlaying { halt() }
    }

    /// Autoplay added songs behind the current one: hand the new next song to the engine.
    private func upcomingChanged() {
        queueRevision += 1
        hasNext = queue.canSkipForward
        prepareNext()
        updateNowPlaying()
    }

    /// Activates the audio session once; again only after `stop()`, an interruption or a media-services reset.
    private func activateAudioSession() {
        guard needsSessionActivation else { return }
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.playback, mode: .default, policy: .longFormAudio)
        do {
            try session.setActive(true)
            needsSessionActivation = false
        } catch {
            // Another app holds the audio: try again on the next play.
        }
    }

    /// Loads the queue's current song into the engine. It keeps playing if the player was playing.
    private func loadCurrent() {
        guard let track = queue.current, let song = deckSong(track, playing: true) else { stop(); return }
        queueRevision += 1
        songChanged(to: track)
        music.start(song, at: 0)
        if isPlaying { music.play() }
        watchStart(track)
        prepareNext()
        updateNowPlaying()
    }

    /// Loads the current song again and goes on where it stood.
    private func reload() {
        let resumeAt = time
        loadCurrent()
        if resumeAt > 0 { seek(to: resumeAt) }
    }

    /// Everything about a new current song that is not the audio: the clock, the buttons, the artwork.
    private func songChanged(to track: Track) {
        current = track
        time = 0
        lastTick = nil
        seekTarget = nil
        songListened = 0
        loadFailed = false
        if track.videoId != retriedID { retriedID = nil }
        if track.videoId != refused?.id { refused = nil }
        cacheRequested = false
        hasNext = queue.canSkipForward
        hasPrevious = queue.hasPrevious
        loadArtwork()
    }

    /// What the deck plays for a song: its kept copy if there is one, else the stream. `playing: false` (looking ahead) does
    /// not count as a play for the cache's order.
    private func deckSong(_ track: Track, playing: Bool) -> DeckSong? {
        guard let id = track.videoId, !id.isEmpty, let client else { return nil }
        let cached = DownloadStore.shared.file(for: id) ?? (playing ? cache.file(for: id) : cache.peek(id))   // a download plays first
        return DeckSong(id: id, url: cached ?? client.streamURL(id), end: StreamEndRules.end(serverDuration: track.duration))
    }

    /// Tells the engine which song follows the current one. Runs after every change to the queue or the audio route.
    private func prepareNext() {
        askLength(queue.current)
        askLength(queue.next)
        guard music.currentID != nil, !loadFailed else { return }
        let crossfade = PlaybackSettings.crossfade(defaults)
        guard crossfade > 0 || PlaybackSettings.isGapless(defaults), let next = queue.next, let song = deckSong(next, playing: false) else {
            music.prepare(next: nil, overlap: 0)
            return
        }
        let overlap = CrossfadeRules.overlap(trigger: .naturalEnd, setting: crossfade, outgoingDuration: duration,
                                             incomingDuration: Double(next.duration ?? 0), incomingReady: true, airPlay: Self.onAirPlay)
        music.prepare(next: song, overlap: overlap)
    }

    /// The server lists some songs without a length (a Home row, a like imported by an older server), and the stream's header can
    /// say twice the real one. So the server is asked for it, and the song ends there even if it is already playing. A download
    /// keeps the answer for when there is no connection.
    private func askLength(_ track: Track?) {
        guard !Self.demo, let track, (track.duration ?? 0) <= 0, let id = track.videoId, let client,
              askingLength.insert(id).inserted else { return }
        Task {
            defer { askingLength.remove(id) }
            var known = DownloadStore.shared.index.entry(id)?.track.duration
            if (known ?? 0) <= 0 { known = (try? await client.listenAlongTrack(id))?.duration }
            guard let length = known, let end = StreamEndRules.end(serverDuration: length) else { return }
            DownloadStore.shared.setLength(length, of: id)
            queue.setLength(length, of: id)
            if current?.videoId == id { current?.duration = length }
            music.setEnd(end, of: id)
            upcomingChanged()
        }
    }

    /// The phone is playing to an AirPlay speaker. Songs hand over gaplessly there; the two-player fade stays off.
    private static var onAirPlay: Bool {
        AVAudioSession.sharedInstance().currentRoute.outputs.contains { $0.portType == .airPlay }
    }

    /// The sound comes out of the phone itself.
    private static var onBuiltInSpeaker: Bool {
        AVAudioSession.sharedInstance().currentRoute.outputs.contains { $0.portType == .builtInSpeaker || $0.portType == .builtInReceiver }
    }

    // MARK: The engine's events

    private func handle(_ event: EngineEvent) {
        switch event {
        case .tick(let id, let seconds):
            guard id == current?.videoId else { return }
            if seconds > 2 { skipsInARow = 0 }   // a song is really playing: the server isn't blocked
            tick(seconds)
        case .advanced(_, let to, _):
            songAdvanced(to: to)
        case .ended(let id):
            guard id == current?.videoId else { return }
            songEnded()
        case .failed(let id):
            guard id == current?.videoId else { return }
            itemFailed()
        case .queuedFailed(let id):
            askAhead(id)
        }
    }

    /// The deck moved on to the queued song by itself (gapless or a crossfade).
    private func songAdvanced(to id: String) {
        songsEnded += 1
        queue.finished()
        queueRevision += 1
        guard let track = queue.current, track.videoId == id else { loadCurrent(); return }   // the queue disagrees: play its song
        _ = cache.file(for: id)   // a kept copy reached this way was only peeked at when queued; playing it counts
        songChanged(to: track)
        watchStart(track)
        prepareNext()
        updateNowPlaying()
    }

    /// A song reached its end with nothing queued behind it: the next song loads, or the queue stops at the end.
    private func songEnded() {
        songsEnded += 1
        if queue.finished() {
            loadCurrent()
        } else {
            halt()
            seek(to: 0)
        }
    }

    /// A song that can't load (a kept copy that won't play, a dead link) shouldn't leave the player silent.
    private func itemFailed() {
        guard let track = current, let id = track.videoId else { return }
        loadFailed = true
        if music.servicesWereReset {
            // Every player went down with iOS's media service: the song's file is fine and stays.
            halt()
            showNotice("iOS restarted its sound service. If Play stays silent, close Tapedeck and open it again.", seconds: 12)
            return
        }
        if let url = music.currentURL, url.isFileURL {
            cache.remove(id)   // a kept copy that won't play is forgotten, so the song streams instead
            DownloadStore.shared.remove(id)   // so is a download that won't play
            reload()
            return
        }
        explainFailure(track)
    }

    private func tick(_ seconds: Double) {
        // In demo mode the clock is `runDemoClock`'s; the failed stream's player would put it back to 0.
        guard !Self.demo, let track = current, seconds.isFinite else { return }
        if let seek = seekTarget {
            // A stale tick from before the seek landed, unless the seek has had its time and simply landed elsewhere.
            if abs(seconds - seek.to) > 1.5, seek.at.duration(to: .now) < Self.seekPatience { return }
            seekTarget = nil
        }
        if isPlaying, let last = lastTick, seconds > last, seconds - last < 5 { songListened += seconds - last }
        if isPlaying, seconds > 0.5 { startCheck?.cancel() }
        lastTick = seconds
        time = seconds
        // The first sound can come seconds after Play, and a song can wait for the network: the lock screen counted on meanwhile.
        if isPlaying, abs(Date().timeIntervalSince(lockScreenStart) - seconds) > 1 { updateNowPlaying() }
        if isPlaying, seconds > 0 { queue.playing() }
        queue.progress(position: seconds, duration: duration)
        // Safety net: the item's end time should have ended the song; if the stream runs on past it, end it here.
        if isPlaying, StreamEndRules.ranPastEnd(serverDuration: track.duration, at: seconds) {
            songEnded()
            return
        }
        fillCacheIfDue(track)
    }

    /// Once a streamed song has played for 10 s it is fetched again, over Wi-Fi only, and kept (see `StreamCache`).
    private func fillCacheIfDue(_ track: Track) {
        guard !cacheRequested, let id = track.videoId, let streamed = music.currentURL else { return }
        let limit = PlaybackSettings.cacheLimit(defaults)
        guard CacheRules.shouldCache(playedSeconds: songListened, isStream: !streamed.isFileURL,
                                     isCached: cache.peek(id) != nil, limitMB: limit) else { return }
        cacheRequested = true
        let protected = Set([queue.current?.videoId, queue.next?.videoId].compactMap { $0 })
        cache.fill(key: id, from: streamed, limitMB: limit, protected: protected)
    }

    // MARK: Transport

    func toggle() { isPlaying ? pause() : resume() }

    func resume() {
        guard current != nil else { return }
        activateAudioSession()
        if loadFailed { reload() }
        music.play()
        isPlaying = true
        runDemoClock()
        updateNowPlaying()
    }

    /// The listener, the sleep timer, a call or unplugged headphones: nothing starts by itself after this, until Play.
    func pause() {
        queue.paused()
        halt()
    }

    /// Nothing to play just now. Unlike after `pause`, a song that is still being looked for starts when it comes.
    func halt() {
        music.pause()
        isPlaying = false
        resumeAfterInterruption = false   // `interrupted` sets it after its own pause; any later pause is meant to last
        lastTick = nil
        updateNowPlaying()
    }

    func next() {
        guard queue.skipForward() else { return }
        loadCurrent()
    }

    /// Early in a song: the previous song. Later, or on the first song: back to the start of this one.
    func previous() {
        guard current != nil else { return }
        if TransportRules.restartsOnPrevious(time: time, hasPrevious: queue.hasPrevious) {
            seek(to: 0)
        } else {
            queue.skipBack()
            loadCurrent()
        }
    }

    func seek(to position: Double) {
        guard current != nil else { return }
        let target = min(max(0, position), max(duration, 0))
        seekTarget = (target, .now)
        music.seek(to: target)
        time = target
        lastTick = nil
        updateNowPlaying()
    }

    /// Stops and forgets the queue (signing out). The kept songs go too, so the next account can't play this one's.
    func stop() {
        startCheck?.cancel()
        music.stop()
        queue.clear()
        cache.clear(protected: [])
        current = nil
        isPlaying = false
        time = 0
        hasNext = false
        hasPrevious = false
        artwork = nil
        clearNowPlaying()
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        needsSessionActivation = true
    }

    // MARK: Interruptions

    /// A call or Siri pauses; when it ends and iOS says to, the song carries on.
    private func interrupted(_ type: AVAudioSession.InterruptionType?, _ options: AVAudioSession.InterruptionOptions) {
        guard current != nil else { return }
        if type == .began {
            needsSessionActivation = true
            if isPlaying { pause(); resumeAfterInterruption = true } else { queue.paused() }
        }
        // Without `shouldResume` the music stays off, as after any other pause.
        if type == .ended, resumeAfterInterruption { options.contains(.shouldResume) ? resume() : queue.paused() }
        if type == .ended { resumeAfterInterruption = false }
    }

    // MARK: Failures

    func showNotice(_ text: String, seconds: Double = 6) {
        notice = text
        noticeTask?.cancel()
        noticeTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled, self?.notice == text else { return }
            self?.notice = nil
        }
    }

    /// The toast showing `notice` timed out or was dismissed.
    func clearNotice() {
        noticeTask?.cancel()
        notice = nil
    }

    /// Skip to the next song with a notice; stop after three in a row, at the end of the queue, or to wait for the friend's next song.
    /// When the server can't be reached, only a song that is on the phone can follow; without one this song stays, for Play.
    private func streamFailed(_ track: Track, _ problem: String, reached: Bool) {
        let later = upcoming
        let kept = reached ? nil : later.firstIndex { deckSong($0, playing: false)?.url.isFileURL == true }
        let follows = reached ? queue.canSkipForward : kept != nil
        switch TransportRules.failureAction(hasNext: follows && !queue.holdsAtEnd, skippedInARow: skipsInARow) {
        case .skip:
            skipsInARow += 1
            if let kept {
                showNotice("\(problem) Playing “\(later[kept].title)”, which is on this iPhone.")
                editableQueue?.jumpUpcoming(kept)
            } else {
                showNotice("Skipped “\(track.title)”. \(problem)")
                next()
            }
        case .stop:
            skipsInARow = 0
            showNotice("Couldn't play “\(track.title)”. \(problem)", seconds: 12)
            halt()
        }
    }

    /// Debug builds launched with `-TapedeckDemo` have no server, so every stream fails. The demo keeps the song as
    /// playing instead of stopping it, so the capsule and Now Playing can be looked at in their playing state.
    private static let demo: Bool = {
        #if DEBUG
        return ProcessInfo.processInfo.arguments.contains("-TapedeckDemo")
        #else
        return false
        #endif
    }()

    /// Demo mode streams nothing, so nothing moves the clock: it runs here, a second a second while playing, so the
    /// capsule's progress line and Now Playing's seek bar can be looked at part way through a song. It is the only
    /// thing that moves `time` in demo mode (`tick` ignores the engine there), and `duration` is never 0 while a song
    /// is loaded, so 30 s after a tap on a song the capsule's line is about a sixth filled.
    private static let demoLength: Double = 180
    @ObservationIgnored private var demoClock: Task<Void, Never>?
    private func runDemoClock() {
        guard Self.demo, demoClock == nil else { return }
        demoClock = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard let self else { return }
                if self.isPlaying, self.current != nil { self.time = min(self.time + 1, self.duration) }
            }
        }
    }

    /// Asks the stream why it failed: the server's own words, or "can't reach the server". If it answers fine by now the song is
    /// loaded once more, and skipped only when that fails too. A paused song stays where it is: Play loads it again.
    private func explainFailure(_ track: Track) {
        guard !Self.demo, isPlaying, let id = track.videoId, let client else { return }
        if let known = refused, known.id == id, time < 0.5 {
            refused = nil
            streamFailed(track, known.problem, reached: true)
            return
        }
        Task {
            let (problem, reached) = (try? await Self.streamProblem(client, id)) ?? ("Can't reach the server.", false)
            guard current?.videoId == id, loadFailed, isPlaying else { return }
            if problem == nil, retriedID != id {
                retriedID = id
                reload()
            } else {
                streamFailed(track, problem ?? "It didn't load.", reached: reached)
            }
        }
    }

    /// The next song won't load. The server is asked why while this one still plays, so that the song after it starts at once when
    /// it fails again at its turn: iOS may stop an app that has gone silent in the background before an answer comes.
    private func askAhead(_ id: String) {
        guard !Self.demo, let client else { return }
        Task {
            if let said = try? await Self.streamProblem(client, id), said.reached, let problem = said.problem { refused = (id, problem) }
        }
    }

    /// A stream that hasn't produced half a second of audio 20 s after it started is checked once. Without a connection it is left
    /// alone: the song may still start when the signal is back.
    private func watchStart(_ track: Track) {
        startCheck?.cancel()
        guard !Self.demo, let id = track.videoId, let client, music.currentURL?.isFileURL == false else { return }
        startCheck = Task { [weak self] in
            try? await Task.sleep(for: .seconds(20))
            guard !Task.isCancelled, let self, self.current?.videoId == id, self.isPlaying, self.time < 0.5 else { return }
            guard let said = try? await Self.streamProblem(client, id), let problem = said.problem, !Task.isCancelled,
                  self.current?.videoId == id, self.isPlaying, self.time < 0.5 else { return }
            self.streamFailed(track, problem, reached: said.reached)
        }
    }

    /// Asks the stream for its first bytes to learn why it won't play. No problem: it answers fine. Throws without a connection. An
    /// address that is dead from here (the home address on mobile data) only shows as a timeout, like a slow song: `reached` is false.
    nonisolated static func streamProblem(_ client: Client, _ id: String) async throws -> (problem: String?, reached: Bool) {
        var req = URLRequest(url: client.streamURL(id), timeoutInterval: 25)
        req.setValue("bytes=0-1", forHTTPHeaderField: "Range")
        do {
            let (data, response) = try await URLSession.shared.data(for: req)
            let code = (response as? HTTPURLResponse)?.statusCode ?? 0
            return (code < 400 ? nil : TransportRules.errorMessage(status: code, body: data), true)
        } catch let error as URLError where error.code == .timedOut {
            let alive = (try? await client.health()) != nil
            return (alive ? "The server didn't start the stream in time." : "Can't reach the server.", alive)
        }
    }
}
