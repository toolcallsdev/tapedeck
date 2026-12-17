import SwiftUI
import TapeDeckKit

/// Search (the Mac app's `search_view`, at phone width): the field at the top, then the kind filter. "All" shows the
/// top result, the first four songs, then Albums and Artists shelves; a kind shows that kind only, songs as rows,
/// albums or artists as cards two to a line. A pasted Spotify link lists that link's songs. Albums, artists and
/// playlists open as pushed pages.
struct SearchPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var actions = BrowseActions()
    /// What the field holds, and what was last asked for (trimmed; typing settles into it after a pause).
    @State private var text: String
    @State private var query: String
    @State private var filter: SearchFilter
    @State private var source: SearchSource = .youtube
    @State private var results: BrowseLoad<SearchAll> = .idle
    /// The question `results` answers.
    @State private var shown: Ask?
    @State private var spotify: BrowseLoad<SpotifyImport> = .idle
    @State private var started = false
    @FocusState private var focused: Bool

    private struct Ask: Hashable {
        var query: String
        var filter: SearchFilter
        var source: SearchSource
    }

    /// Songs under the top result.
    private static let topSongs = 4

    init() {
        var q = ""
        var f = SearchFilter.all
        #if DEBUG
        // Screenshots: `-TapedeckQuery <word>` and `-TapedeckFilter Songs|Albums|Artists` start with results on screen.
        q = BrowseDemo.argument("-TapedeckQuery") ?? ""
        f = BrowseDemo.argument("-TapedeckFilter").flatMap { SearchFilter(rawValue: $0.lowercased()) } ?? .all
        #endif
        _text = State(initialValue: q)
        _query = State(initialValue: q)
        _filter = State(initialValue: f)
    }

    private var isLink: Bool { BrowseText.spotifyLink(query) != nil }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                TabHeader("Search")
                field
                if !isLink {
                    SearchSources(source: $source)
                        .padding(.horizontal, Th.pageInset390)
                        .padding(.top, Th.s8)
                }
                if !query.isEmpty && !isLink {
                    SearchKinds(filter: $filter)
                        .padding(.horizontal, Th.pageInset390)
                        // The pills are 36 pt in a 44 pt tap target: they sit under the source toggle.
                        .padding(.top, Th.s4)
                }
                GeometryReader { geo in
                    ScrollView {
                        page(width: geo.size.width, height: geo.size.height)
                    }
                    .scrollDismissesKeyboard(.immediately)
                }
            }
            .background(BrowseBackground())
            .toolbar(.hidden, for: .navigationBar)
            .browseHost(actions)
        }
        .tint(Th.text)
        .task(id: text) { await settle() }
        .task(id: Ask(query: query, filter: filter, source: source)) { await load() }
        .task { start() }
    }

    /// The field (`fill-1`, a `line-2` border that turns `text` with the keyboard in it, as on the sign-in screen):
    /// the search glyph, the words, and a clear button once there are words.
    private var field: some View {
        HStack(spacing: Th.searchGap) {
            Glyph(icon: .search, size: Th.iconPaneSearch, color: Th.text2)
            TextField("Search", text: $text, prompt: Text("Songs, albums, artists, or a link").foregroundStyle(Th.text3))
                .font(Th.font(Th.fullSub))
                .foregroundStyle(Th.text)
                .tint(Th.accent)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.search)
                .focused($focused)
                .onSubmit(submit)
                .frame(minHeight: Th.minTap)
                .accessibilityIdentifier("search-field")
            if !text.isEmpty {
                Button {
                    text = ""
                    focused = true
                } label: {
                    BrowseGlyph(icon: .xCircle, size: Th.iconPaneSearch, fill: true, color: Th.text2)
                        .frame(width: Th.minTap, height: Th.minTap)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
                .accessibilityIdentifier("search-clear")
            }
        }
        .padding(.leading, Th.searchPadL)
        .padding(.trailing, text.isEmpty ? Th.searchPadL : 0)
        .glass(RoundedRectangle(cornerRadius: Th.rField), interactive: true)
        .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(focused ? Th.text : .clear, lineWidth: Th.lineW))
        .contentShape(Rectangle())
        .onTapGesture { focused = true }
        .padding(.horizontal, Th.pageInset390)
        .padding(.top, Th.s8)
    }

    @ViewBuilder private func page(width: CGFloat, height: CGFloat) -> some View {
        if query.isEmpty {
            BrowseEmpty(
                icon: .search,
                title: "Search",
                line: source == .spotify ? "Results from Spotify (played via YouTube Music)" : "Results from YouTube Music"
            )
            .frame(maxWidth: .infinity, minHeight: height)
        } else if isLink {
            switch spotify {
            case .ready(let list): spotifyList(list)
            case .failed(let message): failure(message, height: height)
            default: BrowseSkeleton().padding(.top, Th.s12)
            }
        } else {
            switch results {
            case .ready(let found) where found.isEmpty:
                BrowseEmpty(icon: .search, title: "No results for \(shown?.query ?? query)", line: "Check the spelling, or paste a link")
                    .frame(maxWidth: .infinity, minHeight: height)
            case .ready(let found):
                LazyVStack(alignment: .leading, spacing: 0) {
                    switch filter {
                    case .all: everything(found)
                    case .songs: songs(found.songs, first: found.songs.count)
                    case .albums: BrowseGrid(items: found.albums, width: width)
                    case .artists: BrowseGrid(items: found.artists, width: width)
                    }
                    Color.clear.frame(height: Th.s24)
                }
                .padding(.top, Th.s12)
            case .failed(let message): failure(message, height: height)
            default: DiscoverSkeleton().padding(.top, Th.s18)
            }
        }
    }

    /// "All" (`search_all`): the top result, the first four songs with "Show all", then the Albums and Artists shelves.
    @ViewBuilder private func everything(_ found: SearchAll) -> some View {
        if let top = found.topResult {
            BrowseSectionHead(title: "Top result")
            SearchTopResult(track: top)
                .padding(.horizontal, Th.pageInset390)
                .padding(.top, Th.s12)
                .padding(.bottom, Th.searchBlockGap)
        }
        if !found.songs.isEmpty {
            BrowseSectionHead(title: "Songs") {
                Button { filter = .songs } label: {
                    Text("Show all").style(Th.label, Th.text2)
                        .frame(minHeight: Th.minTap)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("search-show-all")
            }
            // The 44 pt tap target of "Show all" must not push the rows away from the 24 pt title line.
            .padding(.vertical, -(Th.minTap - Th.section.line) / 2)
            songs(found.songs, first: Self.topSongs)
                .padding(.top, Th.s12)
                .padding(.bottom, Th.searchBlockGap)
        }
        if !found.albums.isEmpty { BrowseShelf(title: "Albums", items: found.albums) }
        if !found.artists.isEmpty { BrowseShelf(title: "Artists", items: found.artists) }
        if !found.playlists.isEmpty { BrowseShelf(title: "Playlists", items: found.playlists) }
    }

    /// The first `first` songs as rows. A tap plays that song by itself: search results aren't a playlist, so the
    /// other results (often songs with the same name) don't follow it, and Autoplay adds songs like it instead, as
    /// the web player does (`trackTable` with `alone`).
    private func songs(_ list: [Track], first: Int) -> some View {
        VStack(spacing: 0) {
            ForEach(Array(list.prefix(first).enumerated()), id: \.offset) { _, t in
                BrowseSongRow(track: t, sub: t.artistLine, showsTime: true) {
                    actions.play([t], at: 0, session: session, player: player)
                }
            }
        }
    }

    /// A pasted Spotify link: the list's name, how many tracks it has, and the tracks. Spotify's tracks carry no
    /// audio, so a tap searches for that song.
    private func spotifyList(_ list: SpotifyImport) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: Th.s4) {
                Text(list.name).style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
                Text("\(list.tracks.count) tracks from Spotify" + (list.truncated ? " · Spotify shows the first 100" : ""))
                    .style(Th.secondary, Th.text2)
            }
            .padding(.horizontal, Th.pageInset390)
            .padding(.top, Th.titleTop390)
            .padding(.bottom, Th.titleGap390)
            ForEach(Array(list.tracks.enumerated()), id: \.offset) { _, t in
                Button { find(t) } label: {
                    HStack(spacing: Th.s12) {
                        Cover(url: t.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
                        VStack(alignment: .leading, spacing: 0) {
                            Text(t.title).style(Th.title).lineLimit(1)
                            if !t.artists.isEmpty { Text(t.artistLine).style(Th.secondary, Th.text2).lineLimit(1) }
                        }
                        Spacer(minLength: 0)
                        if let d = t.duration { Text(BrowseText.time(d)).style(Th.num, Th.text3) }
                        Glyph(icon: .search, size: Th.iconSm, color: Th.text2).frame(width: Th.touch)
                    }
                    .padding(.leading, Th.s8)
                    .frame(minHeight: Th.quickRow390)
                    .contentShape(Rectangle())
                }
                .buttonStyle(BrowseRowStyle())
                .padding(.horizontal, Th.pageInset390 - Th.s8)
                .accessibilityHint("Searches for this song")
            }
            Color.clear.frame(height: Th.s24)
        }
    }

    private func failure(_ message: String, height: CGFloat) -> some View {
        Failure(message: message) { Task { await load() } }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, minHeight: height)
    }

    // MARK: asking

    /// Once, when the page first shows: the keyboard goes into the empty field.
    private func start() {
        guard !started else { return }
        started = true
        #if DEBUG
        // Screenshots: `-TapedeckPush album|artist|playlist` opens that page at launch.
        if let page = BrowseDemo.push {
            actions.open(page)
            return
        }
        #endif
        if query.isEmpty { focused = true }
    }

    private func submit() {
        query = text.trimmingCharacters(in: .whitespacesAndNewlines)
        focused = false
    }

    /// Typing: the words become the query once they have stayed the same for a moment. An emptied field clears at once.
    private func settle() async {
        let q = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard q != query else { return }
        if !q.isEmpty {
            try? await Task.sleep(for: .milliseconds(400))
            if Task.isCancelled { return }
        }
        query = q
    }

    /// Searches for a Spotify track by its title and artists.
    private func find(_ track: Track) {
        text = track.searchText
        query = text
        filter = .songs
        focused = false
    }

    /// Asks for the query, filter and source on screen. A newer question cancels this one, and a cancelled answer is dropped.
    private func load() async {
        let ask = Ask(query: query, filter: filter, source: source)
        guard !ask.query.isEmpty else {
            results = .idle
            spotify = .idle
            shown = nil
            return
        }
        let link = BrowseText.spotifyLink(ask.query)
        let browse = Browse(session: session)
        do {
            if let link {
                results = .idle
                shown = nil
                spotify = .loading
                let list = try await browse.spotify(link)
                if !Task.isCancelled { spotify = .ready(list) }
            } else {
                spotify = .idle
                // The last results stay up while more words are typed, and "All" stands in for a kind until that
                // kind's own list arrives. Switching source always loads fresh results.
                let sameSource = shown?.source == ask.source
                let keep = sameSource && results.value != nil
                    && (shown?.filter == ask.filter || shown == Ask(query: ask.query, filter: .all, source: ask.source))
                if !keep { results = .loading }
                let found = try await browse.search(ask.query, filter: ask.filter, source: ask.source)
                if !Task.isCancelled {
                    results = .ready(found)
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
}

/// The catalog source filter: YouTube or Spotify (anonymous catalog search played via YouTube Music audio).
private struct SearchSources: View {
    @Binding var source: SearchSource

    var body: some View {
        HStack(spacing: Th.s4) {
            ForEach(SearchSource.allCases, id: \.self) { src in
                let on = src == source
                Button { source = src } label: { ChoicePill(label: src.label, on: on) }
                    .buttonStyle(PressFade())
                    .accessibilityAddTraits(on ? .isSelected : [])
                    .accessibilityIdentifier("search-source-\(src.rawValue)")
            }
            Spacer(minLength: 0)
        }
    }
}

/// The kind filter: All, Songs, Albums, Artists as the Library tab's pills (`ChoicePill`), the chosen one white.
private struct SearchKinds: View {
    @Binding var filter: SearchFilter

    var body: some View {
        HStack(spacing: Th.s4) {
            ForEach(SearchFilter.allCases, id: \.self) { kind in
                let on = kind == filter
                Button { filter = kind } label: { ChoicePill(label: kind.label, on: on) }
                    .buttonStyle(PressFade())
                    .accessibilityAddTraits(on ? .isSelected : [])
                    .accessibilityIdentifier("search-kind-\(kind.rawValue)")
            }
            Spacer(minLength: 0)
        }
    }
}

/// The top result (`top_result`): the first artist, or the first album, in a box: an 84 pt photo (round for an
/// artist), the name, and its kind. A tap opens it.
private struct SearchTopResult: View {
    @Environment(BrowseActions.self) private var actions
    let track: Track

    var body: some View {
        let round = track.kind == .artist
        Button {
            if let page = track.page { actions.open(page) }
        } label: {
            VStack(alignment: .leading, spacing: 0) {
                Cover(url: track.cover, px: 320, size: Th.topResultPhoto, radius: round ? Th.topResultPhoto / 2 : Th.rShelfCover)
                Text(track.title).style(Th.topResult).lineLimit(1).padding(.top, Th.s12)
                Text(round ? "Artist" : "Album").style(Th.secondary, Th.text2)
            }
            .padding(Th.s20)
            .frame(maxWidth: .infinity, minHeight: Th.topResultH, alignment: .topLeading)
            .contentShape(Rectangle())
        }
        .buttonStyle(SearchTopResultStyle())
        .accessibilityIdentifier("search-top-result")
    }
}

private struct SearchTopResultStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Th.fill2 : Th.fill1, in: RoundedRectangle(cornerRadius: Th.rBox))
            .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}
