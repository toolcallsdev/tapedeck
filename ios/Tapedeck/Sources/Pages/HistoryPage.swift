import SwiftUI
import TapeDeckKit

/// History: what this account played, by day. A copy of the Mac app's `player/ui/src/view/history.rs`: day labels,
/// then rows with the cover, the title and artist, the event as a chip and the local time. The Mac removes an entry
/// with a button that shows under the pointer; here a row is swiped away.
struct HistoryPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var list: [HistoryEntry]?
    @State private var error: String?
    @State private var notice: String?
    /// "Clear history" was tapped once; the second tap clears.
    @State private var confirming = false
    @State private var disarm: Task<Void, Never>?

    private struct Row: Identifiable {
        let id: String
        let day: String?
        let entry: HistoryEntry?
    }

    var body: some View {
        VStack(spacing: 0) {
            ProfileUI.PageHead(title: "History", sub: "What you played. Genius learns from it.") {
                ProfileUI.PillButton(icon: .trash, label: confirming ? "Tap again to clear" : "Clear history", kind: .ghostDanger,
                                     small: true, action: list?.isEmpty == false ? { clear() } : nil)
                    .padding(.vertical, -(Th.minTap - Th.buttonSmH) / 2)
                    .accessibilityIdentifier("history-clear")
            }
            if let notice {
                ProfileUI.Notice(message: notice).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s12)
            }
            content
        }
        .task { await load() }
    }

    @ViewBuilder private var content: some View {
        if let list, list.isEmpty {
            ProfileUI.Empty(icon: .clockBack, title: "Nothing played yet", line: "Songs you play show up here, by day.")
                .padding(.bottom, Th.emptyLift)
                .frame(maxHeight: .infinity)
        } else if let list {
            rows(list)
        } else if let error {
            Failure(message: error) {
                self.error = nil
                Task { await load() }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ProfileUI.SkeletonRows().padding(.horizontal, Th.pageInset390)
            Spacer(minLength: 0)
        }
    }

    private func rows(_ list: [HistoryEntry]) -> some View {
        let lines: [Row] = HistoryEntry.lines(list, now: Date().timeIntervalSince1970).map { line in
            switch line {
            case .day(let label): return Row(id: "day \(label)", day: label, entry: nil)
            case .entry(let k): return Row(id: "entry \(list[k].id)", day: nil, entry: list[k])
            }
        }
        return List {
            ForEach(lines) { line in
                Group {
                    if let day = line.day {
                        dayLabel(day)
                    } else if let e = line.entry {
                        entryRow(e)
                    }
                }
                .listRowInsets(EdgeInsets(top: 0, leading: Th.pageInset390, bottom: 0, trailing: Th.pageInset390))
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .contentMargins(.bottom, Th.capsuleClearance390, for: .scrollContent)
        .refreshable { await load() }
    }

    /// `.day`: 36 pt high, the label at the bottom with 8 pt under it.
    private func dayLabel(_ day: String) -> some View {
        Text(day).style(Th.label, Th.text3)
            .padding(.bottom, Th.s8)
            .frame(maxWidth: .infinity, minHeight: Th.dayLabel, alignment: .bottomLeading)
            .accessibilityAddTraits(.isHeader)
    }

    private func entryRow(_ e: HistoryEntry) -> some View {
        Button { play(e) } label: {
            ProfileUI.PlayedRow(cover: e.cover, title: e.title, artist: e.artist ?? "",
                                playing: e.videoId != nil && player.current?.videoId == e.videoId) {
                ProfileUI.ToneChip(label: e.chip.label, tone: e.chip.tone)
                Text(PlayedWhen.clock(e.ts, offset: PlayedWhen.utcOffset(e.ts))).style(Th.num, Th.text3)
            }
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .swipeActions(edge: .trailing, allowsFullSwipe: true) {
            Button(role: .destructive) { remove(e) } label: { Text("Remove") }
        }
    }

    private func play(_ e: HistoryEntry) {
        guard let client = session.client, ShelfQueue.playable(e.track) else { return }
        player.play([e.track], at: 0, client: client)
    }

    // MARK: the server

    private var demo: Bool {
        #if DEBUG
        return session.demoFeed != nil
        #else
        return false
        #endif
    }

    private func load() async {
        confirming = false
        #if DEBUG
        if let feed = session.demoFeed { list = ProfileDemo.history(from: feed); return }
        #endif
        guard let client = session.client else { return }
        do {
            list = try await client.history(limit: Th.historyLimit)
            error = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            // A list already on screen stays; the reason goes above it.
            if list == nil { self.error = ProfileUI.words(error) } else { notice = ProfileUI.words(error) }
        }
    }

    /// Takes the entry off the list at once, then tells the server.
    private func remove(_ e: HistoryEntry) {
        withAnimation { list = list?.filter { $0.id != e.id } }
        confirming = false
        change { try await $0.removeHistory(id: e.id) }
    }

    private func clear() {
        disarm?.cancel()
        guard confirming else {
            confirming = true
            disarm = Task {
                do { try await Task.sleep(for: .seconds(5)) } catch { return }
                confirming = false
            }
            return
        }
        confirming = false
        list = []
        change { try await $0.removeHistory() }
    }

    private func change(_ call: @escaping (Client) async throws -> Int) {
        guard !demo, let client = session.client else { return }
        Task {
            do {
                _ = try await call(client)
                notice = nil
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                // Show the server's list again, and say why the change did not stick.
                notice = "History not changed: \(ProfileUI.words(error))"
                await load()
            }
        }
    }
}
