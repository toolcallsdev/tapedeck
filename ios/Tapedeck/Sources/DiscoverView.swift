import SwiftUI
import TapeDeckKit

/// Home, laid out as Spotify's (`home-1`..`home-4`): the avatar with filter chips beside it, a 2-column grid of
/// shortcuts, "Start listening"-style song rows for the quick picks (`Shelf.drawsRows`), the album of the day, then a
/// shelf of 145 pt cards for everything else, each with "Show all". The last feed is kept on disk and shown at once; a fresh one loads
/// behind it, and pulling down refreshes.
struct DiscoverView: View {
    @Environment(Session.self) private var session
    @Environment(Router.self) private var router
    @Environment(\.scenePhase) private var phase
    @State private var actions = BrowseActions()
    @State private var feed: Feed?
    @State private var error: String?
    @State private var chip = HomeChip.all
    @State private var loadedAt: Date?
    /// `session.clears` when `feed` was loaded: one from before plays were cleared shows songs that are gone.
    @State private var feedClears = 0
    /// The shelf whose "Show all" page is open.
    @State private var allShelf: String?
    @State private var more: MoreTarget?

    var body: some View {
        // The feed on screen, else the one saved last time (read once, then kept in memory).
        let current = feedClears == session.clears ? feed : nil
        let shown = (current ?? session.demoFeed ?? HomeFeedCache.cached(session))?.without(Set(session.turnedDown.keys))
        // The person looks at Home: the app is open, on this tab, without a "Show all" page over it (a new feed may not have
        // its shelf). Coming back to the app is not an appearance, nor is coming back to this tab under the dock.
        let showing = phase != .background && router.tab == .discover && allShelf == nil
        NavigationStack {
            GeometryReader { geo in
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            HomeHeader(chip: $chip)
                            if let shown {
                                page(shown)
                            } else if let error {
                                Failure(message: error) {
                                    self.error = nil
                                    Task { await load(refresh: false) }
                                }
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, minHeight: max(0, geo.size.height - 120))
                            } else {
                                LoadingDots().padding(.top, 80)
                            }
                        }
                    }
                    .refreshable { await load(refresh: true) }
                    .onAppear { scrollForScreenshot(proxy) }
                }
            }
            .background(DS.bg.ignoresSafeArea())
            .toolbar(.hidden, for: .navigationBar)
            .browseHost(actions)
            .navigationDestination(isPresented: Binding(get: { allShelf != nil }, set: { if !$0 { allShelf = nil } })) {
                if let shelf = shown?.shelves.first(where: { $0.id == allShelf }) {
                    ShelfGridPage(shelf: shelf, actions: actions)
                }
            }
            .sheet(item: $more) { SongSheet(track: $0.track) }
        }
        .tint(DS.text)
        .task(id: showing ? session.clears : -1) { if showing { await load(refresh: false) } }
    }

    private func page(_ feed: Feed) -> some View {
        let shelves = feed.shelves(for: chip)
        let picks = chip == .all ? ShortcutPick.picks(feed.shelves) : []
        let daily = chip == .all || chip == .albums ? HomeFeedCache.albumOfDay(from: feed, for: session) : nil
        return LazyVStack(alignment: .leading, spacing: 0) {
            if let error {
                // The last feed stays on screen when a refresh fails; the reason sits above it.
                Banner(message: error).padding(.horizontal, DS.inset).padding(.bottom, 16)
            }
            if !picks.isEmpty {
                ShortcutGrid(picks: picks).padding(.top, 4).padding(.bottom, 16)
            }
            if shelves.isEmpty {
                DSEmpty(symbol: "music.note.list", title: "Nothing here yet", message: "Nothing in your feed matches this filter.")
                    .padding(.top, 48)
            }
            ForEach(shelves) { shelf in
                HomeShelf(shelf: shelf, rows: shelf.drawsRows || chip == .songs, showAll: { allShelf = shelf.id }, more: $more)
                    .padding(.bottom, DS.sectionGap)
                if let daily, shelf.id == shelves.first?.id {
                    AlbumOfDayCard(album: daily).padding(.bottom, DS.sectionGap).id("album-of-day")
                }
            }
            // Room for the tab bar and the mini player.
            Color.clear.frame(height: 24)
        }
    }

    /// Debug builds: `-TapedeckScrollTo album-of-day` shows the page from there, for CI's screenshots.
    private func scrollForScreenshot(_ proxy: ScrollViewProxy) {
        #if DEBUG
        guard let target = DebugLaunch.value("-TapedeckScrollTo") else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            proxy.scrollTo(target, anchor: .center)
        }
        #endif
    }

    /// Loads the feed. A feed loaded a moment ago is kept unless this is a pull to refresh.
    private func load(refresh: Bool) async {
        if let demo = session.demoFeed { feed = demo; return }
        guard let client = session.client else { return }
        let clears = session.clears
        if !refresh, feed != nil, feedClears == clears, let at = loadedAt, Date().timeIntervalSince(at) < 60 { return }
        do {
            let asked = session.hearts.sent(waiting: Outbox.app.pending)
            let loaded = try await client.feed(refresh: refresh)
            session.hearts.hear(loaded.shelves.flatMap(\.items), asked: asked)
            if session.clears != clears { return }   // plays were cleared meanwhile, and the page asks again
            feed = loaded
            feedClears = clears
            loadedAt = Date()
            error = nil
            HomeFeedCache.save(loaded, for: session)
            let urls = loaded.shelves.prefix(4).flatMap(\.items).prefix(24)
                .compactMap { $0.cover.flatMap { client.coverURL($0, px: 320) } }
            CoverLoader.shared.prefetch(urls)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            if Task.isCancelled { return }
            self.error = error.errorDescription ?? error.localizedDescription
        }
    }
}

extension Shelf {
    /// Rows of songs with "Play all", as the Mac draws its quick picks (`is_rows_shelf`: "genius-mix"). A shelf whose
    /// id is "songs" (the first shelf of the recorded feed that demo mode shows) holds only songs and is drawn the same way.
    var drawsRows: Bool { isRows || id == "songs" }
}

extension Track {
    /// The link "Copy link" copies for a song (`share_link` in `player/core/src/types.rs`).
    var songLink: String? {
        guard kind == .song, let v = videoId, !v.isEmpty else { return nil }
        return "https://song.link/y/\(v)"
    }
}

extension Player {
    /// This song is the one playing or paused now: its title is drawn in the accent colour.
    func isCurrent(_ t: Track) -> Bool {
        guard let v = t.videoId, !v.isEmpty else { return false }
        return current?.videoId == v
    }
}
