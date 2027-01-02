import SwiftUI
import TapeDeckKit

/// Smart Repeat: keeps the song going by jumping between beats that sound alike. A small pill between the scrubber's two
/// times, on every tab of Now Playing: grey when off, mint when on, a spinner while the server works the beats out. A song
/// without a beat plan turns it back off, and the player's notice says so.
struct NPSmartRepeat: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player

    /// How far the tap target goes on under the 24 pt pill.
    static let reach: CGFloat = 20

    var body: some View {
        if session.has(.smartRepeat), player.current?.book == nil, !player.jamSyncActive {
            let on = Self.forced || player.smartRepeatEnabled, loading = player.smartRepeatLoading
            Button { Haptic.selection(); player.toggleSmartRepeat() } label: {
                HStack(spacing: 5) {
                    ZStack {
                        Image(systemName: "infinity").font(.system(size: 12, weight: .bold)).opacity(loading ? 0 : 1)
                        if loading { ProgressView().controlSize(.mini).tint(.black) }
                    }
                    Text("Smart Repeat").font(DS.font(11, .semibold, relativeTo: .caption2)).lineLimit(1)
                }
                .foregroundStyle(on ? .black : .white.opacity(0.85))
                .padding(.horizontal, 10)
                .frame(height: 24)
                .background(Capsule().fill(on ? AnyShapeStyle(DS.accent) : AnyShapeStyle(NP.modeIdle)))
                // 44 pt to tap, all of the extra below the pill: above it is the scrubber's.
                .padding(.bottom, Self.reach)
                .contentShape(Rectangle())
                .animation(.easeOut(duration: 0.2), value: on)
            }
            .buttonStyle(PressScale(scale: 0.94))
            .dynamicTypeSize(...DynamicTypeSize.xLarge)   // it sits between the two times
            .accessibilityLabel("Smart Repeat")
            .accessibilityValue(loading ? "Loading" : on ? "On" : "Off")
            .accessibilityHint("Keeps this song going without an end")
            .accessibilityAddTraits(on ? .isSelected : [])
            .accessibilityIdentifier("now-playing-smart-repeat")
        }
    }

    /// Debug builds: `-TapedeckSmartRepeat` draws it switched on, for CI's screenshots.
    private static let forced: Bool = {
        #if DEBUG
        return DebugLaunch.has("-TapedeckSmartRepeat")
        #else
        return false
        #endif
    }()
}
