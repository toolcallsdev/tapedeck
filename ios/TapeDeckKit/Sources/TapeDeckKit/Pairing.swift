import Foundation

/// What the Mac's "Pair a phone" QR code holds (`pair_login_link` in `player/core/src/backrooms.rs`):
/// `tapedeck://pair-login?server=<URL-encoded server address>&code=<code>`. It never carries a token or a password.
/// The app reads it only from its own camera. Its tapedeck:// link handler (`DeepLink`) refuses pair-login, so no other
/// app can hand it one.
public struct PairLink: Equatable, Sendable {
    /// The server address, `http` or `https`, with no trailing slash.
    public let server: String
    /// 12 characters from `alphabet`, uppercase, with the dashes and spaces of `XXXX-XXXX-XXXX` taken out.
    public let code: String

    /// The server's code alphabet (`docs/api.md`): no I, O, 0 or 1.
    public static let alphabet = Set("ABCDEFGHJKLMNPQRSTUVWXYZ23456789")

    /// nil for anything that isn't exactly a pair-login link with a server address and a well-formed code.
    public init?(_ raw: String) {
        guard raw.utf8.count <= 4096, !raw.unicodeScalars.contains(where: { $0.value < 0x20 || $0.value == 0x7F }),
              let mark = raw.firstIndex(of: "?") else { return nil }
        let head = raw[..<mark].lowercased()
        guard head == "tapedeck://pair-login" || head == "tapedeck://pair-login/",
              var q = Self.form(String(raw[raw.index(after: mark)...])),
              let server = q.removeValue(forKey: "server"), let code = q.removeValue(forKey: "code"), q.isEmpty
        else { return nil }

        let s = server.hasSuffix("/") ? String(server.dropLast()) : server
        guard let c = URLComponents(string: s), let scheme = c.scheme?.lowercased(), ["http", "https"].contains(scheme),
              c.host?.isEmpty == false, c.user == nil, c.password == nil, c.query == nil, c.fragment == nil,
              !s.contains(where: \.isWhitespace)
        else { return nil }

        let k = code.filter { $0 != "-" && $0 != " " }.uppercased()
        guard k.count == 12, k.allSatisfy(Self.alphabet.contains) else { return nil }
        self.server = s
        self.code = k
    }

    /// A query string as `application/x-www-form-urlencoded`, the way the Mac's `form_urlencoded` writes it: `+` is a
    /// space, `%XX` a byte. nil when a pair has no `=`, a key comes twice or an escape is broken.
    static func form(_ query: String) -> [String: String]? {
        var out: [String: String] = [:]
        for pair in query.split(separator: "&", omittingEmptySubsequences: false) {
            guard let eq = pair.firstIndex(of: "=") else { return nil }
            let decode = { (s: Substring) in s.replacingOccurrences(of: "+", with: " ").removingPercentEncoding }
            guard let key = decode(pair[..<eq]), let value = decode(pair[pair.index(after: eq)...]), !key.isEmpty,
                  out.updateValue(value, forKey: key) == nil
            else { return nil }
        }
        return out
    }
}

/// The scanner's lines, in words a person can read.
public enum PairText {
    public static let notACode = "That isn't a Tapedeck pairing code."
    public static let cameraDenied = "Tapedeck can't use the camera. Allow it in Settings."
    public static let noCamera = "This phone has no camera Tapedeck can use."

    /// Why claiming a scanned code at `server` failed.
    public static func claimFailed(_ e: ClientError, server: String) -> String {
        switch e {
        case .unauthorized: "That code is wrong, used or expired. Make a new one on the Mac."
        case .status(429): "Too many tries. Wait 10 minutes."
        case .rejected(let m): m
        case .network: noAnswer("No tapedeck server at \(server)", from: server)
        case .decode, .notFound, .badAddress: "No tapedeck server at \(server)"
        case .status: e.errorDescription ?? "The server said no."
        }
    }

    /// `line`, and for an address at home where to allow the local network: iOS doesn't tell an app that it may not use it, the
    /// server just never answers.
    public static func noAnswer(_ line: String, from address: String) -> String {
        guard (try? Client(address: address))?.isAtHome == true else { return line }
        return line + ". If your phone is on the same Wi-Fi, check that Tapedeck is turned on in Settings > Privacy & Security > Local Network."
    }
}
