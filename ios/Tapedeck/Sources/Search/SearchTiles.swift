import SwiftUI
import TapeDeckKit

// Spotify's search landing (`searchlanding-1`..`3`): solid-colour tiles with a cover tilted 25 degrees and bleeding off
// the bottom-right corner. Ours are built from what the app has: the user's own pages, the feed's shelves and artists,
// and mood and genre words that run a search.

struct BrowseTileSpec: Identifiable {
    enum Go { case search(String), page(Track.Page), section(Router.Section), account(Router.Account), shelf(String) }
    let id: String
    let title: String
    let color: Color
    var cover: String? = nil
    var symbol: String? = nil
    let go: Go
}

enum BrowseTiles {
    /// Our own tile colours, handed out in turn: muted shades that sit with the mint accent (deep teal, indigo, plum,
    /// slate blue, amber, rose, forest), each dark enough for white text at 4.5:1 or better.
    private static let hexes: [UInt32] = [
        0x0F5C57, 0x3B3F8F, 0x6B3A6E, 0x3A5878, 0x9A5B12, 0x9B3A55, 0x2D6A3E, 0x2F6B73,
        0x5A4A8C, 0x7A4A2E, 0x4A5568, 0x8A3F3F, 0x1F5F7A, 0x7A3F63, 0x4D6B2F, 0x55508F,
    ]
    static let palette: [Color] = hexes.map { rgb(for: $0) }

    private static func rgb(for v: UInt32) -> Color {
        let r = Double((v >> 16) & 0xFF) / 255
        let g = Double((v >> 8) & 0xFF) / 255
        let b = Double(v & 0xFF) / 255
        return Color(.sRGB, red: r, green: g, blue: b)
    }

    /// The small 2x2 block: the user's own pages.
    static var yours: [BrowseTileSpec] {
        [
            BrowseTileSpec(id: "likes", title: "Liked songs", color: palette[1], symbol: "heart.fill", go: .section(.likes)),
            BrowseTileSpec(id: "playlists", title: "Playlists", color: palette[2], symbol: "music.note.list", go: .section(.playlists)),
            BrowseTileSpec(id: "history", title: "Recently played", color: palette[3], symbol: "clock.arrow.circlepath", go: .section(.history)),
            BrowseTileSpec(id: "downloads", title: "Downloads", color: palette[5], symbol: "arrow.down.circle.fill", go: .account(.downloads)),
        ]
    }

    private static let moods: [(String, String)] = [
        ("Chill", "chill music"), ("Focus", "focus music"), ("Workout", "workout music"), ("Party", "party hits"),
        ("Rock", "rock music"), ("Hip-Hop", "hip hop"), ("Electronic", "electronic music"), ("Indie", "indie music"),
        ("Jazz", "jazz music"), ("Pop", "pop hits"), ("Sleep", "sleep music"), ("Throwback", "2000s hits"),
    ]

    /// "Browse all": the feed's shelves, its artists, then the mood and genre words.
    static func all(feed: Feed?) -> [BrowseTileSpec] {
        var out: [BrowseTileSpec] = []
        var covers: [String] = []
        var color: Int { out.count % palette.count }
        for shelf in feed?.shelves ?? [] where !shelf.items.isEmpty {
            let cover = shelf.items.compactMap(\.cover).first
            out.append(BrowseTileSpec(id: "shelf-\(shelf.id)", title: shelf.title, color: palette[color], cover: cover, go: .shelf(shelf.id)))
        }
        var seen = Set<String>()
        for t in (feed?.shelves ?? []).flatMap(\.items) {
            if let c = t.cover { covers.append(c) }
            if t.kind == .artist, let id = t.artistId, seen.insert(id).inserted, seen.count <= 4 {
                out.append(BrowseTileSpec(id: "artist-\(id)", title: t.title, color: palette[color], cover: t.cover, go: .page(.artist(id))))
            }
        }
        for (i, mood) in moods.enumerated() {
            out.append(BrowseTileSpec(id: "mood-\(mood.0)", title: mood.0, color: palette[color],
                                      cover: covers.isEmpty ? nil : covers[i % covers.count],
                                      symbol: covers.isEmpty ? "music.note" : nil, go: .search(mood.1)))
        }
        return out
    }
}

/// A tile: radius 8, the title 16 bold at the top left, the art tilted at the bottom right. `compact` is the 176 x 64 kind.
struct BrowseTile: View {
    let spec: BrowseTileSpec
    var compact = false
    let action: () -> Void

    var body: some View {
        let art: CGFloat = compact ? 48 : 72
        Button { Haptic.light(); action() } label: {
            RoundedRectangle(cornerRadius: DS.rCard)
                .fill(spec.color)
                .aspectRatio(compact ? 2.75 : 1.69, contentMode: .fit)
                .overlay(alignment: .topLeading) {
                    Text(spec.title).font(DS.font(16, .bold, relativeTo: .headline)).foregroundStyle(.white)
                        .lineLimit(compact ? 2 : 3).multilineTextAlignment(.leading)
                        .padding(12)
                }
                .overlay(alignment: .bottomTrailing) {
                    Group {
                        if let cover = spec.cover {
                            Cover(url: cover, px: 200, size: art, radius: 4)
                        } else if let symbol = spec.symbol {
                            Image(systemName: symbol).font(.system(size: art * 0.6, weight: .semibold))
                                .foregroundStyle(.white.opacity(0.9)).frame(width: art, height: art)
                        }
                    }
                    .shadow(color: .black.opacity(0.28), radius: 4, y: 2)
                    .rotationEffect(.degrees(25))
                    .offset(x: compact ? 8 : 14, y: compact ? 4 : 10)
                }
                .clipShape(RoundedRectangle(cornerRadius: DS.rCard))
                .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressMedia))
        .accessibilityLabel(spec.title)
        .accessibilityIdentifier("tile-\(spec.id)")
    }
}

/// Recent searches, kept on this phone.
enum RecentSearches {
    private static let key = "tapedeck.recentSearches"
    static func load() -> [String] { UserDefaults.standard.stringArray(forKey: key) ?? [] }
    static func add(_ q: String) -> [String] {
        let q = q.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty, BrowseText.spotifyLink(q) == nil else { return load() }
        var list = load().filter { $0.caseInsensitiveCompare(q) != .orderedSame }
        list.insert(q, at: 0)
        list = Array(list.prefix(10))
        UserDefaults.standard.set(list, forKey: key)
        return list
    }
    static func remove(_ q: String) -> [String] {
        let list = load().filter { $0 != q }
        UserDefaults.standard.set(list, forKey: key)
        return list
    }
    static func clear() -> [String] {
        UserDefaults.standard.removeObject(forKey: key)
        return []
    }
}

/// A 48 pt row: a leading symbol, the words (the typed part grey, the rest white), and an optional "x".
struct SearchWordRow: View {
    let symbol: String
    let text: String
    var typed = ""
    var onRemove: (() -> Void)? = nil
    let action: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            Button { Haptic.selection(); action() } label: {
                HStack(spacing: 16) {
                    Image(systemName: symbol).font(.system(size: 17, weight: .regular)).foregroundStyle(DS.text2)
                        .frame(width: 24)
                    words.lineLimit(1)
                    Spacer(minLength: 0)
                }
                .padding(.leading, DS.inset)
                .frame(minHeight: 48)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressFade())
            if let onRemove {
                Button { Haptic.selection(); onRemove() } label: {
                    Image(systemName: "xmark").font(.system(size: 14, weight: .regular)).foregroundStyle(DS.text2)
                        .frame(width: DS.minTap, height: DS.minTap).contentShape(Rectangle())
                }
                .buttonStyle(PressFade())
                .accessibilityLabel("Remove \(text)")
            }
        }
        .padding(.trailing, 2)
    }

    private var words: Text {
        let n = typed.count
        if n > 0, text.count >= n, text.lowercased().hasPrefix(typed.lowercased()) {
            return Text(String(text.prefix(n))).font(DS.rowTitle).foregroundColor(DS.text2)
                + Text(String(text.dropFirst(n))).font(DS.rowTitle).foregroundColor(DS.text)
        }
        return Text(text).font(DS.rowTitle).foregroundColor(DS.text)
    }
}

/// The landing under the pinned field: recent searches, the user's pages, then "Browse all".
struct SearchLanding: View {
    let feed: Feed?
    let recents: [String]
    let pickRecent: (String) -> Void
    let removeRecent: (String) -> Void
    let go: (BrowseTileSpec.Go) -> Void

    private let columns = [GridItem(.flexible(), spacing: 8), GridItem(.flexible())]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Color.clear.frame(height: 12)
            if !recents.isEmpty {
                HomeSectionHeader(title: "Recent searches")
                VStack(spacing: 0) {
                    ForEach(recents.prefix(3), id: \.self) { r in
                        SearchWordRow(symbol: "clock", text: r, onRemove: { removeRecent(r) }) { pickRecent(r) }
                    }
                }
                .padding(.top, 4).padding(.bottom, DS.sectionGap - 8)
            }
            HomeSectionHeader(title: "Your music")
            LazyVGrid(columns: columns, spacing: 8) {
                ForEach(BrowseTiles.yours) { spec in BrowseTile(spec: spec, compact: true) { go(spec.go) } }
            }
            .padding(.horizontal, DS.inset).padding(.top, 12).padding(.bottom, DS.sectionGap)
            HomeSectionHeader(title: "Browse all")
            LazyVGrid(columns: columns, spacing: 8) {
                ForEach(BrowseTiles.all(feed: feed)) { spec in BrowseTile(spec: spec) { go(spec.go) } }
            }
            .padding(.horizontal, DS.inset).padding(.top, 12)
            Color.clear.frame(height: 24)
        }
    }
}
