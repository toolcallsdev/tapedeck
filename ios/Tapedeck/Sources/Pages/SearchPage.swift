import SwiftUI
import TapeDeckKit

/// Search, laid out as Spotify's (`searchlanding-*`, `searchresults-*`). At rest: the "Search" title, a white 44 pt field
/// that stays at the top while the page scrolls, recent searches, and a grid of colour tiles. Focused or typing: the
/// title goes, the field turns dark with "Cancel", and the one chip row (All, Songs, Albums, Artists, Playlists) sits
/// under it. Results arrive per keystroke after a short pause. A pasted Spotify link shows as a link card, and a search
/// that finds nothing is tried again on the Spotify catalog by itself.
struct SearchPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var actions = BrowseActions()
    /// What the field holds, and what was last asked for (trimmed; typing settles into it after a pause).
    @State private var text: String
    @State private var query: String
    @State private var chip: SearchChip
    @State private var results: BrowseLoad<SearchAll> = .idle
    /// The question `results` answers.
    @State private var shown: Ask?
    @State private var viaSpotify = false
    @State private var spotify: BrowseLoad<SpotifyImport> = .idle
    @State private var recents = RecentSearches.load()
    @State private var started = false
    @State private var more: MoreTarget?
    @State private var allShelf: String?
    @FocusState private var focused: Bool
    @Environment(Router.self) private var router
    @AppStorage(SearchSettings.includeVideoSongs) private var includeVideoSongs = false

    private struct Ask: Hashable {
        var query: String
        var chip: SearchChip
        var includeVideos: Bool
    }

    init() {
        var q = ""
        var c = SearchChip.all
        #if DEBUG
        // Screenshots: `-TapedeckQuery <word>` and `-TapedeckFilter Songs|Albums|Artists|Playlists` start with results on screen.
        q = BrowseDemo.argument("-TapedeckQuery") ?? ""
        c = BrowseDemo.argument("-TapedeckFilter").flatMap { SearchChip(rawValue: $0.lowercased()) } ?? .all
        #endif
        _text = State(initialValue: q)
        _query = State(initialValue: q)
        _chip = State(initialValue: c)
    }

    private var typed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var isLink: Bool { BrowseText.spotifyLink(typed) != nil }
    /// The field is in use: focused, or holding words.
    private var searching: Bool { focused || !text.isEmpty }
    private var feed: Feed? { session.demoFeed ?? HomeFeedCache.cached(session) }

    var body: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                    if !searching { TabHeader("Search") }
                    Section {
                        content
                    } header: {
                        pinnedBar
                    }
                }
            }
            .scrollDismissesKeyboard(.immediately)
            .background(DS.bg.ignoresSafeArea())
            .toolbar(.hidden, for: .navigationBar)
            .browseHost(actions)
            .navigationDestination(isPresented: Binding(get: { allShelf != nil }, set: { if !$0 { allShelf = nil } })) {
                if let shelf = feed?.shelves.first(where: { $0.id == allShelf }) { ShelfGridPage(shelf: shelf, actions: actions) }
            }
            .sheet(item: $more) { SongSheet(track: $0.track) }
        }
        .tint(DS.text)
        .task(id: text) { await settle() }
        .task(id: Ask(query: query, chip: chip, includeVideos: includeVideoSongs)) { await load() }
        .task { start() }
    }

    // MARK: the pinned field and chips

    private var pinnedBar: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                field
                if searching {
                    Button("Cancel") { cancel() }
                        .font(DS.font(14)).foregroundStyle(DS.text)
                        .buttonStyle(PressFade())
                        .frame(minHeight: DS.minTap)
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                        .accessibilityIdentifier("search-cancel")
                }
            }
            .padding(.horizontal, DS.inset)
            .padding(.vertical, 8)
            if !typed.isEmpty && !isLink { chips }
        }
        .background(DS.bg)
        .animation(.easeOut(duration: 0.25), value: searching)
    }

    /// White and 44 pt at rest (Spotify's signature), dark `#2A2A2A` and 40 pt once it is in use.
    private var field: some View {
        let on = searching
        return HStack(spacing: 10) {
            Image(systemName: "magnifyingglass").font(.system(size: on ? 17 : 20, weight: .medium))
                .foregroundStyle(on ? DS.text2 : .black)
            TextField("", text: $text, prompt: Text("Songs, albums, artists, or a link")
                .font(DS.font(16, .semibold)).foregroundColor(on ? DS.text2 : Color(white: 0.07)))
                .font(DS.font(16)).foregroundStyle(DS.text)
                .tint(DS.accent)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.search)
                .focused($focused)
                .onSubmit(submit)
                .accessibilityIdentifier("search-field")
            if !text.isEmpty {
                Button { text = ""; focused = true } label: {
                    Image(systemName: "xmark.circle.fill").font(.system(size: 18)).foregroundStyle(DS.text2)
                        .frame(width: DS.minTap, height: DS.minTap).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.trailing, -12)
                .accessibilityLabel("Clear search")
                .accessibilityIdentifier("search-clear")
            }
        }
        .padding(.horizontal, 12)
        .frame(height: on ? 40 : 44)
        .background(on ? DS.card : .white, in: RoundedRectangle(cornerRadius: on ? 6 : DS.rCard))
        .contentShape(Rectangle())
        .onTapGesture { focused = true }
    }

    private var chips: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(SearchChip.allCases, id: \.self) { c in
                    FilterChip(label: c.label, selected: chip == c) { withAnimation(.snappy(duration: 0.2)) { chip = c } }
                        .accessibilityIdentifier("search-kind-\(c.rawValue)")
                }
            }
            .padding(.horizontal, DS.inset)
        }
    }

    // MARK: the page under the field

    @ViewBuilder private var content: some View {
        if !searching {
            SearchLanding(feed: feed, recents: recents, pickRecent: choose, removeRecent: { recents = RecentSearches.remove($0) }, go: go)
        } else if typed.isEmpty {
            recentList
        } else if isLink {
            switch spotify {
            case .ready(let list): SpotifyLinkResult(list: list, find: find)
            case .failed(let message): failure(message)
            default: LoadingDots().padding(.top, 48)
            }
        } else {
            let words = suggestions
            if shown?.query != typed && !words.isEmpty {
                VStack(spacing: 0) {
                    ForEach(words, id: \.self) { w in SearchWordRow(symbol: "magnifyingglass", text: w, typed: typed) { choose(w) } }
                }
                .padding(.top, 4)
            } else {
                resultsBody
            }
        }
    }

    @ViewBuilder private var resultsBody: some View {
        switch results {
        case .ready(let found) where found.isEmpty:
            DSEmpty(symbol: "magnifyingglass", title: "No results for \"\(shown?.query ?? query)\"",
                    message: "Check the spelling, or paste a link.")
                .padding(.top, 64)
        case .ready(let found):
            SearchResultsList(found: found, query: shown?.query ?? query, chip: chip, showAll: { c in withAnimation(.snappy(duration: 0.2)) { chip = c } },
                              remember: { recents = RecentSearches.add(query) }, more: $more)
            if viaSpotify {
                Text("Nothing on YouTube Music, so these come from the Spotify catalog and play through YouTube Music.")
                    .font(DS.caption).foregroundStyle(DS.text2).padding(.horizontal, DS.inset).padding(.bottom, 24)
            }
        case .failed(let message): failure(message)
        default: LoadingDots().padding(.top, 48)
        }
    }

    /// Focused with nothing typed: the recent searches, and a way to clear them.
    @ViewBuilder private var recentList: some View {
        if recents.isEmpty {
            DSEmpty(symbol: "magnifyingglass", title: "Search your music", message: "Type a song, an album or an artist, or paste a link.")
                .padding(.top, 64)
        } else {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(recents, id: \.self) { r in
                    SearchWordRow(symbol: "clock", text: r, onRemove: { recents = RecentSearches.remove(r) }) { choose(r) }
                }
                Button { Haptic.selection(); recents = RecentSearches.clear() } label: {
                    Text("Clear recent searches").font(DS.link).foregroundStyle(DS.accent)
                        .padding(.horizontal, DS.inset).frame(minHeight: DS.minTap)
                }
                .buttonStyle(PressFade())
                .padding(.top, 8)
                .accessibilityIdentifier("search-clear-recents")
            }
            .padding(.top, 4)
        }
    }

    private func failure(_ message: String) -> some View {
        Failure(message: message) { Task { await load() } }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity)
            .padding(.top, 48)
    }

    /// Instant completions while typing: recent searches, then the titles and names the feed already holds.
    private var suggestions: [String] {
        let q = typed.lowercased()
        guard q.count >= 1 else { return [] }
        let pool = recents + (feed?.shelves.flatMap(\.items) ?? []).flatMap { [$0.title] + $0.artists }
        var seen = Set<String>()
        var out: [String] = []
        // Words that start with what was typed come first.
        for starts in [true, false] {
            for w in pool {
                let lw = w.lowercased()
                guard lw != q, starts ? lw.hasPrefix(q) : (lw.contains(q) && !lw.hasPrefix(q)), seen.insert(lw).inserted else { continue }
                out.append(w)
                if out.count == 5 { return out }
            }
        }
        return out
    }

    // MARK: acting

    /// Once, when the page first shows. The field is not focused: the landing is the page.
    private func start() {
        guard !started else { return }
        started = true
        #if DEBUG
        // Screenshots: `-TapedeckPush album|artist|playlist` opens that page at launch.
        if let page = BrowseDemo.push { actions.open(page) }
        #endif
    }

    private func cancel() {
        text = ""
        query = ""
        focused = false
    }

    private func submit() {
        query = typed
        recents = RecentSearches.add(typed)
        focused = false
    }

    /// A recent search, a completion or a mood tile: ask for it now.
    private func choose(_ words: String) {
        text = words
        query = words
        recents = RecentSearches.add(words)
        focused = false
    }

    private func go(_ target: BrowseTileSpec.Go) {
        switch target {
        case .search(let words): choose(words)
        case .page(let page): actions.open(page)
        case .section(let s): router.section = s; router.open(.library)
        case .account(let a): router.account = a
        case .shelf(let id): allShelf = id
        }
    }

    /// Typing: the words become the query once they have stayed the same for a moment. An emptied field clears at once.
    private func settle() async {
        let q = typed
        guard q != query else { return }
        if !q.isEmpty {
            try? await Task.sleep(for: .milliseconds(250))
            if Task.isCancelled { return }
        }
        query = q
    }

    /// Searches for a Spotify track by its title and artists.
    private func find(_ track: Track) {
        text = track.searchText
        query = text
        chip = .songs
        focused = false
    }

    // MARK: asking

    /// Asks for the query and chip on screen. A newer question cancels this one, and a cancelled answer is dropped.
    private func load() async {
        let ask = Ask(query: query, chip: chip, includeVideos: includeVideoSongs)
        guard !ask.query.isEmpty else {
            results = .idle
            spotify = .idle
            shown = nil
            viaSpotify = false
            return
        }
        let link = BrowseText.spotifyLink(ask.query)
        do {
            if let link {
                results = .idle
                shown = nil
                spotify = .loading
                let list = try await Browse(session: session).spotify(link)
                if !Task.isCancelled { spotify = .ready(list) }
            } else {
                spotify = .idle
                // The last results stay up while more words are typed or the chip changes; the dots show only when
                // there is nothing to show.
                if results.value == nil { results = .loading }
                let asked = session.hearts.sent(waiting: Outbox.app.pending)
                var found = try await fetch(ask, source: .youtube)
                var spotifyUsed = false
                if found.isEmpty, let alt = try? await fetch(ask, source: .spotify), !alt.isEmpty {
                    found = alt
                    spotifyUsed = true
                }
                if !Task.isCancelled {
                    session.hearts.hear(found.songs, asked: asked)
                    results = .ready(found)
                    viaSpotify = spotifyUsed
                    shown = ask
                }
            }
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            if Task.isCancelled { return }
            if link != nil { spotify = .failed(Browse.message(error)) } else { results = .failed(Browse.message(error)) }
        }
    }

    private func fetch(_ ask: Ask, source: SearchSource) async throws -> SearchAll {
        let browse = Browse(session: session)
        guard ask.chip == .playlists else {
            return try await browse.search(ask.query, filter: ask.chip.filter, source: source, includeVideos: ask.includeVideos)
        }
        if session.demoFeed != nil { return SearchAll(playlists: try await browse.search(ask.query, filter: .all, source: source).playlists) }
        guard let client = session.client else { throw ClientError.unauthorized }
        do {
            return SearchAll(playlists: try await client.search(ask.query, kind: "playlists", limit: 20, source: source))
        } catch ClientError.rejected {
            // All that is refused here is the kind, by a server as old as the one in 0.5.2.
            throw ClientError.rejected("Update the server to search for playlists.")
        }
    }
}
