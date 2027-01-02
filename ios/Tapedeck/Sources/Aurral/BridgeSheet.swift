import SwiftUI
import TapeDeckKit

/// Bridge two songs: a first song, a last one, and the songs that lead from one to the other, drawn as one line from top
/// to bottom. The length slider and "Try another" ask for a new way; Play and Save keep what is on screen.
struct BridgeSheet: View {
    static let symbol = "point.topleft.down.to.point.bottomright.curvepath"
    static let lengths = 5...20

    enum End: Hashable { case first, last }

    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.dismiss) private var dismiss
    @State private var path: [End] = []
    @State private var first: Track?
    @State private var last: Track?
    @State private var length = 8.0
    @State private var tracks: [Track] = []
    @State private var loading = false
    @State private var failure: String?
    /// Songs earlier answers used, so "Try another" finds other ones.
    @State private var used: [String] = []
    @State private var asks = 0
    @State private var saving = false
    @State private var saved = false

    var body: some View {
        NavigationStack(path: $path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if first != nil, last != nil { slider }
                    line
                }
                .padding(.top, 8).padding(.bottom, 24)
            }
            .background(DS.bg.ignoresSafeArea())
            .safeAreaInset(edge: .bottom) { if !tracks.isEmpty { bar } }
            .navigationTitle("Bridge two songs")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }.fontWeight(.semibold).tint(DS.text).accessibilityIdentifier("bridge-done")
                }
            }
            .navigationDestination(for: End.self) { end in
                BridgePicker(title: end == .first ? "First song" : "Last song", other: end == .first ? last : first) { pick($0, for: end) }
            }
        }
        .tint(DS.text)
        .libraryToast(player.noticeBinding)
        .preferredColorScheme(.dark)
        .presentationDragIndicator(.visible)
        .presentationBackground(DS.bg)
        .onAppear { launch() }
    }

    // MARK: length

    private var slider: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text("Length").font(DS.rowTitle).foregroundStyle(DS.text)
                Spacer()
                Text(lengthText).font(DS.font(15, .medium, relativeTo: .subheadline)).monospacedDigit().foregroundStyle(DS.text2)
            }
            Slider(value: $length, in: Double(Self.lengths.lowerBound)...Double(Self.lengths.upperBound), step: 1) { dragging in
                if !dragging, Int(length) != tracks.count || failure != nil { used = []; build() }
            }
            .tint(DS.accent)
            .accessibilityLabel("Length")
            .accessibilityValue(FlowText.songs(Int(length)))
            .accessibilityIdentifier("bridge-length")
        }
        .padding(.horizontal, DS.inset)
        .padding(.bottom, 12)
    }

    private var lengthText: String {
        let mins = Int((Double(tracks.compactMap(\.duration).reduce(0, +)) / 60).rounded())
        let n = FlowText.songs(Int(length))
        return !loading && tracks.count == Int(length) && mins > 0 ? "\(n) \u{2022} \(mins) min" : n
    }

    // MARK: the line from the first song to the last

    private var line: some View {
        VStack(alignment: .leading, spacing: 0) {
            end(.first, first)
            middle
            end(.last, last)
        }
    }

    private func end(_ which: End, _ track: Track?) -> some View {
        let label = which == .first ? "First song" : "Last song"
        return Button { Haptic.selection(); path = [which] } label: {
            HStack(spacing: 12) {
                BridgeRail(node: true, up: which == .last, down: which == .first)
                if let track {
                    Cover(url: track.cover, px: 192, size: 56, radius: DS.rArt)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(label).font(DS.caption).foregroundStyle(DS.accent)
                        Text(track.title).font(DS.font(16, .semibold, relativeTo: .body)).foregroundStyle(DS.text).lineLimit(1)
                        Text(track.rowSubtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
                    }
                    Spacer(minLength: 8)
                    Text("Change").font(DS.link).foregroundStyle(DS.text2)
                } else {
                    SymbolTile(symbol: "plus", size: 56, tint: DS.text)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(which == .first ? "Choose the first song" : "Choose the last song")
                            .font(DS.font(16, .semibold, relativeTo: .body)).foregroundStyle(DS.text)
                        Text(which == .first ? "Where the mix starts" : "Where it ends up").font(DS.rowSubtitle).foregroundStyle(DS.text2)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).foregroundStyle(DS.text3)
                }
            }
            .padding(.horizontal, DS.inset)
            .frame(minHeight: 80)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: 0.98))
        .accessibilityElement(children: .combine)
        .accessibilityHint(track == nil ? "" : "Changes it")
        .accessibilityIdentifier(which == .first ? "bridge-first" : "bridge-last")
    }

    @ViewBuilder private var middle: some View {
        if loading {
            railed { HStack { LoadingDots().frame(maxWidth: .infinity) } }
        } else if let failure {
            railed {
                VStack(alignment: .leading, spacing: 4) {
                    Text(failure).font(DS.rowSubtitle).foregroundStyle(DS.text2).fixedSize(horizontal: false, vertical: true)
                    OutlinePill(label: "Try again", symbol: "arrow.clockwise") { build() }
                }
                .padding(.vertical, 16)
            }
        } else if tracks.count > 2 {
            ForEach(Array(tracks.enumerated()).dropFirst().dropLast(), id: \.offset) { i, t in song(t, i) }
            if tracks.count < Int(length) {
                railed {
                    Text("Only \(FlowText.songs(tracks.count)) fit between these two.").font(DS.caption).foregroundStyle(DS.text2)
                        .padding(.vertical, 10)
                }
            }
        } else {
            railed {
                Text(first != nil && last != nil ? "No songs fit between these two. Change one of them."
                     : "Tapedeck finds songs that lead from one to the other.")
                    .font(DS.rowSubtitle).foregroundStyle(DS.text2).fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 20)
            }
        }
    }

    private func railed<V: View>(@ViewBuilder _ content: () -> V) -> some View {
        HStack(spacing: 12) {
            BridgeRail(node: false, up: true, down: true)
            content().frame(maxWidth: .infinity, alignment: .leading)
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, DS.inset)
    }

    private func song(_ t: Track, _ i: Int) -> some View {
        let current = player.isCurrent(t)
        return Button { play(from: i) } label: {
            HStack(spacing: 12) {
                BridgeRail(node: false, up: true, down: true, stop: true)
                Cover(url: t.cover, px: 144, size: 44, radius: DS.rArt)
                    .frame(width: 56)
                VStack(alignment: .leading, spacing: 2) {
                    Text(t.title).font(DS.rowTitle).foregroundStyle(current ? DS.accent : DS.text).lineLimit(1)
                    Text(t.rowSubtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
                }
                Spacer(minLength: 0)
                if let d = t.duration { Text(BrowseText.time(d)).font(DS.caption).monospacedDigit().foregroundStyle(DS.text2) }
            }
            .padding(.horizontal, DS.inset)
            .frame(height: 60)
            .contentShape(Rectangle())
        }
        .buttonStyle(RowPress())
        .accessibilityElement(children: .combine)
        .accessibilityHint("Plays the mix from here")
        .accessibilityIdentifier("bridge-song")
    }

    // MARK: the bar

    private var bar: some View {
        VStack(spacing: 10) {
            Button { play(from: 0) } label: {
                HStack(spacing: 8) {
                    Image(systemName: "play.fill").font(.system(size: 15, weight: .bold))
                    Text("Play mix").font(DS.button)
                }
                .foregroundStyle(DS.onAccent)
                .frame(maxWidth: .infinity, minHeight: 50)
                .background(DS.accent, in: Capsule())
                .contentShape(Capsule())
            }
            .buttonStyle(PressScale(scale: 0.98))
            .accessibilityIdentifier("bridge-play")
            HStack(spacing: 10) {
                TwinPill(symbol: "arrow.clockwise", label: "Try another", id: "bridge-another") {
                    used = Array((used + tracks.dropFirst().dropLast().compactMap(\.videoId)).suffix(200))
                    build()
                }
                TwinPill(symbol: saved ? "checkmark" : "text.badge.plus", label: saved ? "Saved" : "Save as playlist", id: "bridge-save") { Task { await save() } }
                    .disabled(saving || saved)
            }
        }
        .disabled(loading)
        .opacity(loading ? 0.5 : 1)
        .padding(.horizontal, DS.inset)
        .padding(.top, 12).padding(.bottom, 8)
        .background { DS.surface.ignoresSafeArea() }
        .overlay(alignment: .top) { DS.divider.frame(height: 0.5) }
    }

    // MARK: what it does

    private func pick(_ track: Track, for end: End) {
        if end == .first { first = track } else { last = track }
        path = []
        used = []
        tracks = []
        build()
    }

    /// Asks for the way between the two songs. An answer to an older question is dropped.
    private func build() {
        guard let from = first?.videoId, let to = last?.videoId else { return }
        asks += 1
        let ask = asks
        loading = true
        failure = nil
        saved = false
        Task {
            do {
                let found = try await ways(from: from, to: to)
                guard ask == asks else { return }
                withAnimation(.easeOut(duration: 0.25)) { tracks = found; loading = false }
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                guard ask == asks else { return }
                tracks = []
                loading = false
                failure = libraryError(error).errorDescription ?? "Couldn't build this mix."
            }
        }
    }

    private func ways(from: String, to: String) async throws -> [Track] {
        #if DEBUG
        if session.demoFeed != nil, let first, let last { return AurralDemo.bridge(session, from: first, to: last, length: Int(length), avoid: used) }
        #endif
        guard let client = session.client else { throw ClientError.unauthorized }
        return try await client.bridge(fromId: from, toId: to, length: Int(length), avoid: used).tracks
    }

    private func play(from i: Int) {
        guard let client = session.client, tracks.indices.contains(i) else { return }
        Haptic.medium()
        player.play(tracks, at: i, client: client)
        if i == 0 { dismiss() }
    }

    /// A playlist with the mix's songs, in order.
    private func save() async {
        guard let first, let last, !saving else { return }
        saving = true
        defer { saving = false }
        let name = String("\(first.title) to \(last.title)".prefix(120))
        let keep = tracks, ask = asks
        if session.demoFeed == nil {
            guard let client = session.client else { return }
            var added = 0
            do {
                let made = try await client.createPlaylist(name: name)
                for t in keep { try await client.addToPlaylist(made.id, t); added += 1 }
            } catch ClientError.unauthorized {
                session.signedOut()
                return
            } catch {
                let why = libraryError(error).errorDescription ?? ""
                player.showNotice(added == 0 ? "Not saved. \(why)" : "Saved \(added) of \(FlowText.songs(keep.count)). \(why)", seconds: 5)
                await PlaylistsModel.shared.loadLists()
                return
            }
            await PlaylistsModel.shared.loadLists()
        }
        Haptic.success()
        if ask == asks { saved = true }
        player.showNotice("Saved to Your Library", seconds: 3)
    }

    /// Debug builds: `-TapedeckAurral bridge-mix` opens with two songs chosen, for CI's screenshots.
    private func launch() {
        #if DEBUG
        guard first == nil, session.demoFeed != nil else { return }
        switch DebugLaunch.value("-TapedeckAurral") {
        case "bridge-mix":
            let songs = AurralDemo.songs(session)
            guard songs.count > 1 else { return }
            first = songs[0]
            last = songs[songs.count - 1]
            build()
        case "bridge-pick": path = [.first]
        default: break
        }
        #endif
    }
}

/// The line down the left: a mint dot at each end, a small grey one at every song between.
private struct BridgeRail: View {
    let node: Bool
    let up: Bool
    let down: Bool
    var stop = false

    var body: some View {
        ZStack {
            VStack(spacing: 0) {
                Rectangle().fill(up ? DS.accent.opacity(0.35) : .clear)
                Rectangle().fill(down ? DS.accent.opacity(0.35) : .clear)
            }
            .frame(width: 2)
            if node {
                Circle().fill(DS.accent).frame(width: 12, height: 12)
            } else if stop {
                Circle().fill(DS.bg).frame(width: 9, height: 9)
                Circle().strokeBorder(DS.accent, lineWidth: 2).frame(width: 9, height: 9)
            }
        }
        .frame(width: 14)
        .frame(maxHeight: .infinity)
        .accessibilityHidden(true)
    }
}

/// Choosing one of the two songs: the person's own songs at first, then whatever they search for.
private struct BridgePicker: View {
    let title: String
    let other: Track?
    let choose: (Track) -> Void
    @Environment(Session.self) private var session
    @State private var query = ""
    @State private var songs: [Track]?
    @State private var failure: String?
    @State private var retries = 0

    private struct Ask: Hashable { var q: String; var retries: Int }
    private var q: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let shown = (songs ?? []).filter { ShelfQueue.playable($0) && $0.videoId != other?.videoId }
        VStack(spacing: 0) {
            LibraryFindField(prompt: "Search songs", text: $query, id: "bridge-search")
                .padding(.horizontal, DS.inset).padding(.vertical, 8)
            ScrollView {
                if let failure {
                    Failure(message: failure) { retries += 1 }.frame(maxWidth: .infinity, minHeight: 320)
                } else if songs == nil {
                    LoadingDots().padding(.top, 40)
                } else if shown.isEmpty {
                    DSEmpty(symbol: "magnifyingglass", title: q.isEmpty ? "No songs here yet" : "No songs match \u{201C}\(q)\u{201D}",
                            message: q.isEmpty ? "Search for any song." : "Try another name.").padding(.top, 48)
                } else {
                    LazyVStack(spacing: 0) {
                        ForEach(Array(shown.enumerated()), id: \.offset) { _, t in
                            Button { Haptic.selection(); choose(t) } label: {
                                TrackRow(track: t) { EmptyView() }
                            }
                            .buttonStyle(RowPress())
                            .accessibilityIdentifier("bridge-seed")
                        }
                    }
                }
            }
            .scrollDismissesKeyboard(.immediately)
        }
        .background(DS.bg.ignoresSafeArea())
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: Ask(q: q, retries: retries)) { await find() }
    }

    private func find() async {
        if songs != nil {
            try? await Task.sleep(for: .milliseconds(300))   // typing settles first
            if Task.isCancelled { return }
        }
        failure = nil
        #if DEBUG
        if session.demoFeed != nil { songs = AurralDemo.songs(session).filter { q.isEmpty || $0.title.localizedCaseInsensitiveContains(q) }; return }
        #endif
        guard let client = session.client else { return }
        do {
            let found = try await client.bridgeSeeds(query: q)
            if !Task.isCancelled { songs = found }
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            if !Task.isCancelled { failure = libraryError(error).errorDescription }
        }
    }
}
