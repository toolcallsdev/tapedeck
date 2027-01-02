import SwiftUI

/// Now Playing, Lyrics and Up Next, measured from Apple Music (`ios-parity-audit/apple-music-spec.md` §11-§13, pt at
/// 393 wide). Always white ink on the cover's darkened colours; mint only where the app's one accent goes (the liked
/// heart). Fonts are SF Pro and grow with Dynamic Type from these default sizes (`DS.font`).
enum NP {
    // MARK: layout
    /// The cover's side margin, and the side margin of everything under it.
    static let artInset: CGFloat = 24
    static let inset: CGFloat = 32
    static let grabberW: CGFloat = 36, grabberH: CGFloat = 5
    /// From the top of the safe area to the grabber's centre, and from there to the cover's top.
    static let grabberTop: CGFloat = 7
    static let artTop: CGFloat = 20
    static let artRadius: CGFloat = 12
    /// While paused the cover sinks back to this scale and springs forward again on play.
    static let pausedScale: CGFloat = 0.8
    static let artShadow = (opacity: 0.35, radius: CGFloat(20), y: CGFloat(20))

    /// The header Lyrics and Up Next share: a 72 pt cover with the title and artist beside it.
    static let headArt: CGFloat = 72
    static let headRadius: CGFloat = 10

    /// The round buttons beside the title ("…" and the heart).
    static let round: CGFloat = 32
    static let roundFill = Color.white.opacity(0.16)

    // MARK: scrubber, transport, volume
    static let scrubH: CGFloat = 7
    static let scrubHActive: CGFloat = 12
    static let volumeH: CGFloat = 6
    static let volumeHActive: CGFloat = 10
    static let rail = Color.white.opacity(0.28)
    static let railFill = Color.white.opacity(0.75)
    static let railFillActive = Color.white
    static let timeInk = Color.white.opacity(0.5)
    static let timeInkActive = Color.white.opacity(0.85)
    /// The format pill between the two times.
    static let pillH: CGFloat = 22
    static let pillFill = Color.white.opacity(0.12)
    static let pillInk = Color.white.opacity(0.85)
    static let pillInk2 = Color.white.opacity(0.6)
    /// Centres of Previous, Play and Next are this far apart.
    static let transportGap: CGFloat = 106
    static let skipSize: CGFloat = 30
    static let playSize: CGFloat = 42

    // MARK: bottom row
    static let barIcon: CGFloat = 21
    static let barGap: CGFloat = 114
    static let barInk = Color.white.opacity(0.75)
    /// The open toggle: a light circle with a dark glyph.
    static let toggle: CGFloat = 38
    static let toggleOn = Color.white.opacity(0.78)
    static let toggleInk = Color.black.opacity(0.8)

    // MARK: Up Next
    static let modeH: CGFloat = 37
    static let modeGap: CGFloat = 12
    static let modeIdle = Color.white.opacity(0.14)
    static let modeOn = Color.white.opacity(0.7)
    static let rowH: CGFloat = 56
    static let rowArt: CGFloat = 48
    static let rowRadius: CGFloat = 5
    static let handleInk = Color.white.opacity(0.4)
    /// The playing song's row, and the shade on its cover that the moving bars sit on.
    static let rowOn = Color.white.opacity(0.10)
    static let artShade = Color.black.opacity(0.5)
    static let fade: CGFloat = 40

    // MARK: lyrics
    static let lyricSize: CGFloat = 34
    static let lyricGap: CGFloat = 18
    static let lyricRest = 0.35
    /// The sung line sits about 35 % of the way down the lyrics.
    static let lyricAnchor = UnitPoint(x: 0, y: 0.35)
    /// After a hand scroll the lyrics wait this long before they follow the song again.
    static let lyricHandHold: TimeInterval = 3

    // MARK: type
    static let title = DS.font(20, .semibold, relativeTo: .title3)
    static let artist = DS.font(20, .regular, relativeTo: .title3)
    static let headTitle = DS.font(17, .semibold, relativeTo: .headline)
    static let headArtist = DS.font(17, .regular, relativeTo: .headline)
    static let time = DS.font(13, .medium, relativeTo: .footnote).monospacedDigit()
    static let pill = DS.font(11, .medium, relativeTo: .caption2).monospacedDigit()
    /// "Playing from ...", above the cover.
    static let context = DS.font(13, .medium, relativeTo: .footnote)
    static let route = DS.font(13, .semibold, relativeTo: .footnote)
    static let section = DS.font(20, .bold, relativeTo: .title3)
    static let rowTitle = DS.font(17, .regular, relativeTo: .body)
    static let rowArtist = DS.font(15, .regular, relativeTo: .subheadline)
    static let secondary = Color.white.opacity(0.6)

    // MARK: motion
    /// Opening and closing Lyrics or Up Next.
    static let tabSpring = Animation.spring(response: 0.45, dampingFraction: 0.86)
    /// The cover's pause shrink (Apple's own, estimated).
    static let artSpring = Animation.spring(response: 0.5, dampingFraction: 0.7)
    static let lyricSpring = Animation.spring(response: 0.6, dampingFraction: 0.86)
    /// How far a toast rises so it sits above the controls.
    static let toastLift: CGFloat = 200
}
