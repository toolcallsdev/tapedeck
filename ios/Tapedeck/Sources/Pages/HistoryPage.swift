import SwiftUI
import TapeDeckKit

/// History: what this account played, by day. A copy of the Mac app's `player/ui/src/view/history.rs`: day labels,
/// then rows with the cover, the title, the event and the local time. The Mac shows the event as a chip beside the
/// time; at phone width that cut the titles short, so the event leads the line under the title, in the chip's
/// colour, before the artist. The Mac removes an entry with a button that shows under the pointer; here a row is
/// swiped away.
struct HistoryPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var list: [HistoryEntry]?
    @State private var error: String?
    @State private var notice: String?
    /// "Clear history" was tapped once; the second tap clears.
    @State private var confirming = false

    private struct Row: Identifiable {
        let id: String
        let day: String?
        let entry: HistoryEntry?
    }

    var body: some View {
        VStack(spacing: 0) {
            if let notice {
                ProfileUI.Notice(message: notice).padding(.horizontal, DS.inset).padding(.bottom, 12)
            }
            content
        }
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button("Clear history", systemImage: "trash", role: .destructive) { confirming = true }
                        .disabled(list?.isEmpty != false)
                } label: {
                    Image(systemName: "ellipsis").font(.system(size: 17, weight: .bold))
                }
                .accessibilityLabel("More")
                .accessibilityIdentifier("history-more")
            }
        }
        .confirmationDialog("Clear your listening history?", isPresented: $confirming, titleVisibility: .visible) {
            Button("Clear history", role: .destructive) { clear() }
        } message: {
            Text("This also resets what your recommendations learned from it.")
        }
        .task { await load() }
    }

    @ViewBuilder private var content: some View {
        if let list, list.isEmpty {
            DSEmpty(symbol: "clock.arrow.circlepath", title: "Nothing played yet", message: "Songs you play show up here, by day.")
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
            LoadingDots().padding(.top, 48)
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
                .listRowInsets(EdgeInsets(top: 0, leading: DS.inset, bottom: 0, trailing: DS.inset))
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .contentMargins(.bottom, Th.s24, for: .scrollContent)
        .refreshable { await load() }
    }

    /// A day's heading: 20 pt bold, as Spotify's section titles.
    private func dayLabel(_ day: String) -> some View {
        Text(day).font(DS.sectionTitle).foregroundStyle(DS.text)
            .padding(.top, 16).padding(.bottom, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }

    /// Two lines (title, then artist with a small mark for a like, dislike or skip), and the time at the right in 13 pt grey.
    private func entryRow(_ e: HistoryEntry) -> some View {
        let playing = e.videoId != nil && player.current?.videoId == e.videoId
        let mark = Self.mark(e.chip.tone)
        return Button { play(e) } label: {
            HStack(spacing: 12) {
                Cover(url: e.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
                VStack(alignment: .leading, spacing: 2) {
                    Text(e.title).font(DS.rowTitle).foregroundStyle(playing ? DS.accent : DS.text).lineLimit(1)
                    HStack(spacing: 5) {
                        if let mark { Image(systemName: mark.symbol).font(.system(size: 11, weight: .semibold)).foregroundStyle(mark.color) }
                        Text((e.artist ?? "").isEmpty ? (e.album ?? "Song") : e.artist ?? "").font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(Self.time(e.ts)).font(DS.caption).foregroundStyle(DS.text2)
            }
            .frame(minHeight: DS.rowPitch)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressMedia))
        .accessibilityElement(children: .combine)
        .swipeActions(edge: .trailing, allowsFullSwipe: true) {
            Button(role: .destructive) { remove(e) } label: { Text("Remove") }
        }
    }

    private static func time(_ ts: Double) -> String {
        Date(timeIntervalSince1970: ts).formatted(date: .omitted, time: .shortened)
    }

    private static func mark(_ tone: HistoryEntry.Tone) -> (symbol: String, color: Color)? {
        switch tone {
        case .ok: ("heart.fill", DS.accent)
        case .bad: ("hand.thumbsdown.fill", DS.text2)
        case .warn: ("forward.end.fill", DS.text2)
        case .plain: nil
        }
    }

    private func play(_ e: HistoryEntry) {
        guard let client = session.client, ShelfQueue.playable(e.track) else { return }
        player.play([e.track], at: 0, client: client, context: "Recently played")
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
            if list == nil { self.error = errorWords(error) } else { notice = errorWords(error) }
        }
    }

    /// Takes the entry off the list at once, then tells the server.
    private func remove(_ e: HistoryEntry) {
        withAnimation { list = list?.filter { $0.id != e.id } }
        confirming = false
        change([e]) { try await $0.removeHistory(id: e.id) }
    }

    private func clear() {
        confirming = false
        let gone = list ?? []
        list = []
        change(gone) { try await $0.removeHistory() }
    }

    /// `gone`: what was taken off the page before the server has answered.
    private func change(_ gone: [HistoryEntry], _ call: @escaping (Client) async throws -> Int) {
        guard !demo, let client = session.client else { return }
        Task {
            do {
                _ = try await call(client)
                session.playsCleared()
                notice = nil
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                // Put the entries back here: without a connection the reload below fails too. Then say why the change did
                // not stick, again after the reload, which puts its own reason there when it fails.
                let why = "History not changed: \(errorWords(error))"
                withAnimation { list = HistoryEntry.putBack(gone, in: list ?? []) }
                notice = why
                await load()
                notice = why
            }
        }
    }
}
