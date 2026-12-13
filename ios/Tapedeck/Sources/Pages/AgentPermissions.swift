import SwiftUI
import TapeDeckKit

/// Agent permissions, as on the Mac's Privacy page (`player/ui/src/view/settings.rs`): five switches and "Undo
/// downloads". Each change saves one key at once. An account that isn't the owner sees them read-only.
struct AgentPermissions: View {
    @Environment(Session.self) private var session
    /// The Mac's `is_owner`: signed in with a password, not an agent token.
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
        let glyph: Character
        let title: String
        let line: String
        let which: Permission
        var id: String { which.key }
    }

    /// The five permission rows: icon, title, line.
    private static let rows = [
        Row(glyph: LibraryIcon.musicNotes, title: "Read the library", line: "Agents can list downloaded songs", which: .library),
        Row(glyph: SettingsIcon.sparkle, title: "Read the Genius feed", line: "Agents can see your home shelves", which: .feed),
        Row(glyph: Icon.heart.rawValue, title: "Read likes", line: "Agents can see liked songs and top artists", which: .likes),
        Row(glyph: Icon.download.rawValue, title: "Start downloads", line: "Downloads an agent starts are labelled", which: .download),
        Row(glyph: SettingsIcon.listChecks, title: "See download jobs", line: "Agents can read the Activity list", which: .jobs),
    ]

    var body: some View {
        SettingsSection(title: "Agent permissions", line: "Applies to every agent that connects with the agent token.") {
            if let perms {
                SettingsBox {
                    ForEach(Self.rows) { row in
                        SettingsRow(glyph: row.glyph, title: row.title, line: row.line) {
                            Toggle(row.title, isOn: Binding(get: { perms.get(row.which) }, set: { set(row.which, $0) }))
                                .labelsHidden()
                                .toggleStyle(Tog())
                                .accessibilityIdentifier("permission-\(row.which.key)")
                        }
                        SettingsRule()
                    }
                    SettingsRow(glyph: LibraryIcon.undo, title: "Undo downloads", line: "Which jobs an agent may undo") {
                        Seg(labels: UndoScope.allCases.map(\.label),
                            // A value this app doesn't know shows as Off, as on the Mac.
                            chosen: UndoScope.allCases.firstIndex(where: { $0.rawValue == perms.undo }) ?? 0,
                            pick: { setUndo(UndoScope.allCases[$0]) })
                            .accessibilityIdentifier("permission-undo")
                    }
                }
                .disabled(!owner)
            } else if let error {
                SettingsBox {
                    SettingsRow(glyph: Icon.warning.rawValue, title: "Couldn't load the permissions", line: error)
                }
            } else {
                // The skeleton brings the page's inset; this section has it already.
                LibrarySkeleton().padding(.leading, -Th.pageInset390)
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
