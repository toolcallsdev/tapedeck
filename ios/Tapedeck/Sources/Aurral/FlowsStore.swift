import Observation
import SwiftUI
import TapeDeckKit

/// The person's Flows and the starter templates. One for the whole app: the Flows page, a Flow's own page and Your
/// Library show the same list.
@MainActor @Observable
final class FlowsStore {
    static let shared = FlowsStore()

    private(set) var flows: [FlowSummary]?
    private(set) var templates: [FlowTemplate] = []
    private(set) var failure: String?
    /// The template being turned into a Flow right now: the server picks its songs first, which takes a few seconds.
    private(set) var making: String?

    @ObservationIgnored private var token: String?
    @ObservationIgnored private var reads = 0

    func load(_ session: Session) async {
        if session.client?.token != token {
            token = session.client?.token
            flows = nil; templates = []; failure = nil; making = nil
        }
        #if DEBUG
        if session.demoFeed != nil {
            if flows == nil { flows = AurralDemo.flows(session).map(Self.row); templates = AurralDemo.templates }
            return
        }
        #endif
        guard let client = session.client else { return }
        reads += 1
        let read = reads
        do {
            let answer = try await client.flows()
            guard read == reads, token == client.token else { return }
            flows = answer.flows
            templates = answer.templates
            failure = nil
        } catch ClientError.unauthorized {
            if session.client?.token == client.token { session.signedOut() }
        } catch {
            guard !Task.isCancelled, read == reads, token == client.token else { return }
            failure = libraryError(error).errorDescription
        }
    }

    /// Makes a Flow from a template. Its words when it fails; the new Flow's id when it works.
    func make(from template: FlowTemplate, session: Session) async -> Result<FlowDetail, FlowFailure> {
        guard making == nil else { return .failure(FlowFailure("One Flow at a time.")) }
        making = template.id
        defer { making = nil }
        #if DEBUG
        if session.demoFeed != nil {
            let made = AurralDemo.flow(session, id: "fl-demo-\(template.id)", name: template.name, recipe: template.recipe)
            heard(made)
            return .success(made)
        }
        #endif
        return await ask(session) { try await $0.createFlow(template: template.id) }
    }

    func make(_ recipe: FlowRecipe, session: Session) async -> Result<FlowDetail, FlowFailure> {
        #if DEBUG
        if session.demoFeed != nil {
            let made = AurralDemo.flow(session, id: "fl-demo-\((flows ?? []).count)", name: recipe.name, recipe: recipe)
            heard(made)
            return .success(made)
        }
        #endif
        return await ask(session) { try await $0.createFlow(recipe) }
    }

    func open(_ id: String, session: Session) async -> Result<FlowDetail, FlowFailure> {
        #if DEBUG
        if session.demoFeed != nil {
            let row = flows?.first { $0.id == id }
            return .success(AurralDemo.flow(session, id: id, name: row?.name ?? "Discover Weekly", recipe: row?.recipe ?? FlowRecipe()))
        }
        #endif
        return await ask(session) { try await $0.flow(id) }
    }

    func change(_ id: String, to recipe: FlowRecipe, session: Session) async -> Result<FlowDetail, FlowFailure> {
        #if DEBUG
        if session.demoFeed != nil {
            let made = AurralDemo.flow(session, id: id, name: recipe.name, recipe: recipe)
            heard(made)
            return .success(made)
        }
        #endif
        return await ask(session) { try await $0.updateFlow(id, recipe: recipe) }
    }

    func refresh(_ id: String, session: Session) async -> Result<FlowDetail, FlowFailure> {
        #if DEBUG
        if session.demoFeed != nil { return await open(id, session: session) }
        #endif
        return await ask(session) { try await $0.refreshFlow(id) }
    }

    /// The server's words when it won't; nil when the Flow is gone.
    func delete(_ id: String, session: Session) async -> String? {
        if session.demoFeed == nil {
            guard let client = session.client else { return nil }
            do { try await client.deleteFlow(id) } catch ClientError.unauthorized {
                session.signedOut()
                return nil
            } catch ClientError.notFound {   // deleted somewhere else: gone is what was asked for
            } catch { return libraryError(error).errorDescription ?? "Try again." }
        }
        reads += 1
        withAnimation { flows?.removeAll { $0.id == id } }
        return nil
    }

    /// Keeps the songs a Flow has now as a playlist. The playlist's name, or why not.
    func save(_ id: String, name: String, session: Session) async -> Result<String, FlowFailure> {
        if session.demoFeed != nil { return .success(name) }
        guard let client = session.client else { return .failure(FlowFailure("You were signed out.")) }
        do {
            let made = try await client.saveFlow(id, name: name)
            await PlaylistsModel.shared.loadLists()
            return .success(made.name)
        } catch ClientError.unauthorized {
            session.signedOut()
            return .failure(FlowFailure("You were signed out."))
        } catch { return .failure(FlowFailure(error)) }
    }

    private func ask(_ session: Session, _ call: (Client) async throws -> FlowDetail) async -> Result<FlowDetail, FlowFailure> {
        guard let client = session.client else { return .failure(FlowFailure("You were signed out.")) }
        do {
            let flow = try await call(client)
            if token == client.token { heard(flow) }
            return .success(flow)
        } catch ClientError.unauthorized {
            if session.client?.token == client.token { session.signedOut() }
            return .failure(FlowFailure("You were signed out."))
        } catch { return .failure(FlowFailure(error)) }
    }

    /// The list's row follows what a Flow's own answer said.
    private func heard(_ flow: FlowDetail) {
        reads += 1   // a list asked for before this is older
        let row = Self.row(flow)
        guard flows != nil else { return }
        if let i = flows?.firstIndex(where: { $0.id == flow.id }) { flows?[i] = row } else { flows?.insert(row, at: 0) }
    }

    private static func row(_ f: FlowDetail) -> FlowSummary {
        FlowSummary(id: f.id, name: f.name, count: f.tracks.count, covers: f.covers, refreshedAt: f.refreshedAt, recipe: f.recipe)
    }
}

struct FlowFailure: Error {
    let words: String
    init(_ words: String) { self.words = words }
    init(_ error: any Error) { words = libraryError(error).errorDescription ?? "Try again." }
}

enum FlowText {
    /// The mix's sources, in the order the editor lists them.
    static let sources: [(key: WritableKeyPath<FlowMixWeights, Double>, name: String, line: String)] = [
        (\.discover, "Discover", "New songs near what you play"),
        (\.library, "Your library", "Artists you already keep"),
        (\.trending, "Trending", "The charts, your kind of artist first"),
        (\.artistsTags, "Artists and tags", "The artists and tags below"),
        (\.newReleases, "New releases", "Fresh from artists you play"),
        (\.favorites, "Favorites", "Songs you love, least recent first"),
    ]

    /// "Discover 50%, Artists and tags 30%, New releases 20%".
    static func mix(_ m: FlowMixWeights) -> String {
        sources.filter { m.percent($0.key) > 0 }.sorted { m.percent($0.key) > m.percent($1.key) }
            .map { "\($0.name) \(m.percent($0.key))%" }.joined(separator: ", ")
    }

    /// What else narrows it: "Synth-pop, from 1980, deeper cuts".
    static func filters(_ r: FlowRecipe) -> String? {
        var parts = r.seedArtists + r.includeTags + r.skipTags.map { "no \($0)" }
        switch (r.yearMin, r.yearMax) {
        case (let a?, let b?): parts.append(a == b ? String(a) : "\(a) to \(b)")
        case (let a?, nil): parts.append("from \(a)")
        case (nil, let b?): parts.append("up to \(b)")
        default: break
        }
        if r.deeperCuts { parts.append("deeper cuts") }
        if r.excludeFromTaste { parts.append("outside your taste profile") }
        return parts.isEmpty ? nil : parts.joined(separator: ", ")
    }

    static func songs(_ n: Int) -> String { "\(n) \(n == 1 ? "song" : "songs")" }

    /// "Refreshed today", "Refreshed 3 days ago".
    static func refreshed(_ at: Double?) -> String? {
        guard let at else { return nil }
        let day = Date(timeIntervalSince1970: at), calendar = Calendar.current
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: day), to: calendar.startOfDay(for: Date())).day ?? 0
        return days <= 0 ? "Refreshed today" : days == 1 ? "Refreshed yesterday" : "Refreshed \(days) days ago"
    }

    static func symbol(_ template: String?) -> String {
        switch template {
        case "discover-weekly": "sparkles"
        case "release-radar": "dot.radiowaves.left.and.right"
        case "library-blend": "books.vertical.fill"
        case "listening-history": "clock.arrow.circlepath"
        case "trending-mix": "chart.line.uptrend.xyaxis"
        default: "water.waves"
        }
    }
}
