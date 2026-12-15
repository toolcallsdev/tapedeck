import SwiftUI
import UIKit
import TapeDeckKit

/// Where the signed-in app is: which tab, which page of the Library tab, and any page opened from the account menu.
@MainActor @Observable
final class Router {
    enum Tab: String { case discover = "Discover", library = "Library", search = "Search" }
    /// The pages of the Library tab, in the pill row's order.
    enum Section: String, CaseIterable, Identifiable {
        case library = "Library", likes = "Likes", playlists = "Playlists", history = "History", activity = "Activity"
        var id: Self { self }
    }
    /// The pages behind the account menu.
    enum Account: String, CaseIterable { case profile = "Profile", privacy = "Privacy", downloads = "Downloads", system = "System" }

    var tab = Tab.discover
    var section = Section.library
    /// A page opened from the account menu. It covers the tab's page until Back.
    var account: Account?
    var menuOpen = false
    /// Set by a tap on the capsule. The Now Playing screen presents itself from this.
    var nowPlayingOpen = false

    init() {
        #if DEBUG
        // `-TapedeckOpen Likes` (any page's name) starts on that page, for looking at one page in the Simulator.
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "-TapedeckOpen"), args.indices.contains(i + 1) {
            let name = args[i + 1]
            if let s = Section(rawValue: name) { tab = .library; section = s }
            else if let a = Account(rawValue: name) { account = a }
            else if let t = Tab(rawValue: name) { tab = t }
        }
        #endif
    }

    func open(_ tab: Tab) {
        account = nil
        menuOpen = false
        self.tab = tab
    }
}

/// Signed in. The header and the pages are the Mac app's 390 px frame (`shell_390`); the bottom of the screen is the
/// web player's phone dock (`src/tapedeck/web/index.html`, `#dock`): the mini-player capsule over a glass pill of tabs
/// and a round Search button. The page pills of the Mac frame are the Library tab's own row.
struct AppShell: View {
    @State private var router = Router()
    @State private var dockHeight: CGFloat = 0
    /// The keyboard is up: the dock is hidden, so it never rides up over the page.
    @State private var keyboardUp = false
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(BackroomsLink.self) private var link

    var body: some View {
        Group {
            // iOS 26.1 and later: the system tab bar, in Liquid Glass, as Veil Messenger's (`TabView` with tabs).
            if #available(iOS 26.1, *) {
                GlassTabs()
            } else {
                dockShell
            }
        }
        .overlay(alignment: .topTrailing) {
            if router.menuOpen { AccountMenu() }
        }
        .background(Th.window().ignoresSafeArea())
        .animation(.easeOut(duration: 0.12), value: router.menuOpen)
        // Backrooms' questions are asked from the app's root, under this cover: close it so they show.
        .onChange(of: link.confirm != nil || link.ask != nil) { _, asking in
            if asking { router.nowPlayingOpen = false }
        }
        // The player's notices ("Playing next: …", a song that failed and was skipped) over every page, above the dock.
        .overlay {
            Color.clear.libraryToast(player.noticeBinding).padding(.bottom, Th.rootToastLift).allowsHitTesting(false)
        }
        .fullScreenCover(isPresented: $router.nowPlayingOpen) {
            NowPlayingPage().environment(session).environment(player)
        }
        .environment(router)
    }

    /// Before iOS 26: the web player's dock, drawn by the app.
    private var dockShell: some View {
        GeometryReader { geo in
            // `.p-dock`: `max(safe area - 12, 12)` under the bar, so it sits just above the home indicator.
            let under = max(geo.safeAreaInsets.bottom - Th.pDockLift, Th.pDockLift)
            ZStack(alignment: .bottom) {
                VStack(spacing: 0) {
                    ShellHeader()
                    if router.account != nil {
                        BackRow()
                    } else if router.tab == .library {
                        SectionPills()
                    }
                    ShellPages(tab: nil)
                }
                // Every page scrolls, and centres what it centres, clear of the bar and the capsule.
                .safeAreaPadding(.bottom, keyboardUp ? 0 : max(0, dockHeight - Th.pDockTop + Th.s8))
                // With the keyboard up the safe area ends at the keyboard, so the dock would sit on top of it, over
                // the page. It leaves until the keyboard is down again.
                if !keyboardUp {
                    Dock(under: under, fadesOut: router.account != nil)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { dockHeight = $0 }
                        .transition(.opacity)
                }
            }
            .animation(.easeOut(duration: 0.12), value: keyboardUp)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .ignoresSafeArea(.container, edges: .bottom)
        }
        // Back once the keyboard is fully down: the safe area is the screen's own again by then.
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in keyboardUp = true }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in keyboardUp = false }
    }
}

/// The page under the header. `tab` nil: the dock's single frame, which shows whichever tab is current and keeps
/// Discover loaded under the other pages. A tab: that tab's own page (the system tab view keeps each tab alive).
struct ShellPages: View {
    @Environment(Router.self) private var router
    let tab: Router.Tab?

    var body: some View {
        let current = tab ?? router.tab
        let onDiscover = router.account == nil && current == .discover
        return ZStack {
            if tab == nil || tab == .discover {
                DiscoverView()
                    .opacity(onDiscover ? 1 : 0)
                    .allowsHitTesting(onDiscover)
                    .accessibilityHidden(!onDiscover)
            }
            if let account = router.account {
                switch account {
                case .profile: ProfilePage()
                case .privacy: PrivacyPage()
                case .downloads: DownloadsPage()
                case .system: SystemPage()
                }
            } else if current == .library {
                switch router.section {
                case .library: LibraryPage()
                case .likes: LikesPage()
                case .playlists: PlaylistsPage()
                case .history: HistoryPage()
                case .activity: ActivityPage()
                }
            } else if current == .search {
                SearchPage()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// The header of the 390 px frame: logo and wordmark on the left, the account button on the right. Search is the
/// round button in the bottom bar, so the header has no second way in.
struct ShellHeader: View {
    @Environment(Router.self) private var router

    var body: some View {
        HStack(spacing: 0) {
            HStack(spacing: Th.brandGap) {
                Glyph(icon: .vinyl, size: Th.iconLogo)
                Text("tapedeck").style(Th.brand)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: Th.s12)
            // The web player's `.p-avatar`: a 36 pt circle on `fill-2` with a `line-2` ring and an 18 pt icon, in a
            // 44 pt tap target. The ring sits 16 pt from the screen edge, as the logo does on the left.
            Button {
                // The menu covers the page, so a keyboard still up for a field under it goes away.
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                router.menuOpen.toggle()
            } label: {
                Glyph(icon: .user, size: Th.icon, color: router.menuOpen ? Th.text : Th.text2)
                    .frame(width: Th.pRoundButton, height: Th.pRoundButton)
                    .glass(Circle(), interactive: true)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressFade())
            .accessibilityLabel("Account")
            .accessibilityAddTraits(router.menuOpen ? .isSelected : [])
            .accessibilityIdentifier("account-menu")
        }
        .frame(minHeight: Th.header390)
        .padding(.leading, Th.headerPadL390)
        .padding(.trailing, Th.headerPadL390 - (Th.minTap - Th.pRoundButton) / 2)
    }
}

/// The Library tab's pages in one sideways row (the Mac frame's page pills: 36 pt high, the current one white).
struct SectionPills: View {
    @Environment(Router.self) private var router
    /// Where the row shows its pills (the first one's left edge to the last one's right edge), and the width the
    /// row shows.
    @State private var pills: CGRect = .zero
    @State private var rowW: CGFloat = 0

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: Th.s4) {
                    ForEach(Router.Section.allCases) { s in
                        let on = s == router.section
                        Button { router.section = s } label: { ChoicePill(label: s.rawValue, on: on) }
                        .buttonStyle(PressFade())
                        .accessibilityAddTraits(on ? .isSelected : [])
                        .accessibilityIdentifier("section-\(s.rawValue.lowercased())")
                        .id(s)
                    }
                }
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .scrollView) } action: { pills = $0 }
            }
            // The first pill starts at the 16 pt page margin, as the page's text does, and the row keeps 16 pt of
            // slack after the last pill, so scrolled to its end the last pill stops 16 pt from the edge.
            .contentMargins(.horizontal, Th.pageInset390, for: .scrollContent)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { rowW = $0 }
            // While the row (its pills and the 16 pt after the last one) is wider than the screen, its last 28 pt
            // fade out, so the row reads as more to scroll to. 28 reaches into the last pill's label; 16 would fade
            // only the empty margin. Scrolled to its end, or with every pill and its margin on screen, no fade.
            // Scrolled away from its start, the first 16 pt fade the same way, so a pill cut by the left edge reads
            // as more to scroll back to.
            .mask {
                HStack(spacing: 0) {
                    LinearGradient(colors: [.black.opacity(clippedLeft ? 0 : 1), .black], startPoint: .leading, endPoint: .trailing)
                        .frame(width: Th.s16)
                    Color.black
                    LinearGradient(colors: [.black, .black.opacity(overflows ? 0 : 1)], startPoint: .leading, endPoint: .trailing)
                        .frame(width: Th.s28)
                }
            }
            .onChange(of: router.section) { _, s in withAnimation { proxy.scrollTo(s, anchor: .center) } }
            .onAppear { proxy.scrollTo(router.section, anchor: .center) }
        }
    }

    /// The row runs past the right edge of the screen: the last pill or the margin after it is off screen.
    private var overflows: Bool { rowW > 0 && pills.maxX + Th.pageInset390 > rowW + Self.slop }
    /// The first pill has scrolled past the left edge of the screen.
    private var clippedLeft: Bool { rowW > 0 && pills.minX < -Self.slop }
    /// Layout rounding, so a row that fits exactly doesn't flicker the fade on.
    private static let slop: CGFloat = 0.5
}

/// One pill of a row of choices (the Mac frame's page pills): 36 pt high in a 44 pt tap target, the chosen one
/// white. The Library tab's pages and the Search kinds are rows of these.
struct ChoicePill: View {
    let label: String
    let on: Bool

    var body: some View {
        Text(label).style(Th.button, on ? Th.inverse : Th.text2).lineLimit(1)
            .padding(.horizontal, Th.navPillPad)
            .frame(minHeight: Th.navPill390)
            .background(on ? Th.text : .clear, in: Capsule())
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
    }
}

/// Above a page opened from the account menu: the web player's round back button (`.p-nav`, `.p-rb`).
struct BackRow: View {
    @Environment(Router.self) private var router

    var body: some View {
        HStack(spacing: 0) {
            Button { router.account = nil } label: {
                Glyph(icon: .caretLeft, size: Th.pRoundButtonIcon)
                    .frame(width: Th.pRoundButton, height: Th.pRoundButton)
                    .glass(Circle(), interactive: true)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressFade())
            .accessibilityLabel("Back")
            .accessibilityIdentifier("page-back")
            Spacer(minLength: 0)
        }
        .frame(minHeight: Th.pNavH)
        .padding(.horizontal, Th.pageInset390 - (Th.minTap - Th.pRoundButton) / 2)
    }
}

// MARK: the dock

/// The web player's `#dock`: the capsule while something has played, then the tab pill and Search. Behind them the
/// page fades into `base`.
struct Dock: View {
    @Environment(Player.self) private var player
    @Environment(Router.self) private var router
    /// The space under the bar.
    let under: CGFloat
    /// The page is gone by the time it reaches the bar: it fades out over the 24 pt above the bar and nothing of it
    /// shows behind or under the bar. The pages of the account menu ask for this.
    var fadesOut = false

    var body: some View {
        let shown = player.current != nil
        VStack(spacing: Th.pCapsuleGap) {
            if shown {
                MiniCapsule().transition(.move(edge: .bottom).combined(with: .opacity))
            }
            HStack(spacing: Th.pBarGap) {
                HStack(spacing: 0) {
                    tab(.discover, .sparkle)
                    tab(.library, .musicNotes)
                }
                .padding(Th.pTabsPad)
                .frame(height: Th.pTabsH)
                .glass(Capsule())
                Button { router.open(.search) } label: {
                    Glyph(icon: .search, size: Th.pRoundIcon)
                        .frame(width: Th.pRound, height: Th.pRound)
                        .glass(Circle())
                }
                .buttonStyle(PressFade())
                .accessibilityLabel("Search")
                .accessibilityAddTraits(onTab(.search) ? .isSelected : [])
                .accessibilityIdentifier("tab-search")
            }
        }
        .padding(.horizontal, Th.pDockSide)
        .padding(.top, Th.pDockTop)
        .padding(.bottom, under)
        .background {
            if fadesOut {
                // The bar (or the capsule over it) starts `pDockTop` under the dock's top edge: the fade ends there.
                GeometryReader { geo in
                    let h = max(geo.size.height, Th.pDockTop)
                    LinearGradient(stops: [.init(color: Th.base.opacity(0), location: (Th.pDockTop - Th.s24) / h),
                                           .init(color: Th.base, location: Th.pDockTop / h),
                                           .init(color: Th.base, location: 1)],
                                   startPoint: .top, endPoint: .bottom)
                }
                .allowsHitTesting(false)
            } else {
                LinearGradient(stops: Th.pDockFade.map { Gradient.Stop(color: Th.base.opacity($0.a), location: $0.at) }, startPoint: .top, endPoint: .bottom)
                    .allowsHitTesting(false)
            }
        }
        .animation(.easeOut(duration: 0.22), value: shown)
        // The bar keeps its 56 pt at every text size, as a tab bar does.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
    }

    private func onTab(_ t: Router.Tab) -> Bool { router.account == nil && router.tab == t }

    /// `.p-tabs a`: a 22 pt icon over an 11 pt label; the current tab is `text` on `fill-2` with the filled icon.
    private func tab(_ t: Router.Tab, _ icon: Icon) -> some View {
        let on = onTab(t)
        return Button { router.open(t) } label: {
            VStack(spacing: Th.pTabGap) {
                Glyph(icon: icon, size: Th.pTabIcon, fill: on, color: on ? Th.text : Th.text2)
                Text(t.rawValue).style(Th.pTab, on ? Th.text : Th.text2).lineLimit(1)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(on ? Th.fill2 : .clear, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(PressFade())
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier("tab-\(t.rawValue.lowercased())")
    }
}

/// The floating mini player (the web's `.p-capsule`, the Mac's `capsule_390`): cover, title and artists, play or
/// pause, next, and a 2 pt line of how far the song is.
struct MiniCapsule: View {
    @Environment(Player.self) private var player
    @Environment(Router.self) private var router

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Th.rCapsule)
        let artists = player.current?.artistLine ?? ""
        HStack(spacing: Th.pCapsuleItemGap) {
            Button { router.nowPlayingOpen = true } label: {
                HStack(spacing: Th.pCapsuleTextGap) {
                    Cover(url: player.current?.cover, px: 96, size: Th.coverCapsule390, radius: Th.rShelfCover)
                    // `.p-t`: flex 1, so the title and artists use every point up to the buttons before they cut.
                    VStack(alignment: .leading, spacing: 0) {
                        Text(player.current?.title ?? "").style(Th.title).lineLimit(1)
                        if !artists.isEmpty { Text(artists).style(Th.secondary, Th.text2).lineLimit(1) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: .infinity)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressFade())
            .accessibilityElement(children: .combine)
            .accessibilityHint("Opens Now Playing")
            .accessibilityIdentifier("capsule")
            // The Mac capsule's play button (`play_button`, `PLAY_CAPSULE`): a 38 pt white circle with the
            // `inverse` glyph at `ICON_PLAY_SMALL`, in a 44 pt tap target.
            Button { player.toggle() } label: {
                Glyph(icon: player.isPlaying ? .pause : .play, size: Th.iconPlaySmall, color: Th.inverse)
                    .frame(width: Th.playCapsule, height: Th.playCapsule)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(RoundPlay())
            .accessibilityLabel(player.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("capsule-toggle")
            // `capsule_390`'s next: Phosphor regular at `ICON_CAPSULE_390` in `text`.
            Button { player.next() } label: {
                Glyph(icon: .skipForward, size: Th.iconCapsule390)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressFade())
            .accessibilityLabel("Next")
            .accessibilityIdentifier("capsule-next")
        }
        .padding(.leading, Th.pCapsulePadL)
        .padding(.trailing, Th.pCapsulePadR)
        .frame(height: Th.pCapsuleH)
        .overlay(alignment: .bottom) {
            // `.p-prog`: a 2 pt `rail` with the played part filled in `accent` (`.p-prog i`), 20 pt in from the inner
            // edge of the 1 pt border on both sides (`left: 20px; right: 20px`). The web rests it on the border
            // (`bottom: 0`), where it reads as part of the border; here it sits midway in the 5 pt under the 42 pt
            // cover ((58 - 42) / 2 - 1 - 2), 2.5 pt from the cover and 2.5 pt from the border, inside the capsule.
            Th.rail.frame(height: Th.capsuleLine390)
                .overlay(alignment: .leading) {
                    GeometryReader { g in Th.accent.frame(width: g.size.width * part) }
                }
                .clipShape(Capsule())
                .padding(.horizontal, Th.lineW + Th.pProgInset)
                .padding(.bottom, Th.lineW + Self.progLift)
                .accessibilityHidden(true)
        }
        .clipShape(shape)
        .glass(shape)
    }

    /// The space between the line and the border: half of what is left under the cover once the line is in.
    private static let progLift = ((Th.pCapsuleH - Th.coverCapsule390) / 2 - Th.lineW - Th.capsuleLine390) / 2

    /// How much of the song has played, 0 to 1.
    private var part: Double {
        let d = player.duration
        return d > 0 ? min(max(player.time / d, 0), 1) : 0
    }
}

/// The white round play button (`play_button`): `text` fill, moving toward `base` by `PRESSED_MIX` while pressed.
struct RoundPlay: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background {
            Circle().fill(Th.text)
                .overlay(Circle().fill(Th.base.opacity(configuration.isPressed ? Th.pressedMix : 0)))
                .frame(width: Th.playCapsule, height: Th.playCapsule)
        }
    }
}

// MARK: the account menu

/// The Mac's account menu (`account_menu`): who is signed in, then Profile, Privacy, Downloads, System and, under a
/// line, Sign out in `danger`. It hangs under the account button over a `scrim`; a tap on the scrim closes it.
struct AccountMenu: View {
    @Environment(Session.self) private var session
    @Environment(Router.self) private var router
    @State private var who: WhoAmI?

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Th.scrim.ignoresSafeArea().contentShape(Rectangle())
                .onTapGesture { router.menuOpen = false }
                .accessibilityLabel("Close menu")
                .accessibilityAddTraits(.isButton)
            VStack(alignment: .leading, spacing: 0) {
                // The Mac's head (`account_menu`): the name in `title`, a `secondary` line in `text-3` under it, 3 pt
                // apart, 8 pt above and below. The line is the server this app is signed in to, cut in the middle so
                // both the scheme and the port stay readable.
                VStack(alignment: .leading, spacing: Th.lineGap) {
                    Text(who?.username ?? who?.account ?? session.account ?? "Account").style(Th.title).lineLimit(1)
                        .accessibilityAddTraits(.isHeader)
                    if let server { Text(server).style(Th.secondary, Th.text3).lineLimit(1).truncationMode(.middle) }
                }
                .padding(.horizontal, Th.rowPadX)
                .padding(.vertical, Th.s8)
                .accessibilityElement(children: .combine)
                divider
                // The Mac's Profile row draws `USER_CIRCLE`, which here reads as the account button it hangs from
                // (`USER` in a ring); identification-card tells the two apart.
                row(.idCard, "Profile") { open(.profile) }
                row(.shieldCheck, "Privacy") { open(.privacy) }
                row(.download, "Downloads") { open(.downloads) }
                row(.hardDrives, "System") { open(.system) }
                divider
                row(.signOut, "Sign out", ink: Th.danger) {
                    router.menuOpen = false
                    Task { await session.signOut() }
                }
            }
            .padding(Th.s6)
            .frame(width: Th.menuW)
            .glass(RoundedRectangle(cornerRadius: Th.rBox))
            // Under the account button: its right edge lines up with the circle's, its top 4 pt below the circle.
            .padding(.top, (Th.header390 + Th.pRoundButton) / 2 + Th.s4)
            .padding(.trailing, Th.headerPadL390)
            .accessibilityAddTraits(.isModal)
        }
        .transition(.opacity)
        .task { who = await session.whoami() }
    }

    /// The address of the server the app is signed in to, without a trailing slash.
    private var server: String? {
        guard let s = session.client?.base.absoluteString, !s.isEmpty else { return nil }
        return s.hasSuffix("/") ? String(s.dropLast()) : s
    }

    /// `line`, 1 pt, with 4 pt above and below.
    private var divider: some View {
        Th.line.frame(height: Th.lineW).padding(.vertical, Th.s4)
    }

    private func open(_ page: Router.Account) {
        router.menuOpen = false
        router.account = page
    }

    /// `menu_row`: a 16 pt icon and the label. 34 pt on the Mac; 44 here, for a finger.
    private func row(_ icon: Icon, _ label: String, ink: Color? = nil, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: Th.paneRowGap) {
                Glyph(icon: icon, size: Th.iconSm, color: ink ?? Th.text2)
                Text(label).style(Th.bodySm, ink ?? Th.text).lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Th.rowPadX)
            .frame(minHeight: Th.minTap)
            .contentShape(Rectangle())
        }
        .buttonStyle(MenuRow())
        .accessibilityIdentifier(label.lowercased().replacingOccurrences(of: " ", with: "-"))
    }
}

/// A menu row while pressed: `fill-2`, radius 8 (`row_style`).
struct MenuRow: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.background(configuration.isPressed ? Th.fill2 : .clear, in: RoundedRectangle(cornerRadius: Th.rCmdRow))
    }
}

/// An icon or text button with no surface of its own: it dims while pressed.
struct PressFade: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? Th.pressed : 1)
    }
}

extension View {
    /// The web player's `.p-glass`: `solid-2` at 90% over a blur, a `line-2` border and two shadows.
    /// The app's glass. iOS 26 and later: Liquid Glass, the frosted `regular` kind Veil Messenger's tab bar uses;
    /// `interactive` makes it answer a touch, for buttons. Before iOS 26: the web player's frosted panel.
    @ViewBuilder func glass<S: InsettableShape>(_ shape: S, interactive: Bool = false) -> some View {
        if #available(iOS 26, *) {
            glassEffect(interactive ? .regular.interactive() : .regular, in: shape)
        } else {
            panelGlass(shape)
        }
    }

    private func panelGlass<S: InsettableShape>(_ shape: S) -> some View {
        // The shadows hang on the fill, so the icons and text on the glass cast none of their own.
        background {
            shape.fill(.ultraThinMaterial)
            shape.fill(Th.pGlass)
                .shadow(color: .black.opacity(Th.pGlassShadows[0].a), radius: Th.pGlassShadows[0].blur / 2, y: Th.pGlassShadows[0].y)
                .shadow(color: .black.opacity(Th.pGlassShadows[1].a), radius: Th.pGlassShadows[1].blur / 2, y: Th.pGlassShadows[1].y)
        }
        .overlay(shape.strokeBorder(Th.line2, lineWidth: Th.lineW))
    }
}
