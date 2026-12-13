import SwiftUI

/// Theme values the playlist and import screens add. Each is copied from the Mac app's `player/ui/src/theme.rs`
/// under the same name, or from the web player's phone layout (`src/tapedeck/web/style.css`) where the Mac app has
/// no phone-sized equal; those say which rule they come from.
extension Th {
    // The hero (`FULL_TITLE`, `COVER_HERO`, `R_HERO`, `SHADOW_HERO`, `HERO_TOP`, `HERO_TITLE_GAP`) is in
    // `Theme+Search.swift`, the toast (`TOAST_H`, `SHADOW_TOAST`, `motion::TOAST_IN`) in `Theme+Library.swift`, and
    // the round back button (`.p-rb`), `SETTINGS_PAD_X` and `SECT_LINE_GAP` in `Theme.swift`.

    // MARK: notes under the hero (`NOTE_H`, `NOTE_LINE`; `ICON_PAGER` is in `Theme+System.swift`)
    static let noteH: CGFloat = 28, noteLine: CGFloat = 20

    // MARK: rows
    /// A row of the phone's lists (`.p-li`: 14 between the icon and the label, the icon in a 24 column). Its height
    /// is the Library rows' (`quickRow390`).
    static let listIconW390: CGFloat = 24
    /// The gap between the two wide buttons under a hero (`.p-btns`: 10 apart, 16 above).
    static let heroButtonGap390: CGFloat = 10

    // MARK: the import page
    /// The progress bar under "Matching 412 of 2,031 songs" (`bar` in `view/import.rs`: `S6` high).
    static let barH: CGFloat = 6

    // MARK: playlists
    /// Playlists the "Add to playlist" menu lists before "New playlist" (`ADD_MENU_ROWS`).
    static let addMenuRows = 8
    /// How often a playlist reloads while its import runs, and the longest wait after failed reloads
    /// (`PLAYLIST_POLL_MS`, `PLAYLIST_POLL_MAX_MS`). The import page reloads as often (`IMPORT_POLL_MS`).
    static let playlistPollMs = 1500, playlistPollMaxMs = 30_000
    /// iPhone only: how long one screen takes to slide over another.
    static let motionPush = 0.24
}

/// Phosphor code points the playlist screens add, as in the Mac app's `theme::icon`. The others they use are in
/// `Icon` and `LibraryIcon`.
enum PlaylistIcon {
    static let playlist: Character = "\u{e6aa}", shuffle: Character = "\u{e422}", spotify: Character = "\u{e66e}"
}

/// A Phosphor icon by its code point, for the icons `Icon` doesn't list yet.
struct PhGlyph: View {
    let code: Character
    var size: CGFloat = 18
    var fill = false
    var color: Color = Th.text

    init(_ code: Character, size: CGFloat = 18, fill: Bool = false, color: Color = Th.text) {
        self.code = code; self.size = size; self.fill = fill; self.color = color
    }

    var body: some View {
        Text(String(code)).font(.custom(fill ? "Phosphor-Fill" : "Phosphor", fixedSize: size)).foregroundStyle(color)
            .accessibilityHidden(true)
    }
}

/// The pill buttons of the Mac app (`widgets::pill`), sized for a thumb: at least 44 pt high. One that can't be
/// pressed sits on `fill-2` (a ghost keeps its outline) with its label in `text-3`, so the label stays readable.
struct PlaylistPill: ButtonStyle {
    enum Kind { case primary, secondary, ghost }
    var kind: Kind = .secondary
    /// Fills the width it is given (the web phone layout's `.p-btn`).
    var wide = false
    @Environment(\.isEnabled) private var enabled

    /// The colour of the label and icon of a pill of this kind.
    static func ink(_ kind: Kind) -> Color {
        switch kind {
        case .primary: Th.inverse
        case .secondary, .ghost: Th.text
        }
    }

    func makeBody(configuration: Configuration) -> some View {
        let fill: Color = switch kind {
        case .primary: enabled ? Th.text : Th.fill2
        case .secondary: configuration.isPressed ? Th.fill3 : Th.fill2
        case .ghost: configuration.isPressed ? Th.fill3 : .clear
        }
        return configuration.label
            .padding(.horizontal, Th.pillPad)
            .frame(maxWidth: wide ? .infinity : nil, minHeight: wide ? Th.minTap : Th.buttonH)
            .background(fill, in: Capsule())
            .overlay(Capsule().strokeBorder(kind == .ghost ? Th.line2 : .clear, lineWidth: Th.lineW))
            .overlay(Th.base.opacity(kind == .primary && configuration.isPressed ? Th.pressedMix : 0), in: Capsule())
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// The inside of a pill: an icon, then its label, in the pill's ink, or in `text-3` while the pill can't be pressed.
struct PlaylistPillLabel: View {
    var glyph: Character?
    let text: String
    var kind: PlaylistPill.Kind = .secondary
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let ink = enabled ? PlaylistPill.ink(kind) : Th.text3
        HStack(spacing: Th.hintGap) {
            if let glyph { PhGlyph(glyph, size: Th.iconXs, color: ink) }
            Text(text).style(Th.button, ink).lineLimit(1)
        }
    }
}

/// A row that darkens while a finger is on it (`row_style`).
struct PlaylistRowPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background(configuration.isPressed ? Th.fill1 : .clear)
    }
}

extension View {
    /// `.box`: `fill-1` with a `line` border, radius 14.
    func playlistBox() -> some View {
        background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rBox))
            .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}
