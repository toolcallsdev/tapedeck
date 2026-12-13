import SwiftUI

/// Tokens the Library, Likes and Activity pages need that `Theme.swift` lacks, copied from
/// `player/ui/src/theme.rs` with the same names.
extension Th {
    /// The filter field (the Mac's search pill): height, side padding, the gap after the glyph, the glyph.
    static let searchH: CGFloat = 34, searchPadL: CGFloat = 13, searchPadR: CGFloat = 7, searchGap: CGFloat = 9
    static let iconSearch: CGFloat = 15
    /// A row's state slot: the owned check, the liked heart, a job's status glyph.
    static let stateSlot: CGFloat = 20
    /// Activity: the height of a job row, the widest a progress bar gets and its thickness, the gap before "7 / 20".
    static let activityRow: CGFloat = 60, progressW: CGFloat = 180, seekH: CGFloat = 4, capsuleGap: CGFloat = 10
    /// How many skeleton rows a loading list shows.
    static let skelRows = 6
    /// Toast: height, side padding, and its shadow (`SHADOW_TOAST`: 18 down, 44 blur, 55% black).
    static let toastH: CGFloat = 48, toastPadL: CGFloat = 14
    static let shadowToastY: CGFloat = 18, shadowToastBlur: CGFloat = 44, shadowToastAlpha = 0.55
    /// `motion`: a toast comes in, stays and leaves; it rises 8 pt as it comes; an unliked row fades out.
    static let motionToastIn = 0.16, motionToastOut = 0.12, motionToastStay = 2.4, toastRise: CGFloat = 8
    static let motionRowOut = 0.12
}

/// Phosphor code points these pages need that `Icon` lacks, as in the Mac app's `theme::icon`.
enum LibraryIcon {
    static let checkCircle: Character = "\u{e184}", clockBack: Character = "\u{e1a0}", robot: Character = "\u{e762}"
    static let undo: Character = "\u{e038}", musicNotes: Character = "\u{e340}", eyeSlash: Character = "\u{e224}"
}
