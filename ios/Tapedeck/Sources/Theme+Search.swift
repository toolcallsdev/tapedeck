import SwiftUI

/// Tokens the search and detail pages need that `Theme.swift` lacks, copied from `player/ui/src/theme.rs` with the
/// same names.
extension Th {
    // Type.
    /// Album, playlist and artist title on a phone-width hero (`FULL_TITLE`; the web player's `.p-hero h1` is 26 / 31 too).
    static let fullTitle = TypeStyle(size: 26, line: 31, cut: .semibold)
    /// Search page top result name.
    static let topResult = TypeStyle(size: 22, line: 27, cut: .semibold)
    /// The search field's text (`FULL_SUB`, 16 px: the size of the web player's phone search field).
    static let fullSub = TypeStyle(size: 16, line: 22, cut: .regular)

    // Search page: the top-result box, its photo, and the space under the block.
    static let topResultH: CGFloat = 192, topResultPhoto: CGFloat = 84, searchBlockGap: CGFloat = 26
    /// Search field: left and right padding, gap after the glyph, the glyph.
    static let searchPadL: CGFloat = 13, searchPadR: CGFloat = 7, searchGap: CGFloat = 9, iconPaneSearch: CGFloat = 19
    /// Segmented control (the kind filter): button padding and radius.
    static let segmentPadY: CGFloat = 5, rSegment: CGFloat = 7

    // Album / playlist hero: 6 above, the 208 cover, 22 below; the artist's 176 photo.
    static let coverHero: CGFloat = 208, coverArtist: CGFloat = 176, rHero: CGFloat = 14
    static let heroTop: CGFloat = 6, heroBottom: CGFloat = 22, heroTitleGap: CGFloat = 8
    /// `SHADOW_HERO`: 20 down, 44 blur, 45% black.
    static let shadowHeroY: CGFloat = 20, shadowHeroBlur: CGFloat = 44, shadowHeroAlpha = 0.45

    // Rows.
    static let rowAlbum: CGFloat = 44, numCol: CGFloat = 24, iconNow: CGFloat = 12, skelRows = 6
}

/// Phosphor code points these pages use that `Icon` lacks, as in the Mac app's `theme::icon`.
enum BrowseIcon: Character {
    case spotify = "\u{e66e}", speaker = "\u{e44a}", xCircle = "\u{e4f8}"
}

/// A `BrowseIcon` at `size` points (`Glyph` for the icons outside `Icon`).
struct BrowseGlyph: View {
    let icon: BrowseIcon
    var size: CGFloat = 18
    var fill = false
    var color: Color = Th.text
    var body: some View {
        Text(String(icon.rawValue)).font(.custom(fill ? "Phosphor-Fill" : "Phosphor", fixedSize: size)).foregroundStyle(color)
            .accessibilityHidden(true)
    }
}
