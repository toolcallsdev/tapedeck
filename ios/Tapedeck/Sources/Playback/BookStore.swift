import Observation
import TapeDeckKit

/// The audiobooks and podcasts from the person's Audiobookshelf, for Your Library. `Player` keeps their places up to date.
@MainActor @Observable
final class BookStore {
    static let shared = BookStore()
    /// `.off` and empty until they are known, and with an older server, which has none: then nothing about books shows.
    private(set) var shelves = BookShelves()

    /// Audiobookshelf off or slow: the books known so far stay.
    func load(_ session: Session) async {
        guard session.demoFeed == nil, let client = session.client else { return }
        do {
            let fresh = try await client.books()
            if session.client?.token == client.token { shelves = fresh }
        } catch ClientError.unauthorized {
            if session.client?.token == client.token { session.signedOut() }
        } catch {}
    }

    func keep(_ place: BookPlace, in book: Book) { shelves.keep(place, in: book) }

    func clear() { shelves = BookShelves() }
}
