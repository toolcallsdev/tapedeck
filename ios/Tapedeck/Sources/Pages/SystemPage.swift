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
    @State private var proxyInfo: ProxyInfo?
    @State private var proxyInput = ""
    @State private var proxyBusy = false
    @State private var proxyNote: (ok: Bool, text: String)?
    @State private var loads = 0
    @State private var now = Date().timeIntervalSince1970
    /// Why a check or a change failed: one line that shows for a moment (the Mac's toast).
    @State private var toast: String?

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
                        LibrarySkeleton()
                    }
                }
            }
            .defaultScrollAnchor(startAnchor)
            .refreshable { await load() }
        }
        .libraryToast($toast)
        .task { await load() }
        .accessibilityIdentifier("system-page")
    }

    /// `.hd`: the page title with its line 4 pt under it, as on Privacy and Downloads.
    private var head: some View {
        VStack(alignment: .leading, spacing: Th.s4) {
            Text("System").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
            Text("Your tapedeck server").style(Th.bodySm, Th.text3).fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, Th.titleTop390)
        .padding(.bottom, Th.titleGap390)
        .padding(.horizontal, Th.pageInset390)
    }

    private func sections(_ s: Status) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsSection(title: "Server") { server(s) }
            SettingsSection(title: "Library") { library(s) }
            SettingsSection(title: "YouTube audio") { youtube(s) }
            if proxyInfo != nil || s.proxyConfigured != nil {
                SettingsSection(title: "Proxy & VPN", line: "Applies live with no restart. Supports HTTP, HTTPS, and SOCKS5.") {
                    proxySection(s)
                }
            }
            SettingsSection(title: "Genius") { genius(s) }
            AgentPermissions(owner: who?.scope == "owner", reload: loads, demo: demo ? s.permissions : nil) { toast = $0 }
            Color.clear.frame(height: max(0, Th.s24 - Th.sectionGap))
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
                    // The Profile page's pill ("Edit profile"): 32 pt high in a 44 pt tap target that doesn't make
                    // the row taller.
                    ProfileUI.PillButton(label: "Sign out") { Task { await session.signOut() } }
                        .padding(.vertical, -(Th.minTap - Th.buttonH) / 2)
                        .accessibilityIdentifier("system-sign-out")
                }
            }
        }
    }

    private func library(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(glyph: LibraryIcon.musicNotes, title: "Downloaded songs") { SettingsValue(SystemText.count(s.downloads)) }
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

    private func proxySection(_ s: Status) -> some View {
        let configured = proxyInfo?.configured ?? s.proxyConfigured ?? false
        let line = configured
            ? (proxyInfo?.url ?? s.proxyUrl ?? "Proxy active")
            : "Using Proton VPN or another VPN on the server? Tapedeck routes through it automatically — leave Proxy blank."
        return SettingsBox {
            SettingsRow(glyph: SettingsIcon.shieldCheck, title: "Outbound proxy", line: line) {
                if configured {
                    Chip(icon: .check, label: "Proxy active", ink: Th.accent, fill: Th.accent.opacity(Th.chipAlpha))
                } else {
                    Chip(icon: nil, label: "Direct / VPN", ink: Th.text2, fill: Th.fill2)
                }
            }
            SettingsRule()
            VStack(alignment: .leading, spacing: Th.s8) {
                TextField("socks5://127.0.0.1:1080 or http://host:8080", text: $proxyInput)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .font(.system(size: Th.monoBody.size, design: .monospaced))
                    .foregroundStyle(Th.text)
                    .padding(.horizontal, Th.s12)
                    .padding(.vertical, Th.s8)
                    .background(Th.fill2, in: RoundedRectangle(cornerRadius: Th.rSegment))
                    .accessibilityIdentifier("system-proxy-input")
                HStack(spacing: Th.s8) {
                    Button(action: testProxy) {
                        Text(proxyBusy ? "Testing…" : "Test").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill())
                    .disabled(proxyBusy)
                    .accessibilityIdentifier("system-proxy-test")
                    Button(action: saveProxy) {
                        Text("Save").style(Th.buttonSm, Th.accent)
                    }
                    .buttonStyle(SmallPill())
                    .disabled(proxyBusy)
                    .accessibilityIdentifier("system-proxy-save")
                    if configured {
                        Button(action: clearProxy) {
                            Text("Clear").style(Th.buttonSm, Th.text2)
                        }
                        .buttonStyle(SmallPill(kind: .ghost))
                        .disabled(proxyBusy)
                        .accessibilityIdentifier("system-proxy-clear")
                    }
                }
                if let note = proxyNote {
                    Text(note.text).style(Th.secondary, note.ok ? Th.accent : Th.danger)
                }
            }
            .padding(.vertical, Th.settingsPadY)
            .padding(.horizontal, Th.settingsPadX)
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
            SettingsRow(glyph: LibraryIcon.clockBack, title: "Listening events") { SettingsValue(SystemText.count(s.events)) }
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
            if status == nil { self.error = errorWords(error) } else { toast = errorWords(error) }
            return
        }
        // A reload that fails keeps the last answer: the owner's switches don't go read-only.
        if let answer = try? await client.whoami() { who = answer }
        if let answer = try? await client.queueCounts() { counts = answer }
        if let answer = try? await client.proxyStatus() {
            proxyInfo = answer
            if !proxyBusy { proxyInput = answer.url ?? "" }
        }
    }

    private func testProxy() {
        guard !proxyBusy, !demo, let client = session.client else { return }
        proxyBusy = true
        proxyNote = nil
        let raw = proxyInput.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidate: String? = raw.isEmpty ? nil : raw
        Task {
            defer { proxyBusy = false }
            do {
                let res = try await client.testProxy(candidate)
                proxyNote = (res.ok, res.detail)
                toast = res.detail
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                let msg = errorWords(error)
                proxyNote = (false, msg)
                toast = "Proxy test failed: \(msg)"
            }
        }
    }

    private func saveProxy() {
        guard !proxyBusy, !demo, let client = session.client else { return }
        proxyBusy = true
        proxyNote = nil
        let raw = proxyInput.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidate: String? = raw.isEmpty ? nil : raw
        Task {
            defer { proxyBusy = false }
            do {
                let saved = try await client.setProxy(candidate)
                proxyInfo = saved
                proxyInput = saved.url ?? ""
                status?.proxyConfigured = saved.configured
                status?.proxyUrl = saved.url
                let msg = saved.configured ? "Proxy saved and applied live" : "Proxy cleared — using direct / system VPN"
                proxyNote = (true, msg)
                toast = msg
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                let msg = errorWords(error)
                proxyNote = (false, msg)
                toast = "Proxy not saved: \(msg)"
            }
        }
    }

    private func clearProxy() {
        proxyInput = ""
        saveProxy()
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
                toast = "Check failed: \(errorWords(error))"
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
                toast = errorWords(error)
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
