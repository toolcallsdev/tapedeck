import Observation
import SwiftUI
import TapeDeckKit

/// What the signed-in person left out of their taste profile, and the artists and genres they don't want recommended.
/// One for the whole app, so a song's menu on any page knows what it already says. A change shows at once and goes
/// back when the server refuses it.
@MainActor @Observable
final class TasteStore {
    static let shared = TasteStore()

    /// A toast with an Undo button, for a tap that changes what is recommended.
    struct Undo: Equatable, Identifiable {
        let id = UUID()
        let text: String
        let run: @MainActor () -> Void
        static func == (a: Undo, b: Undo) -> Bool { a.id == b.id }
    }

    private(set) var exclusions: [TasteExclusion]?
    private(set) var blocks: [TasteBlockItem]? {
        didSet { blockedArtists = Set((blocks ?? []).filter { $0.kind == "artist" }.flatMap { [Self.key($0.label), Self.key($0.key)] }) }
    }
    /// The blocked artists' names as `key` writes them: Home asks for every item it draws.
    private var blockedArtists: Set<String> = []
    private(set) var failure: String?
    var undo: Undo?

    @ObservationIgnored private var client: Client?
    @ObservationIgnored private var demo = false
    @ObservationIgnored private var onSignedOut: @MainActor () -> Void = {}
    /// Goes up with every change, so a list read before it can't undo it on screen.
    @ObservationIgnored private var changes = 0

    /// Whose lists these are. Another account, or no account, starts empty.
    func attach(_ session: Session) {
        let next = session.client
        onSignedOut = { [weak session] in session?.signedOut() }
        demo = session.demoFeed != nil
        guard next?.token != client?.token || next?.base != client?.base else { return }
        client = next
        exclusions = nil; blocks = nil; failure = nil; undo = nil
        changes += 1
    }

    func load() async {
        #if DEBUG
        if demo {
            if exclusions == nil { exclusions = AurralDemo.exclusions }
            if blocks == nil { blocks = AurralDemo.blocks }
            return
        }
        #endif
        guard let client else { return }
        let before = changes
        do {
            let out = try await client.tasteExclusions(), blocked = try await client.tasteBlocklist()
            guard before == changes, self.client?.token == client.token else { return }
            exclusions = out; blocks = blocked; failure = nil
        } catch ClientError.unauthorized {
            if self.client?.token == client.token { onSignedOut() }
        } catch {
            guard !Task.isCancelled, self.client?.token == client.token else { return }
            failure = libraryError(error).errorDescription
        }
    }

    // MARK: left out of the taste profile

    func isExcluded(_ kind: String, _ id: String) -> Bool {
        exclusions?.contains { $0.kind == kind && $0.targetId == id } == true
    }

    func setExcluded(_ on: Bool, _ kind: String, _ id: String, player: Player) {
        guard on != isExcluded(kind, id) else { return }
        let before = exclusions
        var list = (exclusions ?? []).filter { !($0.kind == kind && $0.targetId == id) }
        if on { list.insert(TasteExclusion(kind: kind, targetId: id), at: 0) }
        withAnimation(.easeOut(duration: 0.2)) { exclusions = list }
        player.showNotice(on ? "Left out of your taste profile" : "Back in your taste profile", seconds: 3)
        send(player) {
            if on { try await $0.addTasteExclusion(kind: kind, targetId: id) } else { try await $0.removeTasteExclusion(kind: kind, targetId: id) }
        } revert: { self.exclusions = before }
    }

    // MARK: not recommended

    private static func key(_ name: String) -> String {
        name.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil).trimmingCharacters(in: .whitespaces)
    }

    func isBlocked(artist name: String) -> Bool {
        !blockedArtists.isEmpty && blockedArtists.contains(Self.key(name))
    }

    /// One of a song's, album's or card's artists is blocked. Home drops it at once; the server leaves it out of the next feed.
    func hides(_ t: Track) -> Bool {
        !blockedArtists.isEmpty && (t.artists + (t.kind == .artist ? [t.title] : [])).contains { isBlocked(artist: $0) }
    }

    /// The artist goes by name: the server then finds them on every song, also one listed without an artist page.
    func block(artist name: String, player: Player) {
        guard !isBlocked(artist: name) else { return }
        let item = TasteBlockItem(kind: "artist", key: name, label: name)
        let before = blocks
        withAnimation(.easeOut(duration: 0.2)) { blocks = [item] + (blocks ?? []) }
        undo = Undo(text: "We won't recommend \(name)") { [weak self] in self?.unblock(item, player: player, says: "\(name) can be recommended again") }
        send(player) { try await $0.addTasteBlock(kind: "artist", key: name, label: name) } revert: { self.blocks = before; self.undo = nil }
    }

    func unblock(artist name: String, player: Player) {
        let key = Self.key(name)
        guard let item = blocks?.first(where: { $0.kind == "artist" && (Self.key($0.label) == key || Self.key($0.key) == key) }) else { return }
        unblock(item, player: player, says: "\(name) can be recommended again")
    }

    func unblock(_ item: TasteBlockItem, player: Player, says text: String? = nil) {
        let before = blocks
        withAnimation(.easeOut(duration: 0.2)) { blocks?.removeAll { $0.kind == item.kind && $0.key == item.key } }
        player.showNotice(text ?? "\(item.label) can be recommended again", seconds: 3)
        send(player) { try await $0.removeTasteBlock(kind: item.kind, key: item.key) } revert: { self.blocks = before }
    }

    // MARK: the server

    @ObservationIgnored private var last: Task<Void, Never>?

    /// One after the other, so Undo can't overtake the change it takes back. After a refusal the lists are read again:
    /// what was on screen before may hold a change made since.
    private func send(_ player: Player, _ call: @escaping (Client) async throws -> Void, revert: @escaping @MainActor () -> Void) {
        changes += 1
        guard !demo, let client else { return }
        let previous = last
        last = Task {
            await previous?.value
            guard self.client?.token == client.token else { return }
            do {
                try await call(client)
            } catch ClientError.unauthorized {
                if self.client?.token == client.token { onSignedOut() }
            } catch {
                guard self.client?.token == client.token else { return }
                withAnimation { revert() }
                player.showNotice("That wasn't saved. \(libraryError(error).errorDescription ?? "Try again.")", seconds: 4)
                await load()
            }
        }
    }
}

// MARK: menus

/// The taste lines of a song's "…" menu: leave the song out of the taste profile, and don't recommend its artist.
/// Nothing on a server that has neither.
struct TasteMenuItems: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track

    var body: some View {
        let taste = TasteStore.shared
        if track.kind == .song, let id = track.videoId, !id.isEmpty, session.has(.tasteExclusions) {
            let out = taste.isExcluded("track", id)
            Button(out ? "Include in taste profile" : "Exclude from taste profile", systemImage: out ? "waveform.badge.plus" : "waveform.slash") {
                Haptic.light()
                taste.setExcluded(!out, "track", id, player: player)
            }
        }
        if let name = track.leadArtist { ArtistBlockItem(name: name) }
    }
}

/// "Don't recommend artist", or the way back.
struct ArtistBlockItem: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let name: String

    var body: some View {
        if session.has(.tasteBlocklist), !name.isEmpty {
            let blocked = TasteStore.shared.isBlocked(artist: name)
            Button(blocked ? "Recommend artist again" : "Don't recommend artist", systemImage: blocked ? "arrow.uturn.backward" : "hand.raised") {
                Haptic.light()
                if blocked { TasteStore.shared.unblock(artist: name, player: player) } else { TasteStore.shared.block(artist: name, player: player) }
            }
        }
    }
}

/// The taste line of one of the person's own playlists. (Not offered on YouTube Music's: the plays this app reports don't
/// say which playlist they came from, so leaving one of those out would change nothing.)
struct PlaylistTasteItem: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let id: String

    var body: some View {
        if session.has(.tasteExclusions) {
            let out = TasteStore.shared.isExcluded("playlist", id)
            Button(out ? "Include in taste profile" : "Exclude from taste profile", systemImage: out ? "waveform.badge.plus" : "waveform.slash") {
                Haptic.light()
                TasteStore.shared.setExcluded(!out, "playlist", id, player: player)
            }
        }
    }
}

extension Track {
    /// The artist "Don't recommend artist" means: a song's or album's first one, or the artist itself.
    var leadArtist: String? {
        let name = kind == .artist ? title : artists.first ?? ""
        return kind == .playlist || name.isEmpty ? nil : name
    }
}

// MARK: the Undo toast

private struct TasteToast: ViewModifier {
    let lift: CGFloat

    func body(content: Content) -> some View {
        let store = TasteStore.shared
        content
            .overlay(alignment: .bottom) {
                if let undo = store.undo {
                    DSToast(text: undo.text, action: (label: "Undo", run: { store.undo = nil; Haptic.light(); undo.run() }))
                        .padding(.bottom, Th.capsuleBottom390 + Th.capsuleH390 + Th.s12 + lift)
                        .transition(.opacity.combined(with: .offset(y: Th.toastRise)))
                        .accessibilityIdentifier("undo-toast")
                        .task(id: undo.id) {
                            try? await Task.sleep(for: .seconds(5))
                            #if DEBUG
                            if DebugLaunch.value("-TapedeckAurral") == "undo" { return }   // stays up for CI's picture of it
                            #endif
                            if !Task.isCancelled, store.undo == undo { store.undo = nil }
                        }
                }
            }
            .animation(.easeOut(duration: Th.motionToastIn), value: store.undo)
            .onChange(of: store.undo) { _, new in
                if let new { AccessibilityNotification.Announcement(new.text).post() }
            }
    }
}

extension View {
    /// Shows the taste lists' Undo toast over this view, `lift` above where other toasts sit.
    func tasteToast(lift: CGFloat = 0) -> some View { modifier(TasteToast(lift: lift)) }
}
