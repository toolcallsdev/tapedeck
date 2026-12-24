import SwiftUI
import TapeDeckKit

@main
struct TapedeckApp: App {
    @UIApplicationDelegateAdaptor(TapedeckAppDelegate.self) private var appDelegate   // background downloads
    @State private var session: Session
    @State private var player: Player

    init() {
        let session = Session(), player = Player()
        session.lastPlaces = { [weak player] in player?.lastPlaces() ?? [] }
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
                    #if DEBUG
                    if NowPlayingPage.openedByLaunchArgument { NowPlayingPage() } else { AppShell().modifier(OnboardingGate()) }
                    #else
                    AppShell().modifier(OnboardingGate())
                    #endif
                } else {
                    LoginView()
                }
            }
            .backroomsLinks()   // the account's Backrooms link, Listen Along and tapedeck:// links
            .environment(session)
            .environment(player)
            .onChange(of: session.signedIn) { _, signedIn in if !signedIn { player.stop() } }
            .preferredColorScheme(.dark)
            .tint(Th.accent)
        }
    }
}
