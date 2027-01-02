import Foundation
import Observation
import Security
import TapeDeckKit
import UIKit

/// Who is signed in to which server. The address lives in UserDefaults; the token lives in the keychain.
@MainActor @Observable
final class Session {
    private(set) var client: Client?
    private(set) var account: String?
    /// Songs turned down on this phone since it opened ("Don't recommend this"): Home drops them at once.
    /// Each with whether it was liked before, so taking it back gives the like back too.
    var turnedDown: [String: Bool] = [:]
    /// Hearts tapped on this phone, the same on every page. Those that still wait to be sent are here after a restart too.
    var hearts = Hearts()
    /// Goes up when plays are taken out of the listening history on this phone: Home is made from them, so it starts over.
    private(set) var clears = 0
    func playsCleared() {
        HomeFeedCache.clear()
        clears += 1
    }
    /// What this phone last told the server it plays; nil: nothing (`BackroomsLink`). Signing out takes back only that.
    @ObservationIgnored var told: NowPlaying?
    /// Where they are in a book, for the server's last word from this sign-in (`Player.lastPlaces`).
    @ObservationIgnored var lastPlaces: () -> [BookReport] = { [] }

    /// What this server can do beyond the older ones (`/api/health` "features"). A page that needs one shows nothing without it.
    enum Feature: String {
        case flows, songBridge = "song_bridge", smartRepeat = "smart_repeat", tasteExclusions = "taste_exclusions", tasteBlocklist = "taste_blocklist"
    }
    /// The server's last answer; nil before the first one.
    private(set) var server: Health?
    func has(_ feature: Feature) -> Bool { demoFeed != nil || server?.hasFeature(feature.rawValue) == true }

    /// Asks the server what it can do. Without an answer the last one stays.
    func askServer() async {
        guard demoFeed == nil, let client, let said = try? await client.health().answer, self.client?.base == client.base else { return }
        server = said
    }

    static let addressKey = "server-address"
    static let accountKey = "account"

    /// Debug builds launched with `-TapedeckDemo`: signed in as "demo", showing the Mac app's recorded feed and
    /// loading covers straight from their source. For designing and screenshots without a server or a password.
    private(set) var demoFeed: Feed?
    /// Demo mode's answer to "who is signed in": the Mac app's recorded one.
    private var demoWho: WhoAmI?

    init() {
        // Play reports made offline go out when the app comes back to the foreground.
        _ = NotificationCenter.default.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { _ in
            Task { await Outbox.app.flush() }
        }
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-TapedeckDemo") {
            let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().deletingLastPathComponent()
            let file = repo.appendingPathComponent("player/core/tests/fixtures/feed_public.json")
            if let data = try? Data(contentsOf: file), var feed = try? Client.decoder.decode(Feed.self, from: data) {
                AurralDemo.plainCover(&feed)
                // The recording is from before "Start with a song": a few of its songs stand in.
                if feed.startWithSong.isEmpty { feed.startWithSong = Array(AurralDemo.songs(feed).prefix(6)) }
                demoFeed = feed
                demoWho = (try? Data(contentsOf: file.deletingLastPathComponent().appendingPathComponent("whoami_public.json")))
                    .flatMap { try? Client.decoder.decode(WhoAmI.self, from: $0) }
                client = try? Client(address: "http://demo.invalid", token: "demo")
                account = "demo"
                return
            }
        }
        if ProcessInfo.processInfo.arguments.contains("-TapedeckSignedOut") { return }
        #endif
        let d = UserDefaults.standard
        if let address = d.string(forKey: Self.addressKey), let token = Keychain.read(), let c = try? Client(address: address, token: token) {
            client = c
            account = d.string(forKey: Self.accountKey)
            startOutbox()
        }
    }

    /// Play reports go out as this account, and only this account's reports go out. The server address is part of the key,
    /// so the same name on another server is another account.
    private func startOutbox() {
        guard let client else { return }
        let who = "\(client.base.absoluteString) \(account ?? "")"
        Outbox.app.setAccount(who, sender: client)
        hearts = Hearts(waiting: Outbox.app.pending, account: who)
        Task { await Outbox.app.flush() }
    }

    var signedIn: Bool { client?.token != nil }

    /// The account and its scope, as the server knows them. nil when the server can't be asked.
    func whoami() async -> WhoAmI? {
        if demoFeed != nil { return demoWho }
        return try? await client?.whoami()
    }

    /// Typed sign-in: check the address, then log in. Throws an error a person can read.
    func signIn(address: String, username: String, password: String) async throws {
        let c = try await Client(address: address).health().at
        let login = try await c.login(username: username, password: password)
        begin(login, at: c, address: address, account: login.account ?? username)
    }

    /// Scanned sign-in: the Mac's "Pair a phone" code, read by this app's own camera. Check the server the code names,
    /// claim the code there, then sign in exactly as a typed sign-in does.
    func signIn(pairing link: PairLink) async throws {
        let c = try await Client(address: link.server).health().at
        let login = try await c.claimPairCode(link.code)
        begin(login, at: c, address: link.server, account: login.account ?? login.username ?? "")
    }

    /// Keep a new session and start using it. Both sign-in paths end here.
    private func begin(_ login: Login, at c: Client, address: String, account name: String) {
        // Downloads and searches belong to one account on one server. A 401 keeps them for the same person signing back in, so a
        // different account or server clears them here, before anything of the new account is stored. The server is
        // compared as an address, so "192.168.1.20:4540" typed and "http://192.168.1.20:4540" scanned are one server.
        let d = UserDefaults.standard
        if d.string(forKey: Self.accountKey) != name || !Client.names(d.string(forKey: Self.addressKey), c.base) {
            DownloadStore.shared.removeAll()
            _ = RecentSearches.clear()
        }
        Keychain.write(login.token)
        // As typed, unless the server sent this phone on to its https address.
        d.set(Client.names(address, c.base) ? address : c.base.absoluteString, forKey: Self.addressKey)
        d.set(name, forKey: Self.accountKey)
        client = c.with(token: login.token)
        account = name
        startOutbox()
    }

    /// This phone forgets the account at once. The server hears of it after that, if it can be reached: at an address that
    /// gives no answer, each of these requests takes over a minute to fail.
    func signOut() async {
        guard let old = client else { return }
        let playing = told   // `BackroomsLink` forgets it once nobody is signed in
        let places = lastPlaces()
        // The phone may be locked right after this, and iOS would stop the app before the server has heard of it.
        let app = UIApplication.shared
        var background = UIBackgroundTaskIdentifier.invalid
        let end = { @MainActor in
            if background != .invalid { app.endBackgroundTask(background) }
            background = .invalid
        }
        background = app.beginBackgroundTask { MainActor.assumeIsolated { end() } }
        defer { end() }
        Keychain.delete()
        DownloadStore.shared.removeAll()   // songs saved for this account don't stay for the next one
        SongStarts.shared.clear()          // they hold its token, and in the car there is no window whose player would clear them
        _ = RecentSearches.clear()         // nor what they searched for and heard
        BookStore.shared.clear()
        HomeFeedCache.clear()
        UserDefaults.standard.removeObject(forKey: Self.accountKey)
        client = nil
        account = nil
        server = nil
        turnedDown = [:]
        hearts = Hearts()
        await Outbox.app.flush()   // what this account played, while its token still works
        for place in places { try? await old.keepPlace(place, timeout: 5) }   // a slow Audiobookshelf may not hold up the logout
        try? await old.logout(playing: playing)   // friends stop seeing this phone's song
        if client == nil { Outbox.app.setAccount(nil, sender: nil) }   // unless someone signed in meanwhile
    }

    /// The server dropped this session (401): forget the token, keep the address for the next sign-in.
    func signedOut() {
        SongStarts.shared.clear()
        HomeFeedCache.clear()
        BookStore.shared.clear()
        Keychain.delete()
        client = nil
        server = nil
        turnedDown = [:]
        hearts = Hearts()
        Outbox.app.setAccount(nil, sender: nil)
    }

    /// Flips a song's heart at once and tells the server (`POST api/events`, "like" or "unlike") through the outbox, which
    /// keeps it while there is no connection, as it keeps the plays.
    func toggleLike(_ track: Track) {
        let was = hearts.isLiked(track)
        hearts.set(track, !was)
        guard demoFeed == nil else { return }
        Outbox.app.append(track, was ? .unlike : .like)
        Task { await Outbox.app.flush() }
    }

    var lastAddress: String { UserDefaults.standard.string(forKey: Self.addressKey) ?? "" }
}

/// The session token, kept in this device's keychain only.
enum Keychain {
    private static let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "tapedeck", kSecAttrAccount as String: "session"]

    static func read() -> String? {
        var q = query
        q[kSecReturnData as String] = true
        var out: AnyObject?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let d = out as? Data else { return nil }
        return String(data: d, encoding: .utf8)
    }

    static func write(_ token: String) {
        delete()
        var q = query
        q[kSecValueData as String] = Data(token.utf8)
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(q as CFDictionary, nil)
    }

    static func delete() {
        SecItemDelete(query as CFDictionary)
    }
}
