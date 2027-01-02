import SwiftUI
import TapeDeckKit

/// One Flow, in the playlist page's frame: its covers, name and facts, Play and Shuffle, its recipe in a line (a tap
/// edits it), then the songs, each with why it is there. Refresh is in the bar; Save as playlist and Delete are under "…".
struct FlowPage: View {
    let id: String
    let name: String
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.dismiss) private var dismiss
    @State private var actions = BrowseActions()
    @State private var flow: FlowDetail?
    @State private var failure: String?
    @State private var busy = false
    @State private var editing = false
    @State private var confirmDelete = false
    @State private var naming = false
    @State private var playlistName = ""

    var body: some View {
        DetailScaffold(look: .tinted, cover: flow?.tracks.first?.track.cover, title: flow?.name ?? name, fadeFrom: 288,
                       back: { dismiss() }, refresh: flow == nil ? nil : { await refresh() }, trailing: {
            if flow != nil { DetailPill { tools } }
        }, content: { top in
            if let flow {
                content(flow, top)
            } else if let failure {
                Failure(message: failure) { Task { await load() } }
                    .frame(maxWidth: .infinity, minHeight: 500).padding(.top, top + 52)
            } else {
                LoadingDots().padding(.top, top + 200)
            }
        })
        .browseHost(actions)
        .playlistActions()
        .confirmationDialog("Delete \(flow?.name ?? name)?", isPresented: $confirmDelete, titleVisibility: .visible) {
            Button("Delete Flow", role: .destructive) { Task { await delete() } }
        } message: {
            Text("It stops refreshing and its songs leave this page. Playlists you saved from it stay.")
        }
        .alert("Save as playlist", isPresented: $naming) {
            TextField("Playlist name", text: $playlistName)
            Button("Cancel", role: .cancel) {}
            Button("Save") { Task { await save() } }
        } message: {
            Text("The playlist keeps today's songs when the Flow refreshes.")
        }
        .sheet(isPresented: $editing) {
            if let flow { FlowEditor(recipe: flow.recipe, isNew: false) { await change(to: $0) } }
        }
        .task {
            if flow == nil { await load() }
            #if DEBUG
            if session.demoFeed != nil, DebugLaunch.value("-TapedeckAurral")?.hasPrefix("flow-editor") == true { editing = true }
            #endif
        }
    }

    @ViewBuilder private var tools: some View {
        Button { Haptic.light(); Task { await refresh() } } label: {
            if busy { ProgressView().controlSize(.small).tint(DS.text).frame(width: 44, height: 44) } else { DetailPillIcon(symbol: "arrow.clockwise") }
        }
        .buttonStyle(.plain)
        .disabled(busy)
        .accessibilityLabel(busy ? "Refreshing" : "Refresh")
        .accessibilityIdentifier("flow-refresh")
        Menu {
            Button("Edit recipe", systemImage: "slider.horizontal.3") { editing = true }
            Button("Save as playlist", systemImage: "text.badge.plus") { playlistName = flow?.name ?? name; naming = true }
                .disabled(flow?.tracks.isEmpty != false)
            Divider()
            Button("Delete Flow", systemImage: "trash", role: .destructive) { confirmDelete = true }
        } label: { DetailPillIcon(symbol: "ellipsis") }
            .accessibilityLabel("More")
            .accessibilityIdentifier("detail-more")
    }

    @ViewBuilder private func content(_ flow: FlowDetail, _ top: CGFloat) -> some View {
        let tracks = flow.tracks.map(\.track)
        let first = tracks.firstIndex(where: ShelfQueue.playable)
        DetailHero(covers: flow.covers, customArt: flow.covers.isEmpty ? AnyView(emptyArt(flow)) : nil, topInset: top,
                   byline: "Flow", meta: [DetailText.short(tracks), FlowText.refreshed(flow.refreshedAt)].compactMap { $0 }.joined(separator: " \u{00B7} ")) {
            DetailTitle(text: flow.name)
        }
        DetailActions(enabled: first != nil, play: { if let first { play(tracks, first) } },
                      shuffle: { play(tracks.filter(ShelfQueue.playable).shuffled(), 0) })
        recipe(flow.recipe)
        if flow.tracks.isEmpty {
            DSEmpty(symbol: "water.waves", title: "No songs fit this recipe", message: "Turn up another source, or loosen the tags and years.",
                    action: (label: "Edit recipe", run: { editing = true }))
                .padding(.top, 32)
        } else {
            Divider().overlay(DS.divider).padding(.leading, 20)
            ForEach(Array(flow.tracks.enumerated()), id: \.offset) { i, item in
                DetailTrackRow(track: item.track, lead: .art, sub: item.track.rowSubtitle, note: item.reason) { play(tracks, i) }
            }
        }
    }

    private func emptyArt(_ flow: FlowDetail) -> some View {
        SymbolTile(symbol: FlowText.symbol(flow.recipe.template), size: DetailArt.size, radius: 12)
    }

    private func recipe(_ r: FlowRecipe) -> some View {
        Button { Haptic.selection(); editing = true } label: {
            HStack(spacing: 12) {
                Image(systemName: "slider.horizontal.3").font(.system(size: 17, weight: .semibold)).foregroundStyle(DS.text)
                    .frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    Text(FlowText.mix(r.mix)).font(DS.font(14, .medium, relativeTo: .subheadline)).foregroundStyle(DS.text)
                    if let filters = FlowText.filters(r) { Text(filters).font(DS.caption).foregroundStyle(DS.text2) }
                }
                .lineLimit(2).multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(DS.text2)
            }
            .padding(.horizontal, 14).padding(.vertical, 10)
            .frame(minHeight: 52)
            .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: 0.98))
        .padding(.horizontal, 20).padding(.bottom, 16)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Edits the recipe")
        .accessibilityIdentifier("flow-recipe")
    }

    private func play(_ tracks: [Track], _ i: Int) {
        actions.play(tracks, at: i, session: session, player: player)
    }

    // MARK: the server

    private func load() async {
        failure = nil
        switch await FlowsStore.shared.open(id, session: session) {
        case .success(let f): flow = f
        case .failure(let why): failure = why.words
        }
    }

    private func refresh() async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        switch await FlowsStore.shared.refresh(id, session: session) {
        case .success(let f):
            withAnimation(.easeOut(duration: 0.25)) { flow = f }
            player.showNotice("\(f.name) has new songs", seconds: 3)
        case .failure(let why):
            player.showNotice("Not refreshed. \(why.words)", seconds: 5)
        }
    }

    /// Saves the recipe, and picks songs by it again when it would pick others. The words of a refusal keep the editor open.
    private func change(to recipe: FlowRecipe) async -> String? {
        let before = flow?.recipe
        switch await FlowsStore.shared.change(id, to: recipe, session: session) {
        case .success(let f):
            withAnimation(.easeOut(duration: 0.25)) { flow = f }
            if let before, !recipe.picksTheSame(as: before) { Task { await refresh() } }
            return nil
        case .failure(let why):
            return why.words
        }
    }

    private func save() async {
        let name = playlistName.trimmingCharacters(in: .whitespacesAndNewlines)
        switch await FlowsStore.shared.save(id, name: name.isEmpty ? flow?.name ?? self.name : name, session: session) {
        case .success(let made): Haptic.success(); player.showNotice("Saved \(made) to Your Library", seconds: 3)
        case .failure(let why): player.showNotice("Not saved. \(why.words)", seconds: 5)
        }
    }

    private func delete() async {
        if let words = await FlowsStore.shared.delete(id, session: session) {
            player.showNotice("Not deleted. \(words)", seconds: 5)
        } else {
            dismiss()
        }
    }
}
