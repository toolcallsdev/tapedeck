import SwiftUI

/// Now Playing's background, as Apple Music's: a mesh of the cover's own colours (darkened, desaturated), drifting
/// slowly, darker toward the bottom so the controls read. iOS 18 draws a `MeshGradient` whose inner points wander on
/// 11-18 s loops; only this view redraws for it, at 15 fps. iOS 17 gets a still blend of the same colours.
struct NPBackground: View {
    /// Nine colours, row by row from the cover's top-left. Read here, not by the page, so a new cover redraws only this.
    private var palette: [Color] { NowPlayingModel.shared.palette }
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// Always nine, whatever was passed.
    private var colors: [Color] { palette.count == 9 ? palette : NowPlayingModel.fallbackPalette }

    var body: some View {
        ZStack {
            if #available(iOS 18, *) {
                TimelineView(.animation(minimumInterval: 1.0 / 15, paused: reduceMotion)) { context in
                    MeshGradient(width: 3, height: 3, points: Self.points(context.date.timeIntervalSinceReferenceDate),
                                 colors: colors, smoothsColors: true)
                }
            } else {
                still
            }
            LinearGradient(colors: [.clear, .black.opacity(0.35)], startPoint: UnitPoint(x: 0.5, y: 0.45),
                           endPoint: .bottom)
        }
        .ignoresSafeArea()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    /// iOS 17: the top-left, centre and bottom-right colours as a diagonal blend, with the other two corners glowing in.
    private var still: some View {
        let c = colors
        return ZStack {
            LinearGradient(colors: [c[0], c[4], c[8]], startPoint: .topLeading, endPoint: .bottomTrailing)
            RadialGradient(colors: [c[2], c[2].opacity(0)], center: .topTrailing, startRadius: 0, endRadius: 420)
            RadialGradient(colors: [c[6], c[6].opacity(0)], center: .bottomLeading, startRadius: 0, endRadius: 380)
        }
    }

    /// The corners stay put; the edge midpoints slide along their edge and the centre wanders, each on its own loop.
    private static func points(_ t: Double) -> [SIMD2<Float>] {
        func w(_ speed: Double, _ phase: Double, _ amp: Double) -> Float { Float(sin(t * speed + phase) * amp) }
        return [
            [0, 0], [0.5 + w(0.41, 0.0, 0.14), 0], [1, 0],
            [0, 0.5 + w(0.37, 1.3, 0.14)], [0.5 + w(0.47, 2.1, 0.16), 0.5 + w(0.53, 3.7, 0.14)],
            [1, 0.5 + w(0.43, 4.4, 0.14)],
            [0, 1], [0.5 + w(0.35, 5.2, 0.14), 1], [1, 1],
        ]
    }
}
