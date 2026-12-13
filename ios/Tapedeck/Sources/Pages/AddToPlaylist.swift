import SwiftUI
import TapeDeckKit

/// "Add to playlist" in a song's "more" menu: the newest playlists, then "New playlist" (made with this song in
/// it), as `add_to_menu` in the Mac app's `player/ui/src/view/parts.rs`. Put it inside a `Menu`. It shows nothing
/// for an album or an artist, and nothing for a token that can't have playlists (an agent's).
///
/// A page that uses it outside the Playlists page adds `.playlistActions()` once, so the playlists are loaded and
/// a toast says where the song went.
struct AddToPlaylistMenu: View {
    let track: Track

    init(track: Track) { self.track = track }

    var body: some View {
        let model = PlaylistsModel.shared
        if ShelfQueue.playable(track) && !model.forbidden {
            Menu("Add to playlist") {
                ForEach(model.addTargets) { p in
                    Button(p.name) { Task { await model.add(track, to: p.id) } }
                }
                Button(PlaylistText.newPlaylist) { Task { await model.newPlaylist(with: track, opening: false) } }
            }
        }
    }
}

/// What a page outside the Playlists page needs for "Add to playlist": the playlists, and the toast.
private struct PlaylistActions: ViewModifier {
    @Environment(Session.self) private var session

    func body(content: Content) -> some View {
        content
            .playlistToast(PlaylistsModel.shared.toast)
            .task(id: session.client?.token) {
                let model = PlaylistsModel.shared
                model.attach(session.client, demo: session.demoFeed != nil) { session.signedOut() }
                if model.lists.ready == nil { await model.loadLists() }
            }
    }
}

extension View {
    /// Loads the person's playlists once and shows the "Added to …" toast over this page.
    func playlistActions() -> some View { modifier(PlaylistActions()) }
}
