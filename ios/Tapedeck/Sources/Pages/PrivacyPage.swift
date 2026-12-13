import SwiftUI

/// Privacy (`privacy_view` in `player/ui/src/view/settings.rs`). For now, the state of its hidden list with nothing in it.
struct PrivacyPage: View {
    var body: some View {
        PageFrame(title: "Privacy", line: "What AI agents can see and do. Only the owner can change this.") {
            EmptyState(icon: .shieldCheck, title: "Nothing hidden", line: "Agents see your whole library.")
        }
    }
}
