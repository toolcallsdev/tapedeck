import SwiftUI
import TapeDeckKit

/// Your Library, as Spotify's: the avatar, "Your Library", search and "+"; filter chips that collapse to one; a sort
/// row with a button that goes from list to grid to cover wall; the smart mixes; then Liked Songs and Recently played
/// pinned over the playlists, albums and artists.
/// Playlists open on the Playlists model's own screens (`PlaylistDetailView`, `PlaylistImportView`); Liked Songs,
/// history, activity and downloads push inside this tab's stack.
struct LibraryPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(Router.self) private var router
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var phase
    @State private var model = PlaylistsModel.shared
    @State private var store = LibraryStore()
    @State private var actions = BrowseActions()
    @State private var path: [LibraryRoute] = []
    @State private var filter: LibraryFilter?
    @AppStorage("library.sort") private var sortName = LibrarySort.recents.rawValue
    @AppStorage(LibraryDensity.key) private var density = LibraryDensity.old()
    @State private var searching = false
    @State private var query = ""
    @State private var creating = false
    @State private var bringing = false
    @State private var linkFirst = false
    @State private var gridWidth: CGFloat = 393
    @State private var toast: String?
    @State private var undoJob = 0
    @State private var askUndo = false
    @State private var launched = false

    private var sort: LibrarySort { LibrarySort(rawValue: sortName) ?? .recents }
    private var demo: Bool { session.demoFeed != nil }

    private var shelves: BookShelves { BookStore.shared.shelves }
    private var filters: [LibraryFilter] {
        LibraryFilter.allCases.filter { f in
            switch f {
            case .books: !shelves.books.isEmpty || shelves.state == .expired
            case .podcasts: !shelves.podcasts.isEmpty
            default: true
            }
        }
    }

    private enum Screen { case list, playlist, bring }
    private var screen: Screen { bringing ? .bring : model.openID != nil ? .playlist : .list }

    var body: some View {
        ZStack {
            stack.opacity(screen == .list ? 1 : 0).allowsHitTesting(screen == .list)
            switch screen {
            case .list: EmptyView()
            case .playlist:
                PlaylistDetailView(model: model).background(DS.bg.ignoresSafeArea()).transition(.move(edge: .trailing))
            case .bring:
                PlaylistImportView(model: model, linkFirst: linkFirst) { bringing = false }
                    .background(DS.bg.ignoresSafeArea()).transition(.move(edge: .trailing))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .playlistToast(model.toast)
        .libraryToast($toast)
        .animation(reduceMotion ? nil : .easeOut(duration: Th.motionPush), value: screen)
        .overlay {
            if creating {
                LibraryCreateSheet(
                    close: { creating = false },
                    newPlaylist: { creating = false; Task { await model.newPlaylist() } },
                    importLink: { creating = false; linkFirst = true; bringing = true },
                    bring: { creating = false; linkFirst = false; bringing = true })
                .transition(.opacity)
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: creating)
        .onChange(of: creating) { _, on in router.scrimHidden = on }
        .onDisappear { router.scrimHidden = false }
        .confirmationDialog("Delete the files download #\(undoJob) added to your library?", isPresented: $askUndo, titleVisibility: .visible) {
            Button("Undo", role: .destructive) { Task { await undo(undoJob) } }
        }
        .task(id: session.client?.token) { await run() }
        .task(id: session.client?.token) { await BookStore.shared.load(session) }
        // Another app may have gone on with a book.
        .onChange(of: phase) { _, now in
            if now == .active, shelves.state == .on { Task { await BookStore.shared.load(session) } }
        }
        .onChange(of: filters) { _, now in if let filter, !now.contains(filter) { self.filter = nil } }
        .task(id: coverKey) { await store.loadCovers(model.lists.ready ?? [], client: session.client, demo: demo) }
        .onAppear { applyLaunch() }
    }

    private var coverKey: String { (model.lists.ready ?? []).map { "\($0.id)\($0.count)" }.joined(separator: ",") }

    // MARK: the stack

    private var stack: some View {
        NavigationStack(path: $path) {
            VStack(spacing: 0) {
                TabHeader("Your Library") {
                    HeaderTool(symbol: "magnifyingglass", label: "Search your library", id: "library-search") {
                        withAnimation(.snappy(duration: 0.2)) { searching.toggle() }
                        if !searching { query = "" }
                    }
                    if !model.forbidden {
                        HeaderTool(symbol: "plus", label: "Create", id: "library-create") { creating = true }
                    }
                }
                if searching {
                    LibraryFindField(prompt: "Find in Your Library", text: $query)
                        .padding(.horizontal, DS.inset).padding(.bottom, 8)
                        .transition(.opacity)
                }
                ChipRow(items: filters, label: { $0.rawValue }, selection: $filter, collapses: true)
                    .frame(height: DS.minTap)
                if filter != .downloaded {
                    LibrarySortRow(sort: Binding(get: { sort }, set: { sortName = $0.rawValue }), density: filter == .songs ? nil : $density)
                        .padding(.top, 4)
                }
                ScrollView {
                    content
                    Color.clear.frame(height: 24)
                }
                // The page's width, not the content's: a scroll view grows to content that is too wide, and a grid laid out
                // for another width would report that one back.
                .frame(minWidth: 0, maxWidth: .infinity)
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { gridWidth = $0 }
                .refreshable { await reload() }
                .scrollDismissesKeyboard(.immediately)
            }
            .background(DS.bg.ignoresSafeArea())
            .toolbar(.hidden, for: .navigationBar)
            .browseHost(actions, pushes: false)
            .navigationDestination(for: LibraryRoute.self) { route in
                destination(route)
                    .background(DS.bg.ignoresSafeArea())
                    .toolbarBackground(DS.bg, for: .navigationBar)
                    .toolbarColorScheme(.dark, for: .navigationBar)
            }
            .onChange(of: actions.page) { _, p in if let p { actions.page = nil; path.append(.page(p)) } }
            .onChange(of: router.section) { _, s in go(s) }
        }
        .tint(DS.text)
    }

    @ViewBuilder private func destination(_ route: LibraryRoute) -> some View {
        switch route {
        case .likes: LikesPage().navigationTitle("").navigationBarTitleDisplayMode(.inline)
        case .history: HistoryPage().navigationTitle("Recently played").navigationBarTitleDisplayMode(.inline)
        case .activity: ActivityPage().navigationTitle("Download activity").navigationBarTitleDisplayMode(.inline)
        case .mix(let id): SmartMixPage(mix: store.mixes.first { $0.id == id }, actions: actions) { await reload() }
        case .downloads: DownloadsPage().navigationTitle("Downloads").navigationBarTitleDisplayMode(.inline)
        case .page(let page): BrowsePage(page: page)
        }
    }

    // MARK: the list

    private var q: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func matches(_ e: LibraryEntry) -> Bool {
        q.isEmpty || e.title.localizedCaseInsensitiveContains(q) || e.creator.localizedCaseInsensitiveContains(q)
    }

    private var entries: [LibraryEntry] {
        let playlists = store.playlistEntries(model.lists.ready ?? []).filter(matches)
        let albums = store.albums.filter(matches), artists = store.artists.filter(matches)
        switch filter {
        case .playlists: return playlists.sorted(by: sort)
        case .albums: return albums.sorted(by: sort)
        case .artists: return artists.sorted(by: sort)
        case .books: return Self.entries(shelves.books).filter(matches).sorted(by: sort)
        case .podcasts: return Self.entries(shelves.podcasts).filter(matches).sorted(by: sort)
        default:
            // Without a chip only what they are in the middle of, before the rest; a search finds every book and podcast.
            let going = q.isEmpty ? Self.entries(shelves.going)
                : (Self.entries(shelves.books + shelves.episodes) + Self.entries(shelves.podcasts)).filter(matches)
            if sort == .recents || sort == .added { return going + playlists.sorted(by: sort) + albums.sorted(by: sort) + artists.sorted(by: sort) }
            return going + (playlists + albums + artists).sorted(by: sort)
        }
    }

    private static func entries(_ books: [Book]) -> [LibraryEntry] { books.enumerated().map { LibraryEntry($1, at: $0) } }
    private static func entries(_ podcasts: [Podcast]) -> [LibraryEntry] { podcasts.enumerated().map { LibraryEntry($1, at: $0) } }

    private var showsPinned: Bool { (filter == nil || filter == .playlists) && (q.isEmpty || "liked songs".contains(q.lowercased())) }
    private var showsHistory: Bool { filter == nil && (q.isEmpty || "recently played".contains(q.lowercased())) }

    /// The mixes stand over everything in the library, and over the playlists; a search looks past them.
    private var showsMixes: Bool { (filter == nil || filter == .playlists) && q.isEmpty && !store.mixes.isEmpty }

    private var likedSubtitle: String {
        guard let n = store.likes?.count else { return "Playlist" }
        return "Playlist \u{2022} \(n) \(n == 1 ? "song" : "songs")"
    }

    @ViewBuilder private var content: some View {
        switch filter {
        case .songs: songs
        case .downloaded: downloaded
        // The list says why there are none; the grid has no words.
        case .albums where entries.isEmpty, .artists where entries.isEmpty, .books where entries.isEmpty, .podcasts where entries.isEmpty: listContent
        default:
            VStack(spacing: 0) {
                if showsMixes {
                    SmartMixShelf(mixes: store.mixes, side: min(columns(3, gap: DS.inset, edge: DS.inset), 160)) { path.append(.mix($0.id)) }
                        .transition(.opacity)
                }
                switch density {
                case .list: listContent
                case .grid: gridContent
                case .wall: wallContent
                }
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: showsMixes)
        }
    }

    private var listContent: some View {
        LazyVStack(spacing: 0) {
            if showsPinned {
                Button { path.append(.likes) } label: {
                    LibraryListRow(title: "Liked Songs", subtitle: likedSubtitle, pinned: true) { LikedTile(size: DS.libraryArt) }
                }
                .buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityIdentifier("library-liked")
            }
            if showsHistory {
                Button { path.append(.history) } label: {
                    LibraryListRow(title: "Recently played", subtitle: "History \u{2022} what you listened to") {
                        SymbolTile(symbol: "clock.arrow.circlepath", size: DS.libraryArt)
                    }
                }
                .buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityIdentifier("library-history")
            }
            if filter == .books, shelves.state == .expired {
                Button { router.account = .system } label: {
                    LibraryListRow(title: "Audiobookshelf", subtitle: "Sign in again") {
                        SymbolTile(symbol: "books.vertical.fill", size: DS.libraryArt)
                    }
                }
                .buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityIdentifier("library-books-expired")
            }
            ForEach(entries) { e in
                Button { open(e) } label: {
                    LibraryListRow(title: e.title, subtitle: e.subtitle, busy: e.playlist?.state == "importing", failed: e.playlist?.state == "failed") {
                        LibraryArt(covers: e.covers, size: DS.libraryArt, round: e.kind == .artist)
                    }
                }
                .buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityIdentifier("library-entry")
            }
            tail
        }
    }

    /// How wide each of `n` columns is, with `gap` between them and `edge` on both sides of the page.
    private func columns(_ n: CGFloat, gap: CGFloat, edge: CGFloat) -> CGFloat { max(80, (gridWidth - 2 * edge - (n - 1) * gap) / n) }

    /// A phone has two columns of covers with names; a wider page as many as keep the covers under 200 pt.
    private var gridContent: some View {
        let n = max(2, ((gridWidth - DS.inset) / 216).rounded(.up))
        let side = columns(n, gap: DS.inset, edge: DS.inset)
        let cols = Array(repeating: GridItem(.fixed(side), spacing: DS.inset, alignment: .top), count: Int(n))
        return LazyVGrid(columns: cols, spacing: 24) {
            if showsPinned {
                Button { path.append(.likes) } label: {
                    LibraryGridCell(title: "Liked Songs", subtitle: likedSubtitle, pinned: true, side: side) { LikedTile(size: side) }
                }.buttonStyle(PressScale(scale: DS.pressMedia))
            }
            if showsHistory {
                Button { path.append(.history) } label: {
                    LibraryGridCell(title: "Recently played", subtitle: "History", side: side) { SymbolTile(symbol: "clock.arrow.circlepath", size: side) }
                }.buttonStyle(PressScale(scale: DS.pressMedia))
            }
            ForEach(entries) { e in
                Button { open(e) } label: {
                    LibraryGridCell(title: e.title, subtitle: e.subtitle, busy: e.playlist?.state == "importing", side: side) {
                        LibraryArt(covers: e.covers, size: side, round: e.kind == .artist)
                    }
                }.buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityIdentifier("library-entry")
            }
            if filter == nil || filter == .playlists {
                Button { creating = true } label: { LibraryPlaceholderTile(symbol: "plus", label: "Add a playlist", side: side) }
                    .buttonStyle(PressScale(scale: DS.pressMedia))
                Button { linkFirst = false; bringing = true } label: { LibraryPlaceholderTile(symbol: "square.and.arrow.down", label: "Import your music", side: side) }
                    .buttonStyle(PressScale(scale: DS.pressMedia))
            }
        }
        .padding(.horizontal, DS.inset)
        .padding(.top, 8)
    }

    /// The covers alone, three to a row with nothing between them (more on a wide page). "New playlist" and the import
    /// are behind the "+" at the top of the page.
    private var wallContent: some View {
        let n = max(3, (gridWidth / 180).rounded(.down))
        let side = columns(n, gap: 0, edge: 0)
        return LazyVGrid(columns: Array(repeating: GridItem(.fixed(side), spacing: 0), count: Int(n)), spacing: 0) {
            if showsPinned {
                Button { path.append(.likes) } label: {
                    LibraryWallTile(title: "Liked Songs", subtitle: likedSubtitle, named: true, side: side) { LikedTile(size: side, radius: 0) }
                }.buttonStyle(PressScale(scale: DS.pressMedia))
            }
            if showsHistory {
                Button { path.append(.history) } label: {
                    LibraryWallTile(title: "Recently played", subtitle: "History", named: true, side: side) {
                        SymbolTile(symbol: "clock.arrow.circlepath", size: side, radius: 0)
                    }
                }.buttonStyle(PressScale(scale: DS.pressMedia))
            }
            ForEach(entries) { e in
                Button { open(e) } label: {
                    LibraryWallTile(title: e.title, subtitle: e.subtitle, named: e.covers.isEmpty || e.kind == .artist, busy: e.playlist?.state == "importing", side: side) {
                        LibraryArt(covers: e.covers, size: side, radius: 0)
                    }
                }.buttonStyle(PressScale(scale: DS.pressMedia))
                .accessibilityIdentifier("library-entry")
            }
        }
    }

    /// Under the list: a banner when the playlists can't load, dots while they do, and the empty state.
    @ViewBuilder private var tail: some View {
        switch model.lists {
        case .failed(let words) where !model.forbidden:
            Banner(message: words).padding(.horizontal, DS.inset).padding(.vertical, 8)
        case .failed(let words) where filter == .playlists || entries.isEmpty:
            // This sign-in may not use playlists (an agent token): say so instead of offering ones it can't make.
            DSEmpty(symbol: "lock", title: "Playlists aren't available here", message: words)
                .padding(.top, 48)
        case .idle, .loading:
            if entries.isEmpty { LoadingDots() }
        default:
            if entries.isEmpty && !showsPinned && !q.isEmpty {
                DSEmpty(symbol: "magnifyingglass", title: "Nothing matches \u{201C}\(q)\u{201D}", message: "Try another name.")
                    .padding(.top, 48)
            } else if entries.isEmpty && filter == .playlists && q.isEmpty {
                DSEmpty(symbol: "music.note.list", title: "Make your first playlist", message: "Collect songs you love in one place.",
                        action: (label: "New playlist", run: { Task { await model.newPlaylist() } }))
                    .padding(.top, 32)
            } else if entries.isEmpty && (filter == .albums || filter == .artists), let f = store.failure {
                LibraryFailure(error: f) { Task { await reload() } }
            } else if entries.isEmpty && (filter == .albums || filter == .artists) {
                DSEmpty(symbol: filter == .albums ? "square.stack" : "person.2", title: filter == .albums ? "No albums yet" : "No artists yet",
                        message: "Like or download songs and they show up here.")
                    .padding(.top, 48)
            }
        }
    }

    private func open(_ e: LibraryEntry) {
        Haptic.selection()
        if let p = e.playlist {
            Task { await model.open(p.id) }
        } else if let page = e.page {
            path.append(.page(page))
        } else {
            // No page id for it: show its songs.
            query = e.title
            searching = true
            withAnimation { filter = .songs }
        }
    }

    // MARK: songs and downloads

    private var shownSongs: [Track] {
        let all = (store.songs ?? [])
        let found = q.isEmpty ? all : LibraryText.filter(all, q)
        switch sort {
        case .recents, .added: return found   // as the server sends them: the newest first
        case .alpha: return LibraryText.alphabetical(found)
        case .artist: return LibraryText.alphabetical(found, byArtist: true)
        }
    }

    @ViewBuilder private var songs: some View {
        if store.songs == nil {
            if let f = store.failure { LibraryFailure(error: f) { Task { await reload() } } } else { LoadingDots() }
        } else if shownSongs.isEmpty {
            DSEmpty(symbol: "music.note", title: q.isEmpty ? "No songs yet" : "No songs match \u{201C}\(q)\u{201D}",
                    message: q.isEmpty ? "Songs you download into your library show up here." : nil)
                .padding(.top, 48)
        } else {
            LazyVStack(spacing: 0) {
                ForEach(Array(shownSongs.enumerated()), id: \.offset) { i, t in
                    LibrarySongRow(track: t, playing: player.current?.videoId == t.videoId && t.videoId != nil) { play(shownSongs, at: i) } trailing: {
                        LibraryRowMenu(track: t, toast: $toast) {
                            if let job = t.job {
                                Button("Undo this download", role: .destructive) { undoJob = job; askUndo = true }
                            }
                        }
                    }
                }
            }
        }
    }

    private var downloaded: some View {
        let count = DownloadStore.shared.index.entries.count
        return VStack(spacing: 0) {
            Button { path.append(.downloads) } label: {
                LibraryListRow(title: "Downloads", subtitle: count == 0 ? "On this iPhone" : "\(count) \(count == 1 ? "song" : "songs") \u{2022} On this iPhone") {
                    SymbolTile(symbol: "arrow.down.circle.fill", size: DS.libraryArt)
                }
            }
            .buttonStyle(PressScale(scale: DS.pressMedia))
            .accessibilityIdentifier("library-downloads")
            Button { path.append(.activity) } label: {
                LibraryListRow(title: "Download activity", subtitle: "Jobs sent to your library") {
                    SymbolTile(symbol: "arrow.triangle.2.circlepath", size: DS.libraryArt)
                }
            }
            .buttonStyle(PressScale(scale: DS.pressMedia))
            .accessibilityIdentifier("library-activity")
        }
    }

    // MARK: loading

    private func play(_ list: [Track], at i: Int) {
        guard let client = session.client else { return }
        player.play(list, at: i, client: client)
    }

    private func reload() async {
        async let books: Void = BookStore.shared.load(session)
        await model.loadLists()
        await store.load(client: session.client, demoFeed: session.demoFeed) { session.signedOut() }
        await books
    }

    /// Load, then reload every 1.5 s what an import is still filling in, for as long as this page is on screen.
    private func run() async {
        model.attach(session.client, demo: demo) { session.signedOut() }
        await model.loadLists()
        await store.load(client: session.client, demoFeed: session.demoFeed) { session.signedOut() }
        #if DEBUG
        await openForScreenshot()
        #endif
        await model.loadImport()
        while true {
            do { try await Task.sleep(for: .milliseconds(Th.playlistPollMs)) } catch { return }
            await model.poll()
            if model.importRunning {
                await model.loadImport()
                if !model.importRunning { await model.loadLists() }
            }
        }
    }

    /// Opens a place in Your Library (a Search tile, or `-TapedeckOpen`), then forgets it, so the next visit to the
    /// tab opens on the library itself.
    private func go(_ section: Router.Section) {
        switch section {
        case .likes: path = [.likes]
        case .history: path = [.history]
        case .activity: path = [.activity]
        case .playlists: path = []; filter = .playlists; query = ""; searching = false
        case .library: return
        }
        // An open playlist, the import page and the create card are drawn over the stack: close them, or they hide the place.
        model.close(); bringing = false; creating = false
        router.section = .library
    }

    /// `-TapedeckOpen Likes|Playlists|History|Activity|Library` still work: each lands on its place in this layout.
    private func applyLaunch() {
        guard !launched else { return }
        launched = true
        go(router.section)
        #if DEBUG
        switch BrowseDemo.argument("-TapedeckLibrary") {
        case "grid": density = .grid
        case "wall": density = .wall
        case "songs": filter = .songs
        case "albums": filter = .albums
        case "artists": filter = .artists
        case "downloaded": filter = .downloaded
        case "create": creating = true
        case "search": searching = true
        case "alpha": sortName = LibrarySort.alpha.rawValue
        case "list": density = .list
        case "mix": path.append(.mix("favorites"))
        default: break
        }
        #endif
    }

    #if DEBUG
    /// Screenshots: `-TapedeckPlaylists <screen>` opens one of the screens behind the list, with demo data.
    private func openForScreenshot() async {
        let rows = model.lists.ready ?? []
        switch BrowseDemo.argument("-TapedeckPlaylists") {
        case "playlist":
            if let p = rows.first(where: { $0.state == "ready" && $0.count > 0 }) ?? rows.first { await model.open(p.id) }
        case "importing":
            if let p = rows.first(where: { $0.state == "importing" }) { await model.open(p.id) }
        case "import": bringing = true
        case "import-running": model.showDemoImport(running: true); bringing = true
        case "import-done": model.showDemoImport(running: false); bringing = true
        default: break
        }
    }
    #endif

    /// Removes the files of the job that wrote a row, then reloads. The words are the Mac app's.
    private func undo(_ job: Int) async {
        guard let client = session.client else { return }
        do {
            let removed = try await client.undoJob(job)
            toast = LibraryText.removed(removed)
            await store.load(client: client, demoFeed: session.demoFeed) { session.signedOut() }
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch ClientError.status(409) {
            toast = "That download is still running. Undo it when it ends."
        } catch {
            toast = "Undo failed: \(libraryError(error).errorDescription ?? "")"
        }
    }
}
