import SwiftUI
import TapeDeckKit

/// Library: the songs downloaded into the server's Navidrome library, newest first (the Mac app's `library_view`).
/// A filter over the title, artists and album, Play all, then song rows with the owned check. A tap plays the song
/// with the rest of the list after it. A row the signed-in person may undo offers "Undo this download".
struct LibraryPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @State private var rows: [Track]?
    @State private var failure: ClientError?
    @State private var filter = ""
    @State private var toast: String?
    /// The download job whose Undo waits for the confirmation.
    @State private var undoJob = 0
    @State private var askUndo = false

    var body: some View {
        let shown = LibraryText.filter(rows ?? [], filter)
        LibraryScroll(refresh: { await load() }) {
            LibraryTitle(title: "Library", sub: "Downloaded to Navidrome, newest first")
            tools(shown)
            list(shown)
        }
        .libraryToast($toast)
        // The Mac undoes at once. On a phone a tap is easy to make by accident and this deletes files, so it asks
        // first, in the web player's words.
        .confirmationDialog("Delete the files download #\(undoJob) added to your library?", isPresented: $askUndo, titleVisibility: .visible) {
            Button("Undo", role: .destructive) { Task { await undo(undoJob) } }
        }
        .task { await load() }
    }

    /// The filter field (it looks like the Mac's search pill) and Play all.
    private func tools(_ shown: [Track]) -> some View {
        HStack(spacing: Th.s8) {
            HStack(spacing: Th.searchGap) {
                Glyph(icon: .search, size: Th.iconSearch, color: Th.text3)
                TextField("", text: $filter, prompt: Text("Filter").foregroundStyle(Th.text3))
                    .font(Th.font(Th.bodySm))
                    .foregroundStyle(Th.text)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .accessibilityIdentifier("library-filter")
            }
            .padding(.leading, Th.searchPadL)
            .padding(.trailing, Th.searchPadR)
            .frame(minHeight: Th.searchH)
            .background(Th.fill1, in: Capsule())
            .overlay(Capsule().strokeBorder(Th.line, lineWidth: Th.lineW))
            .frame(minHeight: Th.minTap)
            LibraryPill(icon: .play, title: "Play all") { play(shown, at: 0) }
                .disabled(shown.isEmpty)
                .accessibilityIdentifier("library-play-all")
        }
        .padding(.top, Th.s12)
        .padding(.bottom, Th.s8)
        .padding(.horizontal, Th.pageInset390)
    }

    @ViewBuilder private func list(_ shown: [Track]) -> some View {
        if let rows {
            if rows.isEmpty {
                LibraryEmpty(glyph: LibraryIcon.musicNotes, title: "Nothing downloaded yet",
                             line: "Songs you download land in your Navidrome folder and show up here.")
            } else if shown.isEmpty {
                LibraryEmpty(glyph: Icon.search.rawValue, title: "No songs match \(filter.trimmingCharacters(in: .whitespacesAndNewlines))",
                             line: "Filter looks at the title, artist and album.")
            } else {
                // Rows without a job keep the width of the "more" button when other rows have one, so the checks line up.
                let menus = rows.contains { $0.job != nil }
                LazyVStack(spacing: 0) {
                    ForEach(Array(shown.enumerated()), id: \.offset) { i, t in
                        LibrarySongRow(track: t, playing: isPlaying(t)) { play(shown, at: i) } trailing: {
                            LibraryGlyph(code: LibraryIcon.checkCircle, size: Th.iconSm, color: Th.accent)
                                .frame(width: Th.stateSlot)
                            if let job = t.job {
                                Menu {
                                    Button("Undo this download", role: .destructive) {
                                        undoJob = job
                                        askUndo = true
                                    }
                                } label: {
                                    LibraryMore()
                                }
                                .accessibilityLabel("More")
                            } else {
                                Color.clear.frame(width: menus ? Th.minTap : Th.s8, height: Th.minTap)
                            }
                        }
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

    private func play(_ list: [Track], at i: Int) {
        guard let client = session.client else { return }
        player.play(list, at: i, client: client)
    }

    private func load() async {
        #if DEBUG
        if session.demoFeed != nil {
            rows = LibraryDemo.library
            return
        }
        #endif
        guard let client = session.client else { return }
        do {
            rows = try await client.library()
            failure = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            guard !Task.isCancelled else { return }
            // A list already on screen stays; the reason it couldn't reload shows as a toast.
            let e = libraryError(error)
            if rows == nil { failure = e } else { toast = e.errorDescription }
        }
    }

    /// Removes the files of the job that wrote a row, then reloads. The words are the Mac app's.
    private func undo(_ job: Int) async {
        guard let client = session.client else { return }
        do {
            let removed = try await client.undoJob(job)
            toast = LibraryText.removed(removed)
            await load()
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch ClientError.status(409) {
            toast = "That download is still running. Undo it when it ends."
        } catch {
            toast = "Undo failed: \(libraryError(error).errorDescription ?? "")"
        }
    }
}
