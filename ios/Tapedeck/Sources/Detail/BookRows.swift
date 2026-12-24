import SwiftUI
import TapeDeckKit

/// A chapter or an episode, on its page and in Now Playing: the album page's numbered row (`DetailTrackRow`) with its length at the
/// right. A name takes the lines it needs, for chapters often differ only at the end of theirs.
struct BookRow: View {
    @Environment(Player.self) private var player
    @Environment(\.dynamicTypeSize) private var type
    /// The number of a chapter; a dot marks an episode that was never started.
    let lead: String
    let title: String
    var sub: String? = nil
    let length: String
    let current: Bool
    var ink2 = DS.text2
    let play: () -> Void

    var body: some View {
        // Large text needs the width for the name, so the length goes under it.
        let large = type.isAccessibilitySize
        let line = [sub, large ? length : nil].compactMap { $0 }.joined(separator: " \u{00B7} ")
        Button(action: play) {
            HStack(spacing: 10) {
                ZStack {
                    if current { EqualizerGlyph(playing: player.isPlaying, size: 14) }
                    else { Text(lead).font(DS.font(17)).monospacedDigit().foregroundStyle(ink2) }
                }
                .frame(minWidth: 28)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(DS.font(17)).foregroundStyle(current ? DS.accent : DS.text)
                    if !line.isEmpty { Text(line).font(DS.rowSubtitle).foregroundStyle(ink2) }
                }
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                if !large { Text(length).font(DS.rowSubtitle).monospacedDigit().foregroundStyle(ink2) }
            }
            .padding(.vertical, 8)
            .frame(minHeight: 56)
            .contentShape(Rectangle())
        }
        .buttonStyle(RowPress())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([title, sub, length].compactMap { $0 }.joined(separator: ", "))
        .accessibilityHint(current && player.isPlaying ? "Pauses" : "Plays")
        .accessibilityAddTraits(current ? [.isButton, .isSelected] : .isButton)
    }
}

/// Chapter `index` of a book. A tap plays from its start; on the one that plays it pauses.
struct ChapterRow: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let book: Book
    let index: Int
    var ink2 = DS.text2

    var body: some View {
        let chapter = book.chapters[index], at = book.start
        let open = player.current?.book?.id == book.id, current = open && player.chapterIndex == index
        let stopped = !open && book.started && at >= chapter.start && at < chapter.end
        BookRow(lead: String(index + 1), title: chapter.title,
                sub: stopped ? "You stopped here, \(BookText.clock(at - chapter.start)) in" : nil,
                length: BookText.clock(chapter.end - chapter.start), current: current, ink2: ink2) {
            Haptic.light()
            if current { player.toggle() } else { player.playBook(book.id, from: chapter.start, session: session) }
        }
        .accessibilityIdentifier("chapter-\(index + 1)")
    }
}

/// Play or Pause for a whole book or show: one of the album page's twin pills, alone. There is nothing to shuffle.
struct BookPlayPill: View {
    let playing: Bool
    let enabled: Bool
    let action: () -> Void

    var body: some View {
        TwinPill(symbol: playing ? "pause.fill" : "play.fill", label: playing ? "Pause" : "Play", id: "book-play", action: action)
            .disabled(!enabled)
            .opacity(enabled ? 1 : 0.5)
            .padding(.horizontal, 20)
            .padding(.top, 20)
            .padding(.bottom, 14)
    }
}

/// "About this book": what Audiobookshelf says about it.
struct BookAbout: View {
    let title: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            DetailSectionHead(title: title)
            Text(text).font(DS.font(15)).foregroundStyle(DS.text2).lineSpacing(3)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
                .padding(.horizontal, DS.inset)
        }
        .padding(.top, 28)
    }
}
