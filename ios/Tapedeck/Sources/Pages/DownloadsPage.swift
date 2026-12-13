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
                VStack(alignment: .leading, spacing: 0) {
                    title(nil)
                    empty.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                list(entries)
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
            if let problem = store.problem {
                Banner(message: problem)
                    .accessibilityIdentifier("downloads-problem")
                    .padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s12)
                    .downloadsRow()
            }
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
            Color.clear.frame(height: Th.capsuleClearance390).downloadsRow()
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

    /// The page title and, with downloads, the count line and the page's buttons (the Mac's `page_head`).
    private func title(_ index: OfflineIndex?) -> some View {
        let pillLift = (Th.minTap - Th.buttonH) / 2
        return VStack(alignment: .leading, spacing: Th.s4) {
            Text("Downloads").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
            if let index {
                Text(countLine(index)).style(Th.secondary, Th.text3)
                HStack(spacing: Th.s8) {
                    let canPlay = !index.done.isEmpty
                    Button(action: playAll) {
                        HStack(spacing: Th.hintGap) {
                            Glyph(icon: .play, size: Th.iconXs, fill: true)
                            Text("Play all").style(Th.button)
                        }
                    }
                    .buttonStyle(PillButton())
                    .disabled(!canPlay)
                    .opacity(canPlay ? 1 : Th.disabled)
                    .accessibilityIdentifier("downloads-play-all")
                    Button { confirmRemoveAll = true } label: { Text("Remove all").style(Th.button) }
                        .buttonStyle(PillButton())
                        .accessibilityIdentifier("downloads-remove-all")
                }
                .padding(.top, Th.s12 - pillLift)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, Th.titleTop390)
        .padding(.bottom, index == nil ? Th.titleGap390 : Th.titleGap390 - pillLift)
        .padding(.horizontal, Th.pageInset390)
    }

    /// "11 songs · 46 MB", and how many are still on their way.
    private func countLine(_ index: OfflineIndex) -> String {
        let waiting = index.waiting.count
        return waiting == 0 ? index.summary : "\(index.summary) · \(waiting) downloading"
    }

    /// The Mac's `.empty` layout: glyph, title, one line.
    private var empty: some View {
        VStack(spacing: 0) {
            Glyph(icon: .download, size: Th.iconEmpty, color: Th.text3)
            Text("Nothing downloaded yet").style(Th.emptyTitle).padding(.top, Th.emptyIconGap)
            Text("Touch and hold a song, album or playlist, then choose Download to iPhone. Downloads play with no signal.")
                .style(Th.bodySm, Th.text3).multilineTextAlignment(.center)
                .frame(maxWidth: Th.emptyLineW).padding(.top, Th.emptyGap)
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.bottom, Th.emptyLift)
        .accessibilityElement(children: .combine)
    }

    private func playAll() {
        guard let client = session.client, !store.index.done.isEmpty else { return }
        player.play(store.index.done.map(\.track), at: 0, client: client)
    }

    /// A downloaded song plays with the downloads after it queued; a failed one downloads again.
    private func tapped(_ e: OfflineEntry) {
        guard let client = session.client else { return }
        switch e.state {
        case .done:
            let songs = store.index.done
            guard let i = songs.firstIndex(where: { $0.id == e.id }) else { return }
            player.play(songs.map(\.track), at: i, client: client)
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
        HStack(spacing: Th.s12) {
            Cover(url: entry.track.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
            VStack(alignment: .leading, spacing: 0) {
                Text(entry.track.title).style(Th.title).lineLimit(1)
                if !entry.track.artistLine.isEmpty {
                    Text(entry.track.artistLine).style(Th.secondary, Th.text2).lineLimit(1)
                }
            }
            Spacer(minLength: Th.s8)
            switch entry.state {
            case .done: Text(OfflineSize.text(entry.bytes)).style(Th.num, Th.text3)
            case .waiting: Text(progress).style(Th.num, Th.text3)
            case .failed: Text("Couldn't download").style(Th.secondary, Th.danger)
            }
        }
        .frame(minHeight: Th.quickRow390)
        .padding(.horizontal, Th.pageInset390)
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
