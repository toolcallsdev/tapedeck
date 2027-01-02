import SwiftUI
import TapeDeckKit

/// Liked Songs, in the album and playlist pages' template (tinted page, centred heart tile, title, facts, Play and
/// Shuffle), then a find field with a sort menu and the songs. A tap plays the song with the rest
/// after it; Unlike is in a row's "..." menu and the row fades out. A song not in the library offers "Download".
struct LikesPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    /// As the server sent them.
    @State private var loaded: [Track]?
    @State private var failure: ClientError?
    @State private var toast: String?
    @State private var find = ""
    @State private var sort = Sort.added
    /// Video ids of rows that were just unliked and are fading out.
    @State private var leaving: Set<String> = []
    /// Video ids of songs unliked here since the list was loaded.
    @State private var gone: Set<String> = []

    /// What the page shows and plays.
    private var rows: [Track]? { loaded?.filter { !gone.contains($0.videoId ?? "") } }

    private enum Sort: String, CaseIterable { case added = "Recently added", title = "Title", artist = "Artist" }

    @Environment(\.dismiss) private var dismiss

    /// The page's wash: the mint of Liked Songs' tile, as an album's page takes its cover's colour.
    private static let tint = Color(hue: 0.44, saturation: 0.55, brightness: 0.36)

    var body: some View {
        DetailScaffold(look: .tinted, cover: nil, title: "Liked Songs", fadeFrom: 288, back: { dismiss() },
                       refresh: { await load() }, tintOverride: Self.tint, trailing: {
            DetailPill { downloadAll }
        }, content: { top in
            header(top)
            if let rows {
                if rows.isEmpty { empty } else { list(shown(rows), all: rows) }
            } else if let failure {
                LibraryFailure(error: failure) { self.failure = nil; Task { await load() } }
            } else {
                LoadingDots().padding(.top, 48)
            }
        })
        .scrollDismissesKeyboard(.immediately)
        .libraryToast($toast)
        .task { await load() }
    }

    // MARK: the head

    private var downloadItems: [DownloadItem] {
        (rows ?? []).compactMap(\.videoId).filter { !$0.isEmpty }.map(DownloadItem.videoId)
    }

    private var downloadAll: some View {
        Button { Haptic.light(); download(downloadItems, "your liked songs") } label: {
            DetailPillIcon(symbol: "arrow.down.circle")
        }
        .buttonStyle(.plain)
        .disabled(downloadItems.isEmpty)
        .accessibilityLabel("Download all")
        .accessibilityIdentifier("likes-download-all")
    }

    /// The same template as an album or playlist: tinted page, centred 256 pt art, title, facts, Play and Shuffle.
    @ViewBuilder private func header(_ top: CGFloat) -> some View {
        let songs = rows ?? []
        let first = songs.firstIndex(where: { ShelfQueue.playable($0) })
        DetailHero(covers: [], customArt: AnyView(LikedTile(size: DetailArt.size, radius: 12)
                    .shadow(color: .black.opacity(0.35), radius: 22, y: 12)),
                   topInset: top, byline: session.account ?? "You", meta: rows.map { LibraryText.songsAndTime($0) } ?? " ") {
            DetailTitle(text: "Liked Songs")
        }
        DetailActions(enabled: first != nil, play: { if let first { play(songs, at: first) } },
                      shuffle: { play(songs.filter { ShelfQueue.playable($0) }.shuffled(), at: 0) })
        if !songs.isEmpty {
            HStack(spacing: 8) {
                LibraryFindField(prompt: "Find in Liked Songs", text: $find, id: "likes-find")
                Menu {
                    Picker("Sort by", selection: $sort) { ForEach(Sort.allCases, id: \.self) { Text($0.rawValue).tag($0) } }
                } label: {
                    Text("Sort").font(DS.font(14, .semibold)).foregroundStyle(DS.text)
                        .padding(.horizontal, 14).frame(height: 40).background(DS.card, in: RoundedRectangle(cornerRadius: 6))
                }
                .accessibilityIdentifier("likes-sort")
            }
            .padding(.horizontal, DS.inset)
            .padding(.bottom, 8)
        }
    }

    private var empty: some View {
        DSEmpty(symbol: "heart", title: "Songs you like appear here", message: "Tap the heart on a song to save it.")
            .padding(.top, 40)
    }

    private func shown(_ rows: [Track]) -> [Track] {
        var out = find.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? rows : LibraryText.filter(rows, find)
        switch sort {
        case .added: break
        case .title: out.sort { $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending }
        case .artist: out.sort { $0.artistLine.localizedCaseInsensitiveCompare($1.artistLine) == .orderedAscending }
        }
        return out
    }

    @ViewBuilder private func list(_ shown: [Track], all: [Track]) -> some View {
        if shown.isEmpty {
            DSEmpty(symbol: "magnifyingglass", title: "No songs match \u{201C}\(find)\u{201D}").padding(.top, 32)
        } else {
            LazyVStack(spacing: 0) {
                ForEach(Array(shown.enumerated()), id: \.offset) { i, t in
                    LibrarySongRow(track: t, playing: isPlaying(t)) { play(shown, at: i) } trailing: {
                        LibraryRowMenu(track: t, toast: $toast) {
                            Button("Remove from Liked Songs") { unlike(t) }
                            if !t.owned, let item = DownloadItem(t) {
                                Button("Download to library") { download([item], t.title) }
                            }
                        }
                    }
                    .opacity(leaving.contains(t.videoId ?? "") ? 0 : 1)
                }
            }
            Color.clear.frame(height: 24)
        }
    }

    private func isPlaying(_ t: Track) -> Bool {
        guard let id = t.videoId, !id.isEmpty else { return false }
        return player.current?.videoId == id
    }

    private func play(_ list: [Track], at i: Int) {
        guard let client = session.client, !list.isEmpty else { return }
        player.play(list, at: i, client: client, context: "Liked Songs")
    }

    private func load() async {
        #if DEBUG
        if session.demoFeed != nil {
            loaded = LibraryDemo.likes(session.demoFeed)
            gone = []
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            let asked = session.hearts.sent(waiting: Outbox.app.pending)
            let liked = try await client.likes()
            session.hearts.hear(liked, asked: asked)
            loaded = liked
            gone = []
            failure = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            guard !Task.isCancelled else { return }
            let e = libraryError(error)
            if rows == nil { failure = e } else { toast = e.errorDescription }
        }
    }

    /// Unlikes a song: the row fades out over 120 ms, then leaves the list (the Mac's `Like` on the Likes page).
    private func unlike(_ t: Track) {
        guard let client = session.client, let id = t.videoId, !id.isEmpty, !leaving.contains(id) else { return }
        withAnimation(.easeOut(duration: Th.motionRowOut)) { _ = leaving.insert(id) }
        session.hearts.set(t, false)
        toast = "Removed from Liked Songs: \(t.title)"
        let away = Task {
            try? await Task.sleep(for: .seconds(Th.motionRowOut))
            gone.insert(id)
            leaving.remove(id)
        }
        Task {
            do {
                try await Outbox.app.send(t, .unlike, through: client)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                await away.value   // in flight mode the answer is here before the row has left
                guard session.client?.token == client.token else { return }   // someone else is signed in now
                // The server still has the like. The row comes back here: without a connection the reload below fails too, and
                // puts its own reason in the toast.
                session.hearts.set(t, true)
                withAnimation { _ = gone.remove(id) }
                let why = "Not removed: \(libraryError(error).errorDescription ?? "")"
                toast = why
                await load()
                toast = why
            }
        }
    }

    /// Starts one download job on the server. The words are the Mac app's.
    private func download(_ items: [DownloadItem], _ label: String) {
        guard let client = session.client, !items.isEmpty else { return }
        toast = "Downloading: \(label)"
        Task {
            do {
                try await client.download(items)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                toast = "Download failed: \(libraryError(error).errorDescription ?? "")"
            }
        }
    }
}
