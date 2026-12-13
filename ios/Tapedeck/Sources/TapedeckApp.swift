import SwiftUI
import TapeDeckKit

@main
struct TapedeckApp: App {
    @UIApplicationDelegateAdaptor(TapedeckAppDelegate.self) private var appDelegate   // background downloads
    @State private var session: Session
    @State private var player: Player

    init() {
        let session = Session(), player = Player()
        _session = State(initialValue: session)
        _player = State(initialValue: player)
        #if TAPEDECK_CARPLAY
        // The car screen shares them; CarPlay can launch the app with no phone screen (CarPlay/CarPlaySceneDelegate.swift).
        CarPlayHub.session = session
        CarPlayHub.player = player
        #endif
    }

    var body: some Scene {
        WindowGroup {
            Group {
                if session.signedIn {
                    RootView().modifier(OnboardingGate())
                } else {
                    LoginView()
                }
            }
            .environment(session)
            .environment(player)
            .onChange(of: session.signedIn) { _, signedIn in if !signedIn { player.stop() } }
            .preferredColorScheme(.dark)
            .tint(Th.accent)
        }
    }
}

/// Signed in: the Mac app's 390 px frame (`shell_390`). A 52 pt header with the wordmark and the account button, then
/// the page. Only Discover exists in this first slice, so there is no row of page pills and no search button yet;
/// they come with their tickets.
struct RootView: View {
    var body: some View {
        ZStack(alignment: .bottom) {
            Th.window().ignoresSafeArea()
            VStack(spacing: 0) {
                ShellHeader()
                page
            }
            // The floating capsule (370 × 60, `Th.capsuleSide390` from each side, `Th.capsuleBottom390` above the
            // bottom) goes here, on top of the page. Pages already end their scroll with `Th.capsuleClearance390`.
        }
    }

    /// Debug builds launched with `-TapedeckOpen <Name>` show that page in place of Discover, until the bar exists.
    @ViewBuilder private var page: some View {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        let open = args.firstIndex(of: "-TapedeckOpen").flatMap { args.indices.contains($0 + 1) ? args[$0 + 1] : nil } ?? ""
        switch open {
        case "Search": SearchPage()
        case "Library": LibraryPage()
        case "Likes": LikesPage()
        case "Activity": ActivityPage()
        case "Downloads": DownloadsPage()
        case "System": SystemPage()
        default: DiscoverView()
        }
        #else
        DiscoverView()
        #endif
    }
}

/// The header of the 390 px frame: logo and wordmark on the left, the account button on the right.
struct ShellHeader: View {
    @Environment(Session.self) private var session
    @State private var showDownloads = false
    @State private var system = false

    var body: some View {
        HStack(spacing: 0) {
            HStack(spacing: Th.brandGap) {
                Glyph(icon: .vinyl, size: Th.iconLogo)
                Text("tapedeck").style(Th.brand)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: Th.s12)
            // The Mac app's account menu: who is signed in, and Sign out.
            Menu {
                Section(session.account ?? "Account") {
                    Button("Downloads") { showDownloads = true }
                        .accessibilityIdentifier("open-downloads")
                    Button("System") { system = true }
                        .accessibilityIdentifier("open-system")
                    Button("Sign out") { Task { await session.signOut() } }
                        .accessibilityIdentifier("sign-out")
                }
            } label: {
                Glyph(icon: .user, size: Th.icon390, color: Th.text2)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("Account")
            .accessibilityIdentifier("account-menu")
            .downloadsSheet(isPresented: $showDownloads)
            // Until the bottom bar's pages exist, System opens over the page that is showing.
            .sheet(isPresented: $system) {
                SystemPage().background(Th.window().ignoresSafeArea()).presentationDragIndicator(.visible)
            }
        }
        .frame(minHeight: Th.header390)
        .padding(.leading, Th.headerPadL390)
        // The Mac draws the button in a 40 pt box 12 pt from the edge; the 44 pt tap target keeps the icon there.
        .padding(.trailing, Th.headerPadR390 - (Th.minTap - Th.touch) / 2)
    }
}
