import SwiftUI

/// The mint pill of the sign-in and onboarding screens (Spotify's green "Log in" / "Done" pill, in our mint): black
/// bold label on mint, full width and 52 pt high by default, dimmed when it can't be pressed.
struct MintPill: ButtonStyle {
    var fullWidth = true
    var height: CGFloat = 52
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(DS.font(16, .bold, relativeTo: .headline))
            .foregroundStyle(DS.onAccent)
            .padding(.horizontal, fullWidth ? 0 : 20)
            .frame(maxWidth: fullWidth ? .infinity : nil, minHeight: height)
            .background(DS.accent, in: Capsule())
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .opacity(!enabled ? 0.4 : configuration.isPressed ? 0.85 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
            .contentShape(Capsule())
    }
}

/// Our app icon as a mark: the mint disc with its two grooves.
struct AccountMark: View {
    var size: CGFloat = 64

    var body: some View {
        Circle().fill(DS.accent)
            .frame(width: size, height: size)
            .overlay { Glyph(icon: .vinyl, size: size * 0.62, color: DS.bg) }
            .accessibilityHidden(true)
    }
}
