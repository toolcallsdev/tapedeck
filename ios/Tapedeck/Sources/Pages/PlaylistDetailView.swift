import SwiftUI
import TapeDeckKit

/// One of the person's own playlists: the Mac app's playlist page (`my_playlist_view` in
/// `player/ui/src/view/playlists.rs`) in the web player's phone layout (`.p-nav`, `.p-hero`, `.p-btns`). The cover,
/// where it came from, its name and length; Play and Shuffle; the lines that say how an import is going; the songs.
/// Rename and Delete are in the top-right menu.
struct PlaylistDetailView: View {
    let model: PlaylistsModel
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var renaming = false
    @State private var name = ""
    @State private var confirmDelete = false
    @State private var missedOpen = false
    @FocusState private var nameFocused: Bool

    init(model: PlaylistsModel) { self.model = model }

    var body: some View {
        DetailScaffold(look: .tinted, cover: model.page.ready?.tracks.first?.cover, title: model.page.ready?.name ?? "",
                       fadeFrom: 288, back: { model.close() },
                       refresh: model.page.ready == nil ? nil : { await model.reloadPage() }, trailing: {
            if model.page.ready != nil { DetailPill { more } }
        }, content: { top in
            switch model.page {
            case .idle, .loading:
                LoadingDots().padding(.top, top + 200)
            case .failed(let words):
                Failure(message: words) { Task { await model.reloadPage() } }
                    .frame(maxWidth: .infinity, minHeight: 500)
                    .padding(.top, top + 52)
            case .ready(let p):
                content(p, top)
            }
        })
        .confirmationDialog("Delete \(model.page.ready?.name ?? "")?", isPresented: $confirmDelete, titleVisibility: .visible) {
            Button("Delete", role: .destructive) { Task { await model.deleteOpen() } }
            Button("Cancel", role: .cancel) {}
        }
        // A playlist made a moment ago opens with its name ready to type over.
        .task(id: model.page.ready?.id) {
            guard model.renameOnOpen, let p = model.page.ready else { return }
            model.renameOnOpen = false
            beginRename(p)
        }
    }

    /// The Mac page's Rename and Delete pills, behind the phone's "more" button.
    private var more: some View {
        Menu {
            Button("Rename") { if let p = model.page.ready { beginRename(p) } }
            if let id = model.page.ready?.id { PlaylistTasteItem(id: id) }
            Button("Delete", role: .destructive) { confirmDelete = true }
        } label: {
            DetailPillIcon(symbol: "ellipsis")
        }
        .accessibilityLabel("More")
        .accessibilityIdentifier("playlist-more")
    }

    private func content(_ p: MyPlaylist, _ top: CGFloat) -> some View {
        let tracks = p.tracks
        let label = PlaylistText.sourceLabel(p.source)
        return Group {
            DetailHero(covers: tracks.compactMap(\.cover), topInset: top, byline: label == "Playlist" ? nil : label,
                       meta: "Playlist \u{00B7} " + DetailText.short(tracks)) { title(p) }
            buttons(tracks)
            notes(p)
            Divider().overlay(DS.divider).padding(.leading, 20)
            ForEach(Array(p.items.enumerated()), id: \.element.id) { i, item in
                row(tracks, i, item)
            }
            if !tracks.isEmpty {
                Text(DetailText.count(tracks)).font(DS.font(15)).foregroundStyle(DS.text2)
                    .padding(.horizontal, 20).padding(.top, 20).padding(.bottom, 12)
            }
        }
    }

    @ViewBuilder private func title(_ p: MyPlaylist) -> some View {
        if renaming {
            HStack(spacing: Th.s8) {
                TextField("", text: $name, prompt: Text("Playlist name").foregroundStyle(Th.text3))
                    .font(Th.font(Th.section))
                    .foregroundStyle(Th.text)
                    .submitLabel(.done)
                    .focused($nameFocused)
                    .onSubmit(save)
                    .onAppear { nameFocused = true }
                    .padding(.horizontal, Th.s12)
                    .frame(minHeight: Th.minTap)
                    .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rField))
                    .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(nameFocused ? Th.text : Th.line2, lineWidth: Th.lineW))
                    .accessibilityLabel("Playlist name")
                    .accessibilityIdentifier("playlist-name")
                Button(action: save) { PlaylistPillLabel(glyph: Icon.check.rawValue, text: "Save") }
                    .buttonStyle(PlaylistPill())
                    .accessibilityIdentifier("playlist-save")
            }
        } else {
            DetailTitle(text: p.name)
        }
    }

    private func beginRename(_ p: MyPlaylist) {
        name = p.name
        renaming = true
    }

    private func save() {
        let new = name
        renaming = false
        nameFocused = false
        Task { await model.rename(to: new) }
    }

    // MARK: Play and Shuffle

    private func buttons(_ tracks: [Track]) -> some View {
        let first = tracks.firstIndex(where: { ShelfQueue.playable($0) })
        return DetailActions(enabled: first != nil,
                             play: { if let first { play(tracks, at: first) } },
                             shuffle: { play(tracks.filter { ShelfQueue.playable($0) }.shuffled(), at: 0) })
    }

    private func play(_ tracks: [Track], at i: Int) {
        guard let client = session.client else { return }
        player.play(tracks, at: i, client: client)
    }

    // MARK: the lines under the buttons

    @ViewBuilder private func notes(_ p: MyPlaylist) -> some View {
        let lines = p.notes(started: model.imports[p.id], missedOpen: missedOpen)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { _, n in note(n, p) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Th.pageInset390)
        .padding(.top, Th.s12)
        .padding(.bottom, Th.s4)
    }

    @ViewBuilder private func note(_ n: PlaylistNote, _ p: MyPlaylist) -> some View {
        switch n {
        case .importing(let k, let total):
            glyphLine(Icon.refresh.rawValue, Th.accent, PlaylistText.matchingLine(k, total: total))
        case .failed:
            HStack(spacing: Th.s12) {
                glyphLine(Icon.warning.rawValue, Th.danger, "Import stopped.")
                if let link = model.retryLink(p) {
                    Button { retry(link, p.id) } label: { PlaylistPillLabel(glyph: Icon.refresh.rawValue, text: "Retry") }
                        .buttonStyle(PlaylistPill())
                        .accessibilityIdentifier("playlist-retry")
                } else {
                    // A Retry already on its way: shown busy, and a second press does nothing.
                    Button {} label: { PlaylistPillLabel(glyph: Icon.refresh.rawValue, text: "Retrying\u{2026}") }
                        .buttonStyle(PlaylistPill())
                        .disabled(true)
                }
            }
        case .truncated:
            Text(PlaylistText.truncated(p.source)).style(Th.bodySm, Th.text3).frame(minHeight: Th.noteH)
        case .missed(let k):
            Button { missedOpen.toggle() } label: {
                HStack(spacing: Th.s6) {
                    Text(PlaylistText.missedLine(k)).style(Th.bodySm, Th.text3)
                    Glyph(icon: missedOpen ? .caretDown : .caretRight, size: Th.iconPager, color: Th.text3)
                }
                .frame(minHeight: Th.minTap)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("playlist-missed")
        case .missedLine(let k):
            Text(p.missed.indices.contains(k) ? p.missed[k] : "").style(Th.secondary, Th.text3).lineLimit(1)
                .padding(.leading, Th.s14)
                .frame(minHeight: Th.noteLine)
        case .empty:
            Text("No songs yet. Add one from any song's \u{22ef} menu: Add to playlist.").style(Th.bodySm, Th.text3)
                .frame(minHeight: Th.noteH)
        }
    }

    private func glyphLine(_ glyph: Character, _ color: Color, _ text: String) -> some View {
        HStack(spacing: Th.hintGap) {
            PhGlyph(glyph, size: Th.iconXs, color: color)
            Text(text).style(Th.bodySm, Th.text2)
        }
        .frame(minHeight: Th.noteH)
    }

    /// Import the failed playlist's link again, into the same playlist.
    private func retry(_ link: String, _ id: String) {
        Task {
            if case .refused(let words) = await model.importLink(link, into: id) {
                model.show("Can't import that link: \(words)")
            }
        }
    }

    // MARK: songs

    /// A song: a tap plays the playlist from it; the "more" button adds it to another playlist or takes it out.
    private func row(_ tracks: [Track], _ i: Int, _ item: MyPlaylistItem) -> some View {
        let t = item.track
        let playing = player.isCurrent(t)
        return HStack(spacing: 0) {
            HStack(spacing: 12) {
                Cover(url: t.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        if playing { EqualizerGlyph(playing: player.isPlaying, size: 12) }
                        Text(t.title).font(DS.font(17)).foregroundStyle(playing ? DS.accent : DS.text).lineLimit(1)
                    }
                    Text(t.rowSubtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
                }
                Spacer(minLength: Th.s8)
            }
            .frame(minHeight: 56)
            .accessibilityElement(children: .combine)
            .playsOnTap(ShelfQueue.playable(t)) { play(tracks, at: i) }
            Menu {
                rowMenu(item)
            } label: {
                Image(systemName: "ellipsis").font(.system(size: 16, weight: .bold)).foregroundStyle(DS.text2)
                    .frame(width: DS.minTap, height: DS.minTap)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("More for \(t.title)")
            .accessibilityIdentifier("playlist-song-more")
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .overlay(alignment: .bottom) { DS.divider.frame(height: 0.5).padding(.leading, 76).padding(.trailing, 16) }
        .contextMenu { rowMenu(item) }
    }

    @ViewBuilder private func rowMenu(_ item: MyPlaylistItem) -> some View {
        if QueueController.playable(item.track) { QueueMenuItems(track: item.track) }
        AddToPlaylistMenu(track: item.track, here: model.openID)
        TasteMenuItems(track: item.track)
        Button("Remove from playlist", role: .destructive) { Task { await model.remove(item: item.id) } }
    }
}
