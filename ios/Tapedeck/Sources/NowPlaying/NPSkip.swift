import SwiftUI
import TapeDeckKit

// What the full player and the two mini players share: a book's skip glyph, which shows the seconds chosen in Settings,
// and the sideways swipe of a mini player.

/// A book's "back 15" or "forward 30" arrow with the seconds the listener chose. SF Symbols draws the usual steps; any
/// other number is written inside the plain arrow.
struct SkipGlyph: View {
    enum Way { case back, forward }
    let way: Way
    let seconds: Int
    let size: CGFloat
    var weight: Font.Weight = .regular

    private static let drawn: Set<Int> = [5, 10, 15, 30, 45, 60, 75, 90]

    var body: some View {
        let base = way == .back ? "gobackward" : "goforward"
        if Self.drawn.contains(seconds) {
            Image(systemName: "\(base).\(seconds)").font(.system(size: size, weight: weight))
        } else {
            Image(systemName: base).font(.system(size: size, weight: weight))
                .overlay {
                    Text("\(seconds)").font(.system(size: size * 0.34, weight: .bold)).monospacedDigit().offset(y: size * 0.04)
                }
        }
    }

    /// "Back 15 seconds", for VoiceOver.
    static func label(_ way: Way, _ seconds: Int) -> String { "\(way == .back ? "Back" : "Forward") \(seconds) seconds" }
}

/// Which way a drag goes. It is decided once, when the finger has moved far enough to tell, and holds until the finger
/// lifts: a drag that began up or down never skips, however far it then wanders sideways.
struct SwipeLock: Equatable {
    enum Axis { case across, along }
    static let slop: CGFloat = 12
    /// How far a slow drag must go to skip, and how far a flick must be heading.
    static let commit: CGFloat = 56
    static let flick: CGFloat = 150

    private(set) var axis: Axis?

    mutating func moved(_ by: CGSize) {
        guard axis == nil, max(abs(by.width), abs(by.height)) >= Self.slop else { return }
        axis = abs(by.width) > abs(by.height) * 1.2 ? .across : .along
    }

    /// 1: the next song, -1: the previous one, 0: nothing. A flick back to where it started is a change of mind.
    func skip(moved by: CGSize, heading to: CGSize) -> Int {
        guard axis == .across, by.width != 0 else { return 0 }
        let far = abs(by.width) >= Self.commit
        let same = by.width * to.width > 0
        guard (far && same) || (same && abs(by.width) >= Self.slop * 2 && abs(to.width) >= Self.flick) else { return 0 }
        return by.width < 0 ? 1 : -1
    }

    /// How far the song moves with the finger: it gives a little, then holds.
    static func give(_ x: CGFloat) -> CGFloat {
        let most: CGFloat = 26
        return most * x / (abs(x) + most * 3)
    }
}

/// A sideways swipe on a mini player: left for the next song, right for the previous one. The drag wins over the buttons
/// under it once it starts, so lifting the finger never also opens the player or pauses.
private struct MiniSwipe: ViewModifier {
    @Environment(Player.self) private var player
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Binding var pull: CGFloat
    @State private var lock = SwipeLock()
    @GestureState private var touching = false

    func body(content: Content) -> some View {
        content
            .highPriorityGesture(
                DragGesture(minimumDistance: SwipeLock.slop)
                    .updating($touching) { _, on, _ in on = true }
                    .onChanged { drag in
                        lock.moved(drag.translation)
                        if lock.axis == .across, !reduceMotion { pull = SwipeLock.give(drag.translation.width) }
                    }
                    .onEnded { drag in
                        lock.moved(drag.translation)
                        switch lock.skip(moved: drag.translation, heading: drag.predictedEndTranslation) {
                        case 1: Haptic.light(); player.next()
                        case -1: Haptic.light(); player.previous()
                        default: break
                        }
                    }
            )
            // Lifted, or taken away by iOS: either way the song goes back to its place and the next drag starts afresh.
            .onChange(of: touching) { _, now in
                guard !now else { return }
                lock = SwipeLock()
                withAnimation(DS.settle) { pull = 0 }
            }
    }
}

extension View {
    /// Skips songs on a sideways swipe. `pull` is how far the song's cover and title lean with the finger.
    func miniSwipe(pull: Binding<CGFloat>) -> some View { modifier(MiniSwipe(pull: pull)) }

    /// The part of a mini player that leans: it may run past its left edge, never under the buttons on its right.
    func miniLean(_ pull: CGFloat) -> some View {
        offset(x: pull).mask { Rectangle().padding(.leading, -40).padding(.vertical, -20) }
    }
}
