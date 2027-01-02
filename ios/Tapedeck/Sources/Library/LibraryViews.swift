import SwiftUI
import TapeDeckKit

// The pieces of Your Library (Spotify `library-1`, `library-3`): art tiles, list rows, grid cells and the create card.

/// Liked Songs' tile: the mint gradient with a white heart (Spotify's purple one).
struct LikedTile: View {
    let size: CGFloat
    var radius: CGFloat = DS.rArt
    var body: some View {
        RoundedRectangle(cornerRadius: radius).fill(DS.likedGradient)
            .frame(width: size, height: size)
            .overlay(Image(systemName: "heart.fill").font(.system(size: size * 0.44)).foregroundStyle(.white))
            .accessibilityHidden(true)
    }
}

/// A dark square with one SF Symbol: "Recently played", empty playlists.
struct SymbolTile: View {
    let symbol: String
    let size: CGFloat
    var tint: Color = DS.accent
    var radius: CGFloat = DS.rArt
    var round = false
    var body: some View {
        Image(systemName: symbol).font(.system(size: size * 0.36, weight: .medium)).foregroundStyle(tint)
            .frame(width: size, height: size)
            .background(DS.card, in: RoundedRectangle(cornerRadius: round ? size / 2 : radius))
            .accessibilityHidden(true)
    }
}

/// The art of a playlist, album or artist: a 2 x 2 collage of four covers, one cover, or a placeholder.
struct LibraryArt: View {
    let covers: [String]
    let size: CGFloat
    var round = false
    var radius: CGFloat = DS.rArt

    var body: some View {
        if covers.count >= 4 {
            let h = size / 2, px = h > 48 ? 300 : 144
            VStack(spacing: 0) {
                HStack(spacing: 0) { Cover(url: covers[0], px: px, size: h, radius: 0); Cover(url: covers[1], px: px, size: h, radius: 0) }
                HStack(spacing: 0) { Cover(url: covers[2], px: px, size: h, radius: 0); Cover(url: covers[3], px: px, size: h, radius: 0) }
            }
            .clipShape(RoundedRectangle(cornerRadius: radius))
        } else if let first = covers.first {
            Cover(url: first, px: size > 140 ? 600 : size > 80 ? 400 : 192, size: size, radius: round ? size / 2 : radius)
        } else {
            SymbolTile(symbol: round ? "person.fill" : "music.note", size: size, tint: DS.text2, radius: radius, round: round)
        }
    }
}

/// A list row (`library-1`): 64 pt art, 16 pt title, a 14 pt grey line (with the mint pin for pinned items), 80 pt pitch.
struct LibraryListRow<Art: View>: View {
    @Environment(\.dynamicTypeSize) private var type
    let title: String
    let subtitle: String
    var pinned = false
    var busy = false
    var failed = false
    @ViewBuilder var art: () -> Art

    var body: some View {
        // At the largest text sizes one line cuts off what a row says, so it grows.
        let large = type.isAccessibilitySize
        HStack(spacing: 12) {
            art().frame(width: DS.libraryArt, height: DS.libraryArt)
                .overlay { if busy { busyOverlay } }
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(DS.rowTitle).foregroundStyle(DS.text).lineLimit(large ? nil : 1)
                HStack(spacing: 5) {
                    if pinned { Image(systemName: "pin.fill").font(.system(size: 11)).foregroundStyle(DS.accent).rotationEffect(.degrees(45)) }
                    if failed { Image(systemName: "exclamationmark.circle.fill").font(.system(size: 12)).foregroundStyle(DS.danger) }
                    Text(subtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(large ? nil : 1)
                }
            }
            .multilineTextAlignment(.leading)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, DS.inset)
        .padding(.vertical, large ? 8 : 0)
        .frame(minHeight: DS.libraryPitch, maxHeight: large ? nil : DS.libraryPitch)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }

    private var busyOverlay: some View {
        ZStack {
            RoundedRectangle(cornerRadius: DS.rArt).fill(.black.opacity(0.55))
            ProgressView().controlSize(.small).tint(DS.accent)
        }
    }
}

/// A grid cell (`library-3`): square or round art, a 14 pt bold title, a 13 pt grey line.
struct LibraryGridCell<Art: View>: View {
    let title: String
    let subtitle: String
    var pinned = false
    var busy = false
    let side: CGFloat
    @ViewBuilder var art: () -> Art

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            art().frame(width: side, height: side)
                .overlay { if busy { ZStack { RoundedRectangle(cornerRadius: DS.rArt).fill(.black.opacity(0.55)); ProgressView().tint(DS.accent) } } }
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(DS.cardTitle).foregroundStyle(DS.text).lineLimit(2, reservesSpace: true).multilineTextAlignment(.leading)
                HStack(spacing: 4) {
                    if pinned { Image(systemName: "pin.fill").font(.system(size: 10)).foregroundStyle(DS.accent).rotationEffect(.degrees(45)) }
                    Text(subtitle).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                }
            }
        }
        .frame(width: side, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// A tile of the cover wall: the art alone, square and edge to edge. Its name is for VoiceOver, and on the tile itself
/// when the art doesn't tell which one it is (`named`).
struct LibraryWallTile<Art: View>: View {
    let title: String
    let subtitle: String
    var named = false
    var busy = false
    let side: CGFloat
    @ViewBuilder var art: () -> Art

    var body: some View {
        art().frame(width: side, height: side)
            .overlay(alignment: .bottomLeading) {
                if named {
                    Text(title).font(DS.font(12, .semibold, relativeTo: .caption1)).foregroundStyle(DS.text).lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .padding(8)
                        .frame(width: side, alignment: .leading)
                        .background(LinearGradient(colors: [.clear, .black.opacity(0.55)], startPoint: .top, endPoint: .bottom))
                }
            }
            .overlay { if busy { ZStack { Color.black.opacity(0.55); ProgressView().tint(DS.accent) } } }
            .clipped()
            .contentShape(Rectangle())
            .accessibilityElement()
            .accessibilityLabel("\(title), \(subtitle)")
    }
}

/// The dark "+" tiles of an empty grid (Spotify "Add artists", "Import your music").
struct LibraryPlaceholderTile: View {
    let symbol: String
    let label: String
    let side: CGFloat
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Image(systemName: symbol).font(.system(size: 40, weight: .light)).foregroundStyle(DS.text2)
                .frame(width: side, height: side)
                .background(DS.card.opacity(0.6), in: RoundedRectangle(cornerRadius: DS.rArt))
            VStack(alignment: .leading, spacing: 2) {
                Text(label).font(DS.cardTitle).foregroundStyle(DS.text).lineLimit(2, reservesSpace: true).multilineTextAlignment(.leading)
                Text(" ").font(DS.caption)
            }
        }
        .frame(width: side, alignment: .leading)
        .contentShape(Rectangle())
    }
}

/// "+" in the header (Spotify's `createmenu-1`): a card of rows over a heavy scrim, hugging its rows and anchored just
/// above the tab bar. A tap on the scrim closes it.
struct LibraryCreateSheet: View {
    let close: () -> Void
    let newPlaylist: () -> Void
    let importLink: () -> Void
    let bring: () -> Void

    var body: some View {
        ZStack(alignment: .bottom) {
            Color(red: 3 / 255, green: 3 / 255, blue: 3 / 255).opacity(0.88)
                .ignoresSafeArea()
                .onTapGesture { close() }
                .accessibilityAddTraits(.isButton)
                .accessibilityLabel("Close")
                .accessibilityIdentifier("create-scrim")
            VStack(spacing: 0) {
                row("music.note.list", "New playlist", "Make a playlist and add songs", "create-playlist", newPlaylist)
                row("link", "Import from a link", "Bring in a playlist or album", "create-import-link", importLink)
                row("square.and.arrow.down", "Bring your library", "Import music from another service", "create-bring", bring)
            }
            .padding(.vertical, 8)
            .background(DS.elevated, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .padding(.horizontal, 8)
            .padding(.bottom, 8)
        }
        .preferredColorScheme(.dark)
    }

    private func row(_ symbol: String, _ title: String, _ sub: String, _ id: String, _ action: @escaping () -> Void) -> some View {
        Button { Haptic.light(); action() } label: {
            HStack(spacing: 16) {
                Image(systemName: symbol).font(.system(size: 22)).foregroundStyle(DS.text)
                    .frame(width: 52, height: 52).background(Color(white: 0.28), in: Circle())
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(DS.button).foregroundStyle(DS.text)
                    Text(sub).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 12)
            .frame(height: 72)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressMedia))
        .accessibilityIdentifier(id)
    }
}

/// The sort row (`library-1`): the sort glyph and the current sort (a menu), and the list or grid toggle at the right
/// (none for the songs, which are always a list: `grid` is nil).
struct LibrarySortRow: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Binding var sort: LibrarySort
    /// nil: the page has one layout (songs), and no button.
    let density: Binding<LibraryDensity>?

    var body: some View {
        HStack {
            Menu {
                Picker("Sort by", selection: $sort) {
                    ForEach(LibrarySort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "arrow.up.arrow.down").font(.system(size: 14, weight: .semibold))
                    Text(sort.rawValue).font(DS.font(14, .bold))
                }
                .foregroundStyle(DS.text)
                .frame(minHeight: DS.minTap).contentShape(Rectangle())
            }
            .accessibilityIdentifier("library-sort")
            Spacer()
            if let density {
                // The button shows the layout it goes to.
                let next = density.wrappedValue.next
                Button { Haptic.selection(); withAnimation(reduceMotion ? nil : .snappy(duration: 0.2)) { density.wrappedValue = next } } label: {
                    Image(systemName: next.symbol).font(.system(size: 18))
                        .contentTransition(.symbolEffect(.replace))
                        .foregroundStyle(DS.text)
                        .frame(width: DS.minTap, height: DS.minTap, alignment: .trailing).contentShape(Rectangle())
                }
                .buttonStyle(PressScale(scale: DS.pressChrome))
                .accessibilityLabel("Show as \(next.name)")
                .accessibilityValue("Now a \(density.wrappedValue.name)")
                .accessibilityIdentifier("library-grid-toggle")
            }
        }
        .padding(.horizontal, DS.inset)
    }
}

/// "Find in …": the 40 pt field of Spotify's playlist and add-to-playlist pages.
struct LibraryFindField: View {
    let prompt: String
    @Binding var text: String
    var id = "library-filter"
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").font(.system(size: 14, weight: .semibold)).foregroundStyle(DS.text2)
            TextField("", text: $text, prompt: Text(prompt).foregroundStyle(DS.text2))
                .font(DS.rowSubtitle).foregroundStyle(DS.text)
                .textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.done)
                .accessibilityIdentifier(id)
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(DS.text2) }
                    .accessibilityLabel("Clear")
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 40)
        .background(DS.card, in: RoundedRectangle(cornerRadius: 6))
    }
}
