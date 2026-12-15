import SwiftUI

/// Tokens Profile, History and Privacy need, copied from `player/ui/src/theme.rs` with the same names.
extension Th {
    // Profile.
    static let avatarLg: CGFloat = 96
    static let avatarLgT = TypeStyle(size: 40, line: 40, cut: .semibold)
    static let statT = TypeStyle(size: 26, line: 31, cut: .monoMedium)
    /// The recap card's minutes (the Mac's `WRAP_NUM`, sized for a phone).
    static let recapNum = TypeStyle(size: 56, line: 60, cut: .monoMedium)
    static let statPadX: CGFloat = 20
    static let profileArtist: CGFloat = 88
    static let profilePlaylist: CGFloat = 117
    static let profileHeadGap: CGFloat = 22
    static let profilePlaysW: CGFloat = 60
    static let pairCodeW: CGFloat = 148
    static let fieldPadY: CGFloat = 10

    // History.
    static let dayLabel: CGFloat = 36
    static let historyLimit = 200

    // The settings rows' tokens are in Theme.swift; shelfTitleGap is in Theme+System.swift.
}

/// Phosphor icons these pages use, as in the Mac app's `theme::icon`.
enum ProfileIcon: Character {
    case pencil = "\u{e3b4}", trash = "\u{e4a6}", clockBack = "\u{e1a0}"
    case musicNotes = "\u{e340}", listChecks = "\u{eadc}", shieldCheck = "\u{e40c}"
    case eyeSlash = "\u{e224}", user = "\u{e4c2}"
    case disc = "\u{e564}", note = "\u{e33c}", close = "\u{e4f6}", warning = "\u{e4e0}"
}
