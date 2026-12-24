import SwiftUI
import TapeDeckKit

/// System, as the Mac app's page (`player/ui/src/view/system.rs`) in one column: Server (address, version, the
/// signed-in account with Sign out), Audiobooks and podcasts, Library (songs, Navidrome, rules), YouTube audio (reachable chip with Check now,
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
    @State private var signOutConfirm = false
    @State private var clearProxyConfirm = false
    @AppStorage(SearchSettings.includeVideoSongs) private var includeVideoSongs = false

    var body: some View {
        GeometryReader { geo in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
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
                        LoadingDots()
                    }
                }
            }
            .defaultScrollAnchor(startAnchor)
            .refreshable { await load() }
        }
        .background(DS.bg)
        .libraryToast($toast)
        .confirmationDialog("Sign out of Tapedeck?", isPresented: $signOutConfirm, titleVisibility: .visible) {
            Button("Sign out", role: .destructive) { Task { await session.signOut() } }
        } message: {
            Text("You can sign back in with your username and password.")
        }
        .confirmationDialog("Remove the proxy?", isPresented: $clearProxyConfirm, titleVisibility: .visible) {
            Button("Remove proxy", role: .destructive) { clearProxy() }
        } message: {
            Text("Tapedeck goes back to connecting directly, or through the server's VPN.")
        }
        .task { await load() }
        .accessibilityIdentifier("system-page")
    }

    private func sections(_ s: Status) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsSection(title: "Server", line: "Tapedeck plays from this server. It keeps your music, history and recommendations.") { server(s) }
            SettingsSection(title: "Account") { account }
            BooksSection(reload: loads) { toast = $0 }
            SettingsSection(title: "Music library") { library(s) }
            SettingsSection(title: "Audio source", line: "Songs you haven't downloaded stream from YouTube through your server. To update the downloader, update Tapedeck on the server.") { youtube(s) }
            if proxyInfo != nil || s.proxyConfigured != nil {
                SettingsSection(title: "Proxy and VPN", line: "Changes apply straight away, with no restart. HTTP, HTTPS and SOCKS5 proxies work. If the server already uses a VPN, leave this blank.") {
                    proxySection(s)
                }
            }
            SettingsSection(title: "Search", line: "Include user-uploaded tracks, live versions and unreleased songs from YouTube Music videos in search results.") { searchSettings }
            SettingsSection(title: "Recommendations", line: "The home feed rebuilds after 3 new plays, or every 30 minutes.") { recommendations(s) }
            AgentPermissions(owner: who?.role == "owner", reload: loads, demo: demo ? s.permissions : nil) { toast = $0 }
        }
        .padding(.horizontal, DS.inset)
        .padding(.top, 8)
        .padding(.bottom, 24)
    }

    private func server(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(symbol: "link", title: "Address", line: address)
            SettingsRule()
            SettingsRow(symbol: "opticaldisc.fill", title: "Version") { SettingsValue(s.version) }
        }
    }

    private var account: some View {
        SettingsBox {
            SettingsRow(symbol: "person.crop.circle.fill", title: "Signed in as",
                        line: who.map { "\(SystemText.capitalize($0.role)) access" }) {
                SettingsValue(who.map { $0.username ?? $0.account } ?? "…")
            }
            SettingsRule(inset: DS.inset)
            SettingsAction(title: "Sign out", kind: .destructive) { signOutConfirm = true }
                .accessibilityIdentifier("system-sign-out")
        }
    }

    private func library(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(symbol: "music.note.list", title: "Downloaded songs") { SettingsValue(SystemText.count(s.downloads)) }
            SettingsRule()
            SettingsRow(symbol: "arrow.triangle.2.circlepath", title: "Library sync", line: "Keeps your music app up to date after each download") {
                SettingsStatus(text: s.navidrome ? "Connected" : "Not connected", tone: s.navidrome ? .good : .bad)
            }
            SettingsRule()
            SettingsRow(symbol: "eye.slash.fill", title: "Hidden from agents") { SettingsValue(SystemText.count(s.privateRules)) }
        }
    }

    private func youtube(_ s: Status) -> some View {
        let reach = SystemText.reach(s.youtube, now: now)
        // Before the jobs load (or when they can't), the status says how many wait.
        let queue = counts ?? QueueCounts(running: 0, queued: s.queue)
        return SettingsBox {
            SettingsRow(symbol: "dot.radiowaves.left.and.right", title: "Can reach YouTube", line: reach.line) {
                switch reach.state {
                case .reachable: SettingsStatus(text: "Reachable", tone: .good)
                case .blocked: SettingsStatus(text: "Blocked", tone: .bad)
                case .notChecked: SettingsStatus(text: "Not checked")
                }
            }
            SettingsRule(inset: DS.inset)
            SettingsAction(title: checking ? "Checking…" : "Check now", busy: checking, action: check)
                .disabled(checking)
                .accessibilityIdentifier("system-check-now")
            SettingsRule()
            SettingsRow(symbol: "arrow.down.circle.fill", title: "Downloader") { SettingsValue(s.ytDlp ?? "—") }
            SettingsRule()
            SettingsRow(symbol: "list.number", title: "Download queue") { SettingsValue(queue.line) }
        }
    }

    private func proxySection(_ s: Status) -> some View {
        let configured = proxyInfo?.configured ?? s.proxyConfigured ?? false
        return SettingsBox {
            SettingsRow(symbol: "network", title: "Outbound proxy", line: configured ? (proxyInfo?.url ?? s.proxyUrl ?? "Proxy active") : nil) {
                SettingsStatus(text: configured ? "On" : "Direct", tone: configured ? .good : .quiet)
            }
            SettingsRule(inset: DS.inset)
            TextField("", text: $proxyInput, prompt: Text("Proxy address").foregroundStyle(DS.text3))
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
                .font(DS.font(17, .regular, relativeTo: .body))
                .foregroundStyle(DS.text)
                .padding(.horizontal, DS.inset)
                .frame(minHeight: SettingsMetrics.row)
                .accessibilityIdentifier("system-proxy-input")
            SettingsRule(inset: DS.inset)
            SettingsAction(title: proxyBusy ? "Testing…" : "Test connection", busy: proxyBusy, action: testProxy)
                .disabled(proxyBusy)
                .accessibilityIdentifier("system-proxy-test")
            SettingsRule(inset: DS.inset)
            SettingsAction(title: "Save", action: saveProxy)
                .disabled(proxyBusy)
                .accessibilityIdentifier("system-proxy-save")
            if configured {
                SettingsRule(inset: DS.inset)
                SettingsAction(title: "Remove proxy", kind: .destructive) { clearProxyConfirm = true }
                    .disabled(proxyBusy)
                    .accessibilityIdentifier("system-proxy-clear")
            }
            if let note = proxyNote {
                SettingsRule(inset: DS.inset)
                Text(note.text).font(DS.caption).foregroundStyle(note.ok ? DS.accent : DS.danger)
                    .padding(.horizontal, DS.inset).padding(.vertical, 10)
            }
        }
    }

    private var searchSettings: some View {
        SettingsBox {
            SettingsRow(symbol: "play.rectangle.fill", title: "Include video songs", line: "Show YouTube Music video uploads alongside official songs") {
                Toggle("Include video songs", isOn: $includeVideoSongs)
                    .labelsHidden()
                    .tint(DS.accent)
                    .onChange(of: includeVideoSongs) { _, _ in Haptic.selection() }
                    .accessibilityIdentifier("system-include-video-songs")
            }
        }
    }

    private func recommendations(_ s: Status) -> some View {
        SettingsBox {
            SettingsRow(symbol: "sparkles", title: "Home feed") { SettingsValue(SystemText.feedAge(s.feedAge)) }
            SettingsRule(inset: DS.inset)
            SettingsAction(title: refreshing ? "Refreshing…" : "Refresh now", busy: refreshing, action: refresh)
                .disabled(refreshing)
                .accessibilityIdentifier("system-refresh-feed")
            SettingsRule()
            SettingsRow(symbol: "clock.arrow.circlepath", title: "Plays recorded") { SettingsValue(SystemText.count(s.events)) }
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
