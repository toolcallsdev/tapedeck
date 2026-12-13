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
        VStack(spacing: 0) {
            PlaylistNav(back: { model.close() }) {
                if model.page.ready != nil { more }
            }
            switch model.page {
            case .idle, .loading:
                loading
            case .failed(let words):
                Failure(message: words) { Task { await model.reloadPage() } }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .ready(let p):
                ScrollView { content(p) }
                    .refreshable { await model.reloadPage() }
            }
        }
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
            Button("Delete", role: .destructive) { confirmDelete = true }
        } label: {
            PlaylistRound(glyph: Icon.more.rawValue)
        }
        .accessibilityLabel("More")
        .accessibilityIdentifier("playlist-more")
    }

    private func content(_ p: MyPlaylist) -> some View {
        let tracks = p.tracks
        return LazyVStack(spacing: 0) {
            hero(p, tracks)
            buttons(tracks)
            notes(p)
            ForEach(Array(p.items.enumerated()), id: \.element.id) { i, item in
                row(tracks, i, item)
            }
            Color.clear.frame(height: Th.capsuleClearance390)
        }
    }

    // MARK: hero

    private func hero(_ p: MyPlaylist, _ tracks: [Track]) -> some View {
        VStack(spacing: 0) {
            Cover(url: tracks.first?.cover, px: 640, size: Th.coverHero, radius: Th.rHero)
                .shadow(color: .black.opacity(Th.shadowHeroAlpha), radius: Th.shadowHeroBlur / 2, y: Th.shadowHeroY)
            Text(PlaylistText.sourceLabel(p.source)).style(Th.label, Th.text2).padding(.top, Th.s16)
            title(p).padding(.top, Th.heroTop)
            Text(PlaylistText.songsAndTime(tracks)).style(Th.body, Th.text2).lineLimit(1).padding(.top, Th.heroTitleGap)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, Th.heroTop)
        .padding(.horizontal, Th.s24)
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
            Text(p.name).style(Th.fullTitle).multilineTextAlignment(.center).lineLimit(3)
                .accessibilityAddTraits(.isHeader)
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
        return HStack(spacing: Th.heroButtonGap390) {
            Button { if let first { play(tracks, at: first) } } label: {
                PlaylistPillLabel(glyph: Icon.play.rawValue, text: "Play", kind: .primary)
            }
            .buttonStyle(PlaylistPill(kind: .primary, wide: true))
            .accessibilityIdentifier("playlist-play")
            Button { play(tracks.filter { ShelfQueue.playable($0) }.shuffled(), at: 0) } label: {
                PlaylistPillLabel(glyph: PlaylistIcon.shuffle, text: "Shuffle")
            }
            .buttonStyle(PlaylistPill(kind: .secondary, wide: true))
            .accessibilityIdentifier("playlist-shuffle")
        }
        .disabled(first == nil)
        .padding(.top, Th.s16)
        .padding(.horizontal, Th.s20)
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
            Text(PlaylistText.truncated).style(Th.bodySm, Th.text3).frame(minHeight: Th.noteH)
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

    /// Import the failed playlist's link again; the new playlist takes this one's place.
    private func retry(_ link: String, _ old: String) {
        Task {
            if case .refused(let words) = await model.importLink(link, replacing: old) {
                model.show("Can't import that link: \(words)")
            }
        }
    }

    // MARK: songs

    /// A song: a tap plays the playlist from it; the "more" button adds it to another playlist or takes it out.
    private func row(_ tracks: [Track], _ i: Int, _ item: MyPlaylistItem) -> some View {
        let t = item.track
        let playing = t.videoId != nil && player.current?.videoId == t.videoId
        return HStack(spacing: 0) {
            HStack(spacing: Th.s12) {
                Cover(url: t.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
                VStack(alignment: .leading, spacing: 0) {
                    Text(t.title).style(Th.title, playing ? Th.accent : Th.text).lineLimit(1)
                    Text(t.artistLine).style(Th.secondary, Th.text2).lineLimit(1)
                }
                Spacer(minLength: Th.s8)
                if let d = t.duration { Text(PlaylistText.time(d)).style(Th.num, Th.text3) }
            }
            .frame(minHeight: Th.quickRow390)
            .accessibilityElement(children: .combine)
            .playsOnTap(ShelfQueue.playable(t)) { play(tracks, at: i) }
            Menu {
                AddToPlaylistMenu(track: t)
                Button("Remove from playlist", role: .destructive) { Task { await model.remove(item: item.id) } }
            } label: {
                Glyph(icon: .more, size: Th.icon390, color: Th.text2)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("More for \(t.title)")
            .accessibilityIdentifier("playlist-song-more")
        }
        .padding(.leading, Th.pageInset390)
        // The glyph sits at the page inset; its 44 pt tap target reaches past it.
        .padding(.trailing, Th.pageInset390 - (Th.minTap - Th.icon390) / 2)
    }

    // MARK: loading

    private var loading: some View {
        VStack(spacing: 0) {
            Skel(w: Th.coverHero, h: Th.coverHero, r: Th.rHero)
            Skel(w: Th.skelTitleW, h: Th.skelTitleH).padding(.top, Th.s24)
            Skel(w: Th.skelLine2, h: Th.skelLine2H).padding(.top, Th.s12)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity)
        .padding(.top, Th.heroTop)
        .accessibilityElement()
        .accessibilityLabel("Loading")
    }
}
