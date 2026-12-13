import SwiftUI
import TapeDeckKit

/// Privacy: what AI agents can see and do, and what is hidden from them. A copy of the Mac app's
/// `player/ui/src/view/settings.rs` with its two columns one under the other. Agent permissions change one key at a
/// time; an account that isn't the owner sees them read-only.
struct PrivacyPage: View {
    @Environment(Session.self) private var session
    /// Owner scope: privacy changes are offered.
    @State private var owner = true
    @State private var perms: Permissions?
    @State private var permsError: String?
    @State private var rules: [PrivateRule]?
    @State private var rulesError: RulesError?
    @State private var notice: String?

    private enum RulesError {
        /// 403: privacy rules belong to the owner account.
        case ownerOnly
        case other(String)
    }

    /// The five agent permission rows: icon, title, line.
    private static let permissions: [(icon: ProfileIcon, title: String, line: String, which: Permission)] = [
        (.musicNotes, "Read the library", "Agents can list downloaded songs", .library),
        (.sparkle, "Read the Genius feed", "Agents can see your home shelves", .feed),
        (.heart, "Read likes", "Agents can see liked songs and top artists", .likes),
        (.download, "Start downloads", "Downloads an agent starts are labelled", .download),
        (.listChecks, "See download jobs", "Agents can read the Activity list", .jobs),
    ]
    /// "Undo downloads": the three-way control's labels and values.
    private static let undo: [(label: String, value: String)] = [("Off", "off"), ("Its own", "own"), ("All", "all")]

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
                        ProfileUI.Sect(title: "Agent permissions", line: "Applies to every agent that connects with the agent token.") {
                            permissionRows
                        }
                        ProfileUI.Sect(title: "Hidden from agents", line: "Agents never see these in your library, feed, likes, taste or jobs.") {
                            ruleRows
                        }
                        .id("rules")
                    }
                    .padding(.horizontal, Th.pageInset390)
                    Color.clear.frame(height: Th.capsuleClearance390)
                }
            }
            .refreshable { await load() }
            .onChange(of: rules == nil) { _, _ in scrollForScreenshot(proxy) }
        }
        .task { await load() }
    }

    // MARK: agent permissions

    @ViewBuilder private var permissionRows: some View {
        if let perms {
            ProfileUI.Box {
                ForEach(Self.permissions, id: \.which) { row in
                    let on = perms.get(row.which)
                    ProfileUI.SetRow(icon: row.icon, title: row.title, line: row.line) {
                        ProfileUI.Switch(on: on, label: row.title, action: owner ? { set(row.which, !on) } : nil)
                            .accessibilityIdentifier("permission-\(row.which.rawValue)")
                    }
                    ProfileUI.Rule()
                }
                undoRow(perms)
            }
        } else if let permsError {
            ProfileUI.Box {
                ProfileUI.SetRow(icon: .warning, title: "Couldn't load the permissions", line: permsError) { EmptyView() }
            }
        } else {
            ProfileUI.SkeletonRows(count: Self.permissions.count + 1)
        }
    }

    /// "Undo downloads" with its three-way control. On the Mac the control is beside the words; a phone is too
    /// narrow for both, so it goes under them.
    private func undoRow(_ perms: Permissions) -> some View {
        let chosen = Self.undo.firstIndex { $0.value == perms.undo } ?? 0
        return VStack(alignment: .leading, spacing: 0) {
            ProfileUI.SetRow(icon: .undo, title: "Undo downloads", line: "Which jobs an agent may undo") { EmptyView() }
            ProfileUI.Segmented(options: Self.undo.map(\.label), chosen: chosen, pick: owner ? { setUndo(Self.undo[$0].value) } : nil)
                .accessibilityIdentifier("permission-undo")
                .padding(.leading, Th.settingsPadX + Th.settingsIconW + Th.s14)
                .padding(.bottom, Th.s14)
        }
    }

    // MARK: hidden from agents

    @ViewBuilder private var ruleRows: some View {
        if let rules, rules.isEmpty {
            ProfileUI.Box {
                ProfileUI.SetRow(icon: .shieldCheck, title: "Nothing hidden", line: "Agents see your whole library.") { EmptyView() }
            }
        } else if let rules {
            ProfileUI.Box {
                ForEach(Array(rules.enumerated()), id: \.element.id) { k, rule in
                    if k > 0 { ProfileUI.Rule() }
                    ruleRow(rule)
                }
            }
        } else if let rulesError {
            ProfileUI.Box {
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

    private func load() async {
        #if DEBUG
        if let feed = session.demoFeed {
            struct Status: Decodable { let permissions: Permissions }
            perms = ProfileDemo.fixture("status_public.json", as: Status.self)?.permissions ?? Permissions()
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
        } catch {}   // the two lists below say what went wrong
        do {
            perms = try await client.permissions()
            permsError = nil
        } catch {
            perms = nil
            permsError = ProfileUI.words(error)
        }
        do {
            rules = try await client.privateRules()
            rulesError = nil
        } catch ClientError.status(403) {
            rules = nil
            rulesError = .ownerOnly
        } catch {
            rules = nil
            rulesError = .other(ProfileUI.words(error))
        }
    }

    private func set(_ which: Permission, _ on: Bool) {
        perms?.set(which, on)
        change("Not changed") { self.perms = try await $0.setPermission(which, on) }
    }

    private func setUndo(_ value: String) {
        perms?.undo = value
        change("Not changed") { self.perms = try await $0.setUndo(value) }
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
                notice = "\(failed): \(ProfileUI.words(error))"
                await load()
            }
        }
    }

    /// Debug builds: `-TapedeckScrollTo rules` shows the lower half of the page, for CI's screenshots.
    private func scrollForScreenshot(_ proxy: ScrollViewProxy) {
        #if DEBUG
        guard let target = ProfileDemo.argument("-TapedeckScrollTo") else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            proxy.scrollTo(target, anchor: .top)
        }
        #endif
    }
}
