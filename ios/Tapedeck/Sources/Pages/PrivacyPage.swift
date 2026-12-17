import SwiftUI
import TapeDeckKit

/// Privacy: what AI agents can see and do, and what is hidden from them. A copy of the Mac app's
/// `player/ui/src/view/settings.rs` with its two columns one under the other. The agent permissions are the shared
/// `AgentPermissions`; an account that isn't the owner sees them read-only.
struct PrivacyPage: View {
    @Environment(Session.self) private var session
    @Environment(Router.self) private var router
    /// Owner scope: privacy changes are offered.
    @State private var owner = true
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
                    ProfileUI.PageHead(title: "Privacy", sub: owner
                        ? "Control your data, YouTube personalization, and what AI agents can see and do."
                        : "Control your data, and see what AI agents can access.") { EmptyView() }
                    if let notice {
                        ProfileUI.Notice(message: notice).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s16)
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        yourDataSection
                        if let ps = privacySettings {
                            youtubePersonalizationSection(ps)
                        }
                        if let st = proxyStatus, let configured = st.proxyConfigured {
                            networkProxySection(configured: configured, url: st.proxyUrl)
                        }
                        AgentPermissions(owner: owner, reload: reloads, demo: demoPermissions) { notice = $0 }
                        SettingsSection(title: "Hidden from agents", line: "Agents never see these in your library, feed, likes, taste or jobs.") {
                            ruleRows
                        }
                        .id("rules")
                    }
                    .padding(.horizontal, Th.pageInset390)
                    Color.clear.frame(height: max(0, Th.s24 - Th.sectionGap))
                }
            }
            .refreshable {
                reloads += 1
                await load()
            }
            .onChange(of: rules == nil) { _, _ in scrollForScreenshot(proxy) }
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
        let isAdmin = privacySettings != nil
        let resetTitle = isAdmin ? "Reset taste & YouTube ID" : "Reset taste"
        let resetLine = isAdmin
            ? "Clears history, dislikes, picks and anonymous YouTube ID; keeps library"
            : "Clears history, dislikes and picks; keeps library and playlists"
        let resetLabel = isAdmin ? "Reset taste & ID" : "Reset taste"
        return SettingsSection(title: "Your data", line: "Everything lives locally in SQLite. Export or erase in zero seconds.") {
            SettingsBox {
                SettingsRow(glyph: Icon.download.rawValue, title: "Export my data", line: "Instant JSON copy of your history, likes, playlists and rules") {
                    Button(action: exportData) {
                        Text(exporting ? "Exporting…" : "Export JSON").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill())
                    .disabled(!owner || exporting)
                    .accessibilityIdentifier("privacy-export-data")
                }
                SettingsRule()
                SettingsRow(glyph: ProfileIcon.trash.rawValue, title: "Clear listening history", line: "Wipes plays immediately; keeps downloaded files and playlists") {
                    Button(action: clearHistory) {
                        Text(clearConfirm ? "Tap again to clear" : "Clear history").style(Th.buttonSm, Th.danger)
                    }
                    .buttonStyle(SmallPill(kind: .ghost))
                    .disabled(!owner)
                    .accessibilityIdentifier("privacy-clear-history")
                }
                SettingsRule()
                SettingsRow(glyph: LibraryIcon.undo, title: resetTitle, line: resetLine) {
                    Button(action: resetTaste) {
                        Text(resetConfirm ? "Tap again to reset" : resetLabel).style(Th.buttonSm, Th.danger)
                    }
                    .buttonStyle(SmallPill(kind: .ghost))
                    .disabled(!owner)
                    .accessibilityIdentifier("privacy-reset-taste")
                }
            }
        }
    }

    private func youtubePersonalizationSection(_ ps: PrivacySettings) -> some View {
        let reporting = Binding<Bool>(
            get: { privacySettings?.visitorReporting ?? true },
            set: { next in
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
            title: "YouTube Music personalization",
            line: "Turn off to stop reporting plays; toggling off keeps your ID until you reset it."
        ) {
            SettingsBox {
                SettingsRow(
                    glyph: Icon.radio.rawValue,
                    title: "Anonymous YouTube shelves",
                    line: ps.visitorReporting
                        ? "On · public plays tune one anonymous visitor ID (no Google account)"
                        : "Off · local-only Genius, nothing reported to YouTube"
                ) {
                    Toggle("Anonymous YouTube shelves", isOn: reporting)
                        .labelsHidden()
                        .toggleStyle(Tog())
                        .disabled(!owner)
                        .accessibilityIdentifier("privacy-visitor-toggle")
                }
                SettingsRule()
                SettingsRow(
                    glyph: SettingsIcon.shieldCheck,
                    title: "Anonymous YouTube ID",
                    line: ps.hasVisitorId ? "Saved locally on server" : "None saved"
                ) {
                    Button(action: resetVisitorId) {
                        Text(ps.hasVisitorId ? "Reset YouTube ID" : "No ID saved").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill())
                    .disabled(!owner || !ps.hasVisitorId)
                    .accessibilityIdentifier("privacy-visitor-reset")
                }
            }
        }
    }

    private func networkProxySection(configured: Bool, url: String?) -> some View {
        SettingsSection(title: "Network & proxy") {
            SettingsBox {
                SettingsRow(
                    glyph: SettingsIcon.link,
                    title: "Outbound proxy",
                    line: configured ? (url ?? "Proxy active") : "Direct (uses Proton VPN or system VPN automatically)"
                ) {
                    Button { router.account = .system } label: {
                        Text("Configure").style(Th.buttonSm)
                    }
                    .buttonStyle(SmallPill())
                    .accessibilityIdentifier("privacy-configure-proxy")
                }
            }
        }
    }

    // MARK: hidden from agents

    @ViewBuilder private var ruleRows: some View {
        if let rules, rules.isEmpty {
            SettingsBox {
                ProfileUI.SetRow(icon: .shieldCheck, title: "Nothing hidden", line: "Agents see your whole library.") { EmptyView() }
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
                    ProfileUI.SetRow(icon: .eyeSlash, title: "Only the owner can see these", line: "Agents can't read the rules, by design.") { EmptyView() }
                case .other(let why):
                    ProfileUI.SetRow(icon: .warning, title: "Couldn't load the rules", line: why) { EmptyView() }
                }
            }
        } else {
            ProfileUI.SkeletonRows(count: 3)
        }
    }

    private func ruleRow(_ rule: PrivateRule) -> some View {
        let (icon, kind, line): (ProfileIcon, String, String) = switch rule.kind {
        case "artist": (.user, "Artist", "Every song by this artist")
        case "album": (.disc, "Album", "Every song on this album")
        default: (.note, "Song", "This song")
        }
        return ProfileUI.SetRow(icon: icon, title: rule.title, line: line) {
            HStack(spacing: Th.s8 - (Th.minTap - Th.icon) / 2) {
                ProfileUI.ToneChip(label: kind)
                Button { remove(rule) } label: {
                    ProfileUI.Ico(.close, size: Th.icon, color: Th.text2)
                        .frame(width: Th.minTap, height: Th.minTap)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!owner)
                .opacity(owner ? 1 : Th.disabled)
                .accessibilityLabel("Stop hiding \(rule.title)")
                .accessibilityIdentifier("rule-remove-\(rule.id)")
            }
            .padding(.trailing, -(Th.minTap - Th.icon) / 2)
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
            rules = ProfileDemo.rules(from: feed)
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            owner = try await client.whoami().scope == "owner"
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
                notice = "Export failed: \(errorWords(error))"
            }
        }
    }

    private func clearHistory() {
        if !clearConfirm {
            clearConfirm = true
            return
        }
        clearConfirm = false
        change("History not cleared") { client in
            try await client.removeHistory(id: nil)
            notice = "Listening history cleared."
        }
    }

    private func resetTaste() {
        if !resetConfirm {
            resetConfirm = true
            return
        }
        resetConfirm = false
        change("Reset failed") { client in
            let res = try await client.resetTaste()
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

    /// The page already shows the change. If the server refuses it, show what the server has and say why.
    private func change(_ failed: String, _ call: @escaping (Client) async throws -> Void) {
        guard !demo, let client = session.client else { return }
        Task {
            do {
                notice = nil
                try await call(client)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                notice = "\(failed): \(errorWords(error))"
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
