import SwiftUI

/// Tokens the System page, the agent permissions and the onboarding need, copied from `player/ui/src/theme.rs`
/// with the same values. Names match the Rust constants; the `motion` module's durations are `motion…` in seconds.
/// Tokens another page needed first are in its file: the segmented control and `skelRows` in `Theme+Search.swift`,
/// the toast and `iconSearch` in `Theme+Library.swift`.
extension Th {
    // Settings: sections (`.sect`), boxes of rows (`.set`), the switch (`.tog`) and the segmented control (`.seg`).
    static let settingsRow: CGFloat = 56, settingsPadY: CGFloat = 9, settingsPadX: CGFloat = 16, settingsIconW: CGFloat = 20
    static let sectLineGap: CGFloat = 4
    static let toggleW: CGFloat = 36, toggleH: CGFloat = 22, toggleKnob: CGFloat = 18
    static let knobOn = Color(.sRGB, white: 1, opacity: 1)
    static let monoBody = TypeStyle(size: 13, line: 18, cut: .mono)

    // Onboarding (`mockups-2026-12-07`).
    static let hero = TypeStyle(size: 44, line: 46, cut: .semibold)
    static let buttonLgH: CGFloat = 40, pillPadLg: CGFloat = 18
    static let dot: CGFloat = 10, dotCurrentW: CGFloat = 28, dotGap: CGFloat = 8, dotsPadY: CGFloat = 20
    static let navPill: CGFloat = 32, navPillPad: CGFloat = 13
    /// Opacity of Autoplay rows on the Queue page; the Mac's onboarding uses it for the close glyph of a pick's chip.
    static let autoplayRow = 0.6
    /// A control changing state (the switch), and the onboarding or its grid changing.
    static let motionHover = 0.1, motionPaneOpen = 0.14
    static let iconPager: CGFloat = 13
    /// The artist grid: a 104 pt tile with an 84 pt photo; a picked photo has a 2 pt accent ring inside a 5 pt halo
    /// and a 22 pt check. Photos that aren't picked dim once something is.
    static let pickTileW: CGFloat = 104, pickPhoto: CGFloat = 84, pickRing: CGFloat = 2, pickHalo: CGFloat = 5
    static let pickCheck: CGFloat = 22, pickColGap: CGFloat = 8, pickRowGap: CGFloat = 22
    static let pickDim = 0.78
    static let accentHalo = Color(.sRGB, red: 0x5F / 255, green: 0xD4 / 255, blue: 0xA8 / 255, opacity: 0.18)
    static let checkRing = Color(.sRGB, red: 0x12 / 255, green: 0x17 / 255, blue: 0x18 / 255, opacity: 1)
    /// "You're all set": the space above the title, covers of the first shelf, and the gap between a shelf's title
    /// and the line beside it.
    static let doneTop: CGFloat = 84, shelfTitleGap: CGFloat = 10
    static let doneCovers = 5
    static let rCoverXs: CGFloat = 5

    /// iPhone only: the artist grid has three columns of four rows (the Mac has four of three), the same twelve cards.
    static let pickCols390 = 3
}

/// Phosphor code points the settings rows use, as in the Mac app's `theme::icon`. `Icon` in `Theme.swift` and
/// `LibraryIcon` have the rest.
enum SettingsIcon {
    static let link: Character = "\u{e2e2}", userCircle: Character = "\u{e4c4}", shieldCheck: Character = "\u{e40c}"
    static let listChecks: Character = "\u{eadc}", sparkle: Character = "\u{e6a2}"
}
