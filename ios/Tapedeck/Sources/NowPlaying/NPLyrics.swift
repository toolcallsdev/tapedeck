import SwiftUI
import TapeDeckKit

/// Synced lyrics, Apple Music's way (spec §12): huge bold lines, the sung one white, the rest dim; only the few lines
/// around the sung one are blurred (more with distance), the way Selfstream's `LyricsView` keeps it cheap. The sung
/// line is worked out from the player's clock, which ticks twice a second; the lines themselves redraw only when the
/// sung line changes. The sheet springs to keep the sung line about a third of the way down; a tap on a line plays
/// from it; scrolling by hand stops the following until the finger has been still for a few seconds.
struct NPLyrics: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    let lyrics: Lyrics
    let songID: String

    /// The highlight moves this early, so it lands as the line is sung rather than after.
    private static let lead = 0.25

    var body: some View {
        let time = NowPlayingModel.shared.clock(session: session, player: player)
        NPLyricLines(lyrics: lyrics, songID: songID, current: lyrics.line(at: time + Self.lead)) { t in
            Haptic.selection()
            player.seek(to: t)
        }
        .equatable()
    }
}

/// The lines. Equal while the song and the sung line are the same, so a clock tick does not rebuild them.
private struct NPLyricLines: View, Equatable {
    let lyrics: Lyrics
    let songID: String
    let current: Int?
    let seek: (Double) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// When the listener last scrolled the lyrics by hand.
    @State private var scrolledAt: Date?

    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.songID == b.songID && a.current == b.current && a.lyrics.lines.count == b.lyrics.lines.count
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: NP.lyricGap) {
                    ForEach(lyrics.lines.indices, id: \.self) { index in
                        line(index)
                    }
                }
                .padding(.top, 40)
                .padding(.bottom, 260)   // the last line can still come up to the reading spot
            }
            .scrollIndicators(.hidden)
            .simultaneousGesture(DragGesture(minimumDistance: 6).onChanged { _ in scrolledAt = Date() })
            .onAppear { if let current { proxy.scrollTo(current, anchor: NP.lyricAnchor) } }
            .onChange(of: current) { _, new in follow(new, proxy) }
        }
        .mask {
            VStack(spacing: 0) {
                LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .clear, location: 0.3), .init(color: .black, location: 1)],
                               startPoint: .top, endPoint: .bottom).frame(height: 96)   // nothing ghosts under the header
                Color.black
                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: NP.fade)
            }
        }
    }

    private func line(_ index: Int) -> some View {
        let line = lyrics.lines[index]
        let isCurrent = index == current
        let distance = current.map { abs(index - $0) } ?? 0
        // Only lines within three of the sung one are blurred: dozens of live blurs stutter on an older phone.
        let blur: CGFloat = !isCurrent && !reduceMotion && distance <= 3 ? CGFloat(distance) * 1.4 : 0
        let ink: Double = isCurrent ? 1 : (current == nil || distance <= 3 ? NP.lyricRest : 0.22)
        return Button {
            guard let t = line.t else { return }
            scrolledAt = nil   // the song moves to this line, and the lyrics follow it
            seek(t)
        } label: {
            Text(Self.words(line))
                .font(DS.font(NP.lyricSize, .bold, relativeTo: .title1))
                .foregroundStyle(.white.opacity(ink))
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .blur(radius: blur)
                .scaleEffect(isCurrent ? 1 : 0.96, anchor: .leading)
                .animation(reduceMotion ? nil : .smooth(duration: 0.35), value: isCurrent)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(line.t == nil)
        .accessibilityHint("Plays from this line")
        .accessibilityAddTraits(isCurrent ? .isSelected : [])
        .id(index)
    }

    /// Keep the sung line at the reading spot, unless the listener scrolled away a moment ago.
    private func follow(_ index: Int?, _ proxy: ScrollViewProxy) {
        guard let index else { return }
        if let scrolledAt, Date().timeIntervalSince(scrolledAt) < NP.lyricHandHold { return }
        withAnimation(reduceMotion ? nil : NP.lyricSpring) {
            proxy.scrollTo(index, anchor: NP.lyricAnchor)
        }
    }

    /// A line with no words is an instrumental break.
    private static func words(_ line: LyricLine) -> String {
        line.text.trimmingCharacters(in: .whitespaces).isEmpty ? "♪" : line.text
    }
}

/// Lyrics without times can't follow the song: the whole text, smaller, to read through.
struct NPPlainLyrics: View {
    let lyrics: Lyrics

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text(lyrics.lines.map(\.text).joined(separator: "\n"))
                    .font(DS.font(24, .bold, relativeTo: .title2))
                    .foregroundStyle(.white.opacity(0.85))
                    .lineSpacing(4)
                Text("These lyrics aren't timed to the song.")
                    .font(DS.font(13, .regular, relativeTo: .footnote))
                    .foregroundStyle(NP.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 24)
        }
        .scrollIndicators(.hidden)
        .mask {
            VStack(spacing: 0) {
                LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: 24)
                Color.black
                LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: NP.fade)
            }
        }
    }
}

/// Apple's empty pattern: one glyph, a bold line, a grey sentence.
struct NPEmpty: View {
    let symbol: String
    let title: String
    let line: String

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 34, weight: .regular)).foregroundStyle(NP.secondary)
                .padding(.bottom, 4)
            Text(title).font(DS.font(20, .bold, relativeTo: .title3)).foregroundStyle(.white)
            Text(line).font(DS.font(15, .regular, relativeTo: .subheadline)).foregroundStyle(NP.secondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(.horizontal, 16)
    }
}
