import AVFoundation
import MediaPlayer
import Observation
import os
import TapeDeckKit
import UIKit

// The music half of an earlier iPhone player's AudioPlayer.swift, playing TapeDeck songs from `Client.streamURL`. Kept: loading a song,
// telling the engine what comes next, the engine's events, transport, the audio session, interruptions, unplugged headphones,
// a failed stream skipped with a notice, the stream-start check and the stream cache. Audiobooks and podcasts play here too, by
// TapeDeckKit's `BookPlaces` (see "Books" below). Cut: a second music server (scrobbles, favourites, saved queue), multi-server
// routing, downloads, shuffle, repeat, the sleep timer, loudness, a song's playback speed and play reporting.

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

    /// The chapter of the book that plays, by its number in `Book.chapters`.
    private(set) var chapterIndex: Int?
    /// How fast books play. Songs always play at 1.
    private(set) var speed = 1.0
    /// Technical audio format of the currently playing song or stream (e.g. `"AAC 128 kbps"`, `"FLAC 44.1kHz"`).
    private(set) var streamFormat: StreamFormatInfo?
    /// Human-readable origin of the current queue (e.g. album or playlist title), set optionally by `play(..., context:)`.
    private(set) var queueContextTitle: String?

    /// Seconds in the current song: the server's length (the stream's header can say twice that), else the item's. Of a book: the whole
    /// book, however many files it has, and `time` counts in it too.
    var duration: Double {
        if let book = current?.book { return book.duration }
        if let d = current?.duration, d > 0 { return Double(d) }
        // Demo mode loads no stream, so a recorded song without a length would have none: it gets a typical one.
        if Self.demo, current != nil { return Self.demoLength }
        return music.itemDuration ?? 0
    }

    @ObservationIgnored let queue: PlayQueue
    @ObservationIgnored private let music: MusicEngine
    @ObservationIgnored private let cache: StreamCache
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored let soundSettings: SoundSettings
    /// The signed-in server the songs stream from; set by `play`.
    @ObservationIgnored private(set) var client: Client?
    /// How the book that is open plays, and when its place is told.
    @ObservationIgnored private var places = BookPlaces()
    /// Who chose the book: a place the server refuses can end the sign-in.
    @ObservationIgnored private weak var session: Session?
    /// Where the book broke off when it was last loaded again by itself.
    @ObservationIgnored private var retriedAt: Double?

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
    @ObservationIgnored private var metadataTask: Task<Void, Never>?
    @ObservationIgnored private var crossfadeCueTask: Task<Void, Never>?
    /// Per-track ReplayGain / R128 metadata cached on the main actor for immediate gain calculation.
    @ObservationIgnored private var loudnessByID: [String: LoudnessMeta] = [:]
    /// When the current audiobook was paused, for optional auto-rewind on resume after ≥ 5 s.
    @ObservationIgnored private var audiobookPausedAt: Date?
    /// Track IDs currently holding reader leases in `DownloadStore.shared` so deletes defer while open.
    @ObservationIgnored private var leasedDownloadIDs: Set<String> = []
    /// The app was silent in the background since its last `wake`.
    @ObservationIgnored private var mayHaveSlept = false
    /// A call or Siri stopped the song, and it goes on by itself after that.
    @ObservationIgnored private(set) var resumeAfterInterruption = false
    /// The audio session must be (re)activated before the next play: at launch, after `stop()` and after an
    /// interruption or a media-services reset (Selfstream's `needsSessionActivation`). Activating talks to the audio
    /// server synchronously, so a play or resume pays for it only when it is needed, not on every tap.
    @ObservationIgnored private var needsSessionActivation = true
    @ObservationIgnored private var observers: [NSObjectProtocol] = []
    @ObservationIgnored private let logger = Logger(subsystem: Bundle.main.bundleIdentifier ?? "tapedeck", category: "player")
    /// When the song began, going by the lock screen, which counts on by itself from the last `updateNowPlaying`.
    @ObservationIgnored var lockScreenStart = Date()
    /// The lock screen's cover, and the song it belongs to.
    @ObservationIgnored var artwork: (id: String, art: MPMediaItemArtwork)?

    init(queue: PlayQueue? = nil, music: MusicEngine? = nil, cache: StreamCache? = nil, defaults: UserDefaults = .standard,
         soundSettings: SoundSettings? = nil) {
        self.queue = queue ?? QueueController()
        self.music = music ?? MusicEngine()
        self.cache = cache ?? .shared
        self.defaults = defaults
        self.soundSettings = soundSettings ?? (defaults === UserDefaults.standard ? SoundSettings.shared : SoundSettings(defaults: defaults))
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
        observers.append(center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.run(self.places.background(now: .now))
                if !self.isPlaying { self.mayHaveSlept = true }
            }
        })
        observers.append(center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.wake() }
        })
        observers.append(center.addObserver(forName: SoundSettings.didChangeNotification, object: self.soundSettings, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.applySoundSettings(reprepare: true) }
        })
        SongStarts.shared.onKept = { [weak self] id in
            guard let self, self.queue.next?.videoId == id else { return }
            self.prepareNext()
        }
        speed = defaults.object(forKey: Self.speedKey) as? Double ?? 1
        run(places.setSpeed(speed))
        configureAudioSession()
        setupRemoteCommands()
        applySoundSettings(reprepare: false)
        self.queue.player = self
        self.queue.onMoved = { [weak self] play in self?.queueMoved(play: play) }
        self.queue.onUpcoming = { [weak self] in self?.upcomingChanged() }
    }

    // MARK: Starting playback

    /// Plays `tracks[index]` at once, with the songs after it queued. Songs that can't stream are left out.
    func play(_ tracks: [Track], at index: Int, client: Client, context: String? = nil) {
        guard tracks.indices.contains(index), QueueController.playable(tracks[index]) else { return }
        self.client = client
        let trimmedContext = context?.trimmingCharacters(in: .whitespacesAndNewlines)
        queueContextTitle = (trimmedContext?.isEmpty == false) ? trimmedContext : nil
        let start = tracks[..<index].filter(QueueController.playable).count
        queue.replace(with: tracks.filter(QueueController.playable), startAt: start, client: client)
        skipsInARow = 0   // a song you picked gets its own three tries
        activateAudioSession()
        loadCurrent()
        resume()
    }

    /// "Play next" or "Add to queue" from a song's menu. With nothing playing, the song just plays.
    func enqueue(_ track: Track, next: Bool, client: Client, context: String? = nil) {
        guard QueueController.playable(track) else { return }
        guard current != nil, let queue = editableQueue else {
            play([track], at: 0, client: client, context: context)
            return
        }
        queue.enqueue(track, next: next)
    }

    /// The queue moved on by itself (an Autoplay answer at the end of the queue).
    private func queueMoved(play: Bool) {
        queueRevision += 1
        if play { activateAudioSession() }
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

    /// Declares long-form playback and multichannel/spatial capability before any item loads, without taking audio focus yet.
    /// `setSupportsMultichannelContent(true)` is required for Now Playing `.longFormAudio` apps so iOS Control Center offers
    /// Spatial Audio / Spatialize Stereo on AirPods instead of "Not Available".
    private func configureAudioSession() {
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .default, policy: .longFormAudio)
        } catch {
            logger.error("audio session setCategory failed: \(error.localizedDescription, privacy: .public)")
        }
        do {
            try session.setSupportsMultichannelContent(true)
        } catch {
            logger.error("audio session setSupportsMultichannelContent failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    /// Activates the audio session once; again only after `stop()`, an interruption or a media-services reset.
    private func activateAudioSession() {
        guard needsSessionActivation else { return }
        configureAudioSession()
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setActive(true)
            needsSessionActivation = false
            let spatial = session.currentRoute.outputs.contains(where: \.isSpatialAudioEnabled)
            logger.info("audio session active: policy=\(session.routeSharingPolicy.rawValue) multichannel=\(session.supportsMultichannelContent) spatial=\(spatial)")
        } catch {
            // Another app holds the audio: try again on the next play.
            logger.warning("audio session setActive failed: \(error.localizedDescription, privacy: .public)")
        }
    }

    /// Silent in the background, iOS puts the app to sleep and takes the kept starts' socket. Play on the lock screen or in the car wakes
    /// it without bringing it to the front.
    private func wake() {
        guard mayHaveSlept else { return }
        mayHaveSlept = false
        SongStarts.shared.reopen()
    }

    /// Loads the queue's current song into the engine. It keeps playing if the player was playing.
    private func loadCurrent() {
        wake()
        if let book = queue.current?.book { openBook(book); return }
        run(places.leave(now: .now))
        guard let track = queue.current, let song = deckSong(track, playing: true) else { stop(); return }
        queueRevision += 1
        songChanged(to: track)
        music.start(song, at: 0)
        if isPlaying {
            soundFirst()
            music.play()
        }
        watchStart(track)
        inspectCurrentTrackMetadata(track: track, loadedURL: song.url)
        prepareNext()
        updateNowPlaying()
    }

    /// A song that is about to start from the network has the line to itself until it sounds.
    private func soundFirst() {
        if current?.book == nil, time < 0.5, music.currentURL?.isFileURL == false { SongStarts.shared.hold() }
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
        streamFormat = nil
        metadataTask?.cancel()
        metadataTask = nil
        crossfadeCueTask?.cancel()
        crossfadeCueTask = nil
        if track.book == nil { audiobookPausedAt = nil }
        if track.videoId != retriedID { retriedID = nil }
        if track.videoId != refused?.id { refused = nil }
        cacheRequested = false
        hasNext = queue.canSkipForward
        hasPrevious = queue.hasPrevious
        syncDownloadLeases()
        loadArtwork()
    }

    /// What the deck plays for a song: its kept copy if there is one, else the stream. `playing: false` (looking ahead) does
    /// not count as a play for the cache's order.
    private func deckSong(_ track: Track, playing: Bool) -> DeckSong? {
        guard let id = track.videoId, !id.isEmpty, let client else { return nil }
        let cached = DownloadStore.shared.file(for: id) ?? (playing ? cache.file(for: id) : cache.peek(id))   // a download plays first
        let starts = SongStarts.shared
        let stream = id == retriedID ? starts.url(id, client: client, insteadOf: music.currentURL) : starts.url(id, client: client)
        let gain = effectiveGain(for: id)
        return DeckSong(id: id, url: cached ?? stream, gain: gain, end: StreamEndRules.end(serverDuration: track.duration))
    }

    /// Effective volume normalization gain for a song id using cached ReplayGain/R128 metadata.
    private func effectiveGain(for id: String) -> Float {
        VolumeNormalizationPolicy.effectiveGain(
            base: 1,
            meta: loudnessByID[id],
            enabled: soundSettings.volumeNormalization
        )
    }

    /// Pushes live `SoundSettings` changes into the equalizer tap, active volume normalization, remote skip intervals, and crossfade plan.
    private func applySoundSettings(reprepare: Bool) {
        EqualizerTapState.shared.update(
            enabled: soundSettings.eqEnabled,
            bands: soundSettings.eqBands,
            preampDb: soundSettings.eqPreampDb
        )
        music.setEqualizerEnabled(soundSettings.eqEnabled)
        if let id = current?.videoId {
            music.setCurrentGain(effectiveGain(for: id))
        }
        if let nextID = queue.next?.videoId {
            music.setNextGain(effectiveGain(for: nextID))
        }
        syncAudiobookSkipIntervals()
        if reprepare {
            prepareNext()
        }
    }

    /// Keeps reader leases in `DownloadStore.shared` aligned with whichever downloaded files are open on current or next deck.
    private func syncDownloadLeases() {
        var desired: Set<String> = []
        if let cur = current?.videoId, DownloadStore.shared.file(for: cur) != nil {
            desired.insert(cur)
        }
        if let nxt = queue.next?.videoId, DownloadStore.shared.file(for: nxt) != nil {
            desired.insert(nxt)
        }
        updateDownloadLeases(to: desired)
    }

    private func updateDownloadLeases(to desired: Set<String>) {
        for id in leasedDownloadIDs.subtracting(desired) {
            DownloadStore.shared.releaseLease(for: id)
        }
        for id in desired.subtracting(leasedDownloadIDs) {
            DownloadStore.shared.acquireLease(for: id)
        }
        leasedDownloadIDs = desired
    }

    /// Inspects local file or stream metadata off-main to populate `streamFormat` and ReplayGain/R128 `LoudnessMeta`.
    private func inspectCurrentTrackMetadata(track: Track, loadedURL: URL) {
        guard !Self.demo, let id = track.videoId else { return }
        metadataTask?.cancel()
        let streamURL = client?.streamURL(id)
        let currentItem = music.currentItem
        let accessEvent = currentItem?.accessLog()?.events.last
        let indicatedBps = accessEvent?.indicatedBitrate
        let observedBps = accessEvent?.observedBitrate
        let asset = currentItem?.asset

        metadataTask = Task { [weak self] in
            if loadedURL.isFileURL {
                async let fmt = AudioFileAnalyzer.shared.formatInfo(forLocalFile: loadedURL, trackID: id)
                async let loud = AudioFileAnalyzer.shared.loudnessMeta(forLocalFile: loadedURL, trackID: id)
                let (format, loudness) = await (fmt, loud)
                guard !Task.isCancelled, let self, self.current?.videoId == id else { return }
                if let format { self.streamFormat = format }
                if let loudness {
                    self.loudnessByID[id] = loudness
                    self.music.setCurrentGain(self.effectiveGain(for: id))
                }
                self.metadataTask = nil
                return
            }

            // Network stream: inspect server headers via cheap HEAD probe and AVPlayerItem format descriptions in parallel.
            async let headerProbe: (format: StreamFormatInfo?, loudness: LoudnessMeta?) = {
                guard let streamURL else { return (nil, nil) }
                return await AudioFileAnalyzer.shared.probeStreamHeaders(url: streamURL, trackID: id)
            }()
            async let avFormat: StreamFormatInfo? = {
                guard let asset else { return nil }
                return await AudioFileAnalyzer.shared.formatInfo(
                    fromAccessLogBitrate: indicatedBps,
                    observedBps: observedBps,
                    asset: asset
                )
            }()
            let (probed, inspected) = await (headerProbe, avFormat)
            guard !Task.isCancelled, let self, self.current?.videoId == id else { return }
            if let merged = Self.mergeFormat(header: probed.format, inspected: inspected) {
                self.streamFormat = merged
            }
            if let loudness = probed.loudness {
                self.loudnessByID[id] = loudness
                self.music.setCurrentGain(self.effectiveGain(for: id))
            }
            self.metadataTask = nil
        }
    }

    private static func mergeFormat(header: StreamFormatInfo?, inspected: StreamFormatInfo?) -> StreamFormatInfo? {
        switch (header, inspected) {
        case (let h?, let i?):
            return StreamFormatInfo(
                codec: h.codec,
                bitrateKbps: h.bitrateKbps ?? i.bitrateKbps,
                sampleRateHz: h.sampleRateHz ?? i.sampleRateHz
            )
        case (let h?, nil): return h
        case (nil, let i?): return i
        case (nil, nil): return nil
        }
    }

    /// Tells the engine which song follows the current one. Runs after every change to the queue or the audio route.
    private func prepareNext() {
        crossfadeCueTask?.cancel()
        crossfadeCueTask = nil
        syncDownloadLeases()
        guard current?.book == nil else { return }   // a book has files of its own, and no fade at its end
        askLength(queue.current)
        askLength(queue.next)
        keepStarts()
        guard music.currentID != nil, !loadFailed else { return }
        let crossfade = soundSettings.crossfadeSeconds
        guard crossfade > 0 || soundSettings.gapless, let next = queue.next, let song = deckSong(next, playing: false) else {
            music.prepare(next: nil, overlap: 0)
            return
        }
        let overlap = CrossfadeRules.overlap(trigger: .naturalEnd, setting: crossfade, outgoingDuration: duration,
                                             incomingDuration: Double(next.duration ?? 0), incomingReady: true, airPlay: Self.onAirPlay)
        music.prepare(next: song, overlap: overlap)

        // Pre-warm loudness metadata for the incoming local track so its normalization gain is ready before the transition.
        if let nextID = next.videoId, loudnessByID[nextID] == nil, song.url.isFileURL {
            let nextURL = song.url
            Task { [weak self] in
                guard let loud = await AudioFileAnalyzer.shared.loudnessMeta(forLocalFile: nextURL, trackID: nextID),
                      let self else { return }
                self.loudnessByID[nextID] = loud
                if self.queue.next?.videoId == nextID {
                    self.music.setNextGain(self.effectiveGain(for: nextID))
                }
            }
        }

        // For local/cached tracks with crossfade + silence trim enabled, scan tail/head RMS off-main to refine cue points.
        let outgoingURL = music.currentURL
        let currentID = current?.videoId
        let incomingID = next.videoId
        if overlap > 0, soundSettings.crossfadeSilenceTrim,
           outgoingURL?.isFileURL == true || song.url.isFileURL {
            let outDuration = duration
            let inDuration = Double(next.duration ?? 0)
            let silenceDb = soundSettings.crossfadeSilenceDb
            crossfadeCueTask = Task { [weak self] in
                let cue = await AudioFileAnalyzer.shared.crossfadeCue(
                    outgoingURL: outgoingURL,
                    outgoingDuration: outDuration,
                    incomingURL: song.url,
                    incomingDuration: inDuration,
                    silenceLevelDb: silenceDb
                )
                guard !Task.isCancelled, let self, let cue,
                      self.current?.videoId == currentID,
                      self.queue.next?.videoId == incomingID else { return }
                var updatedSong = song
                if let incomingID { updatedSong.gain = self.effectiveGain(for: incomingID) }
                self.music.prepare(next: updatedSong, overlap: overlap, cue: cue)
            }
        }
    }

    /// Next, and Next again, start at once too.
    private func keepStarts() {
        guard !Self.demo, let client else { return }
        let ids = ([queue.next].compactMap { $0 } + upcoming.prefix(2)).compactMap(\.videoId)
        var seen: Set<String> = []
        SongStarts.shared.follow(ids.filter { seen.insert($0).inserted && DownloadStore.shared.file(for: $0) == nil }, client: client)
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
        if places.book != nil { handleBook(event); return }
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
        if let loadedURL = music.currentURL {
            inspectCurrentTrackMetadata(track: track, loadedURL: loadedURL)
        }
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
            servicesWereReset()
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

    /// Every player went down with iOS's media service: the song's file is fine and stays.
    private func servicesWereReset() {
        halt()
        showNotice("iOS restarted its sound service. If Play stays silent, close Tapedeck and open it again.", seconds: 12)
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
        if isPlaying, seconds > 0.5 {
            startCheck?.cancel()
            SongStarts.shared.release()
            if streamFormat == nil, metadataTask == nil, let loadedURL = music.currentURL {
                inspectCurrentTrackMetadata(track: track, loadedURL: loadedURL)
            }
        }
        lastTick = seconds
        time = seconds
        // The first sound can come seconds after Play, and a song can wait for the network: the lock screen counted on meanwhile.
        if isPlaying, lockScreenIsOff { updateNowPlaying() }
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
        guard !cacheRequested, let id = track.videoId, let client, let streamed = music.currentURL else { return }
        let limit = PlaybackSettings.cacheLimit(defaults)
        guard CacheRules.shouldCache(playedSeconds: songListened, isStream: !streamed.isFileURL,
                                     isCached: cache.peek(id) != nil, limitMB: limit) else { return }
        cacheRequested = true
        let protected = Set([queue.current?.videoId, queue.next?.videoId].compactMap { $0 })
        cache.fill(key: id, from: client.streamURL(id), limitMB: limit, protected: protected)
    }

    // MARK: Transport

    func toggle() { isPlaying ? pause() : resume() }

    func resume() {
        guard current != nil else { return }
        wake()
        activateAudioSession()
        if current?.book != nil {
            if let pausedAt = audiobookPausedAt {
                audiobookPausedAt = nil
                if soundSettings.audiobookRewindOnResume, Date().timeIntervalSince(pausedAt) >= 5 {
                    let rewound = max(0, places.at - Double(soundSettings.audiobookRewindSeconds))
                    if rewound < places.at {
                        run(places.seek(to: rewound, now: .now))
                    }
                }
            }
            run(places.resumed(now: .now))
        } else if loadFailed {
            reload()
        }
        soundFirst()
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
        let wasPlaying = isPlaying
        music.pause()
        isPlaying = false
        if places.book != nil, wasPlaying || audiobookPausedAt == nil {
            audiobookPausedAt = Date()
        }
        if UIApplication.shared.applicationState == .background { mayHaveSlept = true }
        SongStarts.shared.release()
        resumeAfterInterruption = false   // `interrupted` sets it after its own pause; any later pause is meant to last
        lastTick = nil
        run(places.paused(now: .now))
        updateNowPlaying()
    }

    /// The listener pressed Next. In a book it jumps forward by `SoundSettings.audiobookForwardSeconds`.
    func next() {
        if places.book != nil { seek(to: places.at + Double(soundSettings.audiobookForwardSeconds)); return }
        _ = places.press()   // a book still on its way comes too late
        skipOn()
    }

    private func skipOn() {
        guard queue.skipForward() else { return }
        loadCurrent()
    }

    /// Early in a song: the previous song. Later, or on the first song: back to the start of this one. In a book it jumps back.
    func previous() {
        guard current != nil else { return }
        if places.book != nil { seek(to: max(0, places.at - Double(soundSettings.audiobookRewindSeconds))); return }
        _ = places.press()
        if TransportRules.restartsOnPrevious(time: time, hasPrevious: queue.hasPrevious) {
            seek(to: 0)
        } else {
            queue.skipBack()
            loadCurrent()
        }
    }

    func seek(to position: Double) {
        guard current != nil else { return }
        if places.book != nil {
            audiobookPausedAt = nil
            run(places.seek(to: position, now: .now))
            updateNowPlaying()
            return
        }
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
        metadataTask?.cancel()
        metadataTask = nil
        crossfadeCueTask?.cancel()
        crossfadeCueTask = nil
        music.stop()
        music.rate = 1
        _ = places.signOut(now: .now)   // `lastPlaces` has sent what could still be sent
        chapterIndex = nil
        audiobookPausedAt = nil
        streamFormat = nil
        queueContextTitle = nil
        loudnessByID.removeAll()
        Task { await AudioFileAnalyzer.shared.clear() }
        updateDownloadLeases(to: [])
        queue.clear()
        cache.clear(protected: [])
        SongStarts.shared.clear()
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

    // MARK: Books

    private static let speedKey = "tapedeck.book-speed"

    /// Plays a book, or an episode of a podcast. `from`: a second of it, or nil for where they stopped, in whichever app that was: so the
    /// server is asked for the place now.
    func playBook(_ id: String, from: Double? = nil, session: Session, context: String? = nil) {
        // Play first, then the jump: a chapter chosen now wins over the place another app went on to.
        if places.plays(id) {
            if !isPlaying { resume() }
            if let from { seek(to: from) }
            return
        }
        guard let client = session.client else { return }
        let press = places.press(), choice = queue.newChoice()
        Task {
            do {
                let book = try await client.book(id)
                guard queue.choice == choice else { return }   // something else was chosen, or it was paused, meanwhile
                guard !book.files.isEmpty else { showNotice("\(book.title) has no audio"); return }
                guard places.fetched(book, from: from, press: press, now: .now) else { return }
                self.client = client
                self.session = session
                let trimmed = context?.trimmingCharacters(in: .whitespacesAndNewlines)
                queueContextTitle = (trimmed?.isEmpty == false) ? trimmed : (book.show?.title ?? book.title)
                queue.play(book, client: client)
                loadCurrent()
                resume()
            } catch ClientError.unauthorized {
                dropped(client, session)
            } catch {
                guard queue.choice == choice else { return }
                showNotice(libraryError(error).aboutBooks)
                if libraryError(error) == .status(409) { await BookStore.shared.load(session) }
            }
        }
    }

    /// What stands under the title: who a song is by, or a book's chapter and its author.
    var line: String {
        guard current?.book != nil else { return current?.artistLine ?? "" }
        _ = chapterIndex   // the line changes with it
        return places.line
    }

    /// What the sleep timer waits for the end of.
    var unit: String {
        _ = chapterIndex
        return current?.book == nil ? "song" : places.unit
    }

    func setSpeed(_ rate: Double) {
        speed = rate
        defaults.set(rate, forKey: Self.speedKey)
        run(places.setSpeed(rate))
        updateNowPlaying()
    }

    /// Another Audiobookshelf name, or none: the book that is open was the first one's. Nothing is told.
    func leaveBooks() {
        run(places.leaveAccount())
        BookStore.shared.forgetPlaces()
        queue.removeBook()
    }

    /// Signing out: the last places, to send while the token still works.
    func lastPlaces() -> [BookReport] { places.signOut(now: .now) }

    /// The queue came to a book.
    private func openBook(_ book: Book) {
        queueRevision += 1
        startCheck?.cancel()
        SongStarts.shared.release()
        retriedAt = nil
        audiobookPausedAt = nil
        let effects = places.open(book, play: isPlaying, now: .now)
        songChanged(to: Track(book: book))
        run(effects)
        updateNowPlaying()
    }

    /// The sound of the book that is open. The engine knows it by the book and the file, so nothing is taken for another file's.
    private var bookFile: String { "\(places.book?.id ?? "")/\(places.file)" }

    private func handleBook(_ event: EngineEvent) {
        switch event {
        case .tick(let id, let seconds) where id == bookFile:
            let (effects, stopped) = places.tick(seconds, stop: NowPlayingModel.shared.sleep == .endOfSong, now: .now)
            run(effects)
            if stopped { slept() }
            if isPlaying, lockScreenIsOff { updateNowPlaying() }
        case .ended(let id) where id == bookFile:
            let sleeps = NowPlayingModel.shared.sleep == .endOfSong
            let (effects, end) = places.ended(stop: sleeps, now: .now)
            run(effects)
            updateNowPlaying()
            if end == .more { return }
            if sleeps { slept() } else if end == .over, queue.bookOver() {
                loadCurrent()
                resume()
            }
        case .failed(let id) where id == bookFile:
            bookFailed()
        default: break
        }
    }

    /// The sleep timer stopped the book at the end of a chapter.
    private func slept() {
        queue.paused()
        NowPlayingModel.shared.setSleep(nil)
    }

    /// Does what `BookPlaces` asks for, then shows where the book is.
    private func run(_ effects: [BookEffect]) {
        for effect in effects {
            switch effect {
            case .sound(let sound): play(sound)
            case .tell(let report):
                asking { client in try await client.keepPlace(report) } then: { $0.places.said(report, $1, now: .now) }
            case .ask(let ask):
                asking { client in try await client.book(ask.bookID) } then: { $0.places.answered(ask, $1, now: .now) }
            case .wait(let wait):
                Task { [weak self] in
                    try? await Task.sleep(for: .seconds(BookPlaces.retryAfter))
                    if let self { self.run(self.places.waited(wait, now: .now)) }
                }
            case .kept(let book, let place):
                queue.keepPlace(book.id, place)
                BookStore.shared.keep(place, in: book)
            case .signedOut:
                showNotice(ClientError.status(409).aboutBooks, seconds: 12)
                if let session { Task { await BookStore.shared.load(session) } }
            }
        }
        guard places.book != nil else {
            if chapterIndex != nil { chapterIndex = nil }
            return
        }
        if time != places.at { time = places.at }
        if chapterIndex != places.chapterIndex {
            chapterIndex = places.chapterIndex
            updateNowPlaying()
        }
    }

    private func play(_ sound: BookSound) {
        switch sound {
        case .load(let file, let at, let play):
            guard let book = places.book, let client else { return }
            if play { activateAudioSession() }
            isPlaying = play
            music.start(DeckSong(id: bookFile, url: client.bookAudioURL(book.id, file: file), exact: true), at: at)
            if play { music.play() }
            watchBook()
        case .seek(let second): music.seek(to: second)
        case .speed(let rate): music.rate = Float(rate)
        case .pause: halt()
        }
    }

    /// Asks the server about a place, or tells it one, also while the app goes to the background: iOS stops it there once nothing sounds.
    private func asking<T: Sendable>(_ ask: @escaping @Sendable (Client) async throws -> T,
                                     then hear: @escaping @MainActor (Player, Result<T, ClientError>) -> [BookEffect]) {
        guard let client else { return }
        let app = UIApplication.shared
        var background = UIBackgroundTaskIdentifier.invalid
        let end = { @MainActor in
            if background != .invalid { app.endBackgroundTask(background) }
            background = .invalid
        }
        background = app.beginBackgroundTask { MainActor.assumeIsolated { end() } }
        Task {
            let result: Result<T, ClientError>
            do { result = .success(try await ask(client)) } catch { result = .failure(libraryError(error)) }
            if case .failure(.unauthorized) = result, let session { dropped(client, session) }
            run(hear(self, result))   // it may lead to one more, which asks for its own time before this one's is over
            end()
        }
    }

    /// The server dropped this phone's sign-in, unless someone has signed in anew since.
    private func dropped(_ client: Client, _ session: Session) {
        if session.client?.token == client.token { session.signedOut() }
    }

    /// The sound broke off. As with a song, the server is asked why, and when it answers fine the book is loaded once more.
    private func bookFailed() {
        run(places.failed(now: .now))
        if music.servicesWereReset { servicesWereReset(); return }
        guard isPlaying, let client, let book = places.book else { return }
        let stream = client.bookAudioURL(book.id, file: places.file)
        Task {
            let problem = (try? await Self.streamProblem(client, stream)).map(\.problem) ?? "Can't reach the server."
            guard places.plays(book.id), places.isBroken, isPlaying else { return }
            if problem == nil, retriedAt.map({ abs($0 - places.at) > 5 }) ?? true {
                retriedAt = places.at
                run(places.resumed(now: .now))
            } else {
                bookStopped(book, problem ?? "It didn't load.")
            }
        }
    }

    private func bookStopped(_ book: Book, _ problem: String) {
        halt()
        showNotice("Couldn't play “\(book.title)”. \(problem)", seconds: 12)
    }

    /// A file that hasn't made a sound 20 s after it was loaded is checked once, as a song's stream is (`watchStart`).
    private func watchBook() {
        startCheck?.cancel()
        guard let client, let book = places.book else { return }
        let file = bookFile, at = places.at, stream = client.bookAudioURL(book.id, file: places.file)
        startCheck = Task { [weak self] in
            try? await Task.sleep(for: .seconds(20))
            guard !Task.isCancelled, let self, self.isSilent(file, at), let problem = try? await Self.streamProblem(client, stream).problem,
                  !Task.isCancelled, self.isSilent(file, at) else { return }
            run(places.failed(now: .now))
            bookStopped(book, problem)
        }
    }

    /// This file should sound, and has not moved from second `at` of the book.
    private func isSilent(_ file: String, _ at: Double) -> Bool { isPlaying && bookFile == file && places.at == at }

    /// The lock screen counts on by itself, and the sound is more than a second from what it shows.
    private var lockScreenIsOff: Bool { abs(Date().timeIntervalSince(lockScreenStart) - time / playRate) > 1 }

    /// How fast what plays now plays.
    var playRate: Double { current?.book == nil ? 1 : speed }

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
                skipOn()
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
            let (problem, reached) = (try? await Self.streamProblem(client, client.streamURL(id))) ?? ("Can't reach the server.", false)
            guard current?.videoId == id, loadFailed, isPlaying else { return }
            // After a kept start come the server's pieces, and after those the whole file (`deckSong`).
            if problem == nil, retriedID != id || music.currentURL?.path().hasSuffix("index.m3u8") == true {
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
            if let said = try? await Self.streamProblem(client, client.streamURL(id)), said.reached, let problem = said.problem { refused = (id, problem) }
        }
    }

    /// A stream that hasn't produced half a second of audio after it started is checked once. Without a connection it is left
    /// alone: the song may still start when the signal is back. If HLS pieces stalled while the whole stream answers fine, step
    /// down through `deckSong` (kept start -> server pieces -> whole file) instead of hanging at 0:00.
    private func watchStart(_ track: Track) {
        startCheck?.cancel()
        guard !Self.demo, let id = track.videoId, let client, music.currentURL?.isFileURL == false else { return }
        let pieces = music.currentURL?.path().hasSuffix("index.m3u8") == true
        startCheck = Task { [weak self] in
            try? await Task.sleep(for: .seconds(pieces ? 10 : 20))
            guard !Task.isCancelled, let self, self.current?.videoId == id, self.isPlaying, self.time < 0.5 else { return }
            guard let said = try? await Self.streamProblem(client, client.streamURL(id)), !Task.isCancelled,
                  self.current?.videoId == id, self.isPlaying, self.time < 0.5 else { return }
            if let problem = said.problem {
                self.streamFailed(track, problem, reached: said.reached)
            } else if pieces {
                // `streamProblem` shares the server's lookup with the playlist; give HLS a moment to sound once it unblocks.
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled, self.current?.videoId == id, self.isPlaying, self.time < 0.5 else { return }
                self.retriedID = id
                self.reload()
            }
        }
    }

    /// Asks the stream for its first bytes to learn why it won't play. No problem: it answers fine. Throws without a connection. An
    /// address that is dead from here (the home address on mobile data) only shows as a timeout, like a slow song: `reached` is false.
    nonisolated static func streamProblem(_ client: Client, _ stream: URL) async throws -> (problem: String?, reached: Bool) {
        var req = URLRequest(url: stream, timeoutInterval: 25)
        req.setValue("bytes=0-1", forHTTPHeaderField: "Range")
        do {
            let (data, response) = try await URLSession.shared.data(for: req)
            let code = (response as? HTTPURLResponse)?.statusCode ?? 0
            // Only a book's sound answers 409: Audiobookshelf's sign-in ended. The server's words for it name a page this app has not.
            if code == 409 { return (ClientError.status(409).aboutBooks, true) }
            return (code < 400 ? nil : TransportRules.errorMessage(status: code, body: data), true)
        } catch let error as URLError where error.code == .timedOut {
            let alive = (try? await client.health()) != nil
            return (alive ? "The server didn't start the stream in time." : "Can't reach the server.", alive)
        }
    }
}
