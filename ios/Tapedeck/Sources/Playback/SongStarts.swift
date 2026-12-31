import Foundation
import Network
import os
import SwiftUI
import TapeDeckKit

/// Keeps the first four seconds of the songs a tap could play next: the ones on the screen, and those that follow in the queue. With
/// them on the phone a song starts at once, also on a slow network; the rest streams meanwhile (TapeDeckKit's SongStart.swift).
/// In memory only: they go with the app, and with the account.
@MainActor
final class SongStarts {
    static let shared = SongStarts()

    private var queue = StartQueue()
    private var client: Client?
    /// The signed-in server serves songs in pieces. It is remembered for the first song after a launch, before the server has said so.
    private var hasPieces = false
    private let server = StartListener()
    private var fetching: Task<Void, Never>?
    private var held = false
    private var lastAppeared = ContinuousClock.now
    /// A start has arrived: a song queued without it can be queued with it.
    var onKept: ((String) -> Void)?

    private static let serverKey = "tapedeck.pieces-server"
    /// Rows that only fly past while a list scrolls get none.
    private static let settle: Duration = .milliseconds(350)

    private let session: URLSession = {
        let c = URLSessionConfiguration.ephemeral
        c.allowsConstrainedNetworkAccess = false   // Low Data Mode: only what is played
        c.waitsForConnectivity = false
        c.timeoutIntervalForRequest = 20
        return URLSession(configuration: c)
    }()

    /// Where the player gets a song from: its kept start, else its pieces, else (an older server) the whole file.
    func url(_ id: String, client: Client) -> URL {
        use(client)
        guard hasPieces, !queue.whole.contains(id) else { return client.streamURL(id) }
        if server.has(id), let local = server.url(id) {
            queue.used(id)
            return local
        }
        return client.piecesURL(id)
    }

    /// For a song that is loaded again because `failed` didn't play: the pieces from the server after a kept start, else the whole file.
    func url(_ id: String, client: Client, insteadOf failed: URL?) -> URL {
        guard server.owns(failed) else { return client.streamURL(id) }
        server.reopen()
        return client.piecesURL(id)   // and if they fail too, it comes here again and gets the whole file
    }

    func appeared(_ id: String, client: Client) {
        use(client)
        let now = ContinuousClock.now
        queue.appeared(id, later: lastAppeared.duration(to: now) > Self.settle)
        lastAppeared = now
        fetch()
    }

    func left(_ id: String) { queue.left(id) }

    /// The songs that follow the playing one.
    func follow(_ ids: [String], client: Client) {
        use(client)
        guard queue.around != ids else { return }
        queue.around = ids
        fetch()
    }

    /// A song is about to start from the network: nothing else may take its bandwidth until it sounds.
    func hold() {
        held = true
        fetching?.cancel()
        fetching = nil
    }

    func release() {
        guard held else { return }
        held = false
        fetch()
    }

    /// iOS takes the listener's socket from an app it has put to sleep.
    func reopen() { server.reopen() }

    /// Signing out.
    func clear() {
        fetching?.cancel()
        fetching = nil
        held = false
        client = nil
        hasPieces = false
        queue = StartQueue()
        server.clear()
    }

    private func use(_ new: Client) {
        guard client?.base != new.base || client?.token != new.token else { return }
        let shown = queue.shown
        clear()
        shown.forEach { queue.appeared($0) }
        client = new
        let address = new.base.absoluteString
        hasPieces = UserDefaults.standard.string(forKey: Self.serverKey) == address
        Task {
            guard let answer = try? await new.health().answer, client?.base == new.base else { return }   // not reached: as last time
            hasPieces = answer.pieces == true
            UserDefaults.standard.set(hasPieces ? address : nil, forKey: Self.serverKey)
            fetch()
        }
    }

    /// One at a time, so that covers and the playing song keep most of a slow line.
    private func fetch() {
        guard fetching == nil, !held, hasPieces, let client, queue.next != nil else { return }
        fetching = Task { [weak self, session] in
            if self?.queue.nextFollows == false { try? await Task.sleep(for: Self.settle) }
            guard !Task.isCancelled, let self, let id = self.queue.next else { if !Task.isCancelled { self?.fetching = nil }; return }
            let found = await Self.start(client.piecesURL(id), session)
            guard !Task.isCancelled else { return }   // whoever cancelled it has moved on
            self.fetching = nil
            switch found {
            case .success(let start?):
                self.server.keep(start, for: id)
                self.queue.got(id).forEach { self.server.forget($0) }
                self.onKept?(id)
            case .success(nil): self.queue.playsWhole(id)
            case .failure(.refused): self.queue.failed(id)
            case .failure(.unreachable): return   // the next row or song tries again
            }
            self.fetch()
        }
    }

    private enum Failure: Error { case refused, unreachable }

    /// nil: the server plays this song whole.
    nonisolated private static func start(_ url: URL, _ session: URLSession) async -> Result<SongStart?, Failure> {
        enum Answer { case data(Data), redirect, whole }
        /// `.redirect`: sent on to the whole song. A Wi-Fi's sign-in page answers too, with a page or a redirect of its own; that isn't the server.
        func get(_ url: URL, piece: Bool = false) async throws(Failure) -> Answer {
            guard let (data, response) = try? await session.data(from: url, delegate: StayHere()) else { throw .unreachable }
            switch (response as? HTTPURLResponse)?.statusCode ?? 0 {
            case 200 where !data.isEmpty: return .data(data)
            case 307: return .redirect
            case 502 where piece: return .whole
            case 400...: throw .refused
            default: throw .unreachable
            }
        }
        do throws(Failure) {
            guard case .data(let text) = try await get(url) else { return .success(nil) }
            guard let plan = SongStart.plan(String(decoding: text, as: UTF8.self), at: url) else { throw .refused }
            var contents: [Data] = []
            for file in plan.files {
                switch try await get(file.url, piece: true) {
                case .data(let data): contents.append(data)
                case .whole: return .success(nil)
                case .redirect: throw .unreachable
                }
            }
            return .success(SongStart(plan: plan, contents: contents))
        } catch { return .failure(error) }
    }
}

/// A redirect leads to the whole song, megabytes that nobody asked for yet.
private final class StayHere: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest) async -> URLRequest? { nil }
}

/// Hands the kept starts to AVPlayer over http on 127.0.0.1, which only this phone can reach. The address holds a secret, because other
/// apps on the phone could ask too and the playlists hold the server's token.
private final class StartListener: @unchecked Sendable {
    private struct State {
        var files: [String: [String: Data]] = [:]
        var listener: NWListener?
        var port: UInt16?
        /// The port it had last. It comes back on that one, because the player's queue holds addresses with it.
        var again: UInt16?
        /// `listener` has been open.
        var wasOpen = false
        /// `reopen` is closing `listener`.
        var reopening = false
    }
    private let state = OSAllocatedUnfairLock(initialState: State())
    private let secret = UUID().uuidString
    private let queue = DispatchQueue(label: "tapedeck.song-starts")

    func has(_ id: String) -> Bool { state.withLock { $0.files[id] != nil } }

    func owns(_ url: URL?) -> Bool { url?.pathComponents.dropFirst().first == secret }

    /// nil until the listener is open.
    func url(_ id: String) -> URL? {
        guard let port = state.withLock({ $0.port }) else { open(); return nil }
        return URL(string: "http://127.0.0.1:\(port)/\(secret)/\(id)/\(SongStart.playlistName)")
    }

    func keep(_ start: SongStart, for id: String) {
        state.withLock { $0.files[id] = start.files }
        open()
    }

    func forget(_ id: String) { state.withLock { $0.files[id] = nil } }

    func clear() {
        let old = state.withLock { s in defer { s = State() }; return s.listener }
        old?.cancel()
    }

    /// A new listener on the same port, once the old one has let go of it.
    func reopen() {
        let old = state.withLock { s in
            s.port = nil
            s.reopening = s.listener != nil
            return s.listener
        }
        if let old { old.cancel() } else { openIfNeeded() }
    }

    private func openIfNeeded() { if state.withLock({ !$0.files.isEmpty }) { open() } }

    private func open() {
        guard state.withLock({ $0.listener == nil }) else { return }
        let parameters = NWParameters.tcp
        let again = state.withLock { $0.again }
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: again.flatMap(NWEndpoint.Port.init) ?? .any)
        parameters.allowLocalEndpointReuse = true
        parameters.acceptLocalOnly = true
        guard let new = try? NWListener(using: parameters) else { return }
        let first = state.withLock { s in
            guard s.listener == nil, !s.files.isEmpty else { return false }   // the other thread was quicker, or cleared everything
            s.listener = new
            s.wasOpen = false
            return true
        }
        guard first else { return }
        new.stateUpdateHandler = { [weak self, weak new] now in
            guard let self, let new else { return }
            switch now {
            case .ready:
                self.state.withLock { s in
                    guard s.listener === new, let port = new.port?.rawValue else { return }
                    s.port = port
                    s.again = port
                    s.wasOpen = true
                }
            case .failed, .cancelled:   // iOS took its socket, or `reopen` closed it, or its port wasn't free
                let openAgain = self.state.withLock { s in
                    guard s.listener === new else { return false }   // `clear` has forgotten it
                    let comesBack = now == .cancelled || s.wasOpen || s.reopening
                    s.listener = nil
                    s.port = nil
                    s.reopening = false
                    if comesBack { return true }
                    s.again = nil   // someone else has that port by now: any other will do, but if that fails too, leave it
                    return again != nil
                }
                if openAgain { self.openIfNeeded() }
            default: break
            }
        }
        new.newConnectionHandler = { [weak self] connection in
            guard let self else { connection.cancel(); return }
            connection.start(queue: self.queue)
            self.read(connection, Data())
        }
        new.start(queue: queue)
    }

    private func read(_ connection: NWConnection, _ before: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 8192) { [weak self] data, _, ended, error in
            guard let self, error == nil else { connection.cancel(); return }
            let request = before + (data ?? Data())
            guard let path = StartServer.path(of: request) else {
                if ended || request.count > 16_384 { connection.cancel() } else { self.read(connection, request) }
                return
            }
            let answer = StartServer.answer(path, secret: self.secret) { id in self.state.withLock { $0.files[id] } }
            connection.send(content: answer, contentContext: .finalMessage, completion: .contentProcessed { _ in connection.cancel() })
        }
    }
}

/// On a row or card that plays a song when tapped: its start is fetched while it is on the screen.
private struct KeepsStart: ViewModifier {
    @Environment(Session.self) private var session
    let id: String?
    @State private var shown: String?

    func body(content: Content) -> some View {
        content
            .onAppear { show(id) }
            .onDisappear { show(nil) }
            .onChange(of: id) { _, new in if shown != nil { show(new) } }
    }

    private func show(_ new: String?) {
        guard new != shown else { return }
        if let shown { SongStarts.shared.left(shown) }
        shown = nil
        guard let new, session.demoFeed == nil, let client = session.client, DownloadStore.shared.file(for: new) == nil else { return }
        shown = new
        SongStarts.shared.appeared(new, client: client)
    }
}

extension View {
    func keepsStart(of track: Track) -> some View {
        let plays = track.kind == .song && QueueController.playable(track)
        return modifier(KeepsStart(id: plays ? track.videoId : nil))
    }
}
