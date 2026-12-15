import SwiftUI
import TapeDeckKit

// Parts the Library, Likes and Activity pages share: the Mac app's page header, track row, pill button, chip,
// empty state, skeleton rows and toast (`player/ui/src/view/parts.rs`, `widgets.rs`), laid out for a phone as the
// web player's phone pages are (`src/tapedeck/web`). Every name starts with `Library` so no other page's parts
// clash with them.

/// A Phosphor glyph by code point (`Glyph` draws only the cases of `Icon`).
struct LibraryGlyph: View {
    let code: Character
    var size: CGFloat = Th.iconSm
    var fill = false
    var color: Color = Th.text

    var body: some View {
        Text(String(code)).font(.custom(fill ? "Phosphor-Fill" : "Phosphor", fixedSize: size)).foregroundStyle(color)
            .accessibilityHidden(true)
    }
}

/// The frame of a page: it scrolls, pulls to refresh, and is at least as tall as the screen, so an empty state
/// sits in the middle of the room under the header.
struct LibraryScroll<Content: View>: View {
    let refresh: () async -> Void
    let content: Content

    init(refresh: @escaping () async -> Void, @ViewBuilder content: () -> Content) {
        self.refresh = refresh
        self.content = content()
    }

    var body: some View {
        GeometryReader { geo in
            ScrollView {
                VStack(spacing: 0) { content }
                    .frame(maxWidth: .infinity, minHeight: geo.size.height, alignment: .top)
            }
            .refreshable { await refresh() }
            .scrollDismissesKeyboard(.immediately)
        }
    }
}

/// The page header (`.hd`) under the Library tab's pills: the current pill already names the page, so only the
/// head's line is shown. The title stays for VoiceOver, read with the line as the page's heading.
struct LibraryTitle: View {
    let title: String
    var sub: String?

    var body: some View {
        Text(sub ?? " ").style(Th.secondary, Th.text3)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, Th.s8)
            .padding(.horizontal, Th.pageInset390)
            .accessibilityLabel([title, sub].compactMap { $0 }.joined(separator: ". "))
            .accessibilityAddTraits(.isHeader)
    }
}

/// "Play all" wherever it appears (Discover's quick picks, Library, Likes): one component at one size, the Mac's
/// `Pill::Secondary` at `BUTTON_H` (32), the height of the web phone's `.p-pill` too.
struct PlayAllPill: View {
    let action: () -> Void

    var body: some View {
        LibraryPill(icon: .play, title: "Play all", kind: .secondary, small: false, action: action)
    }
}

/// A pill button (`.btn`): white, `fill-2`, or an outline; 32 pt high, or 28 when `small`, in a 44 pt tap target.
struct LibraryPill: View {
    enum Kind { case primary, secondary, ghost }

    var icon: Icon?
    let title: String
    var kind: Kind = .secondary
    var small = false
    let action: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let ink = kind == .primary ? Th.inverse : Th.text
        Button(action: action) {
            HStack(spacing: Th.hintGap) {
                if let icon { Glyph(icon: icon, size: Th.iconXs, color: ink) }
                Text(title).style(small ? Th.buttonSm : Th.button, ink).lineLimit(1)
            }
        }
        .buttonStyle(PillStyle(kind: kind, small: small))
        .opacity(enabled ? 1 : Th.disabled)
    }

    private struct PillStyle: ButtonStyle {
        let kind: Kind
        let small: Bool

        func makeBody(configuration: Configuration) -> some View {
            configuration.label
                .padding(.horizontal, small ? Th.pillPadSm : Th.pillPad)
                .frame(minHeight: small ? Th.buttonSmH : Th.buttonH)
                .background(fill(configuration.isPressed), in: Capsule())
                .overlay(Capsule().strokeBorder(kind == .ghost ? Th.line2 : Color.clear, lineWidth: Th.lineW))
                .frame(minHeight: Th.minTap)
                .contentShape(Rectangle())
        }

        private func fill(_ pressed: Bool) -> Color {
            switch kind {
            case .primary: return Th.text.opacity(pressed ? 1 - Th.pressedMix : 1)
            case .secondary: return pressed ? Th.fill3 : Th.fill2
            case .ghost: return pressed ? Th.fill1 : Color.clear
            }
        }
    }
}

/// A song row at phone width (`quick_row_390`): a 44 pt cover, the title (accent while it plays) and the artists.
/// A tap plays it. `trailing` holds the state mark and the "more" button.
struct LibrarySongRow<Trailing: View>: View {
    let track: Track
    let playing: Bool
    let play: () -> Void
    let trailing: Trailing

    init(track: Track, playing: Bool, play: @escaping () -> Void, @ViewBuilder trailing: () -> Trailing) {
        self.track = track
        self.playing = playing
        self.play = play
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: 0) {
            Button(action: play) {
                HStack(spacing: Th.s12) {
                    Cover(url: track.cover, px: 96, size: Th.coverRow390, radius: Th.rCoverMd)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(track.title).style(Th.title, playing ? Th.accent : Th.text).lineLimit(1)
                        // A song with no artist keeps its title in the middle of the row.
                        if !track.artists.isEmpty { Text(track.artistLine).style(Th.secondary, Th.text2).lineLimit(1) }
                    }
                    Spacer(minLength: 0)
                }
                .frame(minHeight: Th.quickRow390)
                .padding(.leading, Th.s8)
                .contentShape(Rectangle())
            }
            .buttonStyle(Press())
            trailing
        }
        // The row is 8 pt wider than its content on the left, as the Mac's rows are, so the pressed fill has room.
        .padding(.leading, Th.pageInset390 - Th.s8)
        // The "…" sits where Discover's does: its right dot on the 16 pt page edge.
        .padding(.trailing, LibraryMore.edgePad)
    }

    /// The Mac's hovered row: `fill-1` with the row radius, here while the finger is down.
    private struct Press: ButtonStyle {
        func makeBody(configuration: Configuration) -> some View {
            configuration.label
                .background(configuration.isPressed ? Th.fill1 : Color.clear, in: RoundedRectangle(cornerRadius: Th.rRow))
        }
    }
}

/// The "more" glyph of every song row (Discover, Library, Likes, album and artist pages): Phosphor MORE in `text-2`,
/// centred in a 44 pt tap target. It is 22 pt, the size the Mac's 390 layout gives MORE in the player header
/// (`ICON_CAPSULE_390`): there its three dots span 14 pt, as wide as the 16 pt filled heart (14) and the owned check
/// (13.3) beside it, and each dot is 2 to 2.3 pt across against the check's 1.3 pt ring, so it carries the same weight.
/// At 20 pt it spanned 12.7 and read lighter than them.
struct LibraryMore: View {
    static let size = Th.iconCapsule390
    /// Phosphor's dots-three draws its ink from 3/16 to 13/16 of the em, so the right dot ends 5/16 of the icon
    /// size right of the glyph's centre.
    private static let inkHalf = size * 5 / 16
    /// The space a row leaves after the button, so the right dot ends on the 16 pt page edge, where "Play all"
    /// and the account button end.
    static let edgePad = Th.pageInset390 - (Th.minTap / 2 - inkHalf)

    var body: some View {
        Glyph(icon: .more, size: Self.size, color: Th.text2)
            .frame(width: Th.minTap, height: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// A row's "…" menu on Library and Likes: the page's own items, then the Mac's Copy link (`row_menu`), which shows
/// its "Link copied" toast. A row with nothing to offer keeps the button's width, so every state slot lines up.
struct LibraryRowMenu<Items: View>: View {
    let track: Track
    @Binding var toast: String?
    let items: Items

    init(track: Track, toast: Binding<String?>, @ViewBuilder items: () -> Items) {
        self.track = track
        self._toast = toast
        self.items = items()
    }

    var body: some View {
        if let link = track.songLink {
            Menu {
                QueueMenuItems(track: track)
                items
                Button("Copy link") {
                    UIPasteboard.general.string = link
                    toast = "Link copied"
                }
            } label: {
                LibraryMore()
            }
            .accessibilityLabel("More for \(track.title)")
            .accessibilityIdentifier("row-more")
        } else {
            Color.clear.frame(width: Th.minTap, height: Th.minTap)
        }
    }
}

/// A 22 pt chip (`.chip`): `fill-2` and `text-2`, or a state colour on its 13% tint.
struct LibraryChip: View {
    let label: String
    let tone: Job.Tone

    var body: some View {
        Text(label).style(Th.labelSm, ink).lineLimit(1)
            .padding(.horizontal, Th.s8)
            .frame(minHeight: Th.chipH)
            .background(tint, in: Capsule())
    }

    private var ink: Color {
        switch tone {
        case .plain: return Th.text2
        case .ok: return Th.accent
        case .bad: return Th.danger
        }
    }

    private var tint: Color {
        switch tone {
        case .plain: return Th.fill2
        case .ok: return Th.accent.opacity(Th.chipAlpha)
        case .bad: return Th.danger.opacity(Th.chipAlpha)
        }
    }
}

/// An empty page (`.empty`): a glyph, a title, one sentence and an optional button, centred in the room it gets.
struct LibraryEmpty<Action: View>: View {
    let glyph: Character
    let title: String
    let line: String
    let action: Action

    init(glyph: Character, title: String, line: String, @ViewBuilder action: () -> Action) {
        self.glyph = glyph
        self.title = title
        self.line = line
        self.action = action()
    }

    var body: some View {
        VStack(spacing: 0) {
            LibraryGlyph(code: glyph, size: Th.iconEmpty, color: Th.text3)
            Text(title).style(Th.emptyTitle).multilineTextAlignment(.center).padding(.top, Th.emptyIconGap)
            Text(line).style(Th.bodySm, Th.text3).multilineTextAlignment(.center)
                .frame(maxWidth: Th.emptyLineW).padding(.top, Th.emptyGap)
            action
        }
        .padding(.horizontal, Th.pageInset390)
        .padding(.top, Th.s24)
        .padding(.bottom, Th.emptyLift + Th.s24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

extension LibraryEmpty where Action == EmptyView {
    init(glyph: Character, title: String, line: String) {
        self.init(glyph: glyph, title: title, line: line) { EmptyView() }
    }
}

/// A failure that blocks the whole page (`failure`): the server's words and Retry, or, for a 403, who may see it.
struct LibraryFailure: View {
    let error: ClientError
    let retry: () -> Void

    var body: some View {
        if error == .status(403) {
            LibraryEmpty(glyph: LibraryIcon.eyeSlash, title: "Only the owner can see this",
                         line: "This account signed in with a token that can't open this page.")
        } else {
            LibraryEmpty(glyph: Icon.warning.rawValue, title: "Couldn't load this page", line: error.errorDescription ?? "") {
                LibraryPill(icon: .refresh, title: "Retry", action: retry)
                    .padding(.top, Th.emptyButtonGap - (Th.minTap - Th.buttonH) / 2)
                    .accessibilityIdentifier("library-retry")
            }
        }
    }
}

/// Loading: six rows of blocks where the song rows will be. They pulse 1 → 0.6 → 1.
struct LibrarySkeleton: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var low = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(0..<Th.skelRows, id: \.self) { k in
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

/// The Mac app's toast: one line on `solid-2`, just above where the capsule floats. It leaves by itself.
private struct LibraryToast: ViewModifier {
    @Binding var text: String?

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let text {
                    Text(text).style(Th.bodySm).multilineTextAlignment(.center)
                        .padding(.horizontal, Th.toastPadL)
                        .padding(.vertical, Th.s8)
                        .frame(minHeight: Th.toastH)
                        .glass(RoundedRectangle(cornerRadius: Th.rBox))
                        .padding(.horizontal, Th.pageInset390)
                        .padding(.bottom, Th.capsuleBottom390 + Th.capsuleH390 + Th.s12)
                        .transition(.opacity.combined(with: .offset(y: Th.toastRise)))
                        .accessibilityIdentifier("toast")
                        .task(id: text) {
                            try? await Task.sleep(for: .seconds(Th.motionToastStay))
                            if !Task.isCancelled { withAnimation(.easeIn(duration: Th.motionToastOut)) { self.text = nil } }
                        }
                }
            }
            .animation(.easeOut(duration: Th.motionToastIn), value: text)
            .onChange(of: text) { _, new in
                if let new { AccessibilityNotification.Announcement(new).post() }
            }
    }
}

extension Player {
    /// The player's notice as a toast binding (`libraryToast`): set by the player, cleared by the toast.
    var noticeBinding: Binding<String?> {
        Binding(get: { self.notice }, set: { if $0 == nil { self.clearNotice() } })
    }
}

extension View {
    /// Shows `text` as a toast while it is set.
    func libraryToast(_ text: Binding<String?>) -> some View { modifier(LibraryToast(text: text)) }
}

/// Any failure of a server call as a `ClientError`, so a page can show its words.
func libraryError(_ error: any Error) -> ClientError {
    error as? ClientError ?? .network(error.localizedDescription)
}

#if DEBUG
/// Demo mode (`-TapedeckDemo`) has no server: the pages show the Mac app's recorded answers, read in place.
enum LibraryDemo {
    private static func fixture<T: Decodable>(_ name: String) -> T? {
        let repo = (0..<5).reduce(URL(fileURLWithPath: #filePath)) { u, _ in u.deletingLastPathComponent() }
        guard let data = try? Data(contentsOf: repo.appendingPathComponent("player/core/tests/fixtures/\(name)")) else { return nil }
        return try? Client.decoder.decode(T.self, from: data)
    }

    /// The recorded library (its rows have covers), each row with the job the owner's recording gives it.
    static var library: [Track] {
        let owner: [Track] = fixture("library_owner_public.json") ?? []
        let rows: [Track] = fixture("library_public.json") ?? []
        return rows.map { row in
            var r = row
            r.owned = true
            r.job = owner.first { $0.videoId == row.videoId }?.job
            return r
        }
    }

    /// No recording of likes exists: the songs of the recorded feed stand in for them.
    static func likes(_ feed: Feed?) -> [Track] {
        (feed?.shelves ?? []).flatMap(\.items).filter { $0.kind == .song && $0.videoId != nil }.map { song in
            var t = song
            t.liked = true
            return t
        }
    }

    static var jobs: [Job] { fixture("jobs_public.json") ?? [] }
}
#endif
