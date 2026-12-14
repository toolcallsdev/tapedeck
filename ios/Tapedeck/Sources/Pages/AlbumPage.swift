import SwiftUI
import TapeDeckKit

/// An album (the Mac app's `album_view`): the hero (cover, "Album", title, artists · year · songs and time), Play and
/// Shuffle, then the numbered tracks. A track shows its artists only when they differ from the album's. The Mac
/// hero's "Go to artist" is in the top row's "more" menu.
struct AlbumPage: View {
    let id: String

    var body: some View {
        BrowseDetail(art: Th.coverHero, load: { try await $0.album(id) }, more: { album, actions in
            Button("Go to artist") { if let artist = album.artistId { actions.open(.artist(artist)) } }
                .disabled(album.artistId == nil)
        }) { AlbumBody(album: $0) }
    }
}

private struct AlbumBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let album: Album

    var body: some View {
        let first = album.tracks.firstIndex(where: ShelfQueue.playable)
        BrowseHero(cover: album.cover, label: "Album", title: album.title, meta: album.meta)
        PlayShufflePair(enabled: first != nil, play: { if let first { play(first) } }, shuffle: shuffle)
            .padding(.bottom, Th.s16)
        ForEach(Array(album.tracks.enumerated()), id: \.offset) { i, t in
            BrowseSongRow(track: t, number: i + 1, sub: album.showsArtists(of: t) ? t.artistLine : nil, showsTime: true,
                          here: .album(album.albumId)) { play(i) }
        }
    }

    private func play(_ i: Int) {
        actions.play(album.tracks, at: i, session: session, player: player)
    }

    private func shuffle() {
        actions.play(album.tracks.filter(ShelfQueue.playable).shuffled(), at: 0, session: session, player: player)
    }
}
