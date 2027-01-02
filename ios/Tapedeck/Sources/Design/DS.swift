import SwiftUI
import UIKit
import TapeDeckKit

/// The iPhone design system (owner, 2026-12-17: "copy Spotify's and Apple Music's taste").
///
/// "Best of each": Spotify's layout for Home, Search, Library and the artist page; Apple Music's Now Playing, lyrics,
/// Up Next, album and playlist pages, floating glass mini player and glass tab bar. Always dark, Spotify's near-black,
/// our mint accent, SF Pro. Measured references: `ios/docs/PHONE-DESIGN.md`.
///
/// Rules every screen follows:
/// - Mint is the one accent: play buttons, the selected chip and tab, the playing song's title and equaliser, liked
///   hearts, "Show all"-style links, progress. Nothing else is mint, and secondary buttons are never solid white.
/// - Every row has two lines (title, then artist, album or a kind word) and every song has a cover.
/// - No skeleton shimmer: show the last saved answer at once, or the three-dot loader (Spotify) / a small spinner.
enum DS {
    // MARK: colour (Spotify tokens, `spotify-spec.md` "Design tokens")
    static let bg = hex(0x121212)
    /// Sheet headers, cards on the page.
    static let surface = hex(0x181818)
    /// Bottom sheets, the queue, the create card.
    static let elevated = hex(0x1F1F1F)
    /// Shortcut tiles, info cards under Now Playing, unselected chips.
    static let card = hex(0x2A2A2A)
    static let chip = hex(0x2A2A2A)
    static let accent = Th.accent
    /// Text and glyphs on the accent (the play button's triangle).
    static let onAccent = Color.black
    static let text = Color.white
    static let text2 = hex(0xA7A7A7)
    /// Inactive glyphs, the "…" dots.
    static let text3 = hex(0x7C7C7C)
    static let divider = Color.white.opacity(0.10)
    static let outline = hex(0x7C7C7C)
    /// The unplayed part of a progress bar.
    static let track = Color.white.opacity(0.30)
    static let danger = Th.danger
    /// Liked Songs' tile: Spotify's purple-to-periwinkle, in our mint family instead.
    static let likedGradient = LinearGradient(colors: [hex(0x1E6B55), hex(0x5FD4A8), hex(0xC8F3E2)],
                                              startPoint: .topLeading, endPoint: .bottomTrailing)

    // MARK: type. SF Pro, grown with Dynamic Type from these default sizes.
    static func font(_ size: CGFloat, _ weight: Font.Weight = .regular, relativeTo style: UIFont.TextStyle = .body) -> Font {
        .system(size: UIFontMetrics(forTextStyle: style).scaledValue(for: size), weight: weight)
    }
    /// Spotify's page titles ("Your Library", "Search") and section titles ("Start listening").
    static var pageTitle: Font { font(24, .bold, relativeTo: .title2) }
    static var sectionTitle: Font { font(22, .bold, relativeTo: .title2) }
    /// Apple Music's album and playlist title (centred under the art).
    static var collectionTitle: Font { font(22, .bold, relativeTo: .title2) }
    /// Spotify's artist name over the hero photo.
    static var heroTitle: Font { font(48, .heavy, relativeTo: .largeTitle) }
    static var rowTitle: Font { font(16, .regular, relativeTo: .body) }
    static var rowSubtitle: Font { font(14, .regular, relativeTo: .subheadline) }
    static var cardTitle: Font { font(14, .bold, relativeTo: .subheadline) }
    static var caption: Font { font(13, .regular, relativeTo: .footnote) }
    static var chipLabel: Font { font(14, .medium, relativeTo: .subheadline) }
    static var link: Font { font(14, .bold, relativeTo: .subheadline) }
    static var button: Font { font(16, .bold, relativeTo: .headline) }
    static var small: Font { font(12, .regular, relativeTo: .caption1) }

    // MARK: size and space
    static let inset: CGFloat = 16
    static let rowArt: CGFloat = 48
    static let rowPitch: CGFloat = 64
    static let libraryArt: CGFloat = 64
    static let libraryPitch: CGFloat = 80
    static let shelfArt: CGFloat = 145
    static let shelfGap: CGFloat = 16
    static let chipH: CGFloat = 32
    static let avatar: CGFloat = 32
    static let playButton: CGFloat = 48
    static let rArt: CGFloat = 4
    static let rCard: CGFloat = 8
    static let rSheet: CGFloat = 16
    static let sectionGap: CGFloat = 32
    static let minTap: CGFloat = 44

    // MARK: motion. A press starts at once and lands softly: no bounce.
    /// How far a control (a transport button, a header tool) and a piece of media (a row, a cover) shrink under the finger.
    static let pressChrome: CGFloat = 0.91
    static let pressMedia: CGFloat = 0.982
    static let press = Animation.spring(response: 0.25, dampingFraction: 1)
    /// Something dragged goes back to its place.
    static let settle = Animation.spring(response: 0.32, dampingFraction: 0.95)

    private static func hex(_ v: UInt32) -> Color {
        Color(.sRGB, red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
}

// MARK: - Haptics (Selfstream has 13 call sites; Tapedeck had none)

@MainActor
enum Haptic {
    static func light() { UIImpactFeedbackGenerator(style: .light).impactOccurred() }
    static func soft() { UIImpactFeedbackGenerator(style: .soft).impactOccurred() }
    static func medium() { UIImpactFeedbackGenerator(style: .medium).impactOccurred() }
    static func selection() { UISelectionFeedbackGenerator().selectionChanged() }
    static func success() { UINotificationFeedbackGenerator().notificationOccurred(.success) }
}

// MARK: - Header row (Spotify `home-1`, `library-1`, `searchlanding-2`)

/// A tab's top row: the account avatar (opens the account sheet), the page title, and trailing tools. Replaces the
/// Mac frame's "tapedeck" brand header on every phone page.
struct TabHeader<Trailing: View>: View {
    let title: String?
    @ViewBuilder var trailing: () -> Trailing

    init(_ title: String?, @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() }) {
        self.title = title
        self.trailing = trailing
    }

    var body: some View {
        HStack(spacing: 12) {
            AccountAvatar()
            if let title {
                Text(title).font(DS.pageTitle).foregroundStyle(DS.text).lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
            }
            Spacer(minLength: 8)
            HStack(spacing: 4) { trailing() }
        }
        .padding(.leading, DS.inset)
        .padding(.trailing, DS.inset - (DS.minTap - 24) / 2)
        .frame(height: 56)
    }
}

/// A trailing tool in a `TabHeader`: an SF Symbol in a 44 pt target.
struct HeaderTool: View {
    let symbol: String
    let label: String
    var id: String? = nil
    let action: () -> Void
    var body: some View {
        Button { Haptic.selection(); action() } label: {
            Image(systemName: symbol).font(.system(size: 22, weight: .regular)).foregroundStyle(DS.text)
                .frame(width: DS.minTap, height: DS.minTap).contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressChrome))
        .accessibilityLabel(label)
        .accessibilityIdentifier(id ?? label)
    }
}

/// The 32 pt account circle: the signed-in name's first letter, black on mint (Spotify's green avatar).
struct AccountAvatar: View {
    @Environment(Router.self) private var router
    @Environment(Session.self) private var session

    var body: some View {
        let name = session.account ?? ""
        Button {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            Haptic.selection()
            router.accountOpen = true
        } label: {
            Text(String(name.prefix(1)).uppercased().ifEmpty("T"))
                .font(.system(size: 15, weight: .bold)).foregroundStyle(DS.onAccent)
                .frame(width: DS.avatar, height: DS.avatar)
                .background(DS.accent, in: Circle())
                .frame(width: DS.minTap, height: DS.minTap, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(PressScale(scale: DS.pressChrome))
        .accessibilityLabel("Account")
        .accessibilityIdentifier("account-menu")
    }
}

extension String {
    func ifEmpty(_ other: String) -> String { isEmpty ? other : self }
}

// MARK: - Section header (Spotify: 24 bold title, grey "Show all" on the same baseline)

struct SectionHeader: View {
    let title: String
    var eyebrow: String? = nil
    var showAll: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let eyebrow, !eyebrow.isEmpty {
                Text(eyebrow).font(DS.caption).foregroundStyle(DS.text2).lineLimit(1)
            }
            HStack(alignment: .firstTextBaseline) {
                Text(title).font(DS.sectionTitle).foregroundStyle(DS.text).lineLimit(2)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if let showAll {
                    Button("Show all") { Haptic.selection(); showAll() }
                        .font(DS.link).foregroundStyle(DS.text2).buttonStyle(PressScale())
                }
            }
        }
        .padding(.horizontal, DS.inset)
    }
}

// MARK: - Chips (Spotify filter capsules: 32 pt, grey; selected = mint with black text)

struct FilterChip: View {
    let label: String
    let selected: Bool
    let action: () -> Void
    var body: some View {
        Button { Haptic.selection(); action() } label: {
            Text(label).font(DS.chipLabel)
                .foregroundStyle(selected ? DS.onAccent : DS.text)
                .padding(.horizontal, 16)
                .frame(height: DS.chipH)
                .background(selected ? DS.accent : DS.chip, in: Capsule())
                .frame(minHeight: DS.minTap)
                .contentShape(Rectangle())
        }
        .buttonStyle(PressScale())
        .accessibilityAddTraits(selected ? .isSelected : [])
        .animation(.easeOut(duration: 0.15), value: selected)
    }
}

/// A single-select row of chips that scrolls sideways and starts at the page inset.
struct ChipRow<T: Hashable>: View {
    let items: [T]
    let label: (T) -> String
    @Binding var selection: T?
    /// Spotify Library: once one chip is picked the others go and an "x" chip clears it.
    var collapses = false

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                if collapses, selection != nil {
                    Button { Haptic.selection(); withAnimation(.snappy(duration: 0.25)) { selection = nil } } label: {
                        Image(systemName: "xmark").font(.system(size: 13, weight: .bold)).foregroundStyle(DS.text)
                            .frame(width: DS.chipH, height: DS.chipH).background(DS.chip, in: Circle())
                            .frame(minHeight: DS.minTap).contentShape(Rectangle())
                    }
                    .buttonStyle(PressScale())
                    .accessibilityLabel("Clear filter")
                }
                ForEach(items, id: \.self) { item in
                    if !collapses || selection == nil || selection == item {
                        FilterChip(label: label(item), selected: selection == item) {
                            withAnimation(.snappy(duration: 0.25)) { selection = selection == item ? nil : item }
                        }
                        .transition(.opacity.combined(with: .scale(scale: 0.9)))
                    }
                }
            }
            .padding(.horizontal, DS.inset)
        }
        .scrollClipDisabled()
    }
}

// MARK: - Equaliser (the playing row's three bars, Spotify and Apple Music)

struct EqualizerGlyph: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var playing: Bool
    var color: Color = DS.accent
    var size: CGFloat = 14

    init(playing: Bool, color: Color = DS.accent, size: CGFloat = 14) {
        self.playing = playing; self.color = color; self.size = size
    }

    var body: some View {
        // Bars move only while playing; paused, or with Reduce Motion on, they rest at three heights. A TimelineView at 8 fps keeps this off
        // the rest of the row: only these three rectangles redraw.
        let moving = playing && !reduceMotion
        TimelineView(.animation(minimumInterval: 1 / 8, paused: !moving)) { ctx in
            let t = ctx.date.timeIntervalSinceReferenceDate
            HStack(alignment: .bottom, spacing: size * 0.12) {
                ForEach(0..<3, id: \.self) { i in
                    let phase = moving ? (sin(t * (5 + Double(i) * 1.7) + Double(i)) + 1) / 2 : [0.5, 0.8, 0.35][i]
                    RoundedRectangle(cornerRadius: 1)
                        .fill(color)
                        .frame(width: size * 0.22, height: max(size * 0.2, size * phase))
                }
            }
            .frame(width: size, height: size, alignment: .bottom)
            .animation(.easeInOut(duration: 0.12), value: playing)
        }
        .accessibilityHidden(true)
    }
}

// MARK: - Buttons

/// Spotify's big round play button: mint, black glyph. Shows pause while this page's music plays.
struct PlayCircleButton: View {
    var playing = false
    var size: CGFloat = DS.playButton
    var label = "Play"
    let action: () -> Void
    var body: some View {
        Button { Haptic.medium(); action() } label: {
            Image(systemName: playing ? "pause.fill" : "play.fill")
                .font(.system(size: size * 0.42, weight: .bold))
                .foregroundStyle(DS.onAccent)
                .contentTransition(.symbolEffect(.replace))
                .offset(x: playing ? 0 : size * 0.03)
                .frame(width: size, height: size)
                .background(DS.accent, in: Circle())
        }
        .buttonStyle(PressScale(scale: 0.94))
        .accessibilityLabel(playing ? "Pause" : label)
        .accessibilityIdentifier("play-circle")
    }
}

/// Apple Music's twin pills ("Play" | "Shuffle"): grey capsule, accent label and symbol.
struct TwinPill: View {
    let symbol: String
    let label: String
    var id: String? = nil
    let action: () -> Void
    var body: some View {
        Button { Haptic.light(); action() } label: {
            HStack(spacing: 6) {
                Image(systemName: symbol).font(.system(size: 16, weight: .semibold))
                Text(label).font(DS.font(17, .semibold, relativeTo: .headline))
            }
            .foregroundStyle(DS.accent)
            .frame(maxWidth: .infinity, minHeight: 47)
            .background(Color.white.opacity(0.10), in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(PressScale(scale: 0.97))
        .accessibilityIdentifier(id ?? label)
    }
}

/// Spotify's outline pill ("Follow", "Edit"): 32 pt, 1 pt grey border, bold label.
struct OutlinePill: View {
    let label: String
    var symbol: String? = nil
    let action: () -> Void
    var body: some View {
        Button { Haptic.selection(); action() } label: {
            HStack(spacing: 6) {
                if let symbol { Image(systemName: symbol).font(.system(size: 13, weight: .semibold)) }
                Text(label).font(DS.link)
            }
            .foregroundStyle(DS.text)
            .padding(.horizontal, 16)
            .frame(height: 32)
            .overlay(Capsule().strokeBorder(DS.outline, lineWidth: 1))
            .frame(minHeight: DS.minTap)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressScale())
    }
}

/// Every tappable surface: shrinks a little and dims while pressed (both reference apps do this). With Reduce Motion on
/// it only dims.
struct PressScale: ButtonStyle {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    var scale: CGFloat = 0.96

    init(scale: CGFloat = 0.96) { self.scale = scale }

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed && !reduceMotion ? scale : 1)
            .opacity(configuration.isPressed ? 0.7 : 1)
            .animation(DS.press, value: configuration.isPressed)
    }
}

// MARK: - Loading (Spotify: three pulsing dots, never a skeleton)

struct LoadingDots: View {
    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30)) { ctx in
            let t = ctx.date.timeIntervalSinceReferenceDate
            HStack(spacing: 8) {
                ForEach(0..<3, id: \.self) { i in
                    let p = (sin(t * 5 - Double(i) * 0.9) + 1) / 2
                    Circle().fill(DS.text.opacity(0.4 + 0.6 * p)).frame(width: 10, height: 10)
                        .scaleEffect(0.8 + 0.4 * p)
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 120)
        .accessibilityLabel("Loading")
    }
}

/// Apple Music's empty state: one grey symbol, a bold line, a grey sentence, optionally one white pill.
struct DSEmpty: View {
    let symbol: String
    let title: String
    var message: String? = nil
    var action: (label: String, run: () -> Void)? = nil
    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbol).font(.system(size: 48, weight: .regular)).foregroundStyle(DS.text2)
            Text(title).font(DS.font(20, .bold)).foregroundStyle(DS.text).multilineTextAlignment(.center)
            if let message {
                Text(message).font(DS.rowSubtitle).foregroundStyle(DS.text2).multilineTextAlignment(.center)
                    .frame(maxWidth: 280)
            }
            if let action {
                Button { Haptic.light(); action.run() } label: {
                    Text(action.label).font(DS.button).foregroundStyle(.black)
                        .padding(.horizontal, 24).frame(height: 44).background(.white, in: Capsule())
                }
                .buttonStyle(PressScale())
                .padding(.top, 8)
            }
        }
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity)
    }
}

// MARK: - Track row (Spotify anatomy: 48 pt art, 16 pt title, 14 pt grey line, "…" at the right)

/// One song in any list. The playing song's title is mint with an equaliser before it. `index` draws a rank or track
/// number instead of (album pages) or before (artist "Popular") the art.
struct TrackRow<Menu: View>: View {
    @Environment(Player.self) private var player
    let track: Track
    var index: Int? = nil
    var showsArt = true
    var subtitle: String? = nil
    @ViewBuilder var menu: () -> Menu

    var body: some View {
        let current = player.isCurrent(track)
        HStack(spacing: 12) {
            if let index {
                ZStack {
                    if current && !showsArt { EqualizerGlyph(playing: player.isPlaying) }
                    else { Text("\(index)").font(DS.rowTitle).monospacedDigit().foregroundStyle(DS.text2) }
                }
                .frame(minWidth: 20)
            }
            if showsArt {
                Cover(url: track.cover, px: 144, size: DS.rowArt, radius: DS.rArt)
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    if current && showsArt { EqualizerGlyph(playing: player.isPlaying, size: 12) }
                    Text(track.title).font(DS.rowTitle).foregroundStyle(current ? DS.accent : DS.text).lineLimit(1)
                }
                let line = subtitle ?? track.rowSubtitle
                Text(line).font(DS.rowSubtitle).foregroundStyle(DS.text2).lineLimit(1)
            }
            Spacer(minLength: 0)
            menu()
        }
        .padding(.horizontal, DS.inset)
        .frame(minHeight: DS.rowPitch)
        .contentShape(Rectangle())
    }
}

/// The trailing "…" of a row, in a 44 pt target.
struct MoreDots: View {
    var body: some View {
        Image(systemName: "ellipsis").font(.system(size: 16, weight: .bold)).foregroundStyle(DS.text2)
            .frame(width: DS.minTap, height: DS.minTap).contentShape(Rectangle())
            .accessibilityLabel("More")
    }
}

// MARK: - Toast (Spotify: white rounded bar, black text, over the controls)

struct DSToast: View {
    let text: String
    var body: some View {
        Text(text).font(DS.font(14, .semibold)).foregroundStyle(.black).lineLimit(2)
            .padding(.horizontal, 14).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .background(.white, in: RoundedRectangle(cornerRadius: DS.rCard))
            .shadow(color: .black.opacity(0.35), radius: 12, y: 6)
            .padding(.horizontal, 8)
    }
}
