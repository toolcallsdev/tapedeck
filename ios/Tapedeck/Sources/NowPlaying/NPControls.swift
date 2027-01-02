import AVKit
import Combine
import MediaPlayer
import SwiftUI
import TapeDeckKit

// The controls under the cover, as Apple Music's (spec §11): the scrubber with its times, the transport, the volume
// slider, and the bottom row (Lyrics, the output picker, Up Next) with the output's name. Each is its own small view
// that reads only what it shows, so the page around them never redraws for the clock.

// MARK: Scrubber

/// Apple Music's scrubber: a 7 pt rail with no thumb that thickens under the finger, elapsed time on the left and
/// "-remaining" on the right. A drag moves the position by how far the finger travels (not to where it touched); the
/// song seeks when the finger lifts. Between the player's half-second ticks the fill glides on a linear animation.
struct NPScrubber: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.dynamicTypeSize) private var type
    let duration: Double
    let isPlaying: Bool
    let enabled: Bool

    @State private var shown = 0.0
    @State private var dragStart: Double?
    @State private var dragged: Double?
    @GestureState private var touching = false

    var body: some View {
        let position = NowPlayingModel.shared.clock(session: session, player: player)
        let clock = player.current?.book == nil ? NowPlayingPage.clock : BookText.clock   // a book has hours
        let length = max(duration, 1)
        let fill = min(max((dragged ?? shown) / length, 0), 1)
        let active = touching || dragged != nil
        let format = NowPlayingModel.shared.format(session: session, player: player)?.label
        VStack(spacing: 2) {
            GeometryReader { geo in
                Capsule().fill(NP.rail)
                    .overlay(alignment: .leading) {
                        Rectangle().fill(active ? NP.railFillActive : NP.railFill)
                            .frame(width: geo.size.width * fill)
                    }
                    .clipShape(Capsule())
                    .frame(height: active ? NP.scrubHActive : NP.scrubH)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .contentShape(Rectangle().inset(by: -10))   // a 44 pt target round the 24 pt row
                    .gesture(drag(width: geo.size.width, length: length, from: shown))
            }
            .frame(height: 24)
            HStack(spacing: 0) {
                Text(clock(dragged ?? position))
                Spacer(minLength: 0)
                Text(enabled ? "-" + clock(max(0, duration - (dragged ?? position))) : "")
            }
            .font(NP.time)
            .foregroundStyle(active ? NP.timeInkActive : NP.timeInk)
            // Over the row, not in it: the times and everything under them stay where they are when it comes and goes.
            // At the accessibility text sizes the two times need the whole row.
            .overlay {
                if let format, !type.isAccessibilitySize { NPFormatPill(label: format).transition(.opacity) }
            }
            .animation(.easeOut(duration: 0.25), value: format)
            .accessibilityHidden(true)
        }
        .animation(.spring(response: 0.3, dampingFraction: 0.8), value: active)
        .allowsHitTesting(enabled)
        .onAppear { shown = position }
        .onChange(of: position) { old, new in
            // A tick glides; a seek or a new song jumps.
            if isPlaying, abs(new - old) < 1.5, dragged == nil {
                withAnimation(.linear(duration: 0.5)) { shown = new }
            } else {
                shown = new
            }
        }
        .onChange(of: touching) { _, now in
            if !now { dragStart = nil; dragged = nil }   // iOS cancelled the drag
        }
        .accessibilityElement()
        .accessibilityLabel("Position")
        .accessibilityValue("\(clock(position)) of \(clock(duration))")
        .accessibilityCustomContent(AccessibilityCustomContentKey("Audio format"), format.map { Text(verbatim: $0) })
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: player.seek(to: min(position + 10, length))
            case .decrement: player.seek(to: max(position - 10, 0))
            @unknown default: break
            }
        }
        .accessibilityIdentifier("now-playing-seek")
    }

    private func drag(width: CGFloat, length: Double, from position: Double) -> some Gesture {
        DragGesture(minimumDistance: 0)
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                let start = dragStart ?? position
                if dragStart == nil { dragStart = start }
                dragged = Self.clamp(start + Double(value.translation.width / max(width, 1)) * length, length)
            }
            .onEnded { value in
                let start = dragStart ?? position
                let target = Self.clamp(start + Double(value.translation.width / max(width, 1)) * length, length)
                if abs(value.translation.width) > 2 {
                    shown = target
                    player.seek(to: target)
                }
                dragStart = nil
                dragged = nil
            }
    }

    private static func clamp(_ value: Double, _ length: Double) -> Double { min(max(value, 0), length) }
}

/// What the song is made of, between the two times: the codec, then its bitrate or sample rate a shade quieter.
private struct NPFormatPill: View {
    /// "AAC 128 kbps", "MP3 320/44.1kHz".
    let label: String

    var body: some View {
        let parts = label.split(separator: " ", maxSplits: 1)
        HStack(spacing: 5) {
            Image(systemName: "waveform").font(.system(size: 10, weight: .semibold))
            Text(parts.first ?? "").foregroundStyle(NP.pillInk)
            if parts.count > 1 { Text(parts[1]) }
        }
        .font(NP.pill)
        .foregroundStyle(NP.pillInk2)
        .lineLimit(1)
        .fixedSize()
        .padding(.horizontal, 9)
        .frame(height: NP.pillH)
        .background(NP.pillFill, in: Capsule())
    }
}

// MARK: Transport

/// Previous, Play/Pause and Next: bare white SF Symbols on Apple's 106 pt pitch. The play glyph morphs into pause;
/// every button shrinks under the finger and gives a tap you can feel. In a book the outer two jump back and on by the
/// seconds chosen in Sound settings.
struct NPTransport: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player

    var body: some View {
        let now = NowPlayingModel.shared.now(session: session, player: player)
        // Under Repeat All the last song's Next goes back to the first.
        let book = now.track?.book != nil
        let back = player.soundSettings.audiobookRewindSeconds, on = player.soundSettings.audiobookForwardSeconds
        let canNext = book || !now.upcoming.isEmpty || (player.editableQueue?.repeatMode == .all && now.track != nil)
        HStack(spacing: 0) {
            Button { Haptic.light(); player.previous() } label: {
                if book { SkipGlyph(way: .back, seconds: back, size: NP.skipSize) }
                else { Image(systemName: "backward.fill").font(.system(size: NP.skipSize, weight: .regular)) }
            }
            .buttonStyle(NPPress())
            .frame(width: NP.transportGap)
            .accessibilityLabel(book ? SkipGlyph.label(.back, back) : "Previous")
            .accessibilityIdentifier("now-playing-previous")
            Button { Haptic.soft(); player.toggle() } label: {
                Image(systemName: now.isPlaying ? "pause.fill" : "play.fill")
                    .font(.system(size: NP.playSize, weight: .regular))
                    .contentTransition(.symbolEffect(.replace))
            }
            .buttonStyle(NPPress())
            .frame(width: NP.transportGap)
            .accessibilityLabel(now.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("now-playing-play")
            Button { Haptic.light(); player.next() } label: {
                if book { SkipGlyph(way: .forward, seconds: on, size: NP.skipSize) }
                else { Image(systemName: "forward.fill").font(.system(size: NP.skipSize, weight: .regular)) }
            }
            .buttonStyle(NPPress())
            .frame(width: NP.transportGap)
            .disabled(!canNext)
            .opacity(canNext ? 1 : 0.35)
            .accessibilityLabel(book ? SkipGlyph.label(.forward, on) : "Next")
            .accessibilityIdentifier("now-playing-next")
        }
        .foregroundStyle(.white)
        .frame(maxWidth: .infinity)
    }
}

/// A transport button: a 64 pt target that shrinks a little under the finger, with a faint round highlight, as Apple's.
struct NPPress: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(width: 64, height: 64)
            .background(Circle().fill(Color.white.opacity(configuration.isPressed ? 0.12 : 0)))
            .scaleEffect(configuration.isPressed && !reduceMotion ? DS.pressChrome : 1)
            .animation(DS.press, value: configuration.isPressed)
            .contentShape(Circle())
    }
}

// MARK: Volume

/// The phone's volume, drawn like the scrubber (a 6 pt rail between a quiet and a loud speaker) so it shows in every
/// build, and moved through iOS's own `MPVolumeView`, which sits invisibly behind it: that is what changes the system
/// volume and keeps iOS's volume HUD away. The hardware buttons move the rail through `outputVolume`.
struct NPVolume: View {
    @State private var volume = Double(AVAudioSession.sharedInstance().outputVolume)
    @State private var dragStart: Double?
    @GestureState private var touching = false
    @State private var system = SystemVolume.Handle()

    var body: some View {
        let active = touching || dragStart != nil
        HStack(spacing: 12) {
            Image(systemName: "speaker.fill").font(.system(size: 11)).frame(width: 18)
            GeometryReader { geo in
                Capsule().fill(NP.rail)
                    .overlay(alignment: .leading) {
                        Rectangle().fill(active ? NP.railFillActive : NP.railFill)
                            .frame(width: geo.size.width * min(max(volume, 0), 1))
                    }
                    .clipShape(Capsule())
                    .frame(height: active ? NP.volumeHActive : NP.volumeH)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .contentShape(Rectangle().inset(by: -10))
                    .gesture(
                        DragGesture(minimumDistance: 0)
                            .updating($touching) { _, state, _ in state = true }
                            .onChanged { value in
                                let start = dragStart ?? volume
                                if dragStart == nil { dragStart = start }
                                volume = min(max(start + Double(value.translation.width / max(geo.size.width, 1)), 0), 1)
                                system.set(Float(volume))
                            }
                            .onEnded { _ in dragStart = nil }
                    )
            }
            .frame(height: 24)
            Image(systemName: "speaker.wave.3.fill").font(.system(size: 11)).frame(width: 24)
        }
        .foregroundStyle(NP.timeInk)
        .animation(.spring(response: 0.3, dampingFraction: 0.8), value: active)
        .background(SystemVolume(handle: system).frame(width: 1, height: 1).opacity(0.01))
        .onChange(of: touching) { _, now in if !now { dragStart = nil } }
        .onReceive(AVAudioSession.sharedInstance().publisher(for: \.outputVolume).receive(on: RunLoop.main)) { value in
            if dragStart == nil { volume = Double(value) }
        }
        .accessibilityElement()
        .accessibilityLabel("Volume")
        .accessibilityValue("\(Int((volume * 100).rounded())) percent")
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: volume = min(volume + 0.0625, 1)
            case .decrement: volume = max(volume - 0.0625, 0)
            @unknown default: break
            }
            system.set(Float(volume))
        }
        .accessibilityIdentifier("now-playing-volume")
    }
}

/// iOS's volume view, kept on screen but invisible. Setting its slider is how an app moves the system volume.
struct SystemVolume: UIViewRepresentable {
    @MainActor final class Handle {
        weak var view: MPVolumeView?
        func set(_ value: Float) {
            guard let slider = view?.subviews.compactMap({ $0 as? UISlider }).first else { return }
            slider.setValue(value, animated: false)
            slider.sendActions(for: .valueChanged)
        }
    }

    let handle: Handle

    func makeUIView(context: Context) -> MPVolumeView {
        let view = MPVolumeView(frame: CGRect(x: 0, y: 0, width: 1, height: 1))
        handle.view = view
        return view
    }

    func updateUIView(_ view: MPVolumeView, context: Context) { handle.view = view }
}

// MARK: Bottom row

/// Lyrics, the output picker and Up Next on Apple's 114 pt pitch, with where the sound goes written under them. The
/// open one is a light circle with a dark glyph. A book has no lyrics: the sleep timer is there instead, and its chapters are Up Next.
struct NPBottomRow: View {
    let book: Bool
    let tab: NowPlayingModel.Tab
    let toggle: (NowPlayingModel.Tab) -> Void

    var body: some View {
        VStack(spacing: 2) {
            HStack(spacing: NP.barGap - NP.toggle - 6) {
                if book {
                    NPSleepMenu { on in
                        Image(systemName: on ? "moon.zzz.fill" : "moon.zzz")
                            .font(.system(size: NP.barIcon, weight: .semibold))
                            .foregroundStyle(on ? DS.accent : NP.barInk)
                            .frame(width: NP.toggle + 6, height: DS.minTap)
                            .contentShape(Rectangle())
                    }
                } else {
                    toggleButton(.lyrics, on: "quote.bubble.fill", off: "quote.bubble", label: "Lyrics",
                                 id: "now-playing-tab-lyrics")
                }
                NPRouteButton()
                toggleButton(.upNext, on: "list.bullet", off: "list.bullet", label: book ? "Chapters" : "Up Next",
                             id: "now-playing-tab-up-next")
            }
            NPRouteName()
        }
        .frame(maxWidth: .infinity)
    }

    private func toggleButton(_ which: NowPlayingModel.Tab, on: String, off: String, label: String,
                              id: String) -> some View {
        let isOn = tab == which
        return Button { Haptic.selection(); toggle(which) } label: {
            Image(systemName: isOn ? on : off)
                .font(.system(size: NP.barIcon, weight: .semibold))
                .foregroundStyle(isOn ? NP.toggleInk : NP.barInk)
                .frame(width: NP.toggle, height: NP.toggle)
                .background(Circle().fill(isOn ? NP.toggleOn : .clear))
                .frame(width: NP.toggle + 6, height: DS.minTap)
                .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressChrome))
        .accessibilityLabel(label)
        .accessibilityAddTraits(isOn ? .isSelected : [])
        .accessibilityIdentifier(id)
    }
}

/// iOS's output picker (AirPlay, Bluetooth, the phone) under our own glyph, so it matches the other two buttons: the
/// picker's own icon is drawn clear and still takes the tap.
struct NPRouteButton: View {
    @State private var route = NPRoute.current()

    var body: some View {
        ZStack {
            Image(systemName: route.symbol)
                .font(.system(size: NP.barIcon, weight: .semibold))
                .foregroundStyle(route.isPhone ? NP.barInk : DS.accent)
            RoutePicker()
        }
        .frame(width: NP.toggle + 6, height: DS.minTap)
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification)
            .receive(on: RunLoop.main)) { _ in
            route = NPRoute.current()
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Output")
        .accessibilityIdentifier("now-playing-speaker")
    }
}

/// Where the sound goes, under the bottom row ("iPhone", "AirPods Pro", a speaker's name).
struct NPRouteName: View {
    @State private var route = NPRoute.current()

    var body: some View {
        Text(route.name)
            .font(NP.route)
            .foregroundStyle(NP.secondary)
            .lineLimit(1)
            .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification)
                .receive(on: RunLoop.main)) { _ in
                route = NPRoute.current()
            }
            .accessibilityLabel("Playing on \(route.name)")
            .accessibilityIdentifier("now-playing-route")
    }
}

/// The audio output in a word and a glyph.
struct NPRoute: Equatable {
    var name: String
    var symbol: String
    var isPhone: Bool

    @MainActor static func current() -> NPRoute {
        guard let out = AVAudioSession.sharedInstance().currentRoute.outputs.first else {
            return NPRoute(name: UIDevice.current.model, symbol: "airplayaudio", isPhone: true)
        }
        switch out.portType {
        case .builtInSpeaker, .builtInReceiver:
            return NPRoute(name: UIDevice.current.model, symbol: "airplayaudio", isPhone: true)
        case .headphones, .bluetoothA2DP, .bluetoothHFP, .bluetoothLE:
            return NPRoute(name: out.portName, symbol: "headphones", isPhone: false)
        case .airPlay:
            return NPRoute(name: out.portName, symbol: "airplayaudio", isPhone: false)
        default:
            return NPRoute(name: out.portName, symbol: "hifispeaker.fill", isPhone: false)
        }
    }
}

/// `AVRoutePickerView` with a clear glyph: our symbol underneath shows through, the picker takes the tap.
private struct RoutePicker: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView {
        let view = AVRoutePickerView()
        view.tintColor = .clear
        view.activeTintColor = .clear
        view.prioritizesVideoDevices = false
        return view
    }

    func updateUIView(_ view: AVRoutePickerView, context: Context) {}
}
