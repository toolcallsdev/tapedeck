import SwiftUI
import TapeDeckKit

/// A YouTube Music playlist (the Mac app's `playlist_view`): the hero (cover, "Playlist", title, songs and time,
/// Play and Shuffle), then the songs with their covers, artists and times.
struct PlaylistDetailPage: View {
    let id: String

    var body: some View {
        BrowseDetail(art: Th.coverHero, load: { try await $0.playlist(id) }) { PlaylistBody(playlist: $0) }
    }
}

private struct PlaylistBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let playlist: Playlist

    var body: some View {
        let first = playlist.tracks.firstIndex(where: ShelfQueue.playable)
        BrowseHero(cover: playlist.cover, label: "Playlist", title: playlist.title, meta: BrowseText.songsAndTime(playlist.tracks))
        PlayShufflePair(enabled: first != nil, play: { if let first { play(first) } }, shuffle: shuffle)
            .padding(.bottom, Th.s16)
        ForEach(Array(playlist.tracks.enumerated()), id: \.offset) { i, t in
            BrowseSongRow(track: t, sub: t.artistLine, showsTime: true) { play(i) }
        }
    }

    private func play(_ i: Int) {
        actions.play(playlist.tracks, at: i, session: session, player: player)
    }

    private func shuffle() {
        actions.play(playlist.tracks.filter(ShelfQueue.playable).shuffled(), at: 0, session: session, player: player)
    }
}
