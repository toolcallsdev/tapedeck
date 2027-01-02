import SwiftUI
import TapeDeckKit
import UIKit

/// The equalizer: a switch, the curve of the 18 bands, a slider for each, the presets, the preamp and a reset. Everything
/// writes to `SoundSettings`, and the song that plays changes with it. Switched off, the rest dims and keeps its values.
struct EqualizerPage: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var sound = SoundSettings.shared
    /// The band under the finger; its name and gain show over the curve.
    @State private var touched: Int?
    /// The touched band's gain when the finger went down.
    @State private var from: Float = 0
    /// A preset or a reset glides into place; a finger moves the curve at once.
    @State private var gliding = false

    var body: some View {
        let on = sound.eqEnabled
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                SettingsSection(title: "") {
                    SettingsBox {
                        SettingsSwitch(symbol: "slider.vertical.3", title: "Equalizer", isOn: $sound.eqEnabled, id: "eq-enabled")
                    }
                }
                Group {
                    SettingsSection(title: "") {
                        SettingsBox {
                            heading
                            curve
                            DS.divider.frame(height: 0.5)
                            bands
                        }
                    }
                    presets.padding(.horizontal, -DS.inset).padding(.top, -12).padding(.bottom, 20)
                    SettingsSection(title: "", line: "Turn it down if boosted bands sound harsh.") {
                        SettingsBox {
                            SettingsSlider(symbol: "dial.medium", title: "Preamp", value: EQText.db(sound.eqPreampDb), spoken: EQText.spoken(sound.eqPreampDb),
                                           amount: Binding(get: { Double(sound.eqPreampDb) }, set: { setPreamp(Float($0)) }),
                                           range: Double(EqualizerPreset.minPreampDb)...Double(EqualizerPreset.maxPreampDb), step: 0.5, id: "eq-preamp")
                        }
                    }
                    SettingsBox {
                        SettingsAction(title: "Reset equalizer") { glide { sound.resetEqualizer() } }
                            .disabled(matches(.flat))
                            .accessibilityIdentifier("eq-reset")
                    }
                }
                .disabled(!on)
                .opacity(on ? 1 : 0.4)
                .animation(.easeOut(duration: 0.2), value: on)
            }
            .padding(.horizontal, DS.inset)
            .padding(.top, 8)
            .padding(.bottom, 24)
        }
        .background(DS.bg)
    }

    // MARK: the curve

    /// The preset's name, and while a band is moved, which one and how far.
    private var heading: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(EqualizerPreset.builtIn.first(where: matches)?.name ?? "Custom")
                .font(DS.font(17, .semibold, relativeTo: .headline)).foregroundStyle(DS.text)
            Spacer(minLength: 8)
            if let k = touched {
                Text("\(EQText.hertz(k))  \(EQText.db(sound.eqBands[k]))")
                    .font(DS.font(15, .medium, relativeTo: .subheadline)).monospacedDigit().foregroundStyle(DS.accent)
            }
        }
        .lineLimit(1)
        .padding(.horizontal, DS.inset)
        .padding(.top, 14)
        .padding(.bottom, 6)
        .accessibilityElement(children: .combine)
    }

    private var curve: some View {
        let gains = BandGains(sound.eqBands.map(Double.init))
        return ZStack {
            DS.divider.frame(height: 0.5)   // 0 dB
            EQCurve(gains: gains, filled: true)
                .fill(LinearGradient(colors: [DS.accent.opacity(0.26), DS.accent.opacity(0.10)], startPoint: .top, endPoint: .bottom))
            EQCurve(gains: gains, filled: false)
                .stroke(DS.accent, style: StrokeStyle(lineWidth: 2.5, lineCap: .round, lineJoin: .round))
        }
        .animation(gliding && !reduceMotion ? .easeOut(duration: 0.3) : nil, value: gains)
        .frame(height: 84)
        .overlay {
            GeometryReader { geo in
                // A sweep across the curve draws it: each band takes the height of the finger as it passes.
                DragSurface(along: .any) { at, _ in
                    let k = min(max(Int(at.x / max(geo.size.width, 1) * CGFloat(EqualizerPreset.bandCount)), 0), EqualizerPreset.bandCount - 1)
                    touched = k
                    set(k, EqualizerPreset.maxGainDb - Float(at.y / max(geo.size.height, 1)) * EQText.span)
                } ended: { touched = nil }
            }
        }
        .padding(.vertical, 8)
        .accessibilityHidden(true)   // the sliders below say and change the same
    }

    // MARK: the sliders

    private var bands: some View {
        HStack(alignment: .top, spacing: 0) {
            scale
            ScrollView(.horizontal) {
                HStack(spacing: 0) {
                    ForEach(0..<EqualizerPreset.bandCount, id: \.self) { k in band(k) }
                }
                .padding(.trailing, 8)
            }
            .scrollIndicators(.visible)
            .contentMargins(.bottom, 10, for: .scrollContent)
        }
        .padding(.top, 14)
        .padding(.bottom, 4)
    }

    /// +8 to -8 beside the sliders, which scroll away from under it.
    private var scale: some View {
        ZStack(alignment: .top) {
            ForEach([8, 4, 0, -4, -8], id: \.self) { db in
                Text(db > 0 ? "+\(db)" : db < 0 ? "\u{2212}\(-db)" : "0")
                    .font(.system(size: 11, weight: .medium)).monospacedDigit().foregroundStyle(DS.text2)
                    .frame(height: 14)
                    .offset(y: EQBand.y(Float(db)) - 7)
            }
        }
        .frame(width: 36, height: EQBand.height, alignment: .top)
        .accessibilityHidden(true)
    }

    private func band(_ k: Int) -> some View {
        EQBand(hertz: EqualizerPreset.frequencyLabel(EqualizerPreset.frequenciesHz[k]), gain: sound.eqBands[k], touched: touched == k)
            .containerRelativeFrame(.horizontal) { w, _ in EQBand.width(in: w) }
            .animation(gliding && !reduceMotion ? .easeOut(duration: 0.3) : nil, value: sound.eqBands[k])
            .overlay {
                DragSurface(along: .upDown) { _, moved in
                    if touched != k { touched = k; from = sound.eqBands[k] }
                    set(k, from - Float(moved.y / EQBand.travel) * EQText.span)
                } ended: { touched = nil }
            }
            .accessibilityElement()
            .accessibilityLabel(EQText.hertz(k))
            .accessibilityValue(EQText.spoken(sound.eqBands[k]))
            .accessibilityAdjustableAction { way in
                switch way {
                case .increment: set(k, sound.eqBands[k] + 1)
                case .decrement: set(k, sound.eqBands[k] - 1)
                @unknown default: break
                }
            }
            .accessibilityIdentifier("eq-band-\(k)")
    }

    // MARK: presets

    private var presets: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(EqualizerPreset.builtIn) { preset in
                        FilterChip(label: preset.name, selected: matches(preset)) { glide { sound.applyPreset(preset) } }
                            .accessibilityIdentifier("eq-preset-\(preset.id)")
                            .id(preset.id)
                    }
                }
                .padding(.horizontal, DS.inset)
            }
            .onAppear {
                if let now = EqualizerPreset.builtIn.first(where: matches) { proxy.scrollTo(now.id, anchor: .center) }
            }
        }
    }

    // MARK: changes

    private func matches(_ preset: EqualizerPreset) -> Bool {
        preset.bandGainsDb == sound.eqBands && preset.preampDb == sound.eqPreampDb
    }

    /// Half a decibel at a time, and only when that is a change: each one reaches the player.
    private func set(_ k: Int, _ gain: Float) {
        let to = min(max((gain * 2).rounded() / 2, EqualizerPreset.minGainDb), EqualizerPreset.maxGainDb)
        guard to != sound.eqBands[k] else { return }
        gliding = false
        if to == 0 { Haptic.selection() }   // the middle can be felt
        sound.setBand(k, gainDb: to)
    }

    /// The preamp is part of a preset, so the name follows it as it follows a band.
    private func setPreamp(_ db: Float) {
        guard db != sound.eqPreampDb else { return }
        sound.eqPreampDb = db
        sound.eqPreset = EqualizerPreset.builtIn.first(where: matches)?.name ?? "Custom"
    }

    private func glide(_ change: () -> Void) {
        gliding = true
        change()
    }
}

/// Gains and frequencies in words.
private enum EQText {
    /// From the lowest gain to the highest.
    static let span = EqualizerPreset.maxGainDb - EqualizerPreset.minGainDb

    /// "+3.5 dB", "0 dB".
    static func db(_ v: Float) -> String {
        v == 0 ? "0 dB" : (v > 0 ? "+" : "\u{2212}") + String(format: "%.1f dB", abs(v))
    }

    static func spoken(_ v: Float) -> String {
        "\(v < 0 ? "minus " : "")\(abs(v).formatted()) decibels"
    }

    /// "350 Hz", "1.5 kHz".
    static func hertz(_ k: Int) -> String {
        let label = EqualizerPreset.frequencyLabel(EqualizerPreset.frequenciesHz[k])
        return label.hasSuffix("k") ? "\(label.dropLast()) kHz" : "\(label) Hz"
    }
}

/// One band: a rail, mint from 0 dB to the knob, and its frequency under it.
private struct EQBand: View {
    let hertz: String
    let gain: Float
    let touched: Bool

    static let height: CGFloat = 168
    private static let knob: CGFloat = 24
    /// How far the knob moves from the lowest gain to the highest.
    static let travel = height - knob

    /// At least a finger wide. When the bands don't all fit, the last one in view is cut in half, so it shows there are more.
    static func width(in room: CGFloat) -> CGFloat {
        let all = CGFloat(EqualizerPreset.bandCount)
        if room >= all * DS.minTap { return room / all }
        return room / max(1.5, (room / DS.minTap - 0.5).rounded(.down) + 0.5)
    }

    /// The middle of the knob at a gain, from the top of the rail.
    static func y(_ gain: Float) -> CGFloat {
        knob / 2 + CGFloat((EqualizerPreset.maxGainDb - gain) / (EqualizerPreset.maxGainDb - EqualizerPreset.minGainDb)) * travel
    }

    var body: some View {
        let y = Self.y(gain), zero = Self.y(0)
        VStack(spacing: 6) {
            ZStack(alignment: .top) {
                Capsule().fill(Color.white.opacity(0.10)).frame(width: 6)
                Color.white.opacity(0.22).frame(width: 14, height: 1).offset(y: zero - 0.5)
                Rectangle().fill(DS.accent.opacity(0.55)).frame(width: 6, height: abs(y - zero)).offset(y: min(y, zero))
                Capsule().fill(DS.accent).frame(width: touched ? 18 : 14, height: Self.knob).offset(y: y - Self.knob / 2)
            }
            .frame(width: DS.minTap, height: Self.height)
            Text(hertz).font(.system(size: 11, weight: .medium)).monospacedDigit().foregroundStyle(touched ? DS.text : DS.text2)
        }
        .contentShape(Rectangle())
    }
}

/// The 18 gains as one value SwiftUI can move from one preset to the next.
private struct BandGains: VectorArithmetic {
    var v: [Double]

    init(_ v: [Double]) { self.v = v }

    static var zero: BandGains { BandGains([]) }
    static func + (a: BandGains, b: BandGains) -> BandGains { a.with(b, +) }
    static func - (a: BandGains, b: BandGains) -> BandGains { a.with(b, -) }
    mutating func scale(by k: Double) { v = v.map { $0 * k } }
    var magnitudeSquared: Double { v.reduce(0) { $0 + $1 * $1 } }

    private func with(_ b: BandGains, _ op: (Double, Double) -> Double) -> BandGains {
        BandGains((0..<max(v.count, b.v.count)).map { op($0 < v.count ? v[$0] : 0, $0 < b.v.count ? b.v[$0] : 0) })
    }
}

/// A smooth line through the bands that never swings past one (the slopes are flat at a peak), or the area between that
/// line and 0 dB.
private struct EQCurve: Shape {
    var gains: BandGains
    let filled: Bool

    var animatableData: BandGains {
        get { gains }
        set { gains = newValue }
    }

    func path(in rect: CGRect) -> Path {
        let n = gains.v.count
        guard n > 1 else { return Path() }
        let room = rect.insetBy(dx: 0, dy: 4)
        let step = rect.width / CGFloat(n)
        let most = Double(EqualizerPreset.maxGainDb)
        let p = gains.v.enumerated().map { k, g in
            CGPoint(x: rect.minX + (CGFloat(k) + 0.5) * step, y: room.midY - CGFloat(g / most) * room.height / 2)
        }
        let rise = (0..<n - 1).map { p[$0 + 1].y - p[$0].y }
        let slope = (0..<n).map { k -> CGFloat in
            guard k > 0, k < n - 1 else { return 0 }
            let a = rise[k - 1], b = rise[k]
            return a * b <= 0 ? 0 : 2 * a * b / (a + b)
        }
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: p[0].y))
        path.addLine(to: p[0])
        for k in 0..<n - 1 {
            path.addCurve(to: p[k + 1], control1: CGPoint(x: p[k].x + step / 3, y: p[k].y + slope[k] / 3),
                          control2: CGPoint(x: p[k + 1].x - step / 3, y: p[k + 1].y - slope[k + 1] / 3))
        }
        path.addLine(to: CGPoint(x: rect.maxX, y: p[n - 1].y))
        if filled {
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
            path.addLine(to: CGPoint(x: rect.minX, y: rect.midY))
            path.closeSubpath()
        }
        return path
    }
}

/// A clear surface that follows a finger inside scrolling pages. `.upDown` takes only drags that start up or down, so the
/// row of sliders still scrolls sideways under it. The page, and the sheet it is in, wait until it has passed on a drag.
private struct DragSurface: UIViewRepresentable {
    enum Along { case upDown, any }
    let along: Along
    /// Where the finger is, and how far it has come.
    let moved: (CGPoint, CGPoint) -> Void
    let ended: () -> Void

    func makeUIView(context: Context) -> UIView {
        let view = UIView()
        view.isAccessibilityElement = false
        let pan = UIPanGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.pan))
        pan.maximumNumberOfTouches = 1
        pan.delegate = context.coordinator
        view.addGestureRecognizer(pan)
        return view
    }

    func updateUIView(_ view: UIView, context: Context) {
        context.coordinator.surface = self
        view.isUserInteractionEnabled = context.environment.isEnabled
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    @MainActor final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var surface: DragSurface

        init(_ surface: DragSurface) { self.surface = surface }

        @objc func pan(_ pan: UIPanGestureRecognizer) {
            switch pan.state {
            case .began, .changed: surface.moved(pan.location(in: pan.view), pan.translation(in: pan.view))
            case .ended, .cancelled, .failed: surface.ended()
            default: break
            }
        }

        func gestureRecognizerShouldBegin(_ recognizer: UIGestureRecognizer) -> Bool {
            guard surface.along == .upDown, let pan = recognizer as? UIPanGestureRecognizer else { return true }
            let speed = pan.velocity(in: pan.view)
            return abs(speed.y) > abs(speed.x)
        }

        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
            other is UIPanGestureRecognizer && !(other is UIScreenEdgePanGestureRecognizer)
        }
    }
}
