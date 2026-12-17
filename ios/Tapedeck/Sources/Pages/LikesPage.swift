import SwiftUI
import TapeDeckKit

/// Liked Songs, as a Spotify playlist page: the gradient heart tile, the title, "N songs", a row of download, shuffle
/// and the big mint play button, a find field with a sort menu, then the songs. A tap plays the song with the rest
/// after it; Unlike is in a row's "..." menu and the row fades out. A song not in the library offers "Download".
struct LikesPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var rows: [Track]?
    @State private var failure: ClientError?
    @State private var toast: String?
    @State private var find = ""
    @State private var sort = Sort.added
    /// Video ids of rows that were just unliked and are fading out.
    @State private var leaving: Set<String> = []

    private enum Sort: String, CaseIterable { case added = "Recently added", title = "Title", artist = "Artist" }

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                header
                if let rows {
                    if rows.isEmpty { empty } else { list(shown(rows), all: rows) }
                } else if let failure {
                    LibraryFailure(error: failure) { self.failure = nil; Task { await load() } }
                } else {
                    LoadingDots().padding(.top, 48)
                }
            }
        }
        .refreshable { await load() }
        .scrollDismissesKeyboard(.immediately)
        .toolbarBackground(.hidden, for: .navigationBar)
        .libraryToast($toast)
        .task { await load() }
    }

    // MARK: the head

    private var header: some View {
        let songs = rows ?? []
        let playing = player.current.map { c in songs.contains { $0.videoId == c.videoId } } == true && player.isPlaying
        let items = songs.compactMap(\.videoId).filter { !$0.isEmpty }.map(DownloadItem.videoId)
        return VStack(alignment: .leading, spacing: 0) {
            LikedTile(size: 232, radius: 6)
                .shadow(color: .black.opacity(0.35), radius: 20, y: 8)
                .frame(maxWidth: .infinity)
                .padding(.top, 8)
            Text("Liked Songs").font(DS.pageTitle).foregroundStyle(DS.text).padding(.top, 20)
                .accessibilityAddTraits(.isHeader)
            HStack(spacing: 6) {
                Image(systemName: "heart.fill").font(.system(size: 12)).foregroundStyle(DS.accent)
                Text(rows.map { LibraryText.songsAndTime($0) } ?? " ").font(DS.rowSubtitle).foregroundStyle(DS.text2)
            }
            .padding(.top, 4)
            HStack(spacing: 8) {
                Button { Haptic.light(); download(items, "your liked songs") } label: {
                    Image(systemName: "arrow.down.circle").font(.system(size: 26)).foregroundStyle(DS.text2)
                        .frame(width: DS.minTap, height: DS.minTap).contentShape(Rectangle())
                }
                .buttonStyle(PressScale())
                .disabled(items.isEmpty)
                .accessibilityLabel("Download all")
                .accessibilityIdentifier("likes-download-all")
                Spacer()
                Button { Haptic.light(); play(songs.shuffled(), at: 0) } label: {
                    Image(systemName: "shuffle").font(.system(size: 22, weight: .semibold)).foregroundStyle(DS.text2)
                        .frame(width: DS.minTap, height: DS.minTap).contentShape(Rectangle())
                }
                .buttonStyle(PressScale())
                .disabled(songs.isEmpty)
                .accessibilityLabel("Shuffle")
                .accessibilityIdentifier("likes-shuffle")
                PlayCircleButton(playing: playing, size: 56) {
                    if playing { player.toggle() } else { play(songs, at: 0) }
                }
                .disabled(songs.isEmpty)
                .accessibilityIdentifier("likes-play-all")
            }
            .padding(.top, 8)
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
                .padding(.top, 12)
            }
        }
        .padding(.horizontal, DS.inset)
        .padding(.bottom, 8)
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
        player.play(list, at: i, client: client)
    }

    private func load() async {
        #if DEBUG
        if session.demoFeed != nil {
            rows = LibraryDemo.likes(session.demoFeed)
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            rows = try await client.likes()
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
        toast = "Removed from Liked Songs: \(t.title)"
        Task {
            try? await Task.sleep(for: .seconds(Th.motionRowOut))
            rows?.removeAll { $0.videoId == id }
            leaving.remove(id)
        }
        Task {
            do {
                try await client.event(t, .unlike)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                // The server still has the like: read the list again so the page shows what is true.
                await load()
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
