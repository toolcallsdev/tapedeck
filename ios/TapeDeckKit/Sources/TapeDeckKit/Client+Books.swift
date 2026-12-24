import Foundation

// Audiobooks and podcasts from the person's Audiobookshelf (people only; agents get 403), as the Mac app's
// `player/core/src/client.rs` calls them. An older server answers 404 (`ClientError.notFound`) to all of these. Only signing in
// asks for the server's words: the others go by the status, which says whether a place may be sent (`BookPlaces`), and
// `ClientError.aboutBooks` has the words for them.
extension Client {
    /// Longest a question about a place, or a report of one, may take. The server gives Audiobookshelf 35 seconds.
    public static let placeTimeout: TimeInterval = 45

    public func bookAccount() async throws(ClientError) -> BookAccount {
        try await send(request("GET", "api/audiobookshelf"))
    }

    /// Sign in to Audiobookshelf. `url` is its address, for someone who may choose it (`BookAccount.canChoose`), else nil.
    /// When it is refused, `.rejected` says why.
    public func connectBooks(url: String?, username: String, password: String) async throws(ClientError) -> BookAccount {
        var body = ["username": username, "password": password]
        body["url"] = url
        return try await send(request("PUT", "api/audiobookshelf", body: body), explained: true)
    }

    public func disconnectBooks() async throws(ClientError) -> BookAccount {
        try await send(request("DELETE", "api/audiobookshelf"))
    }

    public func books() async throws(ClientError) -> BookShelves {
        try await send(request("GET", "api/books"))
    }

    /// A book or an episode, with its chapters, its files and the newest place in it.
    public func book(_ id: String) async throws(ClientError) -> Book {
        try await send(request("GET", "api/books/\(Self.bookID(id))", timeout: Self.placeTimeout))
    }

    public func podcast(_ id: String) async throws(ClientError) -> Podcast {
        try await send(request("GET", "api/podcasts/\(Self.bookID(id))"))
    }

    /// Says where the listener is. When to is `BookPlaces`' decision: this is its `BookEffect.tell`.
    public func keepPlace(_ report: BookReport, timeout: TimeInterval = placeTimeout) async throws(ClientError) {
        struct Body: Encodable { let at: Double, listened: Double }
        let tenths = { (s: Double) in (s * 10).rounded() / 10 }
        var r = request("POST", "api/books/\(Self.bookID(report.bookID))/place", json: Body(at: tenths(report.at), listened: tenths(report.listened)))
        r.timeoutInterval = timeout
        let _: Done = try await send(r)
    }

    /// File `n` of a book. It holds the token, as `streamURL` does: never log or show it.
    public func bookAudioURL(_ id: String, file n: Int) -> URL {
        url("api/books/\(Self.bookID(id))/audio/\(n)", token.map { [("t", $0)] } ?? [])
    }

    /// Only what a book's or a show's id is made of (`<show>.<episode>`), so none can reach another path with the token.
    static func bookID(_ id: String) -> String {
        String(id.filter { $0.isASCII && ($0.isLetter || $0.isNumber || "-_.".contains($0)) }).trimmingCharacters(in: ["."])
    }

    /// A book's cover (`/api/books/<id>/cover?v=<version>`) comes from the server itself; nil for any other.
    func bookCoverURL(_ cover: String, px: Int) -> URL? {
        let prefix = "/api/books/"
        guard cover.hasPrefix(prefix), let mark = cover.range(of: "/cover?v=") else { return nil }
        let id = String(cover.dropFirst(prefix.count).prefix(upTo: mark.lowerBound))
        guard !id.isEmpty, Self.bookID(id) == id else { return nil }
        var q = [("v", String(cover[mark.upperBound...])), ("s", String(px))]
        if let token { q.append(("t", token)) }
        return url("api/books/\(id)/cover", q)
    }
}

extension ClientError {
    /// What to say when a book or a podcast doesn't come, in the server's own words for it, but for
    /// Settings: this app has it under Account.
    public var aboutBooks: String {
        switch self {
        case .status(409): "Sign in to Audiobookshelf again: Account, then System"
        case .status(502): "Audiobookshelf did not answer. Check that it is running"
        case .notFound: "That is not in Audiobookshelf any more"
        default: errorDescription ?? ""
        }
    }
}
