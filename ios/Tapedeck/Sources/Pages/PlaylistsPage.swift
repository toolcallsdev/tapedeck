import SwiftUI
import TapeDeckKit

/// Playlists (the pill under Library): the signed-in person's own playlists, as the Playlists section of the Mac
/// app's Now Playing column (`column_playlists` in `player/ui/src/view/playlists.rs`), laid out as the web player's
/// phone lists (`.p-li`). A row opens the playlist; the last rows make one, import one from a link, or open
/// "Bring your library".
struct PlaylistsPage: View {
    @Environment(Session.self) private var session
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var model = PlaylistsModel.shared
    /// The import screen is up; `linkFirst` opens it with the cursor in the link field.
    @State private var bringing = false
    @State private var linkFirst = false

    private enum Screen { case list, playlist, bring }
    private var screen: Screen { bringing ? .bring : model.openID != nil ? .playlist : .list }

    var body: some View {
        ZStack {
            switch screen {
            case .list:
                list.transition(.move(edge: .leading))
            case .playlist:
                PlaylistDetailView(model: model).transition(.move(edge: .trailing))
            case .bring:
                PlaylistImportView(model: model, linkFirst: linkFirst) { bringing = false }
                    .transition(.move(edge: .trailing))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .playlistToast(model.toast)
        .animation(reduceMotion ? nil : .easeOut(duration: Th.motionPush), value: screen)
        .task(id: session.client?.token) { await run() }
    }

    /// Load, then reload every 1.5 s what an import is still filling in, for as long as this page is on screen.
    private func run() async {
        model.attach(session.client, demo: session.demoFeed != nil) { session.signedOut() }
        await model.loadLists()
        #if DEBUG
        await openForScreenshot()
        #endif
        await model.loadImport()
        while true {
            do { try await Task.sleep(for: .milliseconds(Th.playlistPollMs)) } catch { return }
            await model.poll()
            if model.importRunning {
                await model.loadImport()
                // The import ended: its playlists are in the list now.
                if !model.importRunning { await model.loadLists() }
            }
        }
    }

    // MARK: the list

    /// The server's words when this token can't have playlists (an agent's): the whole page says so.
    private var refusal: String? {
        if model.forbidden, case .failed(let words) = model.lists { return words }
        return nil
    }

    private var list: some View {
        GeometryReader { geo in
            ScrollView {
                if let refusal {
                    Failure(message: refusal) { Task { await model.loadLists() } }
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: geo.size.height)
                } else {
                    VStack(alignment: .leading, spacing: 0) {
                        Text("Playlists").style(Th.pageTitle390).lineLimit(1).accessibilityAddTraits(.isHeader)
                            .padding(.top, Th.titleTop390)
                            .padding(.bottom, Th.titleGap390)
                            .padding(.horizontal, Th.pageInset390)
                        rows
                        Color.clear.frame(height: Th.capsuleClearance390)
                    }
                }
            }
            .refreshable { await model.loadLists() }
        }
    }

    @ViewBuilder private var rows: some View {
        switch model.lists {
        case .idle, .loading:
            PlaylistListSkeleton()
        case .failed(let words):
            // New and Import still work while the list can't load.
            Banner(message: words).padding(.horizontal, Th.pageInset390).padding(.bottom, Th.s12)
            actions
        case .ready(let playlists):
            ForEach(playlists) { p in
                Button { Task { await model.open(p.id) } } label: {
                    PlaylistListRow(glyph: PlaylistIcon.playlist, label: p.name, end: end(p), endIsCount: p.state == "ready", caret: true)
                }
                .buttonStyle(PlaylistRowPress())
                .accessibilityIdentifier("playlist-row")
            }
            actions
        }
    }

    /// What a row says on the right: how many songs, or where its import is.
    private func end(_ p: MyPlaylistRow) -> String {
        switch p.state {
        case "importing": "Importing\u{2026}"
        case "failed": "Stopped"
        default: String(p.count)
        }
    }

    @ViewBuilder private var actions: some View {
        Button { Task { await model.newPlaylist() } } label: {
            PlaylistListRow(glyph: Icon.plus.rawValue, label: PlaylistText.newPlaylist, ink: Th.text2)
        }
        .buttonStyle(PlaylistRowPress())
        .accessibilityIdentifier("playlist-new")
        Button { linkFirst = true; bringing = true } label: {
            PlaylistListRow(glyph: PlaylistIcon.link, label: "Import from a link", ink: Th.text2)
        }
        .buttonStyle(PlaylistRowPress())
        .accessibilityIdentifier("playlist-import-link")
        Button { linkFirst = false; bringing = true } label: {
            PlaylistListRow(glyph: Icon.download.rawValue, label: "Bring your library", ink: Th.text2, caret: true)
        }
        .buttonStyle(PlaylistRowPress())
        .accessibilityIdentifier("playlist-bring")
    }

    #if DEBUG
    /// The word after a launch argument: `-TapedeckOpen Playlists` gives "Playlists".
    private static func launchWord(_ flag: String) -> String? {
        let args = ProcessInfo.processInfo.arguments
        guard let i = args.firstIndex(of: flag), args.indices.contains(i + 1) else { return nil }
        return args[i + 1]
    }

    /// Debug builds launched with `-TapedeckOpen Playlists` show this page in place of Discover.
    static var opensAtLaunch: Bool { launchWord("-TapedeckOpen") == "Playlists" }

    /// Screenshots: `-TapedeckPlaylists <screen>` opens one of the screens behind the list, with demo data.
    private func openForScreenshot() async {
        let rows = model.lists.ready ?? []
        switch Self.launchWord("-TapedeckPlaylists") {
        case "playlist":
            if let p = rows.first(where: { $0.state == "ready" && $0.count > 0 }) ?? rows.first { await model.open(p.id) }
        case "importing":
            if let p = rows.first(where: { $0.state == "importing" }) { await model.open(p.id) }
        case "import":
            bringing = true
        case "import-running":
            model.showDemoImport(running: true)
            bringing = true
        case "import-done":
            model.showDemoImport(running: false)
            bringing = true
        default:
            break
        }
    }
    #endif
}

// MARK: parts the three playlist screens share

/// One row of a phone list (`.p-li`): 52 pt high, an icon in a 24 pt column, the label, then a count or a state and
/// a caret, with a hairline under it.
struct PlaylistListRow: View {
    let glyph: Character
    let label: String
    var ink: Color = Th.text
    var end: String?
    /// The right-hand text is a number (mono) and not a state.
    var endIsCount = false
    var caret = false

    var body: some View {
        HStack(spacing: Th.s14) {
            PhGlyph(glyph, size: Th.icon390, color: Th.text2).frame(width: Th.listIconW390)
            Text(label).style(Th.title, ink).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            if let end { Text(end).style(endIsCount ? Th.num : Th.secondarySm, Th.text3).lineLimit(1) }
            if caret { Glyph(icon: .caretRight, size: Th.iconXs, color: Th.text3) }
        }
        .frame(minHeight: Th.listRow390)
        .padding(.horizontal, Th.pageInset390)
        .contentShape(Rectangle())
        .overlay(alignment: .bottom) { Th.line.frame(height: Th.lineW).padding(.horizontal, Th.pageInset390) }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
    }
}

/// Loading: blocks where the first rows will be.
struct PlaylistListSkeleton: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(0..<Th.quickRows390, id: \.self) { k in
                HStack(spacing: Th.s14) {
                    Skel(w: Th.listIconW390, h: Th.listIconW390)
                    Skel(w: Th.skelLine1 - CGFloat(k % 3) * Th.skelLineStep, h: Th.skelLine1H)
                }
                .frame(height: Th.listRow390)
            }
        }
        .padding(.horizontal, Th.pageInset390)
        .accessibilityElement()
        .accessibilityLabel("Loading")
    }
}

/// The round button of a pushed screen's top row (`.p-rb`): 36 pt across, in a 44 pt tap target.
struct PlaylistRound: View {
    let glyph: Character

    var body: some View {
        PhGlyph(glyph, size: Th.iconRound390)
            .frame(width: Th.roundButton390, height: Th.roundButton390)
            .background(Th.fill2, in: Circle())
            .overlay(Circle().strokeBorder(Th.line2, lineWidth: Th.lineW))
            .frame(width: Th.minTap, height: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// The top row of a pushed screen (`.p-nav`): Back on the left, the screen's own button on the right.
struct PlaylistNav<Trailing: View>: View {
    let back: () -> Void
    let trailing: Trailing

    init(back: @escaping () -> Void, @ViewBuilder trailing: () -> Trailing) {
        self.back = back
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: Th.s8) {
            Button(action: back) { PlaylistRound(glyph: Icon.caretLeft.rawValue) }
                .accessibilityLabel("Back")
                .accessibilityIdentifier("playlist-back")
            Spacer(minLength: 0)
            trailing
        }
        .frame(height: Th.minTap)
        // The drawn button sits at the page inset; its tap target reaches 4 pt past it.
        .padding(.horizontal, Th.pageInset390 - (Th.minTap - Th.roundButton390) / 2)
    }
}

/// The Mac app's toast (`toast_view`): one line on `solid-2`, above where the capsule floats.
private struct PlaylistToast: ViewModifier {
    let text: String?

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let text {
                    Text(text).style(Th.bodySm).multilineTextAlignment(.center)
                        .padding(.horizontal, Th.toastPadL)
                        .padding(.vertical, Th.s8)
                        .frame(minHeight: Th.toastH)
                        .background(Th.solid2, in: RoundedRectangle(cornerRadius: Th.rBox))
                        .overlay(RoundedRectangle(cornerRadius: Th.rBox).strokeBorder(Th.line2, lineWidth: Th.lineW))
                        .shadow(color: .black.opacity(Th.shadowToastAlpha), radius: Th.shadowToastBlur / 2, y: Th.shadowToastY)
                        .padding(.horizontal, Th.pageInset390)
                        .padding(.bottom, Th.capsuleBottom390 + Th.capsuleH390 + Th.s12)
                        .transition(.opacity.combined(with: .offset(y: Th.toastRise)))
                        .accessibilityIdentifier("playlist-toast")
                }
            }
            .animation(.easeOut(duration: Th.motionToastIn), value: text)
            .onChange(of: text) { _, new in
                if let new { AccessibilityNotification.Announcement(new).post() }
            }
    }
}

extension View {
    /// Shows the playlist model's toast over this view. The Playlists page has it; a page that offers
    /// "Add to playlist" adds `.playlistToast(PlaylistsModel.shared.toast)` to say where the song went.
    func playlistToast(_ text: String?) -> some View { modifier(PlaylistToast(text: text)) }
}
