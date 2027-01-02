import SwiftUI
import TapeDeckKit

/// An artist as Spotify draws it: a full-bleed photo under the status bar with the name over its bottom edge, a stats
/// line, the action row (more, shuffle, a mint play circle), Popular, then albums, singles and related artists. On
/// scroll the name moves into the bar; pulled past the top, the photo stretches.
struct ArtistPage: View {
    let id: String

    var body: some View {
        BrowseDetail(look: .photo, fadeFrom: 190, cover: { $0.cover }, title: { $0.name }, load: { try await $0.artist(id) },
                     trailing: { _, _ in EmptyView() },
                     content: { artist, _ in ArtistBody(artist: artist) })
    }
}

/// The photo, stretching while the page is pulled down, with the name over its lower edge.
private struct ArtistHero: View {
    @Environment(ScrollProbe.self) private var probe
    let artist: Artist
    static let height: CGFloat = 317

    var body: some View {
        let pull = max(0, -probe.y)
        let scale = 1 + pull / Self.height
        GeometryReader { g in
            Cover(url: artist.cover, px: 1200, size: max(g.size.width, Self.height), radius: 0)
                .frame(width: g.size.width, height: Self.height, alignment: .top)
                .clipped()
                .overlay {
                    ZStack {
                        LinearGradient(colors: [.black.opacity(0.4), .clear], startPoint: .top, endPoint: .init(x: 0.5, y: 0.3))
                        LinearGradient(stops: [.init(color: .clear, location: 0.4), .init(color: DS.bg.opacity(0.95), location: 1)],
                                       startPoint: .top, endPoint: .bottom)
                    }
                }
                .scaleEffect(scale, anchor: .bottom)
                .offset(y: -pull / 2)
        }
        .frame(height: Self.height)
        .allowsHitTesting(false)
        .overlay(alignment: .bottomLeading) {
            Text(artist.name).font(DS.heroTitle).tracking(-1).foregroundStyle(DS.text)
                .lineLimit(2).minimumScaleFactor(0.6)
                .padding(.horizontal, DS.inset).padding(.bottom, 6)
                .accessibilityAddTraits(.isHeader)
        }
    }
}

private struct ArtistBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let artist: Artist
    @State private var all = false

    /// How many Popular rows show before "Show all".
    private static let popular = 5

    var body: some View {
        let first = artist.songs.firstIndex(where: ShelfQueue.playable)
        let here = artist.songs.contains { player.isCurrent($0) } && player.isPlaying
        ArtistHero(artist: artist)
        if let stats = stats {
            Text(stats).font(DS.rowSubtitle).foregroundStyle(DS.text2).padding(.horizontal, DS.inset).padding(.top, 10)
        }
        HStack(spacing: 4) {
            Menu {
                if let seed = artist.radioSeed {
                    Button("Start radio") { actions.radio(from: seed, session: session, player: player) }
                }
                Button("Play next") { actions.enqueue(artist.songs, next: true, session: session, player: player, context: artist.name) }
                Button("Add to queue") { actions.enqueue(artist.songs, next: false, session: session, player: player, context: artist.name) }
            } label: {
                Image(systemName: "ellipsis").font(.system(size: 22, weight: .bold)).foregroundStyle(DS.text2)
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .accessibilityLabel("More")
            .accessibilityIdentifier("detail-more")
            Spacer(minLength: 0)
            Button { Haptic.light(); shuffle() } label: {
                Image(systemName: "shuffle").font(.system(size: 22, weight: .semibold)).foregroundStyle(DS.text2)
                    .frame(width: 44, height: 44).contentShape(Rectangle())
            }
            .buttonStyle(PressScale())
            .disabled(first == nil)
            .accessibilityLabel("Shuffle")
            .accessibilityIdentifier("playlist-shuffle")
            PlayCircleButton(playing: here) {
                if here { player.toggle() } else if let first { play(first) }
            }
            .disabled(first == nil)
        }
        .padding(.leading, 6).padding(.trailing, DS.inset)
        .padding(.top, 4)
        if !artist.songs.isEmpty {
            DetailSectionHead(title: "Popular").padding(.top, 20).padding(.bottom, 8)
            let shown = all ? artist.songs.count : min(Self.popular, artist.songs.count)
            ForEach(0..<shown, id: \.self) { i in
                let t = artist.songs[i]
                DetailTrackRow(track: t, lead: .rank(i + 1), sub: t.album ?? t.duration.map(BrowseText.time) ?? "Song",
                               here: .artist(artist.artistId)) { play(i) }
            }
            if artist.songs.count > Self.popular {
                Button { withAnimation(.easeOut(duration: 0.2)) { all.toggle() } } label: {
                    Text(all ? "Show less" : "Show all").font(DS.link).foregroundStyle(DS.text2)
                        .padding(.horizontal, DS.inset).frame(minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("artist-show-all")
            }
            Color.clear.frame(height: DS.sectionGap - 12)
        }
        if !artist.albums.isEmpty { BrowseShelf(title: "Albums", items: artist.albums, sub: "Album", size: DS.shelfArt) }
        if !artist.singles.isEmpty { BrowseShelf(title: "Singles", items: artist.singles, sub: "Single", size: DS.shelfArt) }
        if !artist.related.isEmpty { BrowseShelf(title: "Fans also like", items: artist.related, size: DS.shelfArt) }
    }

    /// Only what the server told us: how many releases and popular songs there are.
    private var stats: String? {
        var parts: [String] = []
        let releases = artist.albums.count + artist.singles.count
        if releases > 0 { parts.append("\(releases) release\(releases == 1 ? "" : "s")") }
        if !artist.songs.isEmpty { parts.append("\(artist.songs.count) popular song\(artist.songs.count == 1 ? "" : "s")") }
        return parts.isEmpty ? nil : parts.joined(separator: " \u{00B7} ")
    }

    private func play(_ i: Int) {
        actions.play(artist.songs, at: i, session: session, player: player, context: artist.name)
    }

    private func shuffle() {
        actions.play(artist.songs.filter(ShelfQueue.playable).shuffled(), at: 0, session: session, player: player, context: artist.name)
    }
}
