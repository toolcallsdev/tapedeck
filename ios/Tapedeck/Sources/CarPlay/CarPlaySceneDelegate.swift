#if TAPEDECK_CARPLAY
import CarPlay
import Observation
import TapeDeckKit
import UIKit

// The car screen, built only with TAPEDECK_CARPLAY = YES (see ios/docs/CARPLAY.md). Two tabs, Discover and Queue,
// and the system's Now Playing screen, which shows what `Player` already tells the lock screen (NowPlaying.swift) and
// sends its buttons to the same remote commands. The app has no recent, playlist or downloads pages yet, so the car
// has none either.

/// The phone app's session and player, which the car screen shares. CarPlay can launch the app with no phone screen,
/// so `TapedeckApp.init` hands them over before any scene connects.
@MainActor
enum CarPlayHub {
    static var session: Session?
    static var player: Player?
}

/// Named in the scene manifest that the CarPlay build adds to Info.plist (project.yml), so UIKit creates it by name.
@MainActor
final class CarPlaySceneDelegate: UIResponder, CPTemplateApplicationSceneDelegate, CPNowPlayingTemplateObserver {
    private var interface: CPInterfaceController?
    private let discover = CPListTemplate(title: "Discover", sections: [])
    private let queue = CPListTemplate(title: "Queue", sections: [])
    /// The Up next list pushed over Now Playing, kept current while it is on screen.
    private weak var upNext: CPListTemplate?

    private var feed: Feed?
    private var feedError: String?
    /// The token the feed was loaded with: a different one (signed in or out) loads it again.
    private var feedToken: String?
    private var feedTask: Task<Void, Never>?
    private var covers: [String: UIImage] = [:]
    /// Rows waiting for a cover that is loading.
    private var waiting: [String: [CPListItem]] = [:]

    private var session: Session? { CarPlayHub.session }
    private var player: Player? { CarPlayHub.player }

    // MARK: Connecting

    // CarPlay calls these on the main queue; the SDK's protocol isn't marked main-actor, so they say so themselves.
    nonisolated func templateApplicationScene(_ templateApplicationScene: CPTemplateApplicationScene,
                                              didConnect interfaceController: CPInterfaceController) {
        MainActor.assumeIsolated { connect(interfaceController) }
    }

    nonisolated func templateApplicationScene(_ templateApplicationScene: CPTemplateApplicationScene,
                                              didDisconnectInterfaceController interfaceController: CPInterfaceController) {
        MainActor.assumeIsolated { disconnect() }
    }

    private func connect(_ interfaceController: CPInterfaceController) {
        interface = interfaceController
        discover.tabTitle = "Discover"
        discover.tabImage = UIImage(systemName: "sparkles")
        queue.tabTitle = "Queue"
        queue.tabImage = UIImage(systemName: "list.bullet")
        queue.emptyViewTitleVariants = ["Nothing playing"]
        queue.emptyViewSubtitleVariants = ["Pick a song in Discover."]

        let nowPlaying = CPNowPlayingTemplate.shared
        nowPlaying.isUpNextButtonEnabled = true
        nowPlaying.upNextTitle = "Up next"
        nowPlaying.add(self)

        interfaceController.setRootTemplate(CPTabBarTemplate(templates: [discover, queue]), animated: false, completion: nil)
        loadFeed()
        refreshQueue()
        observe()
    }

    private func disconnect() {
        CPNowPlayingTemplate.shared.remove(self)
        feedTask?.cancel()
        interface = nil
    }

    /// Redraws when the song, play/pause or the signed-in account changes. `withObservationTracking` fires once, so
    /// each change sets up the next watch.
    private func observe() {
        guard interface != nil, let session, let player else { return }
        withObservationTracking {
            _ = session.client
            _ = player.current
            _ = player.isPlaying
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                guard let self, self.interface != nil else { return }
                if self.session?.client?.token != self.feedToken { self.loadFeed() } else { self.refreshDiscover() }
                self.refreshQueue()
                self.observe()
            }
        }
    }

    // MARK: Discover

    private func loadFeed() {
        feedTask?.cancel()
        feed = nil
        feedError = nil
        feedToken = session?.client?.token
        guard let session, session.signedIn, let client = session.client else { refreshDiscover(); return }
        if let demo = session.demoFeed { feed = demo; refreshDiscover(); return }
        refreshDiscover()
        feedTask = Task { [weak self] in
            do {
                let feed = try await client.feed()
                guard !Task.isCancelled, let self else { return }
                self.feed = feed
            } catch ClientError.unauthorized {
                guard !Task.isCancelled else { return }
                self?.session?.signedOut()   // the watch above loads the signed-out state
                return
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.feedError = (error as? ClientError)?.errorDescription ?? error.localizedDescription
            }
            self?.refreshDiscover()
        }
    }

    /// Each shelf with songs becomes a section; a tapped song plays its shelf from there, as on the phone.
    private func refreshDiscover() {
        guard let session, session.signedIn else {
            discover.emptyViewTitleVariants = ["Sign in on your iPhone"]
            discover.emptyViewSubtitleVariants = ["Open Tapedeck on your phone to connect to your server."]
            discover.updateSections([])
            return
        }
        guard let feed else {
            discover.emptyViewTitleVariants = [feedError ?? "Loading…"]
            discover.emptyViewSubtitleVariants = []
            discover.updateSections([])
            return
        }
        discover.emptyViewTitleVariants = ["Nothing to play yet"]
        discover.emptyViewSubtitleVariants = ["Play some songs on your iPhone and Discover fills up."]
        let sections = CarLists.shelves(feed.shelves, limit: CPListTemplate.maximumItemCount, playable: ShelfQueue.playable)
        discover.updateSections(sections.map { section in
            let shelf = feed.shelves[section.shelf]
            let items = section.rows.map { i in
                row(shelf.items[i]) { [weak self] in
                    guard let self, let session = self.session, let player = self.player else { return }
                    playShelf(shelf, from: i, session: session, player: player)
                    self.showNowPlaying()
                }
            }
            return CPListSection(items: items, header: shelf.title, sectionIndexTitle: nil)
        })
    }

    // MARK: Queue

    private func refreshQueue() {
        let sections = queueSections()
        queue.updateSections(sections)
        upNext?.updateSections(sections)
    }

    /// The playing song, then the songs after it. A tap on a later song plays the queue from there.
    private func queueSections() -> [CPListSection] {
        guard let player, player.current != nil else { return [] }
        let (tracks, index) = player.carQueue
        let items = CarLists.queue(count: tracks.count, index: index, limit: CPListTemplate.maximumItemCount).map { i in
            row(tracks[i]) { [weak self] in
                guard let self, let player = self.player, let client = player.client ?? self.session?.client else { return }
                if i != index { player.play(tracks, at: i, client: client, context: player.queueContextTitle) }
                self.showNowPlaying()
            }
        }
        return [CPListSection(items: items)]
    }

    nonisolated func nowPlayingTemplateUpNextButtonTapped(_ nowPlayingTemplate: CPNowPlayingTemplate) {
        MainActor.assumeIsolated {
            let list = CPListTemplate(title: "Up next", sections: queueSections())
            list.emptyViewTitleVariants = ["Nothing playing"]
            upNext = list
            interface?.pushTemplate(list, animated: true, completion: nil)
        }
    }

    // MARK: Rows

    /// A song row: cover, title, artists, and the playing marker on the song playing now.
    private func row(_ track: Track, play: @escaping () -> Void) -> CPListItem {
        let item = CPListItem(text: track.title, detailText: track.artistLine, image: track.cover.flatMap { covers[$0] })
        item.isPlaying = player?.isPlayingNow(track) ?? false
        item.playingIndicatorLocation = .trailing
        item.handler = { _, completion in
            play()
            completion()
        }
        if let cover = track.cover, covers[cover] == nil { loadCover(cover, into: item) }
        return item
    }

    /// Fetches a cover once, through the server (straight from its source in demo mode, as Discover does).
    private func loadCover(_ cover: String, into item: CPListItem) {
        if waiting[cover] != nil { waiting[cover]?.append(item); return }
        guard let session, let url = session.demoFeed != nil ? URL(string: cover) : session.client?.coverURL(cover, px: 120) else { return }
        waiting[cover] = [item]
        Task { [weak self] in
            let data = try? await URLSession.shared.data(from: url).0
            let image = data.flatMap { UIImage(data: $0) }
            guard let self else { return }
            let items = self.waiting.removeValue(forKey: cover) ?? []
            guard let image else { return }
            self.covers[cover] = image
            for item in items { item.setImage(image) }
        }
    }

    private func showNowPlaying() {
        guard let interface, interface.topTemplate !== CPNowPlayingTemplate.shared else { return }
        interface.pushTemplate(CPNowPlayingTemplate.shared, animated: true, completion: nil)
    }
}
#endif
