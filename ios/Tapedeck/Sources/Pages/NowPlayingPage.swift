import SwiftUI
import TapeDeckKit

/// The full-screen player, a close copy of Apple Music's (spec §11-§13): a grabber, the big cover over a slowly
/// drifting mesh of its colours, title and artist with a heart and "…", the thumb-less scrubber, the transport, the
/// volume slider, and Lyrics / output / Up Next with the output's name. Lyrics and Up Next shrink the cover into a
/// 72 pt header and fill the middle; the controls stay where they are.
///
/// The shell presents this in a full-screen cover with iOS 18's zoom transition out of the mini player's cover, which
/// also gives the system's interactive swipe-down to close; the page adds no drag of its own there. The page's body
/// reads the song, the play state and the open tab, never the clock: the scrubber, the times and the lyrics are
/// small views that read it themselves.
struct NowPlayingPage: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.dismiss) private var dismiss
    @State private var model = NowPlayingModel.shared
    /// The artist or album page opened from the line under the title, shown over the player.
    @State private var opened: OpenedPage?
    @Namespace private var art

    var body: some View {
        let song = model.song(session: session, player: player)
        let track = song.track
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                grabber
                if let source = model.source(session: session, player: player) { playingFrom(source) }
                if model.tab == .cover {
                    bigCover(track, isPlaying: song.isPlaying)
                } else {
                    header(track)
                        .padding(.horizontal, NP.inset)
                        .padding(.top, NP.artTop)
                        .transition(.opacity)
                }
            }
            .contentShape(Rectangle())
            // iOS 17 has no zoom transition and so no system swipe-down: a flick down the top closes the page there.
            .gesture(legacyClose, including: Self.hasSystemDismiss ? .subviews : .all)
            if model.tab == .cover {
                Spacer(minLength: 12)
                meta(track)
                    .padding(.horizontal, NP.inset)
                    .padding(.bottom, 27)
                    .transition(.opacity)
            } else {
                middle(track)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .padding(.top, 14)
                    .padding(.bottom, 8)
                    .transition(.opacity)
            }
            NPScrubber(duration: song.duration, isPlaying: song.isPlaying, enabled: track != nil)
                .padding(.horizontal, NP.inset)
            NPTransport().padding(.top, 31)
            NPVolume()
                .padding(.horizontal, NP.inset - 4)
                .padding(.top, 43)
            NPBottomRow(book: track?.book != nil, tab: model.tab) { which in
                withAnimation(NP.tabSpring) { model.tab = model.tab == which ? .cover : which }
            }
            .padding(.top, 11)
        }
        .background { NPBackground() }
        .preferredColorScheme(.dark)
        .task(id: track?.playID) { model.show(track, session: session, player: player) }
        .sheet(item: $opened) { opened in
            NavigationStack { BrowsePage(page: opened.page) }
                .environment(session).environment(player)
        }
        .playlistActions()
        .overlay {
            // Above the scrubber: here there is no mini player, but the controls fill the bottom of the screen.
            Color.clear.libraryToast(player.noticeBinding).padding(.bottom, NP.toastLift).allowsHitTesting(false)
        }
        .accessibilityAction(.escape) { dismiss() }
    }

    // MARK: Top

    /// Apple's grabber (36 x 5, white 40 %). A tap closes the page too, so VoiceOver and Switch Control have a way out.
    private var grabber: some View {
        Button { dismiss() } label: {
            Capsule().fill(Color.white.opacity(0.4)).frame(width: NP.grabberW, height: NP.grabberH)
                .frame(width: 120, height: 24)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.top, -5)
        .accessibilityLabel("Close")
        .accessibilityHint("Closes the player")
        .accessibilityIdentifier("now-playing-close")
    }

    /// "Playing from Currents": where the queue came from, above the cover.
    private func playingFrom(_ source: String) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "play.circle").font(.system(size: 13, weight: .medium)).accessibilityHidden(true)
            Text("Playing from \(source)").font(NP.context).lineLimit(1)
        }
        .foregroundStyle(NP.secondary)
        .frame(maxWidth: .infinity)
        .padding(.horizontal, NP.inset)
        .padding(.top, 8)
        .padding(.bottom, -6)   // the cover keeps 14 pt under the line
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("now-playing-source")
    }

    private static var hasSystemDismiss: Bool {
        if #available(iOS 18, *) { return true }
        return false
    }

    private var legacyClose: some Gesture {
        DragGesture(minimumDistance: 24).onEnded { value in
            if value.translation.height > 120 || value.predictedEndTranslation.height > 300 { dismiss() }
        }
    }

    /// The cover fills the column's width (24 pt margins), square, with a big soft shadow. It sinks to 0.8 while
    /// paused and springs back on play; the spring is scoped to the cover, so nothing else wobbles with it.
    private func bigCover(_ track: Track?, isPlaying: Bool) -> some View {
        Color.clear
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                NPArtwork(cover: track?.cover, radius: NP.artRadius)
                    .npArtShadow(radius: NP.artRadius)
                    .matchedGeometryEffect(id: "art", in: art)
                    .scaleEffect(isPlaying || track == nil ? 1 : NP.pausedScale)
                    .animation(NP.artSpring, value: isPlaying)
            }
            .padding(.horizontal, NP.artInset)
            .padding(.top, NP.artTop)
    }

    /// Lyrics' and Up Next's header: the 72 pt cover, the title and artist, and "…".
    private func header(_ track: Track?) -> some View {
        let parts = Self.parts(track)
        return HStack(spacing: 13) {
            NPArtwork(cover: track?.cover, radius: NP.headRadius, note: 24)
                .frame(width: NP.headArt, height: NP.headArt)
                .npArtShadow(radius: NP.headRadius, strength: 0.4)
                .matchedGeometryEffect(id: "art", in: art)
                .onTapGesture { withAnimation(NP.tabSpring) { model.tab = .cover } }
                .accessibilityAddTraits(.isButton)
                .accessibilityLabel("Show the cover")
            VStack(alignment: .leading, spacing: 1) {
                Text(parts.title).font(NP.headTitle).foregroundStyle(.white).lineLimit(1)
                subtitle(track, parts.sub, font: NP.headArtist)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let book = track?.book { bookMenu(book) } else if let track { moreMenu(track) }
        }
    }

    /// Title (20 semibold) over artist (20 regular, 60 % white), then the heart and "…" as 32 pt translucent circles.
    private func meta(_ track: Track?) -> some View {
        let parts = Self.parts(track)
        return HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 0) {
                Text(parts.title).font(NP.title).foregroundStyle(.white).lineLimit(track?.book == nil ? 1 : 2)
                    .accessibilityIdentifier("now-playing-title")
                subtitle(track, parts.sub, font: NP.artist)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if let book = track?.book {
                speedMenu
                bookMenu(book)
            } else if let track {
                likeButton(track)
                moreMenu(track)
            }
        }
    }

    /// The artist (or album) line. Multi-artist songs give each artist its own tap target so tapping a featured
    /// artist opens that artist instead of always opening the first one.
    @ViewBuilder private func subtitle(_ track: Track?, _ text: String, font: Font) -> some View {
        if let book = track?.book {
            // The chapter, then who wrote it: a long name of a chapter gets a second line.
            Button { opened = OpenedPage(page: book.page) } label: {
                Text(player.line).font(font).foregroundStyle(NP.secondary).lineLimit(2).multilineTextAlignment(.leading)
            }
            .buttonStyle(.plain)
            .accessibilityHint(book.show == nil ? "Opens the book" : "Opens the podcast")
            .accessibilityIdentifier("now-playing-artist")
        } else if let track, track.artists.count > 1 {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 0) {
                    ForEach(Array(track.artists.enumerated()), id: \.offset) { index, name in
                        if index > 0 {
                            Text(", ").font(font).foregroundStyle(NP.secondary)
                        }
                        Button { openArtist(track, at: index) } label: {
                            Text(name).font(font).foregroundStyle(NP.secondary).lineLimit(1)
                        }
                        .buttonStyle(.plain)
                        .accessibilityHint("Opens \(name)")
                        .accessibilityIdentifier(index == 0 ? "now-playing-artist" : "now-playing-artist-\(index)")
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
        } else {
            let label = Text(text).font(font).foregroundStyle(NP.secondary).lineLimit(1)
            if let page = track.flatMap({ t in t.artistId.map(Track.Page.artist) ?? t.albumId.map(Track.Page.album) }) {
                Button { opened = OpenedPage(page: page) } label: { label }
                    .buttonStyle(.plain)
                    .accessibilityHint(track?.artistId != nil ? "Opens the artist" : "Opens the album")
                    .accessibilityIdentifier("now-playing-artist")
            } else {
                label
            }
        }
    }

    /// Opens the tapped artist's page directly when its channel id is known, else resolves it by name via artist search.
    private func openArtist(_ track: Track, at index: Int) {
        if let id = track.artistId(at: index) {
            opened = OpenedPage(page: .artist(id))
            return
        }
        guard track.artists.indices.contains(index) else { return }
        let name = track.artists[index]
        Task {
            do {
                let res = try await Browse(session: session).search(name, filter: .artists)
                let match = res.artists.first { $0.title.caseInsensitiveCompare(name) == .orderedSame } ?? res.artists.first
                if let id = match?.artistId {
                    opened = OpenedPage(page: .artist(id))
                } else {
                    player.showNotice("Couldn't find \(name)")
                }
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                player.showNotice("Couldn't open \(name)")
            }
        }
    }

    /// A title and a second line that is never empty: the artists, else the album, else the bracketed part of the
    /// title ("Wings Of Time (From the Motion Picture …)" becomes "Wings Of Time" over "From the Motion Picture …"),
    /// else the kind of item.
    static func parts(_ track: Track?) -> (title: String, sub: String) {
        guard let track else { return ("Not Playing", "") }
        if !track.artistLine.isEmpty { return (track.title, track.artistLine) }
        if let album = track.album, !album.isEmpty { return (track.title, album) }
        let title = track.title
        if let last = title.last, last == ")" || last == "]",
           let open = title.lastIndex(of: last == ")" ? "(" : "["), open > title.startIndex {
            let main = title[..<open].trimmingCharacters(in: .whitespaces)
            let inner = title[title.index(after: open)..<title.index(before: title.endIndex)]
                .trimmingCharacters(in: .whitespaces)
            if !main.isEmpty, !inner.isEmpty { return (main, inner) }
        }
        return (title, track.rowSubtitle)
    }

    private func likeButton(_ track: Track) -> some View {
        let liked = session.hearts.isLiked(track)
        return Button { Haptic.light(); session.toggleLike(track) } label: {
            Image(systemName: liked ? "heart.fill" : "heart")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(liked ? DS.accent : .white)
                .symbolEffect(.bounce, value: liked)
                .frame(width: NP.round, height: NP.round)
                .background(Circle().fill(NP.roundFill))
                .frame(width: 38, height: DS.minTap)
                .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressChrome))
        .accessibilityLabel(liked ? "Remove from Likes" : "Like")
        .accessibilityIdentifier("now-playing-like")
    }

    /// How fast books play, in the heart's place: a book is not liked.
    private var speedMenu: some View {
        Menu {
            Picker("Speed", selection: Binding(get: { player.speed }, set: { Haptic.selection(); player.setSpeed($0) })) {
                ForEach(BookPlaces.speeds, id: \.self) { Text(Self.times($0)).tag($0) }
            }
        } label: {
            Text(Self.times(player.speed)).font(.system(size: 14, weight: .bold)).monospacedDigit().foregroundStyle(.white)
                .padding(.horizontal, 10)
                .frame(minWidth: 44, minHeight: NP.round)
                .background(Capsule().fill(NP.roundFill))
                .frame(height: DS.minTap)
                .contentShape(Rectangle())
        }
        .accessibilityLabel("Speed")
        .accessibilityValue(Self.times(player.speed))
        .accessibilityIdentifier("now-playing-speed")
    }

    /// "1.5×".
    private static func times(_ speed: Double) -> String { "\(speed.formatted())\u{00D7}" }

    private func bookMenu(_ book: Book) -> some View {
        Menu {
            Button(book.show == nil ? "Go to Book" : "Go to Podcast", systemImage: book.show == nil ? "book" : "dot.radiowaves.left.and.right") {
                opened = OpenedPage(page: book.page)
            }
        } label: { moreCircle }
        .accessibilityLabel("More")
        .accessibilityIdentifier("now-playing-more")
    }

    private var moreCircle: some View {
        Image(systemName: "ellipsis")
            .font(.system(size: 15, weight: .bold))
            .foregroundStyle(.white)
            .frame(width: NP.round, height: NP.round)
            .background(Circle().fill(NP.roundFill))
            .frame(width: 38, height: DS.minTap)
            .contentShape(Rectangle())
    }

    /// "…": Like, add to a playlist, download, Start radio, the album and artist pages, and Copy link.
    private func moreMenu(_ track: Track) -> some View {
        Menu {
            let liked = session.hearts.isLiked(track)
            Button(liked ? "Remove from Likes" : "Like", systemImage: liked ? "heart.slash" : "heart") {
                Haptic.light()
                session.toggleLike(track)
            }
            AddToPlaylistMenu(track: track)
            downloadItem(track)
            moreItems(track)
        } label: { moreCircle }
        .accessibilityLabel("More")
        .accessibilityIdentifier("now-playing-more")
    }

    /// The rest of the Mac's Now Playing menu: Start radio, the album and artist pages, and Copy link.
    @ViewBuilder private func moreItems(_ track: Track) -> some View {
        if let id = track.videoId, track.kind == .song {
            Button("Start Radio", systemImage: "dot.radiowaves.left.and.right") { startRadio(from: id) }
        }
        if let album = track.albumId {
            Button("Go to Album", systemImage: "square.stack") { opened = OpenedPage(page: .album(album)) }
        }
        if track.artists.count > 1 {
            Menu("Go to Artist", systemImage: "music.microphone") {
                ForEach(Array(track.artists.enumerated()), id: \.offset) { index, name in
                    Button(name) { openArtist(track, at: index) }
                }
            }
        } else if let artist = track.artistId {
            Button("Go to Artist", systemImage: "music.microphone") { opened = OpenedPage(page: .artist(artist)) }
        }
        if let link = track.songLink {
            Button("Copy Link", systemImage: "link") {
                UIPasteboard.general.string = link
                player.showNotice("Link copied", seconds: 2)
            }
        }
    }

    /// "Start radio": songs that follow from this one replace the queue, as the row menus' Start radio does.
    private func startRadio(from videoId: String) {
        let choice = player.queue.newChoice()
        Task {
            do {
                let list = try await Browse(session: session).radio(videoId)
                guard player.queue.choice == choice else { return }
                guard let first = list.firstIndex(where: ShelfQueue.playable), let client = session.client else {
                    player.showNotice("No radio for this song")
                    return
                }
                player.play(list, at: first, client: client)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                if player.queue.choice == choice { player.showNotice("Radio failed: \(Browse.message(error))") }
            }
        }
    }

    @ViewBuilder private func downloadItem(_ track: Track) -> some View {
        if DownloadMenu.offers(track) {
            let store = DownloadStore.shared
            switch store.state(of: track.videoId ?? "") {
            case .some(.done):
                Button("Remove Download", systemImage: "trash", role: .destructive) { store.remove(track.videoId ?? "") }
            case .some(.waiting):
                Button("Downloading to iPhone", systemImage: "arrow.down.circle") {}.disabled(true)
            case .some(.failed), .none:
                Button("Download to iPhone", systemImage: "arrow.down.circle") {
                    guard let client = session.client else { return }
                    Task { await store.download(track, client: client) }
                }
            }
        }
    }

    // MARK: Middle: lyrics or Up Next

    @ViewBuilder private func middle(_ track: Track?) -> some View {
        switch model.tab {
        case .lyrics: lyrics(track).padding(.horizontal, NP.inset)
        case .upNext: NPUpNext()
        case .cover: EmptyView()
        }
    }

    @ViewBuilder private func lyrics(_ track: Track?) -> some View {
        switch lyricsLoad(track) {
        case .ready(.some(let lyrics)) where lyrics.synced:
            NPLyrics(lyrics: lyrics, songID: track?.videoId ?? "")
        case .ready(.some(let lyrics)):
            NPPlainLyrics(lyrics: lyrics)
        case .ready(.none), .failed:
            NPEmpty(symbol: "quote.bubble", title: "No Lyrics", line: "There are no lyrics for this song yet.")
        case .loading:
            ProgressView().tint(.white).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    /// What is known about the shown song's lyrics; lyrics kept for another song don't count.
    private func lyricsLoad(_ track: Track?) -> LyricsLoad {
        guard let kept = model.lyrics, kept.id == track?.videoId else { return .loading }
        return kept.load
    }

    /// `1:07` (the Mac's `fmt_time`).
    static func clock(_ seconds: Double) -> String {
        let s = seconds.isFinite ? Int(max(0, seconds)) : 0
        return "\(s / 60):" + String(format: "%02d", s % 60)
    }
}

#if DEBUG
extension NowPlayingPage {
    /// Debug builds launched with `-TapedeckOpen NowPlaying` show this page in place of the shell, for screenshots.
    /// `-TapedeckUpNext` and `-TapedeckLyrics` open those panels (`NowPlayingModel.init`).
    static var openedByLaunchArgument: Bool {
        let args = ProcessInfo.processInfo.arguments
        guard let flag = args.firstIndex(of: "-TapedeckOpen"), args.indices.contains(flag + 1) else { return false }
        return args[flag + 1] == "NowPlaying"
    }
}
#endif

/// An artist or album page opened from Now Playing.
private struct OpenedPage: Identifiable {
    let page: Track.Page
    var id: Track.Page { page }
}
