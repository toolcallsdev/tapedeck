import SwiftUI
import TapeDeckKit

/// "Show all" on a shelf: every item, as rows (songs) or a two-column grid of cards. Pushed on the Home or Search stack.
struct ShelfGridPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let shelf: Shelf
    let actions: BrowseActions
    @State private var more: MoreTarget?

    var body: some View {
        GeometryReader { geo in
            let size = max(1, ((geo.size.width - 2 * DS.inset - 16) / 2).rounded(.down))
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if shelf.drawsRows { rows } else { grid(size) }
                    Color.clear.frame(height: 24)
                }
                .padding(.top, 8)
            }
        }
        .background(DS.bg.ignoresSafeArea())
        .environment(actions)
        .toolbar(.visible, for: .navigationBar)
        .toolbarBackground(DS.bg, for: .navigationBar)
        .toolbarColorScheme(.dark, for: .navigationBar)
        .navigationTitle(shelf.title)
        .navigationBarTitleDisplayMode(.inline)
        .sheet(item: $more) { SongSheet(track: $0.track) }
    }

    private var rows: some View {
        LazyVStack(spacing: 0) {
            ForEach(Array(shelf.items.enumerated()), id: \.offset) { i, t in
                SongLine(track: t, onPlay: { activate(t, at: i) }, onMore: t.kind == .song ? { more = MoreTarget(track: t) } : nil)
                    .downloadMenu(t)
            }
        }
    }

    private func grid(_ size: CGFloat) -> some View {
        LazyVGrid(columns: [GridItem(.fixed(size), spacing: 16, alignment: .top), GridItem(.fixed(size), alignment: .top)],
                  alignment: .leading, spacing: 24) {
            ForEach(Array(shelf.items.enumerated()), id: \.offset) { i, t in
                ShelfCard(track: t, size: size) { activate(t, at: i) }.downloadMenu(t)
            }
        }
        .padding(.horizontal, DS.inset)
    }

    private func activate(_ t: Track, at i: Int) {
        if ShelfQueue.playable(t) { playShelf(shelf, from: i, session: session, player: player) }
        else if let page = t.page { actions.open(page) }
    }
}
