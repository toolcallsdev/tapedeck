import SwiftUI
import TapeDeckKit

/// iOS 26.1 and later (the accessory that hides while nothing plays is 26.1): the bottom of the app is the system tab bar, in Liquid Glass, as in Veil Messenger
/// (`ChatListView`, a `TabView` of tabs). Discover and Library are tabs; Search is the search tab, which the system
/// sets apart as its own round button. What plays sits in the bar's accessory, over the tabs, and the bar shrinks
/// while a page scrolls down. The keyboard covers the bar instead of pushing it up the screen.
@available(iOS 26.1, *)
struct GlassTabs: View {
    @Environment(Router.self) private var router
    @Environment(Player.self) private var player

    var body: some View {
        TabView(selection: Binding(get: { router.tab }, set: { router.open($0) })) {
            Tab("Discover", systemImage: "sparkles", value: Router.Tab.discover) {
                TabFrame(tab: .discover)
            }
            Tab("Library", systemImage: "music.note", value: Router.Tab.library) {
                TabFrame(tab: .library)
            }
            Tab(value: Router.Tab.search, role: .search) {
                TabFrame(tab: .search)
            }
        }
        .tabViewBottomAccessory(isEnabled: player.current != nil) {
            AccessoryPlayer()
        }
        .tabBarMinimizeBehavior(.onScrollDown)
    }
}

/// One tab's page under the shell's header: the header, then the Library pills on Library, or the back row while a
/// page from the account menu is open.
@available(iOS 26.1, *)
private struct TabFrame: View {
    @Environment(Router.self) private var router
    let tab: Router.Tab

    var body: some View {
        VStack(spacing: 0) {
            ShellHeader()
            if router.account != nil {
                BackRow()
            } else if tab == .library {
                SectionPills()
            }
            ShellPages(tab: tab)
        }
        .background(Th.window().ignoresSafeArea())
    }
}

/// The mini player in the tab bar's accessory. The system draws its glass. Expanded it shows the cover, the title
/// and artists, play or pause, and next; inline, beside the shrunk bar, it keeps the title and play or pause.
@available(iOS 26.1, *)
private struct AccessoryPlayer: View {
    @Environment(Player.self) private var player
    @Environment(Router.self) private var router
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement

    var body: some View {
        let inline = placement == .inline
        let artists = player.current?.artistLine ?? ""
        HStack(spacing: Th.s8) {
            Button { router.nowPlayingOpen = true } label: {
                HStack(spacing: Th.s8) {
                    Cover(url: player.current?.cover, px: 96, size: Th.accessoryCover, radius: Th.rShelfCover)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(player.current?.title ?? "").style(Th.title).lineLimit(1)
                        if !inline, !artists.isEmpty { Text(artists).style(Th.secondary, Th.text2).lineLimit(1) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityHint("Opens Now Playing")
            .accessibilityIdentifier("capsule")
            Button { player.toggle() } label: {
                Glyph(icon: player.isPlaying ? .pause : .play, size: Th.iconCapsule390)
                    .frame(width: Th.minTap, height: Th.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(player.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("capsule-toggle")
            if !inline {
                Button { player.next() } label: {
                    Glyph(icon: .skipForward, size: Th.iconCapsule390)
                        .frame(width: Th.minTap, height: Th.minTap)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Next")
                .accessibilityIdentifier("capsule-next")
            }
        }
        .padding(.leading, Th.s8)
    }
}
