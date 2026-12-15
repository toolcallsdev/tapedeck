import SwiftUI
import TapeDeckKit

/// Discover: the account's Genius shelves, as the Mac app's 390 px page (`discover_390`). A shelf of songs to play
/// now (`Shelf.drawsRows`) is rows with "Play all"; every other shelf is 148 pt covers that scroll sideways.
struct DiscoverView: View {
    @Environment(Session.self) private var session
    @State private var actions = BrowseActions()
    @State private var feed: Feed?
    @State private var error: String?
    /// What the title's line draws beyond the Mac's 31 pt, on each side; it grows with the text.
    @ScaledMetric(relativeTo: .body) private var titleTrim = Th.lineTrim(Th.pageTitle390)

    var body: some View {
        NavigationStack {
            GeometryReader { geo in
                ScrollView {
                    if let feed {
                        page(feed)
                    } else if let error {
                        Failure(message: error) {
                            self.error = nil
                            Task { await load(refresh: false) }
                        }
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: geo.size.height)
                    } else {
                        VStack(alignment: .leading, spacing: 0) {
                            title
                            DiscoverSkeleton()
                        }
                    }
                }
                .refreshable { await load(refresh: true) }
            }
            .background(BrowseBackground())
            .toolbar(.hidden, for: .navigationBar)
            .browseHost(actions)
        }
        .tint(Th.text)
        .task { await load(refresh: false) }
    }

    private func page(_ feed: Feed) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            title
            if let error {
                // The last feed stays on screen when a refresh fails; the reason sits above it.
                Banner(message: error).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s20)
            }
            ForEach(feed.shelves) { shelf in
                if shelf.drawsRows { QuickShelf(shelf: shelf) } else { CoverShelf(shelf: shelf) }
            }
            // The shell already keeps the page clear of the bar and the capsule; this is the Mac's 24 after the last shelf.
            Color.clear.frame(height: Th.s24)
        }
    }

    /// The page title (`PAGE_TITLE_390`, 18 above and 16 below its 31 pt line). Geist draws a 28 pt line 36.4 pt
    /// high, so the padding gives back the 2.7 pt it adds on each side and the first shelf starts where the Mac's does.
    private var title: some View {
        Text("Discover").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, Th.titleTop390 - titleTrim)
            .padding(.bottom, Th.titleGap390 - titleTrim)
            .padding(.horizontal, Th.pageInset390)
    }

    private func load(refresh: Bool) async {
        if let demo = session.demoFeed { feed = demo; return }
        guard let client = session.client else { return }
        do {
            let loaded = try await client.feed(refresh: refresh)
            feed = loaded
            error = nil
            let urls = loaded.shelves.prefix(4).flatMap(\.items).prefix(24)
                .compactMap { $0.cover.flatMap { client.coverURL($0, px: 300) } }
            CoverLoader.shared.prefetch(urls)
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            self.error = (error as? ClientError)?.errorDescription ?? error.localizedDescription
        }
    }
}

extension Shelf {
    /// Rows of songs with "Play all", as the Mac draws its quick picks (`is_rows_shelf`: "genius-mix"). A shelf whose
    /// id is "songs" (the first shelf of the recorded feed that demo mode shows) holds only songs and is drawn the same way.
    var drawsRows: Bool { isRows || id == "songs" }
}

extension Track {
    /// The link "Copy link" copies for a song (`share_link` in `player/core/src/types.rs`).
    var songLink: String? {
        guard kind == .song, let v = videoId, !v.isEmpty else { return nil }
        return "https://song.link/y/\(v)"
    }
}

extension Player {
    /// This song is the one playing or paused now: its title is drawn in the accent colour.
    func isCurrent(_ t: Track) -> Bool {
        guard let v = t.videoId, !v.isEmpty else { return false }
        return current?.videoId == v
    }
}

/// A shelf's title (`section`) and, when the server sends one, its subtitle under it (`secondary` in `text-3`, 4 pt
/// below). Every kind of shelf draws it the same way; nothing is shown for a missing or empty subtitle.
struct ShelfTitle: View {
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: Th.s4) {
            Text(shelf.title).style(Th.section).lineLimit(1).accessibilityAddTraits(.isHeader)
            if let sub = shelf.subtitle, !sub.isEmpty { Text(sub).style(Th.secondary, Th.text3).lineLimit(1) }
        }
    }
}

/// A shelf of covers (`shelf_390`): the title with its subtitle under it, then cards that scroll sideways to the
/// screen edge.
struct CoverShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BrowseActions.self) private var actions
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ShelfTitle(shelf: shelf)
                .padding(.horizontal, Th.pageInset390)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: Th.shelfGap390) {
                    ForEach(Array(shelf.items.enumerated()), id: \.offset) { i, t in
                        tile(t, at: i).downloadMenu(t)
                    }
                }
            }
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.shelfGapY390)
    }

    @ViewBuilder private func tile(_ t: Track, at i: Int) -> some View {
        if ShelfQueue.playable(t) {
            Button { playShelf(shelf, from: i, session: session, player: player) } label: { CoverTile(track: t) }
                .buttonStyle(PressFade())
        } else if let page = t.page {
            Button { actions.open(page) } label: { CoverTile(track: t) }
                .buttonStyle(PressFade())
        } else {
            CoverTile(track: t)
        }
    }
}

/// A shelf of songs (`quick_390`): the title with "Play all" at its right, then the first four songs as 56 pt rows,
/// each with a "more" button.
struct QuickShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let shelf: Shelf
    @State private var more: Picked?

    /// The song whose "more" sheet is open.
    private struct Picked: Identifiable {
        let track: Track
        var id: String { track.videoId ?? track.title }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // `.p-sec`: with a subtitle the title block and the tool are bottom-aligned, so "Play all" sits beside
            // the subtitle; with the title alone the pill stays centred on it.
            HStack(alignment: (shelf.subtitle ?? "").isEmpty ? .center : .bottom, spacing: Th.s12) {
                ShelfTitle(shelf: shelf)
                Spacer(minLength: 0)
                PlayAllPill {
                    if let first = shelf.items.firstIndex(where: ShelfQueue.playable) { playShelf(shelf, from: first, session: session, player: player) }
                }
                // The pill is 32 pt in the row, as on Library and Likes; its 44 pt tap target reaches past the row.
                .padding(.vertical, -(Th.minTap - Th.buttonH) / 2)
                .accessibilityIdentifier("play-all")
            }
            .padding(.horizontal, Th.pageInset390)
            VStack(spacing: 0) {
                ForEach(Array(shelf.items.prefix(Th.quickRows390).enumerated()), id: \.offset) { i, t in
                    HStack(spacing: 0) {
                        SongRow(track: t).playsOnTap(ShelfQueue.playable(t)) { playShelf(shelf, from: i, session: session, player: player) }.downloadMenu(t)
                        if t.songLink != nil {
                            Button { more = Picked(track: t) } label: { LibraryMore() }
                            .buttonStyle(PressFade())
                            .accessibilityLabel("More for \(t.title)")
                            .accessibilityIdentifier("song-more")
                        }
                    }
                    .padding(.leading, Th.pageInset390)
                    // The "more" button's right dot ends on the 16 pt page edge, under "Play all".
                    .padding(.trailing, LibraryMore.edgePad)
                }
            }
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.quickGap390)
        .sheet(item: $more) { SongSheet(track: $0.track) }
    }
}

/// A song's "more" sheet (the `sheet` of `quick_row_390`, laid out as the web player's `.p-mh` sheet): the song, then
/// what can be done with it: Play next, Add to queue and Copy link.
struct SongSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Th.s12) {
                Cover(url: track.cover, px: 96, size: Th.sheetCover, radius: Th.rCoverMd)
                VStack(alignment: .leading, spacing: 0) {
                    Text(track.title).style(Th.emptyTitle).lineLimit(1)
                    if !track.artistLine.isEmpty { Text(track.artistLine).style(Th.secondary, Th.text2).lineLimit(1) }
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Th.rowPadX)
            .accessibilityElement(children: .combine)
            Th.line.frame(height: Th.lineW).padding(.vertical, Th.s12)
            row(.list, "Play next", id: "song-play-next") { enqueue(next: true) }
            row(.plus, "Add to queue", id: "song-add-to-queue") { enqueue(next: false) }
            row(.export, "Copy link", id: "song-copy-link") { UIPasteboard.general.string = track.songLink }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Th.s12)
        .padding(.top, Th.s28)
        .presentationDetents([.height(Th.sheetH)])
        .presentationDragIndicator(.visible)
        .presentationBackground(Th.solid)
        .presentationCornerRadius(Th.rSheet)
    }

    private func enqueue(next: Bool) {
        guard let client = session.client else { return }
        player.enqueue(track, next: next, client: client)
    }

    /// One row of the sheet: a glyph and a label; a tap runs `action` and closes the sheet.
    private func row(_ icon: Icon, _ label: String, id: String, action: @escaping () -> Void) -> some View {
        Button {
            action()
            dismiss()
        } label: {
            HStack(spacing: Th.paneRowGap) {
                Glyph(icon: icon, size: Th.iconSm, color: Th.text2)
                Text(label).style(Th.bodySm)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Th.rowPadX)
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
        }
        .buttonStyle(MenuRow())
        .accessibilityIdentifier(id)
    }
}

/// In-memory + disk cached cover image loader with higher per-host concurrency and request deduplication.
/// Replaces bare `AsyncImage` so covers don't re-fetch or stall on scroll/selection changes.
@MainActor
final class CoverLoader {
    static let shared = CoverLoader()

    private let memory: NSCache<NSURL, UIImage> = {
        let c = NSCache<NSURL, UIImage>()
        c.countLimit = 400
        c.totalCostLimit = 64 * 1024 * 1024
        return c
    }()

    private let session: URLSession = {
        let cfg = URLSessionConfiguration.default
        cfg.httpMaximumConnectionsPerHost = 16
        cfg.urlCache = URLCache(memoryCapacity: 32 * 1024 * 1024, diskCapacity: 128 * 1024 * 1024)
        cfg.requestCachePolicy = .returnCacheDataElseLoad
        cfg.timeoutIntervalForRequest = 15
        return URLSession(configuration: cfg)
    }()

    private var inflight: [URL: Task<UIImage?, Never>] = [:]

    func cached(_ url: URL) -> UIImage? {
        memory.object(forKey: url as NSURL)
    }

    func load(_ url: URL) async -> UIImage? {
        if let img = memory.object(forKey: url as NSURL) { return img }
        if let existing = inflight[url] { return await existing.value }
        let task = Task<UIImage?, Never> {
            let sess = self.session
            return await Task.detached(priority: .userInitiated) {
                guard let (data, resp) = try? await sess.data(from: url),
                      (resp as? HTTPURLResponse)?.statusCode == 200,
                      let img = UIImage(data: data) else { return nil }
                return img
            }.value
        }
        inflight[url] = task
        let img = await task.value
        inflight.removeValue(forKey: url)
        if let img {
            let cost = Int(img.size.width * img.size.height * img.scale * img.scale * 4)
            memory.setObject(img, forKey: url as NSURL, cost: cost)
        }
        return img
    }

    func prefetch(_ urls: [URL]) {
        for url in urls where memory.object(forKey: url as NSURL) == nil && inflight[url] == nil {
            Task { _ = await self.load(url) }
        }
    }
}

/// A cover: the image, the loading shimmer, or the missing-cover box with a note.
struct Cover: View {
    @Environment(Session.self) private var session
    let url: String?
    let px: Int
    let size: CGFloat
    var radius: CGFloat = Th.rShelfCover
    @State private var loaded: (url: URL, image: UIImage?)?

    var body: some View {
        let src = url.flatMap { u in session.demoFeed != nil ? URL(string: u) : session.client?.coverURL(u, px: px) }
        let shape = RoundedRectangle(cornerRadius: radius)
        let cached = src.flatMap { CoverLoader.shared.cached($0) }
        let image = cached ?? (loaded?.url == src ? loaded?.image : nil)
        let failed = src != nil && cached == nil && loaded?.url == src && loaded?.image == nil
        Group {
            if let image {
                Image(uiImage: image).resizable().scaledToFill()
            } else if src == nil || failed {
                missing
            } else {
                LinearGradient(colors: Th.skeleton, startPoint: .leading, endPoint: .trailing)
            }
        }
        .frame(width: size, height: size)
        .clipShape(shape)
        .accessibilityHidden(true)
        .task(id: src) {
            guard let src, CoverLoader.shared.cached(src) == nil else { return }
            let img = await CoverLoader.shared.load(src)
            loaded = (src, img)
        }
    }

    private var missing: some View {
        ZStack {
            Th.coverMissing
            Glyph(icon: .note, size: (size * Th.coverNote).rounded(), color: Th.text3)
        }
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}

/// A shelf card (`card_390`): a 148 pt cover (a circle for an artist), the title, then the artists ("Artist" under an
/// artist).
struct CoverTile: View {
    @Environment(Player.self) private var player
    let track: Track

    var body: some View {
        let round = track.kind == .artist
        // The second line keeps its place when a song has no artists, so every card in a row has one height.
        let sub = round ? "Artist" : track.artistLine
        VStack(alignment: .leading, spacing: 0) {
            Cover(url: track.cover, px: 300, size: Th.coverShelf390, radius: round ? Th.coverShelf390 / 2 : Th.rShelfCover)
            Text(track.title).style(Th.title, player.isCurrent(track) ? Th.accent : Th.text).lineLimit(1).padding(.top, Th.captionGap)
            Text(sub.isEmpty ? " " : sub).style(Th.secondary, Th.text2).lineLimit(1).padding(.top, Th.captionLineGap)
        }
        .frame(width: Th.coverShelf390, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// A song row (`quick_row_390`): a 44 pt cover, the title (accent while it plays), then the artists.
struct SongRow: View {
    @Environment(Player.self) private var player
    let track: Track

    var body: some View {
        HStack(spacing: Th.s12) {
            Cover(url: track.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
            VStack(alignment: .leading, spacing: 0) {
                Text(track.title).style(Th.title, player.isCurrent(track) ? Th.accent : Th.text).lineLimit(1)
                // A song with no artist keeps its title in the middle of the row, level with the cover and "…".
                if !track.artistLine.isEmpty { Text(track.artistLine).style(Th.secondary, Th.text2).lineLimit(1) }
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: Th.quickRow390)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

// MARK: loading and failure

/// A skeleton block (`.skel`).
struct Skel: View {
    let w: CGFloat
    let h: CGFloat
    var r: CGFloat = Th.rCoverSm

    var body: some View {
        LinearGradient(colors: Th.skeleton, startPoint: .leading, endPoint: .trailing)
            .frame(width: w, height: h)
            .clipShape(RoundedRectangle(cornerRadius: r))
    }
}

/// Loading: blocks in the exact place of the quick-picks rows and of one cover shelf. They pulse 1 → 0.6 → 1.
struct DiscoverSkeleton: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var low = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Skel(w: Th.skelTitleW, h: Th.skelTitleH)
            VStack(alignment: .leading, spacing: 0) {
                ForEach(0..<Th.quickRows390, id: \.self) { k in
                    HStack(spacing: Th.s12) {
                        Skel(w: Th.coverRow390, h: Th.coverRow390, r: Th.rCoverMd)
                        VStack(alignment: .leading, spacing: Th.s6) {
                            Skel(w: Th.skelLine1 - CGFloat(k % 3) * Th.skelLineStep, h: Th.skelLine1H)
                            Skel(w: Th.skelLine2, h: Th.skelLine2H)
                        }
                    }
                    .frame(height: Th.quickRow390)
                }
            }
            .padding(.top, Th.s12)
            Skel(w: Th.skelTitleW, h: Th.skelTitleH).padding(.top, Th.quickGap390)
            // The strip runs off the right edge, as a real shelf does. A scroll view lets it be wider than the screen.
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: Th.shelfGap390) {
                    ForEach(0..<3, id: \.self) { _ in
                        VStack(alignment: .leading, spacing: 0) {
                            Skel(w: Th.coverShelf390, h: Th.coverShelf390, r: Th.rShelfCover)
                            Skel(w: Th.skelCard1, h: Th.skelLine1H).padding(.top, Th.s12)
                            Skel(w: Th.skelCard2, h: Th.skelLine2H).padding(.top, Th.s6)
                        }
                    }
                }
            }
            .scrollDisabled(true)
            .padding(.top, Th.s14)
        }
        .padding(.leading, Th.pageInset390)
        .frame(maxWidth: .infinity, alignment: .leading)
        .opacity(low ? Th.skeletonLow : 1)
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: Th.motionSkeleton).repeatForever(autoreverses: true)) { low = true }
        }
        .accessibilityElement()
        .accessibilityLabel("Loading")
    }
}

/// A failure that blocks the whole page (the Mac's `.empty` layout): the warning glyph, a title, the server's words
/// and Retry.
struct Failure: View {
    let message: String
    let retry: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Glyph(icon: .warning, size: Th.iconEmpty, color: Th.text3)
            Text("Couldn't load this page").style(Th.emptyTitle).padding(.top, Th.emptyIconGap)
            Text(message).style(Th.bodySm, Th.text3).multilineTextAlignment(.center)
                .frame(maxWidth: Th.emptyLineW).padding(.top, Th.emptyGap)
            Button(action: retry) {
                HStack(spacing: Th.hintGap) {
                    Glyph(icon: .refresh, size: Th.iconXs)
                    Text("Retry").style(Th.button)
                }
            }
            .buttonStyle(PillButton())
            .padding(.top, Th.emptyButtonGap - (Th.minTap - Th.buttonH) / 2)
            .accessibilityIdentifier("discover-retry")
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.bottom, Th.emptyLift)
    }
}

/// The secondary pill button (`.btn`): 32 pt high (28 when `small`) on `fill-2`, `fill-3` while pressed, in a 44 pt
/// tap target.
struct PillButton: ButtonStyle {
    var small = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, small ? Th.pillPadSm : Th.pillPad)
            .frame(minHeight: small ? Th.buttonSmH : Th.buttonH)
            .background(configuration.isPressed ? Th.fill3 : Th.fill2, in: Capsule())
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// `.banner`: an amber strip with a warning glyph and the message.
struct Banner: View {
    let message: String

    var body: some View {
        HStack(alignment: .center, spacing: Th.bannerGap) {
            Glyph(icon: .warning, size: Th.icon, color: Th.warn)
            Text(message).style(Th.button, Th.warn).frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, Th.bannerPadL).padding(.trailing, Th.bannerPadR).padding(.vertical, Th.s12)
        .frame(minHeight: Th.bannerH)
        .background(Th.bannerBg, in: RoundedRectangle(cornerRadius: Th.rBanner))
        .overlay(RoundedRectangle(cornerRadius: Th.rBanner).strokeBorder(Th.bannerLine, lineWidth: Th.lineW))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("discover-refresh-error")
    }
}

/// Plays the tapped song at once, with the rest of the shelf after it queued.
@MainActor func playShelf(_ shelf: Shelf, from i: Int, session: Session, player: Player) {
    guard let client = session.client else { return }
    player.play(Array(shelf.items[i...]), at: 0, client: client)
}

extension View {
    /// A real Button (not `.onTapGesture`) so taps inside scroll views never lose the gesture race on iPadOS/iOS.
    @ViewBuilder func playsOnTap(_ enabled: Bool, _ action: @escaping () -> Void) -> some View {
        if enabled {
            Button(action: action) { contentShape(Rectangle()) }.buttonStyle(PressFade())
        } else {
            self
        }
    }
}
