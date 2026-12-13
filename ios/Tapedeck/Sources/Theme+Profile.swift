import SwiftUI

/// Tokens Profile, History and Privacy need, copied from `player/ui/src/theme.rs` with the same names.
extension Th {
    // Profile.
    static let avatarLg: CGFloat = 96
    static let avatarLgT = TypeStyle(size: 40, line: 40, cut: .semibold)
    static let statT = TypeStyle(size: 26, line: 31, cut: .monoMedium)
    static let statPadX: CGFloat = 20
    static let profileArtist: CGFloat = 88
    static let profilePlaylist: CGFloat = 117
    static let profileHeadGap: CGFloat = 22
    static let profilePlaysW: CGFloat = 60
    static let pairCodeW: CGFloat = 148
    static let shelfTitleGap: CGFloat = 10
    static let fieldPadY: CGFloat = 10

    // History.
    static let dayLabel: CGFloat = 36
    static let historyLimit = 200
    static let skelRows = 6

    // Privacy: `.sect`, `.box`, `.set`, `.tog`, `.seg`.
    static let settingsRow: CGFloat = 56
    static let settingsPadY: CGFloat = 9
    static let settingsPadX: CGFloat = 16
    static let settingsIconW: CGFloat = 20
    static let sectLineGap: CGFloat = 4
    static let toggleW: CGFloat = 36
    static let toggleH: CGFloat = 22
    static let toggleKnob: CGFloat = 18
    static let knobOn = Color(.sRGB, white: 1, opacity: 1)
    static let rSegment: CGFloat = 7
    static let segmentPadY: CGFloat = 5

    // The toast (`toast_view`).
    static let toastH: CGFloat = 48
    static let toastPadL: CGFloat = 14
    static let toastRise: CGFloat = 8
    static let toastShadow = Color(.sRGB, white: 0, opacity: 0.55)
    static let toastShadowY: CGFloat = 18
    static let toastShadowBlur: CGFloat = 44
    static let motionToastIn = 0.16
    /// Seconds a toast stays.
    static let toastStay = 2.4
}

/// Phosphor icons these pages use, as in the Mac app's `theme::icon`.
enum ProfileIcon: Character {
    case undo = "\u{e038}", pencil = "\u{e3b4}", trash = "\u{e4a6}", clockBack = "\u{e1a0}"
    case musicNotes = "\u{e340}", listChecks = "\u{eadc}", sparkle = "\u{e6a2}", shieldCheck = "\u{e40c}"
    case eyeSlash = "\u{e224}", heart = "\u{e2a8}", download = "\u{e20c}", user = "\u{e4c2}"
    case disc = "\u{e564}", note = "\u{e33c}", close = "\u{e4f6}", warning = "\u{e4e0}"
}
