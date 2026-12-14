import Foundation

extension Client {
    /// `POST /api/pair/claim {code}` with no token: a new session for the account that made the code, like
    /// `/api/login`. 401 = wrong, used or expired code; 429 = too many wrong tries (shared with wrong passwords).
    public func claimPairCode(_ code: String) async throws(ClientError) -> Login {
        try await send(request("POST", "api/pair/claim", body: ["code": code], auth: false))
    }

    /// True when `address`, as typed or stored, names the server at `base`: "192.168.1.20:4540" and
    /// "http://192.168.1.20:4540/" are one server, so signing in to it by a scanned code keeps its downloads.
    public static func names(_ address: String?, _ base: URL) -> Bool {
        guard let address, let c = try? Client(address: address) else { return false }
        return c.base == base
    }
}
