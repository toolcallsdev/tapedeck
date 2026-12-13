import SwiftUI

/// Theme values the playlist and import screens add. Each is copied from the Mac app's `player/ui/src/theme.rs`
/// under the same name, or from the web player's phone layout (`src/tapedeck/web/style.css`) where the Mac app has
/// no phone-sized equal; those say which rule they come from.
extension Th {
    // MARK: type
    /// Album and playlist title on a phone (`FULL_TITLE`; the web's `.p-hero h1`).
    static let fullTitle = TypeStyle(size: 26, line: 31, cut: .semibold)

    // MARK: hero (`COVER_HERO`, `R_HERO`, `SHADOW_HERO`, `HERO_TOP`, `HERO_TITLE_GAP`)
    static let coverHero: CGFloat = 208, rHero: CGFloat = 14
    static let heroTop: CGFloat = 6, heroTitleGap: CGFloat = 8
    /// `shadow(20, 44, 0.45)`: 20 down, 44 of blur (a SwiftUI radius is half of it), black at 45%.
    static let shadowHeroY: CGFloat = 20, shadowHeroBlur: CGFloat = 44, shadowHeroAlpha = 0.45

    // MARK: notes under the hero (`NOTE_H`, `NOTE_LINE`, `ICON_PAGER`)
    static let noteH: CGFloat = 28, noteLine: CGFloat = 20, iconPager: CGFloat = 13

    // MARK: rows
    /// A row of the phone's lists (`.p-li`: 52 high, 14 between the icon and the label, the icon in a 24 column).
    static let listRow390: CGFloat = 52, listIconW390: CGFloat = 24
    /// The round button of a pushed page's top row (`.p-rb`: 36 across, the icon at 17; `.p-nav` is 44 high).
    static let roundButton390: CGFloat = 36, iconRound390: CGFloat = 17
    /// The gap between the two wide buttons under a hero (`.p-btns`: 10 apart, 16 above).
    static let heroButtonGap390: CGFloat = 10

    // MARK: boxes and the import page (`R_BOX`, `SETTINGS_PAD_X`, `SECT_LINE_GAP`, `ICON_EMPTY`)
    static let settingsPadX: CGFloat = 16, sectLineGap: CGFloat = 4
    /// The progress bar under "Matching 412 of 2,031 songs" (`bar` in `view/import.rs`: `S6` high).
    static let barH: CGFloat = 6

    // MARK: toast (`TOAST_H`, `TOAST_PAD_L`, `SHADOW_TOAST`, `motion::TOAST_IN`, `TOAST_STAY`)
    // The Library and System lanes add these under the same names with the same values: keep one copy at merge.
    static let toastH: CGFloat = 48, toastPadL: CGFloat = 14
    static let shadowToastY: CGFloat = 18, shadowToastBlur: CGFloat = 44, shadowToastAlpha = 0.55
    static let motionToastIn = 0.16, motionToastStay = 2.4, toastRise: CGFloat = 8

    // MARK: playlists
    /// Playlists the "Add to playlist" menu lists before "New playlist" (`ADD_MENU_ROWS`).
    static let addMenuRows = 8
    /// How often a playlist reloads while its import runs, and the longest wait after failed reloads
    /// (`PLAYLIST_POLL_MS`, `PLAYLIST_POLL_MAX_MS`). The import page reloads as often (`IMPORT_POLL_MS`).
    static let playlistPollMs = 1500, playlistPollMaxMs = 30_000
    /// iPhone only: how long one screen takes to slide over another.
    static let motionPush = 0.24
}

/// Phosphor code points the playlist screens add, as in the Mac app's `theme::icon`.
enum PlaylistIcon {
    static let playlist: Character = "\u{e6aa}", link: Character = "\u{e2e2}", shuffle: Character = "\u{e422}"
    static let checkCircle: Character = "\u{e184}", spotify: Character = "\u{e66e}", musicNotes: Character = "\u{e340}"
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

/// The pill buttons of the Mac app (`widgets::pill`), sized for a thumb: at least 44 pt high.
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
        case .primary: Th.text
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
            .opacity(enabled ? 1 : Th.disabled)
    }
}

/// The inside of a pill: an icon, then its label, in the pill's ink.
struct PlaylistPillLabel: View {
    var glyph: Character?
    let text: String
    var kind: PlaylistPill.Kind = .secondary

    var body: some View {
        HStack(spacing: Th.hintGap) {
            if let glyph { PhGlyph(glyph, size: Th.iconXs, color: PlaylistPill.ink(kind)) }
            Text(text).style(Th.button, PlaylistPill.ink(kind)).lineLimit(1)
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
