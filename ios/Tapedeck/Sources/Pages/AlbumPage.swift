import SwiftUI
import TapeDeckKit

/// An album as Apple Music draws it: the cover's colour washing the page, 256 pt art, the title, the artist in mint
/// (a link to the artist), a grey facts line, Play and Shuffle, numbered tracks, then a footer with the release
/// facts and more by the artist. The cover stays a centred card rather than a full-bleed hero: our covers arrive
/// at 832 px at most, which a full-width hero would stretch.
struct AlbumPage: View {
    let id: String

    var body: some View {
        BrowseDetail(look: .tinted, fadeFrom: 288, cover: { $0.cover }, title: { $0.title }, load: { try await $0.album(id) },
                     trailing: { album, actions in AlbumPill(album: album, actions: actions) },
                     content: { album, top in AlbumBody(album: album, top: top) })
    }
}

/// The bar's pill: "+" queues the whole album, "..." goes to the artist or starts a radio.
private struct AlbumPill: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let album: Album
    let actions: BrowseActions

    var body: some View {
        Menu {
            Button("Play next") { actions.enqueue(album.tracks, next: true, session: session, player: player, context: album.title) }
            Button("Add to queue") { actions.enqueue(album.tracks, next: false, session: session, player: player, context: album.title) }
        } label: { DetailPillIcon(symbol: "plus") }
            .accessibilityLabel("Add")
            .accessibilityIdentifier("detail-add")
        Menu {
            Button("Go to artist") { if let artist = album.artistId { actions.open(.artist(artist)) } }
                .disabled(album.artistId == nil)
            if let seed = album.tracks.lazy.compactMap(\.videoId).first {
                Button("Start radio") { actions.radio(from: seed, session: session, player: player) }
            }
        } label: { DetailPillIcon(symbol: "ellipsis") }
            .accessibilityLabel("More")
            .accessibilityIdentifier("detail-more")
    }
}

private struct AlbumBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let album: Album
    let top: CGFloat
    @State private var more: [Track] = []

    var body: some View {
        let first = album.tracks.firstIndex(where: ShelfQueue.playable)
        let artist = album.artists.joined(separator: ", ")
        let facts = ["Album", album.year, DetailText.short(album.tracks)].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " \u{00B7} ")
        DetailHero(covers: [album.cover].compactMap { $0 }, topInset: top, byline: artist,
                   onByline: album.artistId.map { id in { actions.open(.artist(id)) } }, meta: facts) {
            DetailTitle(text: album.title)
        }
        DetailActions(enabled: first != nil, play: { if let first { play(first) } }, shuffle: shuffle)
        Divider().overlay(DS.divider).padding(.leading, 20)
        ForEach(Array(album.tracks.enumerated()), id: \.offset) { i, t in
            DetailTrackRow(track: t, lead: .number(i + 1), sub: album.showsArtists(of: t) ? t.artistLine : nil,
                           here: .album(album.albumId)) { play(i) }
        }
        VStack(alignment: .leading, spacing: 0) {
            if let year = album.year, !year.isEmpty { Text(year) }
            Text(DetailText.count(album.tracks))
        }
        .font(DS.font(15)).foregroundStyle(DS.text2).lineSpacing(3)
        .padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 28)
        if !more.isEmpty {
            BrowseShelf(title: "More by \(artist.isEmpty ? "this artist" : artist)", items: more, sub: "Album", size: 156)
        }
        Color.clear.frame(height: 0).task(id: album.albumId) { await loadMore() }
    }

    /// The artist's other albums, for the shelf under the tracks.
    private func loadMore() async {
        guard let id = album.artistId, let found = try? await Browse(session: session).artist(id) else { return }
        more = (found.albums + found.singles).filter { $0.albumId != album.albumId }
    }

    private func play(_ i: Int) {
        actions.play(album.tracks, at: i, session: session, player: player, context: album.title)
    }

    private func shuffle() {
        actions.play(album.tracks.filter(ShelfQueue.playable).shuffled(), at: 0, session: session, player: player, context: album.title)
    }
}
