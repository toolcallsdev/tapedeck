import SwiftUI
import TapeDeckKit

// The pieces Search and the album, artist and playlist pages share: rows, cards, the hero, pill buttons and the
// loading and empty states. Each copies a part of the Mac app (`player/ui/src/view/parts.rs`, `detail.rs`,
// `narrow.rs`), sized for a phone.

// MARK: page plumbing

extension View {
    /// Gives a page's rows their `BrowseActions`, pushes the album, artist or playlist page a row opens, and shows
    /// a failed action's reason. The page must be inside a `NavigationStack`.
    func browseHost(_ actions: BrowseActions) -> some View { modifier(BrowseHost(actions: actions)) }
}

private struct BrowseHost: ViewModifier {
    @Bindable var actions: BrowseActions

    func body(content: Content) -> some View {
        content
            .environment(actions)
            .navigationDestination(item: $actions.page) { BrowsePage(page: $0) }
            .alert(actions.notice ?? "", isPresented: Binding(get: { actions.notice != nil }, set: { if !$0 { actions.notice = nil } })) {
                Button("OK", role: .cancel) {}
            }
    }
}

/// The page a `Track.Page` names.
struct BrowsePage: View {
    let page: Track.Page

    var body: some View {
        switch page {
        case .album(let id): AlbumPage(id: id)
        case .artist(let id): ArtistPage(id: id)
        case .playlist(let id): PlaylistDetailPage(id: id)
        }
    }
}

/// The window gradient behind a page inside a `NavigationStack`, drawn where the shell draws its own, so the page
/// and the header above it look like one surface.
struct BrowseBackground: View {
    var body: some View {
        GeometryReader { geo in
            let f = geo.frame(in: .global)
            Th.window()
                .frame(width: max(f.maxX, 1), height: max(f.maxY, 1))
                .offset(x: -f.minX, y: -f.minY)
        }
        .clipped()
        .ignoresSafeArea()
    }
}

/// A pushed page (`detail_page`): loads its data, and shows the skeleton, the failure with Retry, or the page.
/// Its top row is the playlist page's (`PlaylistNav`): the round back button, and a "more" button when the page has
/// a menu.
struct BrowseDetail<T, Content: View, More: View>: View {
    @Environment(Session.self) private var session
    @Environment(\.dismiss) private var dismiss
    @State private var actions = BrowseActions()
    @State private var state: BrowseLoad<T> = .loading
    /// The size of the hero art the skeleton stands in for, and whether it is round (an artist).
    let art: CGFloat
    let round: Bool
    let load: (Browse) async throws -> T
    /// The rows of the "more" menu, once the page has loaded.
    let more: (T, BrowseActions) -> More
    let content: (T) -> Content

    init(art: CGFloat, round: Bool = false, load: @escaping (Browse) async throws -> T,
         @ViewBuilder more: @escaping (T, BrowseActions) -> More, @ViewBuilder content: @escaping (T) -> Content) {
        self.art = art
        self.round = round
        self.load = load
        self.more = more
        self.content = content
    }

    var body: some View {
        VStack(spacing: 0) {
            PlaylistNav(back: { dismiss() }) {
                if More.self != EmptyView.self, let value = state.value {
                    Menu { more(value, actions) } label: { PlaylistRound(glyph: Icon.more.rawValue) }
                        .accessibilityLabel("More")
                        .accessibilityIdentifier("detail-more")
                }
            }
            GeometryReader { geo in
                ScrollView {
                    switch state {
                    case .ready(let value):
                        LazyVStack(alignment: .leading, spacing: 0) {
                            content(value)
                            Color.clear.frame(height: Th.s24)
                        }
                    case .failed(let message):
                        Failure(message: message) { Task { await run() } }
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, minHeight: geo.size.height)
                    default:
                        BrowseSkeleton(art: art, round: round)
                    }
                }
            }
        }
        .background(BrowseBackground())
        .toolbar(.hidden, for: .navigationBar)
        .browseHost(actions)
        .task { if state.value == nil { await run() } }
    }

    private func run() async {
        state = .loading
        do {
            state = .ready(try await load(Browse(session: session)))
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            state = .failed(Browse.message(error))
        }
    }
}

extension BrowseDetail where More == EmptyView {
    /// A page with no "more" menu.
    init(art: CGFloat, round: Bool = false, load: @escaping (Browse) async throws -> T,
         @ViewBuilder content: @escaping (T) -> Content) {
        self.init(art: art, round: round, load: load, more: { _, _ in EmptyView() }, content: content)
    }
}

// MARK: hero

/// The hero of a detail page (`hero`): art, label, title and meta line. The Mac sets the text beside the art; at
/// phone width the art sits on top and everything is centred, as on the web player's phone pages. Play and Shuffle
/// (`PlayShufflePair`) go under it.
struct BrowseHero: View {
    let cover: String?
    var round = false
    let label: String
    let title: String
    var meta: String? = nil

    var body: some View {
        let size = round ? Th.coverArtist : Th.coverHero
        VStack(spacing: 0) {
            Cover(url: cover, px: 832, size: size, radius: round ? size / 2 : Th.rHero)
                .shadow(color: .black.opacity(Th.shadowHeroAlpha), radius: Th.shadowHeroBlur / 2, y: Th.shadowHeroY)
            Text(label).style(Th.label, Th.text2).padding(.top, Th.s18)
            Text(title).style(Th.fullTitle).multilineTextAlignment(.center).lineLimit(3)
                .padding(.top, Th.heroTop)
                .accessibilityAddTraits(.isHeader)
            if let meta, !meta.isEmpty {
                Text(meta).style(Th.body, Th.text2).multilineTextAlignment(.center).padding(.top, Th.heroTitleGap)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, Th.s24)
        .padding(.top, Th.heroTop)
    }
}

// MARK: rows

/// A song row (`quick_row_390`, `track_row`): a cover or a number, the title with a line under it, the time, and
/// the "more" menu. A tap plays; the title is green while the song plays.
struct BrowseSongRow: View {
    @Environment(Player.self) private var player
    let track: Track
    /// Album rows: the track number in place of the cover.
    var number: Int? = nil
    /// The line under the title; nil leaves it out.
    var sub: String?
    var showsTime = false
    /// The page this row is on: the menu doesn't offer to go there again.
    var here: Track.Page? = nil
    let play: () -> Void

    var body: some View {
        let playing = track.videoId != nil && player.current?.videoId == track.videoId
        HStack(spacing: 0) {
            Button(action: play) {
                HStack(spacing: Th.s12) {
                    if let number {
                        Group {
                            if playing {
                                BrowseGlyph(icon: .speaker, size: Th.iconNow, color: Th.accent)
                            } else {
                                Text(String(number)).style(Th.num, Th.text3)
                            }
                        }
                        .frame(width: Th.numCol, alignment: .trailing)
                    } else {
                        Cover(url: track.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        Text(track.title).style(Th.title, playing ? Th.accent : Th.text).lineLimit(1)
                        if let sub, !sub.isEmpty { Text(sub).style(Th.secondary, Th.text2).lineLimit(1) }
                    }
                    Spacer(minLength: 0)
                    if showsTime, let d = track.duration { Text(BrowseText.time(d)).style(Th.num, Th.text3) }
                }
                .padding(.horizontal, Th.s8)
                .frame(minHeight: number == nil ? Th.quickRow390 : Th.rowAlbum)
                .contentShape(Rectangle())
            }
            .buttonStyle(BrowseRowStyle())
            BrowseMore(track: track, here: here)
        }
        // The row's pressed fill starts 8 pt inside the page inset, as the Mac's rows do; the "more" button's right
        // dot ends on the 16 pt page edge.
        .padding(.leading, Th.pageInset390 - Th.s8)
        .padding(.trailing, LibraryMore.edgePad)
    }
}

/// A list row that opens something (a Spotify track, an album or artist in a list): `fill-1` while pressed.
struct BrowseRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Th.fill1 : Color.clear, in: RoundedRectangle(cornerRadius: Th.rRow))
    }
}

/// The row's "more" menu (`row_menu`): what applies to this song and has a page or a player call on the iPhone.
struct BrowseMore: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track
    var here: Track.Page? = nil

    var body: some View {
        let radio = track.kind == .song ? track.videoId : nil
        let album = track.kind == .album ? nil : track.albumId.map(Track.Page.album).flatMap { $0 == here ? nil : $0 }
        let artist = track.artistId.map(Track.Page.artist).flatMap { $0 == here ? nil : $0 }
        let queueable = QueueController.playable(track)
        if radio == nil && album == nil && artist == nil && !queueable {
            Color.clear.frame(width: Th.minTap, height: Th.minTap)
        } else {
            Menu {
                if queueable { QueueMenuItems(track: track) }
                if let radio { Button("Start radio") { actions.radio(from: radio, session: session, player: player) } }
                if let album { Button("Go to album") { actions.open(album) } }
                if let artist { Button("Go to artist") { actions.open(artist) } }
            } label: {
                LibraryMore()
            }
            .accessibilityLabel("More for \(track.title)")
        }
    }
}

/// "Play next" and "Add to queue" (the Mac's `row_menu` queue items), for any song's menu.
struct QueueMenuItems: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track

    var body: some View {
        Button("Play next") { add(next: true) }
        Button("Add to queue") { add(next: false) }
    }

    private func add(next: Bool) {
        guard let client = session.client else { return }
        player.enqueue(track, next: next, client: client)
    }
}

// MARK: shelves and cards

/// A section title with an optional tool on its right (`section_head`).
struct BrowseSectionHead<Tool: View>: View {
    let title: String
    @ViewBuilder let tool: Tool

    var body: some View {
        HStack(alignment: .center, spacing: Th.s12) {
            Text(title).style(Th.section).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            tool
        }
        .padding(.horizontal, Th.pageInset390)
    }
}

extension BrowseSectionHead where Tool == EmptyView {
    init(title: String) { self.init(title: title) { EmptyView() } }
}

/// A titled shelf of cards that scrolls sideways (`strip`, `shelf_390`). `sub` replaces the line under each title
/// ("Album", "Single").
struct BrowseShelf: View {
    let title: String
    let items: [Track]
    var sub: String? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            BrowseSectionHead(title: title)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: Th.shelfGap390) {
                    ForEach(Array(items.enumerated()), id: \.offset) { _, t in
                        BrowseCard(track: t, size: Th.coverShelf390, sub: sub)
                    }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned)
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.shelfGapY390)
    }
}

/// Albums or artists only (`cover_grid`): cards two to a line.
struct BrowseGrid: View {
    let items: [Track]
    /// The width of the page.
    let width: CGFloat

    var body: some View {
        let size = max(1, ((width - 2 * Th.pageInset390 - Th.shelfGap390) / 2).rounded(.down))
        LazyVGrid(columns: [GridItem(.fixed(size), spacing: Th.shelfGap390, alignment: .top), GridItem(.fixed(size), alignment: .top)],
                  alignment: .leading, spacing: Th.shelfGapY390) {
            ForEach(Array(items.enumerated()), id: \.offset) { _, t in BrowseCard(track: t, size: size) }
        }
        .padding(.horizontal, Th.pageInset390)
    }
}

/// A card (`card_390`, `page_card`): a cover (round for an artist), the title, then the artists. A tap opens the
/// album, artist or playlist; a song plays.
struct BrowseCard: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track
    let size: CGFloat
    var sub: String? = nil

    var body: some View {
        let round = track.kind == .artist
        Button {
            if let page = track.page { actions.open(page) } else { actions.play([track], at: 0, session: session, player: player) }
        } label: {
            VStack(alignment: .leading, spacing: 0) {
                Cover(url: track.cover, px: 320, size: size, radius: round ? size / 2 : Th.rShelfCover)
                Text(track.title).style(Th.title).lineLimit(1).padding(.top, Th.captionGap)
                Text(sub ?? (round ? "Artist" : track.artistLine)).style(Th.secondary, Th.text2).lineLimit(1)
                    .padding(.top, Th.captionLineGap)
            }
            .frame(width: size, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: loading and empty

/// Loading (`detail_state`, `skeleton_rows`): a block where the hero art goes, then rows. They pulse 1 → 0.6 → 1.
struct BrowseSkeleton: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var low = false
    /// The hero art's size; nil for a list with no hero.
    var art: CGFloat? = nil
    var round = false

    var body: some View {
        VStack(spacing: 0) {
            if let art {
                Skel(w: art, h: art, r: round ? art / 2 : Th.rHero)
                    .padding(.top, Th.heroTop).padding(.bottom, Th.heroBottom)
            }
            VStack(alignment: .leading, spacing: 0) {
                ForEach(0..<Th.skelRows, id: \.self) { k in
                    HStack(spacing: Th.s12) {
                        Skel(w: Th.coverRow390, h: Th.coverRow390, r: Th.rCoverMd)
                        VStack(alignment: .leading, spacing: Th.s6) {
                            Skel(w: Th.skelLine1 - CGFloat(k % 3) * Th.skelLineStep, h: Th.skelLine1H)
                            Skel(w: Th.skelLine2, h: Th.skelLine2H)
                        }
                    }
                    .frame(height: Th.quickRow390)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, Th.pageInset390)
        }
        .opacity(low ? Th.skeletonLow : 1)
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: Th.motionSkeleton).repeatForever(autoreverses: true)) { low = true }
        }
        .accessibilityElement()
        .accessibilityLabel("Loading")
    }
}

/// An empty page (`empty`): a glyph, a title and one line, a little above the centre.
struct BrowseEmpty: View {
    let icon: Icon
    let title: String
    let line: String

    var body: some View {
        VStack(spacing: 0) {
            Glyph(icon: icon, size: Th.iconEmpty, color: Th.text3)
            Text(title).style(Th.emptyTitle).multilineTextAlignment(.center).padding(.top, Th.emptyIconGap)
            Text(line).style(Th.bodySm, Th.text2).multilineTextAlignment(.center)
                .frame(maxWidth: Th.emptyLineW).padding(.top, Th.emptyGap)
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.bottom, Th.emptyLift)
        .accessibilityElement(children: .combine)
    }
}
