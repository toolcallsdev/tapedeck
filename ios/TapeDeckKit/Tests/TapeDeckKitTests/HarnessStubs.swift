import Foundation
import TapeDeckKit

let AVAudioSessionInterruptionTypeKey = "type", AVAudioSessionInterruptionOptionKey = "options", AVAudioSessionRouteChangeReasonKey = "reason"
final class AVAudioSession: @unchecked Sendable {
    enum InterruptionType: UInt { case ended = 0, began = 1 }
    struct InterruptionOptions: OptionSet { let rawValue: UInt; static let shouldResume = InterruptionOptions(rawValue: 1) }
    enum RouteChangeReason: UInt { case unknown = 0, oldDeviceUnavailable = 2 }
    enum Category { case playback }
    enum Mode { case `default` }
    enum Policy { case longFormAudio }
    struct SetActiveOptions: OptionSet { let rawValue: UInt; static let notifyOthersOnDeactivation = SetActiveOptions(rawValue: 1) }
    enum Port { case airPlay, speaker }
    struct Output { let portType: Port }
    struct Route { let outputs: [Output] }
    static let interruptionNotification = Notification.Name("i"), mediaServicesWereResetNotification = Notification.Name("m")
    static let routeChangeNotification = Notification.Name("r")
    static func sharedInstance() -> AVAudioSession { AVAudioSession() }
    var currentRoute: Route { Route(outputs: [Output(portType: .speaker)]) }
    func setCategory(_ c: Category, mode: Mode, policy: Policy) throws {}
    func setActive(_ on: Bool, options: SetActiveOptions = []) throws {}
}
final class MPMediaItemArtwork {}
@MainActor final class DownloadStore {
    static let shared = DownloadStore()
    var files: [String: URL] = [:]
    func file(for id: String) -> URL? { files[id] }
    func remove(_ id: String) { files[id] = nil }
}
extension Player {
    var editableQueue: QueueController? { queue as? QueueController }
    func loadArtwork() {}
    func updateNowPlaying() {}
    func clearNowPlaying() {}
    func setupRemoteCommands() {}
}

/// The pretend server: what each path answers. A nil answer: nothing is listening.
final class HarnessProtocol: URLProtocol, @unchecked Sendable {
    nonisolated(unsafe) static var answer: (String) -> (Int, String)? = { _ in nil }
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        guard let (code, body) = Self.answer(request.url!.path) else {
            client?.urlProtocol(self, didFailWithError: URLError(.cannotConnectToHost)); return
        }
        client?.urlProtocol(self, didReceive: HTTPURLResponse(url: request.url!, statusCode: code, httpVersion: nil, headerFields: nil)!, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}
let harnessSession: URLSession = {
    let c = URLSessionConfiguration.ephemeral
    c.protocolClasses = [HarnessProtocol.self]
    return URLSession(configuration: c)
}()

/// Behaves as an AVQueuePlayer was seen to: a finished item goes when another waits behind it, and a failed current item is dropped at once.
@MainActor final class FakeDeck: MusicDeck {
    struct Item { let id: String; var end: Double? }
    var items: [Item] = []
    var made: [String] = []
    var playing = false, ready = false, time = 0.0
    var volume: Float = 1
    var isPlaying: Bool { playing }
    var isReady: Bool { ready }
    var currentID: String? { items.first?.id }
    var queuedID: String? { items.dropFirst().first?.id }
    var itemTime: Double { time }
    var itemDuration: Double? { items.first.flatMap { $0.end ?? (ready ? 430 : nil) } }
    var pausesAtEnd = true
    var onTick: ((Double) -> Void)?
    var onItemEnd: ((String) -> Void)?
    var onFailed: ((String) -> Void)?
    var onBoundary: (() -> Void)?
    func setBoundary(at seconds: Double?) {}
    func load(_ song: DeckSong) { items = []; playing = false; ready = false; time = 0; add(song) }
    func enqueue(_ song: DeckSong) { add(song) }
    private func add(_ song: DeckSong) { items.append(Item(id: song.id, end: song.end)); made.append(song.id) }
    func clearQueued() { items = Array(items.prefix(1)) }
    func play() { playing = true }
    func pause() { playing = false }
    func seek(to seconds: Double) { time = seconds }
    func setEnd(_ seconds: Double, of id: String) { for i in items.indices where items[i].id == id { items[i].end = seconds } }
    func clear() { items = []; playing = false; ready = false; time = 0 }

    func tick(_ t: Double) { time = t; ready = true; onTick?(t) }
    func finish() {
        let id = items[0].id
        if !pausesAtEnd { items.removeFirst(); time = 0; ready = false }
        onItemEnd?(id)
    }
    enum Order { case failureFirst, moveFirst, tickFirst }
    /// The current item's request fails.
    func breakCurrent(_ order: Order = .moveFirst) {
        let id = items[0].id
        if order == .failureFirst { onFailed?(id); return }
        items.removeFirst(); time = 0; ready = false
        if order == .moveFirst { onItemEnd?(id) } else if !items.isEmpty { tick(0.1) }
    }
}
