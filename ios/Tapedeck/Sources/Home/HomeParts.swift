import SwiftUI
import TapeDeckKit

// Spotify's Home pieces (`home-1`..`home-4` and the shortcut-grid variant), in our mint.

// MARK: chips

/// The Home filter chips. They match the kinds the feed's shelves hold.
enum HomeChip: String, CaseIterable {
    case all = "All", songs = "Songs", albums = "Albums", artists = "Artists"

    /// What a shelf keeps under this chip.
    func keeps(_ t: Track) -> Bool {
        switch self {
        case .all: true
        case .songs: t.kind == .song
        case .albums: t.kind == .album || t.kind == .playlist
        case .artists: t.kind == .artist
        }
    }
}

extension Feed {
    /// The shelves under a chip: each keeps only its items of that kind, and a shelf left empty goes.
    func shelves(for chip: HomeChip) -> [Shelf] {
        guard chip != .all else { return shelves }
        return shelves.compactMap { shelf in
            var s = shelf
            s.items = shelf.items.filter(chip.keeps)
            return s.items.isEmpty ? nil : s
        }
    }
}

/// The top row: the avatar, then the chips beside it (Spotify `home-1`: avatar 32, chips 32 tall, 8 apart).
struct HomeHeader: View {
    @Binding var chip: HomeChip

    var body: some View {
        HStack(spacing: 0) {
            // The avatar's 44 pt target leaves 12 pt after the circle; Spotify has 8.
            AccountAvatar().padding(.leading, DS.inset).padding(.trailing, -4)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(HomeChip.allCases, id: \.self) { c in
                        FilterChip(label: c.rawValue, selected: chip == c) {
                            // Tapping the chosen chip goes back to All.
                            withAnimation(.snappy(duration: 0.25)) { chip = chip == c ? .all : c }
                        }
                        .accessibilityIdentifier("home-chip-\(c.rawValue.lowercased())")
                    }
                }
                .padding(.trailing, DS.inset)
            }
        }
        .frame(height: 56)
    }
}

// MARK: shortcut grid

/// One tile of the grid: an item and where it sits in its shelf, so a tap can play from there.
struct ShortcutPick: Identifiable {
    let track: Track
    let shelf: Shelf
    let index: Int
    var id: String { "\(shelf.id)-\(index)" }

    /// The first `limit` items, one shelf after another in turn so the grid mixes songs and albums.
    @MainActor static func picks(_ shelves: [Shelf], limit: Int = 6) -> [ShortcutPick] {
        var out: [ShortcutPick] = []
        var seen = Set<String>()
        var depth = 0
        while out.count < limit, depth < 12 {
            var any = false
            for shelf in shelves where depth < shelf.items.count {
                any = true
                let t = shelf.items[depth]
                // Artists are circles on the shelves; the grid keeps to things that play or open a page.
                guard ShelfQueue.playable(t) || t.page != nil, t.kind != .artist, seen.insert("\(t.kind)-\(t.title)").inserted else { continue }
                out.append(ShortcutPick(track: t, shelf: shelf, index: depth))
                if out.count == limit { break }
            }
            if !any { break }
            depth += 1
        }
        return out
    }
}

/// The 2-column grid (176 x 56, `#2A2A2A`, radius 4): the cover flush left, a bold two-line title.
struct ShortcutGrid: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BrowseActions.self) private var actions
    let picks: [ShortcutPick]

    var body: some View {
        LazyVGrid(columns: [GridItem(.flexible(), spacing: 8), GridItem(.flexible())], spacing: 8) {
            ForEach(picks) { pick in tile(pick) }
        }
        .padding(.horizontal, DS.inset)
    }

    private func tile(_ pick: ShortcutPick) -> some View {
        let t = pick.track
        let current = player.isCurrent(t)
        return Button {
            Haptic.light()
            if ShelfQueue.playable(t) { playShelf(pick.shelf, from: pick.index, session: session, player: player) }
            else if let page = t.page { actions.open(page) }
        } label: {
            HStack(spacing: 0) {
                Cover(url: t.cover, px: 168, size: 56, radius: 0)
                Text(t.title).font(DS.font(14, .bold, relativeTo: .subheadline))
                    .foregroundStyle(current ? DS.accent : DS.text)
                    .lineLimit(2).multilineTextAlignment(.leading)
                    .padding(.horizontal, 8)
                Spacer(minLength: 0)
                if current { EqualizerGlyph(playing: player.isPlaying, size: 12).padding(.trailing, 10) }
            }
            .frame(maxWidth: .infinity, minHeight: 56, maxHeight: 56, alignment: .leading)
            .background(DS.card)
            .clipShape(RoundedRectangle(cornerRadius: DS.rArt))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressMedia))
        .accessibilityLabel(t.title)
        .keepsStart(of: t)
    }
}

// MARK: shelves

/// A shelf's title (24 bold, with an optional grey line above it) and "Show all" at the right.
struct HomeSectionHeader: View {
    let title: String
    var eyebrow: String? = nil
    var showAll: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            if let eyebrow, !eyebrow.isEmpty {
                Text(eyebrow).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
            }
            HStack(alignment: .firstTextBaseline) {
                Text(title).font(DS.pageTitle).tracking(-0.3).foregroundStyle(DS.text).lineLimit(2)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if let showAll {
                    Button { Haptic.selection(); showAll() } label: {
                        Text("Show all").font(DS.link).foregroundStyle(DS.text2)
                            .frame(minHeight: DS.minTap, alignment: .bottom)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(PressScale())
                    .padding(.vertical, -(DS.minTap - 24) / 2)
                    .accessibilityIdentifier("show-all")
                }
            }
        }
        .padding(.horizontal, DS.inset)
    }
}

/// A shelf card (145 pt cover, radius 4; a circle for an artist): the title, then a grey line.
struct ShelfCard: View {
    @Environment(Player.self) private var player
    let track: Track
    var size: CGFloat = DS.shelfArt
    let action: () -> Void

    var body: some View {
        let round = track.kind == .artist
        Button { Haptic.light(); action() } label: {
            VStack(alignment: round ? .center : .leading, spacing: 8) {
                Cover(url: track.cover, px: 320, size: size, radius: round ? size / 2 : DS.rArt)
                VStack(alignment: round ? .center : .leading, spacing: 2) {
                    Text(track.title).font(DS.font(14, .semibold, relativeTo: .subheadline))
                        .foregroundStyle(player.isCurrent(track) ? DS.accent : DS.text).lineLimit(1)
                    Text(track.cardLine).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                }
                .multilineTextAlignment(round ? .center : .leading)
                .frame(width: size, alignment: round ? .center : .leading)
            }
            .frame(width: size, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressMedia))
        .accessibilityElement(children: .combine)
        .keepsStart(of: track)
    }
}

extension Track {
    /// A card's grey line: "Album • Tame Impala", "Artist", "Playlist", or the song's artists.
    var cardLine: String {
        let by = artistLine
        switch kind {
        case .artist: return "Artist"
        case .album: return by.isEmpty ? "Album" : "Album • \(by)"
        case .playlist: return by.isEmpty ? "Playlist" : "Playlist • \(by)"
        case .song: return by.isEmpty ? "Song" : by
        }
    }
}

/// One shelf on Home: songs as 64 pt rows, anything else as a row of cards.
struct HomeShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BrowseActions.self) private var actions
    let shelf: Shelf
    let rows: Bool
    let showAll: () -> Void
    @Binding var more: MoreTarget?

    private static let rowLimit = 5, cardPeek = 3

    var body: some View {
        let limit = rows ? Self.rowLimit : Self.cardPeek
        VStack(alignment: .leading, spacing: 0) {
            HomeSectionHeader(title: shelf.title, eyebrow: shelf.subtitle, showAll: shelf.items.count > limit ? showAll : nil)
            if rows { rowList } else { cards }
        }
    }

    private var rowList: some View {
        VStack(spacing: 0) {
            ForEach(Array(shelf.items.prefix(Self.rowLimit).enumerated()), id: \.offset) { i, t in
                SongLine(track: t, onPlay: { activate(t, at: i) }, onMore: t.kind == .song ? { more = MoreTarget(track: t) } : nil)
                    .downloadMenu(t)
            }
        }
        .padding(.top, 8)
    }

    private var cards: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            LazyHStack(alignment: .top, spacing: 20) {
                ForEach(Array(shelf.items.prefix(20).enumerated()), id: \.offset) { i, t in
                    ShelfCard(track: t) { activate(t, at: i) }.downloadMenu(t)
                }
            }
        }
        .contentMargins(.horizontal, DS.inset, for: .scrollContent)
        .padding(.top, 12)
    }

    private func activate(_ t: Track, at i: Int) {
        if ShelfQueue.playable(t) { playShelf(shelf, from: i, session: session, player: player) }
        else if let page = t.page { actions.open(page) }
    }
}

// MARK: rows

/// The song whose "…" sheet is open.
struct MoreTarget: Identifiable {
    let track: Track
    var id: String { track.videoId ?? track.title }
}

/// A list row in Spotify's anatomy: 48 pt art (a circle for an artist), a 16 pt title, a 14 pt grey line, and a
/// "…" (songs) or a chevron (pages) at the right. 64 pt tall. The playing song's title is mint, with the equaliser.
struct SongLine: View {
    @Environment(Player.self) private var player
    let track: Track
    var subtitle: String? = nil
    var onPlay: () -> Void
    var onMore: (() -> Void)? = nil
    /// Shown at the right when there is no "…".
    var trailingSymbol = "chevron.right"

    var body: some View {
        let current = player.isCurrent(track)
        let round = track.kind == .artist
        HStack(spacing: 0) {
            Button { Haptic.light(); onPlay() } label: {
                HStack(spacing: 12) {
                    Cover(url: track.cover, px: 144, size: DS.rowArt, radius: round ? DS.rowArt / 2 : DS.rArt)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            if current { EqualizerGlyph(playing: player.isPlaying, size: 12) }
                            Text(track.title).font(DS.rowTitle).foregroundStyle(current ? DS.accent : DS.text).lineLimit(1)
                        }
                        Text(subtitle ?? track.rowSubtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.leading, DS.inset)
                .frame(minHeight: DS.rowPitch)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressFade())
            if let onMore {
                Button { Haptic.selection(); onMore() } label: { MoreDots() }
                    .buttonStyle(PressFade())
                    .accessibilityLabel("More for \(track.title)")
                    .accessibilityIdentifier("song-more")
            } else {
                Image(systemName: trailingSymbol).font(.system(size: 12, weight: .semibold)).foregroundStyle(DS.text3)
                    .frame(width: DS.minTap, height: DS.minTap)
                    .accessibilityHidden(true)
            }
        }
        .padding(.trailing, 2)
        .keepsStart(of: track)
    }
}
