/// What the car screen lists, worked out without CarPlay so it can be tested. CarPlay caps the rows one list may show,
/// across all its sections (`CPListTemplate.maximumItemCount`, which a car can lower), so rows are shared out in order.
public enum CarLists {
    /// One shelf of Discover as a car list section: which shelf, and the places in `shelf.items` of the songs it shows.
    public struct Section: Equatable, Sendable {
        public var shelf: Int
        public var rows: [Int]
    }

    /// Discover's shelves as sections: only the songs that can play, in shelf order, at most `limit` rows in all.
    /// A shelf left with no rows is dropped.
    public static func shelves(_ shelves: [Shelf], limit: Int, playable: (Track) -> Bool) -> [Section] {
        var left = max(limit, 0)
        var out: [Section] = []
        for (s, shelf) in shelves.enumerated() where left > 0 {
            let rows = Array(shelf.items.indices.filter { playable(shelf.items[$0]) }.prefix(left))
            guard !rows.isEmpty else { continue }
            out.append(Section(shelf: s, rows: rows))
            left -= rows.count
        }
        return out
    }

    /// The queue from the playing song on, at most `limit` rows: places in a queue of `count` songs playing `index`.
    public static func queue(count: Int, index: Int, limit: Int) -> Range<Int> {
        guard index >= 0, index < count, limit > 0 else { return 0..<0 }
        return index..<min(count, index + limit)
    }
}
