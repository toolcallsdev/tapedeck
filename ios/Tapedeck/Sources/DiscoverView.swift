import SwiftUI
import TapeDeckKit

/// Discover: the account's Genius shelves, as the Mac app's 390 px page (`discover_390`). The quick-picks shelf
/// ("genius-mix") is rows of songs; every other shelf is 148 pt covers that scroll sideways.
struct DiscoverView: View {
    @Environment(Session.self) private var session
    @State private var feed: Feed?
    @State private var error: String?

    var body: some View {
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
                        title(nil)
                        DiscoverSkeleton()
                    }
                }
            }
            .refreshable { await load(refresh: true) }
        }
        .task { await load(refresh: false) }
    }

    private func page(_ feed: Feed) -> some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            title(feed)
            if let error {
                // The last feed stays on screen when a refresh fails; the reason sits above it.
                Banner(message: error).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s20)
            }
            ForEach(feed.shelves) { shelf in
                if shelf.isRows { QuickShelf(shelf: shelf) } else { CoverShelf(shelf: shelf) }
            }
            Color.clear.frame(height: Th.capsuleClearance390)
        }
    }

    /// The page title, with when the feed was made on the same line (the Mac's Discover header). At a text size
    /// where the two don't fit side by side, the time goes under the title.
    private func title(_ feed: Feed?) -> some View {
        let name = Text("Discover").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
        let when = feed.map { Text(updated($0.generated)).style(Th.secondary, Th.text3).lineLimit(1) }
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: Th.s8) {
                name.fixedSize()
                Spacer(minLength: 0)
                when.fixedSize()
            }
            VStack(alignment: .leading, spacing: Th.s4) {
                name
                when
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.top, Th.titleTop390)
        .padding(.bottom, Th.titleGap390)
        .padding(.horizontal, Th.pageInset390)
    }

    private func load(refresh: Bool) async {
        if let demo = session.demoFeed { feed = demo; return }
        guard let client = session.client else { return }
        do {
            feed = try await client.feed(refresh: refresh)
            error = nil
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {
            self.error = (error as? ClientError)?.errorDescription ?? error.localizedDescription
        }
    }

    private func updated(_ generated: Double) -> String {
        let mins = Int(max(0, (Date().timeIntervalSince1970 - generated) / 60).rounded())
        switch mins {
        case 0: return "Updated just now"
        case 1: return "Updated 1 min ago"
        case ..<120: return "Updated \(mins) min ago"
        default: return "Updated \(mins / 60) hr ago"
        }
    }
}

/// A shelf of covers (`shelf_390`): the title with its subtitle under it, then cards that scroll sideways to the
/// screen edge.
struct CoverShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: Th.s4) {
                Text(shelf.title).style(Th.section).accessibilityAddTraits(.isHeader)
                if let sub = shelf.subtitle, !sub.isEmpty { Text(sub).style(Th.secondary, Th.text3).lineLimit(1) }
            }
            .padding(.horizontal, Th.pageInset390)
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(alignment: .top, spacing: Th.shelfGap390) {
                    ForEach(Array(shelf.items.enumerated()), id: \.offset) { i, t in CoverTile(track: t).playsOnTap(ShelfQueue.playable(t)) { playShelf(shelf, from: i, session: session, player: player) }.downloadMenu(t) }
                }
                .scrollTargetLayout()
            }
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
            .scrollTargetBehavior(.viewAligned)
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.shelfGapY390)
    }
}

/// The quick-picks shelf (`quick_390`): the title, then the first four songs as 56 pt rows.
struct QuickShelf: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let shelf: Shelf

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(shelf.title).style(Th.section).accessibilityAddTraits(.isHeader)
                .padding(.horizontal, Th.pageInset390)
            VStack(spacing: 0) {
                ForEach(Array(shelf.items.prefix(Th.quickRows390).enumerated()), id: \.offset) { i, t in SongRow(track: t).playsOnTap(ShelfQueue.playable(t)) { playShelf(shelf, from: i, session: session, player: player) }.downloadMenu(t) }
            }
            .padding(.top, Th.s12)
        }
        .padding(.bottom, Th.quickGap390)
    }
}

/// A cover: the image, the loading shimmer, or the missing-cover box with a note.
struct Cover: View {
    @Environment(Session.self) private var session
    let url: String?
    let px: Int
    let size: CGFloat
    var radius: CGFloat = Th.rShelfCover

    var body: some View {
        let src = url.flatMap { u in session.demoFeed != nil ? URL(string: u) : session.client?.coverURL(u, px: px) }
        let shape = RoundedRectangle(cornerRadius: radius)
        Group {
            if let src {
                AsyncImage(url: src) { phase in
                    switch phase {
                    case .success(let img): img.resizable().scaledToFill()
                    case .failure: missing
                    default: LinearGradient(colors: Th.skeleton, startPoint: .leading, endPoint: .trailing)
                    }
                }
            } else {
                missing
            }
        }
        .frame(width: size, height: size)
        .clipShape(shape)
        .accessibilityHidden(true)
    }

    private var missing: some View {
        ZStack {
            Th.coverMissing
            Glyph(icon: .note, size: (size * Th.coverNote).rounded(), color: Th.text3)
        }
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(Th.line, lineWidth: Th.lineW))
    }
}

/// A shelf card (`card_390`): a 148 pt cover (round for an artist), the title, then the artists.
struct CoverTile: View {
    let track: Track

    var body: some View {
        let round = track.kind == .artist
        VStack(alignment: .leading, spacing: 0) {
            Cover(url: track.cover, px: 320, size: Th.coverShelf390, radius: round ? Th.coverShelf390 / 2 : Th.rShelfCover)
            Text(track.title).style(Th.title).lineLimit(1).padding(.top, Th.captionGap)
            Text(round ? "Artist" : track.artistLine).style(Th.secondary, Th.text2).lineLimit(1).padding(.top, Th.captionLineGap)
        }
        .frame(width: Th.coverShelf390, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// A quick-picks row (`quick_row_390`): a 44 pt cover, the title, then the artists.
struct SongRow: View {
    let track: Track

    var body: some View {
        HStack(spacing: Th.s12) {
            Cover(url: track.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
            VStack(alignment: .leading, spacing: 0) {
                Text(track.title).style(Th.title).lineLimit(1)
                Text(track.artistLine).style(Th.secondary, Th.text2).lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: Th.quickRow390)
        .padding(.horizontal, Th.pageInset390)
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

/// The secondary pill button (`.btn`): 32 pt high on `fill-2`, `fill-3` while pressed, in a 44 pt tap target.
struct PillButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, Th.pillPad)
            .frame(minHeight: Th.buttonH)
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
    /// A tap plays the song; other items (albums, artists) stay as they are until their screens exist.
    @ViewBuilder func playsOnTap(_ enabled: Bool, _ action: @escaping () -> Void) -> some View {
        if enabled {
            contentShape(Rectangle()).onTapGesture(perform: action).accessibilityAddTraits(.isButton)
        } else {
            self
        }
    }
}
