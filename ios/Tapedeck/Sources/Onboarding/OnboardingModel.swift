import Foundation
import Observation
import TapeDeckKit

/// The onboarding on screen and what its steps hold (`Onboarding` and `App::onboard` in the Mac app's
/// `player/ui/src/onboard.rs`). The pick rules are `TastePicks` in TapeDeckKit.
@MainActor @Observable
final class OnboardingModel {
    private(set) var step: OnboardStep
    var taste = TastePicks()
    /// Saving the picks failed: the Done step says so.
    private(set) var seedFailed = false
    /// The picks were saved: Discover loads again when the onboarding closes.
    private(set) var seeded = false
    /// "You're all set": the feed the first shelf comes from, and the name in the title.
    private(set) var feed: Feed?
    private(set) var feedFailed = false
    private(set) var username: String?

    private let session: Session
    /// Counts searches, so the answer to an older one is dropped.
    private var searches = 0

    init(step: OnboardStep, session: Session) {
        self.step = step
        self.session = session
    }

    private var demo: Bool { session.demoFeed != nil }

    /// What the step on screen loads when it opens.
    func start() async {
        switch step {
        case .taste: await loadSuggestions()
        case .done: await enterDone(savingPicks: false)
        }
    }

    private func loadSuggestions() async {
        switch taste.suggest {
        case .idle, .failed: break
        case .loading, .ready: return
        }
        taste.suggest = .loading
        #if DEBUG
        if demo {
            taste.suggested(SystemDemo.taste())
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            let suggested = try await client.tasteSuggest()
            taste.suggested(suggested)
            let urls = suggested.artists.compactMap { $0.cover.flatMap { client.coverURL($0, px: 300) } }
            CoverLoader.shared.prefetch(urls)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            taste.suggest = .failed
        }
    }

    /// The "Find another artist" field. The search starts when typing pauses.
    func query(_ q: String) {
        guard q != taste.query else { return }
        taste.query = q
        searches += 1
        let mine = searches
        let text = q.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else {
            taste.results = nil
            return
        }
        taste.results = .loading
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            guard mine == searches else { return }
            let found = await search(text)
            guard mine == searches else { return }
            taste.results = found
        }
    }

    private func search(_ text: String) async -> TastePicks.Fetch {
        #if DEBUG
        if demo { return .ready(SystemDemo.taste().artists.filter { $0.title.localizedCaseInsensitiveContains(text) }) }
        #endif
        guard let client = session.client else { return .failed }
        do {
            return .ready(try await client.tasteArtists(matching: text))
        } catch ClientError.unauthorized {
            session.signedOut()
            return .failed
        } catch {
            return .failed
        }
    }

    /// Continue saves the picks (only if they changed); Skip leaves them as they were.
    func advance(skip: Bool) async {
        guard step == .taste, let next = step.next else { return }
        let save = !skip && taste.picks != taste.saved
        step = next
        await enterDone(savingPicks: save)
    }

    /// The first feed is built from the picks, so it is asked for once they are saved.
    private func enterDone(savingPicks: Bool) async {
        if username == nil { await loadName() }
        guard savingPicks else {
            if feed == nil { await loadFeed(refresh: false) }
            return
        }
        let picks = taste.picks
        taste.saved = picks
        if demo {
            await loadFeed(refresh: false)
            return
        }
        guard let client = session.client else { return }
        do {
            try await client.tasteSeed(picks)
            seeded = true
            await loadFeed(refresh: true)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            seedFailed = true
            taste.saved = []
            await loadFeed(refresh: false)
        }
    }

    private func loadName() async {
        if demo {
            username = session.account
            return
        }
        username = (try? await session.client?.whoami())?.username
    }

    private func loadFeed(refresh: Bool) async {
        if let demoFeed = session.demoFeed {
            feed = demoFeed
            return
        }
        guard let client = session.client else { return }
        do {
            feed = try await client.feed(refresh: refresh)
            feedFailed = false
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            feedFailed = true
        }
    }

    /// The first shelf with covers, and its first covers ("You're all set").
    var firstShelf: (shelf: Shelf, items: [Track])? {
        guard let shelf = feed?.shelves.first(where: { s in s.items.contains { $0.cover != nil } }) else { return nil }
        return (shelf, Array(shelf.items.filter { $0.cover != nil }.prefix(Th.doneCovers)))
    }
}
