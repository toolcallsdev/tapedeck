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
        Row(glyph: SettingsIcon.musicNotes, title: "Read the library", line: "Agents can list downloaded songs", which: .library),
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
                    SettingsRow(glyph: SettingsIcon.undo, title: "Undo downloads", line: "Which jobs an agent may undo") {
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
                SettingsSkeleton(rows: Self.rows.count + 1)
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
        p.set(which, on)
        perms = p
        save { try await $0.setPermission(which, on) }
    }

    private func setUndo(_ scope: UndoScope) {
        guard owner, var p = perms, p.undo != scope.rawValue else { return }
        p.undo = scope.rawValue
        perms = p
        save { try await $0.setUndo(scope) }
    }

    /// Send one change. The switch has moved already; the server's answer is what stays.
    private func save(_ change: @escaping (Client) async throws -> Permissions) {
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
                // Show what the server has, and why the change did not stick.
                notify("Not changed: \(errorWords(error))")
                if mine == saves { await load() }
            }
        }
    }
}

/// A button that draws its label and nothing else.
struct BareButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label }
}

/// 36 × 22 switch (`.tog`): accent track and white knob when on, `fill-3` when off, 40% when it is read-only.
/// The tap target is 44 pt; the layout keeps the 36 × 22.
struct Tog: ToggleStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let padX = (Th.minTap - Th.toggleW) / 2, padY = (Th.minTap - Th.toggleH) / 2
        return Button {
            configuration.isOn.toggle()
        } label: {
            Capsule().fill(configuration.isOn ? Th.accent : Th.fill3)
                .frame(width: Th.toggleW, height: Th.toggleH)
                .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                    Circle().fill(configuration.isOn ? Th.knobOn : Th.text)
                        .frame(width: Th.toggleKnob, height: Th.toggleKnob)
                        .padding((Th.toggleH - Th.toggleKnob) / 2)
                }
                .opacity(enabled ? 1 : Th.disabled)
                .padding(.horizontal, padX).padding(.vertical, padY)
                .contentShape(Rectangle())
                .padding(.horizontal, -padX).padding(.vertical, -padY)
        }
        .buttonStyle(BareButton())
        .animation(.easeOut(duration: Th.motionToastOut), value: configuration.isOn)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
        }
    }
}

/// Segmented control (`.seg`): a `fill-1` box with the chosen option on `fill-3`. Each option's tap target is 44 pt
/// high; the layout keeps the box's own height.
struct Seg: View {
    let labels: [String]
    let chosen: Int
    let pick: (Int) -> Void

    var body: some View {
        let reach = (Th.minTap - Th.buttonSmH) / 2
        return HStack(spacing: 0) {
            ForEach(Array(labels.enumerated()), id: \.offset) { i, label in
                Button {
                    pick(i)
                } label: {
                    Text(label).style(Th.buttonSm, i == chosen ? Th.text : Th.text2).lineLimit(1)
                        .padding(.vertical, Th.segmentPadY)
                        .padding(.horizontal, Th.s12)
                        .background(i == chosen ? Th.fill3 : Color.clear, in: RoundedRectangle(cornerRadius: Th.rSegment))
                        .padding(.vertical, reach)
                        .contentShape(Rectangle())
                        .padding(.vertical, -reach)
                }
                .buttonStyle(BareButton())
                .accessibilityAddTraits(i == chosen ? .isSelected : [])
            }
        }
        .padding(Th.s2)
        .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rIconButton))
        .overlay(RoundedRectangle(cornerRadius: Th.rIconButton).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}
