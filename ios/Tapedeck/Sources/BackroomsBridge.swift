import Observation
import SwiftUI
import TapeDeckKit

/// The account's Backrooms link, song links and Listen Along: the Mac app's `player/desktop/src/backrooms.rs` on the
/// phone. The difference is where the link lives. The TapeDeck server holds it for the whole account, so this app
/// stores no Backrooms token:
/// - What this phone plays goes to the server (`POST /api/backrooms/now`), which checks the privacy rules and tells
///   Backrooms, and the people on this server when this person shares with them. That needs no Backrooms link.
/// - A pairing code is traded for a link, shown for a Yes or No, handed to the server, and dropped.
/// - Listen Along uses the bearer that comes inside its own link, in memory, for as long as the stream is open.
@MainActor @Observable
final class BackroomsLink {
    /// nil: this server has no account link (an older server), or this sign-in is an agent's. A person who isn't the
    /// server's owner is only ever "not connected": the server takes no link from them.
    private(set) var status: BackroomsStatus?
    /// The pairing code being typed.
    var code = ""
    private(set) var pairing = false
    /// A connect, pause or disconnect is on its way to the server.
    private(set) var busy = false
    /// "Pause sharing" with a server from before 0.6.0, which can't pause the link for this phone: the phone stops saying
    /// what it plays. App versions that knew only this one left it set, so `refresh` makes it a pause of the link.
    private(set) var pausedHere = false
    /// Sharing is paused, for the account (`status.paused`) or on this phone.
    var sharingPaused: Bool { status?.shares(pausedHere: pausedHere) == false }
    /// The friend this phone is listening along with.
    private(set) var following: String?
    /// The Mac app's toast. The toast clears it when it leaves.
    var notice: String?
    /// A fresh link waiting for "Share your public listening activity with …?".
    private(set) var confirm: BackroomsPairing?
    /// A song or Listen Along link from outside the app, waiting for a Yes. Any app or website can open one, so
    /// nothing plays, and nothing is told to Backrooms, until the person says so.
    private(set) var ask: DeepLink?

    private static let pausedKey = "backrooms-paused-here"

    @ObservationIgnored private weak var session: Session?
    @ObservationIgnored private weak var player: Player?
    @ObservationIgnored private let api = BackroomsAPI.shared
    @ObservationIgnored private var started = false
    /// A link that opened the app, or came while signed out, waits for the sign-in.
    @ObservationIgnored private var waiting: DeepLink?
    @ObservationIgnored private var pairSeq = 0

    // What this phone plays, for the server.
    @ObservationIgnored private var publisher = ActivityPublisher()
    /// The server was told about something that plays and has not been told it stopped.
    @ObservationIgnored private var active = false
    /// The server has no route for this, or said this sign-in may not use it.
    @ObservationIgnored private var refused = false
    /// The newest report not sent yet (`.some(nil)`: nothing plays). One request at a time, in order.
    @ObservationIgnored private var queued: NowPlaying??
    @ObservationIgnored private var sending = false
    /// After a failed report, the next one waits until then (seconds of uptime), not the next player tick.
    @ObservationIgnored private var retryAt: TimeInterval = 0

    // Listen Along.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var stream: Task<Void, Never>?
    @ObservationIgnored private var frame: (frame: FollowFrame, at: ContinuousClock.Instant)?
    @ObservationIgnored private var loading: String?
    /// The song Listen Along put on.
    @ObservationIgnored private var put: String?
    /// The song the player should hold while following. Another one means you picked something else.
    @ObservationIgnored private var expected: String?
    @ObservationIgnored private var playAt = 0
    /// The queue's `choice` when a song link was opened, or when Listen Along last moved the player.
    @ObservationIgnored private var playChoice: Int?

    private var demo: Bool {
        #if DEBUG
        return session?.demoFeed != nil
        #else
        return false
        #endif
    }

    private var signedIn: Bool { session?.signedIn == true }

    // MARK: start, sign-in changes

    func start(session: Session, player: Player) {
        guard !started else { return }
        started = true
        self.session = session
        self.player = player
        #if DEBUG
        if session.demoFeed != nil {
            // Demo mode has no server: `-TapedeckBackrooms unpaired` or `listening` picks what to show.
            let state = DebugLaunch.value("-TapedeckBackrooms")
            status = state == "unpaired" ? BackroomsStatus() : BackroomsStatus(connected: true, username: "rowan")
            if state == "listening" { following = "alice" }
            return
        }
        #endif
        pausedHere = UserDefaults.standard.bool(forKey: Self.pausedKey)
        watchPlayer()
        sessionChanged()
    }

    func sessionChanged() {
        guard started, !demo else { return }
        guard signedIn else {
            detach()
            pairSeq += 1
            pairing = false
            if let fresh = confirm { drop(fresh) }
            confirm = nil
            ask = nil
            status = nil
            refused = false
            active = false
            session?.told = nil
            queued = nil
            publisher = ActivityPublisher()
            return
        }
        Task {
            await refresh()
            if let link = waiting {
                waiting = nil
                consider(link)
            }
        }
    }

    /// Asks the server for the account's link. The Mac app can change it at any time.
    func refresh() async {
        guard started, !demo, signedIn, let client = session?.client else { return }
        do {
            let fresh = try await client.backrooms()
            guard current(client) else { return }   // signed out, or another account, while it was asked
            status = fresh
            refused = false
            if pausedHere, fresh.connected, fresh.canPause { try? await pauseLink(true) }
            report()
        } catch ClientError.notFound, ClientError.status(403) {
            if current(client) { status = nil }
        } catch {}   // offline: keep what was known
    }

    /// `asked` is still this phone's sign-in.
    private func current(_ asked: Client) -> Bool {
        signedIn && session?.client?.token == asked.token && session?.client?.base == asked.base
    }

    private func say(_ text: String) { notice = text }

    // MARK: links

    /// A `tapedeck://` link from Backrooms or a shared song.
    func open(_ url: URL) {
        guard !demo else { return }
        #if DEBUG
        let local = true
        #else
        let local = false
        #endif
        guard let link = DeepLink.parse(url.absoluteString, allowLocal: local) else { return }
        // Any app may register tapedeck:// too, and iOS doesn't say which one gets a link, so a pairing code in a
        // link could reach another app first. On the phone the code is typed on the Profile page instead.
        if case .pair = link {
            say("Only the server's owner can connect Backrooms: type the code on their Profile page.")
            return
        }
        guard started, signedIn else { waiting = link; return }
        consider(link)
    }

    /// A song or Listen Along link asks first. (Pairing links never get here: see `open`.)
    private func consider(_ link: DeepLink) {
        ask = link
    }

    /// The answer to "Play this song?" or "Listen along with …?".
    func answerLink(yes: Bool) {
        let link = ask
        ask = nil
        guard yes, signedIn, let link else { return }
        handle(link)
    }

    private func handle(_ link: DeepLink) {
        switch link {
        case .pair(let origin, let code):
            guard !pairing else { return }
            pairing = true
            pairSeq += 1
            let seq = pairSeq
            Task {
                let result = await api.pair(origin: origin, code: code, deviceLabel: "iPhone")
                paired(seq, result)
            }
        case .play(let id, let seconds):
            detach()
            playAt = seconds
            playChoice = player?.queue.newChoice()
            lookup(id)
        case .follow(let origin, let host, let token):
            detach()
            following = host
            playChoice = player?.queue.newChoice()   // a radio still loading was asked for before this
            player?.queue.holdsAtEnd = true   // Autoplay moving on by itself would look like you picked something else
            expected = player?.current?.videoId
            report()   // a follower shares nothing
            let gen = generation
            let updates = api.follow(origin: origin, host: host, token: token)
            stream = Task { [weak self] in
                for await update in updates {
                    guard !Task.isCancelled else { return }
                    self?.followed(gen, update)
                }
            }
        }
    }

    // MARK: connect, pause, disconnect

    /// "Connect": no code opens Backrooms, where the code is; a code pairs.
    func connect(open: (URL) -> Void) {
        guard !pairing, !demo else { return }
        let typed = code.trimmingCharacters(in: .whitespacesAndNewlines)
        code = ""
        if typed.isEmpty {
            if let url = URL(string: DeepLink.backrooms) { open(url) }
        } else if DeepLink.pairingCode(typed) {
            handle(.pair(origin: DeepLink.backrooms, code: typed))
        } else {
            say("Enter the 12-character code from Backrooms.")
        }
    }

    private func paired(_ seq: Int, _ result: BackroomsPairing?) {
        guard seq == pairSeq else {
            if let result { drop(result) }
            return
        }
        pairing = false
        guard let result else {
            say("Could not connect. Get a fresh Backrooms code.")
            return
        }
        // A website may open a pairing link. Show who it is before sharing any listening.
        if let older = confirm { drop(older) }
        confirm = result
    }

    /// The answer to "Share your public listening activity with …?".
    func answer(_ fresh: BackroomsPairing, yes: Bool) {
        confirm = nil
        guard yes, signedIn, let client = session?.client else {
            drop(fresh)
            return
        }
        busy = true
        Task {
            defer { busy = false }
            do {
                let adopted = try await client.adoptBackrooms(base: fresh.origin, token: fresh.token, username: fresh.username, paused: false)
                guard current(client) else { return }
                status = adopted
                refused = false
                setPausedHere(false)
                publisher = ActivityPublisher()
                say("Connected to Backrooms.")
            } catch {
                drop(fresh)
                say("Could not save this connection.")
                return
            }
            busy = false
            report()
        }
    }

    /// Ends a link that will not be used.
    private func drop(_ link: BackroomsPairing) {
        Task {
            let gone = await api.revoke(origin: link.origin, token: link.token)
            if !gone { say("Sharing stopped. Check Connected Apps in Backrooms to finish disconnecting.") }
        }
    }

    /// Pauses or resumes the account's link, as every app does: nobody sees what any of its devices plays meanwhile, in
    /// Backrooms or on this server.
    func togglePause() {
        guard status?.canPause == true else {
            setPausedHere(!pausedHere)
            report()
            return
        }
        Task {
            do { try await pauseLink(!sharingPaused) } catch { say("Not changed: \(errorWords(error))") }
            report()
        }
    }

    private func pauseLink(_ pause: Bool) async throws {
        guard !busy, let client = session?.client else { return }
        busy = true
        defer { busy = false }
        let changed = try await client.pauseBackrooms(pause)
        guard current(client) else { return }
        status = changed
        setPausedHere(false)
    }

    private func setPausedHere(_ paused: Bool) {
        pausedHere = paused
        if !demo { UserDefaults.standard.set(paused, forKey: Self.pausedKey) }
    }

    /// Takes down this phone's song and has the server, which holds the token, end the link. When Backrooms doesn't answer,
    /// or the server is too old to ask it, the person ends the link there.
    func disconnect() {
        guard !busy else { return }
        if demo {
            status = BackroomsStatus()
            return
        }
        guard let client = session?.client else { return }
        busy = true
        queued = nil
        active = false
        publisher = ActivityPublisher()
        Task {
            defer { busy = false }
            _ = try? await client.reportNow(nil)
            do {
                let gone = try await client.forgetBackrooms()
                status = gone
                say(gone.ended == true ? "Disconnected from Backrooms."
                    : "Sharing stopped. Check Connected Apps in Backrooms to finish disconnecting.")
            } catch {
                say("Not changed: \(errorWords(error))")
            }
        }
    }

    // MARK: what this phone plays

    private func watchPlayer() {
        guard let player else { return }
        withObservationTracking {
            _ = player.current
            _ = player.isPlaying
            _ = player.time
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                self?.playerChanged()
                self?.watchPlayer()
            }
        }
    }

    private func playerChanged() {
        // The Mac app leaves Listen Along when you pause or pick something else to play. Here Next shows only as a song
        // Listen Along didn't put on.
        if stream != nil, player?.current?.videoId != expected || takenOver() { detach() }
        report()
    }

    /// Tells the server about a new song or chapter, play or pause, a seek, another speed, and every two minutes while it plays.
    private func report() {
        guard !demo, !busy, !refused, let player, status != nil else { return }
        let sharing = following == nil && !sharingPaused
        guard sharing, let playing = playing(in: player) else {
            if active {
                active = false
                publisher = ActivityPublisher()
                enqueue(nil)
            }
            return
        }
        // The server checks the privacy rules itself, and whether anyone may see books, so here everything counts as public.
        let now = ProcessInfo.processInfo.systemUptime
        guard now >= retryAt, publisher.observe(id: playing.key, positionMs: UInt64(playing.positionMs), paused: playing.paused,
                                                rate: playing.rate, isPrivate: false, now: now) == .publish else { return }
        active = true
        enqueue(playing)
    }

    /// The song, the book or the episode the player holds; nil: nothing that can be told.
    private func playing(in player: Player) -> NowPlaying? {
        guard let track = player.current else { return nil }
        let paused = !player.isPlaying
        if let book = track.book {
            let chapter = player.chapterIndex.flatMap { book.chapters.indices.contains($0) ? book.chapters[$0] : nil }
            return NowPlaying(book: book, chapter: chapter, at: player.time, rate: player.playRate, paused: paused)
        }
        guard let id = track.videoId, DeepLink.videoId(id) else { return nil }
        let duration = player.duration > 0 ? NowPlaying.ms(player.duration) : nil
        return NowPlaying(videoId: id, title: track.title, artist: track.artists.isEmpty ? nil : track.artistLine, album: track.album,
                          positionMs: min(NowPlaying.ms(player.time), duration ?? .max), durationMs: duration, paused: paused)
    }

    private func enqueue(_ now: NowPlaying?) {
        queued = .some(now)
        guard !sending, let client = session?.client else { return }
        sending = true
        Task {
            defer { sending = false }
            while let next = queued {
                queued = nil
                // Another sign-in since this loop began: its songs go with its own client, not this one.
                guard current(client) else { queued = nil; return }
                session?.told = next
                do {
                    _ = try await client.reportNow(next)
                    retryAt = 0
                } catch ClientError.notFound, ClientError.status(403) {
                    refused = true
                    queued = nil
                } catch ClientError.unauthorized {
                    queued = nil
                    if current(client) { session?.signedOut() }
                } catch {
                    // Not known to have arrived: send again, but not on every tick while offline. Paused, nothing else would.
                    publisher = ActivityPublisher()
                    retryAt = ProcessInfo.processInfo.systemUptime + 15
                    Task { [weak self] in
                        try? await Task.sleep(for: .seconds(15.5), clock: .suspending)   // the clock of `retryAt`
                        self?.report()
                    }
                }
            }
        }
    }

    // MARK: Listen Along

    /// "Leave". The song plays on.
    func leave() {
        if demo { following = nil }
        detach()
    }

    private func detach() {
        generation += 1
        stream?.cancel()
        stream = nil
        frame = nil
        loading = nil
        put = nil
        expected = nil
        if following != nil {
            following = nil
            player?.queue.holdsAtEnd = false
            report()
        }
    }

    /// Something else was chosen, or the music was stopped, on this phone since the link was opened or the friend last moved the
    /// player: nothing may start by itself then. A call or Siri doesn't end Listen Along when the song goes on after it.
    private func takenOver() -> Bool {
        if following != nil, player?.resumeAfterInterruption == true { playChoice = player?.queue.choice }
        return player?.queue.choice != playChoice
    }

    private func followed(_ gen: Int, _ update: FollowUpdate) {
        guard gen == generation, stream != nil else { return }
        guard case .activity(let next) = update.event else {
            detach()
            say("Listen Along ended.")
            return
        }
        // Headphones that went away between two songs changed nothing that `watchPlayer` sees.
        guard !takenOver() else { detach(); return }
        if let old = frame, old.frame.serverNowMs > next.serverNowMs { return }
        frame = (next, update.at)
        // A song you put on yourself has your own queue behind it, so Listen Along starts it again by itself.
        guard put == next.itemId, player?.current?.videoId == next.itemId else {
            lookup(next.itemId)
            return
        }
        loading = nil
        apply(nil)
    }

    private func lookup(_ id: String) {
        guard loading != id, let client = session?.client else { return }
        loading = id
        let gen = generation
        Task {
            let track = try? await client.listenAlongTrack(id)
            loaded(gen, id, track?.videoId == id ? track : nil)
        }
    }

    private func loaded(_ gen: Int, _ id: String, _ track: Track?) {
        guard gen == generation, loading == id else { return }
        loading = nil
        // The song comes too late when something else was chosen, or paused, meanwhile.
        guard !takenOver() else { detach(); return }
        guard let track, ShelfQueue.playable(track) else {
            detach()
            say("Could not load this song.")
            return
        }
        apply(track)
    }

    /// Puts the player where the friend is: a new song from the friend's position, or a seek when this phone is more
    /// than 2.5 s away. With no friend (a song link) the song starts at the link's time.
    private func apply(_ track: Track?) {
        guard let player, let client = session?.client else { return }
        var seek: Double?
        var paused = false
        if let got = frame {
            let elapsed = Self.seconds(since: got.at)
            if track != nil {
                seek = Double(got.frame.target(elapsed: elapsed)) / 1000
            } else {
                seek = got.frame.seek(localMs: UInt64(NowPlaying.ms(player.time)), elapsed: elapsed)
            }
            paused = got.frame.paused
        } else {
            seek = Double(playAt)
        }
        if var track {
            // The player can seek only inside a length it knows; the friend's stream says it when the server doesn't.
            if (track.duration ?? 0) <= 0, let ms = frame?.frame.durationMs, ms >= 1000 { track.duration = Int(ms / 1000) }
            put = track.videoId
            expected = track.videoId
            player.play([track], at: 0, client: client)
            if let length = track.duration, let at = seek { seek = min(at, Double(length)) }
        }
        if let seek, seek > 0 || track == nil { player.seek(to: seek) }
        if paused {
            if player.isPlaying { player.pause() }
        } else if !player.isPlaying {
            player.resume()
        }
        playChoice = player.queue.choice   // its own songs and pauses count too
    }

    private static func seconds(since start: ContinuousClock.Instant) -> Double {
        let c = start.duration(to: .now).components
        return max(0, Double(c.seconds) + Double(c.attoseconds) / 1e18)
    }
}

/// Puts the link on the app's frame: the Mac app's "Listening along with @friend" bar above the page, its toast above
/// the capsule, the "Connect Backrooms" question, and `tapedeck://` links.
private struct BackroomsLinks: ViewModifier {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.scenePhase) private var phase
    @State private var link = BackroomsLink()

    func body(content: Content) -> some View {
        content
            .safeAreaInset(edge: .top, spacing: 0) {
                if let host = link.following, session.signedIn { followBar(host) }
            }
            .overlay {
                // The toast sits above the Mac frame's capsule. The phone's dock is taller (the tabs, then the
                // capsule), so here the toast goes up by the difference.
                Color.clear.libraryToast($link.notice).padding(.bottom, Th.rootToastLift).allowsHitTesting(false)
            }
            .environment(link)
            .onOpenURL { link.open($0) }
            .task { link.start(session: session, player: player) }
            .onChange(of: session.signedIn) { _, _ in link.sessionChanged() }
            .onChange(of: phase) { _, now in
                if now == .active { Task { await link.refresh() } }
            }
            .alert(Self.askTitle(link.ask), isPresented: Binding(get: { link.ask != nil }, set: { _ in }), presenting: link.ask) { _ in
                Button("Yes") { link.answerLink(yes: true) }
                Button("No", role: .cancel) { link.answerLink(yes: false) }
            } message: { asked in
                Text(Self.askLine(asked))
            }
            .alert("Connect Backrooms", isPresented: Binding(get: { link.confirm != nil }, set: { _ in }), presenting: link.confirm) { fresh in
                Button("Yes") { link.answer(fresh, yes: true) }
                Button("No", role: .cancel) { link.answer(fresh, yes: false) }
            } message: { fresh in
                Text("Share your public listening activity with @\(fresh.username) on \(fresh.origin)?")
            }
    }

    private static func askTitle(_ link: DeepLink?) -> String {
        if case .follow(_, let host, _) = link { return "Listen along with @\(host)?" }
        return "Play a shared song?"
    }

    private static func askLine(_ link: DeepLink) -> String {
        if case .follow(_, let host, _) = link { return "Tapedeck will play what @\(host) plays until you leave." }
        return "A link asks Tapedeck to play a song."
    }


    private func followBar(_ host: String) -> some View {
        HStack(spacing: Th.s8) {
            Text("Listening along with @\(host)").style(Th.label, Th.accent).lineLimit(1)
            Spacer(minLength: 0)
            ProfileUI.PillButton(label: "Leave", small: true) { link.leave() }
                .accessibilityIdentifier("listen-along-leave")
        }
        // The Mac's bar is the 28 pt pill with 4 above and below; the pill's 44 pt tap target reaches past it.
        .padding(.vertical, Th.s4 - (Th.minTap - Th.buttonSmH) / 2)
        .padding(.horizontal, Th.s12)
        .accessibilityIdentifier("listen-along-bar")
    }
}

extension View {
    /// The Backrooms link, Listen Along and `tapedeck://` links for everything inside.
    func backroomsLinks() -> some View { modifier(BackroomsLinks()) }
}

extension Th {
    /// A toast over the whole app (Backrooms', the player's notices) sits above the phone's dock: the tabs, then the
    /// capsule. `libraryToast` clears the Mac frame's capsule only, so these go up by the difference.
    static let rootToastLift = pTabsH + pCapsuleGap + pCapsuleH - pDockLift - capsuleBottom390 - capsuleH390
}
