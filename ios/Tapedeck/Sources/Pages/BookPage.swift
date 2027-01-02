import SwiftUI
import TapeDeckKit

/// An audiobook, on the album page's frame: the cover, the author in mint, how long it is and what is left of it, who reads it, Play,
/// the chapters and what it is about.
struct BookPage: View {
    let id: String

    var body: some View {
        BrowseDetail(look: .tinted, fadeFrom: 288, cover: { $0.cover }, title: { $0.title }, load: { try await $0.book(id) },
                     trailing: { _, _ in EmptyView() }, content: { book, top in BookBody(book: BookStore.shared.marks.on(book), top: top) })
    }
}

private struct BookBody: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let book: Book
    let top: CGFloat

    var body: some View {
        let open = player.current?.book?.id == book.id
        DetailHero(covers: [book.cover].compactMap { $0 }, topInset: top, byline: book.author, meta: facts) { DetailTitle(text: book.title) }
        BookPlayPill(playing: open && player.isPlaying, enabled: !book.files.isEmpty) {
            if open { player.toggle() } else { player.playBook(book.id, session: session, context: book.title) }
        }
        if book.chapters.count > 1 {
            DetailSectionHead(title: "Chapters").padding(.top, 14).padding(.bottom, 4)
            ForEach(book.chapters.indices, id: \.self) { i in
                ChapterRow(book: book, index: i).padding(.leading, 14).padding(.trailing, DS.inset)
                    .overlay(alignment: .bottom) { DS.divider.frame(height: 0.5).padding(.leading, 52).padding(.trailing, 16) }
            }
        }
        if let about = book.description, !about.isEmpty { BookAbout(title: "About this book", text: about) }
    }

    /// "Audiobook · 3 hr 5 min, 5 min left · Read by Ada Moreno · 1865".
    private var facts: String {
        let long = BookText.hours(book.duration)
        return ["Audiobook", book.place == nil || book.facts == long ? long : "\(long), \(book.facts.lowercased())",
                book.narrator.map { "Read by \($0)" }, book.year]
            .compactMap { $0 }.joined(separator: " \u{00B7} ")
    }
}

/// A podcast: its episodes, the newest first. Play goes on with the episode they are in the middle of, else plays the newest they have
/// not begun.
struct PodcastPage: View {
    let id: String

    var body: some View {
        BrowseDetail(look: .tinted, fadeFrom: 288, cover: { $0.cover }, title: { $0.title }, load: { try await $0.podcast(id) },
                     trailing: { _, _ in EmptyView() }, content: { show, top in PodcastBody(show: BookStore.shared.marks.on(show), top: top) })
    }
}

private struct PodcastBody: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let show: Podcast
    let top: CGFloat

    var body: some View {
        let open = player.current?.book?.show?.id == show.id
        DetailHero(covers: [show.cover].compactMap { $0 }, topInset: top, byline: show.author,
                   meta: "Podcast \u{00B7} \(PlayedWhen.plural(show.episodes.count, "episode"))") { DetailTitle(text: show.title) }
        BookPlayPill(playing: open && player.isPlaying, enabled: show.next != nil) {
            if open { player.toggle() } else if let next = show.next { player.playBook(next.id, session: session, context: show.title) }
        }
        if show.episodes.isEmpty {
            DSEmpty(symbol: "dot.radiowaves.left.and.right", title: "No episodes yet",
                    message: "Download some in Audiobookshelf and they show here.")
                .padding(.top, 32)
        }
        ForEach(show.episodes) { e in
            let current = player.current?.book?.id == e.id
            BookRow(lead: e.place == nil ? "\u{2022}" : "", title: e.title, sub: Self.line(e), length: BookText.hours(e.duration), current: current) {
                Haptic.light()
                if current { player.toggle() } else { player.playBook(e.id, session: session, context: show.title) }
            }
            .accessibilityIdentifier("episode")
            .padding(.leading, 14).padding(.trailing, DS.inset)
            .overlay(alignment: .bottom) { DS.divider.frame(height: 0.5).padding(.leading, 52).padding(.trailing, 16) }
        }
        if let about = show.description, !about.isEmpty { BookAbout(title: "About this podcast", text: about) }
    }

    /// "12 Oct 2024 · 5 min left".
    private static func line(_ e: Book) -> String {
        [e.published.map { Date(timeIntervalSince1970: $0).formatted(day) }, e.place == nil ? nil : e.facts]
            .compactMap { $0 }.joined(separator: " \u{00B7} ")
    }

    /// The day it came out, which Audiobookshelf keeps in UTC.
    private static let day: Date.FormatStyle = {
        var style = Date.FormatStyle(date: .abbreviated, time: .omitted)
        style.timeZone = .gmt
        return style
    }()
}
