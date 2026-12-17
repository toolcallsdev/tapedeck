import SwiftUI
import TapeDeckKit

/// Discover: the account's Genius shelves, as the Mac app's 390 px page (`discover_390`). A shelf of songs to play
/// now (`Shelf.drawsRows`) is rows with "Play all"; every other shelf is 148 pt covers that scroll sideways.
struct DiscoverView: View {
    @Environment(Session.self) private var session
    @State private var actions = BrowseActions()
    @State private var feed: Feed?
    @State private var error: String?
    /// What the title's line draws beyond the Mac's 31 pt, on each side; it grows with the text.
    @ScaledMetric(relativeTo: .body) private var titleTrim = Th.lineTrim(Th.pageTitle390)

    var body: some View {
        NavigationStack {
            GeometryReader { geo in
                ScrollView {
                    if let feed {
                        page(feed)
                    } else if let error {
                        Failure(message: error) {
                            self.error = nil
                            Task { await load(refresh: false) }
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: geo.size.height)
                    } else {
                        VStack(alignment: .leading, spacing: 0) {
                            TabHeader("Home")
                            LoadingDots()
                        }
                    }
                }
                .refreshable { await load(refresh: true) }
            }
            .background(BrowseBackground())
            .toolbar(.hidden, for: .navigationBar)
            .browseHost(actions)
        }
        .tint(Th.text)
        .task { await load(refresh: false) }
    }

    private func page(_ feed: Feed) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            TabHeader("Home")
            if let error {
                // The last feed stays on screen when a refresh fails; the reason sits above it.
                Banner(message: error).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s20)
            }
            ForEach(feed.shelves) { shelf in
                if shelf.drawsRows { QuickShelf(shelf: shelf) } else { CoverShelf(shelf: shelf) }
            }
            // The shell already keeps the page clear of the bar and the capsule; this is the Mac's 24 after the last shelf.
            Color.clear.frame(height: Th.s24)
        }
    }

    /// The page title (`PAGE_TITLE_390`, 18 above and 16 below its 31 pt line). Geist draws a 28 pt line 36.4 pt
    /// high, so the padding gives back the 2.7 pt it adds on each side and the first shelf starts where the Mac's does.
    private var title: some View {
        Text("Discover").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, Th.titleTop390 - titleTrim)
            .padding(.bottom, Th.titleGap390 - titleTrim)
            .padding(.horizontal, Th.pageInset390)
    }

    private func load(refresh: Bool) async {
        if let demo = session.demoFeed { feed = demo; return }
        guard let client = session.client else { return }
        do {
            let loaded = try await client.feed(refresh: refresh)
            feed = loaded
            error = nil
            let urls = loaded.shelves.prefix(4).flatMap(\.items).prefix(24)
                .compactMap { $0.cover.flatMap { client.coverURL($0, px: 300) } }
            CoverLoader.shared.prefetch(urls)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            self.error = (error as? ClientError)?.errorDescription ?? error.localizedDescription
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

/// A shelf's title (`section`) and, when the server sends one, its subtitle under it (`secondary` in `text-3`, 4 pt
/// below). Every kind of shelf draws it the same way; nothing is shown for a missing or empty subtitle.
struct ShelfTitle: View {
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: Th.s4) {
            Text(shelf.title).style(Th.section).lineLimit(1).accessibilityAddTraits(.isHeader)
            if let sub = shelf.subtitle, !sub.isEmpty { Text(sub).style(Th.secondary, Th.text3).lineLimit(1) }
        }
    }
}

/// A shelf of covers (`shelf_390`): the title with its subtitle under it, then cards that scroll sideways to the
/// screen edge.
struct CoverShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BrowseActions.self) private var actions
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ShelfTitle(shelf: shelf)
                .padding(.horizontal, Th.pageInset390)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: Th.shelfGap390) {
                    ForEach(Array(shelf.items.enumerated()), id: \.offset) { i, t in
                        tile(t, at: i).downloadMenu(t)
                    }
                }
            }
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.shelfGapY390)
    }

    @ViewBuilder private func tile(_ t: Track, at i: Int) -> some View {
        if ShelfQueue.playable(t) {
            Button { playShelf(shelf, from: i, session: session, player: player) } label: { CoverTile(track: t) }
                .buttonStyle(PressFade())
        } else if let page = t.page {
            Button { actions.open(page) } label: { CoverTile(track: t) }
                .buttonStyle(PressFade())
        } else {
            CoverTile(track: t)
        }
    }
}

/// A shelf of songs (`quick_390`): the title with "Play all" at its right, then the first four songs as 56 pt rows,
/// each with a "more" button.
struct QuickShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let shelf: Shelf
    @State private var more: Picked?

    /// The song whose "more" sheet is open.
    private struct Picked: Identifiable {
        let track: Track
        var id: String { track.videoId ?? track.title }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // `.p-sec`: with a subtitle the title block and the tool are bottom-aligned, so "Play all" sits beside
            // the subtitle; with the title alone the pill stays centred on it.
            HStack(alignment: (shelf.subtitle ?? "").isEmpty ? .center : .bottom, spacing: Th.s12) {
                ShelfTitle(shelf: shelf)
                Spacer(minLength: 0)
                PlayAllPill {
                    if let first = shelf.items.firstIndex(where: ShelfQueue.playable) { playShelf(shelf, from: first, session: session, player: player) }
                }
                // The pill is 32 pt in the row, as on Library and Likes; its 44 pt tap target reaches past the row.
                .padding(.vertical, -(Th.minTap - Th.buttonH) / 2)
                .accessibilityIdentifier("play-all")
            }
            .padding(.horizontal, Th.pageInset390)
            VStack(spacing: 0) {
                ForEach(Array(shelf.items.prefix(Th.quickRows390).enumerated()), id: \.offset) { i, t in
                    HStack(spacing: 0) {
                        SongRow(track: t).playsOnTap(ShelfQueue.playable(t)) { playShelf(shelf, from: i, session: session, player: player) }.downloadMenu(t)
                        if t.songLink != nil {
                            Button { more = Picked(track: t) } label: { LibraryMore() }
                            .buttonStyle(PressFade())
                            .accessibilityLabel("More for \(t.title)")
                            .accessibilityIdentifier("song-more")
                        }
                    }
                    .padding(.leading, Th.pageInset390)
                    // The "more" button's right dot ends on the 16 pt page edge, under "Play all".
                    .padding(.trailing, LibraryMore.edgePad)
                }
            }
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.quickGap390)
        .sheet(item: $more) { SongSheet(track: $0.track) }
    }
}
