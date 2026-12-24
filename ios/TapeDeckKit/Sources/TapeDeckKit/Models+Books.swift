import Foundation

// Audiobooks and podcasts from Audiobookshelf (docs/api.md, "Audiobooks and podcasts"): the same shapes as the Mac app's
// `player/core/src/books.rs`. An episode of a podcast plays as a book does, so "book" here is either; `show` tells them apart.
// A `Book` is no `Track` on purpose: nothing that reports a song (events, friends, jams, the Backrooms) can be given one.

/// Where someone is in a book, as Audiobookshelf knows it.
public struct BookPlace: Codable, Hashable, Sendable {
    public var at: Double
    public var finished: Bool
    /// Unix time.
    public var updated: Double

    public init(at: Double, finished: Bool = false, updated: Double = 0) {
        self.at = at; self.finished = finished; self.updated = updated
    }
}

/// `start` and `end` are seconds of the whole book.
public struct BookChapter: Codable, Hashable, Sendable {
    public var title: String
    public var start: Double
    public var end: Double

    public init(title: String, start: Double, end: Double) {
        self.title = title; self.start = start; self.end = end
    }
}

/// One audio file of a book, and where in the whole book it begins.
public struct BookFile: Codable, Hashable, Sendable {
    public var start: Double
    public var duration: Double

    public init(start: Double, duration: Double) {
        self.start = start; self.duration = duration
    }
}

/// The show an episode belongs to.
public struct ShowName: Codable, Hashable, Sendable {
    public var id: String
    public var title: String

    public init(id: String, title: String) {
        self.id = id; self.title = title
    }
}

/// A book, or an episode of a podcast. `description`, `year`, `chapters` and `files` only come with one asked for by id.
public struct Book: Codable, Hashable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var author: String?
    public var narrator: String?
    public var series: String?
    public var show: ShowName?
    /// Unix time.
    public var published: Double?
    public var duration: Double
    /// A path on this server; `Client.coverURL` makes the address.
    public var cover: String?
    public var place: BookPlace?
    public var description: String?
    public var year: String?
    public var chapters: [BookChapter]
    public var files: [BookFile]

    public init(id: String, title: String, author: String? = nil, narrator: String? = nil, series: String? = nil, show: ShowName? = nil,
                published: Double? = nil, duration: Double = 0, cover: String? = nil, place: BookPlace? = nil, description: String? = nil,
                year: String? = nil, chapters: [BookChapter] = [], files: [BookFile] = []) {
        self.id = id; self.title = title; self.author = author; self.narrator = narrator; self.series = series; self.show = show
        self.published = published; self.duration = duration; self.cover = cover; self.place = place; self.description = description
        self.year = year; self.chapters = chapters; self.files = files
    }

    enum CodingKeys: String, CodingKey {
        case id, title, author, narrator, series, show, published, duration, cover, place, description, year, chapters, files
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = try c.decode(String.self, forKey: .title)
        author = try c.decodeIfPresent(String.self, forKey: .author)
        narrator = try c.decodeIfPresent(String.self, forKey: .narrator)
        series = try c.decodeIfPresent(String.self, forKey: .series)
        show = try c.decodeIfPresent(ShowName.self, forKey: .show)
        published = try c.decodeIfPresent(Double.self, forKey: .published)
        duration = try c.decodeIfPresent(Double.self, forKey: .duration) ?? 0
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        place = try c.decodeIfPresent(BookPlace.self, forKey: .place)
        description = try c.decodeIfPresent(String.self, forKey: .description)
        year = try c.decodeIfPresent(String.self, forKey: .year)
        chapters = try c.decodeIfPresent([BookChapter].self, forKey: .chapters) ?? []
        files = try c.decodeIfPresent([BookFile].self, forKey: .files) ?? []
    }

    /// What the server and the Backrooms call its kind.
    public var media: String { show == nil ? "book" : "podcast" }

    /// They are in the middle of it.
    public var started: Bool { place.map { !$0.finished && $0.at > 0 } ?? false }

    /// The second Play goes on from.
    public var start: Double { started ? place?.at ?? 0 : 0 }

    /// "5 min left", "Finished", or how long it is.
    public var facts: String {
        if started { return "\(BookText.hours(duration - start)) left" }
        return place?.finished == true ? "Finished" : BookText.hours(duration)
    }

    /// Its page: a book's own, an episode's show.
    public var page: Track.Page { show.map { .podcast($0.id) } ?? .book(id) }

    /// The chapter that second `s` is in; nil before the first one, and in a book without chapters.
    public func chapterIndex(at s: Double) -> Int? { chapters.map(\.start).last(from: s) }
}

/// A podcast in a list; its page has the `description` and the `episodes` too, the newest first.
public struct Podcast: Codable, Hashable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var author: String?
    public var cover: String?
    public var description: String?
    public var episodes: [Book]

    public init(id: String, title: String, author: String? = nil, cover: String? = nil, description: String? = nil, episodes: [Book] = []) {
        self.id = id; self.title = title; self.author = author; self.cover = cover; self.description = description; self.episodes = episodes
    }

    enum CodingKeys: String, CodingKey { case id, title, author, cover, description, episodes }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = try c.decode(String.self, forKey: .title)
        author = try c.decodeIfPresent(String.self, forKey: .author)
        cover = try c.decodeIfPresent(String.self, forKey: .cover)
        description = try c.decodeIfPresent(String.self, forKey: .description)
        episodes = try c.decodeIfPresent([Book].self, forKey: .episodes) ?? []
    }

    /// What its Play button plays: the episode they are in the middle of, else the newest they have not begun.
    public var next: Book? {
        episodes.filter(\.started).max { ($0.place?.updated ?? 0) < ($1.place?.updated ?? 0) }
            ?? episodes.first { $0.place == nil } ?? episodes.first
    }
}

/// How this person's Audiobookshelf sign-in stands. `expired`: it ended there, and they must sign in again.
public enum BookState: String, Codable, Sendable {
    case off, on, expired
}

/// `GET /api/books`: everything there is, books in the middle of being heard first; `episodes` are the ones in the middle of
/// being heard.
public struct BookShelves: Codable, Equatable, Sendable {
    public var state: BookState
    public var books: [Book]
    public var podcasts: [Podcast]
    public var episodes: [Book]

    public init(state: BookState = .off, books: [Book] = [], podcasts: [Podcast] = [], episodes: [Book] = []) {
        self.state = state; self.books = books; self.podcasts = podcasts; self.episodes = episodes
    }

    /// The three things they were in the middle of last.
    public var going: [Book] {
        Array((books + episodes).filter(\.started).sorted { ($0.place?.updated ?? 0) > ($1.place?.updated ?? 0) }.prefix(3))
    }

    /// `BookEffect.kept`: the place shows at once, and an episode begun here is one they are in the middle of from now on.
    public mutating func keep(_ place: BookPlace, in book: Book) {
        if let i = books.firstIndex(where: { $0.id == book.id }) {
            books[i].place = place
        } else if let i = episodes.firstIndex(where: { $0.id == book.id }) {
            episodes[i].place = place
        } else if book.show != nil {
            var episode = book
            episode.place = place
            episodes.insert(episode, at: 0)
        }
    }
}

/// The newest place known in each book, for the pages that stay open while it is heard on, here or in another app.
public struct BookMarks: Equatable, Sendable {
    private var places: [String: BookPlace] = [:]

    public init() {}

    /// `BookEffect.kept`.
    public mutating func keep(_ place: BookPlace, in book: Book) { places[book.id] = place }

    /// Your Library was loaded. What was kept meanwhile is newer than an answer from before it.
    public mutating func learn(_ shelves: BookShelves) {
        for book in shelves.books + shelves.episodes { places[book.id] = on(book).place }
    }

    public func on(_ book: Book) -> Book {
        guard let place = places[book.id], place.updated > book.place?.updated ?? 0 else { return book }
        var book = book
        book.place = place
        return book
    }

    public func on(_ show: Podcast) -> Podcast {
        var show = show
        show.episodes = show.episodes.map(on)
        return show
    }
}

/// `GET /api/audiobookshelf`, for the section in Settings.
public struct BookAccount: Codable, Equatable, Sendable {
    public var state: BookState
    public var username: String?
    /// The server has an Audiobookshelf address to sign in to.
    public var ready: Bool
    /// This person may choose that address.
    public var canChoose: Bool
    /// The address, for someone who may choose it.
    public var url: String?

    public init(state: BookState = .off, username: String? = nil, ready: Bool = false, canChoose: Bool = false, url: String? = nil) {
        self.state = state; self.username = username; self.ready = ready; self.canChoose = canChoose; self.url = url
    }

    /// Signing in led to another person's books, or another server's: the open book and its place were the first one's
    /// (`BookPlaces.leaveAccount`).
    public func isAnother(than before: BookAccount) -> Bool { username != before.username || url != before.url }
}

/// Times as the web player says them.
public enum BookText {
    /// "3:07", and "1:02:09" from an hour on.
    public static func clock(_ seconds: Double) -> String {
        let s = Int(max(0, seconds))
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
    }

    /// "5 min", "2 hr", "3 hr 5 min"; never less than a minute.
    public static func hours(_ seconds: Double) -> String {
        let all = max(1, Int((seconds / 60).rounded())), h = all / 60, m = all % 60
        if h == 0 { return "\(m) min" }
        return m == 0 ? "\(h) hr" : "\(h) hr \(m) min"
    }
}

extension [Double] {
    /// The last of these starts, in order, that is not after `s`.
    func last(from s: Double) -> Int? { lastIndex { $0 <= s + 0.01 } }
}
