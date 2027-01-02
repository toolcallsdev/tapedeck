import SwiftUI

// Settings parts in Apple's inset-grouped style (the Settings app, Apple Music's settings): a small grey header, a
// rounded group of rows, a grey footer that explains the setting in one plain sentence. Rows are 17 pt SF Pro with an
// SF Symbol in a tinted rounded square; switches are the system's, tinted mint; destructive actions are red text rows
// that ask first. Used by Privacy, Sound, System and the agent permissions.

extension View {
    /// Makes the tap target larger than the drawn control by `x` and `y` on each side, without moving anything.
    func tapReach(x: CGFloat = 0, y: CGFloat = 0) -> some View {
        padding(.horizontal, x).padding(.vertical, y)
            .contentShape(Rectangle())
            .padding(.horizontal, -x).padding(.vertical, -y)
    }
}

/// A group: a grey header (optional), the box of rows, and a grey footer under it.
struct SettingsSection<Content: View>: View {
    let title: String
    var line: String? = nil
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if !title.isEmpty {
                Text(title).font(DS.font(13, .semibold, relativeTo: .footnote)).foregroundStyle(DS.text2)
                    .padding(.horizontal, DS.inset).padding(.bottom, 8)
                    .accessibilityAddTraits(.isHeader)
            }
            content()
            if let line {
                Text(line).font(DS.caption).foregroundStyle(DS.text2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, DS.inset).padding(.top, 8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, 28)
    }
}

/// The rounded group of rows (`insetGrouped`). Put a `SettingsRule` between its rows.
struct SettingsBox<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content() }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(DS.elevated, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// The hairline between the rows of a group, starting under the row's words (after the symbol).
struct SettingsRule: View {
    var inset: CGFloat = DS.inset + SettingsMetrics.tile + 12

    var body: some View {
        DS.divider.frame(height: 0.5).padding(.leading, inset)
    }
}

enum SettingsMetrics {
    static let tile: CGFloat = 29
    static let row: CGFloat = 48
}

/// An SF Symbol in a rounded square, as Apple's Settings draws its rows. `tone` is mint, or red for a destructive row.
struct SettingsTile: View {
    let symbol: String
    var tint: Color = DS.accent

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 15, weight: .semibold))
            .foregroundStyle(tint)
            .frame(width: SettingsMetrics.tile, height: SettingsMetrics.tile)
            .background(tint.opacity(0.16), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .accessibilityHidden(true)
    }
}

/// One row: the symbol tile, a 17 pt title with an optional 13 pt grey line, the control on the right.
struct SettingsRow<Control: View>: View {
    let symbol: String
    let title: String
    var line: String? = nil
    @ViewBuilder let control: () -> Control

    var body: some View {
        HStack(spacing: 12) {
            SettingsTile(symbol: symbol)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text).lineLimit(2)
                if let line {
                    Text(line).font(DS.caption).foregroundStyle(DS.text2).lineLimit(4)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            control().layoutPriority(0)
        }
        .padding(.vertical, 9)
        .padding(.horizontal, DS.inset)
        .frame(maxWidth: .infinity, minHeight: SettingsMetrics.row, alignment: .leading)
    }
}

extension SettingsRow where Control == EmptyView {
    /// A row with nothing on the right.
    init(symbol: String, title: String, line: String? = nil) {
        self.init(symbol: symbol, title: title, line: line) { EmptyView() }
    }
}

/// A row with a switch. VoiceOver reads the row and its switch as one control.
struct SettingsSwitch: View {
    let symbol: String
    let title: String
    var line: String? = nil
    @Binding var isOn: Bool
    let id: String

    var body: some View {
        SettingsRow(symbol: symbol, title: title, line: line) {
            Toggle(title, isOn: $isOn).labelsHidden().tint(DS.accent)
                .accessibilityHint(line ?? "")
                .accessibilityIdentifier(id)
        }
        .onChange(of: isOn) { _, _ in Haptic.selection() }
    }
}

/// A row with its value on the right and a slider under it, in line with the title.
struct SettingsSlider: View {
    let symbol: String
    let title: String
    let value: String
    /// The value in words, for VoiceOver.
    let spoken: String
    @Binding var amount: Double
    let range: ClosedRange<Double>
    let step: Double
    let id: String

    var body: some View {
        VStack(spacing: 0) {
            SettingsRow(symbol: symbol, title: title) { SettingsValue(value).monospacedDigit() }
                .accessibilityHidden(true)   // the slider says both
            Slider(value: $amount, in: range, step: step) { Text(title) }
                .tint(DS.accent)
                .padding(.leading, DS.inset + SettingsMetrics.tile + 12)
                .padding(.trailing, DS.inset)
                .padding(.bottom, 10)
                .accessibilityValue(spoken)
                .accessibilityIdentifier(id)
        }
        .onChange(of: amount) { _, _ in Haptic.selection() }
    }
}

/// A row with a menu of choices: the chosen one and the up-down arrows on the right, as Apple's Settings draws it.
struct SettingsChoice: View {
    let symbol: String
    let title: String
    let options: [Int]
    let label: (Int) -> String
    let spoken: (Int) -> String
    @Binding var selection: Int
    let id: String

    var body: some View {
        SettingsRow(symbol: symbol, title: title) {
            Menu {
                Picker(title, selection: $selection) { ForEach(options, id: \.self) { Text(label($0)).tag($0) } }
            } label: {
                HStack(spacing: 6) {
                    SettingsValue(label(selection))
                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 12, weight: .semibold)).foregroundStyle(DS.text3)
                }
                .frame(minHeight: 30)
                .contentShape(Rectangle())
                .tapReach(x: 12, y: 8)
            }
            .accessibilityLabel(title)
            .accessibilityValue(spoken(selection))
            .accessibilityIdentifier(id)
        }
        .onChange(of: selection) { _, _ in Haptic.selection() }
    }
}

/// A value on the right of a row (17 pt grey), cut in the middle when it is long.
struct SettingsValue: View {
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text2)
            .lineLimit(1).truncationMode(.middle)
    }
}

/// A status on the right of a row: a mint check or a red mark and the word, in grey.
struct SettingsStatus: View {
    enum Tone { case good, bad, quiet }
    let text: String
    var tone = Tone.quiet

    var body: some View {
        HStack(spacing: 6) {
            switch tone {
            case .good: Image(systemName: "checkmark.circle.fill").foregroundStyle(DS.accent)
            case .bad: Image(systemName: "exclamationmark.circle.fill").foregroundStyle(DS.danger)
            case .quiet: EmptyView()
            }
            Text(text).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text2).lineLimit(1)
        }
        .font(.system(size: 15))
        .accessibilityElement(children: .combine)
    }
}

/// A row that is a button: mint text for an action, red for a destructive one (which the caller confirms first).
struct SettingsAction: View {
    enum Kind { case plain, accent, destructive }
    var symbol: String? = nil
    let title: String
    var kind = Kind.accent
    var busy = false
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let ink: Color = kind == .destructive ? DS.danger : kind == .accent ? DS.accent : DS.text
        Button {
            Haptic.light()
            action()
        } label: {
            HStack(spacing: 12) {
                if let symbol { SettingsTile(symbol: symbol, tint: kind == .destructive ? DS.danger : DS.accent) }
                Text(title).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(ink)
                Spacer(minLength: 0)
                if busy { ProgressView().controlSize(.small) }
            }
            .padding(.vertical, 9)
            .padding(.horizontal, DS.inset)
            .frame(maxWidth: .infinity, minHeight: SettingsMetrics.row, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(SettingsRowPress())
        .opacity(enabled ? 1 : 0.4)
    }
}

/// A row while pressed: a soft lighter fill, like a list row's highlight.
struct SettingsRowPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background(configuration.isPressed ? Color.white.opacity(0.08) : .clear)
    }
}

/// A button that draws its label and nothing else.
struct BareButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label }
}

extension View {
    /// Debug builds: `-TapedeckBottom` starts a settings page at its end, for CI's screenshots.
    @ViewBuilder func bottomForScreenshot() -> some View {
        #if DEBUG
        if DebugLaunch.has("-TapedeckBottom") { defaultScrollAnchor(.bottom) } else { self }
        #else
        self
        #endif
    }
}
