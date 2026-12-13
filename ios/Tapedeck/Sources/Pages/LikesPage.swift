import SwiftUI
import TapeDeckKit

/// Likes: the account's liked songs (the Mac app's `likes_view`). Play all and Download all, then song rows with
/// the liked heart. A tap plays the song with the rest of the list after it; a tap on the heart unlikes it and the
/// row fades out. A song that isn't in the library yet offers "Download to library".
struct LikesPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var rows: [Track]?
    @State private var failure: ClientError?
    @State private var toast: String?
    /// Video ids of rows that were just unliked and are fading out.
    @State private var leaving: Set<String> = []

    var body: some View {
        LibraryScroll(refresh: { await load() }) {
            // The line holds its place while the list loads, so the buttons don't move when it arrives.
            LibraryTitle(title: "Likes", sub: rows.map(LibraryText.songsAndTime) ?? " ")
            tools
            list
        }
        .libraryToast($toast)
        .task { await load() }
    }

    private var tools: some View {
        let songs = rows ?? []
        let items = songs.compactMap(\.videoId).filter { !$0.isEmpty }.map(DownloadItem.videoId)
        return HStack(spacing: Th.s8) {
            LibraryPill(icon: .play, title: "Play all", kind: .primary) { play(at: 0) }
                .disabled(songs.isEmpty)
                .accessibilityIdentifier("likes-play-all")
            LibraryPill(icon: .download, title: "Download all") { download(items, "your likes") }
                .disabled(items.isEmpty)
                .accessibilityIdentifier("likes-download-all")
            Spacer(minLength: 0)
        }
        .padding(.top, Th.s12)
        .padding(.bottom, Th.s8)
        .padding(.horizontal, Th.pageInset390)
    }

    @ViewBuilder private var list: some View {
        if let rows {
            if rows.isEmpty {
                // The Mac's line names a keyboard shortcut; this one is the web player's phone page.
                LibraryEmpty(glyph: Icon.heart.rawValue, title: "No likes yet", line: "Tap Like on a song and it shows up here.")
            } else {
                // Rows already in the library have no menu; they keep its width when other rows have one.
                let menus = rows.contains { !$0.owned && DownloadItem($0) != nil }
                LazyVStack(spacing: 0) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { i, t in
                        LibrarySongRow(track: t, playing: isPlaying(t)) { play(at: i) } trailing: {
                            Button { unlike(t) } label: {
                                Glyph(icon: .heart, size: Th.iconSm, fill: true, color: Th.accent)
                                    .frame(width: Th.minTap, height: Th.minTap)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Unlike \(t.title)")
                            if !t.owned, let item = DownloadItem(t) {
                                Menu {
                                    Button("Download to library") { download([item], t.title) }
                                } label: {
                                    LibraryMore()
                                }
                                .accessibilityLabel("More")
                            } else if menus {
                                Color.clear.frame(width: Th.minTap, height: Th.minTap)
                            }
                        }
                        .opacity(leaving.contains(t.videoId ?? "") ? 0 : 1)
                    }
                }
                Color.clear.frame(height: Th.capsuleClearance390)
            }
        } else if let failure {
            LibraryFailure(error: failure) {
                self.failure = nil
                Task { await load() }
            }
        } else {
            LibrarySkeleton()
        }
    }

    private func isPlaying(_ t: Track) -> Bool {
        guard let id = t.videoId, !id.isEmpty else { return false }
        return player.current?.videoId == id
    }

    private func play(at i: Int) {
        guard let client = session.client, let rows else { return }
        player.play(rows, at: i, client: client)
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
        toast = "Removed from Likes: \(t.title)"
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
