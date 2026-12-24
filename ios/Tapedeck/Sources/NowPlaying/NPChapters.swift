import SwiftUI
import TapeDeckKit

/// The chapters of the book that plays, at the top of Up Next. The list opens at the one that plays and goes along with it as long as it
/// is in view: someone who scrolled away is looking for another.
struct NPChapters: View {
    @Environment(Player.self) private var player
    let book: Book
    let proxy: ScrollViewProxy
    @State private var seen: Set<Int> = []
    /// The book the list has gone to its chapter for.
    @State private var opened: String?

    var body: some View {
        Group {
            Text("Chapters").font(NP.section).foregroundStyle(.white)
                .padding(.horizontal, NP.inset).padding(.top, 8).padding(.bottom, 4)
                .accessibilityAddTraits(.isHeader)
                .onAppear(perform: open)   // a List calls it each time the heading comes back into view
            ForEach(book.chapters.indices, id: \.self) { i in
                ChapterRow(book: book, index: i, ink2: NP.secondary)
                    .padding(.leading, NP.inset - 8).padding(.trailing, NP.inset)
                    .id(Self.row(i))
                    .onAppear { seen.insert(i) }
                    .onDisappear { seen.remove(i) }
            }
        }
        .listRowBackground(Color.clear)
        .listRowSeparator(.hidden)
        .listRowInsets(EdgeInsets())
        .onChange(of: player.chapterIndex) { was, now in
            if was.map(seen.contains) ?? true { withAnimation { show(now) } }
        }
        .onChange(of: book.id) { open() }
    }

    private func open() {
        guard opened != book.id else { return }
        opened = book.id
        show(player.chapterIndex)
    }

    private func show(_ chapter: Int?) {
        if let chapter { proxy.scrollTo(Self.row(chapter), anchor: UnitPoint(x: 0, y: 0.3)) }
    }

    private static func row(_ i: Int) -> String { "chapter-\(i)" }
}

/// The Mac's sleep timer: four lengths and "the end of this song" (in a book: this chapter), or the running timer and its off switch.
/// `label` is told whether one runs.
struct NPSleepMenu<Label: View>: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var model = NowPlayingModel.shared
    @ViewBuilder let label: (Bool) -> Label

    var body: some View {
        Menu {
            if let timer = model.sleep {
                Section(timer.label(now: Date(), unit: player.unit)) {
                    Button("Turn Off Sleep Timer", systemImage: "moon.zzz") { Haptic.selection(); model.setSleep(nil) }
                }
            } else {
                ForEach([15, 30, 45, 60], id: \.self) { minutes in
                    Button("\(minutes) Minutes") { Haptic.selection(); model.setSleep(.minutes(minutes)) }
                }
                Button("End of This \(player.unit.capitalized)") { Haptic.selection(); model.setSleep(.endOfSong) }
            }
        } label: {
            label(model.sleep != nil)
        }
        .disabled(model.song(session: session, player: player).track == nil && model.sleep == nil)
        .accessibilityLabel("Sleep timer")
        .accessibilityIdentifier("now-playing-sleep")
    }
}
