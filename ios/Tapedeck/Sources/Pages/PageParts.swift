import SwiftUI

/// A page under the header: the title where Discover has its own (`PAGE_TITLE_390`, 18 above and 16 below), the Mac
/// page head's one line under it, then the body. Under the Library tab the current pill names the page, so `titled`
/// is false there: only the line shows, 8 below the pills, and VoiceOver reads the title with it.
struct PageFrame<Content: View>: View {
    let title: String
    var titled = true
    var line: String?
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if titled {
                VStack(alignment: .leading, spacing: Th.sectLineGap) {
                    Text(title).style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
                    if let line { Text(line).style(Th.bodySm, Th.text3) }
                }
                .padding(.top, Th.titleTop390)
                .padding(.bottom, Th.titleGap390)
                .padding(.horizontal, Th.pageInset390)
            } else if let line {
                Text(line).style(Th.bodySm, Th.text3)
                    .padding(.top, Th.s8)
                    .padding(.horizontal, Th.pageInset390)
                    .accessibilityLabel("\(title). \(line)")
                    .accessibilityAddTraits(.isHeader)
            }
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}

/// The Mac's `.empty`: a 34 pt icon, a title, one sentence and an optional button, centred and lifted 30 pt.
struct EmptyState: View {
    let icon: Icon
    let title: String
    var line: String?
    /// The button's label and what it does.
    var action: (label: String, run: () -> Void)?

    var body: some View {
        VStack(spacing: 0) {
            Glyph(icon: icon, size: Th.iconEmpty, color: Th.text3)
            Text(title).style(Th.emptyTitle).multilineTextAlignment(.center).padding(.top, Th.emptyIconGap)
            if let line {
                Text(line).style(Th.bodySm, Th.text3).multilineTextAlignment(.center)
                    .frame(maxWidth: Th.emptyLineW).padding(.top, Th.emptyGap)
            }
            if let action {
                Button(action: action.run) { Text(action.label).style(Th.button, Th.inverse) }
                    .buttonStyle(PrimaryPill())
                    .padding(.top, Th.emptyButtonGap - (Th.minTap - Th.buttonH) / 2)
            }
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.bottom, Th.emptyLift)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The white pill button (`Pill::Primary`): 32 pt high on `text`, moves toward `base` while pressed, in a 44 pt tap target.
struct PrimaryPill: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, Th.pillPad)
            .frame(minHeight: Th.buttonH)
            .background(Th.text, in: Capsule())
            .overlay(Th.base.opacity(configuration.isPressed ? Th.pressedMix : 0), in: Capsule())
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
    }
}
