import AVFoundation
import Observation
import os
import TapeDeckKit

// Ported from an earlier iPhone player's MusicEngine.swift. Changed: a song carries the item time it ends at (`DeckSong.end`), because the
// server's YouTube streams claim twice their real length; the deck stops each item there so the queue player hands over on time.

/// A song as a deck plays it.
struct DeckSong: Equatable {
    let id: String
    let url: URL
    var gain: Float = 1
    /// Item time where the song ends (`AVPlayerItem.forwardPlaybackEndTime`); nil plays to the item's own end.
    var end: Double?
    /// A seek lands on the very second (a book's chapter), not on the nearest one that is quick to find.
    var exact = false
}

/// One AVQueuePlayer (`QueueDeck`) or a test fake.
@MainActor
protocol MusicDeck: AnyObject {
    var volume: Float { get set }
    /// How fast it plays, now and from the next `play()` on. The pitch stays.
    var rate: Float { get set }
    var isPlaying: Bool { get }
    /// The current item has loaded far enough to start without a wait.
    var isReady: Bool { get }
    var currentID: String? { get }
    var queuedID: String? { get }
    var itemTime: Double { get }
    var itemDuration: Double? { get }           // the song's end if known, else the item's duration once numeric
    var pausesAtEnd: Bool { get set }           // actionAtItemEnd .pause when true, .advance when false
    /// Whether the real-time equalizer tap should be attached to items on this deck (`false` = `audioMix = nil`).
    var equalizerEnabled: Bool { get set }
    /// The currently playing `AVPlayerItem` when backed by AVQueuePlayer (nil for test fakes).
    var currentItem: AVPlayerItem? { get }
    /// The last item that failed did so because iOS restarted its media service: its file or stream is fine.
    var servicesWereReset: Bool { get }
    /// Reported by the deck: a 0.5 s tick of the current item, the id of an item that played to its end, an item that failed,
    /// and the time set by `setBoundary` being reached.
    var onTick: ((Double) -> Void)? { get set }
    var onItemEnd: ((String) -> Void)? { get set }
    var onFailed: ((String) -> Void)? { get set }
    var onBoundary: (() -> Void)? { get set }
    func setBoundary(at seconds: Double?)
    func load(_ song: DeckSong)                 // removeAllItems, then insert a fresh AVPlayerItem; paused
    func enqueue(_ song: DeckSong)              // insert a fresh AVPlayerItem after the current one (never reuse an item)
    func clearQueued()
    func play()
    func pause()
    func seek(to seconds: Double)
    func setEnd(_ seconds: Double, of id: String)   // where a song already in the deck ends
    func clear()
}

extension MusicDeck {
    var equalizerEnabled: Bool {
        get { false }
        set {}
    }
    var currentItem: AVPlayerItem? { nil }
}

enum TransitionKind: String, Sendable { case gapless, crossfade, plain, cut }

enum EngineEvent: Equatable {
    case tick(id: String, seconds: Double)
    case advanced(from: String, to: String, kind: TransitionKind)   // the song changed without a reload (gapless) or a fade began
    case ended(id: String)                                           // nothing was queued: the deck stopped
    case failed(id: String)
    case queuedFailed(id: String)                                    // the next song won't load; it is loaded again at its turn
}

struct TransitionRecord: Equatable, Sendable {
    let from: String, to: String, kind: TransitionKind
    /// Wall time not covered by played media at the first tick of the new song:
    /// 1000 * ((hostAtFirstTick - hostAtEnd) - itemTimeAtFirstTick). A proxy, not an audio measurement.
    let gapMs: Double?
    let overlapMs: Double?
}

/// A real deck: an AVQueuePlayer that keeps the next song queued behind the current one.
@MainActor
final class QueueDeck: MusicDeck {
    private let player = AVQueuePlayer()
    private struct Entry {
        let item: AVPlayerItem; let id: String; var end: Double?; let exact: Bool; let status: NSKeyValueObservation
        /// Reported to `onItemEnd` already: an item can advance via `didPlayToEndTimeNotification` and `currentItem` KVO.
        var ended = false
        /// Reported to `onFailed` already: an item can fail through its status and through the failed-to-end notification.
        var failed = false
    }
    private var entries: [ObjectIdentifier: Entry] = [:]
    private var eqAttachTasks: [ObjectIdentifier: Task<Void, Never>] = [:]
    /// The item whose end the engine is hearing about right now. The player may or may not have moved past it yet, so the
    /// deck reports its queue without it: the same view an already-advanced AVQueuePlayer gives.
    private var finishing: ObjectIdentifier?
    /// True while `load`/`clear` intentionally swaps items so `currentItem` KVO doesn't treat manual replacement as an end.
    private var manualChange = false
    private var timeObserver: Any?
    private var boundaryObserver: Any?
    private var itemObserver: NSKeyValueObservation?
    private var endObserver: NSObjectProtocol?
    private var failObserver: NSObjectProtocol?
    private(set) var servicesWereReset = false

    var onTick: ((Double) -> Void)?
    var onItemEnd: ((String) -> Void)?
    var onFailed: ((String) -> Void)?
    var onBoundary: (() -> Void)?

    init() {
        player.automaticallyWaitsToMinimizeStalling = true
        player.actionAtItemEnd = .pause
        // An Apple TV would otherwise fetch the song itself, and can't: its start is on this phone (SongStarts). The sound still goes there.
        player.allowsExternalPlayback = false
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.5, preferredTimescale: 600), queue: .main) { [weak self] t in
            MainActor.assumeIsolated {
                guard let self, t.seconds.isFinite else { return }
                if t.seconds > 0, let item = self.player.currentItem, item.preferredForwardBufferDuration > 0 { item.preferredForwardBufferDuration = 0 }
                self.onTick?(t.seconds)
            }
        }
        // An AVQueuePlayer removes a finished item, but whether it has already done so when this arrives varies run to run,
        // so the ended song is identified by the notification's object, never by currentItem, and the deck hides it from
        // its own queue view while the engine reacts (`finishing`).
        endObserver = NotificationCenter.default.addObserver(forName: AVPlayerItem.didPlayToEndTimeNotification, object: nil, queue: .main) { [weak self] note in
            let ended = (note.object as AnyObject?).map(ObjectIdentifier.init)
            MainActor.assumeIsolated {
                guard let self, let ended else { return }
                self.reportEnd(ended)
            }
        }
        // Catch silent gapless advances (e.g. background playback or forwardPlaybackEndTime on HTTP streams where
        // didPlayToEndTimeNotification can be delayed or missed) the instant AVQueuePlayer moves to the next item.
        itemObserver = player.observe(\.currentItem, options: [.old, .new]) { [weak self] _, change in
            let oldKey = (change.oldValue ?? nil).map(ObjectIdentifier.init)
            let newKey = (change.newValue ?? nil).map(ObjectIdentifier.init)
            guard let oldKey, oldKey != newKey else { return }
            Task { @MainActor in
                guard let self, !self.manualChange else { return }
                self.reportEnd(oldKey)
            }
        }
        failObserver = NotificationCenter.default.addObserver(forName: AVPlayerItem.failedToPlayToEndTimeNotification, object: nil, queue: .main) { [weak self] note in
            let failed = (note.object as AnyObject?).map(ObjectIdentifier.init)
            let reset = Self.meansReset(note.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? Error)
            MainActor.assumeIsolated {
                guard let self, let failed else { return }
                self.reportFailure(failed, reset: reset)
            }
        }
    }

    var volume: Float {
        get { player.volume }
        set { player.volume = newValue }
    }
    var rate: Float {
        get { player.defaultRate }
        set {
            player.defaultRate = newValue
            if isPlaying { player.rate = newValue }
        }
    }
    var isPlaying: Bool { player.rate > 0 }
    var isReady: Bool { player.currentItem?.status == .readyToPlay }
    /// The player's items, minus one that just ended.
    private var items: [AVPlayerItem] { player.items().filter { ObjectIdentifier($0) != finishing } }
    var currentID: String? { items.first.flatMap { entries[ObjectIdentifier($0)]?.id } }
    var queuedID: String? { items.dropFirst().first.flatMap { entries[ObjectIdentifier($0)]?.id } }
    var itemTime: Double {
        let t = player.currentTime().seconds
        return t.isFinite ? t : 0
    }
    var itemDuration: Double? {
        guard let item = player.currentItem else { return nil }
        if let end = entries[ObjectIdentifier(item)]?.end { return end }
        let d = item.duration.seconds
        return d.isFinite && d > 0 ? d : nil
    }
    var pausesAtEnd: Bool {
        get { player.actionAtItemEnd == .pause }
        set { player.actionAtItemEnd = newValue ? .pause : .advance }
    }
    var currentItem: AVPlayerItem? { player.currentItem }
    var equalizerEnabled = false {
        didSet {
            guard equalizerEnabled != oldValue else { return }
            syncEqualizerMixes()
        }
    }

    func setBoundary(at seconds: Double?) {
        if let boundaryObserver { player.removeTimeObserver(boundaryObserver); self.boundaryObserver = nil }
        guard let seconds else { return }
        boundaryObserver = player.addBoundaryTimeObserver(forTimes: [NSValue(time: CMTime(seconds: seconds, preferredTimescale: 600))], queue: .main) { [weak self] in
            MainActor.assumeIsolated { self?.onBoundary?() }
        }
    }

    private func item(_ song: DeckSong) -> AVPlayerItem {
        let item = AVPlayerItem(url: song.url)
        // Stereo too: without it iOS offers Spatial Audio only for multichannel music, which this never is.
        item.allowedAudioSpatializationFormats = .monoStereoAndMultichannel
        if let end = song.end { item.forwardPlaybackEndTime = CMTime(seconds: end, preferredTimescale: 600) }
        let status = item.observe(\.status, options: [.new]) { [weak self, weak item] _, _ in
            guard let item else { return }
            let itemStatus = item.status
            let key = ObjectIdentifier(item)
            if itemStatus == .failed {
                let reset = Self.meansReset(item.error)
                Task { @MainActor in self?.reportFailure(key, reset: reset) }
            } else if itemStatus == .readyToPlay {
                Task { @MainActor [weak self, weak item] in
                    guard let self, let item, self.equalizerEnabled, item.audioMix == nil else { return }
                    self.attachEqualizerIfEnabled(to: item)
                }
            }
        }
        entries[ObjectIdentifier(item)] = Entry(item: item, id: song.id, end: song.end, exact: song.exact, status: status)
        if equalizerEnabled {
            attachEqualizerIfEnabled(to: item)
        }
        return item
    }

    private func syncEqualizerMixes() {
        if !equalizerEnabled {
            for task in eqAttachTasks.values { task.cancel() }
            eqAttachTasks.removeAll()
            for entry in entries.values {
                EqualizerAudioTap.detach(from: entry.item)
            }
            return
        }
        for entry in entries.values {
            attachEqualizerIfEnabled(to: entry.item)
        }
    }

    private func attachEqualizerIfEnabled(to item: AVPlayerItem) {
        let key = ObjectIdentifier(item)
        eqAttachTasks[key]?.cancel()
        eqAttachTasks[key] = EqualizerAudioTap.attach(to: item) { [weak self] in
            self?.equalizerEnabled == true
        }
    }

    /// Tells `onItemEnd` about an item once, whether it came from `didPlayToEndTimeNotification` or `currentItem` KVO.
    private func reportEnd(_ key: ObjectIdentifier) {
        guard let entry = entries[key], !entry.ended else { return }
        entries[key]?.ended = true
        finishing = key
        onItemEnd?(entry.id)
        finishing = nil
    }

    /// Tells `onFailed` about an item once, however many ways it failed.
    private func reportFailure(_ key: ObjectIdentifier, reset: Bool) {
        guard let entry = entries[key], !entry.failed else { return }
        entries[key]?.failed = true
        servicesWereReset = reset
        onFailed?(entry.id)
    }

    private nonisolated static func meansReset(_ error: Error?) -> Bool { (error as? AVError)?.code == .mediaServicesWereReset }

    /// Entries of items that left the queue (played or removed) are dropped.
    private func prune() {
        let live = Set(player.items().map(ObjectIdentifier.init))
        for (key, task) in eqAttachTasks where !live.contains(key) {
            task.cancel()
        }
        eqAttachTasks = eqAttachTasks.filter { live.contains($0.key) }
        entries = entries.filter { live.contains($0.key) }
    }

    func load(_ song: DeckSong) {
        servicesWereReset = false
        manualChange = true
        player.pause()
        player.removeAllItems()
        for task in eqAttachTasks.values { task.cancel() }
        eqAttachTasks.removeAll()
        entries.removeAll()
        let new = item(song)
        // The first second is enough to start with (by itself it waits for about three); `onTick`'s observer lets it load ahead again.
        if !song.exact { new.preferredForwardBufferDuration = 1 }
        player.insert(new, after: nil)
        manualChange = false
    }

    func enqueue(_ song: DeckSong) {
        prune()
        let new = item(song)
        if player.canInsert(new, after: player.items().last) { player.insert(new, after: player.items().last) }
        else { entries[ObjectIdentifier(new)] = nil }
    }

    func clearQueued() {
        for queued in items.dropFirst() { player.remove(queued) }
        prune()
    }

    func play() { player.play() }
    func pause() { player.pause() }

    func seek(to seconds: Double) {
        let time = CMTime(seconds: seconds, preferredTimescale: 600)
        let key = player.currentItem.map(ObjectIdentifier.init)
        if let key { entries[key]?.ended = false }   // it can play to its end again
        if let key, entries[key]?.exact == true {
            player.seek(to: time, toleranceBefore: .zero, toleranceAfter: .zero)
        } else {
            player.seek(to: time)
        }
    }

    func setEnd(_ seconds: Double, of id: String) {
        for (key, entry) in entries where entry.id == id {
            entries[key]?.end = seconds
            entry.item.forwardPlaybackEndTime = CMTime(seconds: seconds, preferredTimescale: 600)
        }
    }

    func clear() {
        manualChange = true
        player.pause()
        player.removeAllItems()
        for task in eqAttachTasks.values { task.cancel() }
        eqAttachTasks.removeAll()
        entries.removeAll()
        setBoundary(at: nil)
        manualChange = false
    }
}

/// Plays music on two decks. With gapless the active deck carries a queue (current + next) and one AVQueuePlayer moves between
/// songs by itself; the engine hears about it from the deck and reports `.advanced`. With a crossfade the next song waits, paused,
/// on the idle deck and the two decks swap roles when the fade begins. Every number it acts on comes from a rule in
/// PlaybackRules.swift; the engine only keeps the decks in step.
@MainActor @Observable
final class MusicEngine {
    private struct Plan {
        var song: DeckSong
        /// Seconds of fade asked for; 0 for a gapless hand-over.
        let requested: Double
        /// Optional silence-trimmed cue points (local/cached files).
        let cue: CrossfadeCue?
        /// Effective fade duration once bounded by `CrossfadeTransitionPlan` (equals `requested` when no cue).
        var effectiveOverlap: Double
        /// Seconds into the incoming track where the fade starts (leading silence trim).
        var incomingMixIn: Double = 0
        /// The song sits in the active deck's queue (gapless).
        var queued = false
        /// Item time on the current song where the fade starts, once a boundary is set there.
        var fadeAt: Double?
        /// The song is loaded, paused and silent, on the idle deck.
        var preloaded = false
        /// The song was not ready when the fade was due, so it starts when the current one ends.
        var skipped = false
        var id: String { song.id }

        init(song: DeckSong, requested: Double, cue: CrossfadeCue? = nil) {
            self.song = song
            self.requested = requested
            self.cue = cue
            self.effectiveOverlap = requested
        }
    }
    private struct Fade {
        let from: String, to: String, overlap: Double, outgoingGain: Float, incomingMixIn: Double
        var lastLoggedAt = -1.0
    }
    private struct Pending { let next: DeckSong?; let overlap: Double; let cue: CrossfadeCue? }
    private enum FadeEnd { case complete, cut }

    @ObservationIgnored private let decks: [MusicDeck]
    @ObservationIgnored private let scheduleFadeTimer: Bool
    @ObservationIgnored private let clock: () -> Double
    @ObservationIgnored private let logger = Logger(subsystem: Bundle.main.bundleIdentifier ?? "tapedeck", category: "music-engine")
    @ObservationIgnored private var active = 0
    @ObservationIgnored var onEvent: ((EngineEvent) -> Void)?

    private(set) var currentID: String?
    /// The address the current song was loaded from.
    private(set) var currentURL: URL?
    private(set) var isFading = false
    private(set) var log: [TransitionRecord] = []    // last 20

    @ObservationIgnored private var gain: Float = 1
    @ObservationIgnored private var plan: Plan?
    @ObservationIgnored private var fade: Fade?
    @ObservationIgnored private var fadeTimer: Timer?
    /// What the player asked for while a fade ran; it applies when the fade ends.
    @ObservationIgnored private var pending: Pending?
    /// The song that just ended with nothing queued behind it; a `start` in the same breath is a plain reload.
    @ObservationIgnored private var pendingEnd: (id: String, host: Double)?
    /// The newest log record is waiting for the first tick of its song to learn its gap.
    @ObservationIgnored private var awaitingTick: (from: String, to: String, kind: TransitionKind, hostAtEnd: Double)?
    /// Songs that failed while queued; they load afresh when their turn comes.
    @ObservationIgnored private var failedIDs: Set<String> = []
    /// The current song has made a sound. Until then, leaving the deck means it failed, not that it ended.
    @ObservationIgnored private var started = false
    /// When the listener's song was handed to the deck, until its first sound is logged.
    @ObservationIgnored private var startedAt: Double?

    init(decks: [MusicDeck]? = nil, scheduleFadeTimer: Bool = true,
         clock: @escaping () -> Double = { ProcessInfo.processInfo.systemUptime }) {
        let decks = decks ?? [QueueDeck(), QueueDeck()]
        precondition(decks.count == 2, "the engine runs two decks")
        self.decks = decks
        self.scheduleFadeTimer = scheduleFadeTimer
        self.clock = clock
        for (i, deck) in decks.enumerated() {
            deck.onTick = { [weak self] t in self?.deckTicked(i, t) }
            deck.onItemEnd = { [weak self] id in self?.deckEnded(i, id) }
            deck.onFailed = { [weak self] id in self?.deckFailed(i, id) }
            deck.onBoundary = { [weak self] in self?.deckReachedBoundary(i) }
        }
    }

    private var deck: MusicDeck { decks[active] }
    private var idle: MusicDeck { decks[1 - active] }

    /// The current song failed because iOS restarted its media service, not because of its file or stream.
    var servicesWereReset: Bool { deck.servicesWereReset }
    /// Active deck volume.
    var outputVolume: Float { deck.volume }
    /// The current song's length as the deck knows it (its end time, else the item's duration).
    var itemDuration: Double? { deck.itemDuration }
    /// The active `AVPlayerItem`, if backed by `QueueDeck`.
    var currentItem: AVPlayerItem? { deck.currentItem }

    /// How fast everything plays: a book's speed, 1 for songs.
    var rate: Float = 1 {
        didSet { for d in decks { d.rate = rate } }
    }

    /// Enables or bypasses (`audioMix = nil`) the real-time equalizer tap across both decks.
    func setEqualizerEnabled(_ enabled: Bool) {
        for d in decks { d.equalizerEnabled = enabled }
    }

    /// Updates the current song's ReplayGain / normalization gain live without reloading the stream.
    func setCurrentGain(_ newGain: Float) {
        gain = newGain
        applyVolume()
    }

    /// Updates the queued/planned next song's gain live.
    func setNextGain(_ newGain: Float) {
        plan?.song.gain = newGain
    }

    // MARK: Transport

    /// A song the listener chose: no fade. It loads paused; `play()` starts it.
    func start(_ song: DeckSong, at seconds: Double) {
        endFade(.cut, applyPending: false)
        pending = nil
        idle.clear()
        deck.setBoundary(at: nil)
        plan = nil
        failedIDs = []
        started = false
        startedAt = seconds > 0 ? nil : clock()
        gain = song.gain
        deck.load(song)
        deck.pausesAtEnd = true
        applyVolume()
        if seconds > 0 { deck.seek(to: seconds) }
        currentID = song.id
        currentURL = song.url
        if let e = pendingEnd { record(from: e.id, to: song.id, kind: .plain, hostAtEnd: e.host) } else { awaitingTick = nil }
    }

    /// The song to play after this one, or nil for none, and the seconds the two should sound together (0 = a gapless hand-over).
    /// Called again after every queue change, so it replaces the last answer. While a fade runs the answer waits for its end.
    func prepare(next: DeckSong?, overlap: Double, cue: CrossfadeCue? = nil) {
        guard currentID != nil else { return }
        if isFading {
            pending = Pending(next: next, overlap: overlap, cue: cue)
            return
        }
        guard let next else {
            disarm()
            plan = nil
            deck.pausesAtEnd = true
            return
        }
        let requested = overlap >= CrossfadeRules.minimumOverlap ? overlap : 0
        let resolvedCue = requested > 0 ? cue : nil
        if let p = plan, p.song.id == next.id, p.song.end == next.end, p.requested == requested,
           p.cue == resolvedCue,
           p.song.url == next.url || isDue(p) {
            plan?.song.gain = next.gain
            return
        }
        disarm()
        plan = Plan(song: next, requested: requested, cue: resolvedCue)
        arm(at: deck.itemTime)
    }

    /// The planned song is loaded, or about to be: the same song from another address would come too late for the hand-over.
    private func isDue(_ p: Plan) -> Bool {
        guard !failedIDs.contains(p.id), let duration = deck.itemDuration else { return false }
        return p.preloaded || (p.queued && duration - deck.itemTime < CrossfadeRules.prepareLead)
    }

    func play() { deck.play() }

    func pause() {
        endFade(.cut)
        awaitingTick = nil
        deck.pause()
    }

    func seek(to seconds: Double) {
        endFade(.cut)
        deck.seek(to: seconds)
        // A seek never fades. One that lands inside the closing seconds leaves the hand-over to the deck's queue.
        if let p = plan, !p.queued {
            deck.setBoundary(at: nil)
            plan?.fadeAt = nil
            arm(at: seconds)
        }
    }

    /// The length of a song came after it was loaded: it ends there, playing now or queued.
    func setEnd(_ end: Double, of id: String) {
        for d in decks { d.setEnd(end, of: id) }
        if plan?.id == id { plan?.song.end = end }
    }

    func stop() {
        fadeTimer?.invalidate()
        fadeTimer = nil
        isFading = false
        fade = nil
        pending = nil
        for d in decks { d.clear() }
        plan = nil
        awaitingTick = nil
        currentID = nil
        currentURL = nil
    }

    private func applyVolume() {
        if isFading { updateFade() } else { deck.volume = gain }
    }

    // MARK: Preparing the next song

    /// Forget the plan's footprint on the decks: its queue entry, its boundary, its preloaded copy.
    private func disarm() {
        deck.setBoundary(at: nil)
        deck.clearQueued()
        idle.clear()
    }

    /// Puts the planned song where its hand-over happens: a boundary at the fade start, or, with no fade (or no room left for
    /// one), behind the current song in the deck's queue. Without the current song's duration yet, it waits for a later tick.
    private func arm(at time: Double) {
        guard var p = plan, !p.queued, !p.skipped else { return }
        if p.requested > 0 {
            deck.pausesAtEnd = true
            guard let duration = deck.itemDuration else { return }
            if let cue = p.cue {
                let transition = CrossfadeTransitionPlan.make(
                    cue: cue,
                    outgoingDuration: duration,
                    incomingDuration: p.song.end ?? 0,
                    fadeDuration: p.requested
                )
                if transition.fadeDuration >= CrossfadeRules.minimumOverlap, time < transition.fadeStart {
                    p.fadeAt = transition.fadeStart
                    p.effectiveOverlap = transition.fadeDuration
                    p.incomingMixIn = transition.incomingMixIn
                    plan = p
                    deck.setBoundary(at: transition.fadeStart)
                    preloadIfDue()
                    return
                }
            } else if let start = CrossfadeRules.fadeStart(duration: duration, overlap: p.requested, armedAt: time) {
                p.fadeAt = start
                p.effectiveOverlap = p.requested
                p.incomingMixIn = 0
                plan = p
                deck.setBoundary(at: start)
                preloadIfDue()
                return
            }
        }
        deck.setBoundary(at: nil)
        idle.clear()
        deck.enqueue(p.song)
        deck.pausesAtEnd = false
        p.queued = true
        p.fadeAt = nil
        p.preloaded = false
        p.incomingMixIn = 0
        plan = p
    }

    /// `prepareLead` seconds before the fade the next song loads on the idle deck, paused and silent.
    private func preloadIfDue() {
        guard !isFading, var p = plan, !p.queued, !p.preloaded, let at = p.fadeAt,
              deck.itemTime >= at - CrossfadeRules.prepareLead else { return }
        idle.load(p.song)
        if p.incomingMixIn > 0 { idle.seek(to: p.incomingMixIn) }
        idle.volume = 0
        idle.pausesAtEnd = true
        p.preloaded = true
        plan = p
    }

    // MARK: The fade

    private func beginFade() {
        guard !isFading, var p = plan, !p.queued, p.fadeAt != nil, let from = currentID else { return }
        deck.setBoundary(at: nil)
        if !p.preloaded {   // the lead-time load never ran (the clock jumped); load now and see whether it is ready
            idle.load(p.song)
            if p.incomingMixIn > 0 { idle.seek(to: p.incomingMixIn) }
            idle.pausesAtEnd = true
            p.preloaded = true
        }
        guard idle.currentID == p.id, idle.isReady, !failedIDs.contains(p.id) else {
            p.skipped = true
            p.fadeAt = nil
            p.preloaded = false
            plan = p
            idle.clear()
            return
        }
        let outgoingGain = gain
        let incoming = idle
        incoming.volume = 0
        incoming.play()
        plan = nil
        started = false
        active = 1 - active
        currentID = p.id
        currentURL = p.song.url
        gain = p.song.gain
        deck.pausesAtEnd = true
        awaitingTick = nil
        isFading = true
        fade = Fade(from: from, to: p.id, overlap: p.effectiveOverlap, outgoingGain: outgoingGain, incomingMixIn: p.incomingMixIn)
        append(TransitionRecord(from: from, to: p.id, kind: .crossfade, gapMs: nil, overlapMs: nil))
        if scheduleFadeTimer {
            let timer = Timer(timeInterval: 0.05, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.updateFade() }
            }
            RunLoop.main.add(timer, forMode: .common)   // .common: the fade keeps going while a list scrolls
            fadeTimer = timer
        }
        updateFade()
        onEvent?(.advanced(from: from, to: p.id, kind: .crossfade))
    }

    /// Sets both volumes from how far the incoming song has played; ends the fade when it has played the overlap.
    private func updateFade() {
        guard isFading, var f = fade else { return }
        let elapsed = max(0, deck.itemTime - f.incomingMixIn)
        let progress = min(max(elapsed / f.overlap, 0), 1)
        let g = CrossfadeRules.gains(progress: progress)
        idle.volume = g.outgoing * f.outgoingGain      // the idle deck is the outgoing one
        deck.volume = g.incoming * gain
        if elapsed - f.lastLoggedAt >= 0.5 || progress >= 1 {
            f.lastLoggedAt = elapsed
            fade = f
        }
        if progress >= 1 { endFade(.complete) }
    }

    /// Clears the outgoing deck and leaves the incoming one alone at its own volume. A cut is a fade ended early.
    private func endFade(_ how: FadeEnd, applyPending: Bool = true) {
        guard isFading, let f = fade else { return }
        fadeTimer?.invalidate()
        fadeTimer = nil
        let overlapMs = 1000 * max(0, deck.itemTime - f.incomingMixIn)
        idle.clear()
        isFading = false
        fade = nil
        deck.volume = gain
        if let i = log.lastIndex(where: { $0.from == f.from && $0.to == f.to && $0.kind == .crossfade }) {
            log[i] = TransitionRecord(from: f.from, to: f.to, kind: how == .complete ? .crossfade : .cut, gapMs: nil, overlapMs: overlapMs)
            logTransition(log[i])
        }
        let waiting = pending
        pending = nil
        if applyPending, let waiting { prepare(next: waiting.next, overlap: waiting.overlap, cue: waiting.cue) }
    }

    // MARK: Hearing the decks

    private func deckTicked(_ index: Int, _ t: Double) {
        guard index == active, let id = currentID else { return }
        // The queue player moved on to the queued song without saying the last one ended: catch up, or Now Playing stays behind.
        if let next = plan, next.queued, next.id != id, decks[index].currentID == next.id {
            deckEnded(index, id)
            return
        }
        if t > 0, deck.isReady { started = true }   // not ready: a late tick of the song before this one
        if let at = startedAt, started {
            startedAt = nil
            let from = currentURL?.isFileURL == true ? "file" : currentURL?.host() == "127.0.0.1" ? "kept start" : "network"
            logger.info("first sound ms=\(Int(1000 * (self.clock() - at - t)), privacy: .public) from=\(from, privacy: .public)")
        }
        if let a = awaitingTick, a.to == id, !log.isEmpty {
            let gap = 1000 * ((clock() - a.hostAtEnd) - t)
            let done = TransitionRecord(from: a.from, to: a.to, kind: a.kind, gapMs: gap, overlapMs: nil)
            log[log.count - 1] = done
            awaitingTick = nil
            logTransition(done)
        }
        if isFading {
            updateFade()
        } else if let p = plan, !p.queued {
            if p.fadeAt == nil, p.requested > 0, !p.skipped { arm(at: t) }
            preloadIfDue()
            // The boundary observer normally starts the fade; a tick past the start does it if the boundary was missed.
            if let at = plan?.fadeAt, t >= at {
                beginFade()
                if isFading { return }   // `t` belongs to the song that just ended
            }
        }
        onEvent?(.tick(id: id, seconds: t))
    }

    private func deckEnded(_ index: Int, _ ended: String) {
        guard index == active, ended == currentID else { return }
        guard started else { failedToStart(ended); return }
        // A queued song that failed to load is loaded again now that its turn has come: one short hiccup is no reason to skip it.
        guard let next = plan, next.queued, !failedIDs.contains(next.id) else {
            pendingEnd = (ended, clock())
            onEvent?(.ended(id: ended))
            pendingEnd = nil
            return
        }
        plan = nil
        started = false
        currentID = next.id
        currentURL = next.song.url
        gain = next.song.gain
        deck.pausesAtEnd = true
        applyVolume()
        record(from: ended, to: next.id, kind: .gapless, hostAtEnd: clock())
        onEvent?(.advanced(from: ended, to: next.id, kind: .gapless))
    }

    private func deckFailed(_ index: Int, _ id: String) {
        guard index == active, id == currentID else {
            failedIDs.insert(id)
            onEvent?(.queuedFailed(id: id))
            return
        }
        guard started else { failedToStart(id); return }
        // A stream that runs out short of the length its header claims can be reported as failing at its end, while the queue
        // player moves on to the queued song anyway. That is the song's end.
        if let next = plan, next.queued, decks[index].currentID == next.id { deckEnded(index, id) } else { onEvent?(.failed(id: id)) }
    }

    /// The current song failed before it made a sound. The deck is emptied: the queue player would play the queued song by itself
    /// while the player still asks what went wrong.
    private func failedToStart(_ id: String) {
        plan = nil
        deck.clear()
        onEvent?(.failed(id: id))
    }

    private func deckReachedBoundary(_ index: Int) {
        guard index == active, !isFading, plan?.fadeAt != nil else { return }
        beginFade()
    }

    // MARK: Log

    /// Adds a record whose gap is filled in at the song's first tick.
    private func record(from: String, to: String, kind: TransitionKind, hostAtEnd: Double) {
        append(TransitionRecord(from: from, to: to, kind: kind, gapMs: nil, overlapMs: nil))
        awaitingTick = (from, to, kind, hostAtEnd)
    }

    private func append(_ r: TransitionRecord) {
        log.append(r)
        if log.count > 20 { log.removeFirst(log.count - 20) }
    }

    private func logTransition(_ r: TransitionRecord) {
        let gap = r.gapMs.map { String(format: "%.0f", $0) } ?? "nil"
        let overlap = r.overlapMs.map { String(format: "%.0f", $0) } ?? "nil"
        logger.info("transition kind=\(r.kind.rawValue, privacy: .public) gapMs=\(gap, privacy: .public) overlapMs=\(overlap, privacy: .public)")
    }
}
