import SwiftUI
import TapeDeckKit

/// An artist (the Mac app's `artist_view`): the hero (round photo, "Artist", name), Play and Shuffle, the top songs,
/// then shelves of albums, singles and related artists. The Mac hero's "Start radio" is in the top row's "more" menu.
struct ArtistPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let id: String

    var body: some View {
        BrowseDetail(art: Th.coverArtist, round: true, load: { try await $0.artist(id) }, more: { artist, actions in
            Button("Start radio") {
                if let seed = artist.radioSeed { actions.radio(from: seed, session: session, player: player) }
            }
            .disabled(artist.radioSeed == nil)
        }) { ArtistBody(artist: $0) }
    }
}

private struct ArtistBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let artist: Artist

    var body: some View {
        let first = artist.songs.firstIndex(where: ShelfQueue.playable)
        BrowseHero(cover: artist.cover, round: true, label: "Artist", title: artist.name)
        PlayShufflePair(enabled: first != nil, play: { if let first { play(first) } }, shuffle: shuffle)
            .padding(.bottom, Th.heroBottom)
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

    private func shuffle() {
        actions.play(artist.songs.filter(ShelfQueue.playable).shuffled(), at: 0, session: session, player: player)
    }
}
