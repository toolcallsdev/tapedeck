import Foundation

extension Client {
    /// The song's lyrics, or nil when the server has none for it (a 404), as the Mac app's `client.rs` `lyrics`.
    public func lyrics(_ videoId: String) async throws(ClientError) -> Lyrics? {
        do {
            let found: Lyrics = try await forLookups.send(request("GET", "api/lyrics/\(videoId)"))
            return found
        } catch {
            if error == .notFound { return nil }
            throw error
        }
    }
}
