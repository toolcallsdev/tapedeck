import SwiftUI
import TapeDeckKit

/// An artist (the Mac app's `artist_view`): the hero (round photo, "Artist", name, Play and Start radio), the top
/// songs, then shelves of albums, singles and related artists.
struct ArtistPage: View {
    let id: String

    var body: some View {
        BrowseDetail(art: Th.coverArtist, round: true, load: { try await $0.artist(id) }) { ArtistBody(artist: $0) }
    }
}

private struct ArtistBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let artist: Artist

    var body: some View {
        let first = artist.songs.firstIndex(where: ShelfQueue.playable)
        let seed = artist.radioSeed
        BrowseHero(cover: artist.cover, round: true, label: "Artist", title: artist.name) {
            BrowsePill(icon: .play, label: "Play", primary: true, enabled: first != nil) {
                if let first { play(first) }
            }
            BrowsePill(icon: .radio, label: "Start radio", enabled: seed != nil) {
                if let seed { actions.radio(from: seed, session: session, player: player) }
            }
        }
        if !artist.songs.isEmpty {
            BrowseSectionHead(title: "Top songs")
            VStack(spacing: 0) {
                ForEach(Array(artist.songs.enumerated()), id: \.offset) { i, t in
                    BrowseSongRow(track: t, sub: t.artistLine, here: .artist(artist.artistId)) { play(i) }
                }
            }
            .padding(.top, Th.s12)
            .padding(.bottom, Th.sectionGap)
        }
        if !artist.albums.isEmpty { BrowseShelf(title: "Albums", items: artist.albums, sub: "Album") }
        if !artist.singles.isEmpty { BrowseShelf(title: "Singles", items: artist.singles, sub: "Single") }
        if !artist.related.isEmpty { BrowseShelf(title: "Related artists", items: artist.related) }
    }

    private func play(_ i: Int) {
        actions.play(artist.songs, at: i, session: session, player: player)
    }
}
