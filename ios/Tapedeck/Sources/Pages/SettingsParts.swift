import SwiftUI

// The settings parts of the Mac app (`player/ui/src/view/settings.rs` and the controls in `widgets.rs`): sections,
// boxes of rows, the small pill button, the switch and the segmented control. The System page and the agent
// permissions use them; a Privacy page can too.

extension View {
    /// Makes the tap target larger than the drawn control by `x` and `y` on each side, without moving anything:
    /// the Mac draws these controls 22 to 32 pt high, and a finger needs 44.
    func tapReach(x: CGFloat = 0, y: CGFloat = 0) -> some View {
        padding(.horizontal, x).padding(.vertical, y)
            .contentShape(Rectangle())
            .padding(.horizontal, -x).padding(.vertical, -y)
    }
}

/// `.sect`: section title (17 / 600), an optional line under it, then the body 12 pt below.
struct SettingsSection<Content: View>: View {
    let title: String
    var line: String? = nil
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).style(Th.section).accessibilityAddTraits(.isHeader)
            if let line {
                Text(line).style(Th.secondary, Th.text3).padding(.top, Th.sectLineGap)
            }
            content().padding(.top, Th.s12)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, Th.sectionGap)
    }
}

/// `.box`: `fill-1` with a `line` border. Put a `SettingsRule` between its rows.
struct SettingsBox<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content() }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rBox))
            .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}

/// The 1 pt rule between the rows of a box.
struct SettingsRule: View {
    var body: some View {
        Th.line.frame(height: Th.lineW).frame(maxWidth: .infinity)
    }
}

/// `.set`: 56 pt minimum, the icon (18, in a 20 pt column), the title and an optional line, the control on the
/// right. On a phone the control goes under the words when the title and the control don't fit side by side.
struct SettingsRow<Control: View>: View {
    let glyph: Character
    let title: String
    var line: String? = nil
    @ViewBuilder let control: () -> Control

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: Th.s14) {
                icon
                words(beside: true)
                control().fixedSize()
            }
            VStack(alignment: .leading, spacing: Th.s6) {
                HStack(alignment: .center, spacing: Th.s14) {
                    icon
                    words(beside: false)
                }
                control().padding(.leading, Th.settingsIconW + Th.s14)
            }
        }
        .padding(.vertical, Th.settingsPadY)
        .padding(.horizontal, Th.settingsPadX)
        .frame(maxWidth: .infinity, minHeight: Th.settingsRow, alignment: .leading)
    }

    private var icon: some View {
        CodeGlyph(code: glyph, size: Th.icon, color: Th.text2).frame(width: Th.settingsIconW)
    }

    /// The title and its line. Beside a control the title stays on one line and decides whether the row fits; the
    /// line wraps in the room that is left (its own width doesn't count).
    @ViewBuilder private func words(beside: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if beside {
                Text(title).style(Th.title).lineLimit(1).fixedSize()
                if let line {
                    Text(line).style(Th.secondary, Th.text3).lineLimit(4)
                        .frame(idealWidth: 0, maxWidth: .infinity, alignment: .leading)
                }
            } else {
                Text(title).style(Th.title)
                if let line {
                    Text(line).style(Th.secondary, Th.text3).lineLimit(4)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension SettingsRow where Control == EmptyView {
    /// A row with nothing on the right.
    init(glyph: Character, title: String, line: String? = nil) {
        self.init(glyph: glyph, title: title, line: line) { EmptyView() }
    }
}

/// A value on the right of a settings row (13.5, `text-2`).
struct SettingsValue: View {
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text).style(Th.bodySm, Th.text2).lineLimit(1)
    }
}

/// The small pill button (`.btn.sm`): 28 pt high on `fill-2`, or no fill with a `line-2` border (ghost). `fill-3`
/// while pressed, 40% when it can't be pressed. The tap target is 44 pt high; the layout keeps the 28.
struct SmallPill: ButtonStyle {
    enum Kind { case secondary, ghost }
    var kind = Kind.secondary
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, Th.pillPadSm)
            .frame(minHeight: Th.buttonSmH)
            .background(fill(configuration.isPressed), in: Capsule())
            .overlay(Capsule().strokeBorder(kind == .ghost ? Th.line2 : Color.clear, lineWidth: Th.lineW))
            .opacity(enabled ? 1 : Th.disabled)
            .tapReach(y: (Th.minTap - Th.buttonSmH) / 2)
    }

    private func fill(_ pressed: Bool) -> Color {
        if pressed { return Th.fill3 }
        return kind == .secondary ? Th.fill2 : Color.clear
    }
}

/// Loading: rows of blocks that pulse 1 → 0.6 → 1 (the Mac's `skeleton_rows`).
struct SettingsSkeleton: View {
    let rows: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var low = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(0..<rows, id: \.self) { k in
                HStack(spacing: Th.s12) {
                    Skel(w: Th.coverRow390, h: Th.coverRow390, r: Th.rCoverSm)
                    VStack(alignment: .leading, spacing: Th.s6) {
                        Skel(w: Th.skelLine1 - CGFloat(k % 3) * Th.skelLineStep, h: Th.skelLine1H)
                        Skel(w: Th.skelLine2, h: Th.skelLine2H)
                    }
                }
                .frame(height: Th.quickRow390)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .opacity(low ? Th.skeletonLow : 1)
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: Th.motionSkeleton).repeatForever(autoreverses: true)) { low = true }
        }
        .accessibilityElement()
        .accessibilityLabel("Loading")
    }
}

/// A button that draws its label and nothing else.
struct BareButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label }
}

/// 36 × 22 switch (`.tog`): accent track and white knob when on, `fill-3` when off, 40% when it is read-only.
/// The tap target is 44 pt; the layout keeps the 36 × 22.
struct Tog: ToggleStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            Capsule().fill(configuration.isOn ? Th.accent : Th.fill3)
                .frame(width: Th.toggleW, height: Th.toggleH)
                .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                    Circle().fill(configuration.isOn ? Th.knobOn : Th.text)
                        .frame(width: Th.toggleKnob, height: Th.toggleKnob)
                        .padding((Th.toggleH - Th.toggleKnob) / 2)
                }
                .opacity(enabled ? 1 : Th.disabled)
                .tapReach(x: (Th.minTap - Th.toggleW) / 2, y: (Th.minTap - Th.toggleH) / 2)
        }
        .buttonStyle(BareButton())
        .animation(.easeOut(duration: Th.motionHover), value: configuration.isOn)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
        }
    }
}

/// Segmented control (`.seg`): a `fill-1` box with the chosen option on `fill-3`. Each option's tap target is 44 pt
/// high; the layout keeps the box's own height.
struct Seg: View {
    let labels: [String]
    let chosen: Int
    let pick: (Int) -> Void

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(labels.enumerated()), id: \.offset) { i, label in
                Button {
                    pick(i)
                } label: {
                    Text(label).style(Th.buttonSm, i == chosen ? Th.text : Th.text2).lineLimit(1)
                        .padding(.vertical, Th.segmentPadY)
                        .padding(.horizontal, Th.s12)
                        .background(i == chosen ? Th.fill3 : Color.clear, in: RoundedRectangle(cornerRadius: Th.rSegment))
                        .tapReach(y: (Th.minTap - Th.buttonSmH) / 2)
                }
                .buttonStyle(BareButton())
                .accessibilityAddTraits(i == chosen ? .isSelected : [])
            }
        }
        .padding(Th.s2)
        .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rIconButton))
        .overlay(RoundedRectangle(cornerRadius: Th.rIconButton).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}
