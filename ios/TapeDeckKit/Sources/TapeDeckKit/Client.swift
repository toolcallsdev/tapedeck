import Foundation

/// What went wrong talking to the server, in words a person can read.
public enum ClientError: Error, Equatable, LocalizedError {
    case unauthorized
    case notFound
    case status(Int)
    case network(String)
    case badAddress(String)
    case decode(String)
    /// A refusal with the server's own words (`{"error": ...}`): a 400, or any refusal of a call that asks `send` for them.
    case rejected(String)

    public var errorDescription: String? {
        switch self {
        case .unauthorized: "Wrong username or password, or you were signed out."
        case .notFound: "Not found."
        case .status(let s): "The server said \(s)."
        case .network(let m): "Can't reach the server (\(m))."
        case .badAddress(let a): "That isn't a server address: \(a)"
        case .decode: "The server's answer didn't make sense. Is this a tapedeck server?"
        case .rejected(let m): m
        }
    }

    /// What to say when the server doesn't know the request at all: it is older than this app. nil: it failed otherwise.
    public func needsUpdate(to what: String) -> String? {
        self == .notFound || self == .status(405) ? "Update the server to \(what)." : nil
    }
}

/// The TapeDeck server API, as the Mac app's `player/core/src/client.rs` uses it.
/// Bearer token in the Authorization header; `?t=<token>` on stream and cover URLs, for players that can't set headers.
public struct Client: Sendable {
    public let base: URL
    public let token: String?
    let session: URLSession

    public init(address: String, token: String? = nil, session: URLSession = .shared) throws(ClientError) {
        var s = address.trimmingCharacters(in: .whitespacesAndNewlines)
        if !s.contains("://") { s = "http://" + s }
        guard var c = URLComponents(string: s), let scheme = c.scheme, ["http", "https"].contains(scheme), c.host?.isEmpty == false else {
            throw .badAddress(address)
        }
        if !c.path.hasSuffix("/") { c.path += "/" }
        guard let url = c.url else { throw .badAddress(address) }
        self.base = url
        self.token = token
        self.session = session
    }

    private static let lookups = URLSession(configuration: .default)

    /// The same server over connections of their own, for what it asks YouTube Music about: a song's length and its lyrics. Without
    /// an answer there they wait up to a minute, and iOS opens only six connections at once to a plain http server for a session.
    var forLookups: Client { session === URLSession.shared ? Client(base: base, token: token, session: Self.lookups) : self }

    /// True when a password would cross the internet unencrypted: plain http to a host that isn't on the home
    /// network (a private or loopback IP, a `.local` name or a bare name). Sign-in warns before it sends one.
    public var sendsPasswordInClear: Bool {
        guard base.scheme == "http", let host = base.host?.lowercased() else { return false }
        if host == "localhost" || isAtHome { return false }
        switch Self.ipv4(host) {
        case (127, _)?: return false
        case (100, 64...127)?: return false // Tailscale's address range: the tailnet encrypts it
        default: return true
        }
    }

    /// The host is on the home network: a private IP, a `.local` name or a bare name.
    var isAtHome: Bool {
        guard let host = base.host?.lowercased(), host != "localhost" else { return false }
        if host.hasSuffix(".local") || !host.contains(".") { return true }
        switch Self.ipv4(host) {
        case (10, _)?, (192, 168)?, (169, 254)?, (172, 16...31)?: return true
        default: return false
        }
    }

    /// The first two numbers of a host that is an IPv4 address.
    private static func ipv4(_ host: String) -> (Int, Int)? {
        let p = host.split(separator: ".").compactMap { Int($0) }
        guard p.count == 4, host.allSatisfy({ $0.isNumber || $0 == "." }) else { return nil }
        return (p[0], p[1])
    }

    public func with(token: String?) -> Client {
        Client(base: base, token: token, session: session)
    }

    private init(base: URL, token: String?, session: URLSession) {
        self.base = base; self.token = token; self.session = session
    }

    /// `path` is relative, e.g. `api/feed`.
    public func url(_ path: String, _ query: [(String, String)] = []) -> URL {
        var c = URLComponents(url: base.appendingPathComponent(path), resolvingAgainstBaseURL: false)!
        if !query.isEmpty {
            c.queryItems = query.map { URLQueryItem(name: $0.0, value: $0.1) }
            // URLComponents leaves ":" "/" "&" "=" "+" unescaped inside values; the server wants them encoded.
            c.percentEncodedQuery = query.map { "\(Self.escape($0.0))=\(Self.escape($0.1))" }.joined(separator: "&")
        }
        return c.url!
    }

    static func escape(_ s: String) -> String {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._~")
        return s.addingPercentEncoding(withAllowedCharacters: allowed) ?? s
    }

    public func streamURL(_ videoId: String) -> URL {
        url("api/stream/\(videoId)", token.map { [("t", $0)] } ?? [])
    }

    /// Cover art proxied through the server, sized `px`. A book's cover comes from the server itself.
    public func coverURL(_ cover: String, px: Int) -> URL {
        if let book = bookCoverURL(cover, px: px) { return book }
        var q = [("u", cover), ("s", String(px))]
        if let token { q.append(("t", token)) }
        return url("api/cover", q)
    }

    // MARK: requests

    func request(_ method: String, _ path: String, query: [(String, String)] = [], body: [String: String]? = nil,
                 timeout: TimeInterval = 120, auth: Bool = true) -> URLRequest {
        var r = URLRequest(url: url(path, query), timeoutInterval: timeout)
        r.httpMethod = method
        if auth, let token { r.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            r.httpBody = try? JSONSerialization.data(withJSONObject: body)
        }
        return r
    }

    /// `explained`: the page shows a refusal as it is, so one that came with the server's own words is `.rejected` with them.
    /// Without it only a 400 is; the other callers go by the status and have words of their own.
    func send<T: Decodable>(_ r: URLRequest, explained: Bool = false) async throws(ClientError) -> T {
        try await ask(r, explained: explained).0
    }

    /// `send`, with the address that answered: a redirect may have led to another one.
    private func ask<T: Decodable>(_ r: URLRequest, explained: Bool = false) async throws(ClientError) -> (T, URL?) {
        let data: Data, resp: URLResponse
        do { (data, resp) = try await session.data(for: r) } catch { throw .network(error.localizedDescription) }
        let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
        switch status {
        case 200...299:
            do { return (try Self.decoder.decode(T.self, from: data), resp.url) } catch { throw .decode(String(describing: error)) }
        case 400:
            throw .rejected(Self.words(data) ?? "The server said 400.")
        case 401: throw .unauthorized
        case 404: throw .notFound
        default:
            // Too many tries: sign-in has its own line for that one.
            if explained, status != 429, let words = Self.words(data) { throw .rejected(words) }
            throw .status(status)
        }
    }

    private static func words(_ data: Data) -> String? {
        let said = (try? JSONSerialization.jsonObject(with: data) as? [String: Any])?["error"] as? String
        return said.flatMap { $0.isEmpty ? nil : $0 }
    }

    public static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    /// No token: is there a tapedeck server at this address? A dead LAN address fails in 5 s, not a minute.
    /// Sign in with `at`: this client, or one for the https address the server sent an http request on to.
    public func health() async throws(ClientError) -> (answer: Health, at: Client) {
        do {
            let (answer, url): (Health, URL?) = try await ask(request("GET", "api/health", timeout: 5, auth: false))
            return (answer, moved(to: url))
        } catch {
            // Tapedeck never refuses this one: something else is at the address, and what it says is no reason to show.
            if case .rejected = error { throw .status(400) }
            throw error
        }
    }

    /// A password or a token sent to the http address would cross the network in plain text before it is redirected, and
    /// can get lost on the way: a POST may turn into a GET, and the Authorization header is dropped.
    private func moved(to health: URL?) -> Client {
        let path = "api/health"
        guard base.scheme == "http", let health, health.scheme == "https", health.query == nil, health.absoluteString.hasSuffix("/" + path),
              let secure = URL(string: String(health.absoluteString.dropLast(path.count))) else { return self }
        return Client(base: secure, token: token, session: session)
    }

    public func login(username: String, password: String) async throws(ClientError) -> Login {
        try await send(request("POST", "api/login", body: ["username": username, "password": password], auth: false), explained: true)
    }

    public func whoami() async throws(ClientError) -> WhoAmI {
        try await send(request("GET", "api/whoami"))
    }

    /// `tz` (minutes behind UTC) names the time-of-day row after this phone's clock, not the server's.
    public func feed(refresh: Bool = false, now: Date = Date(), timeZone: TimeZone = .current) async throws(ClientError) -> Feed {
        let tz = ("tz", String(-timeZone.secondsFromGMT(for: now) / 60))
        return try await send(request("GET", "api/feed", query: refresh ? [("refresh", "1"), tz] : [tz]))
    }

    /// End this device's session on the server. `playing`: what it last said it plays (`reportNow`). A song that still plays
    /// there is taken down first, while the token works. One that is paused, or was never put up, is not: the server keeps one
    /// song for the whole account, so "nothing plays" would take down what another device plays by now.
    public func logout(playing: NowPlaying?) async throws(ClientError) {
        if playing?.paused == false { _ = try? await reportNow(nil) }
        let _: [String: Bool]? = try? await send(request("POST", "api/logout", body: [:]))
    }
}
