import SwiftUI
import TapeDeckKit

/// The full-screen player the capsule opens: the Mac app's 390 px player (`now_playing_390` in
/// `player/ui/src/view/narrow.rs`). One column: header, cover, title with the heart, seek rail and times, transport,
/// then a bottom panel that switches between the lyric lines and Up next. The window gradient is tinted from the
/// cover, as on the Mac. The header's "more" button holds the sleep timer (the Mac keeps it in the speaker menu).
struct NowPlayingPage: View {
    typealias Now = NowPlayingModel.Now

    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var model = NowPlayingModel.shared
    /// Where the seek rail is dragged to, until the finger lifts (the Mac's `seek_drag`).
    @State private var seekDrag: Double?

    var body: some View {
        let now = model.now(session: session, player: player)
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                header(now)
                cover(now).padding(.top, Th.npCoverTop390)
                    .id(now.track?.videoId)
                    .transition(.opacity)
                meta(now).padding(.top, Th.npMetaTop390)
                SeekBar(position: now.time, duration: now.duration, drag: $seekDrag) { player.seek(to: $0) }
                    .allowsHitTesting(now.track != nil)
                    .padding(.top, Th.npSeekTop390)
                times(now).padding(.top, Th.s4)
                transport(now).padding(.top, Th.s8)
            }
            .padding(.horizontal, Th.npInset390)
            .animation(reduceMotion ? nil : .easeOut(duration: Th.motionTrackIn), value: now.track?.videoId)
            // The panel takes what the column leaves, and never less than its least height: the cover gives way first.
            panel(now)
                .padding(.top, Th.npPanelTop390)
                .padding(.horizontal, Th.npInset390 - Th.npPanelOut390)
                .layoutPriority(-1)
        }
        .background { Th.window(model.tint.a, model.tint.b).ignoresSafeArea() }
        .task(id: now.track?.videoId) { model.show(now.track, session: session, player: player) }
    }

    // MARK: Header

    private func header(_ now: Now) -> some View {
        HStack(spacing: 0) {
            Button { dismiss() } label: {
                Glyph(icon: .caretDown, size: Th.iconCapsule390, color: Th.text2)
            }
            .buttonStyle(IconButton(box: Th.touchNp))
            .accessibilityLabel("Close")
            .accessibilityIdentifier("now-playing-close")
            Text("Now playing").style(Th.label, Th.text2).lineLimit(1).frame(maxWidth: .infinity)
            sleepMenu(now)
        }
        .frame(height: Th.npHeader390)
        // The chevron's and the dots' ink start at the cover's side edges, 24 pt from the screen's.
        .padding(.horizontal, -Self.headerReach)
    }

    /// How far a header button's 44 pt box reaches past its glyph's ink: half of what the box has over the glyph,
    /// and the 3/16 of the glyph Phosphor leaves empty beside the caret and the three dots.
    private static let headerReach = (Th.touchNp - Th.iconCapsule390) / 2 + Th.iconCapsule390 * 3 / 16
    /// The same for the heart, whose ink leaves 1/16 of the glyph empty.
    private static let heartReach = (Th.touchNp - Th.iconNp390) / 2 + Th.iconNp390 / 16

    /// The Mac's sleep timer rows: four lengths and "the end of this song", or the running timer and its off switch.
    private func sleepMenu(_ now: Now) -> some View {
        Menu {
            if let timer = model.sleep {
                Section(timer.label(now: Date())) {
                    Button("Turn off sleep timer") { model.setSleep(nil) }
                }
            } else {
                ForEach([15, 30, 45, 60], id: \.self) { minutes in
                    Button("Sleep in \(minutes) min") { model.setSleep(.minutes(minutes)) }
                }
                Button("Sleep at the end of this song") { model.setSleep(.endOfSong) }
            }
        } label: {
            // Accent while a timer runs, as the Mac tints its speaker button.
            Glyph(icon: .more, size: Th.iconCapsule390, color: model.sleep == nil ? Th.text2 : Th.accent)
                .frame(width: Th.touchNp, height: Th.touchNp)
                .contentShape(Rectangle())
        }
        .disabled(now.track == nil && model.sleep == nil)
        .accessibilityLabel("Sleep timer")
        .accessibilityIdentifier("now-playing-sleep")
    }

    // MARK: Cover and title

    /// The cover fills the column's width (342 px of the Mac's 390), or less on a short phone, always square.
    private func cover(_ now: Now) -> some View {
        let shadow = Th.shadowNpCover390
        return Color.clear
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                GeometryReader { geo in
                    Cover(url: now.track?.cover, px: 832, size: geo.size.width, radius: Th.rNpCover390)
                        .background(Th.base, in: RoundedRectangle(cornerRadius: Th.rNpCover390))
                        .shadow(color: .black.opacity(shadow.opacity), radius: shadow.blur / 2, y: shadow.y)
                }
            }
            .frame(maxWidth: .infinity)
    }

    private func meta(_ now: Now) -> some View {
        let title = now.track?.title ?? "Nothing playing"
        let sub = now.track.map { Self.subLine($0) } ?? ""
        // The heart is centred on the title's line, and its ink ends at the cover's right edge. Its 44 pt box
        // reaches past the line above and below without making the line taller.
        return VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .center, spacing: Th.s8) {
                Text(title).style(Th.npTitle390).lineLimit(1)
                    .frame(minHeight: Th.npTitle390.line)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityLabel([title, sub].filter { !$0.isEmpty }.joined(separator: ", "))
                if let track = now.track {
                    let liked = model.isLiked(track)
                    Button { model.toggleLike(track) } label: {
                        Glyph(icon: .heart, size: Th.iconNp390, fill: liked, color: liked ? Th.accent : Th.text2)
                    }
                    .buttonStyle(IconButton(box: Th.touchNp))
                    .padding(.vertical, -(Th.touchNp - Th.npTitle390.line) / 2)
                    .padding(.leading, -(Th.touchNp - Th.iconNp390) / 2)
                    .padding(.trailing, -Self.heartReach)
                    .accessibilityLabel(liked ? "Remove from Likes" : "Like")
                    .accessibilityIdentifier("now-playing-like")
                }
            }
            Text(sub).style(Th.npSub390, Th.text2).lineLimit(1)
                .frame(minHeight: Th.npSub390.line)
                .accessibilityHidden(true)
        }
    }

    /// The artists, then the album (the Mac's `sub_parts`).
    private static func subLine(_ track: Track) -> String {
        [track.artistLine, track.album ?? ""].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    // MARK: Times and transport

    private func times(_ now: Now) -> some View {
        HStack(spacing: 0) {
            Text(Self.clock(seekDrag ?? now.time)).style(Th.num, Th.text2)
            Spacer(minLength: 0)
            Text(now.track == nil ? "" : Self.clock(now.duration)).style(Th.num, Th.text2)
        }
        .accessibilityHidden(true)   // the seek rail says both
    }

    /// `1:07` (the Mac's `fmt_time`).
    static func clock(_ seconds: Double) -> String {
        let s = seconds.isFinite ? Int(max(0, seconds)) : 0
        return "\(s / 60):" + String(format: "%02d", s % 60)
    }

    private func transport(_ now: Now) -> some View {
        HStack(spacing: 0) {
            Spacer(minLength: 0)
            Button { player.previous() } label: { Glyph(icon: .skipBack, size: Th.iconTransport390) }
                .buttonStyle(IconButton(box: Th.touchTransport))
                .accessibilityLabel("Previous")
                .accessibilityIdentifier("now-playing-previous")
            Spacer(minLength: 0)
            Button { player.toggle() } label: {
                Glyph(icon: now.isPlaying ? .pause : .play, size: Th.iconPlay390, color: Th.inverse)
            }
            .buttonStyle(PlayButton())
            .accessibilityLabel(now.isPlaying ? "Pause" : "Play")
            .accessibilityIdentifier("now-playing-play")
            Spacer(minLength: 0)
            Button { player.next() } label: { Glyph(icon: .skipForward, size: Th.iconTransport390) }
                .buttonStyle(IconButton(box: Th.touchTransport))
                .disabled(now.upcoming.isEmpty)
                .opacity(now.upcoming.isEmpty ? Th.disabled : 1)
                .accessibilityLabel("Next")
                .accessibilityIdentifier("now-playing-next")
            Spacer(minLength: 0)
        }
    }

    // MARK: Bottom panel

    /// The panel with the Lyrics / Up next switch. Its top corners are round; it runs off the bottom of the screen.
    private func panel(_ now: Now) -> some View {
        let shape = UnevenRoundedRectangle(topLeadingRadius: Th.rCapsule390, topTrailingRadius: Th.rCapsule390)
        return VStack(alignment: .leading, spacing: Th.s12) {
            tabs
            // The lines keep their own height and may run past the panel's least height; they never push the cover.
            Color.clear.overlay(alignment: .topLeading) { panelBody(now) }
        }
        .padding(.top, Th.npPanelPadTop390)
        .padding(.horizontal, Th.npPanelPadX390)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background {
            // The border's bottom edge sits just below the screen.
            shape.fill(Th.panel).overlay(shape.stroke(Th.line, lineWidth: Th.lineW)).padding(.bottom, -Th.lineW)
        }
        .ignoresSafeArea(edges: .bottom)
        .frame(minHeight: Th.npPanelMin390)
    }

    /// The segmented control (`.seg`): a `fill-1` box with the chosen option on `fill-3`.
    private var tabs: some View {
        HStack(spacing: 0) {
            tab("Lyrics", .lyrics)
            tab("Up next", .upNext)
        }
        .padding(Th.s2)
        .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rIconButton))
        .overlay(RoundedRectangle(cornerRadius: Th.rIconButton).strokeBorder(Th.line, lineWidth: Th.lineW))
    }

    private func tab(_ label: String, _ tab: NowPlayingModel.Tab) -> some View {
        let on = model.tab == tab
        // The segment is 28 pt high; its tap target is 44 pt, reaching past it above and below.
        let reach = (Th.minTap - Th.buttonSmH) / 2
        return Button { model.tab = tab } label: {
            Text(label).style(Th.buttonSm, on ? Th.text : Th.text2)
                .padding(.vertical, Th.segmentPadY)
                .padding(.horizontal, Th.s12)
                .background(on ? Th.fill3 : Color.clear, in: RoundedRectangle(cornerRadius: Th.rSegment))
                .padding(.vertical, reach)
                .contentShape(Rectangle())
                .padding(.vertical, -reach)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
        .accessibilityIdentifier(tab == .lyrics ? "now-playing-tab-lyrics" : "now-playing-tab-up-next")
    }

    @ViewBuilder private func panelBody(_ now: Now) -> some View {
        switch model.tab {
        case .lyrics:
            switch lyricsLoad(now) {
            case .ready(.some(let lyrics)) where lyrics.synced:
                LyricLines(lyrics: lyrics, time: seekDrag ?? now.time, isPlaying: now.isPlaying && seekDrag == nil)
                    .fixedSize(horizontal: false, vertical: true)
            case .ready(.some(let lyrics)):
                plainLyrics(lyrics)
            case .ready(.none), .failed:
                Text("No lyrics for this song").style(Th.body, Th.text2)
            case .loading:
                EmptyView()
            }
        case .upNext:
            upNext(now.upcoming)
        }
    }

    /// What is known about the shown song's lyrics; lyrics kept for another song don't count.
    private func lyricsLoad(_ now: Now) -> LyricsLoad {
        guard let kept = model.lyrics, kept.id == now.track?.videoId else { return .loading }
        return kept.load
    }

    /// Lyrics without times can't follow the song, so the whole text scrolls (the Mac's full-screen player does the
    /// same), with where the words came from under it.
    private func plainLyrics(_ lyrics: Lyrics) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Th.s12) {
                Text(lyrics.lines.map(\.text).joined(separator: "\n")).style(Th.lyric390, Th.text2)
                Text("Plain lyrics from \(Self.sourceName(lyrics.source))").style(Th.secondarySm, Th.text2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, Th.minTap)
        }
        .scrollIndicators(.hidden)
    }

    /// "lrclib" is written "LRCLIB"; other sources as the server names them.
    private static func sourceName(_ source: String) -> String {
        source.lowercased() == "lrclib" ? "LRCLIB" : source
    }

    /// The songs after this one: title, then artists.
    private func upNext(_ tracks: [Track]) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Th.npLyricGap390) {
                ForEach(Array(tracks.enumerated()), id: \.offset) { _, track in
                    VStack(alignment: .leading, spacing: 0) {
                        Text(track.title).style(Th.title).lineLimit(1)
                        Text(track.artistLine).style(Th.secondary, Th.text2).lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .combine)
                }
            }
            .padding(.bottom, Th.minTap)
        }
        .scrollIndicators(.hidden)
    }
}

#if DEBUG
extension NowPlayingPage {
    /// Debug builds launched with `-TapedeckOpen NowPlaying` show this page in place of the shell, for screenshots.
    static var openedByLaunchArgument: Bool {
        let args = ProcessInfo.processInfo.arguments
        guard let flag = args.firstIndex(of: "-TapedeckOpen"), args.indices.contains(flag + 1) else { return false }
        return args[flag + 1] == "NowPlaying"
    }
}
#endif

/// The current lyric line and the next two (`lyric_lines_390`). The current line is `text`, the next one
/// `lyric-near`, the one after `lyric-far`.
private struct LyricLines: View {
    let lyrics: Lyrics
    /// The player's clock. It moves twice a second, so the position between two ticks is carried on from the last one.
    let time: Double
    let isPlaying: Bool

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var tickedAt = Date()

    /// The highlight moves this early, as on the Mac.
    private static let lead = 0.15
    /// The longest the position is carried on without a tick.
    private static let carry = 0.6

    var body: some View {
        TimelineView(.animation(minimumInterval: 0.1, paused: !isPlaying)) { context in
            let since = min(max(context.date.timeIntervalSince(tickedAt), 0), Self.carry)
            let current = lyrics.line(at: time + (isPlaying ? since : 0) + Self.lead)
            let first = current ?? 0
            let last = min(first + Th.npLyricLines390, lyrics.lines.count)
            VStack(alignment: .leading, spacing: Th.npLyricGap390) {
                ForEach(first..<last, id: \.self) { index in
                    Text(Self.words(lyrics.lines[index])).style(Th.lyric390, Self.color(index - first))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .transition(.opacity)
                }
            }
            .animation(reduceMotion ? nil : .timingCurve(0.25, 1, 0.5, 1, duration: Th.motionLyric), value: current)
        }
        .onChange(of: time) { tickedAt = Date() }
    }

    /// A line with no words is an instrumental break.
    private static func words(_ line: LyricLine) -> String {
        line.text.trimmingCharacters(in: .whitespaces).isEmpty ? "♪" : line.text
    }

    private static func color(_ linesAfterCurrent: Int) -> Color {
        switch linesAfterCurrent {
        case 0: return Th.text
        case 1: return Th.lyricNear
        default: return Th.lyricFar
        }
    }
}

/// The seek rail (`w::seek`): a 4 pt rail, the played part in `text` on `rail`, with no handle. A drag moves only
/// the shown position; lifting the finger seeks. The tap target is 44 pt high around the Mac's 12 pt slot.
private struct SeekBar: View {
    let position: Double
    let duration: Double
    @Binding var drag: Double?
    let seek: (Double) -> Void
    /// The position under the finger. It goes back to nil when the drag ends, and also when iOS cancels it.
    @GestureState private var dragging: Double? = nil

    var body: some View {
        let length = max(duration, 1)
        let shown = min(max(drag ?? position, 0), length)
        GeometryReader { geo in
            Capsule().fill(Th.rail)
                .overlay(alignment: .leading) {
                    Rectangle().fill(Th.text).frame(width: geo.size.width * CGFloat(shown / length))
                }
                .clipShape(Capsule())
                .frame(height: Th.seekH)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .updating($dragging) { gesture, state, _ in
                            state = Self.value(at: gesture.location.x, in: geo.size.width, of: length)
                        }
                        .onEnded { seek(Self.value(at: $0.location.x, in: geo.size.width, of: length)) }
                )
        }
        .onChange(of: dragging) { drag = dragging }
        .frame(height: Th.minTap)
        .padding(.vertical, (Th.seekHit - Th.minTap) / 2)
        .accessibilityElement()
        .accessibilityLabel("Position")
        .accessibilityValue("\(NowPlayingPage.clock(shown)) of \(NowPlayingPage.clock(duration))")
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: seek(min(position + 10, length))
            case .decrement: seek(max(position - 10, 0))
            @unknown default: break
            }
        }
        .accessibilityIdentifier("now-playing-seek")
    }

    /// The position under the finger, in half-second steps like the Mac's slider.
    private static func value(at x: CGFloat, in width: CGFloat, of length: Double) -> Double {
        guard width > 0 else { return 0 }
        return (min(max(Double(x / width), 0), 1) * length * 2).rounded() / 2
    }
}

/// An icon button (`icon_button_sized`): the glyph centred in a square of `box` points that turns `fill-3` while
/// pressed.
private struct IconButton: ButtonStyle {
    let box: CGFloat

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(width: box, height: box)
            .background(configuration.isPressed ? Th.fill3 : Color.clear, in: RoundedRectangle(cornerRadius: Th.rIconButton))
            .contentShape(Rectangle())
    }
}

/// The white round play / pause button (`play_button`), a little darker while pressed.
private struct PlayButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(width: Th.play390, height: Th.play390)
            .background {
                Circle().fill(Th.text)
                    .overlay(Circle().fill(Th.base.opacity(configuration.isPressed ? Th.pressedMix : 0)))
            }
            .contentShape(Circle())
    }
}
