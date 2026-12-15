import SwiftUI

/// The tokens of the Mac app's 390 px player that `Theme.swift` doesn't carry yet, copied from
/// `player/ui/src/theme.rs` with the same names.
extension Th {
    // MARK: type
    static let npTitle390 = TypeStyle(size: 22, line: 26, cut: .semibold)
    static let lyric390 = TypeStyle(size: 20, line: 25, cut: .semibold)
    static let npSub390 = TypeStyle(size: 15, line: 21, cut: .regular)

    // MARK: the seek rail
    /// Hit height of the seek rail on the Mac (the rail is centred in it). The page lays the rail out at this height.
    static let seekHit: CGFloat = 12

    // MARK: sizes
    static let npHeader390: CGFloat = 56
    static let touchNp: CGFloat = 44, touchTransport: CGFloat = 56, play390: CGFloat = 68
    static let iconNp390: CGFloat = 24, iconTransport390: CGFloat = 30, iconPlay390: CGFloat = 28
    static let rCapsule390: CGFloat = 18, rNpCover390: CGFloat = 18

    /// Cover top margin, meta top margin, seek top margin, the bottom panel's top margin, how far the panel reaches
    /// past the side inset, and its padding.
    static let npCoverTop390: CGFloat = 6, npMetaTop390: CGFloat = 24, npSeekTop390: CGFloat = 18
    static let npPanelTop390: CGFloat = 22, npPanelOut390: CGFloat = 12
    static let npPanelPadTop390: CGFloat = 16, npPanelPadX390: CGFloat = 20
    /// Side inset, lyric lines shown in the bottom panel, their gap.
    static let npInset390: CGFloat = 24
    static let npLyricLines390 = 3
    static let npLyricGap390: CGFloat = 10

    /// The 342 px cover's shadow (`SHADOW_NP_COVER_390`): offset down, CSS blur, black at this opacity.
    static let shadowNpCover390 = (y: CGFloat(28), blur: CGFloat(60), opacity: 0.50)

    // MARK: motion, in seconds
    static let motionTrackIn = 0.12
    static let motionTint = 0.2
    static let motionLyric = 0.18

    /// iPhone only: the least height the bottom panel keeps inside the safe area (it also runs under the home
    /// indicator). The cover gives way before the panel does, so a short phone still shows the switch and the first
    /// lyric lines; on a phone 812 pt tall or more the cover keeps the column's full width.
    static let npPanelMin390: CGFloat = 120

    // MARK: the Apple Music-style player (round 9)
    static let npGrabberW: CGFloat = 36, npGrabberH: CGFloat = 5
    /// The cover in the header row while Lyrics or Up next is open.
    static let npMiniCover: CGFloat = 56
    /// A queue row's cover.
    static let npQueueCover: CGFloat = 48
    /// The round glass buttons beside the title and in the bottom row.
    static let npRound: CGFloat = 34
    /// Lyrics while they fill the page.
    static let npLyricBig = TypeStyle(size: 30, line: 36, cut: .semibold)
    /// How far a toast goes up in Now Playing so it sits above the seek rail: the rail, times, transport, volume and
    /// bottom row, less the capsule clearance `libraryToast` already leaves (measured on the iPhone 18 Pro).
    static let npToastLift: CGFloat = 160
    static let npLyricBigLines = 6
    /// How small the cover gets while paused, as Apple Music does.
    static let npPausedScale: CGFloat = 0.86
    /// The bottom row's icons, and the round glass behind the open one.
    static let npBarIcon: CGFloat = 24
    /// The bottom row's icons at rest: bright enough not to read as switched off.
    static let npBarInk = text.opacity(0.8)
    /// The times under the seek rail.
    static let npTimeInk = text.opacity(0.8)
    /// The seek rail, thicker than the Library's.
    static let npSeekH: CGFloat = 4
    /// The seek rail's unplayed part, brighter than the Library's rail so it reads on a dark tint.
    static let npRail = text.opacity(0.28)
    /// The dot that shows where the finger is while the rail is dragged.
    static let npSeekThumb: CGFloat = 12
    /// Shuffle and Autoplay, small, in the Up next heading's row.
    static let npPillH: CGFloat = 32
    /// The queue's drag handle, brighter than other tertiary ink so it reads as something to hold.
    static let npHandleInk = text.opacity(0.62)
    /// How much of the cover's tint still shows at the bottom of the player.
    static let npWashFloor = 0.3
    /// The skip buttons, in Phosphor's fill weight beside the solid play button.
    static let npSkip: CGFloat = 44
    static let npTime = TypeStyle(size: 13, line: 16, cut: .medium)
    /// The title in the header row while Lyrics or Up next is open.
    static let npHeaderTitle = TypeStyle(size: 17, line: 22, cut: .semibold)
    /// Lyric lines before and after the sung one, while the lyrics fill the page.
    static let npLyricRest = text.opacity(0.4)
    /// Lines away from the sung one go soft, as in Apple Music, and stand further apart.
    static let npLyricBlur: CGFloat = 1.5
    static let npLyricBigGap: CGFloat = 20
    /// The volume row's height.
    static let npVolumeH: CGFloat = 34
    static let npSection = TypeStyle(size: 20, line: 24, cut: .semibold)
    /// Every queue row is this tall, with or without an artist line.
    static let npRowH: CGFloat = 60
    /// The fade where the lyrics and the queue run under the header and above the controls.
    static let npEdgeFade: CGFloat = 32
}
