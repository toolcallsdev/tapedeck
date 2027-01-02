import SwiftUI
import UIKit
import TapeDeckKit

/// Spotify's song "…" sheet (`spotify-spec.md` §12): the song's cover, title and artist, a hairline, then 56 pt rows of
/// an icon and a label. A tap runs the action, closes the sheet and, where it helps, says what happened.
struct SongSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let track: Track
    @State private var turning = false
    @State private var addingToPlaylist = false

    var body: some View {
        Group {
            if addingToPlaylist {
                AddToPlaylistSheet(track: track).playlistActions()
            } else {
                actions
            }
        }
        .presentationDetents(addingToPlaylist ? [.large] : [.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(DS.elevated)
        .presentationCornerRadius(DS.rSheet)
        .preferredColorScheme(.dark)
    }

    private var actions: some View {
        let isLiked = session.hearts.isLiked(track)
        return ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 12) {
                    Cover(url: track.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(track.title).font(DS.font(16, .bold)).foregroundStyle(DS.text).lineLimit(1)
                        Text(track.rowSubtitle).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, DS.inset)
                .padding(.top, 28)
                .padding(.bottom, 12)
                .accessibilityElement(children: .combine)
                DS.divider.frame(height: 1)
                    .padding(.bottom, 4)
                if track.kind == .song {
                    row(isLiked ? "heart.fill" : "heart", isLiked ? "Remove from Liked Songs" : "Add to Liked Songs",
                        tint: isLiked ? DS.accent : DS.text, id: "song-like", stays: true) {
                        Haptic.light()
                        session.toggleLike(track)
                    }
                    if ShelfQueue.playable(track) && !PlaylistsModel.shared.forbidden {
                        row("plus.circle", "Add to playlist", id: "song-add-to-playlist", stays: true) {
                            withAnimation(.snappy) { addingToPlaylist = true }
                        }
                    }
                }
                if ShelfQueue.playable(track) {
                    row("text.line.first.and.arrowtriangle.forward", "Play next", id: "song-play-next") {
                        enqueue(next: true)
                        player.showNotice("Playing next: \(track.title)", seconds: 3)
                    }
                    row("text.badge.plus", "Add to queue", id: "song-add-to-queue") {
                        enqueue(next: false)
                        player.showNotice("Added to queue", seconds: 3)
                    }
                }
                if track.kind == .song, let id = track.videoId {
                    let away = session.turnedDown[id] != nil
                    row(away ? "arrow.uturn.backward.circle" : "minus.circle", away ? "Recommend this again" : "Don't recommend this",
                        id: "song-turn-down", stays: true) {
                        Haptic.light()
                        guard !turning else { return }  // one at a time: the last tap has the last word
                        let before = session.turnedDown[id], wasLiked = isLiked
                        let likes = before == true || isLiked  // liked before it was turned down, or since
                        session.turnedDown[id] = away ? nil : wasLiked
                        session.hearts.set(track, away && likes)
                        player.showNotice(away ? "We can recommend this again" : "We won't recommend this again", seconds: 3)
                        guard session.demoFeed == nil, let client = session.client else { return }
                        turning = true
                        Task {
                            defer { turning = false }
                            do {
                                try await Outbox.app.send(track, away ? (likes ? .like : .unlike) : .dislike, through: client)
                            } catch {
                                guard session.client?.token == client.token else { return }  // someone else is signed in now
                                session.turnedDown[id] = before
                                session.hearts.set(track, wasLiked)
                                player.showNotice("That wasn't saved. Try again", seconds: 3)
                            }
                        }
                    }
                }
                tasteRows
                if let link = track.songLink, let url = URL(string: link) {
                    ShareLink(item: url) {
                        rowLabel("square.and.arrow.up", "Share", tint: DS.text)
                    }
                    .buttonStyle(SheetRow())
                    .accessibilityIdentifier("song-share")
                }
                if let link = track.songLink {
                    row("link", "Copy link", id: "song-copy-link") {
                        UIPasteboard.general.string = link
                        player.showNotice("Link copied", seconds: 2)
                    }
                }
            }
            .padding(.bottom, 24)
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    /// Leave the song out of the taste profile, and don't recommend its artist.
    @ViewBuilder private var tasteRows: some View {
        let taste = TasteStore.shared
        if track.kind == .song, let id = track.videoId, !id.isEmpty, session.has(.tasteExclusions) {
            let out = taste.isExcluded("track", id)
            row(out ? "waveform.badge.plus" : "waveform.slash", out ? "Include in taste profile" : "Exclude from taste profile", id: "song-taste") {
                taste.setExcluded(!out, "track", id, player: player)
            }
        }
        if let name = track.leadArtist, session.has(.tasteBlocklist) {
            let blocked = taste.isBlocked(artist: name)
            row(blocked ? "arrow.uturn.backward" : "hand.raised", blocked ? "Recommend artist again" : "Don't recommend artist", id: "song-block-artist") {
                if blocked { taste.unblock(artist: name, player: player) } else { taste.block(artist: name, player: player) }
            }
        }
    }

    private func enqueue(next: Bool) {
        guard let client = session.client else { return }
        player.enqueue(track, next: next, client: client)
    }

    /// One 56 pt row: a 24 pt symbol and a 16 pt label. A tap runs `action` and, unless `stays`, closes the sheet.
    private func row(_ symbol: String, _ label: String, tint: Color = DS.text, id: String, stays: Bool = false,
                     action: @escaping () -> Void) -> some View {
        Button {
            action()
            if !stays { Haptic.light(); dismiss() }
        } label: {
            rowLabel(symbol, label, tint: tint)
        }
        .buttonStyle(SheetRow())
        .accessibilityIdentifier(id)
    }

    private func rowLabel(_ symbol: String, _ label: String, tint: Color) -> some View {
        HStack(spacing: 16) {
            Image(systemName: symbol).font(.system(size: 21, weight: .regular)).foregroundStyle(tint)
                .frame(width: 26)
            Text(label).font(DS.rowTitle).foregroundStyle(DS.text)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, DS.inset + 2)
        .frame(minHeight: 56)
        .contentShape(Rectangle())
    }
}

/// A sheet row while pressed: a faint fill, as Spotify's.
struct SheetRow: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background(configuration.isPressed ? Color.white.opacity(0.06) : .clear)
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

    /// Puts an image in memory for `url` (the demo's plain covers).
    func keep(_ image: UIImage, for url: URL) { memory.setObject(image, forKey: url as NSURL) }

    func cached(_ url: URL) -> UIImage? {
        memory.object(forKey: url as NSURL)
    }

    func load(_ url: URL) async -> UIImage? {
        if let img = memory.object(forKey: url as NSURL) { return img }
        if let existing = inflight[url] { return await existing.value }
        let task = Task<UIImage?, Never> {
            let sess = self.session
            return await Task.detached(priority: .userInitiated) {
                // Three tries (0 s, 1 s, 2 s apart), as Selfstream's `RemoteImage`: one dropped request on a
                // phone network must not leave a grey square until the row scrolls away and back.
                for attempt in 0..<3 {
                    if Task.isCancelled { return nil }
                    if let (data, resp) = try? await sess.data(from: url) {
                        let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
                        if status == 200, let img = UIImage(data: data) {
                            // Decode here, off the main thread, so the first draw of a cover never stalls a scroll.
                            return await img.byPreparingForDisplay() ?? img
                        }
                        // The server answered and the cover isn't there (404, 403…): trying again won't change that.
                        if (400..<500).contains(status) { return nil }
                    }
                    if attempt < 2 { try? await Task.sleep(for: .seconds(Double(attempt + 1))) }
                }
                return nil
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
            // A cover that arrives late fades in (0.2 s) instead of popping over the placeholder.
            withAnimation(.easeOut(duration: 0.2)) { loaded = (src, img) }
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
