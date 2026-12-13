import SwiftUI

/// Profile (`player/ui/src/view/profile.rs`). For now, the empty state of its top artists.
struct ProfilePage: View {
    var body: some View {
        PageFrame(title: "Profile") {
            EmptyState(icon: .musicNotes, title: "No plays this month yet", line: "Artists you play most show here.")
        }
    }
}
