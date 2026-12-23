import SwiftUI
import TapeDeckKit

/// Privacy: what AI agents can see and do, and what is hidden from them. A copy of the Mac app's
/// `player/ui/src/view/settings.rs` with its two columns one under the other. The agent permissions are the shared
/// `AgentPermissions`; an account that isn't the owner sees them read-only.
struct PrivacyPage: View {
    @Environment(Session.self) private var session
    @Environment(Router.self) private var router
    /// Owner scope (any person, not an agent): changes to one's own data are offered.
    @State private var owner = true
    /// The server's owner, who alone changes what agents may do.
    @State private var serverOwner = false
    /// Counts pulls to refresh: the agent permissions read the server again on each.
    @State private var reloads = 0
    @State private var rules: [PrivateRule]?
    @State private var rulesError: RulesError?
    @State private var privacySettings: PrivacySettings?
    @State private var proxyStatus: Status?
    @State private var clearConfirm = false
    @State private var resetConfirm = false
    @State private var exporting = false
    @State private var exportURL: URL?
    @State private var notice: String?

    private enum RulesError {
        /// 403: privacy rules belong to the owner account.
        case ownerOnly
        case other(String)
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if let notice {
                        ProfileUI.Notice(message: notice).padding(.bottom, DS.inset)
                    }
                    yourDataSection
                    eraseSection
                    if let ps = privacySettings {
                        youtubePersonalizationSection(ps)
                    }
                    if let st = proxyStatus, let configured = st.proxyConfigured {
                        networkProxySection(configured: configured, url: st.proxyUrl)
                    }
                    AgentPermissions(owner: serverOwner, reload: reloads, demo: demoPermissions) { notice = $0 }
                    SettingsSection(title: "Hidden from agents", line: "Agents never see these in your library, home shelves, likes, taste or downloads.") {
                        ruleRows
                    }
                    .id("rules")
                }
                .padding(.horizontal, DS.inset)
                .padding(.top, 8)
                .padding(.bottom, 24)
            }
            .refreshable {
                reloads += 1
                await load()
            }
            .onChange(of: rules == nil) { _, _ in scrollForScreenshot(proxy) }
        }
        .background(DS.bg)
        .confirmationDialog("Clear your listening history?", isPresented: $clearConfirm, titleVisibility: .visible) {
            Button("Clear history", role: .destructive) { clearHistory() }
        } message: {
            Text("Your plays are wiped right away. Downloaded files and playlists stay.")
        }
        .confirmationDialog(privacySettings != nil ? "Reset taste and YouTube ID?" : "Reset your taste?",
                            isPresented: $resetConfirm, titleVisibility: .visible) {
            Button(privacySettings != nil ? "Reset taste and ID" : "Reset taste", role: .destructive) { resetTaste() }
        } message: {
            Text("Recommendations start over. Your library and playlists stay.")
        }
        .sheet(isPresented: Binding(get: { exportURL != nil }, set: {
            if !$0 {
                if let url = exportURL { try? FileManager.default.removeItem(at: url) }
                exportURL = nil
            }
        })) {
            if let url = exportURL {
                ExportShareSheet(url: url)
            }
        }
        .task { await load() }
    }

    // MARK: your data, YouTube visitor & proxy status

    private var yourDataSection: some View {
        SettingsSection(title: "Your data", line: "Your history, likes, playlists and rules are kept on your own server. A copy is one tap away.") {
            SettingsBox {
                SettingsAction(symbol: "square.and.arrow.up", title: exporting ? "Preparing your copy…" : "Export my data", kind: .plain,
                               busy: exporting, action: exportData)
                    .disabled(!owner || exporting)
                    .accessibilityIdentifier("privacy-export-data")
            }
        }
    }

    private var eraseSection: some View {
        let isAdmin = privacySettings != nil
        return SettingsSection(
            title: "Erase",
            line: isAdmin
                ? "Resetting clears your history, dislikes, picks and anonymous YouTube ID. Your library stays."
                : "Resetting clears your history, dislikes and picks. Your library and playlists stay."
        ) {
            SettingsBox {
                SettingsAction(title: "Clear listening history", kind: .destructive) { clearConfirm = true }
                    .disabled(!owner)
                    .accessibilityIdentifier("privacy-clear-history")
                SettingsRule(inset: DS.inset)
                SettingsAction(title: isAdmin ? "Reset taste and YouTube ID" : "Reset taste", kind: .destructive) { resetConfirm = true }
                    .disabled(!owner)
                    .accessibilityIdentifier("privacy-reset-taste")
            }
        }
    }

    private func youtubePersonalizationSection(_ ps: PrivacySettings) -> some View {
        let reporting = Binding<Bool>(
            get: { privacySettings?.visitorReporting ?? true },
            set: { next in
                Haptic.selection()
                let previous = privacySettings?.visitorReporting ?? true
                privacySettings?.visitorReporting = next
                change("Not saved") { client in
                    do {
                        let updated = try await client.setVisitorReporting(next)
                        privacySettings = updated
                    } catch {
                        privacySettings?.visitorReporting = previous
                        throw error
                    }
                }
            }
        )
        return SettingsSection(
            title: "YouTube Music",
            line: ps.visitorReporting
                ? "Your plays shape the recommendations through an anonymous ID, with no Google account. Turn it off to stop sharing plays; the ID stays until you reset it."
                : "Recommendations come only from your own listening. Nothing is shared with YouTube."
        ) {
            SettingsBox {
                SettingsRow(symbol: "waveform", title: "Personalised recommendations") {
                    Toggle("Personalised recommendations", isOn: reporting)
                        .labelsHidden()
                        .tint(DS.accent)
                        .disabled(!owner)
                        .accessibilityIdentifier("privacy-visitor-toggle")
                }
                SettingsRule()
                SettingsAction(symbol: "person.fill.questionmark", title: ps.hasVisitorId ? "Reset anonymous ID" : "No anonymous ID saved",
                               kind: ps.hasVisitorId ? .accent : .plain, action: resetVisitorId)
                    .disabled(!owner || !ps.hasVisitorId)
                    .accessibilityIdentifier("privacy-visitor-reset")
            }
        }
    }

    private func networkProxySection(configured: Bool, url: String?) -> some View {
        SettingsSection(title: "Network") {
            SettingsBox {
                SettingsRow(
                    symbol: "network",
                    title: "Outbound proxy",
                    line: configured ? (url ?? "Proxy active") : "Direct. A VPN on the server is used automatically."
                ) {
                    Button { router.account = .system } label: {
                        Text("Configure").font(DS.link).foregroundStyle(DS.accent)
                            .frame(minHeight: DS.minTap).contentShape(Rectangle())
                    }
                    .buttonStyle(PressScale())
                    .accessibilityIdentifier("privacy-configure-proxy")
                }
            }
        }
    }

    // MARK: hidden from agents

    @ViewBuilder private var ruleRows: some View {
        if let rules, rules.isEmpty {
            SettingsBox {
                SettingsRow(symbol: "checkmark.shield.fill", title: "Nothing hidden", line: "Agents can see your whole library.")
            }
        } else if let rules {
            SettingsBox {
                ForEach(Array(rules.enumerated()), id: \.element.id) { k, rule in
                    if k > 0 { SettingsRule() }
                    ruleRow(rule)
                }
            }
        } else if let rulesError {
            SettingsBox {
                switch rulesError {
                case .ownerOnly:
                    SettingsRow(symbol: "eye.slash.fill", title: "Only the owner can see these", line: "Agents can't read the rules, by design.")
                case .other(let why):
                    SettingsRow(symbol: "exclamationmark.triangle.fill", title: "Couldn't load the rules", line: why)
                }
            }
        } else {
            LoadingDots()
        }
    }

    private func ruleRow(_ rule: PrivateRule) -> some View {
        let (symbol, line): (String, String) = switch rule.kind {
        case "artist": ("person.fill", "Artist · every song by them")
        case "album": ("opticaldisc.fill", "Album · every song on it")
        default: ("music.note", "Song")
        }
        return SettingsRow(symbol: symbol, title: rule.title, line: line) {
            Button { remove(rule) } label: {
                Image(systemName: "xmark.circle.fill").font(.system(size: 22)).foregroundStyle(DS.text3)
                    .frame(width: DS.minTap, height: DS.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressScale())
            .padding(.trailing, -12)
            .disabled(!owner)
            .opacity(owner ? 1 : 0.4)
            .accessibilityLabel("Stop hiding \(rule.title)")
            .accessibilityIdentifier("rule-remove-\(rule.id)")
        }
    }

    // MARK: the server

    private var demo: Bool {
        #if DEBUG
        return session.demoFeed != nil
        #else
        return false
        #endif
    }

    /// Demo mode: the recorded permissions. Changes stay on screen and go nowhere.
    private var demoPermissions: Permissions? {
        #if DEBUG
        if demo { return SystemDemo.status()?.permissions ?? Permissions() }
        #endif
        return nil
    }

    private func load() async {
        #if DEBUG
        if let feed = session.demoFeed {
            serverOwner = true
            rules = ProfileDemo.rules(from: feed)
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            let who = try await client.whoami()
            owner = who.scope == "owner"
            serverOwner = who.role == "owner"
        } catch ClientError.unauthorized {
            session.signedOut()
            return
        } catch {}   // the two sections below say what went wrong
        do {
            rules = try await client.privateRules()
            rulesError = nil
        } catch ClientError.status(403) {
            rules = nil
            rulesError = .ownerOnly
        } catch {
            rules = nil
            rulesError = .other(errorWords(error))
        }
        do {
            privacySettings = try await client.privacySettings()
        } catch ClientError.unauthorized {
            session.signedOut()
            return
        } catch ClientError.status(403) {
            privacySettings = nil
        } catch {}
        do {
            proxyStatus = try await client.status()
        } catch ClientError.unauthorized {
            session.signedOut()
            return
        } catch {}
    }

    private func exportData() {
        guard owner, !exporting, !demo, let client = session.client else { return }
        exporting = true
        Task {
            defer { exporting = false }
            do {
                let (filename, data) = try await client.exportData()
                let safeName = (filename as NSString).lastPathComponent
                let name = (safeName.isEmpty || safeName == "." || safeName == "..") ? "tapedeck-export.json" : safeName
                let url = FileManager.default.temporaryDirectory.appendingPathComponent(name)
                try data.write(to: url, options: [.atomic, .completeFileProtection])
                exportURL = url
                notice = nil
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                notice = (error as? ClientError)?.needsUpdate(to: "export your data") ?? "Export failed: \(errorWords(error))"
            }
        }
    }

    private func clearHistory() {
        change("History not cleared") { client in
            try await client.removeHistory(id: nil)
            session.playsCleared()
            notice = "Listening history cleared."
        }
    }

    private func resetTaste() {
        change("Reset failed", needs: "reset your taste") { client in
            let res = try await client.resetTaste()
            session.playsCleared()
            if res.visitorReset { privacySettings?.hasVisitorId = false }
            notice = "Taste reset (\(res.removed) items removed; library & playlists kept)."
        }
    }

    private func resetVisitorId() {
        change("Reset failed") { client in
            privacySettings = try await client.resetVisitorId()
            notice = "Anonymous YouTube ID wiped."
        }
    }

    private func remove(_ rule: PrivateRule) {
        withAnimation { rules = rules?.filter { $0.id != rule.id } }
        change("Rule not removed") { try await $0.removePrivateRule(id: rule.id) }
    }

    /// The page already shows the change. If the server refuses it, show what the server has and say why. `needs`: what an
    /// older server can't do yet.
    private func change(_ failed: String, needs: String? = nil, _ call: @escaping (Client) async throws -> Void) {
        guard !demo, let client = session.client else { return }
        Task {
            do {
                notice = nil
                try await call(client)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                notice = needs.flatMap { (error as? ClientError)?.needsUpdate(to: $0) } ?? "\(failed): \(errorWords(error))"
                await load()
            }
        }
    }

    /// Debug builds: `-TapedeckScrollTo rules` shows the lower half of the page, for CI's screenshots.
    private func scrollForScreenshot(_ proxy: ScrollViewProxy) {
        #if DEBUG
        guard let target = DebugLaunch.value("-TapedeckScrollTo") else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            proxy.scrollTo(target, anchor: .top)
        }
        #endif
    }
}

private struct ExportShareSheet: UIViewControllerRepresentable {
    let url: URL

    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: [url], applicationActivities: nil)
    }

    func updateUIViewController(_ vc: UIActivityViewController, context: Context) {}
}
