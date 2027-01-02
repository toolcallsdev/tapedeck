import SwiftUI
import TapeDeckKit

/// A YouTube Music playlist in the album page's frame (Apple Music's playlist page): tinted from the art, a 2 x 2 of
/// covers when the songs have four, title, a grey facts line, Play and Shuffle, then 56 pt rows with art, and a footer.
struct PlaylistDetailPage: View {
    let id: String

    var body: some View {
        BrowseDetail(look: .tinted, fadeFrom: 288, cover: { $0.cover }, title: { $0.title }, load: { try await $0.playlist(id) },
                     trailing: { p, actions in PlaylistBarPill(playlist: p, actions: actions) },
                     content: { p, top in PlaylistBody(playlist: p, top: top) })
    }
}

private struct PlaylistBarPill: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let playlist: Playlist
    let actions: BrowseActions

    var body: some View {
        Menu {
            Button("Play next") { actions.enqueue(playlist.tracks, next: true, session: session, player: player, context: playlist.title) }
            Button("Add to queue") { actions.enqueue(playlist.tracks, next: false, session: session, player: player, context: playlist.title) }
        } label: { DetailPillIcon(symbol: "plus") }
            .accessibilityLabel("Add")
            .accessibilityIdentifier("detail-add")
        Menu {
            if let seed = playlist.tracks.lazy.compactMap(\.videoId).first {
                Button("Start radio") { actions.radio(from: seed, session: session, player: player) }
            }
        } label: { DetailPillIcon(symbol: "ellipsis") }
            .accessibilityLabel("More")
            .accessibilityIdentifier("detail-more")
    }
}

private struct PlaylistBody: View {
    @Environment(BrowseActions.self) private var actions
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let playlist: Playlist
    let top: CGFloat

    var body: some View {
        let first = playlist.tracks.firstIndex(where: ShelfQueue.playable)
        DetailHero(covers: playlist.tracks.compactMap(\.cover) + [playlist.cover].compactMap { $0 }, topInset: top,
                   meta: "Playlist \u{00B7} " + DetailText.short(playlist.tracks)) {
            DetailTitle(text: playlist.title)
        }
        DetailActions(enabled: first != nil, play: { if let first { play(first) } }, shuffle: shuffle)
        Divider().overlay(DS.divider).padding(.leading, 20)
        ForEach(Array(playlist.tracks.enumerated()), id: \.offset) { i, t in
            DetailTrackRow(track: t, lead: .art, sub: t.rowSubtitle) { play(i) }
        }
        Text(DetailText.count(playlist.tracks)).font(DS.font(15)).foregroundStyle(DS.text2)
            .padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 12)
    }

    private func play(_ i: Int) {
        actions.play(playlist.tracks, at: i, session: session, player: player, context: playlist.title)
    }

    private func shuffle() {
        actions.play(playlist.tracks.filter(ShelfQueue.playable).shuffled(), at: 0, session: session, player: player, context: playlist.title)
    }
}
