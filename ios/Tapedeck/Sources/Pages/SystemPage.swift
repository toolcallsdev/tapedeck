import SwiftUI
import TapeDeckKit

/// System, as the Mac app's page (`player/ui/src/view/system.rs`) in one column: Server (address, version, the
/// signed-in account with Sign out), Library (songs, Navidrome, rules), YouTube audio (reachable chip with Check now,
/// yt-dlp, the download queue) and Genius (feed age with Refresh, listening events). The agent permissions of the
/// Mac's Privacy page follow.
struct SystemPage: View {
    @Environment(Session.self) private var session
    @State private var status: Status?
    @State private var who: WhoAmI?
    @State private var counts: QueueCounts?
    @State private var error: String?
    @State private var checking = false
    @State private var refreshing = false
    @State private var loads = 0
    @State private var now = Date().timeIntervalSince1970
    @State private var toast = ToastState()

    var body: some View {
        GeometryReader { geo in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    head
                    if let status {
                        sections(status)
                    } else if let error {
                        Failure(message: error) {
                            self.error = nil
                            Task { await load() }
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: geo.size.height * 0.7)
                    } else {
                        SettingsSkeleton(rows: Th.skelRows).padding(.horizontal, Th.pageInset390)
                    }
                }
            }
            .defaultScrollAnchor(startAnchor)
            .refreshable { await load() }
        }
        .toast($toast)
        .task { await load() }
        .accessibilityIdentifier("system-page")
    }

    /// `.hd`: the page title with its line beside it, or under it when the two don't fit.
    private var head: some View {
        let name = Text("System").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
        let sub = Text("Your tapedeck server").style(Th.bodySm, Th.text3).lineLimit(1)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: Th.s12) {
                name.fixedSize()
                sub.fixedSize()
                Spacer(minLength: 0)
            }
            VStack(alignment: .leading, spacing: Th.s4) {
                name
                sub
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.top, Th.titleTop390)
        .padding(.bottom, Th.titleGap390)
        .padding(.horizontal, Th.pageInset390)
    }

    private func sections(_ s: Status) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsSection(title: "Server") { server(s) }
            SettingsSection(title: "Library") { library(s) }
            SettingsSection(title: "YouTube audio") { youtube(s) }
            SettingsSection(title: "Genius") { genius(s) }
            AgentPermissions(owner: who?.scope == "owner", reload: loads, demo: demo ? s.permissions : nil) { toast.show($0) }
            Color.clear.frame(height: max(0, Th.capsuleClearance390 - Th.sectionGap))
        }
        .padding(.horizontal, Th.pageInset390)
    }

    private func server(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(glyph: SettingsIcon.link, title: "Address") {
                Text(address).style(Th.monoBody, Th.text2).lineLimit(2)
            }
            SettingsRule()
            SettingsRow(glyph: Icon.vinyl.rawValue, title: "Version", line: "tapedeck") { SettingsValue(s.version) }
            SettingsRule()
            SettingsRow(glyph: SettingsIcon.userCircle, title: "Signed in as", line: who.map { "\(SystemText.capitalize($0.scope)) scope" }) {
                HStack(spacing: Th.s6) {
                    SettingsValue(who.map { $0.username ?? $0.account } ?? "…")
                    Button {
                        Task { await session.signOut() }
                    } label: {
                        Text("Sign out").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill(kind: .ghost))
                    .accessibilityIdentifier("system-sign-out")
                }
            }
        }
    }

    private func library(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(glyph: SettingsIcon.musicNotes, title: "Downloaded songs") { SettingsValue(SystemText.count(s.downloads)) }
            SettingsRule()
            SettingsRow(glyph: Icon.disc.rawValue, title: "Navidrome", line: "Rescans after each download and undo") {
                if s.navidrome {
                    Chip(icon: .check, label: "Connected", ink: Th.accent, fill: Th.accent.opacity(Th.chipAlpha))
                } else {
                    Chip(icon: .warning, label: "Not connected", ink: Th.danger, fill: Th.danger.opacity(Th.chipAlpha))
                }
            }
            SettingsRule()
            SettingsRow(glyph: SettingsIcon.shieldCheck, title: "Private rules") { SettingsValue(SystemText.count(s.privateRules)) }
        }
    }

    private func youtube(_ s: Status) -> some View {
        let reach = SystemText.reach(s.youtube, now: now)
        // Before the jobs load (or when they can't), the status says how many wait.
        let queue = counts ?? QueueCounts(running: 0, queued: s.queue)
        return SettingsBox {
            SettingsRow(glyph: Icon.radio.rawValue, title: "Reachable from this server", line: reach.line) {
                HStack(spacing: Th.s6) {
                    switch reach.state {
                    case .reachable: Chip(icon: .check, label: "Reachable", ink: Th.accent, fill: Th.accent.opacity(Th.chipAlpha))
                    case .blocked: Chip(icon: .warning, label: "Blocked", ink: Th.danger, fill: Th.danger.opacity(Th.chipAlpha))
                    case .notChecked: Chip(icon: nil, label: "Not checked", ink: Th.text2, fill: Th.fill2)
                    }
                    Button(action: check) {
                        Text(checking ? "Checking…" : "Check now").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill())
                    .disabled(checking)
                    .accessibilityIdentifier("system-check-now")
                }
            }
            SettingsRule()
            SettingsRow(glyph: Icon.download.rawValue, title: "yt-dlp", line: "Keep it current with uv tool upgrade tapedeck") {
                SettingsValue(s.ytDlp ?? "—")
            }
            SettingsRule()
            SettingsRow(glyph: SettingsIcon.listChecks, title: "Download queue") { SettingsValue(queue.line) }
        }
    }

    private func genius(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(glyph: SettingsIcon.sparkle, title: "Home feed", line: "Rebuilds after 3 new plays, or every 30 min") {
                HStack(spacing: Th.s6) {
                    SettingsValue(SystemText.feedAge(s.feedAge))
                    Button(action: refresh) {
                        Text("Refresh").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill())
                    .disabled(refreshing)
                    .accessibilityIdentifier("system-refresh-feed")
                }
            }
            SettingsRule()
            SettingsRow(glyph: SettingsIcon.clockBack, title: "Listening events") { SettingsValue(SystemText.count(s.events)) }
        }
    }

    // MARK: data

    /// Demo mode (`-TapedeckDemo`, debug builds): no server, the Mac app's recorded answers.
    private var demo: Bool { session.demoFeed != nil }

    /// Where the page starts. `-TapedeckBottom` (debug builds) starts it at the end, for a look at the permissions.
    private var startAnchor: UnitPoint {
        #if DEBUG
        if DebugLaunch.has("-TapedeckBottom") { return .bottom }
        #endif
        return .top
    }

    /// The address as it was typed at sign-in.
    private var address: String {
        #if DEBUG
        if demo { return SystemDemo.address }
        #endif
        let typed = session.lastAddress
        if !typed.isEmpty { return typed }
        let base = session.client?.base.absoluteString ?? ""
        return base.hasSuffix("/") ? String(base.dropLast()) : base
    }

    private func load() async {
        now = Date().timeIntervalSince1970
        loads += 1
        #if DEBUG
        if demo {
            status = SystemDemo.status()
            who = SystemDemo.who()
            counts = SystemDemo.counts()
            if status == nil { error = "The demo's recorded answers are missing." }
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            status = try await client.status()
            error = nil
        } catch ClientError.unauthorized {
            session.signedOut()
            return
        } catch {
            // What is on screen stays when a reload fails; the reason shows for a moment.
            if status == nil { self.error = errorWords(error) } else { toast.show(errorWords(error)) }
            return
        }
        who = try? await client.whoami()
        counts = try? await client.queueCounts()
    }

    private func check() {
        guard !checking else { return }
        checking = true
        Task {
            defer { checking = false }
            if demo {
                status?.youtube = YoutubeReach(youtube: true, detail: "ok")
                return
            }
            guard let client = session.client else { return }
            do {
                status?.youtube = try await client.checkStream()
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                toast.show("Check failed: \(errorWords(error))")
            }
        }
    }

    /// Rebuild the home feed now, then read its new age.
    private func refresh() {
        guard !refreshing else { return }
        refreshing = true
        Task {
            defer { refreshing = false }
            if demo {
                status?.feedAge = 0
                return
            }
            guard let client = session.client else { return }
            do {
                _ = try await client.feed(refresh: true)
            } catch ClientError.unauthorized {
                session.signedOut()
                return
            } catch {
                toast.show("Refresh failed: \(errorWords(error))")
                return
            }
            if let s = try? await client.status() {
                status = s
                now = Date().timeIntervalSince1970
            }
        }
    }
}

/// An error in words a person can read.
func errorWords(_ error: any Error) -> String {
    (error as? ClientError)?.errorDescription ?? error.localizedDescription
}

// MARK: settings parts (`player/ui/src/view/settings.rs`)

/// `.sect`: section title (17 / 600), an optional line under it, then the body 12 pt below.
struct SettingsSection<Content: View>: View {
    let title: String
    var line: String? = nil
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).style(Th.section).accessibilityAddTraits(.isHeader)
            if let line {
                Text(line).style(Th.secondary, Th.text3).padding(.top, Th.sectLineGap)
            }
            content().padding(.top, Th.s12)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.bottom, Th.sectionGap)
    }
}

/// `.box`: `fill-1` with a `line` border. Put a `SettingsRule` between its rows.
struct SettingsBox<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) { content() }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rBox))
            .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}

/// The 1 pt rule between the rows of a box.
struct SettingsRule: View {
    var body: some View {
        Th.line.frame(height: Th.lineW).frame(maxWidth: .infinity)
    }
}

/// `.set`: 56 pt minimum, the icon (18, in a 20 pt column), the title and an optional line, the control on the
/// right. On a phone the control goes under the words when the title and the control don't fit side by side.
struct SettingsRow<Control: View>: View {
    let glyph: Character
    let title: String
    var line: String? = nil
    @ViewBuilder let control: () -> Control

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: Th.s14) {
                icon
                words(beside: true)
                control().fixedSize()
            }
            VStack(alignment: .leading, spacing: Th.s6) {
                HStack(alignment: .center, spacing: Th.s14) {
                    icon
                    words(beside: false)
                }
                control().padding(.leading, Th.settingsIconW + Th.s14)
            }
        }
        .padding(.vertical, Th.settingsPadY)
        .padding(.horizontal, Th.settingsPadX)
        .frame(maxWidth: .infinity, minHeight: Th.settingsRow, alignment: .leading)
    }

    private var icon: some View {
        CodeGlyph(code: glyph, size: Th.icon, color: Th.text2).frame(width: Th.settingsIconW)
    }

    /// The title and its line. Beside a control the title stays on one line and decides whether the row fits; the
    /// line wraps in the room that is left (its own width doesn't count).
    @ViewBuilder private func words(beside: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if beside {
                Text(title).style(Th.title).lineLimit(1).fixedSize()
                if let line {
                    Text(line).style(Th.secondary, Th.text3).lineLimit(4)
                        .frame(idealWidth: 0, maxWidth: .infinity, alignment: .leading)
                }
            } else {
                Text(title).style(Th.title)
                if let line {
                    Text(line).style(Th.secondary, Th.text3).lineLimit(4)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension SettingsRow where Control == EmptyView {
    /// A row with nothing on the right.
    init(glyph: Character, title: String, line: String? = nil) {
        self.init(glyph: glyph, title: title, line: line) { EmptyView() }
    }
}

/// A value on the right of a settings row (13.5, `text-2`).
struct SettingsValue: View {
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text).style(Th.bodySm, Th.text2).lineLimit(1)
    }
}

/// The small pill button (`.btn.sm`): 28 pt high on `fill-2`, or no fill with a `line-2` border (ghost). `fill-3`
/// while pressed, 40% when it can't be pressed. The tap target is 44 pt high; the layout keeps the 28.
struct SmallPill: ButtonStyle {
    enum Kind { case secondary, ghost }
    var kind = Kind.secondary
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, Th.pillPadSm)
            .frame(minHeight: Th.buttonSmH)
            .background(fill(configuration.isPressed), in: Capsule())
            .overlay(Capsule().strokeBorder(kind == .ghost ? Th.line2 : Color.clear, lineWidth: Th.lineW))
            .opacity(enabled ? 1 : Th.disabled)
            .padding(.vertical, (Th.minTap - Th.buttonSmH) / 2)
            .contentShape(Rectangle())
            .padding(.vertical, -(Th.minTap - Th.buttonSmH) / 2)
    }

    private func fill(_ pressed: Bool) -> Color {
        if pressed { return Th.fill3 }
        return kind == .secondary ? Th.fill2 : Color.clear
    }
}

/// Loading: rows of blocks that pulse 1 → 0.6 → 1 (the Mac's `skeleton_rows`).
struct SettingsSkeleton: View {
    let rows: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var low = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(0..<rows, id: \.self) { k in
                HStack(spacing: Th.s12) {
                    Skel(w: Th.coverRow390, h: Th.coverRow390, r: Th.rCoverSm)
                    VStack(alignment: .leading, spacing: Th.s6) {
                        Skel(w: Th.skelLine1 - CGFloat(k % 3) * Th.skelLineStep, h: Th.skelLine1H)
                        Skel(w: Th.skelLine2, h: Th.skelLine2H)
                    }
                }
                .frame(height: Th.quickRow390)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .opacity(low ? Th.skeletonLow : 1)
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: Th.motionSkeleton).repeatForever(autoreverses: true)) { low = true }
        }
        .accessibilityElement()
        .accessibilityLabel("Loading")
    }
}

// MARK: toast

/// One line that shows for a moment above the capsule (the Mac's toast): why a change did not stick.
struct ToastState: Equatable {
    private(set) var text: String?
    /// Changes with every toast, so a second one restarts the clock.
    private(set) var shown = 0

    mutating func show(_ text: String) {
        self.text = text
        shown += 1
    }

    mutating func clear() { text = nil }
}

private struct ToastHost: ViewModifier {
    @Binding var state: ToastState

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let text = state.text {
                    Text(text).style(Th.bodySm)
                        .padding(.horizontal, Th.toastPadL)
                        .padding(.vertical, Th.s8)
                        .frame(minHeight: Th.toastH)
                        .background(Th.solid2, in: RoundedRectangle(cornerRadius: Th.rBox))
                        .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line2, lineWidth: Th.lineW))
                        .shadow(color: Th.shadowToast, radius: Th.shadowToastBlur / 2, y: Th.shadowToastY)
                        .padding(.horizontal, Th.pageInset390)
                        .padding(.bottom, Th.capsuleBottom390 + Th.capsuleH390 + Th.s12)
                        .transition(.opacity.combined(with: .offset(y: Th.toastRise)))
                        .accessibilityIdentifier("toast")
                }
            }
            .animation(.easeOut(duration: Th.motionToastIn), value: state.shown)
            .onChange(of: state.shown) {
                if let text = state.text { AccessibilityNotification.Announcement(text).post() }
            }
            .task(id: state.shown) {
                guard state.text != nil else { return }
                try? await Task.sleep(for: .seconds(Th.motionToastStay))
                guard !Task.isCancelled else { return }
                withAnimation(.easeIn(duration: Th.motionToastOut)) { state.clear() }
            }
    }
}

extension View {
    /// Shows `state`'s line at the bottom for 2.4 s.
    func toast(_ state: Binding<ToastState>) -> some View {
        modifier(ToastHost(state: state))
    }
}
