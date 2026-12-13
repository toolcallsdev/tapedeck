import SwiftUI
import TapeDeckKit

@main
struct TapedeckApp: App {
    @State private var session = Session()
    @State private var player = Player()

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
                #if DEBUG
                // `-TapedeckOpen System`: that page in place of Discover, for a look before the bottom bar exists.
                if DebugLaunch.value("-TapedeckOpen") == "System" { SystemPage() } else { DiscoverView() }
                #else
                DiscoverView()
                #endif
            }
            // The floating capsule (370 × 60, `Th.capsuleSide390` from each side, `Th.capsuleBottom390` above the
            // bottom) goes here, on top of the page. Pages already end their scroll with `Th.capsuleClearance390`.
        }
    }
}

/// The header of the 390 px frame: logo and wordmark on the left, the account button on the right.
struct ShellHeader: View {
    @Environment(Session.self) private var session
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
