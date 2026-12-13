import SwiftUI

/// Playlists (`playlist_cards` in `player/ui/src/view/profile.rs`). For now, its empty state. The Mac's line under
/// the title is about its keyboard and its welcome tour, so it is left out here.
struct PlaylistsPage: View {
    var body: some View {
        PageFrame(title: "Playlists", titled: false) {
            EmptyState(icon: .listChecks, title: "No playlists yet")
        }
    }
}
