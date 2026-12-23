import SwiftUI
import TapeDeckKit

/// Agent permissions, as on the Mac's Privacy page (`player/ui/src/view/settings.rs`): five switches and "Undo
/// downloads". Each change saves one key at once. An account that isn't the owner sees them read-only.
struct AgentPermissions: View {
    @Environment(Session.self) private var session
    /// The server's owner is signed in. The server refuses these changes from everybody else, admins too.
    let owner: Bool
    /// Changes when the page reloads.
    var reload = 0
    /// Demo mode: the permissions to show. Changes stay on screen and go nowhere.
    var demo: Permissions? = nil
    /// Says why a change did not stick.
    var notify: (String) -> Void = { _ in }

    @State private var perms: Permissions?
    @State private var error: String?
    /// Counts saves, so an older save's answer never overwrites a newer change.
    @State private var saves = 0

    private struct Row: Identifiable {
        let symbol: String
        let title: String
        let line: String
        let which: Permission
        var id: String { which.key }
    }

    /// The five permission rows: symbol, title, line.
    private static let rows = [
        Row(symbol: "music.note.list", title: "Read the library", line: "Agents can list downloaded songs", which: .library),
        Row(symbol: "sparkles", title: "Read your home shelves", line: "Agents can see what Home recommends and your top artists", which: .feed),
        Row(symbol: "heart.fill", title: "Read likes", line: "Agents can see liked songs", which: .likes),
        Row(symbol: "arrow.down.circle.fill", title: "Start downloads", line: "Downloads an agent starts are labelled", which: .download),
        Row(symbol: "list.bullet.rectangle", title: "See download jobs", line: "Agents can read the Activity list", which: .jobs),
    ]

    var body: some View {
        SettingsSection(title: "Agent permissions", line: "Applies to every AI agent connected to this Tapedeck.") {
            if let perms {
                SettingsBox {
                    ForEach(Self.rows) { row in
                        SettingsRow(symbol: row.symbol, title: row.title, line: row.line) {
                            Toggle(row.title, isOn: Binding(get: { perms.get(row.which) }, set: { set(row.which, $0) }))
                                .labelsHidden()
                                .tint(DS.accent)
                                .accessibilityIdentifier("permission-\(row.which.key)")
                        }
                        SettingsRule()
                    }
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 12) {
                            SettingsTile(symbol: "arrow.uturn.backward")
                            VStack(alignment: .leading, spacing: 1) {
                                Text("Undo downloads").font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text)
                                Text("Which downloads an agent may undo").font(DS.caption).foregroundStyle(DS.text2)
                            }
                        }
                        Picker("Undo downloads", selection: Binding(
                            // A value this app doesn't know shows as Off, as on the Mac.
                            get: { UndoScope(rawValue: perms.undo) ?? .off },
                            set: { setUndo($0) })) {
                            ForEach(UndoScope.allCases, id: \.self) { Text($0.label).tag($0) }
                        }
                        .pickerStyle(.segmented)
                        .accessibilityIdentifier("permission-undo")
                    }
                    .padding(.vertical, 10)
                    .padding(.horizontal, DS.inset)
                }
                .disabled(!owner)
            } else if let error {
                SettingsBox {
                    SettingsRow(symbol: "exclamationmark.triangle.fill", title: "Couldn't load the permissions", line: error)
                }
            } else {
                LoadingDots()
            }
        }
        .task(id: reload) { await load() }
    }

    private func load() async {
        if let demo {
            if perms == nil { perms = demo }
            return
        }
        guard let client = session.client else { return }
        let before = saves
        do {
            let answer = try await client.permissions()
            // A change made while this was on its way wins.
            if before == saves { perms = answer }
            error = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            if perms == nil { self.error = errorWords(error) }
        }
    }

    private func set(_ which: Permission, _ on: Bool) {
        guard owner, var p = perms, p.get(which) != on else { return }
        let before = p
        Haptic.selection()
        p.set(which, on)
        perms = p
        save(before) { try await $0.setPermission(which, on) }
    }

    private func setUndo(_ scope: UndoScope) {
        guard owner, var p = perms, p.undo != scope.rawValue else { return }
        let before = p
        p.undo = scope.rawValue
        perms = p
        save(before) { try await $0.setUndo(scope) }
    }

    /// Send one change. The switch has moved already; the server's answer is what stays. When the change fails,
    /// the switch goes back to `before`, then to what the server has.
    private func save(_ before: Permissions, _ change: @escaping (Client) async throws -> Permissions) {
        guard demo == nil, let client = session.client else { return }
        saves += 1
        let mine = saves
        Task {
            do {
                let answer = try await change(client)
                if mine == saves { perms = answer }
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                notify("Not changed: \(errorWords(error))")
                if mine == saves {
                    perms = before
                    await load()
                }
            }
        }
    }
}
