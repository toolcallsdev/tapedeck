import SwiftUI
import TapeDeckKit

/// Downloads: the songs on this iPhone, newest first, with their sizes. It copies the Mac app's Library page (page
/// title, a count line, Play all, then song rows with a value at the right edge) at the 390 px layout's metrics.
/// Tap a song to play it, with or without a signal. Swipe it, or touch and hold it, to remove it and free its space.
/// Opened from the account menu.
struct DownloadsPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var confirmRemoveAll = false
    private var store: DownloadStore { DownloadStore.shared }

    /// Debug builds launched with `-TapedeckOpen Downloads` show this page in place of Discover.
    static var openedAtLaunch: Bool {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "-TapedeckOpen"), args.indices.contains(i + 1) { return args[i + 1] == "Downloads" }
        #endif
        return false
    }

    var body: some View {
        let entries = store.index.entries
        Group {
            if entries.isEmpty {
                VStack(spacing: 0) {
                    if let problem = store.problem { banner(problem).padding(.top, 8) }
                    empty.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                list(entries)
            }
        }
        .toolbar {
            if !entries.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        Button("Remove all downloads", systemImage: "trash", role: .destructive) { confirmRemoveAll = true }
                    } label: { Image(systemName: "ellipsis").font(.system(size: 17, weight: .bold)) }
                    .accessibilityLabel("More")
                    .accessibilityIdentifier("downloads-remove-all")
                }
            }
        }
        .task {
            #if DEBUG
            if session.demoFeed != nil { store.showDemo(); return }
            #endif
            if let client = session.client { await store.resumeWaiting(client: client) }
        }
    }

    private func list(_ entries: [OfflineEntry]) -> some View {
        List {
            title(store.index).downloadsRow()
            if let problem = store.problem { banner(problem).downloadsRow() }
            ForEach(entries, id: \.id) { e in
                DownloadRow(entry: e, received: store.received[e.id], expected: store.expected[e.id])
                    .contentShape(Rectangle())
                    .onTapGesture { tapped(e) }
                    .accessibilityAddTraits(e.state == .waiting ? [] : .isButton)
                    .accessibilityIdentifier("download-row")
                    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                        Button("Remove", role: .destructive) { store.remove(e.id) }
                    }
                    .contextMenu {
                        if e.state == .failed { Button("Try again") { tapped(e) } }
                        Button("Remove download", role: .destructive) { store.remove(e.id) }
                    }
                    .downloadsRow()
            }
            Color.clear.frame(height: Th.s24).downloadsRow()
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .confirmationDialog("Remove all downloads?", isPresented: $confirmRemoveAll, titleVisibility: .visible) {
            Button("Remove all", role: .destructive) { store.removeAll() }
        } message: {
            Text("This frees \(OfflineSize.text(store.index.doneBytes)) on this iPhone. The songs stay on your server.")
        }
    }

    /// Why the last album or playlist couldn't be downloaded.
    private func banner(_ problem: String) -> some View {
        Banner(message: problem)
            .accessibilityIdentifier("downloads-problem")
            .padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s12)
    }

    /// With downloads: the count line and the mint play button. (The page's title is the navigation bar's.)
    @ViewBuilder private func title(_ index: OfflineIndex?) -> some View {
        if let index {
            HStack {
                Text(countLine(index)).font(DS.rowSubtitle).foregroundStyle(DS.text2)
                Spacer()
                PlayCircleButton(size: 48) { playAll() }
                    .disabled(index.done.isEmpty)
                    .opacity(index.done.isEmpty ? 0.4 : 1)
                    .accessibilityIdentifier("downloads-play-all")
            }
            .padding(.horizontal, DS.inset)
            .padding(.vertical, 8)
        }
    }

    /// "11 songs · 46 MB", and how many are still on their way.
    private func countLine(_ index: OfflineIndex) -> String {
        let waiting = index.waiting.count
        return waiting == 0 ? index.summary : "\(index.summary) · \(waiting) downloading"
    }

    private var empty: some View {
        DSEmpty(symbol: "arrow.down.circle", title: "Nothing downloaded yet",
                message: "Touch and hold a song, album or playlist, then choose Download to iPhone. Downloads play with no signal.")
            .padding(.bottom, 48)
    }

    private func playAll() {
        guard let client = session.client, !store.index.done.isEmpty else { return }
        player.play(store.index.done.map(\.track), at: 0, client: client, context: "Downloads")
    }

    /// A downloaded song plays with the downloads after it queued; a failed one downloads again.
    private func tapped(_ e: OfflineEntry) {
        guard let client = session.client else { return }
        switch e.state {
        case .done:
            let songs = store.index.done
            guard let i = songs.firstIndex(where: { $0.id == e.id }) else { return }
            player.play(songs.map(\.track), at: i, client: client, context: "Downloads")
        case .failed:
            store.download([e.track], client: client)
        case .waiting:
            break
        }
    }
}

/// A download (`quick_row_390` with the Mac list's value column): a 44 pt cover, the title, the artists, and at the
/// right the size, how far the download has got, or that it failed.
struct DownloadRow: View {
    let entry: OfflineEntry
    let received: Int64?
    let expected: Int64?

    var body: some View {
        HStack(spacing: 12) {
            Cover(url: entry.track.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.track.title).font(DS.rowTitle).foregroundStyle(DS.text).lineLimit(1)
                Text(entry.track.rowSubtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
            }
            Spacer(minLength: 8)
            switch entry.state {
            case .done:
                Image(systemName: "arrow.down.circle.fill").font(.system(size: 20)).foregroundStyle(DS.accent)
                    .accessibilityLabel(OfflineSize.text(entry.bytes))
            case .waiting: Text(progress).font(DS.caption).foregroundStyle(DS.text2)
            case .failed: Text("Couldn't download").font(DS.caption).foregroundStyle(DS.danger)
            }
        }
        .frame(minHeight: DS.rowPitch)
        .padding(.horizontal, DS.inset)
        .accessibilityElement(children: .combine)
    }

    private var progress: String {
        if let received, let expected, expected > 0 { return "\(min(100, received * 100 / expected))%" }
        if let received { return OfflineSize.text(received) }
        return "Waiting"
    }
}

private extension View {
    /// A List row drawn by the page itself: no insets, background or separator.
    func downloadsRow() -> some View {
        listRowInsets(EdgeInsets()).listRowBackground(Color.clear).listRowSeparator(.hidden)
    }
}
