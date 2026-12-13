import SwiftUI
import TapeDeckKit

/// Privacy: what AI agents can see and do, and what is hidden from them. A copy of the Mac app's
/// `player/ui/src/view/settings.rs` with its two columns one under the other. The agent permissions are the shared
/// `AgentPermissions`; an account that isn't the owner sees them read-only.
struct PrivacyPage: View {
    @Environment(Session.self) private var session
    /// Owner scope: privacy changes are offered.
    @State private var owner = true
    /// Counts pulls to refresh: the agent permissions read the server again on each.
    @State private var reloads = 0
    @State private var rules: [PrivateRule]?
    @State private var rulesError: RulesError?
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
                        ? "What AI agents can see and do. Only the owner account can change this."
                        : "What AI agents can see and do. Only the owner can change this.") { EmptyView() }
                    if let notice {
                        ProfileUI.Notice(message: notice).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s16)
                    }
                    VStack(alignment: .leading, spacing: 0) {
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
        .task { await load() }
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
                try await call(client)
                notice = nil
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
