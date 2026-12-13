import SwiftUI
import TapeDeckKit

/// An album (the Mac app's `album_view`): the hero (cover, "Album", title, artists · year · songs and time, Play and
/// Go to artist), then the numbered tracks. A track shows its artists only when they differ from the album's.
struct AlbumPage: View {
    let id: String

    var body: some View {
        BrowseDetail(art: Th.coverHero, load: { try await $0.album(id) }) { AlbumBody(album: $0) }
    }
}

private struct AlbumBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let album: Album

    var body: some View {
        let first = album.tracks.firstIndex(where: ShelfQueue.playable)
        let artist = album.artistId
        BrowseHero(cover: album.cover, label: "Album", title: album.title, meta: album.meta) {
            BrowsePill(icon: .play, label: "Play", primary: true, enabled: first != nil) {
                if let first { play(first) }
            }
            BrowsePill(icon: .user, label: "Go to artist", enabled: artist != nil) {
                if let artist { actions.open(.artist(artist)) }
            }
        }
        ForEach(Array(album.tracks.enumerated()), id: \.offset) { i, t in
            BrowseSongRow(track: t, number: i + 1, sub: album.showsArtists(of: t) ? t.artistLine : nil, showsTime: true,
                          here: .album(album.albumId)) { play(i) }
        }
    }

    private func play(_ i: Int) {
        actions.play(album.tracks, at: i, session: session, player: player)
    }
}
