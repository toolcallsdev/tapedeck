import SwiftUI
import TapeDeckKit

/// iOS 26.1 and later: Apple Music's bottom. The system tab bar in Liquid Glass (Home, Your Library, and Search as the
/// separate round search button), with the mini player floating in the bar's accessory above it. The bar shrinks
/// while a page scrolls down, and the mini player rides beside it, as Apple Music's does.
@available(iOS 26.1, *)
struct GlassTabs: View {
    @Environment(Router.self) private var router
    @Environment(Player.self) private var player

    var body: some View {
        TabView(selection: Binding(get: { router.tab }, set: { router.open($0) })) {
            Tab("Home", systemImage: "house.fill", value: Router.Tab.discover) {
                TabFrame(tab: .discover)
            }
            Tab("Your Library", systemImage: "books.vertical.fill", value: Router.Tab.library) {
                TabFrame(tab: .library)
            }
            Tab(value: Router.Tab.search, role: .search) {
                TabFrame(tab: .search)
            }
        }
        .tint(DS.accent)
        .tabViewBottomAccessory(isEnabled: player.current != nil) {
            AccessoryPlayer()
        }
        .tabBarMinimizeBehavior(.onScrollDown)
    }
}

/// One tab's page. Each page draws its own top row (`TabHeader`); the Library tab's is drawn here until its page
/// takes it over.
@available(iOS 26.1, *)
private struct TabFrame: View {
    let tab: Router.Tab

    var body: some View {
        VStack(spacing: 0) {
            if tab == .library { LibraryTop() }
            ShellPages(tab: tab)
        }
        .background(DS.bg.ignoresSafeArea())
        // Spotify's bottom fade: content melts into the page colour behind the glass bar and the mini player.
        .overlay(alignment: .bottom) { BottomScrim() }
    }
}

/// About 90 pt of clear-to-page-colour gradient under the tab bar and mini player. Drawn once per tab, above every page
/// and pushed page in it, so no row has to know about the bar.
struct BottomScrim: View {
    @Environment(Router.self) private var router

    var body: some View {
        // Spotify keeps the page fully readable down to the bars: the page only darkens in a short 40 pt blend just
        // above them and stays dark underneath them. The tab view's bottom safe area already ends above the bar and
        // the mini player, so the dark part is pushed down into it.
        GeometryReader { g in
            let under = g.safeAreaInsets.bottom
            VStack(spacing: 0) {
                LinearGradient(colors: [DS.bg.opacity(0), DS.bg.opacity(0.88)], startPoint: .top, endPoint: .bottom)
                    .frame(height: 40)
                DS.bg.opacity(0.88).frame(height: under)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .offset(y: under)
        }
        .opacity(router.scrimHidden ? 0 : 1)
        .animation(.easeOut(duration: 0.18), value: router.scrimHidden)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// The mini player in the tab bar's accessory (Apple Music's floating capsule). The system draws its glass.
/// Expanded: cover, title over artist, play or pause, next (in a book: on by the seconds chosen in Sound settings). Inline beside the shrunk bar: cover, title, play or pause.
/// A tap opens Now Playing, which zooms out of the cover; a sideways swipe skips, as Selfstream's mini player does.
@available(iOS 26.1, *)
private struct AccessoryPlayer: View {
    @Environment(Player.self) private var player
    @Environment(Router.self) private var router
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement
    @Environment(\.nowPlayingZoom) private var zoom
    /// How far the cover and title lean with a sideways swipe.
    @State private var pull: CGFloat = 0

    var body: some View {
        let inline = placement == .inline
        let artists = player.line
        let book = player.current?.book != nil
        let on = player.soundSettings.audiobookForwardSeconds
        HStack(spacing: 10) {
            Button { Haptic.light(); router.nowPlayingOpen = true } label: {
                HStack(spacing: 10) {
                    Cover(url: player.current?.cover, px: 600, size: inline ? 26 : 30, radius: 5)
                        .nowPlayingSource(zoom)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(player.current?.title ?? "").font(DS.font(15, .semibold)).foregroundStyle(DS.text).lineLimit(1)
                        if !inline, !artists.isEmpty {
                            Text(artists).font(DS.font(12)).foregroundStyle(DS.text2).lineLimit(1)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .miniLean(pull)
                .contentShape(Rectangle())
            }
            .buttonStyle(PressScale(scale: DS.pressMedia))
            .accessibilityElement(children: .combine)
            .accessibilityHint("Opens Now Playing")
            .accessibilityIdentifier("capsule")
            Button { Haptic.soft(); player.toggle() } label: {
                Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                    .font(.system(size: 20, weight: .semibold)).foregroundStyle(DS.text)
                    .contentTransition(.symbolEffect(.replace))
                    .frame(width: 40, height: DS.minTap)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PressScale(scale: DS.pressChrome))
            .accessibilityLabel(player.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("capsule-toggle")
            if !inline {
                Button { Haptic.light(); player.next() } label: {
                    Group {
                        if book { SkipGlyph(way: .forward, seconds: on, size: 18, weight: .semibold) }
                        else { Image(systemName: "forward.fill").font(.system(size: 18, weight: .semibold)) }
                    }
                        .foregroundStyle(book || player.hasNext ? DS.text : DS.text3)
                        .frame(width: 40, height: DS.minTap)
                        .contentShape(Rectangle())
                }
                .buttonStyle(PressScale(scale: DS.pressChrome))
                .accessibilityLabel(book ? SkipGlyph.label(.forward, on) : "Next")
                .accessibilityIdentifier("capsule-next")
            }
        }
        .padding(.leading, 10)
        .padding(.trailing, 4)
        .contentShape(Rectangle())
        .miniSwipe(pull: $pull)
    }
}
