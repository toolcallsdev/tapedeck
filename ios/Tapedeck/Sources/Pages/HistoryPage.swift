import SwiftUI

/// History (`player/ui/src/view/history.rs`). For now, its empty state.
struct HistoryPage: View {
    var body: some View {
        PageFrame(title: "History", titled: false, line: "What you played. Genius learns from it.") {
            EmptyState(icon: .clockBack, title: "Nothing played yet", line: "Songs you play show up here, by day.")
        }
    }
}
