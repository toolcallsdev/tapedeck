import SwiftUI
import TapeDeckKit

/// "Add to playlist" in a song's "more" menu: the newest playlists, then "New playlist" (made with this song in
/// it), as `add_to_menu` in the Mac app's `player/ui/src/view/parts.rs`. Put it inside a `Menu`. It shows nothing
/// for an album or an artist, and nothing for a token that can't have playlists (an agent's).
///
/// A page that uses it outside the Playlists page adds `.playlistActions()` once, so the playlists are loaded and
/// a toast says where the song went.
struct AddToPlaylistMenu: View {
    let track: Track
    /// The playlist whose own page this menu is on.
    let here: String?

    init(track: Track, here: String? = nil) { self.track = track; self.here = here }

    var body: some View {
        let model = PlaylistsModel.shared
        if ShelfQueue.playable(track) && !model.forbidden {
            Menu("Add to playlist") {
                ForEach(model.addTargets(leavingOut: here)) { p in
                    Button(p.name) { Task { await model.add(track, to: p.id) } }
                }
                Button(PlaylistText.newPlaylist) { Task { await model.newPlaylist(with: track, opening: false) } }
            }
        }
    }
}

/// What a page outside the Playlists page needs for "Add to playlist": the playlists, and the toast.
private struct PlaylistActions: ViewModifier {
    @Environment(Session.self) private var session

    func body(content: Content) -> some View {
        content
            .playlistToast(PlaylistsModel.shared.toast)
            .task(id: session.client?.token) {
                let model = PlaylistsModel.shared
                model.attach(session.client, demo: session.demoFeed != nil) { session.signedOut() }
                if model.lists.ready == nil { await model.loadLists() }
            }
    }
}

extension View {
    /// Loads the person's playlists once and shows the "Added to …" toast over this page.
    func playlistActions() -> some View { modifier(PlaylistActions()) }
}

// MARK: Spotify's "Add to playlist" sheet (`addplaylist-1`, `addplaylist-4-find`)

/// A large sheet: Cancel and the title, a white "New playlist" pill, a find field, the person's playlists with a
/// 28 pt selection circle at the right (a tap adds the song and checks the row), and a mint "Done" at the bottom.
struct AddToPlaylistSheet: View {
    let track: Track
    @Environment(\.dismiss) private var dismiss
    @State private var model = PlaylistsModel.shared
    @State private var find = ""
    @State private var added: Set<String> = []
    @State private var making = false

    var body: some View {
        let rows = (model.lists.ready ?? []).filter { find.isEmpty || $0.name.localizedCaseInsensitiveContains(find) }
        VStack(spacing: 0) {
            ZStack {
                Text("Add to playlist").font(DS.button).foregroundStyle(DS.text)
                HStack {
                    Button("Cancel") { dismiss() }.font(DS.rowSubtitle).foregroundStyle(DS.text)
                        .accessibilityIdentifier("addto-cancel")
                    Spacer()
                }
            }
            .padding(.horizontal, DS.inset).frame(height: 56).background(DS.surface)
            ScrollView {
                VStack(spacing: 0) {
                    Button {
                        Haptic.light()
                        making = true
                        Task {
                            // A failure keeps the sheet open: only its toast says why.
                            if await model.newPlaylist(with: track, opening: false) { dismiss() }
                            making = false
                        }
                    } label: {
                        Text("New playlist").font(DS.button).foregroundStyle(.black)
                            .padding(.horizontal, 28).frame(height: 44).background(.white, in: Capsule())
                    }
                    .buttonStyle(PressScale(scale: 0.97))
                    .disabled(making)
                    .padding(.vertical, 20)
                    .accessibilityIdentifier("addto-new")
                    if (model.lists.ready ?? []).count > 5 {
                        LibraryFindField(prompt: "Find playlist", text: $find, id: "addto-find").padding(.horizontal, DS.inset).padding(.bottom, 8)
                    }
                    LazyVStack(spacing: 0) {
                        ForEach(rows) { p in
                            let on = added.contains(p.id)
                            Button {
                                guard !on else { return }
                                Haptic.success()
                                added.insert(p.id)
                                Task { if !(await model.add(track, to: p.id)) { added.remove(p.id) } }
                            } label: {
                                HStack(spacing: 12) {
                                    SymbolTile(symbol: "music.note.list", size: 56, tint: DS.text2)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(p.name).font(DS.rowTitle).foregroundStyle(DS.text).lineLimit(1)
                                        Text("\(p.count) \(p.count == 1 ? "song" : "songs")").font(DS.caption).foregroundStyle(DS.text2)
                                    }
                                    Spacer(minLength: 0)
                                    ZStack {
                                        Circle().strokeBorder(DS.outline, lineWidth: 1.5).opacity(on ? 0 : 1)
                                        Circle().fill(DS.accent).opacity(on ? 1 : 0)
                                        Image(systemName: "checkmark").font(.system(size: 13, weight: .bold)).foregroundStyle(.black).opacity(on ? 1 : 0)
                                    }
                                    .frame(width: 28, height: 28)
                                }
                                .padding(.horizontal, DS.inset).frame(height: 72).contentShape(Rectangle())
                            }
                            .buttonStyle(PressScale(scale: 0.98))
                            .accessibilityIdentifier("addto-row")
                        }
                    }
                    Color.clear.frame(height: 90)
                }
            }
        }
        .overlay(alignment: .bottom) {
            Button { dismiss() } label: {
                Text("Done").font(DS.button).foregroundStyle(DS.onAccent)
                    .padding(.horizontal, 32).frame(height: 50).background(DS.accent, in: Capsule())
            }
            .buttonStyle(PressScale(scale: 0.97))
            .padding(.bottom, 24)
            .accessibilityIdentifier("addto-done")
        }
        .background(DS.bg.ignoresSafeArea())
        .preferredColorScheme(.dark)
        .presentationDetents([.large])
        .presentationCornerRadius(12)
        .task { if model.lists.ready == nil { await model.loadLists() } }
    }
}

extension View {
    /// Presents `AddToPlaylistSheet` for the song in `track` (set it to a song to open the sheet).
    func addToPlaylistSheet(track: Binding<Track?>) -> some View {
        sheet(item: Binding(get: { track.wrappedValue.map { TrackBox(track: $0) } }, set: { if $0 == nil { track.wrappedValue = nil } })) {
            AddToPlaylistSheet(track: $0.track).playlistActions()
        }
    }
}

private struct TrackBox: Identifiable {
    let track: Track
    var id: String { track.videoId ?? track.title }
}
