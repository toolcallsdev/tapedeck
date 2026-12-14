import SwiftUI
import TapeDeckKit

/// Shows the onboarding once, over the whole app, after a new account's first sign-in on this iPhone.
///
/// The Mac app runs it after its first-run setup has made the account. The iPhone signs in to an account that
/// exists, so it asks the server: an account with nothing to build a feed from (no plays, no follows, no picks:
/// the feed's `cold_start`) is new. Like the Mac's `onboarded.v1` file, the mark is written as the onboarding
/// opens, so quitting half way doesn't bring it back.
struct OnboardingGate: ViewModifier {
    @Environment(Session.self) private var session
    @State private var model: OnboardingModel?
    /// Changes when picks were saved, so the pages under the onboarding load again.
    @State private var generation = 0

    func body(content: Content) -> some View {
        content
            .id(generation)
            .accessibilityHidden(model != nil)
            .overlay {
                if let model {
                    OnboardingView(model: model) { close(model) }
                        .transition(.opacity)
                }
            }
            .animation(.easeOut(duration: Th.motionPaneOpen), value: model == nil)
            .task(id: session.account) { await check() }
    }

    private func check() async {
        #if DEBUG
        // `-TapedeckOnboard Taste` or `Done`: that step, for a look (the Mac's `TAPEDECK_ONBOARD=<n>`).
        if let name = DebugLaunch.value("-TapedeckOnboard") {
            model = OnboardingModel(step: name == "Done" ? .done : .taste, session: session)
            return
        }
        if session.demoFeed != nil { return }
        #endif
        guard model == nil, let client = session.client, let account = session.account else { return }
        let key = Self.key(server: client.base, account: account)
        guard !UserDefaults.standard.bool(forKey: key) else { return }
        // No answer (offline, signed out): ask again at the next launch.
        guard let feed = try? await client.feed(), !Task.isCancelled else { return }
        UserDefaults.standard.set(true, forKey: key)
        if feed.coldStart { model = OnboardingModel(step: .taste, session: session) }
    }

    /// "Open Tapedeck": show Discover, built from the picks when some were saved.
    private func close(_ finished: OnboardingModel) {
        if finished.seeded { generation += 1 }
        model = nil
    }

    /// One mark for each account on each server.
    static func key(server: URL, account: String) -> String {
        "onboarded.v1|\(server.absoluteString)|\(account)"
    }
}

/// The onboarding's steps, over the whole screen (`onboarding_view` in `player/ui/src/view/onboarding.rs`).
struct OnboardingView: View {
    let model: OnboardingModel
    let finish: () -> Void

    var body: some View {
        ZStack {
            Th.base.ignoresSafeArea()
            Th.window().ignoresSafeArea()
            switch model.step {
            case .taste: TasteStep(model: model)
            case .done: DoneStep(model: model, finish: finish)
            }
        }
        .task { await model.start() }
        .accessibilityIdentifier("onboarding")
    }
}

// MARK: shared parts (`player/ui/src/onboard.rs`)

/// A title whose marked parts are in the accent colour ("What do you **listen** to?").
struct AccentTitle: View {
    let parts: [(text: String, accent: Bool)]
    let type: Th.TypeStyle

    init(_ parts: [(String, Bool)], _ type: Th.TypeStyle) {
        self.parts = parts.map { (text: $0.0, accent: $0.1) }
        self.type = type
    }

    var body: some View {
        parts.reduce(Text("")) { line, part in
            Text("\(line)\(Text(part.text).foregroundStyle(part.accent ? Th.accent : Th.text))")
        }
        .font(Th.font(type))
        .lineSpacing(max(0, type.line - type.size * 1.2))
        .accessibilityAddTraits(.isHeader)
    }
}

/// The white button of a step (Continue, Open Tapedeck): a `text` pill, moving toward `base` while pressed.
/// The Mac draws it 40 pt high; here it is the 44 pt tap target.
struct OnboardPrimary: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, Th.pillPadLg)
            .frame(maxWidth: .infinity, minHeight: max(Th.buttonLgH, Th.minTap))
            .background(Th.text, in: Capsule())
            .overlay(Th.base.opacity(configuration.isPressed ? Th.pressedMix : 0), in: Capsule())
            .opacity(enabled ? 1 : Th.disabled)
    }
}

/// A quiet text button ("Skip for now"): `text-2`, `text` while pressed.
struct OnboardQuiet: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(configuration.isPressed ? Th.text : Th.text2)
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// The progress capsules under the button: done, current (wide, accent) and to come, then "1 of 2".
struct OnboardDots: View {
    let step: OnboardStep

    var body: some View {
        let steps = OnboardStep.allCases
        HStack(spacing: Th.s12) {
            HStack(spacing: Th.dotGap) {
                ForEach(steps, id: \.self) { s in
                    Capsule()
                        .fill(s == step ? Th.accent : (s.index < step.index ? Th.text3 : Th.fill3))
                        .frame(width: s == step ? Th.dotCurrentW : Th.dot, height: Th.dot)
                }
            }
            Text("\(step.index + 1) of \(steps.count)").style(Th.caption, Th.text2)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Step \(step.index + 1) of \(steps.count)")
    }
}

/// The bottom of a step: the white button and the dots, on `solid` with a rule above (the Mac's left pane).
struct OnboardFooter: View {
    let label: String
    let step: OnboardStep
    let action: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Button(action: action) {
                Text(label).style(Th.button, Th.inverse)
            }
            .buttonStyle(OnboardPrimary())
            .accessibilityIdentifier("onboarding-continue")
            OnboardDots(step: step).padding(.top, Th.dotsPadY).padding(.bottom, Th.s12)
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.top, Th.s12)
        .frame(maxWidth: .infinity)
        .background(Th.solid)
        .overlay(alignment: .top) { Th.line.frame(height: Th.lineW) }
    }
}

/// Children in rows that wrap, like the Mac's wrapping row of pick chips.
struct WrapRows: Layout {
    var spacing: CGFloat = Th.s8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil }
        let rows = arrange(subviews, width: width ?? .greatestFiniteMagnitude)
        return CGSize(width: width ?? rows.width, height: rows.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let rows = arrange(subviews, width: bounds.width)
        for (i, origin) in rows.origins.enumerated() {
            // A child wider than the row gets the row's width, and shortens its own text.
            subviews[i].place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y),
                              proposal: ProposedViewSize(width: min(rows.widths[i], bounds.width), height: nil))
        }
    }

    private func arrange(_ subviews: Subviews, width: CGFloat) -> (origins: [CGPoint], widths: [CGFloat], width: CGFloat, height: CGFloat) {
        var x: CGFloat = 0, y: CGFloat = 0, rowHeight: CGFloat = 0, widest: CGFloat = 0
        var origins: [CGPoint] = [], widths: [CGFloat] = []
        for child in subviews {
            let size = child.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            origins.append(CGPoint(x: x, y: y))
            widths.append(size.width)
            x += min(size.width, width) + spacing
            rowHeight = max(rowHeight, size.height)
            widest = max(widest, x - spacing)
        }
        return (origins, widths, widest, y + rowHeight)
    }
}
