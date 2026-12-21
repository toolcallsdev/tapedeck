import SwiftUI
import UIKit
import TapeDeckKit

// The shared frame of the album, playlist and artist pages: Apple Music's tinted page with a glass back circle and
// a glass trailing pill (album, playlist), Spotify's full-bleed photo (artist), and a nav bar whose title and fill
// fade in as the page scrolls.

/// How far the page has scrolled (0 at rest, negative while pulled past the top). Only small leaf views read `y`,
/// so a scroll frame redraws the bar, the wash and the hero photo, never the rows.
@Observable
final class ScrollProbe {
    var y: CGFloat = 0
}

enum DetailLook {
    /// Apple Music: the page takes the cover's colour at the top.
    case tinted
    /// Spotify: a plain dark page under a full-bleed photo.
    case photo
}

extension View {
    /// Writes the scroll offset into `probe` (iOS 18 and later; before that the bar stays as it is).
    @ViewBuilder func trackScroll(_ probe: ScrollProbe) -> some View {
        if #available(iOS 18, *) {
            onScrollGeometryChange(for: CGFloat.self, of: { $0.contentOffset.y + $0.contentInsets.top }) { _, y in
                if abs(probe.y - y) > 0.5 { probe.y = y }
            }
        } else {
            self
        }
    }

    @ViewBuilder func refreshIf(_ action: (() async -> Void)?) -> some View {
        if let action { refreshable { await action() } } else { self }
    }
}

// MARK: tint

enum DetailTint {
    static let neutral = Color(white: 0.17)

    /// The cover's dominant colour, darkened: saturation-weighted average of an 8 x 8 sample, held to a deep
    /// brightness so white text keeps its contrast. Greyscale covers get a neutral grey.
    static func color(of image: UIImage) -> Color {
        guard let cg = image.cgImage else { return neutral }
        let side = 8
        var bytes = [UInt8](repeating: 0, count: side * side * 4)
        let drawn = bytes.withUnsafeMutableBytes { buf -> Bool in
            guard let ctx = CGContext(data: buf.baseAddress, width: side, height: side, bitsPerComponent: 8,
                                      bytesPerRow: side * 4, space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return false }
            ctx.interpolationQuality = .medium
            ctx.draw(cg, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }
        guard drawn else { return neutral }
        var r = 0.0, g = 0.0, b = 0.0, w = 0.0, sat = 0.0
        for i in stride(from: 0, to: bytes.count, by: 4) {
            let pr = Double(bytes[i]) / 255, pg = Double(bytes[i + 1]) / 255, pb = Double(bytes[i + 2]) / 255
            let hi = max(pr, pg, pb), lo = min(pr, pg, pb)
            let s = hi == 0 ? 0 : (hi - lo) / hi
            let weight = s * s * hi + 0.001
            r += pr * weight; g += pg * weight; b += pb * weight; w += weight; sat += s
        }
        guard w > 0, sat / Double(side * side) > 0.08 else { return neutral }
        var h: CGFloat = 0, s: CGFloat = 0, v: CGFloat = 0, a: CGFloat = 0
        UIColor(red: r / w, green: g / w, blue: b / w, alpha: 1).getHue(&h, saturation: &s, brightness: &v, alpha: &a)
        return Color(hue: Double(h), saturation: Double(min(max(s, 0.35), 0.75)), brightness: 0.36)
    }
}

// MARK: scaffold

/// A pushed detail page: the wash (or plain dark), the scrolling content, and the bar on top.
struct DetailScaffold<Content: View, Trailing: View>: View {
    @Environment(Session.self) private var session
    let look: DetailLook
    let cover: String?
    /// The title that fades into the bar.
    let title: String
    /// Scroll distance where the bar starts to fill in; it is solid 60 pt later.
    let fadeFrom: CGFloat
    let back: () -> Void
    var refresh: (() async -> Void)? = nil
    /// A fixed page colour (Liked Songs' mint) in place of one taken from the cover.
    var tintOverride: Color? = nil
    let trailing: Trailing
    /// Gets the height of the status bar area the content must start below (or, for a photo, run under).
    let content: (CGFloat) -> Content
    @State private var probe = ScrollProbe()
    @State private var tint = DetailTint.neutral

    init(look: DetailLook, cover: String?, title: String, fadeFrom: CGFloat, back: @escaping () -> Void,
         refresh: (() async -> Void)? = nil, tintOverride: Color? = nil, @ViewBuilder trailing: () -> Trailing,
         @ViewBuilder content: @escaping (CGFloat) -> Content) {
        self.look = look; self.cover = cover; self.title = title; self.fadeFrom = fadeFrom; self.back = back
        self.tintOverride = tintOverride; self.refresh = refresh; self.trailing = trailing(); self.content = content
    }

    var body: some View {
        GeometryReader { geo in
            let top = geo.safeAreaInsets.top
            let page = tintOverride ?? tint
            ZStack(alignment: .top) {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        content(top)
                        Color.clear.frame(height: 80)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .environment(probe)
                .trackScroll(probe)
                .refreshIf(refresh)
                .ignoresSafeArea(edges: .top)
                DetailBar(probe: probe, title: title, fill: look == .tinted ? page : DS.bg,
                          fadeFrom: fadeFrom, back: back) { trailing }
            }
            .frame(width: geo.size.width, height: geo.size.height, alignment: .top)
            .background { DetailWash(probe: probe, tint: look == .tinted ? page : DS.bg) }
        }
        .background(DS.bg.ignoresSafeArea())
        .toolbar(.hidden, for: .navigationBar)
        .task(id: cover) { await retint() }
    }

    private func retint() async {
        guard look == .tinted, let cover else { return }
        let src = session.demoFeed != nil ? URL(string: cover) : session.client?.coverURL(cover, px: 64)
        guard let src, let image = await CoverLoader.shared.load(src) else { return }
        withAnimation(.easeOut(duration: 0.3)) { tint = DetailTint.color(of: image) }
    }
}

/// The page colour: the cover's tint at the top fading to the app's dark, moving with the content.
/// Laid out as an overlay on `Color.clear` so its 960 pt gradient never expands the parent container's height.
private struct DetailWash: View {
    let probe: ScrollProbe
    let tint: Color

    var body: some View {
        Color.clear
            .overlay(alignment: .top) {
                VStack(spacing: 0) {
                    tint.frame(height: 400)
                    LinearGradient(colors: [tint, DS.bg], startPoint: .top, endPoint: .bottom).frame(height: 560)
                    DS.bg
                }
                .offset(y: -400 - max(probe.y, 0))
            }
            .clipped()
            .ignoresSafeArea()
            .allowsHitTesting(false)
    }
}

// MARK: bar

/// The top row: a glass back circle, the title fading in at the centre, a glass pill on the right. Its fill comes
/// in with the title so rows scrolling under it don't collide with the buttons.
struct DetailBar<Trailing: View>: View {
    let probe: ScrollProbe
    let title: String
    let fill: Color
    let fadeFrom: CGFloat
    let back: () -> Void
    @ViewBuilder var trailing: Trailing

    var body: some View {
        let p = min(max((probe.y - fadeFrom) / 60, 0), 1)
        ZStack {
            ZStack { DS.bg; fill.opacity(0.35) }
                .opacity(p)
                .ignoresSafeArea(edges: .top)
                .allowsHitTesting(false)
            Text(title).font(DS.font(17, .semibold)).foregroundStyle(DS.text).lineLimit(1)
                .padding(.horizontal, 120)
                .opacity(p)
                .accessibilityHidden(p < 0.5)
                .allowsHitTesting(false)
            HStack(spacing: 0) {
                Button { Haptic.light(); back() } label: {
                    Image(systemName: "chevron.left").font(.system(size: 17, weight: .semibold)).foregroundStyle(DS.text)
                        .frame(width: 44, height: 44)
                        .glass(Circle(), interactive: true)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
                .accessibilityIdentifier("playlist-back")
                Spacer(minLength: 0)
                trailing
            }
            .padding(.horizontal, 16)
        }
        .frame(height: 52)
    }
}

/// The trailing glass pill of the bar: a row of 44 pt icon buttons.
struct DetailPill<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        HStack(spacing: 0) { content }
            .padding(.horizontal, 2)
            .frame(height: 44)
            .glass(Capsule())
    }
}

/// An icon for the pill's buttons and menus.
struct DetailPillIcon: View {
    let symbol: String

    var body: some View {
        Image(systemName: symbol).font(.system(size: 17, weight: .semibold)).foregroundStyle(DS.text)
            .frame(width: 44, height: 44).contentShape(Rectangle())
    }
}

// MARK: album and playlist hero

/// The art of an album or playlist: one cover, or a 2 x 2 of four different covers (a playlist).
struct DetailArt: View {
    let covers: [String]
    static let size: CGFloat = 256

    var body: some View {
        let unique = Array(NSOrderedSet(array: covers).compactMap { $0 as? String })
        Group {
            if unique.count >= 4 {
                let half = Self.size / 2
                VStack(spacing: 0) {
                    HStack(spacing: 0) { tile(unique[0], half); tile(unique[1], half) }
                    HStack(spacing: 0) { tile(unique[2], half); tile(unique[3], half) }
                }
                .clipShape(RoundedRectangle(cornerRadius: 12))
            } else {
                Cover(url: unique.first, px: 832, size: Self.size, radius: 12)
            }
        }
        .shadow(color: .black.opacity(0.35), radius: 22, y: 12)
    }

    private func tile(_ url: String, _ size: CGFloat) -> some View { Cover(url: url, px: 400, size: size, radius: 0) }
}

/// Art, title, the artist or owner in mint (a button when it goes somewhere), and the grey facts line.
struct DetailHero<Title: View>: View {
    let covers: [String]
    /// Art that is not a cover (Liked Songs' heart tile), in the same 256 pt place.
    var customArt: AnyView? = nil
    let topInset: CGFloat
    var byline: String? = nil
    var onByline: (() -> Void)? = nil
    let meta: String
    @ViewBuilder var title: Title

    var body: some View {
        VStack(spacing: 0) {
            Group {
                if let customArt { customArt } else { DetailArt(covers: covers) }
            }
            .padding(.top, topInset + 52 + 8)
            title.padding(.top, 20)
            if let byline, !byline.isEmpty {
                if let onByline {
                    Button { Haptic.light(); onByline() } label: { bylineText(byline) }
                        .buttonStyle(PressScale(scale: 0.97))
                        .accessibilityIdentifier("detail-byline")
                } else {
                    bylineText(byline)
                }
            }
            Text(meta).font(DS.font(13, .semibold)).foregroundStyle(DS.text2).multilineTextAlignment(.center)
                .padding(.top, 2)
            if byline?.isEmpty != false {
                // No artist or owner line: keep its height so Play and Shuffle sit at the same place on every page.
                Color.clear.frame(height: 28)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
    }

    private func bylineText(_ s: String) -> some View {
        Text(s).font(DS.font(20)).foregroundStyle(DS.accent).lineLimit(1).frame(minHeight: 28)
    }
}

struct DetailTitle: View {
    let text: String
    var body: some View {
        Text(text).font(DS.collectionTitle).foregroundStyle(DS.text).multilineTextAlignment(.center).lineLimit(2)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Apple's twin pills under the hero: Play and Shuffle, mint on a soft white.
struct DetailActions: View {
    let enabled: Bool
    let play: () -> Void
    let shuffle: () -> Void

    var body: some View {
        HStack(spacing: 16) {
            TwinPill(symbol: "play.fill", label: "Play", id: "playlist-play", action: play)
            TwinPill(symbol: "shuffle", label: "Shuffle", id: "playlist-shuffle", action: shuffle)
        }
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.5)
        .padding(.horizontal, 20)
        .padding(.top, 20)
        .padding(.bottom, 14)
    }
}

// MARK: text

enum DetailText {
    /// "13 songs, 51 minutes".
    static func count(_ tracks: [Track]) -> String {
        let n = tracks.count
        let mins = Int((Double(tracks.compactMap(\.duration).reduce(0, +)) / 60).rounded())
        return "\(n) song\(n == 1 ? "" : "s"), \(mins) minute\(mins == 1 ? "" : "s")"
    }

    /// "13 songs, 51 min".
    static func short(_ tracks: [Track]) -> String { count(tracks).replacingOccurrences(of: "minutes", with: "min").replacingOccurrences(of: "minute", with: "min") }
}

/// A section's bold title (22) with an optional tool on its right.
struct DetailSectionHead<Tool: View>: View {
    let title: String
    @ViewBuilder var tool: Tool

    var body: some View {
        HStack {
            Text(title).font(DS.sectionTitle).foregroundStyle(DS.text).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            tool
        }
        .padding(.horizontal, DS.inset)
    }
}

extension DetailSectionHead where Tool == EmptyView {
    init(title: String) { self.init(title: title) { EmptyView() } }
}
